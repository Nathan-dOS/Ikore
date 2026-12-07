//! Layer 5 calibration (`5-Q6`), experimental Lines (`5-Q7`), scale (`5-Q10`), project-open
//! rebuild timing (`5-Q12` (5)), and Coordinate robustness mutations (`5-Q9`).

use super::metrics::{percentile, score};
use super::scale::{Mutation, Scale};
use super::search::{EmbeddingSetup, SkyBuild, SkyScope, SkySearch};
use super::{Corpus, Question, Result, data, vault};
use ikore_core::{
    AppCore, AppCoreDependencies, AppPaths, persistence_service::CreateProjectRequest,
};
use ikore_sky::coordinates::{
    CoordinateSpec, CoordinateState, default_coordinates_config, resolve_coordinate,
};
use ikore_sky::index::{
    compute_sky_metrics, open_sky_index, pinned_embedding_model, rebuild_index,
    sky_index_artifact_paths,
};
use ikore_sky::observatory::ConstellationId;
use ikore_sky::search::{
    LineWeightTable, QueryEmbeddings, QueryVector, SearchConfig, SearchQuery, SearchRequest,
    SearchSource, default_search_config, embed_search_queries, line_weights_for_stage,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

const PROJECT_ID: &str = "sky-bench";
const BRANCH: &str = "main";
const HEAD: &str = "bench-head";

const CANDIDATE_DECLARED_TYPES: &[&str] = &[
    "implements",
    "depends-on",
    "configures",
    "reads",
    "writes",
    "emits",
    "consumes",
    "exposes",
    "decided-by",
    "supersedes",
    "part-of",
    "risks",
];

/// Splits questions into fixed calibration (odd 1-based positions) and control (even 1-based
/// positions) halves by category, sorted by ID (`5-Q6`).
pub fn split_calibration_control(questions: &[Question]) -> (Vec<String>, Vec<String>) {
    let mut by_cat: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for q in questions {
        by_cat
            .entry(q.category.as_str())
            .or_default()
            .push(q.id.as_str());
    }
    let mut calibration = Vec::new();
    let mut control = Vec::new();
    for ids in by_cat.values_mut() {
        ids.sort_unstable();
        for (idx, id) in ids.iter().enumerate() {
            if idx % 2 == 0 {
                calibration.push((*id).to_owned());
            } else {
                control.push((*id).to_owned());
            }
        }
    }
    calibration.sort();
    control.sort();
    (calibration, control)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalibratedWeights {
    pub default: LineWeightTable,
    pub stage_test: LineWeightTable,
    pub stage_contract: LineWeightTable,
}

impl Default for CalibratedWeights {
    fn default() -> Self {
        Self {
            default: line_weights_for_stage(None),
            stage_test: line_weights_for_stage(Some("Test")),
            stage_contract: line_weights_for_stage(Some("Contract")),
        }
    }
}

impl CalibratedWeights {
    pub fn for_stage(&self, stage: &str) -> LineWeightTable {
        match stage {
            "Test" => self.stage_test.clone(),
            "Contract" => self.stage_contract.clone(),
            _ => self.default.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalibrationConfig {
    pub search: SearchConfig,
    pub weights: CalibratedWeights,
}

impl Default for CalibrationConfig {
    fn default() -> Self {
        Self {
            search: default_search_config(),
            weights: CalibratedWeights::default(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct EvalMetrics {
    pub questions: usize,
    pub answerable: usize,
    pub unanswered: usize,
    pub a_recall_10: f64,
    pub a_recall_all: f64,
    pub a_precision: f64,
    pub a_tokens_per_hit: f64,
    pub a_p95_ms: f64,
    pub a_search_only_recall_10: f64,
    pub a_search_only_precision: f64,
    pub b_recall_10: f64,
    pub b_recall_all: f64,
    pub b_precision: f64,
    pub b_correct_refusal: f64,
    pub b_p95_ms: f64,
}

/// Strict `5-Q6` acceptance rule for one coordinate step.
pub fn accept_calibration_step(base: &EvalMetrics, cand: &EvalMetrics) -> bool {
    let recall_all_ok = cand.a_recall_all >= base.a_recall_all - 0.01 - 1e-12;
    let tokens_ok = cand.a_tokens_per_hit <= base.a_tokens_per_hit * 1.05 + 1e-9;
    let p95_ok = cand.a_p95_ms <= base.a_p95_ms * 1.10 + 1e-9;
    let scope_b_ok = cand.b_recall_10 >= base.b_recall_10 - 0.02 - 1e-12;
    if !(recall_all_ok && tokens_ok && p95_ok && scope_b_ok) {
        return false;
    }
    let recall_gain = cand.a_recall_10 - base.a_recall_10;
    let prec_gain = cand.a_precision - base.a_precision;
    recall_gain >= 0.01 - 1e-12 || (recall_gain.abs() <= 0.005 + 1e-12 && prec_gain >= 0.01 - 1e-12)
}

/// Control-half overfitting guard (`5-Q6`): returns true if final parameters must be reverted.
pub fn control_half_shows_overfitting(prov: &EvalMetrics, final_m: &EvalMetrics) -> bool {
    final_m.a_recall_10 < prov.a_recall_10 - 0.01 - 1e-12
        || final_m.a_precision < prov.a_precision - 0.01 - 1e-12
}

fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        0.0
    } else {
        xs.iter().sum::<f64>() / xs.len() as f64
    }
}

fn eval_questions(
    mode: &mut SkySearch,
    corpus: &Corpus,
    indices: &[usize],
    q_vecs: &[(QueryEmbeddings, f64)],
    cal: &CalibrationConfig,
    reps: usize,
) -> Result<EvalMetrics> {
    mode.set_config(cal.search.clone());
    let mut a_r10 = Vec::new();
    let mut a_rall = Vec::new();
    let mut a_prec = Vec::new();
    let mut a_tph = Vec::new();
    let mut a_so_r10 = Vec::new();
    let mut a_so_prec = Vec::new();
    let mut b_r10 = Vec::new();
    let mut b_rall = Vec::new();
    let mut b_prec = Vec::new();
    let mut b_ref = Vec::new();
    let mut a_p95s = Vec::new();
    let mut b_p95s = Vec::new();
    let mut answerable = 0usize;
    let mut unanswered = 0usize;

    for rep in 0..reps.max(1) {
        let mut a_lat = Vec::with_capacity(indices.len());
        let mut b_lat = Vec::with_capacity(indices.len());
        for &idx in indices {
            let q = &corpus.questions[idx];
            let (vecs, embed_ms) = &q_vecs[idx];
            let w_a = cal.weights.for_stage(&q.stage);
            let t0 = Instant::now();
            let res_a = mode.execute_with_vectors_and_weights(
                q,
                SkyScope::FeatureStage,
                vecs,
                *embed_ms,
                t0,
                mode.strict_no_degradation,
                Some(w_a),
            )?;
            a_lat.push(*embed_ms + res_a.delivery.latency_ms);

            let t1 = Instant::now();
            let res_b = mode.execute_with_vectors_and_weights(
                q,
                SkyScope::Project,
                vecs,
                *embed_ms,
                t1,
                mode.strict_no_degradation,
                Some(cal.weights.default.clone()),
            )?;
            b_lat.push(*embed_ms + res_b.delivery.latency_ms);

            if rep == 0 {
                if q.required_facts.is_empty() {
                    unanswered += 1;
                } else {
                    answerable += 1;
                }
                let sa = score(q, &corpus.facts, &res_a.delivery);
                if let Some(v) = sa["recall_10"].as_f64() {
                    a_r10.push(v);
                }
                if let Some(v) = sa["recall_all"].as_f64() {
                    a_rall.push(v);
                }
                if let Some(v) = sa["context_precision"].as_f64() {
                    a_prec.push(v);
                }
                if let Some(v) = sa["tokens_per_hit"].as_f64() {
                    a_tph.push(v);
                }
                if let Some(so) = &res_a.search_only {
                    let sso = score(q, &corpus.facts, so);
                    if let Some(v) = sso["recall_10"].as_f64() {
                        a_so_r10.push(v);
                    }
                    if let Some(v) = sso["context_precision"].as_f64() {
                        a_so_prec.push(v);
                    }
                }
                let sb = score(q, &corpus.facts, &res_b.delivery);
                if let Some(v) = sb["recall_10"].as_f64() {
                    b_r10.push(v);
                }
                if let Some(v) = sb["recall_all"].as_f64() {
                    b_rall.push(v);
                }
                if let Some(v) = sb["context_precision"].as_f64() {
                    b_prec.push(v);
                }
                if let Some(v) = sb["correct_refusal"].as_bool() {
                    b_ref.push(f64::from(u8::from(v)));
                }
            }
        }
        a_p95s.push(percentile(&a_lat, 95).unwrap_or(0.0));
        b_p95s.push(percentile(&b_lat, 95).unwrap_or(0.0));
    }

    Ok(EvalMetrics {
        questions: indices.len(),
        answerable,
        unanswered,
        a_recall_10: mean(&a_r10),
        a_recall_all: mean(&a_rall),
        a_precision: mean(&a_prec),
        a_tokens_per_hit: mean(&a_tph),
        a_p95_ms: percentile(&a_p95s, 50).unwrap_or(0.0),
        a_search_only_recall_10: mean(&a_so_r10),
        a_search_only_precision: mean(&a_so_prec),
        b_recall_10: mean(&b_r10),
        b_recall_all: mean(&b_rall),
        b_precision: mean(&b_prec),
        b_correct_refusal: mean(&b_ref),
        b_p95_ms: percentile(&b_p95s, 50).unwrap_or(0.0),
    })
}

fn clone_source_with_lines(
    base: &SkySearch,
    repo_root: &Path,
    edges: &[(String, Option<String>, String, &str)],
) -> Result<(tempfile::TempDir, SkySearch)> {
    let dir = tempfile::tempdir()?;
    let src_paths =
        sky_index_artifact_paths(base._data.path(), PROJECT_ID).map_err(|e| format!("{e:?}"))?;
    let dst_paths =
        sky_index_artifact_paths(dir.path(), PROJECT_ID).map_err(|e| format!("{e:?}"))?;
    // Copy main SQLite file (checkpoint WAL first so main file is complete).
    {
        let conn = Connection::open(&src_paths[0])?;
        let _: (i64, i64, i64) = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    }
    if let Some(parent) = dst_paths[0].parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(&src_paths[0], &dst_paths[0])?;

    {
        let mut conn = Connection::open(&dst_paths[0])?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM lines WHERE branch_ref = ?1 AND from_generation = ?2",
            params![base.generation.branch_ref, base.generation.seq],
        )?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO lines(source_constellation, source_star, target_constellation, type, branch_ref, from_generation)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (src_con, src_star, dst_con, ty) in edges {
                stmt.execute(params![
                    src_con,
                    src_star,
                    dst_con,
                    ty,
                    base.generation.branch_ref,
                    base.generation.seq
                ])?;
            }
        }
        let constellations: Vec<ConstellationId> = tx
            .prepare(
                "SELECT id FROM constellations WHERE branch_ref = ?1 AND from_generation <= ?2 AND (to_generation IS NULL OR to_generation > ?2)",
            )?
            .query_map(params![base.generation.branch_ref, base.generation.seq], |r| {
                r.get(0).map(ConstellationId)
            })?
            .collect::<rusqlite::Result<_>>()?;
        let pair_edges: Vec<(ConstellationId, ConstellationId)> = edges
            .iter()
            .map(|(s, _, d, _)| (ConstellationId(s.clone()), ConstellationId(d.clone())))
            .collect();
        let searchable: usize = tx.query_row(
            "SELECT count(*) FROM stars WHERE branch_ref = ?1 AND from_generation <= ?2 AND (to_generation IS NULL OR to_generation > ?2) AND state IN ('verified','unverified','pending','stale')",
            params![base.generation.branch_ref, base.generation.seq],
            |r| r.get(0),
        )?;
        let m = compute_sky_metrics(&constellations, &pair_edges, searchable);
        tx.execute(
            "UPDATE sky_metrics SET unique_lines=?1, mean_degree=?2, median_degree=?3, p95_degree=?4, max_degree=?5 WHERE generation_seq=?6",
            params![
                pair_edges.len(),
                m.mean_degree,
                m.median_degree,
                m.p95_degree,
                m.max_degree,
                base.generation.seq
            ],
        )?;
        tx.commit()?;
    }

    let handle = open_sky_index(dir.path(), PROJECT_ID).map_err(|e| format!("{e:?}"))?;
    let source = SearchSource::load(
        &handle,
        &base.generation,
        Some(repo_root.to_path_buf()),
        Vec::new(),
        Vec::new(),
    )
    .map_err(|e| format!("{e:?}"))?;

    let dummy_root = tempfile::tempdir()?;
    let dummy_data = tempfile::tempdir()?;
    let cloned = SkySearch {
        _root: dummy_root,
        _data: dummy_data,
        handle,
        generation: base.generation.clone(),
        source,
        star_to_fact: base.star_to_fact.clone(),
        constellation_ids: base.constellation_ids.clone(),
        config: base.config.clone(),
        ablations: base.ablations,
        provider: Box::new(ikore_sky::search::HashingEmbeddingProvider::new()),
        strict_no_degradation: base.strict_no_degradation,
        index_ms: 0.0,
        db_bytes: 0,
        model_digest: base.model_digest.clone(),
    };
    Ok((dir, cloned))
}

fn collect_co_changed_constellation_edges(
    corpus: &Corpus,
) -> Result<(Vec<(String, String)>, usize)> {
    let git_root = tempfile::tempdir()?;
    vault::materialize(git_root.path())?;
    let mut file_to_cons: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in &corpus.facts {
        if let Some(c) = &f.code {
            let cid = vault::id("con", &f.constellation.path);
            file_to_cons.entry(c.path.clone()).or_default().insert(cid);
        }
    }
    let out = Command::new("git")
        .current_dir(git_root.path())
        .args(["log", "--name-only", "--format=format:---COMMIT---"])
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "git log failed for co-changed derivation: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut commit_count = 0usize;
    let mut current_files: Vec<String> = Vec::new();
    let mut pairs: BTreeSet<(String, String)> = BTreeSet::new();
    let mut flush = |files: &mut Vec<String>| {
        if files.len() >= 2 {
            let mut cons: BTreeSet<String> = BTreeSet::new();
            for file in files.iter() {
                if let Some(cs) = file_to_cons.get(file) {
                    cons.extend(cs.iter().cloned());
                }
            }
            let list: Vec<String> = cons.into_iter().collect();
            for i in 0..list.len() {
                for j in 0..list.len() {
                    if i != j {
                        pairs.insert((list[i].clone(), list[j].clone()));
                    }
                }
            }
        }
        files.clear();
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "---COMMIT---" {
            flush(&mut current_files);
            commit_count += 1;
        } else if !trimmed.is_empty() {
            current_files.push(trimmed.replace('\\', "/"));
        }
    }
    flush(&mut current_files);
    Ok((pairs.into_iter().collect(), commit_count))
}

type DerivedEdgePair = (String, String);
type BrownfieldConstellationEdges = (Vec<DerivedEdgePair>, Vec<DerivedEdgePair>, Value);

fn collect_brownfield_constellation_edges(corpus: &Corpus) -> Result<BrownfieldConstellationEdges> {
    let workspace = tempfile::tempdir()?;
    vault::materialize(workspace.path())?;
    let data_dir = tempfile::tempdir()?;

    let mut file_to_cons: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for f in &corpus.facts {
        if let Some(c) = &f.code {
            let cid = vault::id("con", &f.constellation.path);
            file_to_cons
                .entry(c.path.replace('\\', "/"))
                .or_default()
                .insert(cid);
        }
    }

    let rt = tokio::runtime::Runtime::new()?;
    let (calls, imports, diag) = rt.block_on(async {
        let core = AppCore::initialize_with_dependencies(
            AppPaths::from_data_dir(data_dir.path()),
            tokio::runtime::Handle::current(),
            AppCoreDependencies::default(),
        )
        .map_err(|e| format!("AppCore init failed: {e:?}"))?;
        let service = core.persistence();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Sky L5 Brownfield Lines".into()),
            })
            .map_err(|e| format!("{e:?}"))?
            .project;
        service
            .set_brownfield_onboarding_consent(&project.id, true)
            .map_err(|e| format!("{e:?}"))?;
        let _ = service
            .enqueue_brownfield_mapping(&project.id)
            .map_err(|e| format!("{e:?}"))?;

        let deadline = Instant::now() + Duration::from_secs(60);
        let mut final_state = "pending".to_owned();
        while Instant::now() < deadline {
            let db = Connection::open(service.database_path()).map_err(|e| format!("{e:?}"))?;
            let state: Option<String> = db
                .query_row(
                    "SELECT state FROM brownfield_resolution_state WHERE project_id = ?1",
                    [&project.id],
                    |r| r.get(0),
                )
                .ok();
            let pending_jobs: i64 = db
                .query_row(
                    "SELECT count(*) FROM jobs WHERE project_id = ?1 AND kind IN ('brownfield_map','brownfield_resolve') AND status IN ('pending','running')",
                    [&project.id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if let Some(s) = state {
                final_state = s;
                if matches!(final_state.as_str(), "complete" | "partial" | "failed")
                    && pending_jobs == 0
                {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        let db = Connection::open(service.database_path()).map_err(|e| format!("{e:?}"))?;
        let mut call_edges = BTreeSet::new();
        let mut import_edges = BTreeSet::new();
        let mut raw_calls = 0usize;
        let mut raw_imports = 0usize;
        let mut total_edges = 0usize;
        let mut stmt = db
            .prepare(
                "SELECT source_path, destination_path, relation, resolution
                 FROM brownfield_edges WHERE project_id = ?1",
            )
            .map_err(|e| format!("{e:?}"))?;
        let rows = stmt
            .query_map([&project.id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| format!("{e:?}"))?;
        for row in rows {
            let (src, dst, rel, res) = row.map_err(|e| format!("{e:?}"))?;
            total_edges += 1;
            if res != "resolved" {
                continue;
            }
            let Some(dst_path) = dst else { continue };
            let src_norm = src.replace('\\', "/");
            let dst_norm = dst_path.replace('\\', "/");
            if rel == "call" {
                raw_calls += 1;
            } else if rel == "import" || rel == "reexport" {
                raw_imports += 1;
            } else {
                continue;
            }
            if let (Some(src_cons), Some(dst_cons)) =
                (file_to_cons.get(&src_norm), file_to_cons.get(&dst_norm))
            {
                for sc in src_cons {
                    for dc in dst_cons {
                        if sc != dc {
                            if rel == "call" {
                                call_edges.insert((sc.clone(), dc.clone()));
                            } else {
                                import_edges.insert((sc.clone(), dc.clone()));
                            }
                        }
                    }
                }
            }
        }
        drop(stmt);
        drop(db);
        core.shutdown().await;
        let diag = json!({
            "resolution_state": final_state,
            "total_brownfield_edges": total_edges,
            "resolved_call_edges": raw_calls,
            "resolved_import_edges": raw_imports,
            "mapped_call_constellation_edges": call_edges.len(),
            "mapped_import_constellation_edges": import_edges.len(),
        });
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((
            call_edges.into_iter().collect::<Vec<_>>(),
            import_edges.into_iter().collect::<Vec<_>>(),
            diag,
        ))
    })?;
    Ok((calls, imports, diag))
}

/// Runs full `5-Q6` calibration + `5-Q7` Lines evaluation with `setup` (real Ollama in production
/// runs, deterministic in unit tests). Raw trials are written to `raw_trials_path`.
pub fn run_calibration_and_lines(
    corpus: &Corpus,
    setup: EmbeddingSetup,
    raw_trials_path: &Path,
    run_derived: bool,
) -> Result<Value> {
    let mut mode = match SkySearch::prepare_frozen(corpus, setup)? {
        SkyBuild::Ready(mode) => mode,
        SkyBuild::Blocked(blocked) => {
            return Err(format!("paired corpus blocked: {:?}", blocked.blocked_by).into());
        }
    };

    // Precompute real query vectors once (5-Q6: embeddings do not depend on search parameters).
    let mut q_vecs: Vec<(QueryEmbeddings, f64)> = Vec::with_capacity(corpus.questions.len());
    for q in &corpus.questions {
        let req = SearchRequest {
            queries: vec![SearchQuery::Project {
                query: q.text.clone(),
            }],
        };
        let t0 = Instant::now();
        let vecs = embed_search_queries(&req, Some(mode.provider.as_mut()))
            .map_err(|e| format!("{e:?}"))?;
        let embed_ms = t0.elapsed().as_secs_f64() * 1_000.0;
        if mode.strict_no_degradation
            && vecs
                .vectors()
                .iter()
                .any(|v| matches!(v, QueryVector::Unavailable))
        {
            return Err(format!("Ollama query embedding unavailable on {}", q.id).into());
        }
        q_vecs.push((vecs, embed_ms));
    }

    let (cal_ids, ctl_ids) = split_calibration_control(&corpus.questions);
    let cal_set: HashSet<&str> = cal_ids.iter().map(String::as_str).collect();
    let ctl_set: HashSet<&str> = ctl_ids.iter().map(String::as_str).collect();
    let cal_indices: Vec<usize> = corpus
        .questions
        .iter()
        .enumerate()
        .filter(|(_, q)| cal_set.contains(q.id.as_str()))
        .map(|(i, _)| i)
        .collect();
    let ctl_indices: Vec<usize> = corpus
        .questions
        .iter()
        .enumerate()
        .filter(|(_, q)| ctl_set.contains(q.id.as_str()))
        .map(|(i, _)| i)
        .collect();
    let cal_test_indices: Vec<usize> = cal_indices
        .iter()
        .copied()
        .filter(|&i| corpus.questions[i].stage == "Test")
        .collect();
    let cal_contract_indices: Vec<usize> = cal_indices
        .iter()
        .copied()
        .filter(|&i| corpus.questions[i].stage == "Contract")
        .collect();

    let provisional = CalibrationConfig::default();
    let prov_cal = eval_questions(&mut mode, corpus, &cal_indices, &q_vecs, &provisional, 1)?;
    eprintln!(
        "sky-calibrate baseline (cal): R@10={:.4} R@all={:.4} prec={:.4} tok/hit={:.1} p95={:.1}ms",
        prov_cal.a_recall_10,
        prov_cal.a_recall_all,
        prov_cal.a_precision,
        prov_cal.a_tokens_per_hit,
        prov_cal.a_p95_ms
    );

    let mut current = provisional.clone();
    let mut current_metrics = prov_cal.clone();
    let mut trials: Vec<Value> = Vec::new();
    let mut changes: Vec<Value> = Vec::new();

    for pass in 1..=2 {
        eprintln!("sky-calibrate starting pass {pass}/2...");
        // Helper closure macro-style via explicit loops for exact 5-Q6 order:
        macro_rules! sweep_coord {
            ($name:expr, $vals:expr, $subset:expr, $setter:expr) => {{
                let base_metrics = if $subset.len() == cal_indices.len() {
                    current_metrics.clone()
                } else {
                    eval_questions(&mut mode, corpus, $subset, &q_vecs, &current, 1)?
                };
                let mut best: Option<(CalibrationConfig, EvalMetrics, String)> = None;
                for val in $vals {
                    let mut cand_cfg = current.clone();
                    $setter(&mut cand_cfg, val);
                    let cand_m = eval_questions(&mut mode, corpus, $subset, &q_vecs, &cand_cfg, 1)?;
                    let accepted = accept_calibration_step(&base_metrics, &cand_m);
                    trials.push(json!({
                        "pass": pass,
                        "parameter": $name,
                        "candidate": format!("{val:?}"),
                        "subset_questions": $subset.len(),
                        "accepted_candidate": accepted,
                        "metrics": cand_m,
                    }));
                    if accepted {
                        let better = match &best {
                            None => true,
                            Some((_, bm, _)) => (
                                cand_m.a_recall_10,
                                cand_m.a_precision,
                                -cand_m.a_tokens_per_hit,
                            ) > (bm.a_recall_10, bm.a_precision, -bm.a_tokens_per_hit),
                        };
                        if better {
                            best = Some((cand_cfg, cand_m, format!("{val:?}")));
                        }
                    }
                }
                if let Some((best_cfg, best_m, label)) = best {
                    eprintln!(
                        "sky-calibrate pass {pass} ACCEPTED {} = {label} (R@10 {:.4}->{:.4}, prec {:.4}->{:.4}, tok/hit {:.1}->{:.1})",
                        $name,
                        base_metrics.a_recall_10,
                        best_m.a_recall_10,
                        base_metrics.a_precision,
                        best_m.a_precision,
                        base_metrics.a_tokens_per_hit,
                        best_m.a_tokens_per_hit
                    );
                    changes.push(json!({
                        "pass": pass,
                        "parameter": $name,
                        "chosen": label,
                        "before": base_metrics,
                        "after": best_m,
                    }));
                    current = best_cfg;
                    current_metrics = if $subset.len() == cal_indices.len() {
                        best_m
                    } else {
                        eval_questions(&mut mode, corpus, &cal_indices, &q_vecs, &current, 1)?
                    };
                }
            }};
        }

        // Exact 5-Q6 order (seeds fixed at 3 per C4):
        sweep_coord!(
            "absolute_cosine_nomic",
            [0.25_f64, 0.30, 0.35, 0.40, 0.45],
            &cal_indices,
            |c: &mut CalibrationConfig, v: f64| c.search.absolute_cosine_nomic = v
        );
        sweep_coord!(
            "relative_cut",
            [0.70_f64, 0.75, 0.80, 0.85, 0.90],
            &cal_indices,
            |c: &mut CalibrationConfig, v: f64| c.search.relative_cut = v
        );
        sweep_coord!(
            "max_stars",
            [8_usize, 10, 12, 16, 20],
            &cal_indices,
            |c: &mut CalibrationConfig, v: usize| c.search.max_stars = v
        );
        sweep_coord!(
            "title_boost",
            [0.0_f64, 0.025, 0.05, 0.10],
            &cal_indices,
            |c: &mut CalibrationConfig, v: f64| c.search.title_boost = v
        );
        sweep_coord!(
            "rrf_k",
            [30_usize, 60, 90],
            &cal_indices,
            |c: &mut CalibrationConfig, v: usize| c.search.rrf_k = v
        );
        sweep_coord!(
            "neighbor_min_cosine",
            [0.20_f64, 0.25, 0.30, 0.35, 0.40],
            &cal_indices,
            |c: &mut CalibrationConfig, v: f64| c.search.neighbor_min_cosine = v
        );
        sweep_coord!(
            "depth_decay",
            [0.35_f64, 0.50, 0.65],
            &cal_indices,
            |c: &mut CalibrationConfig, v: f64| c.search.depth_decay = v
        );
        sweep_coord!(
            "backlink_factor",
            [0.40_f64, 0.60, 0.80],
            &cal_indices,
            |c: &mut CalibrationConfig, v: f64| c.search.backlink_factor = v
        );
        sweep_coord!(
            "initial_feature_stars",
            [8_usize, 12, 16],
            &cal_indices,
            |c: &mut CalibrationConfig, v: usize| c.search.initial_feature_stars = v
        );

        // 5-Q7 base Line weights (default map + stage.Test + stage.Contract).
        let w_grid = [0.3_f64, 0.5, 0.7, 0.9, 1.0];
        sweep_coord!(
            "line_weights.default.contracts",
            w_grid,
            &cal_indices,
            |c: &mut CalibrationConfig, v: f64| c.weights.default.contracts = v
        );
        sweep_coord!(
            "line_weights.default.tested_by",
            w_grid,
            &cal_indices,
            |c: &mut CalibrationConfig, v: f64| c.weights.default.tested_by = v
        );
        sweep_coord!(
            "line_weights.default.affects",
            w_grid,
            &cal_indices,
            |c: &mut CalibrationConfig, v: f64| c.weights.default.affects = v
        );
        sweep_coord!(
            "line_weights.default.link",
            w_grid,
            &cal_indices,
            |c: &mut CalibrationConfig, v: f64| c.weights.default.link = v
        );
        if !cal_test_indices.is_empty() {
            sweep_coord!(
                "line_weights.stage_test.contracts",
                w_grid,
                &cal_test_indices,
                |c: &mut CalibrationConfig, v: f64| c.weights.stage_test.contracts = v
            );
            sweep_coord!(
                "line_weights.stage_test.tested_by",
                w_grid,
                &cal_test_indices,
                |c: &mut CalibrationConfig, v: f64| c.weights.stage_test.tested_by = v
            );
            sweep_coord!(
                "line_weights.stage_test.affects",
                w_grid,
                &cal_test_indices,
                |c: &mut CalibrationConfig, v: f64| c.weights.stage_test.affects = v
            );
            sweep_coord!(
                "line_weights.stage_test.link",
                w_grid,
                &cal_test_indices,
                |c: &mut CalibrationConfig, v: f64| c.weights.stage_test.link = v
            );
        }
        if !cal_contract_indices.is_empty() {
            sweep_coord!(
                "line_weights.stage_contract.contracts",
                w_grid,
                &cal_contract_indices,
                |c: &mut CalibrationConfig, v: f64| c.weights.stage_contract.contracts = v
            );
            sweep_coord!(
                "line_weights.stage_contract.tested_by",
                w_grid,
                &cal_contract_indices,
                |c: &mut CalibrationConfig, v: f64| c.weights.stage_contract.tested_by = v
            );
            sweep_coord!(
                "line_weights.stage_contract.affects",
                w_grid,
                &cal_contract_indices,
                |c: &mut CalibrationConfig, v: f64| c.weights.stage_contract.affects = v
            );
            sweep_coord!(
                "line_weights.stage_contract.link",
                w_grid,
                &cal_contract_indices,
                |c: &mut CalibrationConfig, v: f64| c.weights.stage_contract.link = v
            );
        }
    }

    // Control-half validation ONCE after calibration completes (5-Q6).
    let prov_ctl = eval_questions(&mut mode, corpus, &ctl_indices, &q_vecs, &provisional, 1)?;
    let cand_ctl = eval_questions(&mut mode, corpus, &ctl_indices, &q_vecs, &current, 1)?;
    let overfitting = control_half_shows_overfitting(&prov_ctl, &cand_ctl);
    eprintln!(
        "sky-calibrate control half: prov R@10={:.4} prec={:.4}, cand R@10={:.4} prec={:.4}, overfitting={overfitting}",
        prov_ctl.a_recall_10, prov_ctl.a_precision, cand_ctl.a_recall_10, cand_ctl.a_precision
    );
    let final_cfg = if overfitting {
        provisional.clone()
    } else {
        current.clone()
    };
    let final_cal = if overfitting {
        prov_cal.clone()
    } else {
        current_metrics.clone()
    };
    let final_ctl = if overfitting {
        prov_ctl.clone()
    } else {
        cand_ctl.clone()
    };

    // --- 5-Q7 experimental Line types (benchmark-only SQLite clones, reusing exact embeddings) ---
    let fact_con: HashMap<&str, String> = corpus
        .facts
        .iter()
        .map(|f| (f.id.as_str(), vault::id("con", &f.constellation.path)))
        .collect();
    let mut base4_edges: Vec<(String, Option<String>, String, &str)> = Vec::new();
    let mut base4_seen: BTreeSet<(String, String, &str)> = BTreeSet::new();
    for f in &corpus.facts {
        let src_con = vault::id("con", &f.constellation.path);
        let src_star = vault::id("star", &f.id);
        for rel in &f.relations {
            let base_ty = match rel.r#type.as_str() {
                "contracts" => "contracts",
                "tested-by" => "tested-by",
                "affects" => "affects",
                "link" => "link",
                _ => continue,
            };
            if let Some(dst_con) = fact_con.get(rel.target.as_str())
                && base4_seen.insert((src_con.clone(), dst_con.clone(), base_ty))
            {
                base4_edges.push((
                    src_con.clone(),
                    Some(src_star.clone()),
                    dst_con.clone(),
                    base_ty,
                ));
            }
        }
    }

    let (_base4_dir, mut base4_mode) =
        clone_source_with_lines(&mode, mode._root.path(), &base4_edges)?;
    let mut base4_by_link_w: BTreeMap<String, (EvalMetrics, EvalMetrics)> = BTreeMap::new();
    for w in [0.3_f64, 0.5, 0.7] {
        let mut wcfg = final_cfg.clone();
        wcfg.weights.default.link = w;
        wcfg.weights.stage_test.link = w;
        wcfg.weights.stage_contract.link = w;
        let m_cal = eval_questions(&mut base4_mode, corpus, &cal_indices, &q_vecs, &wcfg, 1)?;
        let m_ctl = eval_questions(&mut base4_mode, corpus, &ctl_indices, &q_vecs, &wcfg, 1)?;
        base4_by_link_w.insert(format!("{w:.1}"), (m_cal, m_ctl));
    }

    let mut declared_candidates_out = Vec::new();
    for &cand_ty in CANDIDATE_DECLARED_TYPES {
        let mut edges = base4_edges.clone();
        let mut added = 0usize;
        let mut seen = BTreeSet::new();
        for f in &corpus.facts {
            let src_con = vault::id("con", &f.constellation.path);
            let src_star = vault::id("star", &f.id);
            for rel in &f.relations {
                if rel.r#type != cand_ty {
                    continue;
                }
                if let Some(dst_con) = fact_con.get(rel.target.as_str())
                    && seen.insert((src_con.clone(), dst_con.clone()))
                {
                    edges.push((
                        src_con.clone(),
                        Some(src_star.clone()),
                        dst_con.clone(),
                        "link",
                    ));
                    added += 1;
                }
            }
        }
        let (_tmp_dir, mut cand_mode) = clone_source_with_lines(&mode, mode._root.path(), &edges)?;
        let mut per_weight = Vec::new();
        let mut passes_entry = false;
        for w in [0.3_f64, 0.5, 0.7] {
            let mut wcfg = final_cfg.clone();
            wcfg.weights.default.link = w;
            wcfg.weights.stage_test.link = w;
            wcfg.weights.stage_contract.link = w;
            let m_cal = eval_questions(&mut cand_mode, corpus, &cal_indices, &q_vecs, &wcfg, 1)?;
            let m_ctl = eval_questions(&mut cand_mode, corpus, &ctl_indices, &q_vecs, &wcfg, 1)?;
            let (b_cal, b_ctl) = &base4_by_link_w[&format!("{w:.1}")];
            let cal_gain = (m_cal.a_recall_10 - b_cal.a_recall_10 >= 0.01 - 1e-12
                || m_cal.a_precision - b_cal.a_precision >= 0.01 - 1e-12)
                && m_cal.a_p95_ms <= b_cal.a_p95_ms * 1.10 + 1e-9;
            let ctl_gain = (m_ctl.a_recall_10 - b_ctl.a_recall_10 >= 0.01 - 1e-12
                || m_ctl.a_precision - b_ctl.a_precision >= 0.01 - 1e-12)
                && m_ctl.a_p95_ms <= b_ctl.a_p95_ms * 1.10 + 1e-9;
            if cal_gain && ctl_gain {
                passes_entry = true;
            }
            per_weight.push(json!({
                "weight": w,
                "cal": m_cal,
                "ctl": m_ctl,
                "delta_cal_r10_pp": (m_cal.a_recall_10 - b_cal.a_recall_10) * 100.0,
                "delta_cal_prec_pp": (m_cal.a_precision - b_cal.a_precision) * 100.0,
                "delta_ctl_r10_pp": (m_ctl.a_recall_10 - b_ctl.a_recall_10) * 100.0,
                "delta_ctl_prec_pp": (m_ctl.a_precision - b_ctl.a_precision) * 100.0,
                "passes_both_halves": cal_gain && ctl_gain,
            }));
        }
        declared_candidates_out.push(json!({
            "type": cand_ty,
            "modeled_as": "link",
            "added_edges": added,
            "passes_5_q7_entry": passes_entry,
            "weights": per_weight,
        }));
    }

    let mut derived_out = Vec::new();
    if run_derived {
        let eval_derived =
            |name: &str, pairs: Vec<(String, String)>, meta: Value| -> Result<Value> {
                if pairs.is_empty() {
                    return Ok(json!({
                        "type": name,
                        "status": "measured_zero_edges",
                        "added_edges": 0,
                        "passes_5_q7_entry": false,
                        "meta": meta,
                        "weights": [],
                    }));
                }
                let mut edges = base4_edges.clone();
                let added = pairs.len();
                for (sc, dc) in pairs {
                    edges.push((sc, None, dc, "link"));
                }
                let (_tmp_dir, mut cand_mode) =
                    clone_source_with_lines(&mode, mode._root.path(), &edges)?;
                let mut per_weight = Vec::new();
                let mut passes_entry = false;
                for w in [0.3_f64, 0.5, 0.7] {
                    let mut wcfg = final_cfg.clone();
                    wcfg.weights.default.link = w;
                    wcfg.weights.stage_test.link = w;
                    wcfg.weights.stage_contract.link = w;
                    let m_cal =
                        eval_questions(&mut cand_mode, corpus, &cal_indices, &q_vecs, &wcfg, 1)?;
                    let m_ctl =
                        eval_questions(&mut cand_mode, corpus, &ctl_indices, &q_vecs, &wcfg, 1)?;
                    let (b_cal, b_ctl) = &base4_by_link_w[&format!("{w:.1}")];
                    let cal_gain = (m_cal.a_recall_10 - b_cal.a_recall_10 >= 0.01 - 1e-12
                        || m_cal.a_precision - b_cal.a_precision >= 0.01 - 1e-12)
                        && m_cal.a_p95_ms <= b_cal.a_p95_ms * 1.10 + 1e-9;
                    let ctl_gain = (m_ctl.a_recall_10 - b_ctl.a_recall_10 >= 0.01 - 1e-12
                        || m_ctl.a_precision - b_ctl.a_precision >= 0.01 - 1e-12)
                        && m_ctl.a_p95_ms <= b_ctl.a_p95_ms * 1.10 + 1e-9;
                    if cal_gain && ctl_gain {
                        passes_entry = true;
                    }
                    per_weight.push(json!({
                        "weight": w,
                        "cal": m_cal,
                        "ctl": m_ctl,
                        "delta_cal_r10_pp": (m_cal.a_recall_10 - b_cal.a_recall_10) * 100.0,
                        "delta_cal_prec_pp": (m_cal.a_precision - b_cal.a_precision) * 100.0,
                        "delta_ctl_r10_pp": (m_ctl.a_recall_10 - b_ctl.a_recall_10) * 100.0,
                        "delta_ctl_prec_pp": (m_ctl.a_precision - b_ctl.a_precision) * 100.0,
                        "passes_both_halves": cal_gain && ctl_gain,
                    }));
                }
                Ok(json!({
                    "type": name,
                    "status": "measured",
                    "modeled_as": "link",
                    "added_edges": added,
                    "passes_5_q7_entry": passes_entry,
                    "meta": meta,
                    "weights": per_weight,
                }))
            };

        let (co_edges, commit_count) = collect_co_changed_constellation_edges(corpus)?;
        derived_out.push(eval_derived(
            "co-changed",
            co_edges,
            json!({ "git_commits": commit_count }),
        )?);
        let (call_edges, import_edges, bf_diag) = collect_brownfield_constellation_edges(corpus)?;
        derived_out.push(eval_derived("calls", call_edges, bf_diag.clone())?);
        derived_out.push(eval_derived("imports", import_edges, bf_diag)?);
    }

    if let Some(parent) = raw_trials_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(
        raw_trials_path,
        serde_json::to_vec_pretty(&json!({ "trials": trials }))?,
    )?;

    Ok(json!({
        "decision": ["5-Q6", "5-Q7"],
        "model_digest": mode.model_digest(),
        "split": {
            "rule": "group by category, sort by question ID, 1-based odd -> calibration, even -> control",
            "calibration_count": cal_ids.len(),
            "control_count": ctl_ids.len(),
            "calibration_ids": cal_ids,
            "control_ids": ctl_ids,
        },
        "provisional": {
            "config": provisional,
            "calibration_half": prov_cal,
            "control_half": prov_ctl,
        },
        "coordinate_descent": {
            "passes": 2,
            "total_trials": trials.len(),
            "raw_trials_file": raw_trials_path.to_string_lossy(),
            "accepted_changes": changes,
            "candidate_config": current,
            "candidate_calibration_half": current_metrics,
            "candidate_control_half": cand_ctl,
            "reverted_due_to_overfitting": overfitting,
        },
        "final": {
            "config": final_cfg,
            "calibration_half": final_cal,
            "control_half": final_ctl,
            "changed_from_provisional": final_cfg != provisional,
        },
        "experimental_lines_5_q7": {
            "approximation": "Added candidate/derived edges as LineType::Link on benchmark-only SQLite clones over the 4-base-type graph, keeping embeddings identical.",
            "base4_edge_count": base4_edges.len(),
            "base4_by_link_weight": base4_by_link_w,
            "declared_candidates": declared_candidates_out,
            "derived_candidates": derived_out,
        },
    }))
}

/// Runs `5-Q10` scale benchmark (`N = 100, 1000, 10000`) with real Ollama + `5-Q12` (5)
/// project-open rebuild latency + HNSW vs exact scan overlap at `N = 10,000` (59,998 Stars).
pub fn run_scale_real(config: SearchConfig, note_counts: &[usize]) -> Result<Value> {
    let configs: Vec<Scale> = data("scale.yaml")?;
    let mut results = Vec::new();

    for &n in note_counts {
        let scale_cfg = configs
            .iter()
            .find(|c| c.notes == n)
            .ok_or_else(|| format!("scale config N={n} not found"))?;
        let generated = scale_cfg.generate()?;
        let root = tempfile::tempdir()?;
        generated.render(root.path())?;

        // Measure 5-Q12 (5) project-open rebuild latency (5 runs of rebuild_index + SearchSource::load
        // on a fresh index handle, no embeddings needed for structural rebuild timing).
        let mut open_rebuild_ms = Vec::new();
        {
            let tmp_idx = tempfile::tempdir()?;
            let mut h = open_sky_index(tmp_idx.path(), PROJECT_ID).map_err(|e| format!("{e:?}"))?;
            for _ in 0..5 {
                let t0 = Instant::now();
                let g = rebuild_index(&mut h, root.path(), BRANCH, HEAD)
                    .map_err(|e| format!("{e:?}"))?;
                let _s =
                    SearchSource::load(&h, &g, Some(root.path().to_path_buf()), vec![], vec![])
                        .map_err(|e| format!("{e:?}"))?;
                open_rebuild_ms.push(t0.elapsed().as_secs_f64() * 1_000.0);
            }
        }

        // Full real Ollama indexing & search measurement.
        let setup = EmbeddingSetup::ollama_pinned()?;
        let mut mode = match SkySearch::prepare_in(root, &generated, setup)? {
            SkyBuild::Ready(mode) => mode,
            SkyBuild::Blocked(b) => {
                return Err(format!("scale N={n} blocked: {:?}", b.blocked_by).into());
            }
        };
        mode.set_config(config.clone());

        // Warmup (1 pass over the 3 district questions, discarded).
        for q in &generated.questions {
            let _ = mode.retrieve_scoped(q, SkyScope::FeatureStage)?;
            let _ = mode.retrieve_scoped(q, SkyScope::Project)?;
        }

        // 5 measured rounds per scope.
        let mut a_lat = Vec::new();
        let mut b_lat = Vec::new();
        let mut a_r10 = Vec::new();
        let mut b_r10 = Vec::new();
        let mut a_prec = Vec::new();
        let mut b_prec = Vec::new();
        let mut strategies_a = BTreeSet::new();
        let mut strategies_b = BTreeSet::new();
        for _ in 0..5 {
            for q in &generated.questions {
                let ra = mode.retrieve_scoped(q, SkyScope::FeatureStage)?;
                strategies_a.insert(ra.delivery.strategy.clone());
                a_lat.push(ra.delivery.latency_ms);
                let sa = score(q, &generated.facts, &ra.delivery);
                if let Some(v) = sa["recall_10"].as_f64() {
                    a_r10.push(v);
                }
                if let Some(v) = sa["context_precision"].as_f64() {
                    a_prec.push(v);
                }

                let rb = mode.retrieve_scoped(q, SkyScope::Project)?;
                strategies_b.insert(rb.delivery.strategy.clone());
                b_lat.push(rb.delivery.latency_ms);
                let sb = score(q, &generated.facts, &rb.delivery);
                if let Some(v) = sb["recall_10"].as_f64() {
                    b_r10.push(v);
                }
                if let Some(v) = sb["context_precision"].as_f64() {
                    b_prec.push(v);
                }
            }
        }

        // At N >= 10_000 (> 50,000 Stars -> HNSW active), measure HNSW vs exact scan overlap (5-Q10).
        let hnsw_check = if mode.star_count() > config.flat_exact_max_stars {
            let mut probe_questions = generated.questions.clone();
            let stride = (n / 20).max(1);
            for d in (0..n).step_by(stride).take(20) {
                let id = format!("HNSW-{d}");
                if !probe_questions
                    .iter()
                    .any(|q| q.feature == format!("district{d:05}"))
                {
                    probe_questions.push(Question {
                        id,
                        text: format!("When are outbound shipments reviewed in district {d}?"),
                        required_facts: vec![format!("S{d:05}-0")],
                        expected_location: None,
                        feature: format!("district{d:05}"),
                        stage: "SPECIFICATION".into(),
                        category: "behavior".into(),
                        chain: vec![],
                        names_feature: true,
                    });
                }
            }
            let mut probe_vecs = Vec::with_capacity(probe_questions.len());
            for q in &probe_questions {
                let req = SearchRequest {
                    queries: vec![SearchQuery::Project {
                        query: q.text.clone(),
                    }],
                };
                let vecs = embed_search_queries(&req, Some(mode.provider.as_mut()))
                    .map_err(|e| format!("{e:?}"))?;
                probe_vecs.push(vecs);
            }

            let eval_overlap = |mode: &mut SkySearch, ef_search: usize| -> Result<Value> {
                let mut hnsw_cfg = config.clone();
                hnsw_cfg.hnsw_ef_search = ef_search;
                let mut exact_cfg = config.clone();
                exact_cfg.flat_exact_max_stars = mode.star_count() + 1_000;

                let mut overlaps = Vec::new();
                let mut hnsw_ms = Vec::new();
                let mut exact_ms = Vec::new();
                let mut hnsw_strats = BTreeSet::new();
                let mut exact_strats = BTreeSet::new();
                for (q, vecs) in probe_questions.iter().zip(&probe_vecs) {
                    mode.set_config(hnsw_cfg.clone());
                    let t0 = Instant::now();
                    let h = mode.execute_with_vectors(q, SkyScope::Project, vecs, 0.0, t0, true)?;
                    hnsw_ms.push(h.delivery.latency_ms);
                    hnsw_strats.insert(h.delivery.strategy.clone());

                    mode.set_config(exact_cfg.clone());
                    let t1 = Instant::now();
                    let e = mode.execute_with_vectors(q, SkyScope::Project, vecs, 0.0, t1, true)?;
                    exact_ms.push(e.delivery.latency_ms);
                    exact_strats.insert(e.delivery.strategy.clone());

                    let hs: HashSet<&String> = h.facts_in_order.iter().collect();
                    let es: HashSet<&String> = e.facts_in_order.iter().collect();
                    let denom = es.len().max(1) as f64;
                    let shared = hs.intersection(&es).count() as f64;
                    overlaps.push(shared / denom);
                }
                Ok(json!({
                    "ef_search": ef_search,
                    "queries": probe_questions.len(),
                    "mean_overlap": mean(&overlaps),
                    "min_overlap": overlaps.iter().copied().reduce(f64::min),
                    "hnsw_in_memory_p50_ms": percentile(&hnsw_ms, 50),
                    "hnsw_in_memory_p95_ms": percentile(&hnsw_ms, 95),
                    "exact_in_memory_p50_ms": percentile(&exact_ms, 50),
                    "exact_in_memory_p95_ms": percentile(&exact_ms, 95),
                    "hnsw_strategies": hnsw_strats,
                    "exact_strategies": exact_strats,
                }))
            };

            let default_256 = eval_overlap(&mut mode, config.hnsw_ef_search)?;
            let overlap_256 = default_256["mean_overlap"].as_f64().unwrap_or(0.0);
            let tested_512 = if overlap_256 < 0.95 {
                Some(eval_overlap(&mut mode, 512)?)
            } else {
                None
            };
            Some(json!({
                "default": default_256,
                "ef_search_512": tested_512,
            }))
        } else {
            None
        };

        results.push(json!({
            "notes": n,
            "stars": mode.star_count(),
            "model_digest": mode.model_digest(),
            "index_ms": mode.index_ms(),
            "db_bytes": mode.db_bytes(),
            "open_rebuild_5_q12_5": {
                "samples_ms": open_rebuild_ms,
                "p50_ms": percentile(&open_rebuild_ms, 50),
                "p95_ms": percentile(&open_rebuild_ms, 95),
                "exceeds_2s_threshold": percentile(&open_rebuild_ms, 95).unwrap_or(0.0) > 2_000.0,
            },
            "scope_a": {
                "samples": a_lat.len(),
                "strategies": strategies_a,
                "recall_10_mean": mean(&a_r10),
                "context_precision_mean": mean(&a_prec),
                "p50_ms": percentile(&a_lat, 50),
                "p95_ms": percentile(&a_lat, 95),
            },
            "scope_b": {
                "samples": b_lat.len(),
                "strategies": strategies_b,
                "recall_10_mean": mean(&b_r10),
                "context_precision_mean": mean(&b_prec),
                "p50_ms": percentile(&b_lat, 50),
                "p95_ms": percentile(&b_lat, 95),
            },
            "hnsw_vs_exact": hnsw_check,
        }));
        eprintln!(
            "Completed Sky scale N={n} ({} Stars): index={:.1}s, open_p95={:.1}ms, scope_a p50={:.1}ms p95={:.1}ms R@10={:.4}",
            generated.facts.len(),
            results.last().unwrap()["index_ms"].as_f64().unwrap_or(0.0) / 1000.0,
            results.last().unwrap()["open_rebuild_5_q12_5"]["p95_ms"]
                .as_f64()
                .unwrap_or(0.0),
            percentile(&a_lat, 50).unwrap_or(0.0),
            percentile(&a_lat, 95).unwrap_or(0.0),
            mean(&a_r10),
        );
    }

    Ok(json!({
        "decision": ["5-Q10", "5-Q12(5)"],
        "model": pinned_embedding_model().tag,
        "config": config,
        "scales": results,
    }))
}

/// Runs all 61 `mutations.yaml` robustness cases against real Sky Coordinates (`5-Q9`, `C40`).
pub fn run_mutations(corpus: &Corpus) -> Result<Value> {
    let dir = tempfile::tempdir()?;
    vault::materialize(dir.path())?;
    let paired = corpus.prepare_paired(dir.path())?;
    let paired_by_id: HashMap<&str, &super::Fact> = paired
        .corpus
        .facts
        .iter()
        .map(|f| (f.id.as_str(), f))
        .collect();
    let cases: Vec<Mutation> = data("mutations.yaml")?;
    let cfg = default_coordinates_config();

    let mut rows = Vec::with_capacity(cases.len());
    let mut total_correct = 0usize;
    let mut total_wrong = 0usize;
    let mut total_stale = 0usize;
    let mut expected_stale = 0usize;
    let mut legacy_correct = 0usize;
    let mut stage2_recoverable_stale = 0usize;
    let mut by_lang: BTreeMap<String, [usize; 4]> = BTreeMap::new(); // [n, correct, wrong, stale]
    let mut by_op: BTreeMap<String, [usize; 4]> = BTreeMap::new();

    for m in &cases {
        let fact = paired_by_id
            .get(m.fact.as_str())
            .ok_or_else(|| format!("missing mutation fact {}", m.fact))?;
        let code = fact
            .code
            .as_ref()
            .ok_or_else(|| format!("mutation fact {} has no code coordinate", m.fact))?;

        m.apply(dir.path())?;

        let spec = CoordinateSpec::Concrete {
            path: code.path.clone(),
            symbol: code.symbol.clone(),
            fp: code.fp.clone(),
        };
        let resolved = resolve_coordinate(dir.path(), &spec, &cfg).map_err(|e| format!("{e:?}"))?;

        let exp_state = m.expected["state"].as_str().unwrap_or_default();
        let exp_line = m.expected["line"].as_u64().map(|l| l as u32);
        let exp_sym = m.expected["resolved_symbol"].as_str();
        let actual_state = match resolved.state {
            CoordinateState::Verified => "verified",
            CoordinateState::Stale => "stale",
            CoordinateState::Pending => "pending",
            CoordinateState::Unverified => "unverified",
        };
        if exp_state == "stale" {
            expected_stale += 1;
        }
        if m.legacy_file_correct {
            legacy_correct += 1;
        }

        let (classification, symbol_matches, ts_signature_refinement) = match resolved.state {
            CoordinateState::Verified => {
                let line_ok = exp_state == "verified" && resolved.line == exp_line;
                let exact_sym =
                    exp_sym.is_none_or(|s| resolved.resolved_symbol.as_deref() == Some(s));
                // Layer 2 frozen mutations.yaml omits TypeScript parameter-type signatures (CO-R05,
                // same 5-Q1 (i) pattern as F0090/F0186); track those transparently alongside exact matches.
                let ts_sig_match = !exact_sym
                    && (code.path.ends_with(".ts") || code.path.ends_with(".tsx"))
                    && exp_sym.is_some_and(|exp| {
                        !exp.contains('(')
                            && resolved
                                .resolved_symbol
                                .as_deref()
                                .is_some_and(|act| act.starts_with(&format!("{exp}(")))
                    });
                let sym_ok = exact_sym || ts_sig_match;
                if line_ok && sym_ok {
                    total_correct += 1;
                    ("correct_relocation", true, ts_sig_match)
                } else {
                    total_wrong += 1;
                    ("wrong_relocation", sym_ok, false)
                }
            }
            CoordinateState::Stale => {
                total_stale += 1;
                ("stale", exp_state == "stale", false)
            }
            _ => {
                total_wrong += 1;
                ("wrong_relocation", false, false)
            }
        };

        // C40 accounting: a `stale` case is potentially recoverable by Stage-2 locators when the
        // target file still exists and the operation was a refactor/rename/move-in-file or dynamic
        // construct (whereas cross-file `move` or `edit_fp` / `delete` is NOT a locator issue).
        let stage2_candidate = resolved.state == CoordinateState::Stale
            && !matches!(
                m.operation.as_str(),
                "move" | "delete" | "edit_fp" | "rewrite_fp"
            )
            && dir.path().join(&code.path).is_file()
            && resolved.suggested_fp.is_none();
        if stage2_candidate {
            stage2_recoverable_stale += 1;
        }

        for bucket in [
            by_lang.entry(m.language.clone()).or_default(),
            by_op.entry(m.operation.clone()).or_default(),
        ] {
            bucket[0] += 1;
            match classification {
                "correct_relocation" => bucket[1] += 1,
                "wrong_relocation" => bucket[2] += 1,
                "stale" => bucket[3] += 1,
                _ => {}
            }
        }

        rows.push(json!({
            "id": m.id,
            "fact": m.fact,
            "star": m.star,
            "language": m.language,
            "operation": m.operation,
            "path": code.path,
            "expected": m.expected,
            "actual": {
                "state": actual_state,
                "line": resolved.line,
                "resolved_symbol": resolved.resolved_symbol,
                "pending_symbol_update": resolved.pending_symbol_update,
                "has_suggested_fp": resolved.suggested_fp.is_some(),
            },
            "classification": classification,
            "matches_expected_state": actual_state == exp_state,
            "symbol_matches": symbol_matches,
            "ts_stage1_signature_refinement": ts_signature_refinement,
            "legacy_file_correct": m.legacy_file_correct,
            "stage2_locator_recoverable": stage2_candidate,
        }));

        // Restore mutated file(s) back to clean mock-repo state.
        let fixture = super::fixtures().join("mock-repo").join(&code.path);
        fs::copy(fixture, dir.path().join(&code.path))?;
        if m.operation == "move"
            && let Some(target) = m
                .patch
                .lines()
                .find_map(|l| l.strip_prefix("+++ b/").filter(|p| *p != code.path))
        {
            let created = dir.path().join(target);
            if created.exists() {
                fs::remove_file(created)?;
            }
        }
    }

    let fmt_table = |map: &BTreeMap<String, [usize; 4]>| -> Value {
        let mut out = serde_json::Map::new();
        for (k, v) in map {
            out.insert(
                k.clone(),
                json!({ "n": v[0], "correct_relocation": v[1], "wrong_relocation": v[2], "stale": v[3] }),
            );
        }
        Value::Object(out)
    };

    Ok(json!({
        "decision": ["5-Q9", "C40"],
        "total": cases.len(),
        "correct_relocation": total_correct,
        "wrong_relocation": total_wrong,
        "stale": total_stale,
        "expected_stale": expected_stale,
        "legacy_file_correct_count": legacy_correct,
        "stage2_locator_recoverable_stale": stage2_recoverable_stale,
        "acceptance_zero_wrong_relocations": total_wrong == 0,
        "by_language": fmt_table(&by_lang),
        "by_operation": fmt_table(&by_op),
        "rows": rows,
    }))
}

#[derive(Deserialize)]
struct PulsationTask {
    feature: String,
    description: String,
    contract: String,
    source: String,
    test_name: String,
}

#[derive(Clone, Serialize)]
struct PulsationTurn {
    stage: String,
    transport: &'static str,
    input_tokens: usize,
    output_tokens: usize,
}

/// Runs a single `pulsations.yaml` feature task end-to-end on the current Sky host (`5-Q15`, `2.5`)
/// with `cli_fixture` bridge, real paired Observatory, and real Ollama embeddings, mirroring
/// Legacy's `pulsation-task` runner for same-window paired comparison.
pub fn run_sky_pulsation_feature(corpus: &Corpus, feature: &str) -> Result<Value> {
    use crate::{ScriptedHttpServer, ScriptedResponse, pulsation_benchmark};
    use ikore_core::persistence_service::{
        ApplyHitlDecisionRequest, CancelPulsationJobsRequest, CreatePulsationRequest, HitlDecision,
        RiskAcknowledgement,
    };
    use ikore_core::sky_host::app::sky_app;
    use ikore_core::sky_host::ollama::{OLLAMA_BASE_URL, OllamaEmbeddingProvider};
    use ikore_sky::index::{WordPieceTokenCounter, reconcile_pending_embeddings};
    use std::sync::{Arc, Mutex};

    let tasks: Vec<PulsationTask> = data("pulsations.yaml")?;
    let task = tasks
        .into_iter()
        .find(|t| t.feature == feature)
        .ok_or_else(|| format!("unknown pulsation feature: {feature}"))?;

    let workspace = tempfile::tempdir()?;
    vault::materialize_with_history(workspace.path(), false)?;
    let paired = corpus.prepare_paired(workspace.path())?;
    paired.corpus.render(workspace.path())?;

    let data_dir = tempfile::tempdir()?;
    let rt = tokio::runtime::Runtime::new()?;
    let core = AppCore::initialize_with_dependencies(
        AppPaths::from_data_dir(data_dir.path()),
        rt.handle().clone(),
        AppCoreDependencies {
            credentials: Arc::new(crate::MemoryCredentialStore::default()),
            ..Default::default()
        },
    )
    .map_err(|e| format!("AppCore init failed: {e:?}"))?;
    let service = core.persistence();
    service
        .update_preparation_settings(ikore_core::orchestration::PreparationSettings {
            preparation_enabled: false,
            learning_enabled: false,
            ..Default::default()
        })
        .map_err(|e| format!("{e:?}"))?;

    let ws_str = workspace.path().to_string_lossy().into_owned();
    core.open_workspace(ikore_core::workspace_service::OpenWorkspaceRequest {
        path: ws_str.clone(),
    })
    .map_err(|e| format!("open_workspace failed: {e:?}"))?;
    let project = service
        .ensure_project_for_workspace(
            ikore_core::persistence_service::EnsureProjectForWorkspaceRequest {
                workspace_path: ws_str,
                preferred_name: Some(format!("Sky L5 pulse {}", task.feature)),
            },
        )
        .map_err(|e| format!("{e:?}"))?
        .project
        .id;

    // Wait for async project-open rebuild (`5-Q12` (5)) and reconcile real Ollama embeddings once
    // before the pulsation runs so the initial feature package (`SS-R17`) and Sky search run on
    // the real indexed Observatory.
    let sky = sky_app(service.database_path());
    sky.attach_persistence(service.clone());
    let _ = sky.wait_for_project_indexing(&project, Duration::from_secs(30));
    sky.ensure_project(&project, workspace.path())
        .map_err(|e| format!("Sky ensure_project failed: {e:?}"))?;
    {
        let binding = sky
            .transport()
            .tools()
            .binding(&project)
            .map_err(|e| format!("Sky binding missing: {e:?}"))?;
        let generation = binding.generation();
        let mut provider =
            OllamaEmbeddingProvider::new(OLLAMA_BASE_URL, pinned_embedding_model().tag)
                .map_err(|e| format!("Ollama provider init failed: {e:?}"))?;
        reconcile_pending_embeddings(
            binding.handle(),
            &generation,
            &pinned_embedding_model(),
            &mut WordPieceTokenCounter,
            &mut provider,
        )
        .map_err(|e| format!("Sky embedding sync failed: {e:?}"))?;
        sky.transport()
            .tools()
            .publish_generation(&project, &generation)
            .map_err(|e| format!("Sky generation publish failed: {e:?}"))?;
    }

    let turns: Arc<Mutex<Vec<PulsationTurn>>> = Arc::new(Mutex::new(Vec::new()));
    let observed = turns.clone();
    let lane = task.feature.clone();
    let source = fs::read_to_string(workspace.path().join(&task.source))?;
    let (_, regression) = source
        .rsplit_once("#[test]")
        .ok_or("missing fixture regression")?;
    if !regression.contains(&format!("fn {}()", task.test_name)) {
        return Err("fixture test label is stale".into());
    }
    let mut regression_imports = format!("use parcel_clearinghouse::{lane}::*;\n");
    for line in source.lines().filter(|l| l.starts_with("use crate::")) {
        regression_imports.push_str(&line.replace("crate::", "parcel_clearinghouse::"));
        regression_imports.push('\n');
    }
    let test_text = format!(
        "{regression_imports}\n#[test]{}",
        regression.replace("crate::", "parcel_clearinghouse::")
    );
    let contract = task.contract.clone();
    let server = ScriptedHttpServer::respond_with(move |request| {
        let body: Value = serde_json::from_str(&request.body).unwrap();
        let messages = body["messages"].as_array().unwrap();
        let prompt = messages
            .iter()
            .filter_map(|m| m["content"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let stage = prompt
            .lines()
            .find_map(|l| l.strip_prefix("- stage: "))
            .unwrap_or("unknown");
        let artifact = match stage {
            "Code" => {
                json!({"name":"Operator workflow","kind":"code","relativePath":format!("docs/{lane}-workflow.md"),"content":format!("# {lane} workflow\n\n{contract}\n")})
            }
            "Test" => {
                json!({"name":"Workflow regression","kind":"test","relativePath":format!("tests/{lane}_workflow.rs"),"content":test_text})
            }
            "Contract" => {
                json!({"name":"Workflow contract","kind":"contract","relativePath":null,"content":contract})
            }
            "Integrator" => {
                json!({"name":"Integration report","kind":"integration_report","relativePath":null,"content":format!("Checked the {lane} guide against the workflow regression.")})
            }
            _ => {
                json!({"name":"Parcel workflow","kind":"specification","relativePath":null,"content":contract})
            }
        };
        let reply = json!({
            "outputLanguage": "en",
            "summary": "Parcel workflow review",
            "statusUpdate": if matches!(stage, "Intake" | "Code") { "advance" } else { "checkpoint_ready" },
            "notes": [],
            "artifacts": if stage == "Intake" { vec![] } else { vec![artifact] }
        });
        let content = reply.to_string();
        let input = body["bridge"]["stdin_chars"]
            .as_u64()
            .map_or(prompt.chars().count(), |n| n as usize)
            .div_ceil(4);
        let output = content.chars().count().div_ceil(4);
        observed.lock().unwrap().push(PulsationTurn {
            stage: stage.into(),
            transport: if body["bridge"].is_object() {
                "cli_fixture"
            } else {
                "loopback_api"
            },
            input_tokens: input,
            output_tokens: output,
        });
        let model = body["model"].as_str().unwrap_or("gpt-4.1-mini");
        ScriptedResponse::json(
            200,
            json!({
                "model": model,
                "choices": [{"message": {"content": content}, "finish_reason": "stop"}],
                "usage": {"prompt_tokens": input, "completion_tokens": output}
            })
            .to_string(),
        )
    });

    pulsation_benchmark::configure_loopback(service, &server);
    pulsation_benchmark::force_api_direct(service, &project);
    let db = Connection::open(service.database_path())?;
    let fixture = std::env::current_exe()?
        .parent()
        .and_then(Path::parent)
        .ok_or("missing Cargo profile")?
        .join(format!("cli_fixture{}", std::env::consts::EXE_SUFFIX));
    if !fixture.is_file() {
        return Err("build the cli_fixture binary in the same Cargo profile".into());
    }
    for role in ["backend_agent", "test_agent"] {
        let args = json!([
            "--mode",
            "bridge",
            "--bridge-url",
            server.url("/v1/chat/completions"),
            "--fixture-model",
            "gpt-4.1-mini"
        ]);
        db.execute(
            "UPDATE cli_agent_configs SET execution_mode='cli_process',backend='custom',model='gpt-4.1-mini',custom_executable=?3,custom_args_json=?4,custom_risk_ack=1,version=version+1 WHERE project_id=?1 AND agent_role=?2",
            params![project, role, fixture.to_string_lossy(), args.to_string()],
        )?;
    }
    core.terminals()
        .repository()
        .ensure_project_configs(&project, false)
        .map_err(|e| format!("{e:?}"))?;

    let start = Instant::now();
    let pulse = service
        .create_pulsation(CreatePulsationRequest {
            project_id: project.clone(),
            feature_name: task.description.clone(),
        })
        .map_err(|e| format!("{e:?}"))?
        .pulsation
        .id;
    let terminal = loop {
        let (stage, status, checkpoint): (String, String, Option<String>) = db.query_row(
            "SELECT stage,status,(SELECT kind FROM checkpoints WHERE pulsation_id=p.id AND status='waiting' ORDER BY created_at DESC LIMIT 1) FROM pulsations p WHERE id=?1",
            [&pulse],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if status == "done" {
            break "done".to_owned();
        }
        if checkpoint.as_deref() == Some("artifact_review") {
            let review = service
                .get_hitl_checkpoint(&pulse)
                .map_err(|e| format!("{e:?}"))?;
            service
                .apply_hitl_decision_with_acknowledgements(
                    ApplyHitlDecisionRequest {
                        pulsation_id: pulse.clone(),
                        checkpoint_id: review.checkpoint_id,
                        expected_state_version: review.state_version,
                        feedback: None,
                        decision: HitlDecision::Approve,
                    },
                    None,
                    Some(RiskAcknowledgement {
                        reason: "Review of synthetic parcel workload.".into(),
                    }),
                )
                .map_err(|e| format!("{e:?}"))?;
            continue;
        }
        if let Some(kind) = checkpoint {
            break format!("{stage}/{kind}");
        }
        if status == "failed" || start.elapsed() > Duration::from_secs(180) {
            break format!("{stage}/{status}");
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let elapsed_ms = start.elapsed().as_secs_f64() * 1_000.0;
    let stages: Vec<Value> = db
        .prepare(
            "SELECT kind, (julianday(finished_at)-julianday(started_at))*86400000
             FROM jobs WHERE pulsation_id=?1 AND kind LIKE 'run_stage::%' ORDER BY created_at",
        )?
        .query_map([&pulse], |r| {
            Ok(json!({"stage": r.get::<_, String>(0)?, "elapsed_ms": r.get::<_, Option<f64>>(1)?}))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let succeeded = terminal == "done";
    if !succeeded {
        let reason: Option<String> = db.query_row(
            "SELECT group_concat(last_error) FROM jobs WHERE pulsation_id=?1",
            [&pulse],
            |r| r.get(0),
        )?;
        let _ = service.cancel_pulsation_jobs(CancelPulsationJobsRequest {
            pulsation_id: pulse,
        });
        rt.block_on(core.shutdown());
        return Err(format!("Sky fixture pulse stopped at {terminal}: {reason:?}").into());
    }
    let recorded = turns.lock().unwrap().clone();
    if !recorded.iter().any(|turn| turn.transport == "cli_fixture") {
        rt.block_on(core.shutdown());
        return Err("completed Sky fixture task without invoking cli_fixture bridge".into());
    }
    let sky_search_queries: i64 = db
        .query_row(
            "SELECT count(*) FROM sky_search_traces WHERE project_id=?1",
            [&project],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let sky_tool_uses: i64 = db
        .query_row(
            "SELECT count(*) FROM sky_tool_uses WHERE project_id=?1",
            [&project],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let cli_runs: Vec<Value> = db
        .prepare(
            "SELECT agent_role,backend,status,error_code,exit_code,observed_model FROM terminal_runs
             WHERE pulsation_id=?1 ORDER BY created_at",
        )?
        .query_map([&pulse], |r| {
            Ok(json!({
                "role": r.get::<_, String>(0)?,
                "backend": r.get::<_, String>(1)?,
                "status": r.get::<_, String>(2)?,
                "error_code": r.get::<_, Option<String>>(3)?,
                "exit_code": r.get::<_, Option<i32>>(4)?,
                "observed_model": r.get::<_, Option<String>>(5)?,
            }))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let input_tokens: usize = recorded.iter().map(|t| t.input_tokens).sum();
    let output_tokens: usize = recorded.iter().map(|t| t.output_tokens).sum();
    let row = json!({
        "system": "sky",
        "feature": task.feature,
        "project_id": project,
        "task": task.description,
        "success": succeeded,
        "endpoint": terminal,
        "elapsed_ms": elapsed_ms,
        "turns_count": recorded.len(),
        "sky_search_queries": sky_search_queries,
        "sky_tool_uses": sky_tool_uses,
        "input_tokens": input_tokens,
        "output_tokens": output_tokens,
        "total_tokens": input_tokens + output_tokens,
        "stages": stages,
        "turns": recorded,
        "cli_runs": cli_runs,
    });
    rt.block_on(core.shutdown());
    Ok(row)
}

/// Minimum `R0'` verified anchors required before real-repo replay acceptance counts (`5-Q22`, `5-Q23`).
pub const MIN_REAL_REPO_REPLAY_ANCHORS: usize = 20;
/// Minimum share of accepted code-anchored Stars that must carry concrete `verified` Coordinates (`5-Q23`).
pub const MIN_REAL_REPO_VERIFIED_CODE_SHARE: f64 = 0.80;

/// Three-valued acceptance verdict for real-repository qualification (`5-Q22`).
/// A criterion without minimum sample is reported as `not_exercised`, never `pass`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CriterionStatus {
    Pass,
    Fail,
    NotExercised,
}

/// Raw counts fed into [`evaluate_real_repo_acceptance`] (`5-Q22`, `5-Q23`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RealRepoAcceptanceInput {
    pub runs_executed: usize,
    pub total_accepted_stars: usize,
    pub accepted_code_stars: usize,
    pub accepted_code_stars_concrete_verified: usize,
    pub r0_verified_anchors: usize,
    pub commits_replayed: usize,
    pub replay_aborted: bool,
    pub total_wrong_relocations: usize,
    pub any_token_exposed: bool,
    pub any_residual_bridge: bool,
}

/// Evaluated real-repository acceptance report with no vacuous passes (`5-Q22`, `5-Q23`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RealRepoAcceptanceReport {
    pub min_replay_anchors: usize,
    pub min_verified_code_share: f64,
    pub verified_code_star_share: Option<f64>,
    pub at_least_one_real_run_with_accepted_stars: CriterionStatus,
    pub concrete_verified_coordinates_at_least_80_pct: CriterionStatus,
    pub replay_min_20_verified_anchors: CriterionStatus,
    pub zero_wrong_relocations_replay: CriterionStatus,
    pub zero_token_exposure: CriterionStatus,
    pub zero_residual_bridges: CriterionStatus,
    pub overall_status: CriterionStatus,
    pub pass: bool,
}

/// Evaluates `5-Q23` real-repository qualification criteria, classifying any criterion below its
/// minimum sample size as [`CriterionStatus::NotExercised`] instead of vacuous pass (`5-Q22`).
pub fn evaluate_real_repo_acceptance(input: &RealRepoAcceptanceInput) -> RealRepoAcceptanceReport {
    let at_least_one_real_run_with_accepted_stars = if input.runs_executed == 0 {
        CriterionStatus::NotExercised
    } else if input.total_accepted_stars > 0 {
        CriterionStatus::Pass
    } else {
        CriterionStatus::Fail
    };

    let (verified_code_star_share, concrete_verified_coordinates_at_least_80_pct) =
        if input.accepted_code_stars == 0 {
            (None, CriterionStatus::NotExercised)
        } else {
            let share = input.accepted_code_stars_concrete_verified as f64
                / input.accepted_code_stars as f64;
            let status = if input
                .accepted_code_stars_concrete_verified
                .saturating_mul(100)
                >= input.accepted_code_stars.saturating_mul(80)
            {
                CriterionStatus::Pass
            } else {
                CriterionStatus::Fail
            };
            (Some(share), status)
        };

    let has_replay_sample =
        input.r0_verified_anchors >= MIN_REAL_REPO_REPLAY_ANCHORS && input.commits_replayed > 0;

    let replay_min_20_verified_anchors = if !has_replay_sample {
        CriterionStatus::NotExercised
    } else if input.replay_aborted {
        CriterionStatus::Fail
    } else {
        CriterionStatus::Pass
    };

    let zero_wrong_relocations_replay = if input.total_wrong_relocations > 0 {
        CriterionStatus::Fail
    } else if !has_replay_sample {
        CriterionStatus::NotExercised
    } else if input.replay_aborted {
        CriterionStatus::Fail
    } else {
        CriterionStatus::Pass
    };

    let zero_token_exposure = if input.runs_executed == 0 {
        CriterionStatus::NotExercised
    } else if input.any_token_exposed {
        CriterionStatus::Fail
    } else {
        CriterionStatus::Pass
    };

    let zero_residual_bridges = if input.runs_executed == 0 {
        CriterionStatus::NotExercised
    } else if input.any_residual_bridge {
        CriterionStatus::Fail
    } else {
        CriterionStatus::Pass
    };

    let all = [
        at_least_one_real_run_with_accepted_stars,
        concrete_verified_coordinates_at_least_80_pct,
        replay_min_20_verified_anchors,
        zero_wrong_relocations_replay,
        zero_token_exposure,
        zero_residual_bridges,
    ];
    let overall_status = if all.contains(&CriterionStatus::Fail) {
        CriterionStatus::Fail
    } else if all.contains(&CriterionStatus::NotExercised) {
        CriterionStatus::NotExercised
    } else {
        CriterionStatus::Pass
    };

    RealRepoAcceptanceReport {
        min_replay_anchors: MIN_REAL_REPO_REPLAY_ANCHORS,
        min_verified_code_share: MIN_REAL_REPO_VERIFIED_CODE_SHARE,
        verified_code_star_share,
        at_least_one_real_run_with_accepted_stars,
        concrete_verified_coordinates_at_least_80_pct,
        replay_min_20_verified_anchors,
        zero_wrong_relocations_replay,
        zero_token_exposure,
        zero_residual_bridges,
        overall_status,
        pass: overall_status == CriterionStatus::Pass,
    }
}

/// Refusal-threshold sweep (`5-Q25`): evaluates `absolute_cosine.nomic` from `0.35` to `0.70` in
/// steps of `0.05` on all 144 frozen v2 questions in scopes `(a)` (package + search and
/// search-only) and `(b)` using cached query embeddings from a single embedding pass, WITHOUT
/// modifying the production default in `crates/ikore-sky/src/search/params.rs`.
pub fn run_refusal_curve(corpus: &Corpus, setup: EmbeddingSetup) -> Result<Value> {
    const THRESHOLDS: &[f64] = &[0.35, 0.40, 0.45, 0.50, 0.55, 0.60, 0.65, 0.70];
    let mut mode = match SkySearch::prepare_frozen(corpus, setup)? {
        SkyBuild::Ready(mode) => mode,
        SkyBuild::Blocked(blocked) => {
            return Err(format!("paired corpus blocked: {:?}", blocked.blocked_by).into());
        }
    };
    let mut q_vecs: Vec<(QueryEmbeddings, f64)> = Vec::with_capacity(corpus.questions.len());
    for q in &corpus.questions {
        let req = SearchRequest {
            queries: vec![SearchQuery::Project {
                query: q.text.clone(),
            }],
        };
        let t0 = Instant::now();
        let vecs = embed_search_queries(&req, Some(mode.provider.as_mut()))
            .map_err(|e| format!("{e:?}"))?;
        let embed_ms = t0.elapsed().as_secs_f64() * 1_000.0;
        if mode.strict_no_degradation
            && vecs
                .vectors()
                .iter()
                .any(|v| matches!(v, QueryVector::Unavailable))
        {
            return Err(format!("Ollama query embedding unavailable on {}", q.id).into());
        }
        q_vecs.push((vecs, embed_ms));
    }

    let base_cfg = default_search_config();
    let weights = CalibratedWeights::default();
    let summarize_scope = |rows: &[Value], empty_answerable: usize| -> Value {
        let mut r5 = Vec::new();
        let mut r10 = Vec::new();
        let mut rall = Vec::new();
        let mut mrr = Vec::new();
        let mut ndcg10 = Vec::new();
        let mut prec = Vec::new();
        let mut tph = Vec::new();
        let mut unans_refused = 0usize;
        let mut unans_total = 0usize;
        let mut unans_tokens = Vec::new();
        let mut unans_max_sim = Vec::new();
        for s in rows {
            if let Some(v) = s["recall_5"].as_f64() {
                r5.push(v);
            }
            if let Some(v) = s["recall_10"].as_f64() {
                r10.push(v);
            }
            if let Some(v) = s["recall_all"].as_f64() {
                rall.push(v);
            }
            if let Some(v) = s["mrr"].as_f64() {
                mrr.push(v);
            }
            if let Some(v) = s["ndcg_10"].as_f64() {
                ndcg10.push(v);
            }
            if let Some(v) = s["context_precision"].as_f64() {
                prec.push(v);
            }
            if let Some(v) = s["tokens_per_hit"].as_f64() {
                tph.push(v);
            }
            if let Some(refused) = s["correct_refusal"].as_bool() {
                unans_total += 1;
                if refused {
                    unans_refused += 1;
                }
                if let Some(tok) = s["unanswered_tokens"].as_u64() {
                    unans_tokens.push(tok as f64);
                }
                if let Some(sim) = s["max_delivered_similarity"].as_f64() {
                    unans_max_sim.push(sim);
                }
            }
        }
        let refusal_rate = if unans_total == 0 {
            0.0
        } else {
            unans_refused as f64 / unans_total as f64
        };
        json!({
            "answerable": r10.len(),
            "answerable_empty_deliveries": empty_answerable,
            "recall_5": mean(&r5),
            "recall_10": mean(&r10),
            "recall_all": mean(&rall),
            "mrr": mean(&mrr),
            "ndcg_10": mean(&ndcg10),
            "context_precision": mean(&prec),
            "tokens_per_hit": mean(&tph),
            "unanswered": unans_total,
            "correct_refusal_count": unans_refused,
            "correct_refusal_rate": refusal_rate,
            "unanswered_mean_tokens": mean(&unans_tokens),
            "unanswered_max_similarity_p50": percentile(&unans_max_sim, 50),
            "unanswered_max_similarity_p95": percentile(&unans_max_sim, 95),
        })
    };

    let mut points = Vec::with_capacity(THRESHOLDS.len());
    for &threshold in THRESHOLDS {
        let mut cfg = base_cfg.clone();
        cfg.absolute_cosine_nomic = threshold;
        mode.set_config(cfg);

        let mut rows_a = Vec::with_capacity(corpus.questions.len());
        let mut rows_a_so = Vec::with_capacity(corpus.questions.len());
        let mut rows_b = Vec::with_capacity(corpus.questions.len());
        let mut empty_a = 0usize;
        let mut empty_a_so = 0usize;
        let mut empty_b = 0usize;

        for (idx, q) in corpus.questions.iter().enumerate() {
            let (vecs, embed_ms) = &q_vecs[idx];
            let is_ans = !q.required_facts.is_empty();
            let w_a = weights.for_stage(&q.stage);
            let res_a = mode.execute_with_vectors_and_weights(
                q,
                SkyScope::FeatureStage,
                vecs,
                *embed_ms,
                Instant::now(),
                mode.strict_no_degradation,
                Some(w_a),
            )?;
            if is_ans && res_a.delivery.items.is_empty() {
                empty_a += 1;
            }
            rows_a.push(score(q, &corpus.facts, &res_a.delivery));
            if let Some(so) = &res_a.search_only {
                if is_ans && so.items.is_empty() {
                    empty_a_so += 1;
                }
                rows_a_so.push(score(q, &corpus.facts, so));
            }
            let res_b = mode.execute_with_vectors_and_weights(
                q,
                SkyScope::Project,
                vecs,
                *embed_ms,
                Instant::now(),
                mode.strict_no_degradation,
                Some(weights.default.clone()),
            )?;
            if is_ans && res_b.delivery.items.is_empty() {
                empty_b += 1;
            }
            rows_b.push(score(q, &corpus.facts, &res_b.delivery));
        }

        points.push(json!({
            "absolute_cosine_nomic": threshold,
            "is_production_default": (threshold - base_cfg.absolute_cosine_nomic).abs() < 1e-9,
            "scope_a_pkg_plus_search": summarize_scope(&rows_a, empty_a),
            "scope_a_search_only": summarize_scope(&rows_a_so, empty_a_so),
            "scope_b_project": summarize_scope(&rows_b, empty_b),
        }));
    }

    let pin = pinned_embedding_model();
    Ok(json!({
        "decision": "5-Q25",
        "production_default_unchanged": base_cfg.absolute_cosine_nomic,
        "model_ollama": pin.tag,
        "model_digest": pin.manifest_sha256,
        "questions_total": corpus.questions.len(),
        "embeddings_cached_single_pass": true,
        "thresholds": THRESHOLDS,
        "curve": points,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calibration_control_split_alternates_by_category_and_covers_all_144_questions() {
        let corpus = Corpus::load().unwrap();
        let (cal, ctl) = split_calibration_control(&corpus.questions);
        assert_eq!(cal.len() + ctl.len(), 144);
        let cal_set: HashSet<&str> = cal.iter().map(String::as_str).collect();
        let ctl_set: HashSet<&str> = ctl.iter().map(String::as_str).collect();
        assert!(cal_set.is_disjoint(&ctl_set));
        assert_eq!(cal.len(), 74);
        assert_eq!(ctl.len(), 70);
    }

    #[test]
    fn acceptance_and_overfitting_guards_follow_5_q6_thresholds() {
        let base = EvalMetrics {
            questions: 74,
            answerable: 62,
            unanswered: 12,
            a_recall_10: 0.90,
            a_recall_all: 0.95,
            a_precision: 0.06,
            a_tokens_per_hit: 800.0,
            a_p95_ms: 80.0,
            a_search_only_recall_10: 0.92,
            a_search_only_precision: 0.12,
            b_recall_10: 0.90,
            b_recall_all: 0.90,
            b_precision: 0.12,
            b_correct_refusal: 0.0,
            b_p95_ms: 80.0,
        };
        // +1.2 pp Recall@10 with all guards met -> accepted.
        let good = EvalMetrics {
            a_recall_10: 0.912,
            ..base.clone()
        };
        assert!(accept_calibration_step(&base, &good));
        // +1.5 pp precision with Recall@10 within ±0.5 pp -> accepted.
        let good_prec = EvalMetrics {
            a_recall_10: 0.896,
            a_precision: 0.075,
            ..base.clone()
        };
        assert!(accept_calibration_step(&base, &good_prec));
        // Tokens/hit up +6% -> rejected even if Recall@10 rises.
        let bad_tok = EvalMetrics {
            a_recall_10: 0.95,
            a_tokens_per_hit: 850.0,
            ..base.clone()
        };
        assert!(!accept_calibration_step(&base, &bad_tok));
        // Scope (b) Recall@10 drops 2.5 pp -> rejected.
        let bad_b = EvalMetrics {
            a_recall_10: 0.95,
            b_recall_10: 0.875,
            ..base.clone()
        };
        assert!(!accept_calibration_step(&base, &bad_b));

        // Control half losing > 1 pp in Recall@10 or precision triggers overfitting revert.
        let overfit = EvalMetrics {
            a_recall_10: 0.885,
            ..base.clone()
        };
        assert!(control_half_shows_overfitting(&base, &overfit));
        let ok_ctl = EvalMetrics {
            a_recall_10: 0.895,
            a_precision: 0.055,
            ..base.clone()
        };
        assert!(!control_half_shows_overfitting(&base, &ok_ctl));
    }

    #[test]
    fn mutations_robustness_has_zero_wrong_relocations_on_all_61_cases() {
        let corpus = Corpus::load().unwrap();
        let report = run_mutations(&corpus).unwrap();
        assert_eq!(report["total"], 61);
        assert_eq!(
            report["wrong_relocation"],
            0,
            "mutations must have zero wrong relocations: {}",
            serde_json::to_string_pretty(&report["rows"]).unwrap()
        );
    }

    #[test]
    fn derived_co_changed_edges_run_cleanly_on_mock_repo() {
        let corpus = Corpus::load().unwrap();
        let (co_edges, commits) = collect_co_changed_constellation_edges(&corpus).unwrap();
        assert!(
            commits > 0,
            "expected git commits in materialized mock repo"
        );
        assert!(
            !co_edges.is_empty(),
            "expected co-changed constellation edges across {commits} commits"
        );
    }

    #[test]
    fn real_repo_acceptance_marks_zero_and_undersampled_anchors_as_not_exercised() {
        // Reproduce the historical 2026-12-06 defect: 85 accepted Stars, 0 verified anchors (`5-Q22`).
        let zero_anchors = evaluate_real_repo_acceptance(&RealRepoAcceptanceInput {
            runs_executed: 5,
            total_accepted_stars: 85,
            accepted_code_stars: 84,
            accepted_code_stars_concrete_verified: 0,
            r0_verified_anchors: 0,
            commits_replayed: 4,
            replay_aborted: false,
            total_wrong_relocations: 0,
            any_token_exposed: false,
            any_residual_bridge: false,
        });
        assert!(!zero_anchors.pass);
        assert_eq!(zero_anchors.overall_status, CriterionStatus::Fail);
        assert_eq!(
            zero_anchors.concrete_verified_coordinates_at_least_80_pct,
            CriterionStatus::Fail
        );
        assert_eq!(
            zero_anchors.replay_min_20_verified_anchors,
            CriterionStatus::NotExercised
        );
        assert_eq!(
            zero_anchors.zero_wrong_relocations_replay,
            CriterionStatus::NotExercised
        );

        // Zero runs / zero stars / zero anchors -> overall `not_exercised`, never `pass`.
        let empty = evaluate_real_repo_acceptance(&RealRepoAcceptanceInput {
            runs_executed: 0,
            total_accepted_stars: 0,
            accepted_code_stars: 0,
            accepted_code_stars_concrete_verified: 0,
            r0_verified_anchors: 0,
            commits_replayed: 0,
            replay_aborted: false,
            total_wrong_relocations: 0,
            any_token_exposed: false,
            any_residual_bridge: false,
        });
        assert!(!empty.pass);
        assert_eq!(empty.overall_status, CriterionStatus::NotExercised);
        assert_eq!(empty.verified_code_star_share, None);
        assert_eq!(
            empty.zero_wrong_relocations_replay,
            CriterionStatus::NotExercised
        );
        assert_eq!(empty.zero_token_exposure, CriterionStatus::NotExercised);
        assert_eq!(empty.zero_residual_bridges, CriterionStatus::NotExercised);

        // 19 verified anchors (below the 20-anchor minimum) with 100% verified share -> `not_exercised`.
        let below_min = evaluate_real_repo_acceptance(&RealRepoAcceptanceInput {
            runs_executed: 2,
            total_accepted_stars: 19,
            accepted_code_stars: 19,
            accepted_code_stars_concrete_verified: 19,
            r0_verified_anchors: 19,
            commits_replayed: 10,
            replay_aborted: false,
            total_wrong_relocations: 0,
            any_token_exposed: false,
            any_residual_bridge: false,
        });
        assert!(!below_min.pass);
        assert_eq!(below_min.overall_status, CriterionStatus::NotExercised);
        assert_eq!(
            below_min.replay_min_20_verified_anchors,
            CriterionStatus::NotExercised
        );
        assert_eq!(
            below_min.zero_wrong_relocations_replay,
            CriterionStatus::NotExercised
        );

        // Exact boundary: 20 verified anchors out of 25 code stars (80%) and 0 wrong relocations -> `pass`.
        let passing = evaluate_real_repo_acceptance(&RealRepoAcceptanceInput {
            runs_executed: 2,
            total_accepted_stars: 26,
            accepted_code_stars: 25,
            accepted_code_stars_concrete_verified: 20,
            r0_verified_anchors: 20,
            commits_replayed: 38,
            replay_aborted: false,
            total_wrong_relocations: 0,
            any_token_exposed: false,
            any_residual_bridge: false,
        });
        assert!(passing.pass);
        assert_eq!(passing.overall_status, CriterionStatus::Pass);
        assert_eq!(passing.verified_code_star_share, Some(0.8));

        // Even with < 20 anchors, an actual wrong relocation must report `fail`, never `not_exercised`.
        let wrong_small = evaluate_real_repo_acceptance(&RealRepoAcceptanceInput {
            runs_executed: 1,
            total_accepted_stars: 5,
            accepted_code_stars: 5,
            accepted_code_stars_concrete_verified: 5,
            r0_verified_anchors: 5,
            commits_replayed: 3,
            replay_aborted: false,
            total_wrong_relocations: 1,
            any_token_exposed: false,
            any_residual_bridge: false,
        });
        assert!(!wrong_small.pass);
        assert_eq!(wrong_small.overall_status, CriterionStatus::Fail);
        assert_eq!(
            wrong_small.zero_wrong_relocations_replay,
            CriterionStatus::Fail
        );

        // Serialized JSON uses snake_case `not_exercised`.
        let serialized = serde_json::to_value(&empty).unwrap();
        assert_eq!(serialized["overall_status"], "not_exercised");
        assert_eq!(serialized["zero_wrong_relocations_replay"], "not_exercised");
        assert_eq!(serialized["pass"], false);
    }
}
