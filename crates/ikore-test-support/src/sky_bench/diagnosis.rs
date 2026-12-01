//! Direct graph-cost diagnosis and off-default ablation configuration builders.
use super::{Corpus, Question, Result, data, materialize, metrics::percentile, scale};
use crate::IsolatedTestEnvironment;
use ikore_core::{
    agent_runtime::{AdaptiveContextMode, AgentRuntimeConfig},
    workspace_service::{
        GetContextCandidatesRequest, GetWorkspaceVaultIndexRequest, VaultIndexCache,
        get_context_candidates, get_context_candidates_with_expansion, get_workspace_vault_index,
    },
};
use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};

/// Benchmark retrieval condition applied on top of the legacy product defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetrievalCondition {
    DefaultShadow,
    AdaptiveOn,
    Off,
    Shadow5s,
}

impl RetrievalCondition {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DefaultShadow => "shadow",
            Self::AdaptiveOn => "adaptive_on",
            Self::Off => "off",
            Self::Shadow5s => "shadow-5s",
        }
    }
}

/// Applies only the requested ablation setting while preserving all other fields.
pub fn apply_condition(
    base: &AgentRuntimeConfig,
    condition: RetrievalCondition,
) -> AgentRuntimeConfig {
    let mut config = base.clone();
    match condition {
        RetrievalCondition::DefaultShadow => {}
        RetrievalCondition::AdaptiveOn => {
            config.adaptive_context_mode = AdaptiveContextMode::On;
        }
        RetrievalCondition::Off => {
            config.adaptive_context_mode = AdaptiveContextMode::Off;
        }
        RetrievalCondition::Shadow5s => {
            config.adaptive_context_mode = AdaptiveContextMode::Shadow;
            config.dynamic_context_policy.timeout_ms = 5_000;
        }
    }
    config
}

/// Condition 2 (`shadow-5s`) runs only if `off` falls below 95% vector share in either query mode.
pub fn should_run_shadow_5s(native_vector_share: f64, question_vector_share: f64) -> bool {
    native_vector_share < 0.95 || question_vector_share < 0.95
}

pub fn stage_name_for_worker(stage: &str) -> String {
    if stage == "Specification" {
        "SPECIFICATION".into()
    } else {
        stage.to_owned()
    }
}

/// Mirrors `agent_runtime::scope_name_for_stage` without altering `ikore-core`.
pub fn scope_name_for_stage(stage_name: &str) -> Option<&'static str> {
    match stage_name {
        "Intake" => Some("intake_router"),
        "SPECIFICATION" => Some("task_specifier"),
        "Contract" => Some("contract_agent"),
        "Code" => Some("backend_agent"),
        "Test" => Some("test_agent"),
        "Integrator" => Some("integrator"),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct ShadowGraphRequests {
    pub legacy: GetContextCandidatesRequest,
    pub adaptive: GetContextCandidatesRequest,
    pub depths: Vec<usize>,
    pub beam_width: usize,
    pub timeout_ms: u64,
}

/// Builds the exact `get_context_candidates*` requests issued by `retrieve_context_candidates`.
pub fn shadow_requests_for_question(
    question: &Question,
    config: &AgentRuntimeConfig,
) -> ShadowGraphRequests {
    let policy = config.dynamic_context_policy.clone().sanitized();
    let stage = stage_name_for_worker(&question.stage);
    let agent_scope = scope_name_for_stage(&stage).map(str::to_string);
    let legacy = GetContextCandidatesRequest {
        feature_name: question.feature.clone(),
        stage_name: Some(stage.clone()),
        agent_scope: agent_scope.clone(),
        max_candidates: (config.max_context_files * 6).clamp(6, 80),
        force_rebuild: false,
    };
    let adaptive = GetContextCandidatesRequest {
        feature_name: question.feature.clone(),
        stage_name: Some(stage),
        agent_scope,
        max_candidates: policy.max_notes_budget.saturating_mul(6).clamp(6, 120),
        force_rebuild: false,
    };
    ShadowGraphRequests {
        legacy,
        adaptive,
        depths: (policy.initial_k..=policy.max_k).collect(),
        beam_width: policy.beam_width,
        timeout_ms: policy.timeout_ms,
    }
}

fn progress(update: Value) {
    if let Some(path) = std::env::var_os("IKORE_SKY_PROGRESS_FILE") {
        let _ = fs::write(path, update.to_string());
    }
}

fn ms_since(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

fn summarize_series(values: &[f64], notes_read: usize) -> Value {
    let n = values.len();
    let mean = (n > 0).then(|| values.iter().sum::<f64>() / n as f64);
    let p50 = percentile(values, 50);
    let p95 = percentile(values, 95);
    let min = values.iter().copied().reduce(f64::min);
    let max = values.iter().copied().reduce(f64::max);
    let per_note = |value: Option<f64>| {
        if notes_read == 0 {
            None
        } else {
            value.map(|v| v / notes_read as f64)
        }
    };
    json!({
        "n": n,
        "mean_ms": mean,
        "p50_ms": p50,
        "p95_ms": p95,
        "min_ms": min,
        "max_ms": max,
        "mean_ms_per_note": per_note(mean),
        "p50_ms_per_note": per_note(p50),
    })
}

/// Identifies the temp root used by `IsolatedTestEnvironment` without exposing a username.
pub fn sanitized_isolated_temp_root(workspace_dir: &Path) -> String {
    let canonical = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    };
    let ws = canonical(workspace_dir);
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let local_temp = canonical(&Path::new(&local_app_data).join("Temp"));
        if ws.starts_with(&local_temp) {
            return "%LOCALAPPDATA%\\Temp\\.tmp*".into();
        }
    }
    let temp = canonical(&std::env::temp_dir());
    if ws.starts_with(&temp) {
        return "%TEMP%\\.tmp*".into();
    }
    "<isolated-temp>".into()
}

fn measure_checkout(
    label: &str,
    root: &Path,
    expected_notes: usize,
    questions: &[Question],
    repetitions: usize,
    config: &AgentRuntimeConfig,
) -> Result<Value> {
    if questions.is_empty() {
        return Err("legacy-graph-cost requires at least one question".into());
    }
    let mut samples = Vec::with_capacity(repetitions);
    let mut notes_read = 0usize;
    let mut cold_ms = Vec::with_capacity(repetitions);
    let mut warm_legacy_ms = Vec::with_capacity(repetitions);
    let mut warm_d1_ms = Vec::with_capacity(repetitions);
    let mut warm_d2_ms = Vec::with_capacity(repetitions);
    let mut warm_d3_ms = Vec::with_capacity(repetitions);
    let mut shadow_four_ms = Vec::with_capacity(repetitions);
    let mut shadow_budgeted_ms = Vec::with_capacity(repetitions);

    for rep in 0..=repetitions {
        let question = &questions[rep % questions.len()];
        let requests = shadow_requests_for_question(question, config);
        progress(json!({
            "phase": "legacy-graph-cost",
            "checkout": label,
            "repetition": rep,
            "total_repetitions": repetitions,
            "warmup": rep == 0,
            "step": "cold_refresh",
            "question": question.id,
        }));

        let mut cache = VaultIndexCache::default();
        let t_cold = Instant::now();
        let cold_resp = get_context_candidates(root, &mut cache, requests.legacy.clone())
            .map_err(|e| format!("{e:?}"))?;
        let cold = ms_since(t_cold);

        progress(json!({
            "phase": "legacy-graph-cost",
            "checkout": label,
            "repetition": rep,
            "total_repetitions": repetitions,
            "warmup": rep == 0,
            "step": "warm_shadow_sequence",
            "question": question.id,
        }));

        let t_legacy = Instant::now();
        let legacy_resp = get_context_candidates(root, &mut cache, requests.legacy.clone())
            .map_err(|e| format!("{e:?}"))?;
        let warm_legacy = ms_since(t_legacy);

        let mut depth_times = Vec::with_capacity(requests.depths.len());
        let mut depth_counts = Vec::with_capacity(requests.depths.len());
        for &depth in &requests.depths {
            let t_depth = Instant::now();
            let resp = get_context_candidates_with_expansion(
                root,
                &mut cache,
                requests.adaptive.clone(),
                depth,
                requests.beam_width,
            )
            .map_err(|e| format!("{e:?}"))?;
            depth_times.push(ms_since(t_depth));
            depth_counts.push(resp.candidates.len());
        }

        if rep == repetitions {
            let index = get_workspace_vault_index(
                root,
                &mut cache,
                GetWorkspaceVaultIndexRequest {
                    force_rebuild: false,
                },
            )
            .map_err(|e| format!("{e:?}"))?;
            notes_read = index.notes.len();
        }

        if rep == 0 {
            continue;
        }

        let d1 = depth_times[0];
        let d2 = depth_times[1];
        let d3 = depth_times[2];
        let sum_four = warm_legacy + d1 + d2 + d3;
        let timeout_f64 = requests.timeout_ms as f64;
        let mut budgeted = warm_legacy;
        let mut budgeted_calls = 1usize;
        for &d_ms in &depth_times {
            if budgeted >= timeout_f64 {
                break;
            }
            budgeted += d_ms;
            budgeted_calls += 1;
        }

        cold_ms.push(cold);
        warm_legacy_ms.push(warm_legacy);
        warm_d1_ms.push(d1);
        warm_d2_ms.push(d2);
        warm_d3_ms.push(d3);
        shadow_four_ms.push(sum_four);
        shadow_budgeted_ms.push(budgeted);

        samples.push(json!({
            "repetition": rep,
            "question": question.id,
            "feature": question.feature,
            "stage": requests.legacy.stage_name,
            "agent_scope": requests.legacy.agent_scope,
            "cold_refresh_ms": cold,
            "warm_legacy_ms": warm_legacy,
            "warm_depth_1_ms": d1,
            "warm_depth_2_ms": d2,
            "warm_depth_3_ms": d3,
            "shadow_four_calls_ms": sum_four,
            "shadow_budgeted_ms": budgeted,
            "shadow_budgeted_calls": budgeted_calls,
            "cold_candidates": cold_resp.candidates.len(),
            "warm_legacy_candidates": legacy_resp.candidates.len(),
            "depth_candidates": depth_counts,
        }));
    }

    Ok(json!({
        "checkout": label,
        "expected_notes": expected_notes,
        "notes_read": notes_read,
        "warmup_discarded": 1,
        "measured_repetitions": repetitions,
        "policy": {
            "max_context_files": config.max_context_files,
            "legacy_max_candidates": (config.max_context_files * 6).clamp(6, 80),
            "adaptive_max_candidates": config.dynamic_context_policy.max_notes_budget.saturating_mul(6).clamp(6, 120),
            "initial_k": config.dynamic_context_policy.initial_k,
            "max_k": config.dynamic_context_policy.max_k,
            "beam_width": config.dynamic_context_policy.beam_width,
            "timeout_ms": config.dynamic_context_policy.timeout_ms,
        },
        "summary": {
            "cold_refresh": summarize_series(&cold_ms, notes_read),
            "warm_legacy": summarize_series(&warm_legacy_ms, notes_read),
            "warm_depth_1": summarize_series(&warm_d1_ms, notes_read),
            "warm_depth_2": summarize_series(&warm_d2_ms, notes_read),
            "warm_depth_3": summarize_series(&warm_d3_ms, notes_read),
            "shadow_four_calls": summarize_series(&shadow_four_ms, notes_read),
            "shadow_budgeted": summarize_series(&shadow_budgeted_ms, notes_read),
        },
        "samples": samples,
    }))
}

fn prepare_checkout(
    corpus: &Corpus,
    synthetic: bool,
) -> Result<(IsolatedTestEnvironment, std::path::PathBuf)> {
    let env = IsolatedTestEnvironment::new();
    let root = env.workspace_dir().with_file_name("parcel");
    fs::create_dir(&root)?;
    if synthetic {
        let status = std::process::Command::new("git")
            .current_dir(&root)
            .args(["init", "-q", "-b", "main"])
            .status()?;
        if !status.success() {
            return Err("could not initialize scale checkout".into());
        }
        fs::write(
            root.join("ledger.rs"),
            "pub const DISTRICT_LEDGER: bool = true;\n",
        )?;
    } else {
        materialize(&root)?;
    }
    corpus.render_formats(&root, true, false)?;
    Ok((env, root))
}

/// Phase `legacy-graph-cost`: directly times legacy vault refreshes without Ollama or SQLite.
pub fn run_legacy_graph_cost(corpus: &Corpus) -> Result<Value> {
    let config = AgentRuntimeConfig::default();
    let mut checkouts = Vec::new();
    let temp_root_pattern;

    {
        let (env, root) = prepare_checkout(corpus, false)?;
        temp_root_pattern = sanitized_isolated_temp_root(env.workspace_dir());
        let expected = corpus
            .facts
            .iter()
            .map(|f| &f.constellation.path)
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        checkouts.push(measure_checkout(
            "retrieval",
            &root,
            expected,
            &corpus.questions,
            24,
            &config,
        )?);
    }

    let scales: Vec<scale::Scale> = data("scale.yaml")?;
    for (notes, reps) in [(100usize, 20usize), (1_000, 20), (10_000, 5)] {
        let cfg = scales
            .iter()
            .find(|c| c.notes == notes)
            .ok_or("unknown scale configuration")?;
        let synthetic_corpus = cfg.generate()?;
        let (_env, root) = prepare_checkout(&synthetic_corpus, true)?;
        checkouts.push(measure_checkout(
            &format!("scale-{notes}"),
            &root,
            notes,
            &synthetic_corpus.questions,
            reps,
            &config,
        )?);
    }

    Ok(json!({
        "isolated_temp_root": temp_root_pattern,
        "uses_ollama": false,
        "uses_embeddings_index": false,
        "checkouts": checkouts,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ikore_core::agent_runtime::{ContextStrategy, DynamicContextPolicy};

    #[test]
    fn ablation_conditions_configure_expected_modes_and_preserve_default_shadow() {
        let base = AgentRuntimeConfig {
            context_strategy: ContextStrategy::YamlGraphRag,
            embedding_enabled: true,
            embedding_model: super::super::MODEL.into(),
            ..AgentRuntimeConfig::default()
        };

        let default_shadow = apply_condition(&base, RetrievalCondition::DefaultShadow);
        assert_eq!(
            serde_json::to_value(&default_shadow).unwrap(),
            serde_json::to_value(&base).unwrap()
        );
        assert_eq!(
            default_shadow.adaptive_context_mode,
            AdaptiveContextMode::Shadow
        );
        assert_eq!(
            default_shadow.dynamic_context_policy,
            DynamicContextPolicy::default()
        );
        assert_eq!(default_shadow.dynamic_context_policy.timeout_ms, 1_500);
        assert_eq!(default_shadow.max_context_files, 4);

        let adaptive_on = apply_condition(&base, RetrievalCondition::AdaptiveOn);
        assert_eq!(adaptive_on.adaptive_context_mode, AdaptiveContextMode::On);
        assert_eq!(
            adaptive_on.dynamic_context_policy,
            base.dynamic_context_policy
        );
        assert_eq!(adaptive_on.max_context_files, base.max_context_files);
        assert_eq!(adaptive_on.context_strategy, base.context_strategy);
        assert_eq!(adaptive_on.embedding_model, base.embedding_model);

        let off = apply_condition(&base, RetrievalCondition::Off);
        assert_eq!(off.adaptive_context_mode, AdaptiveContextMode::Off);
        assert_eq!(off.dynamic_context_policy, base.dynamic_context_policy);
        assert_eq!(off.dynamic_context_policy.timeout_ms, 1_500);
        assert_eq!(off.max_context_files, base.max_context_files);
        assert_eq!(off.context_strategy, base.context_strategy);
        assert_eq!(off.embedding_model, base.embedding_model);

        let shadow_5s = apply_condition(&base, RetrievalCondition::Shadow5s);
        assert_eq!(shadow_5s.adaptive_context_mode, AdaptiveContextMode::Shadow);
        assert_eq!(shadow_5s.dynamic_context_policy.timeout_ms, 5_000);
        assert_eq!(
            shadow_5s
                .dynamic_context_policy
                .clone()
                .sanitized()
                .timeout_ms,
            5_000
        );
        assert_eq!(shadow_5s.dynamic_context_policy.initial_k, 1);
        assert_eq!(shadow_5s.dynamic_context_policy.max_k, 3);
        assert_eq!(shadow_5s.dynamic_context_policy.beam_width, 8);
        assert_eq!(shadow_5s.dynamic_context_policy.max_notes_budget, 8);
        assert_eq!(shadow_5s.max_context_files, base.max_context_files);
    }

    #[test]
    fn shadow_5s_trigger_rule_checks_both_modes_against_95_percent() {
        assert!(!should_run_shadow_5s(1.0, 1.0));
        assert!(!should_run_shadow_5s(0.95, 0.95));
        assert!(!should_run_shadow_5s(0.95, 1.0));
        assert!(should_run_shadow_5s(0.9499, 1.0));
        assert!(should_run_shadow_5s(1.0, 0.9499));
        assert!(should_run_shadow_5s(0.0119, 0.0095));
    }

    #[test]
    fn legacy_graph_requests_match_worker_stage_scopes_and_budgets() {
        let config = AgentRuntimeConfig::default();
        for (stage, expected_stage, expected_scope) in [
            ("Intake", "Intake", Some("intake_router")),
            ("Specification", "SPECIFICATION", Some("task_specifier")),
            ("SPECIFICATION", "SPECIFICATION", Some("task_specifier")),
            ("Contract", "Contract", Some("contract_agent")),
            ("Code", "Code", Some("backend_agent")),
            ("Test", "Test", Some("test_agent")),
            ("Integrator", "Integrator", Some("integrator")),
        ] {
            let q = Question {
                id: "QTEST".into(),
                text: "Test question".into(),
                required_facts: vec![],
                expected_location: None,
                feature: "billing".into(),
                stage: stage.into(),
                category: "behavior".into(),
                chain: vec![],
                names_feature: true,
            };
            let reqs = shadow_requests_for_question(&q, &config);
            assert_eq!(reqs.legacy.feature_name, "billing");
            assert_eq!(reqs.legacy.stage_name.as_deref(), Some(expected_stage));
            assert_eq!(reqs.legacy.agent_scope.as_deref(), expected_scope);
            assert_eq!(reqs.legacy.max_candidates, 24);
            assert!(!reqs.legacy.force_rebuild);
            assert_eq!(reqs.adaptive.max_candidates, 48);
            assert_eq!(reqs.depths, vec![1, 2, 3]);
            assert_eq!(reqs.beam_width, 8);
            assert_eq!(reqs.timeout_ms, 1_500);
        }
    }

    #[test]
    fn legacy_graph_cost_smoke_measures_cold_warm_and_shadow_sum() {
        let dir = tempfile::tempdir().unwrap();
        let features = dir.path().join("knowledge/obsidian/features");
        fs::create_dir_all(&features).unwrap();
        for (name, body) in [
            (
                "billing.md",
                "---\ntype: feature\nrisk: low\nstatus: active\n---\n# Billing\n[[knowledge/obsidian/features/ledger]]\n",
            ),
            (
                "ledger.md",
                "---\ntype: feature\nrisk: low\nstatus: active\n---\n# Ledger\n[[knowledge/obsidian/features/storage]]\n",
            ),
            (
                "storage.md",
                "---\ntype: feature\nrisk: low\nstatus: active\n---\n# Storage\n",
            ),
        ] {
            fs::write(features.join(name), body).unwrap();
        }
        let q = Question {
            id: "Q001".into(),
            text: "How does billing work?".into(),
            required_facts: vec![],
            expected_location: None,
            feature: "billing".into(),
            stage: "Specification".into(),
            category: "behavior".into(),
            chain: vec![],
            names_feature: true,
        };
        let result = measure_checkout(
            "smoke",
            dir.path(),
            3,
            &[q],
            2,
            &AgentRuntimeConfig::default(),
        )
        .unwrap();
        assert_eq!(result["notes_read"], 3);
        assert_eq!(result["measured_repetitions"], 2);
        let samples = result["samples"].as_array().unwrap();
        assert_eq!(samples.len(), 2);
        for sample in samples {
            let sum = sample["warm_legacy_ms"].as_f64().unwrap()
                + sample["warm_depth_1_ms"].as_f64().unwrap()
                + sample["warm_depth_2_ms"].as_f64().unwrap()
                + sample["warm_depth_3_ms"].as_f64().unwrap();
            assert!((sample["shadow_four_calls_ms"].as_f64().unwrap() - sum).abs() < 1e-9);
        }
        assert!(
            result["summary"]["shadow_four_calls"]["p50_ms"]
                .as_f64()
                .is_some()
        );
        assert!(
            result["summary"]["warm_legacy"]["mean_ms_per_note"]
                .as_f64()
                .is_some()
        );
    }
}
