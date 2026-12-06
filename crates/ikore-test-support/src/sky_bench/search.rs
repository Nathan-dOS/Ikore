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
use ikore_sky::coordinates::{
    CoordinateErrorCode, CoordinateSpec, default_coordinates_config, validate_coordinate_f1_f5,
};
use ikore_sky::index::{
    DocumentTokenCounter, EmbeddingProvider, open_sky_index, pinned_embedding_model, rebuild_index,
    reconcile_pending_embeddings,
};
use ikore_sky::search::{
    HashingEmbeddingProvider, HostSearchContext, SearchAblations, SearchBudget, SearchConfig,
    SearchInputs, SearchQuery, SearchRequest, SearchSource, WordTokenCounter,
    default_search_config, embed_search_queries, execute_search,
};
use serde_json::{Value, json};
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
}

impl EmbeddingSetup {
    /// The deterministic hashing double with the word counter. It measures no retrieval quality.
    pub fn deterministic() -> Self {
        Self {
            provider: Box::new(HashingEmbeddingProvider::new()),
            counter: Box::new(WordTokenCounter),
        }
    }

    /// A provider with the exact counter of its model (`4-Q38`).
    pub fn exact(
        provider: Box<dyn EmbeddingProvider>,
        counter: Box<dyn DocumentTokenCounter>,
    ) -> Self {
        Self { provider, counter }
    }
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
    _root: TempDir,
    _data: TempDir,
    source: SearchSource,
    config: SearchConfig,
    ablations: SearchAblations,
    provider: Box<dyn EmbeddingProvider>,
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
        } = setup;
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
            &pinned_embedding_model(),
            counter.as_mut(),
            provider.as_mut(),
        )
        .map_err(describe)?;
        let source = SearchSource::load(
            &handle,
            &generation,
            Some(root.path().to_path_buf()),
            Vec::new(),
            Vec::new(),
        )
        .map_err(describe)?;
        Ok(SkyBuild::Ready(Box::new(Self {
            _root: root,
            _data: data,
            source,
            config: default_search_config(),
            ablations: SearchAblations::default(),
            provider,
        })))
    }

    pub fn set_ablations(&mut self, ablations: SearchAblations) {
        self.ablations = ablations;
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
        let started = Instant::now();
        let request = SearchRequest {
            queries: vec![SearchQuery::Project {
                query: question.text.clone(),
            }],
        };
        let vectors =
            embed_search_queries(&request, Some(self.provider.as_mut())).map_err(describe)?;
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
        let outcome = execute_search(&SearchInputs {
            context: &context,
            request: &request,
            config: &self.config,
            ablations: self.ablations,
            sources: std::slice::from_ref(&self.source),
            query_vectors: &vectors,
            budget: SearchBudget { used: 1, limit: 1 },
        })
        .map_err(describe)?;
        let group = outcome.response.results.first().ok_or("empty response")?;
        let trace = outcome.traces.first().ok_or("missing trace")?;
        let items = group
            .stars
            .iter()
            .map(|hit| {
                let located = hit.coordinates.iter().chain(&hit.also);
                Item {
                    path: hit.constellation.clone(),
                    text: hit.text.clone(),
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
            })
            .collect();
        Ok(Delivery {
            items,
            latency_ms: started.elapsed().as_secs_f64() * 1_000.0,
            strategy: trace.strategies.join("+"),
            trace: serde_json::to_value(trace)?,
        })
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
}
