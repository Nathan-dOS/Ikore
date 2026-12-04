//! Sky search mode of the baseline harness (`4-Q45`).
//!
//! The mode generates the Observatory of the frozen corpus in a temporary folder, rebuilds the
//! Sky index, and runs the explicit search API for each question, with and without each
//! ablation. The embedding provider is injected: the tests and the default phase use a
//! deterministic double, and the real measurements of Layer 5 inject the real model. Nothing here
//! changes the corpus, the manifest, the questions, or the legacy phases.
//!
//! `metrics::Sky` stays as the Layer 5 placeholder of the paired comparison with the legacy
//! system. [`SkySearch`] is the runnable mode of this slice.

use super::metrics::{Delivery, Item, Mode, RetrievalSystem, Snippet, score, summarize};
use super::{Corpus, Question, Result, vault};
use ikore_sky::coordinates::{
    CoordinateErrorCode, CoordinateSpec, default_coordinates_config, validate_coordinate_f1_f5,
};
use ikore_sky::index::{
    EmbeddingProvider, open_sky_index, pinned_embedding_model, rebuild_index,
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

/// The Sky search over the frozen corpus, behind an injectable embedding provider.
pub struct SkySearch {
    excluded_facts: Vec<String>,
    _root: TempDir,
    _data: TempDir,
    source: SearchSource,
    config: SearchConfig,
    ablations: SearchAblations,
    provider: Box<dyn EmbeddingProvider>,
}

impl SkySearch {
    /// Builds the Observatory of `corpus`, indexes it, and embeds every Star and Constellation.
    pub fn build(corpus: &Corpus, mut provider: Box<dyn EmbeddingProvider>) -> Result<Self> {
        let root = tempfile::tempdir()?;
        vault::materialize_with_history(root.path(), false)?;
        let (corpus, excluded_facts) = without_rejected_facts(corpus, root.path());
        corpus.render_formats(root.path(), false, true)?;
        let data = tempfile::tempdir()?;
        let mut handle = open_sky_index(data.path(), PROJECT_ID).map_err(describe)?;
        let generation = rebuild_index(&mut handle, root.path(), BRANCH, HEAD).map_err(describe)?;
        reconcile_pending_embeddings(
            &handle,
            &generation,
            &pinned_embedding_model(),
            &mut WordTokenCounter,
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
        Ok(Self {
            excluded_facts,
            _root: root,
            _data: data,
            source,
            config: default_search_config(),
            ablations: SearchAblations::default(),
            provider,
        })
    }

    /// Builds the mode with the deterministic hashing provider. It measures no retrieval quality.
    pub fn deterministic(corpus: &Corpus) -> Result<Self> {
        Self::build(corpus, Box::new(HashingEmbeddingProvider::new()))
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
            "excluded_facts": self.excluded_facts,
            "questions": questions.len(),
            "variants": variants_out,
        }))
    }
}

/// Facts whose code fingerprint the real Sky validation refuses as protected content (`F4`).
///
/// The frozen corpus is never edited. A copy without those facts, and without the Lines that
/// point at them, is what the Sky index receives, and the run reports the exclusions so the
/// comparison of Layer 5 knows what the index could not hold.
fn without_rejected_facts(corpus: &Corpus, root: &std::path::Path) -> (Corpus, Vec<String>) {
    let config = default_coordinates_config();
    let rejected: Vec<String> = corpus
        .facts
        .iter()
        .filter(|fact| {
            fact.code.as_ref().is_some_and(|code| {
                let spec = CoordinateSpec::Concrete {
                    path: code.path.clone(),
                    symbol: code.symbol.clone(),
                    fp: code.fp.clone(),
                };
                validate_coordinate_f1_f5(root, &spec, &config)
                    .is_err_and(|error| error.code == CoordinateErrorCode::FpSecret)
            })
        })
        .map(|fact| fact.id.clone())
        .collect();
    let facts = corpus
        .facts
        .iter()
        .filter(|fact| !rejected.contains(&fact.id))
        .map(|fact| {
            let mut kept = fact.clone();
            kept.relations
                .retain(|relation| !rejected.contains(&relation.target));
            kept
        })
        .collect();
    (
        Corpus {
            facts,
            questions: corpus.questions.clone(),
        },
        rejected,
    )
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

/// Runs the whole mode with the deterministic provider and returns the raw result for the phase file.
pub fn run_deterministic(corpus: &Corpus, stride: usize) -> Result<Value> {
    SkySearch::deterministic(corpus)?.run(corpus, stride)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn the_sky_mode_scores_every_ablation_variant_over_the_frozen_corpus() {
        let corpus = Corpus::load().expect("frozen corpus");
        let mut mode = SkySearch::deterministic(&corpus).expect("index the corpus");
        // One question in six keeps the run short while covering every category.
        let result = mode.run(&corpus, 6).expect("run the variants");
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
        assert!(strategies("baseline").contains("routed+flat+bm25"));
        assert!(
            strategies("without_routed_list")
                .iter()
                .all(|s| s == "flat+bm25" || s == "bm25")
        );
        assert!(strategies("without_flat_list").contains("routed+bm25"));
        assert!(strategies("without_lexical_list").contains("routed+flat"));
        assert_eq!(
            result["excluded_facts"],
            json!(["F0162"]),
            "the one frozen fact that the Sky F4 secret check refuses is reported"
        );
        let questions = result["questions"].as_u64().expect("count");
        assert!(questions >= 10);
        for variant in variants {
            assert_eq!(
                variant["rows"].as_array().expect("rows").len() as u64,
                questions
            );
        }
        // The deterministic provider is wired end to end: some question receives a Star that
        // carries one of its required facts.
        let baseline = &variants[0];
        let answered = baseline["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .filter(|row| {
                row["metrics"]["facts_in_order"]
                    .as_array()
                    .is_some_and(|facts| !facts.is_empty())
            })
            .count();
        assert!(answered > 0, "the search delivered no fact at all");
        assert!(baseline["summary"]["tokens"]["n"].as_u64().expect("n") > 0);
    }

    #[test]
    fn a_digest_mismatch_degrades_every_question_to_lexical_results() {
        let corpus = Corpus::load().expect("frozen corpus");
        let provider = HashingEmbeddingProvider::with_digest("0".repeat(64));
        // The index is built with a good provider; only the query provider disagrees.
        let mut mode = SkySearch::build(&corpus, Box::new(HashingEmbeddingProvider::new()))
            .expect("index the corpus");
        mode.provider = Box::new(provider);
        let delivery = mode
            .retrieve(&corpus.questions[0], Mode::Native)
            .expect("degraded retrieval still answers");
        assert_eq!(delivery.strategy, "bm25");
        assert!(delivery.items.iter().all(|item| item.similarity.is_none()));
        assert_eq!(delivery.trace["degraded"], "embeddings_unavailable");
    }
}
