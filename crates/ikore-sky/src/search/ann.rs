//! Deterministic in-memory HNSW for the flat list above the exact limit (`SS-R12`, `4-Q43`).
//!
//! The index is built over every searchable vector of one generation, inserted in the order the
//! caller supplies (ascending Star ID). Node levels come from a seeded `SplitMix64` generator,
//! and every tie breaks by node number, so two builds give identical graphs. Similarity is the
//! dot product of unit vectors.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::sync::Arc;

use super::SearchConfig;

const MAX_LEVEL: usize = 16;

/// Build and search parameters of the index (`hnsw_m`, `hnsw_ef_construction`, `hnsw_ef_search`, `hnsw_seed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HnswParams {
    pub m: usize,
    pub ef_construction: usize,
    pub ef_search: usize,
    pub seed: u64,
}

impl HnswParams {
    pub fn from_config(config: &SearchConfig) -> Self {
        Self {
            m: config.hnsw_m,
            ef_construction: config.hnsw_ef_construction,
            ef_search: config.hnsw_ef_search,
            seed: config.hnsw_seed,
        }
    }
}

/// Decides how the flat list runs and how many candidates it examines (`SS-R12`).
///
/// Returns `(use_hnsw, candidates_examined, candidate_lines_enabled)`. The approximate index is
/// used only when the population exceeds `flat_exact_max_stars` and the eligible universe is the
/// whole population. A filtered subset always uses the exact search. With the index, at most
/// `ann_candidates` candidates are examined, and a smaller population is examined in full.
/// `V4`, `V5`, and the candidate Lines stay off until the benchmark shows a gain.
pub fn search_flat_with_ann_fallback(
    population_size: usize,
    eligible_subset_size: usize,
    config: &SearchConfig,
) -> (bool, usize, bool) {
    let use_hnsw =
        population_size > config.flat_exact_max_stars && eligible_subset_size == population_size;
    let examined = if use_hnsw {
        config.ann_candidates.min(population_size)
    } else {
        eligible_subset_size
    };
    (use_hnsw, examined, false)
}

/// Seeded `SplitMix64` generator for node levels.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform value in `(0, 1]`.
    fn unit(&mut self) -> f64 {
        (((self.next_u64() >> 11) + 1) as f64) / (1u64 << 53) as f64
    }
}

/// A node with its similarity to the current query. Greater means closer, and a smaller node
/// number wins a tie.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Scored {
    similarity: f64,
    node: usize,
}

impl Eq for Scored {}

impl Ord for Scored {
    fn cmp(&self, other: &Self) -> Ordering {
        self.similarity
            .total_cmp(&other.similarity)
            .then_with(|| other.node.cmp(&self.node))
    }
}

impl PartialOrd for Scored {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Hierarchical navigable small-world graph over unit vectors.
#[derive(Clone, PartialEq)]
pub struct HnswIndex {
    dimension: usize,
    vectors: Arc<Vec<f32>>,
    params: HnswParams,
    /// `links[node][layer]` holds the neighbors of `node` on that layer.
    links: Vec<Vec<Vec<usize>>>,
    entry: Option<usize>,
    top_level: usize,
}

impl std::fmt::Debug for HnswIndex {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HnswIndex")
            .field("nodes", &self.links.len())
            .field("dimension", &self.dimension)
            .field("top_level", &self.top_level)
            .finish()
    }
}

/// Reusable visited marks, so a search does not allocate per call.
struct Visited {
    marks: Vec<u32>,
    stamp: u32,
}

impl Visited {
    fn new(size: usize) -> Self {
        Self {
            marks: vec![0; size],
            stamp: 0,
        }
    }

    fn next_search(&mut self) {
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            self.marks.fill(0);
            self.stamp = 1;
        }
    }

    /// Marks `node` and returns true the first time it is seen in this search.
    fn first_visit(&mut self, node: usize) -> bool {
        match self.marks.get_mut(node) {
            Some(mark) if *mark != self.stamp => {
                *mark = self.stamp;
                true
            }
            _ => false,
        }
    }
}

impl HnswIndex {
    /// Builds the index over `vectors`, a row-major matrix of unit vectors of `dimension`.
    ///
    /// Returns `None` when the matrix is empty or its length is not a multiple of the
    /// dimension. Rows are inserted in order, so the caller sorts them by Star ID.
    pub fn build(dimension: usize, vectors: Arc<Vec<f32>>, params: HnswParams) -> Option<Self> {
        if dimension == 0 || vectors.is_empty() || !vectors.len().is_multiple_of(dimension) {
            return None;
        }
        let nodes = vectors.len() / dimension;
        let mut index = Self {
            dimension,
            vectors,
            params: HnswParams {
                m: params.m.max(2),
                ef_construction: params.ef_construction.max(params.m.max(2)),
                ..params
            },
            links: Vec::with_capacity(nodes),
            entry: None,
            top_level: 0,
        };
        let mut generator = SplitMix64(params.seed);
        let level_scale = 1.0 / (index.params.m as f64).ln();
        let mut visited = Visited::new(nodes);
        for node in 0..nodes {
            let level = ((-generator.unit().ln() * level_scale).floor() as usize).min(MAX_LEVEL);
            index.insert(node, level, &mut visited);
        }
        Some(index)
    }

    /// Number of vectors in the index.
    pub fn len(&self) -> usize {
        self.links.len()
    }

    pub fn is_empty(&self) -> bool {
        self.links.is_empty()
    }

    fn row(&self, node: usize) -> &[f32] {
        let start = node * self.dimension;
        self.vectors
            .get(start..start + self.dimension)
            .unwrap_or(&[])
    }

    fn similarity(&self, query: &[f32], node: usize) -> f64 {
        dot(query, self.row(node))
    }

    fn max_links(&self, layer: usize) -> usize {
        if layer == 0 {
            self.params.m * 2
        } else {
            self.params.m
        }
    }

    fn insert(&mut self, node: usize, level: usize, visited: &mut Visited) {
        self.links.push(vec![Vec::new(); level + 1]);
        let Some(entry) = self.entry else {
            self.entry = Some(node);
            self.top_level = level;
            return;
        };
        let query: Vec<f32> = self.row(node).to_vec();
        let mut entry_points = vec![entry];
        for layer in (level + 1..=self.top_level).rev() {
            entry_points = vec![self.closest(&query, &entry_points, layer, visited)];
        }
        for layer in (0..=level.min(self.top_level)).rev() {
            let found = self.search_layer(
                &query,
                &entry_points,
                self.params.ef_construction,
                layer,
                visited,
            );
            let chosen = self.select_neighbors(&found, self.params.m);
            if let Some(own) = self.links[node].get_mut(layer) {
                own.clone_from(&chosen);
            }
            for neighbor in chosen {
                self.link_back(neighbor, node, layer);
            }
            entry_points = found.iter().map(|scored| scored.node).collect();
        }
        if level > self.top_level {
            self.entry = Some(node);
            self.top_level = level;
        }
    }

    /// Adds `node` to the links of `neighbor` on `layer`, pruning to the layer limit.
    fn link_back(&mut self, neighbor: usize, node: usize, layer: usize) {
        let limit = self.max_links(layer);
        let Some(links) = self.links.get_mut(neighbor).and_then(|l| l.get_mut(layer)) else {
            return;
        };
        links.push(node);
        if links.len() <= limit {
            return;
        }
        let candidates = std::mem::take(links);
        let base: Vec<f32> = self.row(neighbor).to_vec();
        let mut scored: Vec<Scored> = candidates
            .into_iter()
            .map(|other| Scored {
                similarity: self.similarity(&base, other),
                node: other,
            })
            .collect();
        scored.sort_by(|a, b| b.cmp(a));
        let kept = self.select_neighbors(&scored, limit);
        if let Some(links) = self.links.get_mut(neighbor).and_then(|l| l.get_mut(layer)) {
            *links = kept;
        }
    }

    /// Picks up to `count` neighbors from candidates sorted best-first, preferring diverse
    /// directions, then filling with the closest discarded ones.
    fn select_neighbors(&self, candidates: &[Scored], count: usize) -> Vec<usize> {
        let mut chosen: Vec<Scored> = Vec::with_capacity(count);
        let mut discarded: Vec<Scored> = Vec::new();
        for candidate in candidates {
            if chosen.len() >= count {
                break;
            }
            let diverse = chosen.iter().all(|kept| {
                candidate.similarity > dot(self.row(candidate.node), self.row(kept.node))
            });
            if diverse {
                chosen.push(*candidate);
            } else {
                discarded.push(*candidate);
            }
        }
        for candidate in discarded {
            if chosen.len() >= count {
                break;
            }
            chosen.push(candidate);
        }
        chosen.into_iter().map(|scored| scored.node).collect()
    }

    /// Greedy descent: the closest node to `query` reachable from `entries` on `layer`.
    fn closest(
        &self,
        query: &[f32],
        entries: &[usize],
        layer: usize,
        visited: &mut Visited,
    ) -> usize {
        self.search_layer(query, entries, 1, layer, visited)
            .first()
            .map_or_else(|| entries.first().copied().unwrap_or(0), |best| best.node)
    }

    /// Best-first search of one layer. Returns up to `ef` nodes, closest first.
    fn search_layer(
        &self,
        query: &[f32],
        entries: &[usize],
        ef: usize,
        layer: usize,
        visited: &mut Visited,
    ) -> Vec<Scored> {
        visited.next_search();
        let mut candidates: BinaryHeap<Scored> = BinaryHeap::new();
        let mut results: BinaryHeap<Reverse<Scored>> = BinaryHeap::new();
        for &entry in entries {
            if visited.first_visit(entry) {
                let scored = Scored {
                    similarity: self.similarity(query, entry),
                    node: entry,
                };
                candidates.push(scored);
                results.push(Reverse(scored));
            }
        }
        while results.len() > ef {
            results.pop();
        }
        while let Some(current) = candidates.pop() {
            if let Some(Reverse(worst)) = results.peek()
                && results.len() >= ef
                && current < *worst
            {
                break;
            }
            let neighbors = self
                .links
                .get(current.node)
                .and_then(|layers| layers.get(layer))
                .map_or(&[][..], Vec::as_slice);
            for &neighbor in neighbors {
                if !visited.first_visit(neighbor) {
                    continue;
                }
                let scored = Scored {
                    similarity: self.similarity(query, neighbor),
                    node: neighbor,
                };
                let admit = results.len() < ef
                    || results.peek().is_some_and(|Reverse(worst)| scored > *worst);
                if admit {
                    candidates.push(scored);
                    results.push(Reverse(scored));
                    if results.len() > ef {
                        results.pop();
                    }
                }
            }
        }
        let mut found: Vec<Scored> = results.into_iter().map(|Reverse(scored)| scored).collect();
        found.sort_by(|a, b| b.cmp(a));
        found
    }

    /// Returns up to `k` nodes closest to `query`, with their similarity, closest first.
    ///
    /// When `k` covers the whole index, every node is returned in exact order.
    pub fn search(&self, query: &[f32], k: usize) -> Vec<(usize, f64)> {
        let nodes = self.len();
        if nodes == 0 || k == 0 || query.len() != self.dimension {
            return Vec::new();
        }
        let mut ranked: Vec<Scored> = if k >= nodes {
            (0..nodes)
                .map(|node| Scored {
                    similarity: self.similarity(query, node),
                    node,
                })
                .collect()
        } else {
            let Some(entry) = self.entry else {
                return Vec::new();
            };
            let mut visited = Visited::new(nodes);
            let mut current = entry;
            for layer in (1..=self.top_level).rev() {
                current = self.closest(query, &[current], layer, &mut visited);
            }
            let ef = self.params.ef_search.max(k);
            self.search_layer(query, &[current], ef, 0, &mut visited)
        };
        ranked.sort_by(|a, b| b.cmp(a));
        ranked.truncate(k);
        ranked
            .into_iter()
            .map(|scored| (scored.node, scored.similarity))
            .collect()
    }
}

/// Dot product in `f64` of two equal-length `f32` vectors.
pub(super) fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| f64::from(*x) * f64::from(*y))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::default_search_config;

    fn random_unit_matrix(rows: usize, dimension: usize, seed: u64) -> Vec<f32> {
        let mut generator = SplitMix64(seed);
        let mut matrix = Vec::with_capacity(rows * dimension);
        for _ in 0..rows {
            let mut row: Vec<f64> = (0..dimension)
                .map(|_| generator.unit() * 2.0 - 1.0)
                .collect();
            let norm = row.iter().map(|v| v * v).sum::<f64>().sqrt();
            row.iter_mut().for_each(|v| *v /= norm);
            matrix.extend(row.into_iter().map(|v| v as f32));
        }
        matrix
    }

    fn exact_top(matrix: &[f32], dimension: usize, query: &[f32], k: usize) -> Vec<usize> {
        let mut scored: Vec<Scored> = matrix
            .chunks(dimension)
            .enumerate()
            .map(|(node, row)| Scored {
                similarity: dot(query, row),
                node,
            })
            .collect();
        scored.sort_by(|a, b| b.cmp(a));
        scored.into_iter().take(k).map(|s| s.node).collect()
    }

    fn test_params() -> HnswParams {
        HnswParams::from_config(&default_search_config())
    }

    #[test]
    fn the_decision_uses_hnsw_only_above_the_limit_and_for_the_whole_population() {
        let config = default_search_config();
        assert_eq!(
            search_flat_with_ann_fallback(55_000, 55_000, &config),
            (true, 256, false)
        );
        assert_eq!(
            search_flat_with_ann_fallback(50_000, 50_000, &config),
            (false, 50_000, false)
        );
        // A filtered subset of a large population still uses the exact search.
        assert_eq!(
            search_flat_with_ann_fallback(55_000, 1_200, &config),
            (false, 1_200, false)
        );
        let mut small = default_search_config();
        small.flat_exact_max_stars = 50;
        // A population smaller than the candidate limit is examined in full.
        assert_eq!(
            search_flat_with_ann_fallback(100, 100, &small),
            (true, 100, false)
        );
        assert_eq!(
            search_flat_with_ann_fallback(300, 300, &small),
            (true, 256, false)
        );
    }

    #[test]
    fn recall_at_ten_against_the_exact_search_is_at_least_95_percent() {
        let (rows, dimension) = (2_000, 32);
        let matrix = random_unit_matrix(rows, dimension, 7);
        let queries = random_unit_matrix(50, dimension, 99);
        let index = HnswIndex::build(dimension, Arc::new(matrix.clone()), test_params())
            .expect("index over a valid matrix");
        let mut hits = 0;
        for query in queries.chunks(dimension) {
            let exact = exact_top(&matrix, dimension, query, 10);
            let approximate: Vec<usize> = index
                .search(query, 10)
                .into_iter()
                .map(|(n, _)| n)
                .collect();
            hits += exact
                .iter()
                .filter(|node| approximate.contains(node))
                .count();
        }
        let recall = hits as f64 / 500.0;
        assert!(recall >= 0.95, "recall@10 was {recall}");
    }

    #[test]
    fn a_vector_in_the_index_finds_itself_first_and_results_are_sorted() {
        let (rows, dimension) = (400, 16);
        let matrix = random_unit_matrix(rows, dimension, 3);
        let index =
            HnswIndex::build(dimension, Arc::new(matrix.clone()), test_params()).expect("index");
        for node in [0, 17, 399] {
            let found = index.search(&matrix[node * dimension..(node + 1) * dimension], 5);
            assert_eq!(found.first().map(|(n, _)| *n), Some(node));
            assert!(found.windows(2).all(|pair| pair[0].1 >= pair[1].1));
        }
    }

    #[test]
    fn two_builds_with_the_same_seed_give_the_same_graph_and_a_new_seed_differs() {
        let (rows, dimension) = (600, 24);
        let matrix = Arc::new(random_unit_matrix(rows, dimension, 11));
        let first = HnswIndex::build(dimension, Arc::clone(&matrix), test_params()).expect("first");
        let second =
            HnswIndex::build(dimension, Arc::clone(&matrix), test_params()).expect("second");
        assert_eq!(first, second);
        let other_seed = HnswIndex::build(
            dimension,
            matrix,
            HnswParams {
                seed: 43,
                ..test_params()
            },
        )
        .expect("other seed");
        assert_ne!(first, other_seed);
    }

    #[test]
    fn a_request_covering_the_whole_index_returns_every_node_in_exact_order() {
        let (rows, dimension) = (40, 8);
        let matrix = random_unit_matrix(rows, dimension, 5);
        let index =
            HnswIndex::build(dimension, Arc::new(matrix.clone()), test_params()).expect("index");
        let query = &matrix[..dimension];
        let all: Vec<usize> = index
            .search(query, 256)
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(all, exact_top(&matrix, dimension, query, 256));
        assert_eq!(all.len(), rows);
    }

    #[test]
    fn invalid_matrices_and_queries_yield_no_index_and_no_results() {
        let params = test_params();
        assert!(HnswIndex::build(0, Arc::new(vec![1.0]), params).is_none());
        assert!(HnswIndex::build(4, Arc::new(Vec::new()), params).is_none());
        assert!(HnswIndex::build(4, Arc::new(vec![0.5; 6]), params).is_none());
        let index = HnswIndex::build(2, Arc::new(vec![1.0, 0.0, 0.0, 1.0]), params).expect("index");
        assert_eq!(index.len(), 2);
        assert!(index.search(&[1.0], 1).is_empty());
        assert!(index.search(&[1.0, 0.0], 0).is_empty());
        assert_eq!(index.search(&[1.0, 0.0], 1)[0].0, 0);
    }
}
