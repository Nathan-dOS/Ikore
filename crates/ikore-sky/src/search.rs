//! Three-stage Sky search algorithm, expansion `V1`–`V3`, Cluster, RRF, cuts, coverage, trace, and initial package (`SS-R05`–`SS-R17`, `2-Q6`, `E5`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::coordinates::{CoordinateState, LanguageProfile, StarState};
use crate::observatory::{ConstellationId, LineType, StarId, StarKind, StarRevisionBase};

/// The nine typed search selectors (`ST-R02`, `SS`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SearchQuery {
    Project {
        query: String,
    },
    Feature {
        query: String,
    },
    Stage {
        query: String,
    },
    Kind {
        kinds: Vec<StarKind>,
        query: String,
    },
    Language {
        language: LanguageProfile,
        query: String,
    },
    Docs {
        query: String,
    },
    Symbol {
        symbol: String,
    },
    Path {
        path: String,
    },
    Recent {
        pulsations: u32,
        query: String,
    },
}

/// Query selector kind used in grants and traces (`ST-R03`, `SS-R16`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchQueryType {
    Project,
    Feature,
    Stage,
    Kind,
    Language,
    Docs,
    Symbol,
    Path,
    Recent,
}

/// Batch search request submitted by an executor (`ST-R01`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchRequest {
    pub queries: Vec<SearchQuery>,
}

/// Host-owned execution context for search (never supplied by the model, `ST-R01`, `2-Q6`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSearchContext {
    pub project_id: String,
    pub branch_ref: String,
    pub head_oid: String,
    pub execution_id: String,
    pub active_feature_constellation: Option<ConstellationId>,
    pub required_context_paths: Vec<String>,
    pub active_stage_role: Option<String>,
    pub stage_allowed_kinds: Option<Vec<StarKind>>,
}

/// Kind of source a search result came from (`FD1`, Nebula direction of Feature 30).
///
/// Only `Project` exists for now. A `Nebula` variant joins it when Feature 30 lands, without
/// changing the wire format of `origin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultOriginKind {
    Project,
}

/// Where a Star hit came from: `{"kind":"project","id":"<project_id>"}` (`FD1`, `4-Q41`).
///
/// The field is named `origin` rather than `source` because `source` is the provenance field
/// of Nebula Stars (`N27`, Feature 30).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ResultOrigin {
    pub kind: ResultOriginKind,
    pub id: String,
}

impl ResultOrigin {
    /// Builds the origin of a result that came from a project's own Observatory.
    pub fn project(id: impl Into<String>) -> Self {
        Self {
            kind: ResultOriginKind::Project,
            id: id.into(),
        }
    }
}

/// Public Coordinate projection delivered by `search` and `read_star` (omits `fp` and code, `C6`, `ST-R05`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoordinateProjection {
    pub path: String,
    pub symbol: Option<String>,
    pub line: Option<u32>,
    pub state: CoordinateState,
}

/// Public Line projection delivered inside a Star hit (`ST-R05`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarLineProjection {
    #[serde(rename = "type")]
    pub line_type: LineType,
    pub target: ConstellationId,
}

/// Public Star projection delivered in search results and `read_star` (`ST-R05`, `ST-R06`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarHit {
    pub id: StarId,
    pub origin: ResultOrigin,
    pub base: StarRevisionBase,
    pub kind: StarKind,
    pub state: StarState,
    pub constellation: String,
    pub constellation_id: ConstellationId,
    pub heading: String,
    pub text: String,
    pub coordinates: Option<CoordinateProjection>,
    pub also: Vec<CoordinateProjection>,
    pub lines: Vec<StarLineProjection>,
    pub similarity: Option<f64>,
    pub also_found_by: Vec<usize>,
}

/// Grouped search result for one query in a batch (`ST-R05`, `SS-R14`, `SS-R15`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResultGroup {
    pub query_index: usize,
    pub coverage: Option<f64>,
    pub coverage_by_region: BTreeMap<String, f64>,
    pub below_threshold: usize,
    pub truncated: bool,
    pub stars: Vec<StarHit>,
    pub shared_star_ids: Vec<StarId>,
}

/// Remaining query budget reported on every search response (`ST-R04`, `ST-R05`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchBudget {
    pub used: u32,
    pub limit: u32,
}

/// Non-fatal degradation indicator (`SS-R13`, `ST-R13`, `D12`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DegradedReason {
    EmbeddingsUnavailable,
}

/// Full search response returned by `sky::search` (`ST-R05`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub results: Vec<QueryResultGroup>,
    pub budget: SearchBudget,
    pub degraded: Option<DegradedReason>,
    pub warning: Option<String>,
}

/// Static Line weight table (`SS-R06`, `SS-R07`, `D14`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineWeightTable {
    pub contracts: f64,
    pub tested_by: f64,
    pub affects: f64,
    pub link: f64,
}

/// Provisional Sky search parameters (`SS` table, `C37`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchConfig {
    pub seeds: usize,
    pub title_boost: f64,
    pub absolute_cosine_nomic: f64,
    pub relative_cut: f64,
    pub max_stars: usize,
    pub rrf_k: usize,
    pub neighbor_min_cosine: f64,
    pub depth_decay: f64,
    pub backlink_factor: f64,
    pub cluster_floor: usize,
    pub cluster_percentile: f64,
    pub cluster_fanout: usize,
    pub depth: usize,
    pub dense_depth: usize,
    pub dense_mean_degree: f64,
    pub flat_exact_max_stars: usize,
    pub ann_candidates: usize,
    pub hnsw_m: usize,
    pub hnsw_ef_construction: usize,
    pub hnsw_ef_search: usize,
    pub hnsw_seed: u64,
    pub initial_feature_stars: usize,
    pub coverage_milestones: Vec<u8>,
    pub max_concurrent: usize,
    pub queue_timeout_ms: u64,
}

/// Routing result for Stage 1 (`SS-R05`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingResult {
    pub ordinary_seeds: Vec<(ConstellationId, f64)>,
    pub pinned_constellations: Vec<ConstellationId>,
}

/// Directed edge for graph expansion testing (`SS-R06`–`SS-R08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectedLineEdge {
    pub source: ConstellationId,
    pub target: ConstellationId,
    pub line_type: LineType,
}

/// Expanded Constellation with its winning `V1` score (`SS-R06`–`SS-R08`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpandedConstellation {
    pub id: ConstellationId,
    pub score: f64,
    pub depth: usize,
}

/// Candidate Star entering `RRF` fusion and cosine cuts (`SS-R09`, `SS-R10`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankedStarCandidate {
    pub star_id: StarId,
    pub cosine: f64,
    pub rrf_score: f64,
}

/// Output of `SS-R10` absolute/relative cosine cuts and cap selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CutOutcome {
    pub selected: Vec<RankedStarCandidate>,
    pub below_threshold: usize,
    pub truncated: bool,
}

/// Public symbol slice used to compute line-weighted Sky coverage (`SS-R15`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicSymbolSpan {
    pub region: String,
    pub symbol_locator: String,
    pub physical_lines: usize,
    pub has_verified_star: bool,
}

/// Coverage breakdown for the whole Sky and per Region (`SS-R15`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoverageReport {
    pub overall: Option<f64>,
    pub by_region: BTreeMap<String, f64>,
    pub ui_label: String,
    pub guidance_message: String,
}

/// Local search trace persisted without query text, `fp`, or code (`SS-R16`, `D21`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchTraceRecord {
    pub execution_id: String,
    pub query_index: usize,
    pub query_type: SearchQueryType,
    pub head_oid: String,
    pub model_digest: String,
    pub strategies: Vec<String>,
    pub seeds_count: usize,
    pub expanded_count: usize,
    pub before_cuts: usize,
    pub after_cuts: usize,
    pub degraded: Option<DegradedReason>,
    pub truncated: bool,
}

/// Initial free feature package delivered in the prompt (`SS-R17`, `D22`, `2-Q6`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitialFeaturePackage {
    pub constellation_id: ConstellationId,
    pub stars: Vec<StarHit>,
    pub budget_after: SearchBudget,
}

/// Returns provisional default search parameters (`SS` table, `C37`).
pub fn default_search_config() -> SearchConfig {
    todo!("sky:4d")
}

/// Returns the static Line weight table for default or stage-role override (`SS-R07`, `D14`).
pub fn line_weights_for_stage(_stage_role: Option<&str>) -> LineWeightTable {
    todo!("sky:4d")
}

/// Stage 1 routing: cosine + lexical `title_boost` -> top-3 ordinary seeds + conditional pins (`SS-R05`, `2-Q6`).
pub fn route_constellations(
    _query_type: SearchQueryType,
    _query_tokens: &[&str],
    _candidates: &[(ConstellationId, String, f64)],
    _context: &HostSearchContext,
    _config: &SearchConfig,
) -> RoutingResult {
    todo!("sky:4d")
}

/// Input bundle for Stage 2 Line expansion (`SS-R06`–`SS-R08`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExpansionInput {
    pub routing: RoutingResult,
    pub edges: Vec<DirectedLineEdge>,
    pub neighbor_cosines: BTreeMap<ConstellationId, f64>,
    pub cluster_ids: Vec<ConstellationId>,
    pub weights: LineWeightTable,
    pub constellation_cap: usize,
    pub max_depth: usize,
}

/// Stage 2 expansion (`V1` simple paths + backlinks, `V2` neighbor cosine filter, `V3` stage weights, `Cluster` fanout, `SS-R06`–`SS-R08`).
pub fn expand_constellations(
    _input: &ExpansionInput,
    _config: &SearchConfig,
) -> Vec<ExpandedConstellation> {
    todo!("sky:4d")
}

/// Stage 3 `RRF` fusion across routed, flat, and BM25 lists (`SS-R09`, `D10`).
pub fn fuse_three_lists_rrf(
    _routed: &[StarId],
    _flat: &[StarId],
    _lexical: &[StarId],
    _rrf_k: usize,
) -> Vec<(StarId, f64)> {
    todo!("sky:4d")
}

/// Applies real cosine absolute + relative cuts, selects top `max_stars` by `RRF`, and sorts by cosine desc (`SS-R10`, `C7`).
pub fn apply_similarity_cuts(
    _candidates: &[RankedStarCandidate],
    _config: &SearchConfig,
) -> CutOutcome {
    todo!("sky:4d")
}

/// Runs flat ANN (`HNSW`) search when population exceeds `flat_exact_max_stars`, verifying `V4`/`V5` and candidate Lines remain off (`SS-R12`).
pub fn search_flat_with_ann_fallback(
    _population_size: usize,
    _eligible_subset_size: usize,
    _config: &SearchConfig,
) -> (bool, usize, bool) {
    todo!("sky:4d")
}

/// Executes degraded lexical-only search when Ollama/vectors are unavailable (`SS-R13`, `D12`).
pub fn search_degraded_lexical(
    _query: &SearchQuery,
    _context: &HostSearchContext,
    _config: &SearchConfig,
) -> SearchResponse {
    todo!("sky:4d")
}

/// Deduplicates Stars across batch query groups keeping full Star in first match and `alsoFoundBy`/`sharedStarIds` (`SS-R14`).
pub fn deduplicate_batch_groups(_groups: Vec<QueryResultGroup>) -> Vec<QueryResultGroup> {
    todo!("sky:4d")
}

/// Computes line-weighted public-symbol coverage overall and per Region (`SS-R15`).
pub fn compute_sky_coverage(_spans: &[PublicSymbolSpan]) -> CoverageReport {
    todo!("sky:4d")
}

/// Checks whether crossing from `previous_pct` to `current_pct` emits a milestone notice (`SS-R16`).
pub fn check_coverage_milestone(
    _previous_pct: u8,
    _current_pct: u8,
    _milestones: &[u8],
) -> Option<String> {
    todo!("sky:4d")
}

/// Records a local search trace ensuring query text, `fp`, and code are excluded (`SS-R16`).
pub fn build_search_trace(
    _context: &HostSearchContext,
    _query_index: usize,
    _query: &SearchQuery,
    _raw_query_secret_probe: &str,
    _degraded: Option<DegradedReason>,
) -> SearchTraceRecord {
    todo!("sky:4d")
}

/// Builds the free initial feature Star package without consuming query budget (`SS-R17`, `2-Q6`).
pub fn build_initial_feature_package(
    _context: &HostSearchContext,
    _feature_stars_in_doc_order: &[StarHit],
    _current_budget: &SearchBudget,
    _config: &SearchConfig,
) -> InitialFeaturePackage {
    todo!("sky:4f")
}

/// Executes a full authorized search comparing `feature`/`stage` (with pins/package) vs `project` scope (`2-Q6`, `SS-R05`, `SS-R09`).
pub fn execute_scoped_search(
    _context: &HostSearchContext,
    _request: &SearchRequest,
    _config: &SearchConfig,
) -> SearchResponse {
    todo!("sky:4d")
}
