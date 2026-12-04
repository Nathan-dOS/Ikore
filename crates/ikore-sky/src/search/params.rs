//! Default search parameters, static Line weights, and ablation switches (`SS` parameter table, `SS-R07`, `C37`, `4-Q45`).

use serde::{Deserialize, Serialize};

use crate::observatory::LineType;

use super::{LineWeightTable, SearchConfig};

/// Returns provisional default search parameters (`SS` table, `C37`).
pub fn default_search_config() -> SearchConfig {
    let logical_cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    SearchConfig {
        seeds: 3,
        title_boost: 0.05,
        absolute_cosine_nomic: 0.35,
        relative_cut: 0.85,
        max_stars: 12,
        rrf_k: 60,
        neighbor_min_cosine: 0.30,
        depth_decay: 0.50,
        backlink_factor: 0.60,
        cluster_floor: 20,
        cluster_percentile: 0.95,
        cluster_fanout: 5,
        depth: 2,
        dense_depth: 1,
        dense_mean_degree: 15.0,
        flat_exact_max_stars: 50_000,
        ann_candidates: 256,
        hnsw_m: 16,
        hnsw_ef_construction: 200,
        hnsw_ef_search: 256,
        hnsw_seed: 42,
        initial_feature_stars: 12,
        coverage_milestones: vec![25, 50, 75, 100],
        max_concurrent: (logical_cores / 2).clamp(2, 8),
        queue_timeout_ms: 2_000,
    }
}

/// Returns the static Line weight table for the default map or a stage-role override (`SS-R07`, `D14`).
///
/// The role is compared exactly as written in the parameter table. Any other role, or none,
/// uses the default map. Weights are never learned.
pub fn line_weights_for_stage(stage_role: Option<&str>) -> LineWeightTable {
    let (contracts, tested_by, affects, link) = match stage_role {
        Some("Test") => (0.6, 1.0, 0.7, 0.5),
        Some("Contract") => (1.0, 0.6, 0.7, 0.5),
        _ => (1.0, 0.9, 0.7, 0.5),
    };
    LineWeightTable {
        contracts,
        tested_by,
        affects,
        link,
    }
}

/// Weight of one Line type in a weight table.
pub(super) fn weight_of(weights: &LineWeightTable, line_type: LineType) -> f64 {
    match line_type {
        LineType::Contracts => weights.contracts,
        LineType::TestedBy => weights.tested_by,
        LineType::Affects => weights.affects,
        LineType::Link => weights.link,
    }
}

/// Switches that turn one ranking ingredient off to measure its contribution (`4-Q45`).
///
/// Every switch is on by default. They live outside [`SearchConfig`] because a frozen test
/// builds that type field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchAblations {
    /// Ranked list of Stars inside the expanded Constellations (strategy `routed`).
    pub routed_list: bool,
    /// Ranked list over the whole eligible universe (strategies `flat` and `hnsw`).
    pub flat_list: bool,
    /// BM25 list (strategy `bm25`).
    pub lexical_list: bool,
    /// Expansion by Lines. When off, only the seeds and the pinned Constellations remain.
    pub line_expansion: bool,
    /// Lexical reinforcement of the Constellation title in routing.
    pub title_boost: bool,
    /// Backlink hops in the expansion.
    pub backlinks: bool,
    /// Stage-role Line weights. When off, the default weight map applies.
    pub stage_weights: bool,
}

impl Default for SearchAblations {
    fn default() -> Self {
        Self {
            routed_list: true,
            flat_list: true,
            lexical_list: true,
            line_expansion: true,
            title_boost: true,
            backlinks: true,
            stage_weights: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_reproduce_the_contract_parameter_table() {
        let cfg = default_search_config();
        assert_eq!(
            (cfg.seeds, cfg.max_stars, cfg.rrf_k, cfg.cluster_floor),
            (3, 12, 60, 20)
        );
        assert_eq!(
            (cfg.title_boost, cfg.absolute_cosine_nomic, cfg.relative_cut),
            (0.05, 0.35, 0.85)
        );
        assert_eq!(
            (
                cfg.neighbor_min_cosine,
                cfg.depth_decay,
                cfg.backlink_factor
            ),
            (0.30, 0.50, 0.60)
        );
        assert_eq!((cfg.cluster_percentile, cfg.cluster_fanout), (0.95, 5));
        assert_eq!(
            (cfg.depth, cfg.dense_depth, cfg.dense_mean_degree),
            (2, 1, 15.0)
        );
        assert_eq!(
            (cfg.flat_exact_max_stars, cfg.ann_candidates),
            (50_000, 256)
        );
        assert_eq!(
            (
                cfg.hnsw_m,
                cfg.hnsw_ef_construction,
                cfg.hnsw_ef_search,
                cfg.hnsw_seed
            ),
            (16, 200, 256, 42)
        );
        assert_eq!(cfg.initial_feature_stars, 12);
        assert_eq!(cfg.coverage_milestones, vec![25, 50, 75, 100]);
        assert_eq!(cfg.queue_timeout_ms, 2_000);
        assert!((2..=8).contains(&cfg.max_concurrent));
    }

    #[test]
    fn stage_roles_override_weights_only_on_an_exact_match() {
        let table = |role| {
            let w = line_weights_for_stage(role);
            (w.contracts, w.tested_by, w.affects, w.link)
        };
        assert_eq!(table(None), (1.0, 0.9, 0.7, 0.5));
        assert_eq!(table(Some("Test")), (0.6, 1.0, 0.7, 0.5));
        assert_eq!(table(Some("Contract")), (1.0, 0.6, 0.7, 0.5));
        assert_eq!(table(Some("test")), (1.0, 0.9, 0.7, 0.5));
        assert_eq!(table(Some("Reviewer")), (1.0, 0.9, 0.7, 0.5));
    }

    #[test]
    fn ablations_are_all_on_by_default() {
        let all = SearchAblations::default();
        assert!(
            all.routed_list
                && all.flat_list
                && all.lexical_list
                && all.line_expansion
                && all.title_boost
                && all.backlinks
                && all.stage_weights
        );
    }
}
