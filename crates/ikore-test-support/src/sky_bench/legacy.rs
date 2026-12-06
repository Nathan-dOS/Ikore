//! Legacy benchmark drives the same stage worker and graph/index paths as the app.
use super::{
    Corpus, MODEL, Question, Result, data,
    diagnosis::{RetrievalCondition, apply_condition, should_run_shadow_5s, stage_name_for_worker},
    experiments, fixtures, hash, materialize, metrics, scale,
};
use crate::{
    IsolatedTestEnvironment, MemoryCredentialStore, ScriptedHttpServer, pulsation_benchmark,
};
use ikore_core::{
    AppCore, AppCoreDependencies, AppPaths,
    agent_runtime::{self, AgentRuntimeConfig, ContextRetrievalTrace, StageExecutionInput},
    document_cache::SharedDocumentCache,
    embedding_service::{EmbeddingFuture, EmbeddingGateway, OllamaEmbeddingGateway},
    llm::{
        ConnectionId, GatewayFuture, LlmError, LlmErrorKind, LlmGateway, LlmRequest, LlmResponse,
        LlmUsage, ProviderId, RouteId,
    },
    persistence_service::{EnsureProjectForWorkspaceRequest, ReindexWorkspaceEmbeddingsRequest},
    workspace_service::OpenWorkspaceRequest,
};
use metrics::{Delivery, Item, Mode, RetrievalSystem, Snippet};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::runtime::Runtime;
use tokio_util::sync::CancellationToken;
struct Boundary {
    url: String,
    client: reqwest::Client,
}
impl LlmGateway for Boundary {
    fn execute<'a>(
        &'a self,
        request: &'a LlmRequest,
        _: &'a CancellationToken,
    ) -> GatewayFuture<'a> {
        Box::pin(async move {
            let payload = json!({"model":"parcel-fixture","messages":[{"role":"system","content":request.system_prompt},{"role":"user","content":request.user_prompt}]});
            let response: Value = self
                .client
                .post(&self.url)
                .json(&payload)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|e| LlmError::new(LlmErrorKind::InvalidRequest, e.to_string()))?
                .json()
                .await
                .map_err(|e| LlmError::new(LlmErrorKind::InvalidRequest, e.to_string()))?;
            Ok(LlmResponse {
                execution_id: request.execution_id.clone(),
                generation_id: request.generation_id.clone(),
                route_id: RouteId::new("parcel"),
                connection_id: ConnectionId::new("parcel"),
                provider_id: ProviderId::new("fixture"),
                model: "parcel-fixture".into(),
                request_payload: payload,
                response_payload: response.clone(),
                content: response["choices"][0]["message"]["content"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                usage: LlmUsage {
                    input_tokens: response["usage"]["prompt_tokens"].as_i64(),
                    output_tokens: response["usage"]["completion_tokens"].as_i64(),
                },
                estimated_cost_usd: None,
                finish_reason: Some("stop".into()),
            })
        })
    }
}
struct LegacyRag {
    runtime: Runtime,
    core: Arc<AppCore>,
    _env: IsolatedTestEnvironment,
    workspace: PathBuf,
    config: AgentRuntimeConfig,
    project: String,
    embeddings: OllamaEmbeddingGateway,
    cache: SharedDocumentCache,
    _server: ScriptedHttpServer,
    boundary: Boundary,
    received: std::sync::mpsc::Receiver<String>,
    index_ms: f64,
    db_bytes: u64,
    indexed_notes: usize,
    index_problem: Option<String>,
}
fn progress(update: Value) {
    if let Some(path) = std::env::var_os("IKORE_SKY_PROGRESS_FILE") {
        let _ = fs::write(path, update.to_string());
    }
}
impl LegacyRag {
    fn open(corpus: &Corpus) -> Result<Self> {
        let env = IsolatedTestEnvironment::new();
        let root = env.workspace_dir().with_file_name("parcel");
        fs::create_dir(&root)?;
        if corpus.facts.first().is_some_and(|f| f.id.starts_with('S')) {
            // A synthetic scale checkout has exactly N Markdown documents.
            // The legacy catalog counts every Markdown file, including a README.
            let status = std::process::Command::new("git")
                .current_dir(&root)
                .args(["init", "-q", "-b", "main"])
                .status()?;
            if !status.success() {
                return Err("could not initialize scale checkout".into());
            }
            fs::write(
                root.join("ledger.rs"),
                "pub const DISTRICT_LEDGER: bool = true;
",
            )?;
        } else {
            materialize(&root)?;
        }
        corpus.render_formats(&root, true, false)?;
        let runtime = Runtime::new()?;
        let client = ikore_core::http_client::default_client();
        runtime.block_on(experiments::model_digest(&client))?;
        let core = AppCore::initialize_with_dependencies(
            AppPaths::from_data_dir(env.data_dir()),
            runtime.handle().clone(),
            AppCoreDependencies {
                credentials: Arc::new(MemoryCredentialStore::default()),
                ..Default::default()
            },
        )
        .map_err(|e| format!("{e:?}"))?;
        let persistence = core.persistence();
        let config=persistence.update_agent_runtime_config(serde_json::from_value(json!({"contextStrategy":"yaml_graph_rag","embeddingEnabled":true,"embeddingModel":MODEL}))?).map_err(|e|format!("{e:?}"))?.config;
        if config.embedding_model != MODEL {
            return Err("legacy configuration rejected the pinned tag".into());
        }
        let workspace = root.to_string_lossy().into_owned();
        let now = Instant::now();
        core.open_workspace(OpenWorkspaceRequest {
            path: workspace.clone(),
        })
        .map_err(|e| format!("{e:?}"))?;
        let project = persistence
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: workspace.clone(),
                preferred_name: Some("Parcel clearinghouse".into()),
            })
            .map_err(|e| format!("{e:?}"))?
            .project
            .id;
        runtime
            .block_on(persistence.reindex_workspace_embeddings_for_workspace(
                &workspace,
                ReindexWorkspaceEmbeddingsRequest {
                    model: Some(MODEL.into()),
                },
            ))
            .map_err(|e| format!("{e:?}"))?;
        let db = Connection::open(persistence.database_path())?;
        let expected = corpus
            .facts
            .iter()
            .map(|f| &f.constellation.path)
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let mut previous = 0;
        let mut last_change = Instant::now();
        let mut heartbeat = Instant::now();
        let (indexed_notes, index_problem) = loop {
            let count: usize = db.query_row(
                "SELECT count(*) FROM workspace_note_embeddings WHERE embedding_model=?1",
                [MODEL],
                |r| r.get(0),
            )?;
            if count >= expected {
                break (count, None);
            }
            if count != previous {
                previous = count;
                last_change = Instant::now();
            }
            if heartbeat.elapsed() > Duration::from_secs(15) {
                progress(
                    json!({"phase":"indexing","indexed":count,"expected":expected,"elapsed_seconds":now.elapsed().as_secs()}),
                );
                heartbeat = Instant::now();
            }
            if last_change.elapsed() > Duration::from_secs(180) {
                let details:Vec<String>=db.prepare("SELECT coalesce(last_error,'unknown') FROM jobs WHERE status='failed' ORDER BY created_at DESC LIMIT 3")?.query_map([],|r|r.get(0))?.collect::<rusqlite::Result<_>>()?;
                let sync: Vec<String> = db
                    .prepare(
                        "SELECT coalesce(last_error,'no scan error') FROM embedding_sync_state",
                    )?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                let problem = format!(
                    "legacy index stopped at {count}/{expected}; jobs={details:?}; scanner={sync:?}"
                );
                if expected >= 10000 {
                    break (count, Some(problem));
                }
                return Err(problem.into());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let index_ms = now.elapsed().as_secs_f64() * 1000.;
        let db_bytes = db.query_row(
            "SELECT page_count*page_size FROM pragma_page_count,pragma_page_size",
            [],
            |r| r.get(0),
        )?;
        let (tx, received) = std::sync::mpsc::channel();
        let server = ScriptedHttpServer::respond_with(move |request| {
            let body: Value = serde_json::from_str(&request.body).unwrap();
            tx.send(body["messages"][1]["content"].as_str().unwrap().to_owned())
                .unwrap();
            pulsation_benchmark::stage_response(request)
        });
        let boundary = Boundary {
            url: server.url("/v1/chat/completions"),
            client: client.clone(),
        };
        Ok(Self {
            runtime,
            core,
            _env: env,
            workspace: root,
            config,
            project,
            embeddings: OllamaEmbeddingGateway::new(client),
            cache: SharedDocumentCache::default(),
            _server: server,
            boundary,
            received,
            index_ms,
            db_bytes,
            indexed_notes,
            index_problem,
        })
    }
}
fn items(prompt: &str, trace: &ContextRetrievalTrace) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    if let Some((_, block)) = prompt.split_once("Never list it in \u{60}contextUsage\u{60}.\n") {
        let text = block
            .split_once("\n\n## Retrieved context files")
            .ok_or("missing context boundary")?
            .0;
        let mut snippets = Vec::new();
        // Clipping may cut the tail of the projection. Keep only complete objects visible to the worker.
        if let Some((sources, tail)) = text.split_once("\"snippets\":[")
            && let Some((_, paths)) = sources.split_once("\"sourceFiles\":")
        {
            let paths: Vec<Value> = serde_json::from_str(paths.trim_end_matches(','))?;
            let mut remaining = tail;
            while remaining.starts_with('{') {
                let mut stream = serde_json::Deserializer::from_str(remaining).into_iter::<Value>();
                let Some(Ok(entry)) = stream.next() else {
                    break;
                };
                let source = entry["source"].as_u64().ok_or("missing snippet source")? as usize;
                snippets.push(Snippet {
                    path: paths[source]["path"]
                        .as_str()
                        .ok_or("missing source path")?
                        .into(),
                    start: entry["lines"][0].as_u64().ok_or("missing start line")? as usize,
                    end: entry["lines"][1].as_u64().ok_or("missing end line")? as usize,
                    text: entry["content"]
                        .as_str()
                        .ok_or("missing snippet content")?
                        .into(),
                });
                remaining = remaining[stream.byte_offset()..].trim_start_matches(',');
            }
        }
        items.push(Item {
            path: "vault://exact-code-context".into(),
            text: text.into(),
            snippets,
            similarity: None,
        });
    }
    let mut lines = prompt
        .split_once("## Retrieved context files\n")
        .ok_or("worker did not produce a retrieval section")?
        .1
        .lines()
        .peekable();
    while let Some(line) = lines.next() {
        if line.starts_with("Use \u{60}contextUsage") || line.starts_with("\u{60}contextUsage") {
            break;
        }
        if let Some(path) = line.strip_prefix("### ") {
            let _score = lines.next();
            let _provenance = lines.next();
            let fence = lines.next().ok_or("missing content fence")?;
            if !fence.starts_with("\u{60}\u{60}\u{60}") {
                return Err("invalid content fence".into());
            }
            let body = lines
                .by_ref()
                .take_while(|l| *l != fence)
                .collect::<Vec<_>>()
                .join("\n");
            let similarity = trace
                .items
                .iter()
                .find(|i| i.delivered && i.relative_path == path)
                .and_then(|i| i.semantic_similarity);
            items.push(Item {
                path: path.into(),
                text: body,
                snippets: vec![],
                similarity,
            });
        }
    }
    Ok(items)
}
// Observe only the query call at the gateway boundary. The production gateway, timeout,
// request and returned vector are unchanged. An unfinished future was dropped by the worker.
struct QueryProbe<'a> {
    gateway: &'a OllamaEmbeddingGateway,
    state: std::sync::Mutex<&'static str>,
}
impl EmbeddingGateway for QueryProbe<'_> {
    fn embed<'a>(&'a self, model: &'a str, prompt: &'a str) -> EmbeddingFuture<'a> {
        *self.state.lock().unwrap() = "in_flight";
        Box::pin(async move {
            let result = self.gateway.embed(model, prompt).await;
            *self.state.lock().unwrap() = match &result {
                Ok(v) if !v.is_empty() => "vector",
                Ok(_) => "empty",
                Err(_) => "error",
            };
            result
        })
    }
}

fn fallback_reason(strategy: &str, query: &str, stop: &Value) -> Option<&'static str> {
    if strategy == "yaml_graph_rag" {
        return None;
    }
    Some(match (strategy, query) {
        ("yaml_graph", "in_flight" | "not_invoked") => "timeout",
        ("yaml_graph", "empty" | "error") => "no_embedding",
        ("yaml_graph", "vector") => "no_similarity",
        _ if stop == "timeout" => "timeout",
        _ => "unclassified",
    })
}

#[test]
fn graph_fallback_distinguishes_missing_vectors_from_missing_matches() {
    assert_eq!(
        fallback_reason("yaml_graph_rag", "vector", &Value::Null),
        None
    );
    assert_eq!(
        fallback_reason("yaml_graph", "not_invoked", &Value::Null),
        Some("timeout")
    );
    assert_eq!(
        fallback_reason("yaml_graph", "error", &Value::Null),
        Some("no_embedding")
    );
    assert_eq!(
        fallback_reason("yaml_graph", "vector", &Value::Null),
        Some("no_similarity")
    );
}

fn condition_for_default_mode(mode: Mode) -> RetrievalCondition {
    match mode {
        Mode::Native | Mode::Question => RetrievalCondition::DefaultShadow,
        Mode::AdaptiveOn => RetrievalCondition::AdaptiveOn,
    }
}

fn vector_share_from_summary(summary: &Value, mode: &str) -> f64 {
    let total = summary[mode]["all"]["samples"].as_u64().unwrap_or(0);
    if total == 0 {
        return 0.0;
    }
    let vector = summary[mode]["all"]["by_strategy"]["yaml_graph_rag"]["samples"]
        .as_u64()
        .unwrap_or(0);
    vector as f64 / total as f64
}

#[test]
fn default_modes_keep_shadow_baseline_and_extract_vector_share() {
    assert_eq!(
        condition_for_default_mode(Mode::Native),
        RetrievalCondition::DefaultShadow
    );
    assert_eq!(
        condition_for_default_mode(Mode::Question),
        RetrievalCondition::DefaultShadow
    );
    assert_eq!(
        condition_for_default_mode(Mode::AdaptiveOn),
        RetrievalCondition::AdaptiveOn
    );
    let summary = json!({
        "native": {
            "all": {
                "samples": 420,
                "by_strategy": {
                    "yaml_graph": { "samples": 20 },
                    "yaml_graph_rag": { "samples": 400 }
                }
            }
        }
    });
    let share = vector_share_from_summary(&summary, "native");
    assert!((share - (400.0 / 420.0)).abs() < 1e-12);
    assert!(!should_run_shadow_5s(share, 0.96));
}

impl LegacyRag {
    fn retrieve_with_condition(
        &mut self,
        q: &Question,
        mode: Mode,
        condition: RetrievalCondition,
    ) -> Result<Delivery> {
        let input = StageExecutionInput {
            anticipatory: false,
            job_id: q.id.clone(),
            pulsation_id: "parcel-benchmark".into(),
            project_id: self.project.clone(),
            feature_name: q.feature.clone(),
            stage_name: stage_name_for_worker(&q.stage),
            workspace_path: self.workspace.to_string_lossy().into(),
            runtime_db_path: self
                .core
                .persistence()
                .database_path()
                .to_string_lossy()
                .into(),
            handoff: None,
            previous_attempt: None,
            verification_findings: vec![],
            agent_run_id: None,
        };
        let token = CancellationToken::new();
        let probe = QueryProbe {
            gateway: &self.embeddings,
            state: std::sync::Mutex::new("not_invoked"),
        };
        let config = apply_condition(&self.config, condition);
        let future = agent_runtime::execute_stage(
            &probe,
            &self.boundary,
            &self.cache,
            &config,
            &input,
            &token,
        );
        let result = match mode {
            Mode::Native | Mode::AdaptiveOn => self.runtime.block_on(future),
            Mode::Question => self
                .runtime
                .block_on(agent_runtime::bench_with_query(q.text.clone(), future)),
        }
        .map_err(|e| format!("stage worker failed: {}", e.error))?;
        let prompt = self.received.recv_timeout(Duration::from_secs(2))?;
        let adaptive = result
            .tool_trace
            .as_array()
            .and_then(|trace| trace.iter().find(|e| e["tool"] == "context_candidates"))
            .map(|e| e["output"]["adaptive"].clone())
            .unwrap_or(Value::Null);
        let observation = *probe.state.lock().unwrap();
        let reason = fallback_reason(
            &result.context_trace.strategy_used,
            observation,
            &adaptive["stoppedReason"],
        );
        Ok(Delivery {
            trace: json!({"adaptive":adaptive,"query_gateway":observation,"fallback_reason":reason}),
            items: items(&prompt, &result.context_trace)?,
            latency_ms: result.context_trace.duration_ms as f64,
            strategy: result.context_trace.strategy_used,
        })
    }
}

impl RetrievalSystem for LegacyRag {
    fn retrieve(&mut self, q: &Question, mode: Mode) -> Result<Delivery> {
        self.retrieve_with_condition(q, mode, condition_for_default_mode(mode))
    }
}

fn measure_condition(
    legacy: &mut LegacyRag,
    corpus: &Corpus,
    scale: Option<usize>,
    condition: RetrievalCondition,
    progress_phase: &str,
) -> Result<(Vec<Value>, Vec<Value>, Value)> {
    let mut rows = Vec::new();
    let mut failures = Vec::new();
    for (index, q) in corpus.questions.iter().enumerate() {
        progress(json!({
            "phase": progress_phase,
            "condition": condition.as_str(),
            "question": q.id,
            "ordinal": index + 1,
            "questions": corpus.questions.len(),
            "indexed_notes": legacy.indexed_notes,
            "index_problem": legacy.index_problem,
        }));
        let overlap = metrics::overlap(q, &corpus.facts)?;
        for repetition in 0..=5 {
            let mut modes = vec![Mode::Native, Mode::Question];
            if (index + repetition) % 2 == 1 {
                modes.reverse();
            }
            for mode in modes {
                let start = Instant::now();
                let d = match legacy.retrieve_with_condition(q, mode, condition) {
                    Ok(delivery) => delivery,
                    Err(error) if scale.is_some() => {
                        let reason = error
                            .to_string()
                            .replace(legacy.workspace.to_string_lossy().as_ref(), "<repo>");
                        failures.push(json!({
                            "question": q.id,
                            "mode": mode,
                            "repetition": repetition,
                            "elapsed_ms": start.elapsed().as_secs_f64() * 1000.0,
                            "reason": reason,
                        }));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if repetition > 0 {
                    let scored = metrics::score(q, &corpus.facts, &d);
                    let targets: Vec<_> = corpus
                        .facts
                        .iter()
                        .filter(|f| q.required_facts.contains(&f.id))
                        .collect();
                    rows.push(json!({
                        "question": q.id,
                        "condition": condition.as_str(),
                        "feature_seed": q.feature,
                        "stage_seed": q.stage,
                        "names_feature": q.names_feature,
                        "cross_feature": targets.iter().any(|f| f.feature != q.feature),
                        "confusable": targets.iter().any(|f| !f.confusable_with.is_empty()),
                        "trace": d.trace,
                        "category": q.category,
                        "mode": mode,
                        "repetition": repetition,
                        "max_target_jaccard": overlap,
                        "strategy": d.strategy,
                        "metrics": scored,
                        "delivered": d.items.iter().map(|i| json!({
                            "path": i.path,
                            "sha256": hash(i.text.as_bytes()),
                            "characters": i.text.chars().count(),
                            "similarity": i.similarity,
                            "code_files": metrics::file_references(&i.text),
                            "snippets": i.snippets,
                        })).collect::<Vec<_>>(),
                    }));
                }
            }
        }
    }
    let summary = summarize_samples(&rows);
    Ok((rows, failures, summary))
}

pub fn run_ablation(corpus: &Corpus) -> Result<Value> {
    let mut legacy = LegacyRag::open(corpus)?;
    let off_cfg = apply_condition(&legacy.config, RetrievalCondition::Off);
    let (off_rows, off_failures, off_summary) = measure_condition(
        &mut legacy,
        corpus,
        None,
        RetrievalCondition::Off,
        "retrieval-ablation",
    )?;
    let off_native_share = vector_share_from_summary(&off_summary, "native");
    let off_question_share = vector_share_from_summary(&off_summary, "question");
    let run_shadow_5s = should_run_shadow_5s(off_native_share, off_question_share);

    let off_block = json!({
        "condition": RetrievalCondition::Off.as_str(),
        "off_default_ablation": true,
        "adaptive_mode": off_cfg.adaptive_context_mode.as_str(),
        "timeout_ms": off_cfg.dynamic_context_policy.timeout_ms,
        "max_context_files": off_cfg.max_context_files,
        "summary": off_summary,
        "samples": off_rows,
        "failed_attempts": off_failures,
    });

    let shadow_5s_block = if run_shadow_5s {
        let s5_cfg = apply_condition(&legacy.config, RetrievalCondition::Shadow5s);
        let (s5_rows, s5_failures, s5_summary) = measure_condition(
            &mut legacy,
            corpus,
            None,
            RetrievalCondition::Shadow5s,
            "retrieval-ablation",
        )?;
        Some(json!({
            "condition": RetrievalCondition::Shadow5s.as_str(),
            "off_default_ablation": true,
            "adaptive_mode": s5_cfg.adaptive_context_mode.as_str(),
            "timeout_ms": s5_cfg.dynamic_context_policy.timeout_ms,
            "max_context_files": s5_cfg.max_context_files,
            "summary": s5_summary,
            "samples": s5_rows,
            "failed_attempts": s5_failures,
        }))
    } else {
        None
    };

    let result = json!({
        "model": MODEL,
        "indexed_notes": legacy.indexed_notes,
        "index_problem": legacy.index_problem,
        "index_ms": legacy.index_ms,
        "db_bytes": legacy.db_bytes,
        "shadow_5s_rule": {
            "threshold": 0.95,
            "off_native_vector_share": off_native_share,
            "off_question_vector_share": off_question_share,
            "triggered": run_shadow_5s,
            "reason": if run_shadow_5s {
                "off vector share fell below 95% in at least one query mode; ran shadow-5s"
            } else {
                "off achieved at least 95% vector share in both query modes; skipped shadow-5s per rule"
            },
        },
        "conditions": {
            "off": off_block,
            "shadow_5s": shadow_5s_block,
        },
    });
    legacy.runtime.block_on(legacy.core.shutdown());
    Ok(result)
}

pub fn run_scale_off(corpus: &Corpus, scale: usize) -> Result<Value> {
    let mut legacy = LegacyRag::open(corpus)?;
    let off_cfg = apply_condition(&legacy.config, RetrievalCondition::Off);
    let label = format!("scale-{scale}-off");
    let (rows, failures, summary) = measure_condition(
        &mut legacy,
        corpus,
        Some(scale),
        RetrievalCondition::Off,
        &label,
    )?;
    let result = json!({
        "notes": scale,
        "condition": RetrievalCondition::Off.as_str(),
        "off_default_ablation": true,
        "model": MODEL,
        "adaptive_mode": off_cfg.adaptive_context_mode.as_str(),
        "timeout_ms": off_cfg.dynamic_context_policy.timeout_ms,
        "indexed_notes": legacy.indexed_notes,
        "index_problem": legacy.index_problem,
        "index_ms": legacy.index_ms,
        "db_bytes": legacy.db_bytes,
        "summary": summary,
        "samples": rows,
        "failed_attempts": failures,
    });
    legacy.runtime.block_on(legacy.core.shutdown());
    Ok(result)
}
pub fn run(corpus: &Corpus, scale: Option<usize>) -> Result<Value> {
    let mut legacy = LegacyRag::open(corpus)?;
    let mut rows = Vec::new();
    let mut failures = Vec::new();
    for (index, q) in corpus.questions.iter().enumerate() {
        progress(
            json!({"phase":"retrieval","question":q.id,"ordinal":index+1,"questions":corpus.questions.len(),"indexed_notes":legacy.indexed_notes,"index_problem":legacy.index_problem}),
        );
        let overlap = metrics::overlap(q, &corpus.facts)?;
        for repetition in 0..=5 {
            let mut modes = vec![Mode::Native, Mode::Question];
            if (index + repetition) % 2 == 1 {
                modes.reverse();
            }
            if scale.is_none() {
                // Rotate the third condition without changing the relative order of the shadow pair.
                modes.insert((index + repetition) % 3, Mode::AdaptiveOn);
            }
            for mode in modes {
                let start = Instant::now();
                let d = match legacy.retrieve(q, mode) {
                    Ok(delivery) => delivery,
                    Err(error) if scale.is_some() => {
                        let reason = error
                            .to_string()
                            .replace(legacy.workspace.to_string_lossy().as_ref(), "<repo>");
                        failures.push(json!({"question":q.id,"mode":mode,"repetition":repetition,
                            "elapsed_ms":start.elapsed().as_secs_f64()*1000.0,"reason":reason}));
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if repetition > 0 {
                    let mut scored = metrics::score(q, &corpus.facts, &d);
                    if matches!(mode, Mode::AdaptiveOn) {
                        scored = json!({"line_hit":scored["line_hit"],"context_precision":scored["context_precision"]});
                    }
                    let targets: Vec<_> = corpus
                        .facts
                        .iter()
                        .filter(|f| q.required_facts.contains(&f.id))
                        .collect();
                    rows.push(json!({"question":q.id,"feature_seed":q.feature,"stage_seed":q.stage,"names_feature":q.names_feature,
                        "cross_feature":targets.iter().any(|f|f.feature!=q.feature),"confusable":targets.iter().any(|f|!f.confusable_with.is_empty()),
                        "trace":d.trace,"category":q.category,"mode":mode,"repetition":repetition,"max_target_jaccard":overlap,"strategy":d.strategy,
                        "metrics":scored,"delivered":d.items.iter().map(|i|json!({"path":i.path,"sha256":hash(i.text.as_bytes()),"characters":i.text.chars().count(),"similarity":i.similarity,"code_files":metrics::file_references(&i.text),"snippets":i.snippets})).collect::<Vec<_>>()}));
                }
            }
        }
    }
    let summary = summarize_samples(&rows);
    let result = json!({"notes":scale,"model":MODEL,"adaptive_mode":legacy.config.adaptive_context_mode.as_str(),"indexed_notes":legacy.indexed_notes,"index_problem":legacy.index_problem,"index_ms":legacy.index_ms,"db_bytes":legacy.db_bytes,"summary":summary,"samples":rows,"failed_attempts":failures});
    legacy.runtime.block_on(legacy.core.shutdown());
    Ok(result)
}
pub(super) fn summarize_samples(rows: &[Value]) -> Value {
    let mut out = json!({});
    for mode in ["native", "question", "adaptive_on"] {
        let all: Vec<_> = rows.iter().filter(|r| r["mode"] == mode).cloned().collect();
        if all.is_empty() {
            continue;
        }
        if mode == "adaptive_on" {
            let metrics = metrics::summarize(&all);
            out[mode] = json!({"samples":all.len(),"line_hit":metrics["line_hit"],"context_precision":metrics["context_precision"]});
            continue;
        }
        for (slice, flag) in [
            ("all", None),
            ("unnamed", Some(("names_feature", false))),
            ("cross_feature", Some(("cross_feature", true))),
            ("confusable", Some(("confusable", true))),
        ] {
            let samples: Vec<_> = all
                .iter()
                .filter(|r| flag.is_none_or(|(key, value)| r[key] == value))
                .cloned()
                .collect();
            let mut by = std::collections::BTreeMap::<String, Vec<Value>>::new();
            let mut reasons = std::collections::BTreeMap::<String, usize>::new();
            for sample in &samples {
                by.entry(sample["strategy"].as_str().unwrap().to_owned())
                    .or_default()
                    .push(sample.clone());
                if let Some(reason) = sample["trace"]["fallback_reason"].as_str() {
                    *reasons.entry(reason.into()).or_default() += 1;
                }
            }
            let mut strata = json!({});
            for (strategy, group) in by {
                strata[strategy] = json!({"samples":group.len(),"fraction":group.len() as f64/samples.len() as f64,"metrics":metrics::summarize(&group)});
            }
            out[mode][slice] = json!({"samples":samples.len(),"metrics":metrics::summarize(&samples),"by_strategy":strata,"fallback_reasons":reasons});
        }
    }
    out
}

pub fn mutations(corpus: &Corpus) -> Result<Value> {
    let dir = tempfile::tempdir()?;
    materialize(dir.path())?;
    let cases: Vec<scale::Mutation> = data("mutations.yaml")?;
    let mut rows = Vec::new();
    for m in cases {
        let code = corpus
            .facts
            .iter()
            .find(|f| f.id == m.fact)
            .and_then(|f| f.code.as_ref())
            .ok_or("missing mutation anchor")?;
        m.apply(dir.path())?;
        let file = dir.path().join(&code.path);
        let body = fs::read_to_string(&file)?;
        let correct = if m.operation == "move" {
            body.contains(&code.fp)
        } else {
            file.is_file()
        };
        if correct != m.legacy_file_correct {
            return Err(format!("legacy path oracle mismatch for {}", m.id).into());
        }
        rows.push(json!({"mutation":m.id,"legacy_file_correct":correct,"legacy_line":"not applicable","sky":"pending: 4b"}));
        let fixture = fixtures().join("mock-repo").join(&code.path);
        fs::copy(fixture, file)?;
        if m.operation == "move" {
            let target = m
                .patch
                .lines()
                .find_map(|l| l.strip_prefix("+++ b/").filter(|p| *p != code.path))
                .ok_or("missing moved path")?;
            let created = dir.path().join(target);
            fs::remove_file(created)?;
        }
    }
    Ok(json!(rows))
}
mod pulse;
pub mod replay;
pub fn pulsations(corpus: &Corpus, live: bool) -> Result<Value> {
    pulse::run(corpus, live)
}
pub fn pulsation_one(corpus: &Corpus, feature: &str) -> Result<Value> {
    pulse::run_feature(corpus, feature)
}

/// Serves one-question-at-a-time JSONL retrieval requests (`5-Q3`, `5-Q4`, `5-Q10`).
///
/// Each stdin line is `{"question":"<id>","condition":"shadow"|"off"}` (or `{"command":"quit"}`).
/// Calls the exact same [`LegacyRag::retrieve_with_condition`] (`Mode::Question`) as the batch
/// `retrieval` and `retrieval-ablation` phases.
pub fn serve(corpus: &Corpus, scale: Option<usize>) -> Result<()> {
    use std::collections::BTreeMap;
    use std::io::{self, BufRead, Write};

    let mut legacy = LegacyRag::open(corpus)?;
    let by_id: BTreeMap<&str, &Question> = corpus
        .questions
        .iter()
        .map(|q| (q.id.as_str(), q))
        .collect();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let ready = json!({
        "ready": true,
        "notes": scale,
        "model": MODEL,
        "indexed_notes": legacy.indexed_notes,
        "index_problem": legacy.index_problem,
        "index_ms": legacy.index_ms,
        "db_bytes": legacy.db_bytes,
        "questions": corpus.questions.len(),
    });
    writeln!(out, "{ready}")?;
    out.flush()?;

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = serde_json::from_str(trimmed)?;
        if req.get("command").and_then(Value::as_str) == Some("quit") {
            break;
        }
        let qid = req
            .get("question")
            .and_then(Value::as_str)
            .ok_or("missing question")?;
        let cond_str = req
            .get("condition")
            .and_then(Value::as_str)
            .ok_or("missing condition")?;
        let condition = match cond_str {
            "shadow" => RetrievalCondition::DefaultShadow,
            "off" => RetrievalCondition::Off,
            other => return Err(format!("unknown legacy serve condition: {other}").into()),
        };
        let q = *by_id
            .get(qid)
            .ok_or_else(|| format!("unknown question id: {qid}"))?;
        let delivery = legacy.retrieve_with_condition(q, Mode::Question, condition)?;
        let scored = metrics::score(q, &corpus.facts, &delivery);
        let reply = json!({
            "question": q.id,
            "condition": condition.as_str(),
            "category": q.category,
            "feature": q.feature,
            "stage": q.stage,
            "names_feature": q.names_feature,
            "strategy": delivery.strategy,
            "in_process_latency_ms": delivery.latency_ms,
            "fallback_reason": delivery.trace["fallback_reason"],
            "query_gateway": delivery.trace["query_gateway"],
            "facts_in_order": scored["facts_in_order"],
            "tokens": scored["tokens"],
            "metrics": scored,
        });
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    legacy.runtime.block_on(legacy.core.shutdown());
    Ok(())
}

/// Runs a 12-question batch equivalence sample (every 12th question in `Mode::Question` for both
/// `shadow` and `off`) to prove `serve` produces identical facts and tokens as the batch path (`5-Q3`).
pub fn batch_equivalence_sample(corpus: &Corpus) -> Result<Value> {
    let mut legacy = LegacyRag::open(corpus)?;
    let sample: Vec<&Question> = corpus.questions.iter().step_by(12).take(12).collect();
    let mut rows = Vec::new();
    for condition in [RetrievalCondition::DefaultShadow, RetrievalCondition::Off] {
        for q in &sample {
            let delivery = legacy.retrieve_with_condition(q, Mode::Question, condition)?;
            let scored = metrics::score(q, &corpus.facts, &delivery);
            rows.push(json!({
                "question": q.id,
                "condition": condition.as_str(),
                "strategy": delivery.strategy,
                "fallback_reason": delivery.trace["fallback_reason"],
                "facts_in_order": scored["facts_in_order"],
                "tokens": scored["tokens"],
            }));
        }
    }
    legacy.runtime.block_on(legacy.core.shutdown());
    Ok(json!({
        "questions": sample.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(),
        "rows": rows,
    }))
}
