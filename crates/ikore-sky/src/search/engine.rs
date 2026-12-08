//! Full scoped search over one or more sources (`SS-R05`–`SS-R16`, `ST-R02`, `ST-R05`, `4-Q40`–`4-Q46`).
//!
//! The caller embeds the queries first ([`super::embed_search_queries`]), pins a generation per
//! source, and debits the budget. This function then runs the three stages without any network
//! access, so it can run inside the bounded search pool.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Instant;

use crate::coordinates::{CoordinateState, StarState, profile_for_path};
use crate::index::{
    ScaleParameters, SnapshotConstellation, SnapshotCoordinate, SnapshotStar, fts5_search_stars,
    pinned_embedding_model, symbol_region,
};
use crate::observatory::{ConstellationId, ConstellationType, StarId, StarRevisionBase};
use crate::tools::{ToolErrorCode, ToolErrorEnvelope};

use super::ann::{HnswParams, dot, search_flat_with_ann_fallback};
use super::coverage::compute_sky_coverage;
use super::dedup::deduplicate_batch_groups;
use super::embed::{QueryEmbeddings, QueryVector};
use super::expansion::{ExpansionOptions, cluster_constellations, expand_with_options, scale_for};
use super::fusion::{CutItem, cut_candidates, fuse_rrf};
use super::params::SearchAblations;
use super::revalidate::{Overlay, revalidate};
use super::routing::{pinned_constellations, route_scored};
use super::source::{GenerationSnapshot, SearchSource, index_error, tool_error};
use super::trace::{
    SearchTraceMetrics, SearchTraceParameters, SearchTraceRecord, SourceScaleTrace,
    effective_strategies,
};
use super::{
    CoordinateProjection, DegradedReason, ExpansionInput, HostSearchContext, LineWeightTable,
    PublicSymbolSpan, QueryResultGroup, ResultOrigin, RoutingResult, SearchBudget, SearchConfig,
    SearchQuery, SearchQueryType, SearchRequest, SearchResponse, StarHit, StarLineProjection,
    line_weights_for_stage,
};

/// Warning shown with a degraded result (`SS-R13`).
const DEGRADED_WARNING: &str = "Semantic search is unavailable. Showing lexical results.";

/// Everything one search needs. Nothing here touches the network.
pub struct SearchInputs<'a> {
    pub context: &'a HostSearchContext,
    pub request: &'a SearchRequest,
    pub config: &'a SearchConfig,
    pub ablations: SearchAblations,
    /// One source per project. The executor's source may be anywhere in the slice; it is
    /// searched first.
    pub sources: &'a [SearchSource],
    /// Query vectors, one per query, from [`super::embed_search_queries`].
    pub query_vectors: &'a QueryEmbeddings,
    /// Budget already debited by the caller. It is reported as it is.
    pub budget: SearchBudget,
}

/// The response and one trace per admitted query (`4-Q40`).
#[derive(Debug, Clone, PartialEq)]
pub struct SearchOutcome {
    pub response: SearchResponse,
    pub traces: Vec<SearchTraceRecord>,
}

/// A Star of a source, ordered by ID first so every tie breaks by ID (`L3`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct HitKey {
    id: StarId,
    source: usize,
    star: usize,
}

struct Prepared<'a> {
    source: &'a SearchSource,
    snap: &'a GenerationSnapshot,
    overlay: Overlay,
    scale: ScaleParameters,
    executor: bool,
}

impl Prepared<'_> {
    fn count(&self) -> usize {
        self.snap.rows.stars.len()
    }

    fn alive(&self, index: usize) -> bool {
        !self.overlay.dropped.contains(&index)
    }

    fn star(&self, index: usize) -> &SnapshotStar {
        &self.snap.rows.stars[index]
    }

    fn state(&self, index: usize) -> StarState {
        self.overlay
            .changed
            .get(&index)
            .map_or_else(|| self.star(index).state, |changed| changed.state)
    }

    fn coordinates(&self, index: usize) -> &[SnapshotCoordinate] {
        self.overlay.changed.get(&index).map_or_else(
            || self.star(index).coordinates.as_slice(),
            |changed| changed.coordinates.as_slice(),
        )
    }

    fn constellation(&self, index: usize) -> Option<&SnapshotConstellation> {
        self.snap
            .constellation_pos
            .get(&self.star(index).constellation_id)
            .and_then(|position| self.snap.rows.constellations.get(*position))
    }

    fn cosine(&self, index: usize, query: &[f32]) -> Option<f64> {
        self.snap
            .star_vector(index)
            .map(|vector| dot(query, vector))
    }
}

struct Env<'a> {
    context: &'a HostSearchContext,
    config: &'a SearchConfig,
    ablations: SearchAblations,
    line_weights_override: Option<LineWeightTable>,
    prepared: Vec<Prepared<'a>>,
    multi_source: bool,
}

/// The ranked outcome of one query, before projection.
struct Ranked {
    hits: Vec<(HitKey, Option<f64>)>,
    below_threshold: usize,
    truncated: bool,
    seeds: usize,
    expanded: usize,
    before_cuts: usize,
    hnsw_sources: HashSet<usize>,
    metrics: SearchTraceMetrics,
    participants: Vec<usize>,
}

impl Ranked {
    fn new(participants: Vec<usize>) -> Self {
        Self {
            hits: Vec::new(),
            below_threshold: 0,
            truncated: false,
            seeds: 0,
            expanded: 0,
            before_cuts: 0,
            hnsw_sources: HashSet::new(),
            metrics: SearchTraceMetrics::default(),
            participants,
        }
    }
}

fn micros(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX)
}

fn context_unavailable() -> ToolErrorEnvelope {
    tool_error(
        ToolErrorCode::ContextUnavailable,
        "Required search context is unavailable.",
    )
}

/// Runs the scoped search over `inputs.sources` (`SS-R05`–`SS-R16`).
///
/// A batch is refused as a whole when a query needs context the host did not provide
/// (`feature` without a feature, `stage` without a role), when a source's index predates a
/// table or column the search needs, or when no source is given.
pub fn execute_search(inputs: &SearchInputs<'_>) -> Result<SearchOutcome, ToolErrorEnvelope> {
    execute_search_with_weights(inputs, None)
}

/// Runs the scoped search over `inputs.sources` with an optional static [`LineWeightTable`]
/// override (used by Layer 5 Line weight calibration without mutating global defaults).
pub fn execute_search_with_weights(
    inputs: &SearchInputs<'_>,
    line_weights_override: Option<LineWeightTable>,
) -> Result<SearchOutcome, ToolErrorEnvelope> {
    let invalid = || tool_error(ToolErrorCode::InvalidQuery, "Invalid search query.");
    let queries = &inputs.request.queries;
    if queries.is_empty() || inputs.query_vectors.vectors().len() != queries.len() {
        return Err(invalid());
    }
    if inputs.sources.is_empty()
        || inputs
            .sources
            .iter()
            .any(|source| source.snapshot.needs_rebuild())
    {
        return Err(super::source::index_not_ready());
    }
    for query in queries {
        match query.query_type() {
            SearchQueryType::Feature if inputs.context.active_feature_constellation.is_none() => {
                return Err(context_unavailable());
            }
            SearchQueryType::Stage if inputs.context.active_stage_role.is_none() => {
                return Err(context_unavailable());
            }
            _ => {}
        }
    }

    let mut ordered: Vec<&SearchSource> = inputs.sources.iter().collect();
    ordered.sort_by_key(|source| source.origin.id != inputs.context.project_id);
    let prepared: Vec<Prepared<'_>> = ordered
        .into_iter()
        .map(|source| Prepared {
            snap: &source.snapshot,
            overlay: revalidate(source),
            scale: scale_for(&source.snapshot.rows.metrics, inputs.config),
            executor: source.origin.id == inputs.context.project_id,
            source,
        })
        .collect();
    let env = Env {
        context: inputs.context,
        config: inputs.config,
        ablations: inputs.ablations,
        line_weights_override,
        multi_source: prepared.len() > 1,
        prepared,
    };

    let mut groups = Vec::with_capacity(queries.len());
    let mut traces = Vec::with_capacity(queries.len());
    let mut any_degraded = false;
    for (index, (query, vector)) in queries
        .iter()
        .zip(inputs.query_vectors.vectors())
        .enumerate()
    {
        let started = Instant::now();
        let (ranked, degraded) = run_query(&env, query, vector)?;
        let group = assemble_group(&env, index, &ranked);
        let mut trace = trace_for(&env, index, query.query_type(), &ranked, degraded);
        trace.metrics.total_us = micros(started);
        any_degraded |= degraded;
        groups.push(group);
        traces.push(trace);
    }
    Ok(SearchOutcome {
        response: SearchResponse {
            results: deduplicate_batch_groups(groups),
            budget: inputs.budget.clone(),
            degraded: any_degraded.then_some(DegradedReason::EmbeddingsUnavailable),
            warning: any_degraded.then(|| DEGRADED_WARNING.to_owned()),
        },
        traces,
    })
}

/// The full public projection of one Star of `source`, as `read_star` delivers it (`ST-R06`).
///
/// The Coordinates of changed files are resolved again first. `None` when the Star is not in
/// the pinned generation, is not eligible (`quarantined`, `tombstone`), or no longer resolves.
pub fn project_star_hit(
    context: &HostSearchContext,
    config: &SearchConfig,
    source: &SearchSource,
    star_id: &crate::observatory::StarId,
) -> Option<StarHit> {
    let prepared = Prepared {
        snap: &source.snapshot,
        overlay: revalidate(source),
        scale: scale_for(&source.snapshot.rows.metrics, config),
        executor: true,
        source,
    };
    let index = (0..prepared.count()).find(|index| &prepared.star(*index).id == star_id)?;
    if !prepared.alive(index) {
        return None;
    }
    let env = Env {
        context,
        config,
        ablations: SearchAblations::default(),
        line_weights_override: None,
        multi_source: false,
        prepared: vec![prepared],
    };
    let key = HitKey {
        id: star_id.clone(),
        source: 0,
        star: index,
    };
    Some(build_hit(&env, &key, None))
}

/// Projects eligible Stars from the feature's pinned generation, in supplied document order.
/// The initial package uses the stored Coordinate state of that generation.
pub fn project_initial_feature_stars(
    context: &HostSearchContext,
    config: &SearchConfig,
    source: &SearchSource,
    ids_in_document_order: &[crate::observatory::StarId],
) -> Vec<StarHit> {
    let prepared = Prepared {
        snap: &source.snapshot,
        overlay: Default::default(),
        scale: scale_for(&source.snapshot.rows.metrics, config),
        executor: true,
        source,
    };
    let env = Env {
        context,
        config,
        ablations: SearchAblations::default(),
        line_weights_override: None,
        multi_source: false,
        prepared: vec![prepared],
    };
    ids_in_document_order
        .iter()
        .filter_map(|id| {
            let star = *source.snapshot.star_pos.get(id)?;
            let key = HitKey {
                id: id.clone(),
                source: 0,
                star,
            };
            Some(build_hit(&env, &key, None))
        })
        .collect()
}

/// Shortcut for a search over an empty Sky with no provider (`4-Q40`).
///
/// It returns an empty group per query, a zero budget, and the degradation notice when any
/// query is not an exact selector. It validates nothing: the explicit [`execute_search`]
/// carries the real work and the real errors.
pub fn execute_scoped_search(
    _context: &HostSearchContext,
    request: &SearchRequest,
    _config: &SearchConfig,
) -> SearchResponse {
    empty_lexical_response(request)
}

/// Shortcut for a lexical search with no index and no provider (`4-Q40`, `SS-R13`).
pub fn search_degraded_lexical(
    query: &SearchQuery,
    _context: &HostSearchContext,
    _config: &SearchConfig,
) -> SearchResponse {
    empty_lexical_response(&SearchRequest {
        queries: vec![query.clone()],
    })
}

fn empty_lexical_response(request: &SearchRequest) -> SearchResponse {
    let degraded = request.queries.iter().any(|query| query.text().is_some());
    SearchResponse {
        results: (0..request.queries.len())
            .map(|query_index| QueryResultGroup {
                query_index,
                coverage: None,
                coverage_by_region: BTreeMap::new(),
                below_threshold: 0,
                truncated: false,
                stars: Vec::new(),
                shared_star_ids: Vec::new(),
            })
            .collect(),
        budget: SearchBudget { used: 0, limit: 0 },
        degraded: degraded.then_some(DegradedReason::EmbeddingsUnavailable),
        warning: degraded.then(|| DEGRADED_WARNING.to_owned()),
    }
}

// ---------------------------------------------------------------------------------------------
// One query
// ---------------------------------------------------------------------------------------------

fn run_query(
    env: &Env<'_>,
    query: &SearchQuery,
    vector: &QueryVector,
) -> Result<(Ranked, bool), ToolErrorEnvelope> {
    let query_type = query.query_type();
    let participants = participants(env, query_type)?;
    let Some(text) = query.text() else {
        return Ok((rank_exact(env, participants, query), false));
    };
    if let Some(qvec) = usable_vector(env, &participants, vector)
        && let Some(ranked) = rank_semantic(env, &participants, query, text, &qvec)?
    {
        return Ok((ranked, false));
    }
    Ok((rank_degraded(env, participants, query, text)?, true))
}

/// The sources that take part: only the executor for `feature`, every source otherwise.
fn participants(
    env: &Env<'_>,
    query_type: SearchQueryType,
) -> Result<Vec<usize>, ToolErrorEnvelope> {
    if query_type != SearchQueryType::Feature {
        return Ok((0..env.prepared.len()).collect());
    }
    let feature = env.context.active_feature_constellation.as_ref();
    env.prepared
        .iter()
        .position(|prep| prep.executor)
        .filter(|position| {
            feature.is_some_and(|id| {
                env.prepared[*position]
                    .snap
                    .constellation_pos
                    .contains_key(id)
            })
        })
        .map(|position| vec![position])
        .ok_or_else(context_unavailable)
}

/// The query vector as a unit vector, when every participating source can use it.
fn usable_vector(env: &Env<'_>, participants: &[usize], vector: &QueryVector) -> Option<Vec<f32>> {
    let QueryVector::Ready(raw) = vector else {
        return None;
    };
    if raw.is_empty() || raw.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let norm = raw
        .iter()
        .map(|value| f64::from(*value).powi(2))
        .sum::<f64>()
        .sqrt();
    if !norm.is_finite() || norm <= 0.0 {
        return None;
    }
    let pinned = pinned_embedding_model().manifest_sha256;
    let compatible = participants.iter().all(|position| {
        let snap = env.prepared[*position].snap;
        snap.model_digest() == pinned && (snap.dimension == 0 || snap.dimension == raw.len())
    });
    compatible.then(|| {
        raw.iter()
            .map(|value| (f64::from(*value) / norm) as f32)
            .collect()
    })
}

fn weights_for(env: &Env<'_>, query_type: SearchQueryType) -> LineWeightTable {
    if let Some(override_weights) = &env.line_weights_override {
        return override_weights.clone();
    }
    if query_type == SearchQueryType::Stage && env.ablations.stage_weights {
        line_weights_for_stage(env.context.active_stage_role.as_deref())
    } else {
        line_weights_for_stage(None)
    }
}

fn effective_symbol(coordinate: &SnapshotCoordinate) -> Option<&str> {
    coordinate
        .resolved_symbol
        .as_deref()
        .or(coordinate.symbol.as_deref())
}

fn normalized_path(path: &str) -> String {
    path.replace('\\', "/")
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_owned()
}

/// Whether a Star belongs to the universe of a query type (`ST` table, before any ranking).
fn in_universe(prep: &Prepared<'_>, index: usize, query: &SearchQuery, env: &Env<'_>) -> bool {
    let star = prep.star(index);
    let coordinates = prep.coordinates(index);
    match query {
        SearchQuery::Project { .. } | SearchQuery::Feature { .. } => true,
        SearchQuery::Stage { .. } => env
            .context
            .stage_allowed_kinds
            .as_ref()
            .is_none_or(|kinds| kinds.contains(&star.kind)),
        SearchQuery::Kind { kinds, .. } => kinds.contains(&star.kind),
        SearchQuery::Language { language, .. } => coordinates.iter().any(|coordinate| {
            coordinate.path.as_deref().and_then(profile_for_path) == Some(*language)
        }),
        SearchQuery::Docs { .. } => {
            let documentary = prep.constellation(index).is_some_and(|constellation| {
                matches!(
                    constellation.constellation_type,
                    ConstellationType::Decision | ConstellationType::Glossary
                )
            });
            documentary || (coordinates.is_empty() && prep.state(index) != StarState::Pending)
        }
        SearchQuery::Symbol { symbol } => coordinates
            .iter()
            .any(|coordinate| effective_symbol(coordinate) == Some(symbol.as_str())),
        SearchQuery::Path { path } => {
            let wanted = normalized_path(path);
            !wanted.is_empty()
                && coordinates.iter().any(|coordinate| {
                    coordinate.path.as_deref().is_some_and(|candidate| {
                        candidate == wanted
                            || candidate
                                .strip_prefix(wanted.as_str())
                                .is_some_and(|rest| rest.starts_with('/'))
                    })
                })
        }
        // The host lists the project's pulsations newest first; the query takes its window (`ST-R02`).
        SearchQuery::Recent { pulsations, .. } => prep
            .source
            .recent_pulses
            .iter()
            .take(*pulsations as usize)
            .any(|pulse| {
                star.origin_pulse.as_ref() == Some(pulse) || star.last_pulse.as_ref() == Some(pulse)
            }),
    }
}

fn universe(
    prep: &Prepared<'_>,
    query: &SearchQuery,
    env: &Env<'_>,
    allowed: Option<&HashSet<ConstellationId>>,
) -> Vec<usize> {
    (0..prep.count())
        .filter(|index| prep.alive(*index))
        .filter(|index| allowed.is_none_or(|set| set.contains(&prep.star(*index).constellation_id)))
        .filter(|index| in_universe(prep, *index, query, env))
        .collect()
}

fn key(position: usize, prep: &Prepared<'_>, index: usize) -> HitKey {
    HitKey {
        id: prep.star(index).id.clone(),
        source: position,
        star: index,
    }
}

fn interleave(lists: &[Vec<HitKey>]) -> Vec<HitKey> {
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    let mut merged = Vec::new();
    for position in 0..longest {
        for list in lists {
            if let Some(entry) = list.get(position) {
                merged.push(entry.clone());
            }
        }
    }
    merged
}

fn by_cosine(items: &mut [(HitKey, f64)]) {
    items.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
}

// --- exact selectors ---------------------------------------------------------------------------

fn rank_exact(env: &Env<'_>, participants: Vec<usize>, query: &SearchQuery) -> Ranked {
    let started = Instant::now();
    let mut matched: Vec<HitKey> = participants
        .iter()
        .flat_map(|position| {
            let prep = &env.prepared[*position];
            universe(prep, query, env, None)
                .into_iter()
                .map(move |index| key(*position, prep, index))
        })
        .collect();
    matched.sort();
    let mut ranked = Ranked::new(participants);
    ranked.before_cuts = matched.len();
    ranked.truncated = matched.len() > env.config.max_stars;
    matched.truncate(env.config.max_stars);
    ranked.hits = matched.into_iter().map(|key| (key, None)).collect();
    ranked.metrics.lists_us = micros(started);
    ranked
}

// --- lexical list --------------------------------------------------------------------------------

fn lexical_stars(
    prep: &Prepared<'_>,
    text: &str,
    universe: &[usize],
) -> Result<Vec<usize>, ToolErrorEnvelope> {
    let ids: Vec<StarId>;
    let eligible = if universe.len() == prep.count() {
        None
    } else {
        ids = universe
            .iter()
            .map(|index| prep.star(*index).id.clone())
            .collect();
        Some(ids.as_slice())
    };
    let hits = fts5_search_stars(&prep.source.handle, prep.snap.generation(), text, eligible)
        .map_err(|error| index_error(&error))?;
    Ok(hits
        .into_iter()
        .filter_map(|hit| prep.snap.star_pos.get(&hit.star_id).copied())
        .filter(|index| prep.alive(*index))
        .collect())
}

// --- the three stages -----------------------------------------------------------------------------

/// Expands from the pinned Constellations only, to find the Constellations a `feature` query may use.
fn feature_scope(
    env: &Env<'_>,
    prep: &Prepared<'_>,
    pins: Vec<ConstellationId>,
    cosines: BTreeMap<ConstellationId, f64>,
    weights: &LineWeightTable,
    semantic: bool,
) -> HashSet<ConstellationId> {
    let input = ExpansionInput {
        routing: RoutingResult {
            ordinary_seeds: Vec::new(),
            pinned_constellations: pins,
        },
        edges: prep.snap.edges.clone(),
        neighbor_cosines: cosines,
        cluster_ids: cluster_constellations(
            &prep.snap.degrees,
            &prep.snap.hubs,
            prep.scale.cluster_degree_threshold,
        ),
        weights: weights.clone(),
        constellation_cap: prep.scale.constellation_cap,
        max_depth: prep.scale.expansion_depth,
    };
    expand_with_options(
        &input,
        env.config,
        ExpansionOptions {
            semantic_filter: semantic,
            backlinks: env.ablations.backlinks,
            follow_lines: env.ablations.line_expansion,
            allowed: None,
        },
    )
    .into_iter()
    .map(|expanded| expanded.id)
    .collect()
}

fn constellation_paths(prep: &Prepared<'_>) -> Vec<(ConstellationId, String)> {
    prep.snap
        .rows
        .constellations
        .iter()
        .map(|constellation| (constellation.id.clone(), constellation.path.clone()))
        .collect()
}

/// The three-stage semantic search. `None` means the query must degrade (`SS-R13`, `L6`).
fn rank_semantic(
    env: &Env<'_>,
    participants: &[usize],
    query: &SearchQuery,
    text: &str,
    qvec: &[f32],
) -> Result<Option<Ranked>, ToolErrorEnvelope> {
    let query_type = query.query_type();
    let weights = weights_for(env, query_type);
    let mut ranked = Ranked::new(participants.to_vec());
    let mut routed_all: Vec<(HitKey, f64)> = Vec::new();
    let mut flat_all: Vec<(HitKey, f64)> = Vec::new();
    let mut lexical_lists: Vec<Vec<HitKey>> = Vec::new();
    // The highest cosine over the eligible universe of every participating source (`SS-R10`).
    let mut universe_best: Option<f64> = None;

    for &position in participants {
        let prep = &env.prepared[position];
        let routing_started = Instant::now();
        let cosines: BTreeMap<ConstellationId, f64> = prep
            .snap
            .rows
            .constellations
            .iter()
            .filter_map(|constellation| {
                constellation
                    .vector
                    .as_ref()
                    .map(|vector| (constellation.id.clone(), dot(qvec, vector)))
            })
            .collect();
        let candidates: Vec<(ConstellationId, String, f64)> = prep
            .snap
            .rows
            .constellations
            .iter()
            .filter_map(|constellation| {
                cosines.get(&constellation.id).map(|cosine| {
                    (
                        constellation.id.clone(),
                        constellation.title.clone(),
                        *cosine,
                    )
                })
            })
            .collect();
        let paths = constellation_paths(prep);
        // Pins belong to the executor project only; other sources route as a plain project search.
        let route_type = if prep.executor {
            query_type
        } else {
            SearchQueryType::Project
        };
        let scope = (query_type == SearchQueryType::Feature).then(|| {
            let pins = pinned_constellations(query_type, &candidates, &paths, env.context);
            feature_scope(env, prep, pins, cosines.clone(), &weights, true)
        });
        let members = universe(prep, query, env, scope.as_ref());
        if members
            .iter()
            .any(|index| prep.snap.star_row[*index].is_none())
        {
            return Ok(None);
        }
        // Every member of the universe has a vector (`L6`), so each one has a cosine. The best of
        // them is the reference of the relative cut, whether or not any list retrieves it.
        let scored: Vec<(usize, f64)> = members
            .iter()
            .filter_map(|index| prep.cosine(*index, qvec).map(|cosine| (*index, cosine)))
            .collect();
        for (_, cosine) in &scored {
            universe_best = Some(universe_best.map_or(*cosine, |best| best.max(*cosine)));
        }
        let routable: Vec<(ConstellationId, String, f64)> = candidates
            .into_iter()
            .filter(|(id, _, _)| scope.as_ref().is_none_or(|set| set.contains(id)))
            .collect();
        let routing = route_scored(
            route_type,
            &[text],
            &routable,
            &paths,
            env.context,
            env.config,
            env.ablations.title_boost,
        );
        ranked.seeds += routing.ordinary_seeds.len() + routing.pinned_constellations.len();
        ranked.metrics.route_us += micros(routing_started);

        let expansion_started = Instant::now();
        let input = ExpansionInput {
            routing,
            edges: prep.snap.edges.clone(),
            neighbor_cosines: cosines,
            cluster_ids: cluster_constellations(
                &prep.snap.degrees,
                &prep.snap.hubs,
                prep.scale.cluster_degree_threshold,
            ),
            weights: weights.clone(),
            constellation_cap: prep.scale.constellation_cap,
            max_depth: prep.scale.expansion_depth,
        };
        let expanded = expand_with_options(
            &input,
            env.config,
            ExpansionOptions {
                semantic_filter: true,
                backlinks: env.ablations.backlinks,
                follow_lines: env.ablations.line_expansion,
                allowed: scope.as_ref(),
            },
        );
        ranked.expanded += expanded.len();
        let reached: HashSet<&ConstellationId> = expanded.iter().map(|entry| &entry.id).collect();
        ranked.metrics.expand_us += micros(expansion_started);

        let lists_started = Instant::now();
        if env.ablations.routed_list {
            routed_all.extend(
                scored
                    .iter()
                    .filter(|(index, _)| reached.contains(&prep.star(*index).constellation_id))
                    .map(|(index, cosine)| (key(position, prep, *index), *cosine)),
            );
        }
        if env.ablations.flat_list {
            let (use_hnsw, _, _) =
                search_flat_with_ann_fallback(prep.count(), members.len(), env.config);
            let approximate = use_hnsw
                .then(|| prep.snap.ann_index(HnswParams::from_config(env.config)))
                .flatten();
            if let Some(index) = approximate {
                ranked.hnsw_sources.insert(position);
                flat_all.extend(
                    index
                        .search(qvec, env.config.ann_candidates)
                        .into_iter()
                        .filter_map(|(node, cosine)| {
                            prep.snap.row_star.get(node).map(|star| (*star, cosine))
                        })
                        .filter(|(star, _)| prep.alive(*star))
                        .map(|(star, cosine)| (key(position, prep, star), cosine)),
                );
            } else {
                flat_all.extend(
                    scored
                        .iter()
                        .map(|(index, cosine)| (key(position, prep, *index), *cosine)),
                );
            }
        }
        if env.ablations.lexical_list {
            let hits = lexical_stars(prep, text, &members)?;
            lexical_lists.push(
                hits.into_iter()
                    .map(|index| key(position, prep, index))
                    .collect(),
            );
        }
        ranked.metrics.lists_us += micros(lists_started);
    }

    by_cosine(&mut routed_all);
    by_cosine(&mut flat_all);
    let routed: Vec<HitKey> = routed_all.into_iter().map(|(entry, _)| entry).collect();
    let flat: Vec<HitKey> = flat_all.into_iter().map(|(entry, _)| entry).collect();
    let lexical = interleave(&lexical_lists);
    ranked.metrics.routed_list = routed.len();
    ranked.metrics.flat_list = flat.len();
    ranked.metrics.lexical_list = lexical.len();

    let fusion_started = Instant::now();
    let fused = fuse_rrf(&[&routed, &flat, &lexical], env.config.rrf_k);
    let items: Vec<CutItem<HitKey>> = fused
        .into_iter()
        .filter_map(|(entry, rrf_score)| {
            env.prepared[entry.source]
                .cosine(entry.star, qvec)
                .map(|cosine| CutItem {
                    key: entry,
                    cosine,
                    rrf_score,
                })
        })
        .collect();
    ranked.metrics.fuse_us = micros(fusion_started);

    let cut_started = Instant::now();
    ranked.before_cuts = items.len();
    let cut = cut_candidates(items, env.config, universe_best);
    ranked.below_threshold = cut.below_threshold;
    ranked.truncated = cut.truncated;
    ranked.hits = cut
        .selected
        .into_iter()
        .map(|item| (item.key, Some(item.cosine)))
        .collect();
    ranked.metrics.cut_us = micros(cut_started);
    Ok(Some(ranked))
}

/// BM25 over the authorized universe, without vectors or cosine cuts (`SS-R13`).
fn rank_degraded(
    env: &Env<'_>,
    participants: Vec<usize>,
    query: &SearchQuery,
    text: &str,
) -> Result<Ranked, ToolErrorEnvelope> {
    let query_type = query.query_type();
    let weights = weights_for(env, query_type);
    let mut ranked = Ranked::new(participants.clone());
    let mut lexical_lists: Vec<Vec<HitKey>> = Vec::new();
    for &position in &participants {
        let prep = &env.prepared[position];
        let started = Instant::now();
        let scope = (query_type == SearchQueryType::Feature).then(|| {
            let paths = constellation_paths(prep);
            let pins = pinned_constellations(query_type, &[], &paths, env.context);
            ranked.seeds += pins.len();
            feature_scope(env, prep, pins, BTreeMap::new(), &weights, false)
        });
        if let Some(set) = &scope {
            ranked.expanded += set.len();
        }
        ranked.metrics.expand_us += micros(started);
        let members = universe(prep, query, env, scope.as_ref());
        if env.ablations.lexical_list {
            let hits = lexical_stars(prep, text, &members)?;
            lexical_lists.push(
                hits.into_iter()
                    .map(|index| key(position, prep, index))
                    .collect(),
            );
        }
    }
    let mut merged = interleave(&lexical_lists);
    ranked.metrics.lexical_list = merged.len();
    ranked.before_cuts = merged.len();
    ranked.truncated = merged.len() > env.config.max_stars;
    merged.truncate(env.config.max_stars);
    ranked.hits = merged.into_iter().map(|entry| (entry, None)).collect();
    Ok(ranked)
}

// ---------------------------------------------------------------------------------------------
// Projection
// ---------------------------------------------------------------------------------------------

fn project_coordinate(coordinate: &SnapshotCoordinate) -> Option<CoordinateProjection> {
    Some(CoordinateProjection {
        path: coordinate.path.clone()?,
        symbol: effective_symbol(coordinate).map(str::to_owned),
        line: (coordinate.state == CoordinateState::Verified)
            .then_some(coordinate.line)
            .flatten(),
        state: coordinate.state,
    })
}

/// Public projection of one Star: never `fp`, never code (`C6`, `ST-R05`).
fn build_hit(env: &Env<'_>, entry: &HitKey, similarity: Option<f64>) -> StarHit {
    let prep = &env.prepared[entry.source];
    let star = prep.star(entry.star);
    let coordinates = prep.coordinates(entry.star);
    StarHit {
        id: star.id.clone(),
        origin: prep.source.origin.clone(),
        base: star
            .base
            .clone()
            .unwrap_or_else(|| StarRevisionBase(String::new())),
        kind: star.kind,
        state: prep.state(entry.star),
        constellation: prep
            .constellation(entry.star)
            .map_or_else(String::new, |constellation| {
                format!("observatory/{}", constellation.path)
            }),
        constellation_id: star.constellation_id.clone(),
        heading: star.heading.clone(),
        text: star.text.clone(),
        coordinates: coordinates
            .iter()
            .find(|coordinate| coordinate.is_primary)
            .and_then(project_coordinate),
        also: coordinates
            .iter()
            .filter(|coordinate| !coordinate.is_primary)
            .filter_map(project_coordinate)
            .collect(),
        lines: star
            .lines
            .iter()
            .map(|(line_type, target)| StarLineProjection {
                line_type: *line_type,
                target: target.clone(),
            })
            .collect(),
        similarity,
        also_found_by: Vec::new(),
    }
}

/// Regions of the delivered hits: the note's region, or the Regions of its Coordinates (`SS-R15`).
fn delivered_regions(
    env: &Env<'_>,
    hits: &[(HitKey, Option<f64>)],
) -> BTreeMap<usize, BTreeSet<String>> {
    let mut regions: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for (entry, _) in hits {
        let prep = &env.prepared[entry.source];
        if prep.source.checkout_root.is_none() {
            continue;
        }
        let set = regions.entry(entry.source).or_default();
        match prep
            .constellation(entry.star)
            .and_then(|constellation| constellation.region.as_deref())
        {
            Some(region) => {
                set.insert(region.trim_end_matches('/').to_owned());
            }
            None => {
                for path in prep
                    .coordinates(entry.star)
                    .iter()
                    .filter_map(|coordinate| coordinate.path.as_deref())
                {
                    set.insert(symbol_region(path, &prep.snap.regions));
                }
            }
        }
    }
    regions
}

/// Line-weighted coverage of the delivered hits, shared references included (`SS-R15`).
fn coverage_of(
    env: &Env<'_>,
    hits: &[(HitKey, Option<f64>)],
) -> (Option<f64>, BTreeMap<String, f64>) {
    let mut spans = Vec::new();
    for (position, regions) in delivered_regions(env, hits) {
        let prep = &env.prepared[position];
        let Some(definitions) = prep.snap.symbols.as_ref() else {
            continue;
        };
        for definition in definitions
            .iter()
            .filter(|definition| regions.contains(&definition.region))
        {
            spans.push(PublicSymbolSpan {
                region: if env.multi_source {
                    format!("{}:{}", prep.source.origin.id, definition.region)
                } else {
                    definition.region.clone()
                },
                symbol_locator: definition.locator.clone(),
                physical_lines: definition.lines,
                has_verified_star: definition.documented,
            });
        }
    }
    let report = compute_sky_coverage(&spans);
    (report.overall, report.by_region)
}

fn assemble_group(env: &Env<'_>, query_index: usize, ranked: &Ranked) -> QueryResultGroup {
    let (coverage, coverage_by_region) = coverage_of(env, &ranked.hits);
    QueryResultGroup {
        query_index,
        coverage,
        coverage_by_region,
        below_threshold: ranked.below_threshold,
        truncated: ranked.truncated,
        stars: ranked
            .hits
            .iter()
            .map(|(entry, similarity)| build_hit(env, entry, *similarity))
            .collect(),
        shared_star_ids: Vec::new(),
    }
}

fn trace_for(
    env: &Env<'_>,
    query_index: usize,
    query_type: SearchQueryType,
    ranked: &Ranked,
    degraded: bool,
) -> SearchTraceRecord {
    let executor = env.prepared.iter().find(|prep| prep.executor);
    let scale = ranked
        .participants
        .iter()
        .map(|position| {
            let prep = &env.prepared[*position];
            SourceScaleTrace {
                origin: prep.source.origin.clone(),
                constellation_cap: prep.scale.constellation_cap,
                expansion_depth: prep.scale.expansion_depth,
                cluster_degree_threshold: prep.scale.cluster_degree_threshold,
                use_hnsw: ranked.hnsw_sources.contains(position),
            }
        })
        .collect();
    let origins: Vec<ResultOrigin> = ranked
        .participants
        .iter()
        .map(|position| env.prepared[*position].source.origin.clone())
        .collect();
    SearchTraceRecord {
        execution_id: env.context.execution_id.clone(),
        project_id: env.context.project_id.clone(),
        branch_ref: env.context.branch_ref.clone(),
        generation_seq: executor.map(|prep| prep.snap.generation().seq),
        query_index,
        query_type,
        head_oid: env.context.head_oid.clone(),
        model_digest: pinned_embedding_model().manifest_sha256,
        sources: origins,
        strategies: effective_strategies(
            query_type,
            degraded,
            !ranked.hnsw_sources.is_empty(),
            &env.ablations,
        ),
        parameters: SearchTraceParameters::new(
            env.config,
            weights_for(env, query_type),
            scale,
            env.ablations,
        ),
        metrics: ranked.metrics,
        seeds_count: ranked.seeds,
        expanded_count: ranked.expanded,
        before_cuts: ranked.before_cuts,
        after_cuts: ranked.hits.len(),
        degraded: degraded.then_some(DegradedReason::EmbeddingsUnavailable),
        truncated: ranked.truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, source: usize) -> HitKey {
        HitKey {
            id: StarId(id.to_owned()),
            source,
            star: 0,
        }
    }

    fn ids(keys: &[HitKey]) -> Vec<String> {
        keys.iter()
            .map(|key| format!("{}@{}", key.id.0, key.source))
            .collect()
    }

    #[test]
    fn lexical_lists_interleave_by_position_in_source_order() {
        let merged = interleave(&[
            vec![entry("a1", 0), entry("a2", 0), entry("a3", 0)],
            vec![entry("b1", 1)],
            vec![entry("c1", 2), entry("c2", 2)],
        ]);
        assert_eq!(
            ids(&merged),
            ["a1@0", "b1@1", "c1@2", "a2@0", "c2@2", "a3@0"]
        );
        assert!(interleave(&[]).is_empty());
        assert!(interleave(&[Vec::new(), Vec::new()]).is_empty());
    }

    #[test]
    fn hits_order_by_id_first_then_by_source() {
        let mut keys = vec![entry("s2", 0), entry("s1", 1), entry("s1", 0)];
        keys.sort();
        assert_eq!(ids(&keys), ["s1@0", "s1@1", "s2@0"]);
    }

    #[test]
    fn paths_normalize_separators_and_trailing_slashes() {
        assert_eq!(normalized_path("src\\pay\\"), "src/pay");
        assert_eq!(normalized_path("./src/pay/"), "src/pay");
        assert_eq!(normalized_path("/"), "");
    }

    #[test]
    fn the_shortcuts_return_one_empty_group_per_query_and_degrade_only_semantic_queries() {
        let request = SearchRequest {
            queries: vec![
                SearchQuery::Symbol {
                    symbol: "a.b".to_owned(),
                },
                SearchQuery::Path {
                    path: "src".to_owned(),
                },
            ],
        };
        let exact_only = empty_lexical_response(&request);
        assert_eq!(exact_only.results.len(), 2);
        assert_eq!(exact_only.degraded, None);
        assert_eq!(exact_only.warning, None);
        let mixed = empty_lexical_response(&SearchRequest {
            queries: vec![
                SearchQuery::Path {
                    path: "src".to_owned(),
                },
                SearchQuery::Docs {
                    query: "terms".to_owned(),
                },
            ],
        });
        assert_eq!(mixed.degraded, Some(DegradedReason::EmbeddingsUnavailable));
        assert_eq!(mixed.warning.as_deref(), Some(DEGRADED_WARNING));
        assert_eq!(mixed.budget, SearchBudget { used: 0, limit: 0 });
        assert_eq!(mixed.results[1].query_index, 1);
    }
}
