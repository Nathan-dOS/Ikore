//! Sky search mode of the baseline harness (`4-Q45`, `4-Q48`).
//!
//! The mode generates the Observatory of a corpus in a temporary folder, rebuilds the Sky index,
//! and runs the explicit search API for each question, with and without each ablation. The
//! embedding provider is injected together with the token counter that is valid for it
//! ([`EmbeddingSetup`]): the tests and the default phase use a deterministic double, and the real
//! measurements of Layer 5 inject the real model with the exact counter of `4-Q38`.
//!
//! The comparison needs the whole corpus in the index. A fact that Sky refuses (a fingerprint it
//! treats as protected content, for example) does not leave the comparison with a smaller
//! corpus: the mode reports a blocked state with a sanitized diagnosis and no comparative table,
//! and Layer 5 defines the paired corpus. Nothing here changes the corpus, the manifest, the
//! questions, or the legacy phases.
//!
//! `metrics::Sky` stays as the Layer 5 placeholder of the paired comparison with the legacy
//! system. [`SkySearch`] is the runnable mode of this slice.

use super::metrics::{Delivery, Item, Mode, RetrievalSystem, Snippet, score, summarize};
use super::{Corpus, Question, Result, vault};
use ikore_core::sky_host::ollama::{OLLAMA_BASE_URL, OllamaEmbeddingProvider};
use ikore_sky::coordinates::{
    CoordinateErrorCode, CoordinateSpec, default_coordinates_config, validate_coordinate_f1_f5,
};
use ikore_sky::index::{
    DocumentTokenCounter, EmbeddingProvider, GenerationIdentity, SkyIndexHandle,
    WordPieceTokenCounter, feature_star_ids_in_document_order, open_sky_index,
    pinned_embedding_model, rebuild_index, reconcile_pending_embeddings, sky_index_artifact_paths,
    verify_model_digest,
};
use ikore_sky::observatory::{ConstellationId, StarId};
use ikore_sky::search::{
    HashingEmbeddingProvider, HostSearchContext, LineWeightTable, QueryEmbeddings, QueryVector,
    SearchAblations, SearchBudget, SearchConfig, SearchInputs, SearchQuery, SearchRequest,
    SearchSource, StarHit, WordTokenCounter, build_initial_feature_package, default_search_config,
    embed_search_queries, execute_search_with_weights, project_initial_feature_stars,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, Write};
use std::time::Instant;
use tempfile::TempDir;

const PROJECT_ID: &str = "sky-bench";
const BRANCH: &str = "main";
const HEAD: &str = "bench-head";

fn describe<E: std::fmt::Debug>(error: E) -> String {
    format!("{error:?}")
}

/// An embedding provider with the token counter that is valid for it.
///
/// The word counter only approximates tokens, so it belongs to the deterministic double and to
/// nothing else. Any run with a real model must bring the exact tokenizer counter of `4-Q38`.
pub struct EmbeddingSetup {
    provider: Box<dyn EmbeddingProvider>,
    counter: Box<dyn DocumentTokenCounter>,
    strict_no_degradation: bool,
}

impl EmbeddingSetup {
    /// The deterministic hashing double with the word counter. It measures no retrieval quality.
    pub fn deterministic() -> Self {
        Self {
            provider: Box::new(HashingEmbeddingProvider::new()),
            counter: Box::new(WordTokenCounter),
            strict_no_degradation: false,
        }
    }

    /// A provider with the exact counter of its model (`4-Q38`).
    pub fn exact(
        provider: Box<dyn EmbeddingProvider>,
        counter: Box<dyn DocumentTokenCounter>,
    ) -> Self {
        Self {
            provider,
            counter,
            strict_no_degradation: false,
        }
    }

    /// The real production Ollama provider paired with the exact BERT `WordPiece` token counter
    /// (`5-Q2`, `4-Q38`). Immediately verifies the local model manifest digest and fails fast on
    /// mismatch or unreachable Ollama so no degraded sample can enter paired measurements.
    pub fn ollama_pinned() -> Result<Self> {
        let pin = pinned_embedding_model();
        let mut provider = OllamaEmbeddingProvider::new(OLLAMA_BASE_URL, &pin.tag)?;
        let digest = provider.check_model_digest().map_err(describe)?;
        verify_model_digest(&pin, &digest).map_err(describe)?;
        Ok(Self {
            provider: Box::new(provider),
            counter: Box::new(WordPieceTokenCounter),
            strict_no_degradation: true,
        })
    }

    /// Enables strict mode where any embedding unavailability or digest mismatch aborts instead of
    /// degrading to BM25 (`5-Q2`).
    pub fn with_strict_no_degradation(mut self, strict: bool) -> Self {
        self.strict_no_degradation = strict;
        self
    }
}

/// Evaluation scope for Sky retrieval (`2-Q6`, `5-Q2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkyScope {
    /// Scope `(a)`: `stage` search with active feature Constellation pinned + stage role weights +
    /// `SS-R17` initial feature package (main comparison: package + search deduplicated union,
    /// package first; search-only reported alongside).
    FeatureStage,
    /// Scope `(b)`: `project` search with question text only, no feature pin or package.
    Project,
}

/// Output of one scoped Sky retrieval call (`5-Q2`).
#[derive(Debug)]
pub struct ScopedSkyDelivery {
    pub delivery: Delivery,
    pub search_only: Option<Delivery>,
    pub facts_in_order: Vec<String>,
    pub search_only_facts_in_order: Option<Vec<String>>,
    pub package_star_count: usize,
    pub search_star_count: usize,
    pub embed_ms: f64,
    pub degraded: Option<String>,
}

/// Why the comparison cannot run: one entry per fact Sky refuses, or one for the index as a whole.
///
/// Only identifiers and stable codes appear here. A fingerprint, a Star text, or a message from
/// the validators never does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocker {
    pub fact: Option<String>,
    pub code: String,
}

/// The blocked state of the comparison (`4-Q48`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedComparison {
    pub blocked_by: Vec<Blocker>,
}

impl BlockedComparison {
    /// The raw result of a blocked run: a status, a sanitized diagnosis, and no table.
    pub fn to_value(&self) -> Value {
        json!({
            "mode": "sky-search",
            "status": "blocked",
            "message": "Sky cannot index the whole corpus, so no comparison table is produced. Layer 5 defines a paired corpus.",
            "blocked_by": self
                .blocked_by
                .iter()
                .map(|blocker| json!({"fact": blocker.fact, "code": blocker.code}))
                .collect::<Vec<_>>(),
        })
    }
}

/// The outcome of preparing the mode.
pub enum SkyBuild {
    Ready(Box<SkySearch>),
    Blocked(BlockedComparison),
}

/// The ablation variants a run compares: the baseline and each switch turned off alone (`4-Q45`).
pub fn variants() -> Vec<(&'static str, SearchAblations)> {
    let all = SearchAblations::default();
    vec![
        ("baseline", all),
        (
            "without_routed_list",
            SearchAblations {
                routed_list: false,
                ..all
            },
        ),
        (
            "without_flat_list",
            SearchAblations {
                flat_list: false,
                ..all
            },
        ),
        (
            "without_lexical_list",
            SearchAblations {
                lexical_list: false,
                ..all
            },
        ),
        (
            "without_line_expansion",
            SearchAblations {
                line_expansion: false,
                ..all
            },
        ),
        (
            "without_title_boost",
            SearchAblations {
                title_boost: false,
                ..all
            },
        ),
        (
            "without_backlinks",
            SearchAblations {
                backlinks: false,
                ..all
            },
        ),
        (
            "without_stage_weights",
            SearchAblations {
                stage_weights: false,
                ..all
            },
        ),
    ]
}

/// The Sky search over a corpus fully held by the index, behind an injectable embedding provider.
pub struct SkySearch {
    pub(super) _root: TempDir,
    pub(super) _data: TempDir,
    pub(super) handle: SkyIndexHandle,
    pub(super) generation: GenerationIdentity,
    pub(super) source: SearchSource,
    pub(super) star_to_fact: BTreeMap<StarId, String>,
    pub(super) constellation_ids: HashSet<ConstellationId>,
    pub(super) config: SearchConfig,
    pub(super) ablations: SearchAblations,
    pub(super) provider: Box<dyn EmbeddingProvider>,
    pub(super) strict_no_degradation: bool,
    pub(super) index_ms: f64,
    pub(super) db_bytes: u64,
    pub(super) model_digest: String,
}

/// Formats one delivered Star hit with its resolved Coordinates and without `fp` or code (`C6`, `5-Q2`).
fn format_delivered_star(hit: &StarHit) -> String {
    let mut out = format!(
        "[{:?}] {} ({}): {}",
        hit.kind, hit.constellation, hit.heading, hit.text
    );
    for coord in hit.coordinates.iter().chain(&hit.also) {
        out.push_str("\ncoordinates: ");
        out.push_str(&coord.path);
        if let Some(symbol) = &coord.symbol {
            out.push_str(" · symbol: ");
            out.push_str(symbol);
        }
        if let Some(line) = coord.line {
            out.push_str(&format!(" · line: {line}"));
        }
        out.push_str(&format!(" · state: {:?}", coord.state));
    }
    out
}

fn star_hit_to_item(hit: &StarHit) -> Item {
    let located = hit.coordinates.iter().chain(&hit.also);
    Item {
        path: hit.constellation.clone(),
        text: format_delivered_star(hit),
        // The search delivers a path and a line, never code, so the snippet text is empty.
        snippets: located
            .filter_map(|coordinate| {
                let line = usize::try_from(coordinate.line?).ok()?;
                Some(Snippet {
                    path: coordinate.path.clone(),
                    start: line,
                    end: line,
                    text: String::new(),
                })
            })
            .collect(),
        similarity: hit.similarity,
    }
}

fn sqlite_bytes(data_dir: &std::path::Path) -> u64 {
    let mut total = 0u64;
    if let Ok(paths) = sky_index_artifact_paths(data_dir, PROJECT_ID) {
        for path in paths {
            if let Ok(meta) = std::fs::metadata(&path) {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Stable code of a Coordinate error that stops the index from holding a fact.
fn blocking_code(code: CoordinateErrorCode) -> Option<&'static str> {
    match code {
        CoordinateErrorCode::FpSecret => Some("fp_secret"),
        CoordinateErrorCode::SanitizationFailed => Some("sanitization_failed"),
        _ => None,
    }
}

/// The facts whose code Coordinate Sky refuses to index. Only their IDs and codes are kept.
fn blocking_facts(corpus: &Corpus, root: &std::path::Path) -> Vec<Blocker> {
    let config = default_coordinates_config();
    corpus
        .facts
        .iter()
        .filter_map(|fact| {
            let code = fact.code.as_ref()?;
            let spec = CoordinateSpec::Concrete {
                path: code.path.clone(),
                symbol: code.symbol.clone(),
                fp: code.fp.clone(),
            };
            let error = validate_coordinate_f1_f5(root, &spec, &config).err()?;
            Some(Blocker {
                fact: Some(fact.id.clone()),
                code: blocking_code(error.code)?.to_owned(),
            })
        })
        .collect()
}

impl SkySearch {
    /// Prepares the mode over the frozen corpus using the `5-Q1` paired normalization rules, with
    /// the frozen mock repository as its code. The frozen fixture files are never modified.
    pub fn prepare_frozen(corpus: &Corpus, setup: EmbeddingSetup) -> Result<SkyBuild> {
        let root = tempfile::tempdir()?;
        vault::materialize_with_history(root.path(), false)?;
        let paired = corpus.prepare_paired(root.path())?;
        Self::prepare_in(root, &paired.corpus, setup)
    }

    /// Prepares the mode over the raw (unpaired) frozen corpus without applying `5-Q1` rules,
    /// preserving the `4-Q48` blocked-path check for unmodified corpora.
    pub fn prepare_frozen_raw(corpus: &Corpus, setup: EmbeddingSetup) -> Result<SkyBuild> {
        let root = tempfile::tempdir()?;
        vault::materialize_with_history(root.path(), false)?;
        Self::prepare_in(root, corpus, setup)
    }

    /// Prepares the mode over `corpus`, whose code is already in `root`.
    ///
    /// The whole corpus is rendered and indexed. If Sky refuses a fact, or the index cannot be
    /// built, the result is [`SkyBuild::Blocked`] and the corpus is left as it was.
    pub fn prepare_in(root: TempDir, corpus: &Corpus, setup: EmbeddingSetup) -> Result<SkyBuild> {
        let blockers = blocking_facts(corpus, root.path());
        if !blockers.is_empty() {
            return Ok(SkyBuild::Blocked(BlockedComparison {
                blocked_by: blockers,
            }));
        }
        corpus.render(root.path())?;
        let EmbeddingSetup {
            mut provider,
            mut counter,
            strict_no_degradation,
        } = setup;
        let model_digest = provider.check_model_digest().map_err(describe)?;
        let pin = pinned_embedding_model();
        if strict_no_degradation {
            verify_model_digest(&pin, &model_digest).map_err(describe)?;
        }
        let started = Instant::now();
        let data = tempfile::tempdir()?;
        let mut handle = open_sky_index(data.path(), PROJECT_ID).map_err(describe)?;
        let generation = match rebuild_index(&mut handle, root.path(), BRANCH, HEAD) {
            Ok(generation) => generation,
            Err(error) => {
                // Only the stable code of the failure is reported, never its message.
                let code = serde_json::to_value(error.code)?
                    .as_str()
                    .unwrap_or("index_unavailable")
                    .to_owned();
                return Ok(SkyBuild::Blocked(BlockedComparison {
                    blocked_by: vec![Blocker { fact: None, code }],
                }));
            }
        };
        reconcile_pending_embeddings(
            &handle,
            &generation,
            &pin,
            counter.as_mut(),
            provider.as_mut(),
        )
        .map_err(describe)?;
        let index_ms = started.elapsed().as_secs_f64() * 1_000.0;
        let db_bytes = sqlite_bytes(data.path());
        let source = SearchSource::load(
            &handle,
            &generation,
            Some(root.path().to_path_buf()),
            Vec::new(),
            Vec::new(),
        )
        .map_err(describe)?;
        let star_to_fact = corpus
            .facts
            .iter()
            .map(|fact| (StarId(vault::id("star", &fact.id)), fact.id.clone()))
            .collect();
        let constellation_ids = corpus
            .facts
            .iter()
            .map(|fact| ConstellationId(vault::id("con", &fact.constellation.path)))
            .collect();
        Ok(SkyBuild::Ready(Box::new(Self {
            _root: root,
            _data: data,
            handle,
            generation,
            source,
            star_to_fact,
            constellation_ids,
            config: default_search_config(),
            ablations: SearchAblations::default(),
            provider,
            strict_no_degradation,
            index_ms,
            db_bytes,
            model_digest,
        })))
    }

    pub fn set_ablations(&mut self, ablations: SearchAblations) {
        self.ablations = ablations;
    }

    pub fn set_config(&mut self, config: SearchConfig) {
        self.config = config;
    }

    pub fn config(&self) -> &SearchConfig {
        &self.config
    }

    pub fn index_ms(&self) -> f64 {
        self.index_ms
    }

    pub fn db_bytes(&self) -> u64 {
        self.db_bytes
    }

    pub fn model_digest(&self) -> &str {
        &self.model_digest
    }

    pub fn star_count(&self) -> usize {
        self.star_to_fact.len()
    }

    fn build_context_and_request(
        &self,
        question: &Question,
        scope: SkyScope,
    ) -> (HostSearchContext, SearchRequest) {
        match scope {
            SkyScope::FeatureStage => {
                let feature_path = format!("features/{}.md", question.feature);
                let feature_id = ConstellationId(vault::id("con", &feature_path));
                let has_feature = self.constellation_ids.contains(&feature_id);
                let context = HostSearchContext {
                    project_id: PROJECT_ID.to_owned(),
                    branch_ref: BRANCH.to_owned(),
                    head_oid: HEAD.to_owned(),
                    execution_id: question.id.clone(),
                    active_feature_constellation: has_feature.then_some(feature_id),
                    required_context_paths: Vec::new(),
                    active_stage_role: Some(question.stage.clone()),
                    stage_allowed_kinds: None,
                };
                let request = SearchRequest {
                    queries: vec![SearchQuery::Stage {
                        query: question.text.clone(),
                    }],
                };
                (context, request)
            }
            SkyScope::Project => {
                let context = HostSearchContext {
                    project_id: PROJECT_ID.to_owned(),
                    branch_ref: BRANCH.to_owned(),
                    head_oid: HEAD.to_owned(),
                    execution_id: question.id.clone(),
                    active_feature_constellation: None,
                    required_context_paths: Vec::new(),
                    active_stage_role: None,
                    stage_allowed_kinds: None,
                };
                let request = SearchRequest {
                    queries: vec![SearchQuery::Project {
                        query: question.text.clone(),
                    }],
                };
                (context, request)
            }
        }
    }

    pub(super) fn execute_with_vectors(
        &self,
        question: &Question,
        scope: SkyScope,
        vectors: &QueryEmbeddings,
        embed_ms: f64,
        started: Instant,
        enforce_strict: bool,
    ) -> Result<ScopedSkyDelivery> {
        self.execute_with_vectors_and_weights(
            question,
            scope,
            vectors,
            embed_ms,
            started,
            enforce_strict,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute_with_vectors_and_weights(
        &self,
        question: &Question,
        scope: SkyScope,
        vectors: &QueryEmbeddings,
        embed_ms: f64,
        started: Instant,
        enforce_strict: bool,
        line_weights_override: Option<LineWeightTable>,
    ) -> Result<ScopedSkyDelivery> {
        let (context, request) = self.build_context_and_request(question, scope);
        let package_stars: Vec<StarHit> = if scope == SkyScope::FeatureStage
            && let Some(feature_id) = context.active_feature_constellation.as_ref()
        {
            let ids = feature_star_ids_in_document_order(
                &self.handle,
                &self.generation,
                feature_id,
                self.config.initial_feature_stars,
            )
            .map_err(describe)?;
            let projected =
                project_initial_feature_stars(&context, &self.config, &self.source, &ids);
            let pkg = build_initial_feature_package(
                &context,
                &projected,
                &SearchBudget { used: 0, limit: 1 },
                &self.config,
            );
            pkg.stars
        } else {
            Vec::new()
        };

        let outcome = execute_search_with_weights(
            &SearchInputs {
                context: &context,
                request: &request,
                config: &self.config,
                ablations: self.ablations,
                sources: std::slice::from_ref(&self.source),
                query_vectors: vectors,
                budget: SearchBudget { used: 1, limit: 1 },
            },
            line_weights_override,
        )
        .map_err(describe)?;

        if enforce_strict && outcome.response.degraded.is_some() {
            return Err(format!(
                "Sky degraded to BM25 on {} under strict real measurement (5-Q2)",
                question.id
            )
            .into());
        }

        let group = outcome.response.results.first().ok_or("empty response")?;
        let trace = outcome.traces.first().ok_or("missing trace")?;
        let search_stars = &group.stars;
        let latency_ms = started.elapsed().as_secs_f64() * 1_000.0;
        let strategy = trace.strategies.join("+");
        let degraded = outcome
            .response
            .degraded
            .map(|reason| serde_json::to_value(reason).unwrap_or(Value::Null))
            .and_then(|v| v.as_str().map(str::to_owned));

        let map_facts = |stars: &[StarHit]| -> Vec<String> {
            stars
                .iter()
                .filter_map(|hit| self.star_to_fact.get(&hit.id).cloned())
                .collect()
        };

        let search_items: Vec<Item> = search_stars.iter().map(star_hit_to_item).collect();
        let search_facts = map_facts(search_stars);
        let base_trace = json!({
            "search_trace": serde_json::to_value(trace)?,
            "embed_ms": embed_ms,
            "package_star_count": package_stars.len(),
            "search_star_count": search_stars.len(),
            "degraded": degraded,
        });

        match scope {
            SkyScope::FeatureStage => {
                // 5-Q2 main comparison: deduplicated union, initial feature package first.
                let mut seen: HashSet<&StarId> = HashSet::new();
                let mut merged: Vec<&StarHit> =
                    Vec::with_capacity(package_stars.len() + search_stars.len());
                for star in &package_stars {
                    if seen.insert(&star.id) {
                        merged.push(star);
                    }
                }
                for star in search_stars {
                    if seen.insert(&star.id) {
                        merged.push(star);
                    }
                }
                let merged_items: Vec<Item> = merged.iter().map(|s| star_hit_to_item(s)).collect();
                let merged_facts: Vec<String> = merged
                    .iter()
                    .filter_map(|hit| self.star_to_fact.get(&hit.id).cloned())
                    .collect();
                let delivery = Delivery {
                    items: merged_items,
                    latency_ms,
                    strategy: strategy.clone(),
                    trace: base_trace.clone(),
                };
                let search_only = Delivery {
                    items: search_items,
                    latency_ms,
                    strategy,
                    trace: base_trace,
                };
                Ok(ScopedSkyDelivery {
                    delivery,
                    search_only: Some(search_only),
                    facts_in_order: merged_facts,
                    search_only_facts_in_order: Some(search_facts),
                    package_star_count: package_stars.len(),
                    search_star_count: search_stars.len(),
                    embed_ms,
                    degraded,
                })
            }
            SkyScope::Project => Ok(ScopedSkyDelivery {
                delivery: Delivery {
                    items: search_items,
                    latency_ms,
                    strategy,
                    trace: base_trace,
                },
                search_only: None,
                facts_in_order: search_facts,
                search_only_facts_in_order: None,
                package_star_count: 0,
                search_star_count: search_stars.len(),
                embed_ms,
                degraded,
            }),
        }
    }

    /// Runs one scoped Sky retrieval with live query embedding (`5-Q2`).
    pub fn retrieve_scoped(
        &mut self,
        question: &Question,
        scope: SkyScope,
    ) -> Result<ScopedSkyDelivery> {
        let started = Instant::now();
        let (_, request) = self.build_context_and_request(question, scope);
        let embed_started = Instant::now();
        let vectors =
            embed_search_queries(&request, Some(self.provider.as_mut())).map_err(describe)?;
        let embed_ms = embed_started.elapsed().as_secs_f64() * 1_000.0;
        if self.strict_no_degradation
            && vectors
                .vectors()
                .iter()
                .any(|v| matches!(v, QueryVector::Unavailable))
        {
            return Err(format!(
                "Ollama query embedding unavailable on {} under strict real measurement (5-Q2)",
                question.id
            )
            .into());
        }
        self.execute_with_vectors(
            question,
            scope,
            &vectors,
            embed_ms,
            started,
            self.strict_no_degradation,
        )
    }

    /// Runs one degraded lexical BM25 retrieval (`5-Q2` separate record).
    pub fn retrieve_degraded_bm25(
        &mut self,
        question: &Question,
        scope: SkyScope,
    ) -> Result<ScopedSkyDelivery> {
        let started = Instant::now();
        let (_, request) = self.build_context_and_request(question, scope);
        let vectors = QueryEmbeddings::unavailable(&request);
        self.execute_with_vectors(question, scope, &vectors, 0.0, started, false)
    }

    /// Serves one-question-at-a-time JSONL requests over `reader`/`writer` (`5-Q2`, `5-Q4`).
    pub fn serve_jsonl(
        &mut self,
        corpus: &Corpus,
        mut reader: impl BufRead,
        mut writer: impl Write,
    ) -> Result<()> {
        let by_id: BTreeMap<&str, &Question> = corpus
            .questions
            .iter()
            .map(|q| (q.id.as_str(), q))
            .collect();
        let ready = json!({
            "ready": true,
            "index_ms": self.index_ms,
            "db_bytes": self.db_bytes,
            "stars": self.star_to_fact.len(),
            "questions": corpus.questions.len(),
            "model_digest": self.model_digest,
        });
        writeln!(writer, "{ready}")?;
        writer.flush()?;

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
            let condition = req
                .get("condition")
                .and_then(Value::as_str)
                .ok_or("missing condition")?;
            let scope = match condition {
                "sky_a" => SkyScope::FeatureStage,
                "sky_b" => SkyScope::Project,
                other => return Err(format!("unknown Sky condition: {other}").into()),
            };
            let question = *by_id
                .get(qid)
                .ok_or_else(|| format!("unknown question id: {qid}"))?;
            let result = self.retrieve_scoped(question, scope)?;
            let metrics_val = score(question, &corpus.facts, &result.delivery);
            let search_only_val = result.search_only.as_ref().map(|d| {
                json!({
                    "metrics": score(question, &corpus.facts, d),
                    "facts_in_order": result.search_only_facts_in_order,
                    "star_count": result.search_star_count,
                })
            });
            let reply = json!({
                "question": question.id,
                "condition": condition,
                "category": question.category,
                "feature": question.feature,
                "stage": question.stage,
                "names_feature": question.names_feature,
                "strategy": result.delivery.strategy,
                "in_process_latency_ms": result.delivery.latency_ms,
                "embed_ms": result.embed_ms,
                "package_star_count": result.package_star_count,
                "search_star_count": result.search_star_count,
                "degraded": result.degraded,
                "facts_in_order": result.facts_in_order,
                "metrics": metrics_val,
                "search_only": search_only_val,
            });
            writeln!(writer, "{reply}")?;
            writer.flush()?;
        }
        Ok(())
    }

    /// Runs all 8 `4-Q45` ablation variants over `corpus` with precomputed query embeddings,
    /// reporting scope `(a)` (`package + search` and `search_only`) and scope `(b)` separately.
    pub fn run_ablations(&mut self, corpus: &Corpus) -> Result<Value> {
        let mut query_vecs: Vec<(QueryEmbeddings, f64)> =
            Vec::with_capacity(corpus.questions.len());
        for question in &corpus.questions {
            let req = SearchRequest {
                queries: vec![SearchQuery::Project {
                    query: question.text.clone(),
                }],
            };
            let t0 = Instant::now();
            let vecs =
                embed_search_queries(&req, Some(self.provider.as_mut())).map_err(describe)?;
            let embed_ms = t0.elapsed().as_secs_f64() * 1_000.0;
            if self.strict_no_degradation
                && vecs
                    .vectors()
                    .iter()
                    .any(|v| matches!(v, QueryVector::Unavailable))
            {
                return Err(format!(
                    "Ollama query embedding unavailable on {} during ablations",
                    question.id
                )
                .into());
            }
            query_vecs.push((vecs, embed_ms));
        }

        let saved_ablations = self.ablations;
        let mut variants_out = Vec::new();
        for (name, ablations) in variants() {
            self.set_ablations(ablations);
            let mut rows_a = Vec::with_capacity(corpus.questions.len());
            let mut rows_a_search = Vec::with_capacity(corpus.questions.len());
            let mut rows_b = Vec::with_capacity(corpus.questions.len());
            for (question, (vecs, embed_ms)) in corpus.questions.iter().zip(&query_vecs) {
                let res_a = self.execute_with_vectors(
                    question,
                    SkyScope::FeatureStage,
                    vecs,
                    *embed_ms,
                    Instant::now(),
                    self.strict_no_degradation,
                )?;
                rows_a.push(json!({
                    "id": question.id,
                    "category": question.category,
                    "strategy": res_a.delivery.strategy,
                    "metrics": score(question, &corpus.facts, &res_a.delivery),
                }));
                if let Some(so) = &res_a.search_only {
                    rows_a_search.push(json!({
                        "id": question.id,
                        "category": question.category,
                        "strategy": so.strategy,
                        "metrics": score(question, &corpus.facts, so),
                    }));
                }
                let res_b = self.execute_with_vectors(
                    question,
                    SkyScope::Project,
                    vecs,
                    *embed_ms,
                    Instant::now(),
                    self.strict_no_degradation,
                )?;
                rows_b.push(json!({
                    "id": question.id,
                    "category": question.category,
                    "strategy": res_b.delivery.strategy,
                    "metrics": score(question, &corpus.facts, &res_b.delivery),
                }));
            }
            variants_out.push(json!({
                "variant": name,
                "ablations": serde_json::to_value(ablations)?,
                "scope_a_package_plus_search": summarize(&rows_a),
                "scope_a_search_only": summarize(&rows_a_search),
                "scope_b_project": summarize(&rows_b),
            }));
        }
        self.set_ablations(saved_ablations);
        Ok(json!({
            "mode": "sky-ablations-real",
            "status": "ready",
            "model_digest": self.model_digest,
            "questions": corpus.questions.len(),
            "variants": variants_out,
        }))
    }

    /// Runs degraded BM25 mode once over `corpus` for separate reporting (`5-Q2`).
    pub fn run_degraded_bm25(&mut self, corpus: &Corpus) -> Result<Value> {
        let mut rows_a = Vec::with_capacity(corpus.questions.len());
        let mut rows_a_search = Vec::with_capacity(corpus.questions.len());
        let mut rows_b = Vec::with_capacity(corpus.questions.len());
        for question in &corpus.questions {
            let res_a = self.retrieve_degraded_bm25(question, SkyScope::FeatureStage)?;
            rows_a.push(json!({
                "id": question.id,
                "category": question.category,
                "strategy": res_a.delivery.strategy,
                "degraded": res_a.degraded,
                "metrics": score(question, &corpus.facts, &res_a.delivery),
            }));
            if let Some(so) = &res_a.search_only {
                rows_a_search.push(json!({
                    "id": question.id,
                    "category": question.category,
                    "strategy": so.strategy,
                    "degraded": res_a.degraded,
                    "metrics": score(question, &corpus.facts, so),
                }));
            }
            let res_b = self.retrieve_degraded_bm25(question, SkyScope::Project)?;
            rows_b.push(json!({
                "id": question.id,
                "category": question.category,
                "strategy": res_b.delivery.strategy,
                "degraded": res_b.degraded,
                "metrics": score(question, &corpus.facts, &res_b.delivery),
            }));
        }
        Ok(json!({
            "mode": "sky-degraded-bm25",
            "status": "ready",
            "questions": corpus.questions.len(),
            "scope_a_package_plus_search": { "summary": summarize(&rows_a), "rows": rows_a },
            "scope_a_search_only": { "summary": summarize(&rows_a_search), "rows": rows_a_search },
            "scope_b_project": { "summary": summarize(&rows_b), "rows": rows_b },
        }))
    }

    /// Runs every variant over every `stride`-th question and scores it with the shared metrics.
    pub fn run(&mut self, corpus: &Corpus, stride: usize) -> Result<Value> {
        let questions: Vec<&Question> = corpus.questions.iter().step_by(stride.max(1)).collect();
        let mut variants_out = Vec::new();
        for (name, ablations) in variants() {
            self.set_ablations(ablations);
            let mut rows = Vec::with_capacity(questions.len());
            for question in &questions {
                let delivery = self.retrieve(question, Mode::Native)?;
                rows.push(json!({
                    "id": question.id,
                    "category": question.category,
                    "strategy": delivery.strategy,
                    "metrics": score(question, &corpus.facts, &delivery),
                }));
            }
            variants_out.push(json!({
                "variant": name,
                "ablations": serde_json::to_value(ablations)?,
                "summary": summarize(&rows),
                "rows": rows,
            }));
        }
        Ok(json!({
            "mode": "sky-search",
            "status": "ready",
            "questions": questions.len(),
            "variants": variants_out,
        }))
    }
}

impl RetrievalSystem for SkySearch {
    fn retrieve(&mut self, question: &Question, _mode: Mode) -> Result<Delivery> {
        let scoped = self.retrieve_scoped(question, SkyScope::Project)?;
        Ok(scoped.delivery)
    }
}

/// Runs the comparison over `corpus` with its code in `root`: the result of a ready run, or the
/// blocked state.
pub fn compare_in(
    root: TempDir,
    corpus: &Corpus,
    setup: EmbeddingSetup,
    stride: usize,
) -> Result<Value> {
    match SkySearch::prepare_in(root, corpus, setup)? {
        SkyBuild::Ready(mut mode) => mode.run(corpus, stride),
        SkyBuild::Blocked(blocked) => Ok(blocked.to_value()),
    }
}

/// Runs the comparison over the frozen corpus with the deterministic provider and returns the raw
/// result for the phase file. While the frozen corpus has a fact Sky refuses, the result is the
/// blocked state.
pub fn run_deterministic(corpus: &Corpus, stride: usize) -> Result<Value> {
    match SkySearch::prepare_frozen(corpus, EmbeddingSetup::deterministic())? {
        SkyBuild::Ready(mut mode) => mode.run(corpus, stride),
        SkyBuild::Blocked(blocked) => Ok(blocked.to_value()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Code, Fact, Location, Note};
    use super::*;
    use std::collections::BTreeSet;

    const PARCELS_CODE: &str = "HEAVY_LIMIT = 30000\n\n\ndef lane_for(grams):\n    return grams > HEAVY_LIMIT\n\n\ndef label_for(parcel):\n    return parcel.upper() + \"-LBL\"\n";
    const NOTICE_CODE: &str =
        "NOTICE_TEXT = \"this notice text is longer than sixteen characters\"\n";

    fn fact(id: &str, text: &str, path: &str, code: Option<(&str, &str)>) -> Fact {
        Fact {
            id: id.to_owned(),
            text: text.to_owned(),
            kind: "behavior".to_owned(),
            feature: "parcels".to_owned(),
            constellation: Note {
                path: path.to_owned(),
                r#type: "component".to_owned(),
                heading: "Stars".to_owned(),
            },
            code: code.map(|(file, fp)| Code {
                path: file.to_owned(),
                symbol: None,
                lines: [1, 1],
                fp: fp.to_owned(),
            }),
            relations: Vec::new(),
            confusable_with: Vec::new(),
        }
    }

    fn question(id: &str, text: &str, required: &[&str], category: &str) -> Question {
        Question {
            id: id.to_owned(),
            text: text.to_owned(),
            required_facts: required.iter().map(|f| (*f).to_owned()).collect(),
            expected_location: None::<Location>,
            feature: "parcels".to_owned(),
            stage: "implement".to_owned(),
            category: category.to_owned(),
            chain: Vec::new(),
            names_feature: false,
        }
    }

    /// A small corpus and repository that Sky can hold whole, independent of the frozen corpus.
    fn synthetic(refused: bool) -> (Corpus, TempDir) {
        let root = tempfile::tempdir().expect("repository");
        vault::write(root.path(), "src/parcels.py", PARCELS_CODE).expect("code");
        let mut facts = vec![
            fact(
                "S0001",
                "A parcel above the weight limit is routed to the heavy lane.",
                "components/parcels.md",
                Some(("src/parcels.py", "return grams > HEAVY_LIMIT")),
            ),
            fact(
                "S0002",
                "Every parcel receives a shipping label with a fixed suffix.",
                "components/parcels.md",
                Some(("src/parcels.py", "return parcel.upper()")),
            ),
            Fact {
                kind: "decision".to_owned(),
                ..fact(
                    "S0003",
                    "Carrier contracts are renewed once a year by the finance team.",
                    "components/carriers.md",
                    None,
                )
            },
        ];
        if refused {
            vault::write(root.path(), "src/notice.py", NOTICE_CODE).expect("code");
            facts.push(fact(
                "S0004",
                "The notice text is shown to the customer.",
                "components/carriers.md",
                Some(("src/notice.py", "NOTICE_TEXT")),
            ));
        }
        let questions = vec![
            question(
                "Q1",
                "Which lane takes a parcel above the weight limit?",
                &["S0001"],
                "lookup",
            ),
            question(
                "Q2",
                "Does every parcel receive a shipping label with a fixed suffix?",
                &["S0002"],
                "lookup",
            ),
            question("Q3", "Zxqv wlrk plmt?", &[], "unanswered"),
        ];
        (Corpus { facts, questions }, root)
    }

    fn ready(build: SkyBuild) -> Box<SkySearch> {
        match build {
            SkyBuild::Ready(mode) => mode,
            SkyBuild::Blocked(blocked) => panic!("the comparison was blocked: {blocked:?}"),
        }
    }

    #[test]
    fn the_synthetic_corpus_runs_every_ablation_variant_without_the_frozen_corpus() {
        let (corpus, root) = synthetic(false);
        let mut mode = ready(
            SkySearch::prepare_in(root, &corpus, EmbeddingSetup::deterministic()).expect("prepare"),
        );
        let result = mode.run(&corpus, 1).expect("run the variants");
        assert_eq!(result["status"], "ready");
        assert_eq!(result["questions"], 3);
        let variants = result["variants"].as_array().expect("variants");
        let names: Vec<&str> = variants
            .iter()
            .filter_map(|variant| variant["variant"].as_str())
            .collect();
        assert_eq!(
            names,
            [
                "baseline",
                "without_routed_list",
                "without_flat_list",
                "without_lexical_list",
                "without_line_expansion",
                "without_title_boost",
                "without_backlinks",
                "without_stage_weights",
            ]
        );
        let strategies = |name: &str| -> BTreeSet<String> {
            variants
                .iter()
                .find(|variant| variant["variant"] == name)
                .and_then(|variant| variant["rows"].as_array())
                .expect("rows")
                .iter()
                .filter_map(|row| row["strategy"].as_str().map(str::to_owned))
                .collect()
        };
        assert_eq!(
            strategies("baseline"),
            BTreeSet::from(["routed+flat+bm25".to_owned()])
        );
        assert_eq!(
            strategies("without_routed_list"),
            BTreeSet::from(["flat+bm25".to_owned()])
        );
        assert_eq!(
            strategies("without_flat_list"),
            BTreeSet::from(["routed+bm25".to_owned()])
        );
        assert_eq!(
            strategies("without_lexical_list"),
            BTreeSet::from(["routed+flat".to_owned()])
        );
        for variant in variants {
            assert_eq!(variant["rows"].as_array().expect("rows").len(), 3);
        }
        // The deterministic provider is wired end to end: each answerable question receives the
        // Star that carries its required fact, and the unanswered one receives none.
        let baseline = variants[0]["rows"].as_array().expect("rows");
        for row in &baseline[..2] {
            assert_eq!(
                row["metrics"]["recall_all"], 1.0,
                "{} must find its fact",
                row["id"]
            );
        }
        assert_eq!(baseline[2]["metrics"]["correct_refusal"], true);
        assert!(variants[0]["summary"]["tokens"]["n"].as_u64().expect("n") > 0);
    }

    #[test]
    fn a_digest_mismatch_degrades_every_question_to_lexical_results() {
        let (corpus, root) = synthetic(false);
        let mut mode = ready(
            SkySearch::prepare_in(root, &corpus, EmbeddingSetup::deterministic()).expect("prepare"),
        );
        // The index is built with a good provider; only the query provider disagrees.
        mode.provider = Box::new(HashingEmbeddingProvider::with_digest("0".repeat(64)));
        let delivery = mode
            .retrieve(&corpus.questions[0], Mode::Native)
            .expect("degraded retrieval still answers");
        assert_eq!(delivery.strategy, "bm25");
        assert!(delivery.items.iter().all(|item| item.similarity.is_none()));
        assert_eq!(delivery.trace["degraded"], "embeddings_unavailable");
    }

    #[test]
    fn a_refused_fact_blocks_the_comparison_and_leaves_the_corpus_and_the_fingerprint_alone() {
        let (corpus, root) = synthetic(true);
        let before = serde_json::to_string(&corpus.facts).expect("facts");
        let build =
            SkySearch::prepare_in(root, &corpus, EmbeddingSetup::deterministic()).expect("prepare");
        let SkyBuild::Blocked(blocked) = build else {
            panic!("a refused fact must block the comparison");
        };
        assert_eq!(
            blocked.blocked_by,
            [Blocker {
                fact: Some("S0004".to_owned()),
                code: "fp_secret".to_owned()
            }]
        );
        let value = blocked.to_value();
        assert_eq!(value["status"], "blocked");
        assert!(value.get("variants").is_none() && value.get("questions").is_none());
        let text = value.to_string();
        for forbidden in ["NOTICE_TEXT", "sixteen", "this notice text"] {
            assert!(
                !text.contains(forbidden),
                "{forbidden} leaked into the report"
            );
        }
        assert_eq!(
            serde_json::to_string(&corpus.facts).expect("facts"),
            before,
            "the corpus is neither filtered nor edited"
        );
        assert_eq!(corpus.facts.len(), 4);

        // The same helper with the refused fact removed runs normally.
        let (clean, clean_root) = synthetic(false);
        let result =
            compare_in(clean_root, &clean, EmbeddingSetup::deterministic(), 1).expect("comparison");
        assert_eq!(result["status"], "ready");
    }

    #[test]
    fn the_raw_frozen_corpus_is_blocked_and_the_paired_corpus_indexes_cleanly() {
        let corpus = Corpus::load().expect("frozen corpus");
        let before = serde_json::to_string(&corpus.facts).expect("facts");
        let refused_fp = corpus
            .facts
            .iter()
            .find(|fact| fact.id == "F0162")
            .and_then(|fact| fact.code.as_ref())
            .map(|code| code.fp.clone())
            .expect("the refused fact");

        // Raw (unpaired) corpus still triggers the 4-Q48 blocked path without leaking `fp`.
        let raw_build = SkySearch::prepare_frozen_raw(&corpus, EmbeddingSetup::deterministic())
            .expect("raw prepare");
        let SkyBuild::Blocked(blocked) = raw_build else {
            panic!("raw frozen corpus must remain blocked on F0162");
        };
        let raw_value = blocked.to_value();
        assert_eq!(raw_value["status"], "blocked");
        assert_eq!(
            raw_value["blocked_by"],
            json!([{"fact": "F0162", "code": "fp_secret"}])
        );
        assert!(raw_value.get("variants").is_none(), "no comparative table");
        assert!(!raw_value.to_string().contains(&refused_fp));

        // Paired corpus (5-Q1 rules) indexes all 298 facts cleanly with status=ready.
        let paired_build = SkySearch::prepare_frozen(&corpus, EmbeddingSetup::deterministic())
            .expect("paired prepare");
        let SkyBuild::Ready(mut mode) = paired_build else {
            panic!("paired frozen corpus must index cleanly without blocked status");
        };
        let result = mode.run(&corpus, 12).expect("paired deterministic run");
        assert_eq!(result["status"], "ready");
        assert_eq!(result["questions"], 12);
        assert_eq!(serde_json::to_string(&corpus.facts).expect("facts"), before);
        super::super::manifest().expect("the frozen data and its manifest are unchanged");
    }

    /// Counts the documents the index asks it to measure, so a test sees which counter runs.
    struct CountingCounter(std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl DocumentTokenCounter for CountingCounter {
        fn count_content_tokens(
            &mut self,
            _pin: &ikore_sky::index::EmbeddingModelPin,
            content: &str,
        ) -> std::result::Result<usize, ikore_sky::index::IndexError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(content.split_whitespace().count().max(1))
        }
    }

    #[test]
    fn the_counter_comes_with_the_setup_and_a_real_model_must_bring_its_own() {
        let (corpus, root) = synthetic(false);
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let setup = EmbeddingSetup::exact(
            Box::new(HashingEmbeddingProvider::new()),
            Box::new(CountingCounter(std::sync::Arc::clone(&calls))),
        );
        let build = SkySearch::prepare_in(root, &corpus, setup).expect("prepare");
        assert!(matches!(build, SkyBuild::Ready(_)));
        assert!(
            calls.load(std::sync::atomic::Ordering::SeqCst) > 0,
            "the counter of the setup measured the documents; no counter is hard-wired"
        );
    }

    #[test]
    fn scoped_retrieval_delivers_feature_package_first_coordinates_without_fp_and_serves_jsonl() {
        let corpus = Corpus::load().expect("frozen corpus");
        let mut mode = ready(
            SkySearch::prepare_frozen(&corpus, EmbeddingSetup::deterministic()).expect("prepare"),
        );

        // Scope (a): active feature package first + deduplicated Stage search, search_only separate.
        let q = &corpus.questions[0];
        let scoped_a = mode
            .retrieve_scoped(q, SkyScope::FeatureStage)
            .expect("scope a");
        assert_eq!(scoped_a.package_star_count, 6);
        assert!(scoped_a.search_only.is_some());
        assert!(scoped_a.facts_in_order.len() >= scoped_a.package_star_count);
        // No duplicate fact IDs in the union delivery.
        let unique: BTreeSet<&String> = scoped_a.facts_in_order.iter().collect();
        assert_eq!(unique.len(), scoped_a.facts_in_order.len());
        // Delivered text includes resolved coordinates and never leaks any fp string.
        let delivered_blob: String = scoped_a
            .delivery
            .items
            .iter()
            .map(|i| i.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(delivered_blob.contains("coordinates: "));
        assert!(delivered_blob.contains("line: "));
        for fact in &corpus.facts {
            if let Some(code) = &fact.code {
                assert!(
                    !delivered_blob.contains(&code.fp),
                    "delivered Star text must not leak fp of {}",
                    fact.id
                );
            }
        }

        // Scope (b): project search with no initial package.
        let scoped_b = mode.retrieve_scoped(q, SkyScope::Project).expect("scope b");
        assert_eq!(scoped_b.package_star_count, 0);
        assert!(scoped_b.search_only.is_none());

        // Strict no-degradation mode aborts on digest mismatch instead of returning BM25.
        mode.strict_no_degradation = true;
        mode.provider = Box::new(HashingEmbeddingProvider::with_digest("0".repeat(64)));
        assert!(
            mode.retrieve_scoped(q, SkyScope::Project).is_err(),
            "strict real measurement must abort instead of degrading to BM25"
        );
        // Restore good provider for JSONL serve + degraded BM25 check.
        mode.strict_no_degradation = false;
        mode.provider = Box::new(HashingEmbeddingProvider::new());

        let input = format!(
            "{{\"question\":\"{}\",\"condition\":\"sky_a\"}}\n{{\"question\":\"{}\",\"condition\":\"sky_b\"}}\n{{\"command\":\"quit\"}}\n",
            q.id, q.id
        );
        let mut output = Vec::new();
        mode.serve_jsonl(&corpus, std::io::Cursor::new(input), &mut output)
            .expect("serve_jsonl");
        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["ready"], true);
        assert_eq!(lines[0]["stars"], 298);
        assert_eq!(lines[1]["condition"], "sky_a");
        assert!(lines[1]["search_only"].is_object());
        assert_eq!(lines[2]["condition"], "sky_b");
        assert!(lines[2]["search_only"].is_null());

        // Separate BM25 degraded mode runs cleanly on demand.
        let degraded = mode
            .retrieve_degraded_bm25(q, SkyScope::Project)
            .expect("bm25");
        assert_eq!(degraded.delivery.strategy, "bm25");
        assert_eq!(degraded.degraded.as_deref(), Some("embeddings_unavailable"));
    }
}
