//! Local search traces without query text, `fp`, or code (`SS-R16`, `D21`, `4-Q46`).

use serde::{Deserialize, Serialize};

use crate::index::pinned_embedding_model;

use super::{
    DegradedReason, HostSearchContext, LineWeightTable, ResultOrigin, SearchAblations,
    SearchConfig, SearchQuery, SearchQueryType, default_search_config, line_weights_for_stage,
};

/// Strategy names a trace may carry (`4-Q46`).
pub const STRATEGY_ROUTED: &str = "routed";
pub const STRATEGY_FLAT: &str = "flat";
pub const STRATEGY_HNSW: &str = "hnsw";
pub const STRATEGY_BM25: &str = "bm25";
pub const STRATEGY_EXACT: &str = "exact";

/// Scale parameters one source contributed to a query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceScaleTrace {
    pub origin: ResultOrigin,
    pub constellation_cap: usize,
    pub expansion_depth: usize,
    pub cluster_degree_threshold: usize,
    pub use_hnsw: bool,
}

/// Effective numeric parameters of a query: configuration, weights, scale, and ablations (`SS-R16`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchTraceParameters {
    pub seeds: usize,
    pub title_boost: f64,
    pub absolute_cosine: f64,
    pub relative_cut: f64,
    pub max_stars: usize,
    pub rrf_k: usize,
    pub neighbor_min_cosine: f64,
    pub depth_decay: f64,
    pub backlink_factor: f64,
    pub cluster_fanout: usize,
    pub line_weights: LineWeightTable,
    pub scale: Vec<SourceScaleTrace>,
    pub ablations: SearchAblations,
}

impl SearchTraceParameters {
    pub(super) fn new(
        config: &SearchConfig,
        line_weights: LineWeightTable,
        scale: Vec<SourceScaleTrace>,
        ablations: SearchAblations,
    ) -> Self {
        Self {
            seeds: config.seeds,
            title_boost: config.title_boost,
            absolute_cosine: config.absolute_cosine_nomic,
            relative_cut: config.relative_cut,
            max_stars: config.max_stars,
            rrf_k: config.rrf_k,
            neighbor_min_cosine: config.neighbor_min_cosine,
            depth_decay: config.depth_decay,
            backlink_factor: config.backlink_factor,
            cluster_fanout: config.cluster_fanout,
            line_weights,
            scale,
            ablations,
        }
    }
}

/// List sizes and stage timings of a query, in microseconds (`SS-R16`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchTraceMetrics {
    pub routed_list: usize,
    pub flat_list: usize,
    pub lexical_list: usize,
    pub route_us: u64,
    pub expand_us: u64,
    pub lists_us: u64,
    pub fuse_us: u64,
    pub cut_us: u64,
    pub total_us: u64,
}

/// Local search trace persisted without query text, `fp`, or code (`SS-R16`, `D21`).
///
/// `project_id` is the executor. `sources` lists every origin the query consulted.
/// `model_digest` is always the pinned manifest digest, even in a degraded search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchTraceRecord {
    pub execution_id: String,
    pub project_id: String,
    pub branch_ref: String,
    pub generation_seq: Option<u64>,
    pub query_index: usize,
    pub query_type: SearchQueryType,
    pub head_oid: String,
    pub model_digest: String,
    pub sources: Vec<ResultOrigin>,
    pub strategies: Vec<String>,
    pub parameters: SearchTraceParameters,
    pub metrics: SearchTraceMetrics,
    pub seeds_count: usize,
    pub expanded_count: usize,
    pub before_cuts: usize,
    pub after_cuts: usize,
    pub degraded: Option<DegradedReason>,
    pub truncated: bool,
}

impl SearchQuery {
    /// Selector kind of this query (`ST-R03`, `SS-R16`).
    pub fn query_type(&self) -> SearchQueryType {
        match self {
            Self::Project { .. } => SearchQueryType::Project,
            Self::Feature { .. } => SearchQueryType::Feature,
            Self::Stage { .. } => SearchQueryType::Stage,
            Self::Kind { .. } => SearchQueryType::Kind,
            Self::Language { .. } => SearchQueryType::Language,
            Self::Docs { .. } => SearchQueryType::Docs,
            Self::Symbol { .. } => SearchQueryType::Symbol,
            Self::Path { .. } => SearchQueryType::Path,
            Self::Recent { .. } => SearchQueryType::Recent,
        }
    }
}

/// Strategies that actually ran for a query (`4-Q46`).
///
/// `symbol` and `path` record `exact`. A degraded query records `bm25`. Any other query records
/// `routed`, `flat` (or `hnsw` when the approximate index served the flat list), and `bm25`.
/// An ablation removes the name of the list it turned off.
pub(super) fn effective_strategies(
    query_type: SearchQueryType,
    degraded: bool,
    used_hnsw: bool,
    ablations: &SearchAblations,
) -> Vec<String> {
    if matches!(query_type, SearchQueryType::Symbol | SearchQueryType::Path) {
        return vec![STRATEGY_EXACT.to_owned()];
    }
    let mut strategies = Vec::new();
    if !degraded {
        if ablations.routed_list {
            strategies.push(STRATEGY_ROUTED.to_owned());
        }
        if ablations.flat_list {
            strategies.push(
                if used_hnsw {
                    STRATEGY_HNSW
                } else {
                    STRATEGY_FLAT
                }
                .to_owned(),
            );
        }
    }
    if ablations.lexical_list {
        strategies.push(STRATEGY_BM25.to_owned());
    }
    strategies
}

/// Records a local search trace ensuring query text, `fp`, and code are excluded (`SS-R16`).
///
/// This skeleton fills what the context and the query type already determine: identity,
/// pinned digest, strategies by rule, the default parameters, zero counts, and the executor
/// project as the only source. The full search overwrites the measured fields. It never reads
/// the query text, and `_raw_query_secret_probe` is ignored on purpose.
pub fn build_search_trace(
    context: &HostSearchContext,
    query_index: usize,
    query: &SearchQuery,
    _raw_query_secret_probe: &str,
    degraded: Option<DegradedReason>,
) -> SearchTraceRecord {
    let query_type = query.query_type();
    let ablations = SearchAblations::default();
    SearchTraceRecord {
        execution_id: context.execution_id.clone(),
        project_id: context.project_id.clone(),
        branch_ref: context.branch_ref.clone(),
        generation_seq: None,
        query_index,
        query_type,
        head_oid: context.head_oid.clone(),
        model_digest: pinned_embedding_model().manifest_sha256,
        sources: vec![ResultOrigin::project(context.project_id.clone())],
        strategies: effective_strategies(query_type, degraded.is_some(), false, &ablations),
        parameters: SearchTraceParameters::new(
            &default_search_config(),
            line_weights_for_stage(context.active_stage_role.as_deref()),
            Vec::new(),
            ablations,
        ),
        metrics: SearchTraceMetrics::default(),
        seeds_count: 0,
        expanded_count: 0,
        before_cuts: 0,
        after_cuts: 0,
        degraded,
        truncated: false,
    }
}

#[cfg(test)]
mod tests {
    use crate::observatory::{ConstellationId, StarKind};

    use super::*;

    fn context() -> HostSearchContext {
        HostSearchContext {
            project_id: "proj-7".to_owned(),
            branch_ref: "refs/heads/main".to_owned(),
            head_oid: "abc123".to_owned(),
            execution_id: "exec-9".to_owned(),
            active_feature_constellation: Some(ConstellationId("con_F".to_owned())),
            required_context_paths: Vec::new(),
            active_stage_role: Some("Test".to_owned()),
            stage_allowed_kinds: Some(vec![StarKind::Test]),
        }
    }

    fn strategies(query: &SearchQuery, degraded: Option<DegradedReason>) -> Vec<String> {
        build_search_trace(&context(), 3, query, "irrelevant", degraded).strategies
    }

    #[test]
    fn the_trace_copies_the_context_and_pins_the_manifest_digest() {
        let query = SearchQuery::Docs {
            query: "billing terms".to_owned(),
        };
        let trace = build_search_trace(&context(), 3, &query, "billing terms", None);
        assert_eq!(trace.execution_id, "exec-9");
        assert_eq!(trace.project_id, "proj-7");
        assert_eq!(trace.branch_ref, "refs/heads/main");
        assert_eq!(trace.head_oid, "abc123");
        assert_eq!(trace.query_index, 3);
        assert_eq!(trace.query_type, SearchQueryType::Docs);
        assert_eq!(trace.model_digest, pinned_embedding_model().manifest_sha256);
        assert_eq!(trace.sources, [ResultOrigin::project("proj-7")]);
        assert_eq!(trace.generation_seq, None);
        assert_eq!(
            (
                trace.seeds_count,
                trace.expanded_count,
                trace.before_cuts,
                trace.after_cuts
            ),
            (0, 0, 0, 0)
        );
        assert_eq!(trace.parameters.line_weights.tested_by, 1.0);
        assert_eq!(trace.parameters.max_stars, 12);
    }

    #[test]
    fn strategies_follow_the_query_type_and_the_degradation() {
        let semantic = SearchQuery::Project {
            query: "q".to_owned(),
        };
        let exact_symbol = SearchQuery::Symbol {
            symbol: "a.b".to_owned(),
        };
        let exact_path = SearchQuery::Path {
            path: "src".to_owned(),
        };
        assert_eq!(strategies(&semantic, None), ["routed", "flat", "bm25"]);
        assert_eq!(
            strategies(&semantic, Some(DegradedReason::EmbeddingsUnavailable)),
            ["bm25"]
        );
        assert_eq!(strategies(&exact_symbol, None), ["exact"]);
        assert_eq!(strategies(&exact_path, None), ["exact"]);
    }

    #[test]
    fn an_ablation_removes_the_name_of_the_list_it_turned_off_and_hnsw_replaces_flat() {
        let all = SearchAblations::default();
        let names = |ablations: &SearchAblations, hnsw| {
            effective_strategies(SearchQueryType::Kind, false, hnsw, ablations)
        };
        assert_eq!(names(&all, false), ["routed", "flat", "bm25"]);
        assert_eq!(names(&all, true), ["routed", "hnsw", "bm25"]);
        let no_routed = SearchAblations {
            routed_list: false,
            ..all
        };
        assert_eq!(names(&no_routed, false), ["flat", "bm25"]);
        let no_flat = SearchAblations {
            flat_list: false,
            ..all
        };
        assert_eq!(names(&no_flat, true), ["routed", "bm25"]);
        let no_lexical = SearchAblations {
            lexical_list: false,
            ..all
        };
        assert_eq!(names(&no_lexical, false), ["routed", "flat"]);
    }

    #[test]
    fn the_serialized_trace_never_holds_the_query_text_and_round_trips() {
        let probe = "TOP_SECRET_QUERY_PROBE_TOKEN";
        let query = SearchQuery::Project {
            query: probe.to_owned(),
        };
        let trace = build_search_trace(
            &context(),
            0,
            &query,
            probe,
            Some(DegradedReason::EmbeddingsUnavailable),
        );
        let json = serde_json::to_string(&trace).unwrap_or_default();
        assert!(!json.is_empty() && !json.contains(probe));
        let decoded: Result<SearchTraceRecord, _> = serde_json::from_str(&json);
        assert_eq!(decoded.ok(), Some(trace));
    }
}
