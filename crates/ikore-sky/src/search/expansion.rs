//! Stage 2: expansion over Lines with `V1`–`V3`, Cluster fanout, and the Constellation cap (`SS-R06`–`SS-R08`, `SS-R11`).

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::index::{ScaleParameters, SkyMetrics, compute_scale_parameters};
use crate::observatory::ConstellationId;

use super::params::weight_of;
use super::{DirectedLineEdge, ExpandedConstellation, ExpansionInput, SearchConfig};

/// Internal switches of the expansion. Defaults reproduce the contract algorithm.
#[derive(Clone, Copy)]
pub(super) struct ExpansionOptions<'a> {
    /// `V2`: require the neighbor cosine to reach `neighbor_min_cosine`. Off in degraded search.
    pub(super) semantic_filter: bool,
    /// Follow Lines backwards (backlinks).
    pub(super) backlinks: bool,
    /// Follow Lines at all. When off, only the seeds and the pinned Constellations remain.
    pub(super) follow_lines: bool,
    /// Constellations the expansion may reach, when the universe is restricted.
    pub(super) allowed: Option<&'a HashSet<ConstellationId>>,
}

impl Default for ExpansionOptions<'_> {
    fn default() -> Self {
        Self {
            semantic_filter: true,
            backlinks: true,
            follow_lines: true,
            allowed: None,
        }
    }
}

/// Stage 2 expansion (`V1` simple paths + backlinks, `V2` neighbor cosine filter, `V3` stage weights, `Cluster` fanout, `SS-R06`–`SS-R08`).
///
/// The result lists the pinned Constellations and the seeds at depth 0 with their relevance,
/// then the admitted neighbors. A pinned Constellation always stays, even when the pinned set
/// alone exceeds the cap; then nothing expands.
pub fn expand_constellations(
    input: &ExpansionInput,
    config: &SearchConfig,
) -> Vec<ExpandedConstellation> {
    expand_with_options(input, config, ExpansionOptions::default())
}

struct Root {
    id: ConstellationId,
    relevance: f64,
}

type Adjacency<'a> =
    HashMap<&'a ConstellationId, Vec<(&'a ConstellationId, crate::observatory::LineType)>>;

struct Graph<'a> {
    input: &'a ExpansionInput,
    config: &'a SearchConfig,
    options: ExpansionOptions<'a>,
    forward: Adjacency<'a>,
    backward: Adjacency<'a>,
    clusters: HashSet<&'a ConstellationId>,
}

pub(super) fn expand_with_options(
    input: &ExpansionInput,
    config: &SearchConfig,
    options: ExpansionOptions<'_>,
) -> Vec<ExpandedConstellation> {
    let relevance_of_pin =
        |id: &ConstellationId| input.neighbor_cosines.get(id).copied().unwrap_or(1.0);
    let mut admitted: Vec<ExpandedConstellation> = Vec::new();
    let mut admitted_ids: HashSet<ConstellationId> = HashSet::new();
    let mut roots: Vec<Root> = Vec::new();

    for id in &input.routing.pinned_constellations {
        if admitted_ids.insert(id.clone()) {
            let relevance = relevance_of_pin(id);
            admitted.push(ExpandedConstellation {
                id: id.clone(),
                score: relevance,
                depth: 0,
            });
            roots.push(Root {
                id: id.clone(),
                relevance,
            });
        }
    }
    let mut seeds: Vec<&(ConstellationId, f64)> = input.routing.ordinary_seeds.iter().collect();
    seeds.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (id, relevance) in seeds {
        if admitted.len() >= input.constellation_cap {
            break;
        }
        if admitted_ids.insert(id.clone()) {
            admitted.push(ExpandedConstellation {
                id: id.clone(),
                score: *relevance,
                depth: 0,
            });
            roots.push(Root {
                id: id.clone(),
                relevance: *relevance,
            });
        }
    }

    let slots = input.constellation_cap.saturating_sub(admitted.len());
    if slots > 0 && options.follow_lines && input.max_depth > 0 && !roots.is_empty() {
        let graph = Graph::new(input, config, options);
        roots.sort_by(|a, b| {
            b.relevance
                .total_cmp(&a.relevance)
                .then_with(|| a.id.cmp(&b.id))
        });
        let per_root: Vec<BTreeMap<ConstellationId, (f64, usize)>> =
            roots.iter().map(|root| graph.explore(root)).collect();
        let overall = best_over_roots(&per_root);
        admit_neighbors(slots, &per_root, &overall, &mut admitted, &mut admitted_ids);
    }

    admitted.sort_by(|a, b| {
        a.depth
            .cmp(&b.depth)
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| a.id.cmp(&b.id))
    });
    admitted
}

impl<'a> Graph<'a> {
    fn new(
        input: &'a ExpansionInput,
        config: &'a SearchConfig,
        options: ExpansionOptions<'a>,
    ) -> Self {
        let mut forward: Adjacency<'a> = HashMap::new();
        let mut backward: Adjacency<'a> = HashMap::new();
        for edge in &input.edges {
            forward
                .entry(&edge.source)
                .or_default()
                .push((&edge.target, edge.line_type));
            backward
                .entry(&edge.target)
                .or_default()
                .push((&edge.source, edge.line_type));
        }
        Self {
            input,
            config,
            options,
            forward,
            backward,
            clusters: input.cluster_ids.iter().collect(),
        }
    }

    /// Scores every simple path from `root` up to `max_depth` and keeps the best per Constellation.
    fn explore(&self, root: &Root) -> BTreeMap<ConstellationId, (f64, usize)> {
        let mut best = BTreeMap::new();
        let mut path = vec![root.id.clone()];
        self.walk(&root.id, 0, root.relevance, &mut path, &mut best);
        best
    }

    fn walk(
        &self,
        node: &ConstellationId,
        depth: usize,
        relevance: f64,
        path: &mut Vec<ConstellationId>,
        best: &mut BTreeMap<ConstellationId, (f64, usize)>,
    ) {
        if depth >= self.input.max_depth {
            return;
        }
        for (neighbor, score) in self.neighbors(node, depth + 1, relevance, path) {
            let better = best
                .get(&neighbor)
                .is_none_or(|(known_score, known_depth)| {
                    score > *known_score || (score == *known_score && depth + 1 < *known_depth)
                });
            if better {
                best.insert(neighbor.clone(), (score, depth + 1));
            }
            path.push(neighbor.clone());
            self.walk(&neighbor, depth + 1, relevance, path, best);
            path.pop();
        }
    }

    /// Scores every hop out of `node` (forward and backlinks) before any Cluster cut.
    ///
    /// `score = relevance × edge weight × depth_decay^(depth − 1) × direction`. A hop that
    /// revisits a node of the same path is discarded, and two hops to one neighbor keep the
    /// larger score.
    fn neighbors(
        &self,
        node: &ConstellationId,
        depth: usize,
        relevance: f64,
        path: &[ConstellationId],
    ) -> Vec<(ConstellationId, f64)> {
        let decay = self
            .config
            .depth_decay
            .powi(i32::try_from(depth - 1).unwrap_or(i32::MAX));
        let mut scored: BTreeMap<&ConstellationId, f64> = BTreeMap::new();
        let mut offer = |neighbor: &'a ConstellationId, weight: f64, direction: f64| {
            if neighbor == node || path.contains(neighbor) {
                return;
            }
            if self
                .options
                .allowed
                .is_some_and(|allowed| !allowed.contains(neighbor))
            {
                return;
            }
            if self.options.semantic_filter
                && !self
                    .input
                    .neighbor_cosines
                    .get(neighbor)
                    .is_some_and(|cosine| *cosine >= self.config.neighbor_min_cosine)
            {
                return;
            }
            let score = relevance * weight * decay * direction;
            scored
                .entry(neighbor)
                .and_modify(|known| *known = known.max(score))
                .or_insert(score);
        };
        for (target, line_type) in self.forward.get(node).into_iter().flatten() {
            offer(target, weight_of(&self.input.weights, *line_type), 1.0);
        }
        if self.options.backlinks {
            for (source, line_type) in self.backward.get(node).into_iter().flatten() {
                offer(
                    source,
                    weight_of(&self.input.weights, *line_type),
                    self.config.backlink_factor,
                );
            }
        }
        let mut hops: Vec<(ConstellationId, f64)> = scored
            .into_iter()
            .map(|(id, score)| (id.clone(), score))
            .collect();
        hops.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        if self.clusters.contains(node) {
            hops.truncate(self.config.cluster_fanout);
        }
        hops
    }
}

fn best_over_roots(
    per_root: &[BTreeMap<ConstellationId, (f64, usize)>],
) -> BTreeMap<ConstellationId, (f64, usize)> {
    let mut overall: BTreeMap<ConstellationId, (f64, usize)> = BTreeMap::new();
    for reached in per_root {
        for (id, (score, depth)) in reached {
            let better = overall.get(id).is_none_or(|(known_score, known_depth)| {
                *score > *known_score || (*score == *known_score && *depth < *known_depth)
            });
            if better {
                overall.insert(id.clone(), (*score, *depth));
            }
        }
    }
    overall
}

/// Fills the remaining cap: equal shares per root first, then the leftovers in relevance order.
///
/// Within a root, candidates go layer by layer (depth), then by score and ID. A Constellation
/// already admitted is skipped without using a slot.
fn admit_neighbors(
    slots: usize,
    per_root: &[BTreeMap<ConstellationId, (f64, usize)>],
    overall: &BTreeMap<ConstellationId, (f64, usize)>,
    admitted: &mut Vec<ExpandedConstellation>,
    admitted_ids: &mut HashSet<ConstellationId>,
) {
    let mut pools: Vec<VecDeque<ConstellationId>> = per_root
        .iter()
        .map(|reached| {
            let mut candidates: Vec<(&ConstellationId, &(f64, usize))> = reached.iter().collect();
            candidates.sort_by(|a, b| {
                a.1.1
                    .cmp(&b.1.1)
                    .then_with(|| b.1.0.total_cmp(&a.1.0))
                    .then_with(|| a.0.cmp(b.0))
            });
            candidates.into_iter().map(|(id, _)| id.clone()).collect()
        })
        .collect();

    let mut left = slots;
    let mut admit_next = |pool: &mut VecDeque<ConstellationId>, left: &mut usize| -> bool {
        while let Some(id) = pool.pop_front() {
            if admitted_ids.contains(&id) {
                continue;
            }
            let (score, depth) = overall.get(&id).copied().unwrap_or((0.0, 1));
            admitted_ids.insert(id.clone());
            admitted.push(ExpandedConstellation { id, score, depth });
            *left -= 1;
            return true;
        }
        false
    };

    let share = slots / pools.len();
    let remainder = slots % pools.len();
    for (position, pool) in pools.iter_mut().enumerate() {
        let quota = share + usize::from(position < remainder);
        for _ in 0..quota {
            if left == 0 || !admit_next(pool, &mut left) {
                break;
            }
        }
    }
    while left > 0 {
        let mut progressed = false;
        for pool in &mut pools {
            if left == 0 {
                break;
            }
            progressed |= admit_next(pool, &mut left);
        }
        if !progressed {
            break;
        }
    }
}

/// Degree of each Constellation: distinct neighbors in any direction, without self-links (`SS-R11`).
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "used by the full scoped search in the next commits"
    )
)]
pub(super) fn constellation_degrees<'a>(
    ids: impl IntoIterator<Item = &'a ConstellationId>,
    edges: &[DirectedLineEdge],
) -> HashMap<ConstellationId, usize> {
    let mut neighbors: HashMap<&ConstellationId, HashSet<&ConstellationId>> =
        ids.into_iter().map(|id| (id, HashSet::new())).collect();
    for edge in edges {
        if edge.source == edge.target
            || !neighbors.contains_key(&edge.source)
            || !neighbors.contains_key(&edge.target)
        {
            continue;
        }
        if let Some(set) = neighbors.get_mut(&edge.source) {
            set.insert(&edge.target);
        }
        if let Some(set) = neighbors.get_mut(&edge.target) {
            set.insert(&edge.source);
        }
    }
    neighbors
        .into_iter()
        .map(|(id, set)| (id.clone(), set.len()))
        .collect()
}

/// Constellations that expand as a Cluster: type `hub`, or a degree above the threshold (`SS-R08`, `SS-R11`).
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "used by the full scoped search in the next commits"
    )
)]
pub(super) fn cluster_constellations(
    degrees: &HashMap<ConstellationId, usize>,
    hubs: &HashSet<ConstellationId>,
    threshold: usize,
) -> Vec<ConstellationId> {
    let mut clusters: Vec<ConstellationId> = degrees
        .iter()
        .filter(|(id, degree)| hubs.contains(*id) || **degree > threshold)
        .map(|(id, _)| id.clone())
        .collect();
    clusters.sort();
    clusters
}

/// Scale parameters of one source from its stored metrics (`SS-R11`).
///
/// The cap comes from the index computation. The depth and the Cluster threshold follow the
/// effective configuration, which equals the index computation with the default parameters.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "used by the full scoped search in the next commits"
    )
)]
pub(super) fn scale_for(metrics: &SkyMetrics, config: &SearchConfig) -> ScaleParameters {
    let from_index = compute_scale_parameters(metrics);
    ScaleParameters {
        cluster_degree_threshold: metrics.p95_degree.max(config.cluster_floor),
        constellation_cap: from_index.constellation_cap,
        expansion_depth: if metrics.mean_degree > config.dense_mean_degree {
            config.dense_depth
        } else {
            config.depth
        },
        ordinary_seeds: config.seeds,
        use_hnsw: metrics.searchable_stars > config.flat_exact_max_stars,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::observatory::LineType;
    use crate::search::{RoutingResult, default_search_config, line_weights_for_stage};

    use super::*;

    fn id(name: &str) -> ConstellationId {
        ConstellationId(format!("con_{name}"))
    }

    fn edge(source: &str, target: &str, line_type: LineType) -> DirectedLineEdge {
        DirectedLineEdge {
            source: id(source),
            target: id(target),
            line_type,
        }
    }

    fn input(
        seeds: &[(&str, f64)],
        pinned: &[&str],
        edges: Vec<DirectedLineEdge>,
        cap: usize,
        depth: usize,
    ) -> ExpansionInput {
        let mut cosines = BTreeMap::new();
        for edge in &edges {
            cosines.insert(edge.source.clone(), 0.9);
            cosines.insert(edge.target.clone(), 0.9);
        }
        for (name, _) in seeds {
            cosines.insert(id(name), 0.9);
        }
        for name in pinned {
            cosines.entry(id(name)).or_insert(0.9);
        }
        ExpansionInput {
            routing: RoutingResult {
                ordinary_seeds: seeds.iter().map(|(n, r)| (id(n), *r)).collect(),
                pinned_constellations: pinned.iter().map(|n| id(n)).collect(),
            },
            edges,
            neighbor_cosines: cosines,
            cluster_ids: Vec::new(),
            weights: line_weights_for_stage(None),
            constellation_cap: cap,
            max_depth: depth,
        }
    }

    fn ids(expanded: &[ExpandedConstellation]) -> Vec<String> {
        expanded
            .iter()
            .map(|e| e.id.0.replace("con_", ""))
            .collect()
    }

    fn find<'a>(expanded: &'a [ExpandedConstellation], name: &str) -> &'a ExpandedConstellation {
        expanded
            .iter()
            .find(|e| e.id == id(name))
            .unwrap_or_else(|| panic!("{name} was not expanded"))
    }

    #[test]
    fn a_cycle_never_consumes_a_slot_twice_and_never_revisits_the_seed() {
        let edges = vec![
            edge("A", "B", LineType::Contracts),
            edge("B", "C", LineType::Contracts),
            edge("C", "A", LineType::Contracts),
        ];
        let expanded = expand_constellations(
            &input(&[("A", 1.0)], &[], edges, 12, 3),
            &default_search_config(),
        );
        let mut names = ids(&expanded);
        names.sort();
        assert_eq!(names, ["A", "B", "C"]);
        assert_eq!(find(&expanded, "A").depth, 0);
    }

    #[test]
    fn two_paths_to_one_neighbor_keep_the_larger_score_and_its_depth() {
        let edges = vec![
            edge("S", "X", LineType::Affects),
            edge("S", "Y", LineType::TestedBy),
            edge("Y", "X", LineType::Contracts),
        ];
        let expanded = expand_constellations(
            &input(&[("S", 1.0)], &[], edges, 12, 2),
            &default_search_config(),
        );
        let x = find(&expanded, "X");
        assert!(
            (x.score - 0.7).abs() < 1e-9,
            "direct affects hop wins: {}",
            x.score
        );
        assert_eq!(x.depth, 1);
        let y = find(&expanded, "Y");
        assert!((y.score - 0.9).abs() < 1e-9);
    }

    #[test]
    fn a_backlink_hop_uses_the_backlink_factor_and_can_be_turned_off() {
        let edges = vec![edge("N", "S", LineType::Contracts)];
        let config = default_search_config();
        let with = expand_constellations(&input(&[("S", 1.0)], &[], edges.clone(), 12, 1), &config);
        assert!((find(&with, "N").score - 0.6).abs() < 1e-9);
        let without = expand_with_options(
            &input(&[("S", 1.0)], &[], edges, 12, 1),
            &config,
            ExpansionOptions {
                backlinks: false,
                ..ExpansionOptions::default()
            },
        );
        assert_eq!(ids(&without), ["S"]);
    }

    #[test]
    fn turning_line_expansion_off_keeps_only_seeds_and_pins() {
        let edges = vec![edge("S", "N", LineType::Contracts)];
        let expanded = expand_with_options(
            &input(&[("S", 1.0)], &["P"], edges, 12, 2),
            &default_search_config(),
            ExpansionOptions {
                follow_lines: false,
                ..ExpansionOptions::default()
            },
        );
        let mut names = ids(&expanded);
        names.sort();
        assert_eq!(names, ["P", "S"]);
    }

    #[test]
    fn a_neighbor_without_a_cosine_fails_v2_but_passes_when_v2_is_off() {
        let edges = vec![edge("S", "N", LineType::Contracts)];
        let mut request = input(&[("S", 1.0)], &[], edges, 12, 1);
        request.neighbor_cosines.remove(&id("N"));
        let config = default_search_config();
        assert_eq!(ids(&expand_constellations(&request, &config)), ["S"]);
        let degraded = expand_with_options(
            &request,
            &config,
            ExpansionOptions {
                semantic_filter: false,
                ..ExpansionOptions::default()
            },
        );
        assert_eq!(ids(&degraded).len(), 2);
    }

    fn fan(root: &str, prefix: &str, count: usize) -> Vec<DirectedLineEdge> {
        (0..count)
            .map(|n| edge(root, &format!("{prefix}{n}"), LineType::Contracts))
            .collect()
    }

    #[test]
    fn remaining_slots_are_split_equally_with_the_remainder_to_the_most_relevant_root() {
        let mut edges = fan("S1", "a", 6);
        edges.extend(fan("S2", "b", 6));
        // 2 roots + 5 slots: the more relevant root S1 gets 3 and S2 gets 2.
        let expanded = expand_constellations(
            &input(&[("S1", 0.9), ("S2", 0.8)], &[], edges, 7, 1),
            &default_search_config(),
        );
        let from_a = ids(&expanded).iter().filter(|n| n.starts_with('a')).count();
        let from_b = ids(&expanded).iter().filter(|n| n.starts_with('b')).count();
        assert_eq!((from_a, from_b), (3, 2));
    }

    #[test]
    fn leftover_slots_go_to_the_other_roots_in_relevance_order() {
        let mut edges = fan("S1", "a", 6);
        edges.extend(fan("S2", "b", 1));
        // 5 slots: S1 quota 3, S2 quota 2 but only one candidate; S1 receives the leftover.
        let expanded = expand_constellations(
            &input(&[("S1", 0.9), ("S2", 0.8)], &[], edges, 7, 1),
            &default_search_config(),
        );
        let from_a = ids(&expanded).iter().filter(|n| n.starts_with('a')).count();
        let from_b = ids(&expanded).iter().filter(|n| n.starts_with('b')).count();
        assert_eq!((from_a, from_b), (4, 1));
    }

    #[test]
    fn a_shared_neighbor_is_deduplicated_before_it_uses_a_slot() {
        let edges = vec![
            edge("S1", "shared", LineType::Contracts),
            edge("S2", "shared", LineType::Contracts),
            edge("S1", "own1", LineType::Link),
            edge("S2", "own2", LineType::Link),
        ];
        // 2 roots + 3 slots: shared, own1 and own2 all fit because shared counts once.
        let expanded = expand_constellations(
            &input(&[("S1", 0.9), ("S2", 0.8)], &[], edges, 5, 1),
            &default_search_config(),
        );
        let mut names = ids(&expanded);
        names.sort();
        assert_eq!(names, ["S1", "S2", "own1", "own2", "shared"]);
    }

    #[test]
    fn pinned_constellations_stay_even_when_they_alone_exceed_the_cap_and_nothing_expands() {
        let edges = vec![edge("P1", "N", LineType::Contracts)];
        let expanded = expand_constellations(
            &input(&[("S", 0.9)], &["P1", "P2", "P3"], edges, 2, 2),
            &default_search_config(),
        );
        let mut names = ids(&expanded);
        names.sort();
        assert_eq!(names, ["P1", "P2", "P3"]);
        assert!(expanded.iter().all(|e| e.depth == 0));
    }

    #[test]
    fn a_pinned_constellation_scores_with_its_cosine_and_expands_like_a_seed() {
        let edges = vec![edge("P", "N", LineType::Contracts)];
        let mut request = input(&[], &["P"], edges, 12, 1);
        request.neighbor_cosines.insert(id("P"), 0.5);
        let expanded = expand_constellations(&request, &default_search_config());
        assert!((find(&expanded, "P").score - 0.5).abs() < 1e-12);
        assert!((find(&expanded, "N").score - 0.5).abs() < 1e-12);
    }

    #[test]
    fn dense_graphs_use_the_dense_depth_and_the_cluster_threshold_follows_p95() {
        let config = default_search_config();
        let mut metrics = crate::index::compute_sky_metrics(&[], &[], 10);
        metrics.mean_degree = 15.0;
        metrics.p95_degree = 7;
        let sparse = scale_for(&metrics, &config);
        assert_eq!(sparse.expansion_depth, 2);
        assert_eq!(sparse.cluster_degree_threshold, 20);
        metrics.mean_degree = 15.1;
        metrics.p95_degree = 33;
        let dense = scale_for(&metrics, &config);
        assert_eq!(dense.expansion_depth, 1);
        assert_eq!(dense.cluster_degree_threshold, 33);
        assert_eq!(dense.constellation_cap, 12);
    }

    #[test]
    fn clusters_are_hubs_or_nodes_with_a_degree_strictly_above_the_threshold() {
        let nodes: Vec<ConstellationId> = ["hub", "big", "edge", "n1", "n2", "n3"]
            .iter()
            .map(|n| id(n))
            .collect();
        let edges = vec![
            edge("big", "n1", LineType::Link),
            edge("n1", "big", LineType::Link),
            edge("big", "n2", LineType::Link),
            edge("n3", "big", LineType::Link),
            edge("big", "big", LineType::Link),
            edge("edge", "n1", LineType::Link),
        ];
        let degrees = constellation_degrees(&nodes, &edges);
        assert_eq!(degrees[&id("big")], 3);
        assert_eq!(degrees[&id("n1")], 2);
        let hubs: HashSet<_> = [id("hub")].into_iter().collect();
        assert_eq!(cluster_constellations(&degrees, &hubs, 3), [id("hub")]);
        assert_eq!(
            cluster_constellations(&degrees, &hubs, 2),
            [id("big"), id("hub")]
        );
    }
}
