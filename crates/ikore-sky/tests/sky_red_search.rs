//! Layer 3 red tests — Group 6: Three-stage search algorithm and `2-Q6` scope separation (`SS-R05`–`SS-R10`, `SS-R12`–`SS-R14`, `SS-R16`, `SS-R17`).

use std::collections::BTreeMap;

use ikore_sky::coordinates::{CoordinateState, StarState};
use ikore_sky::observatory::{ConstellationId, LineType, StarId, StarKind, StarRevisionBase};
use ikore_sky::search::{
    CoordinateProjection, DegradedReason, DirectedLineEdge, ExpansionInput, HostSearchContext,
    QueryResultGroup, RankedStarCandidate, ResultOrigin, RoutingResult, SearchBudget, SearchConfig,
    SearchQuery, SearchQueryType, SearchRequest, StarHit, apply_similarity_cuts,
    build_initial_feature_package, build_search_trace, deduplicate_batch_groups,
    default_search_config, execute_scoped_search, expand_constellations, fuse_three_lists_rrf,
    line_weights_for_stage, route_constellations, search_degraded_lexical,
    search_flat_with_ann_fallback,
};

fn sample_context() -> HostSearchContext {
    HostSearchContext {
        project_id: "proj-1".to_owned(),
        branch_ref: "main".to_owned(),
        head_oid: "aaaa1111".to_owned(),
        execution_id: "exec-1".to_owned(),
        active_feature_constellation: Some(ConstellationId(
            "con_01JDXK3M9Q7Z4V8B2N6C5T1R0F".to_owned(),
        )),
        required_context_paths: vec!["observatory/billing/order.md".to_owned()],
        active_stage_role: Some("Test".to_owned()),
        stage_allowed_kinds: Some(vec![StarKind::Test, StarKind::Invariant]),
    }
}

fn sample_star_hit(id: &str) -> StarHit {
    StarHit {
        id: StarId(id.to_owned()),
        origin: ResultOrigin::project("proj-1"),
        base: StarRevisionBase("a".repeat(64)),
        kind: StarKind::Behavior,
        state: StarState::Verified,
        constellation: "observatory/billing/order.md".to_owned(),
        constellation_id: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()),
        heading: "Stars".to_owned(),
        text: "Shipping is added to the order total.".to_owned(),
        coordinates: Some(CoordinateProjection {
            path: "src/billing/order.py".to_owned(),
            symbol: Some("billing.order.Order.total".to_owned()),
            line: Some(15),
            state: CoordinateState::Verified,
        }),
        also: Vec::new(),
        lines: Vec::new(),
        similarity: Some(0.91),
        also_found_by: Vec::new(),
    }
}

#[test]
#[ignore = "sky-red:4d:SS-R05"]
fn sky_red_ss_r05_routes_top3_ordinary_seeds_and_pins_feature_only_in_feature_or_stage_scope() {
    // Covers SS-R05 and Decision 2-Q6 (project scope does not privilege the active feature).
    let cfg = default_search_config();
    assert_eq!(cfg.seeds, 3);
    let ctx = sample_context();
    let feat_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0F".to_owned());
    let candidates = vec![
        (feat_id.clone(), "Shipping feature".to_owned(), 0.20),
        (
            ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R01".to_owned()),
            "Order billing".to_owned(),
            0.88,
        ),
        (
            ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R02".to_owned()),
            "Invoice ledger".to_owned(),
            0.84,
        ),
        (
            ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R03".to_owned()),
            "Carrier rates".to_owned(),
            0.80,
        ),
        (
            ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R04".to_owned()),
            "Tax rules".to_owned(),
            0.70,
        ),
    ];

    let feature_route = route_constellations(
        SearchQueryType::Feature,
        &["order", "billing"],
        &candidates,
        &ctx,
        &cfg,
    );
    assert_eq!(feature_route.ordinary_seeds.len(), 3);
    assert!(feature_route.pinned_constellations.contains(&feat_id));

    let project_route = route_constellations(
        SearchQueryType::Project,
        &["order", "billing"],
        &candidates,
        &ctx,
        &cfg,
    );
    assert_eq!(project_route.ordinary_seeds.len(), 3);
    assert!(
        project_route.pinned_constellations.is_empty(),
        "project search must not implicitly pin the active feature (2-Q6)"
    );
    assert!(
        !project_route
            .ordinary_seeds
            .iter()
            .any(|(id, _)| id == &feat_id),
        "low-scoring active feature gets no privilege in project scope"
    );
}

#[test]
#[ignore = "sky-red:4d:SS-R06"]
fn sky_red_ss_r06_v1_scores_simple_paths_backlinks_and_discards_seed_revisit() {
    let cfg = default_search_config();
    let billing = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R01".to_owned());
    let order_tests = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R02".to_owned());
    let shipping = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R03".to_owned());

    let mut cosines = BTreeMap::new();
    cosines.insert(billing.clone(), 1.0);
    cosines.insert(order_tests.clone(), 0.8);
    cosines.insert(shipping.clone(), 0.7);

    let expanded = expand_constellations(
        &ExpansionInput {
            routing: RoutingResult {
                ordinary_seeds: vec![(billing.clone(), 1.0)],
                pinned_constellations: Vec::new(),
            },
            edges: vec![
                DirectedLineEdge {
                    source: billing.clone(),
                    target: order_tests.clone(),
                    line_type: LineType::TestedBy,
                },
                DirectedLineEdge {
                    source: shipping.clone(),
                    target: order_tests.clone(),
                    line_type: LineType::TestedBy,
                },
            ],
            neighbor_cosines: cosines,
            cluster_ids: Vec::new(),
            weights: line_weights_for_stage(None),
            constellation_cap: 12,
            max_depth: 2,
        },
        &cfg,
    );

    let tests_entry = expanded
        .iter()
        .find(|e| e.id == order_tests)
        .expect("direct hop Order tests");
    assert!((tests_entry.score - 0.9).abs() < 1e-6);

    let ship_entry = expanded
        .iter()
        .find(|e| e.id == shipping)
        .expect("backlink hop Shipping");
    assert!((ship_entry.score - 0.27).abs() < 1e-6);
    assert_eq!(
        expanded.iter().filter(|e| e.id == billing).count(),
        1,
        "backlink revisiting seed must be discarded"
    );
}

#[test]
#[ignore = "sky-red:4d:SS-R07"]
fn sky_red_ss_r07_v2_filters_low_cosine_neighbors_and_v3_applies_stage_weights() {
    let cfg = default_search_config();
    let test_weights = line_weights_for_stage(Some("Test"));
    let contract_weights = line_weights_for_stage(Some("Contract"));
    assert!(test_weights.tested_by > test_weights.contracts);
    assert!(contract_weights.contracts > contract_weights.tested_by);

    let seed = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R01".to_owned());
    let low_neighbor = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R02".to_owned());
    let pass_neighbor = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R03".to_owned());
    let mut cosines = BTreeMap::new();
    cosines.insert(seed.clone(), 0.9);
    cosines.insert(low_neighbor.clone(), 0.29);
    cosines.insert(pass_neighbor.clone(), 0.30);

    let expanded = expand_constellations(
        &ExpansionInput {
            routing: RoutingResult {
                ordinary_seeds: vec![(seed.clone(), 0.9)],
                pinned_constellations: Vec::new(),
            },
            edges: vec![
                DirectedLineEdge {
                    source: seed.clone(),
                    target: low_neighbor.clone(),
                    line_type: LineType::Contracts,
                },
                DirectedLineEdge {
                    source: seed,
                    target: pass_neighbor.clone(),
                    line_type: LineType::Contracts,
                },
            ],
            neighbor_cosines: cosines,
            cluster_ids: Vec::new(),
            weights: contract_weights,
            constellation_cap: 12,
            max_depth: 2,
        },
        &cfg,
    );
    assert!(!expanded.iter().any(|e| e.id == low_neighbor));
    assert!(expanded.iter().any(|e| e.id == pass_neighbor));
}

#[test]
#[ignore = "sky-red:4d:SS-R08"]
fn sky_red_ss_r08_cluster_ranks_all_neighbors_before_fanout_cutoff() {
    let cfg = default_search_config();
    assert_eq!(cfg.cluster_fanout, 5);
    let hub = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R00".to_owned());
    let mut edges = Vec::new();
    let mut cosines = BTreeMap::new();
    cosines.insert(hub.clone(), 0.95);
    for idx in 1..=40usize {
        let nid = ConstellationId(format!("con_01JDXK3M9Q7Z4V8B2N6C5T{idx:04}"));
        let line_type = if idx > 35 {
            LineType::Contracts
        } else {
            LineType::Link
        };
        edges.push(DirectedLineEdge {
            source: hub.clone(),
            target: nid.clone(),
            line_type,
        });
        cosines.insert(nid, 0.70);
    }

    let expanded = expand_constellations(
        &ExpansionInput {
            routing: RoutingResult {
                ordinary_seeds: vec![(hub.clone(), 0.95)],
                pinned_constellations: Vec::new(),
            },
            edges,
            neighbor_cosines: cosines,
            cluster_ids: vec![hub],
            weights: line_weights_for_stage(None),
            constellation_cap: 12,
            max_depth: 1,
        },
        &cfg,
    );
    let admitted_neighbors: Vec<_> = expanded.iter().filter(|e| e.depth == 1).collect();
    assert_eq!(admitted_neighbors.len(), 5);
    assert!(
        admitted_neighbors.iter().all(|e| e.id.0.ends_with("0036")
            || e.id.0.ends_with("0037")
            || e.id.0.ends_with("0038")
            || e.id.0.ends_with("0039")
            || e.id.0.ends_with("0040")),
        "highest-scoring neighbors must win even when read last"
    );
}

#[test]
#[ignore = "sky-red:4d:SS-R09"]
fn sky_red_ss_r09_fuses_three_lists_with_rrf_and_separates_project_from_feature_scope() {
    let s1 = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R01".to_owned());
    let s2 = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R02".to_owned());
    let fused = fuse_three_lists_rrf(
        std::slice::from_ref(&s1),
        &[s1.clone(), s2.clone()],
        &[s1.clone(), s2.clone()],
        60,
    );
    assert_eq!(fused[0].0, s1);
    assert!((fused[0].1 - (3.0 / 61.0)).abs() < 1e-9);

    // Decision 2-Q6: project scope search runs without feature pinning.
    let cfg = default_search_config();
    let response = execute_scoped_search(
        &sample_context(),
        &SearchRequest {
            queries: vec![SearchQuery::Project {
                query: "how shipping is added".to_owned(),
            }],
        },
        &cfg,
    );
    assert_eq!(response.results.len(), 1);
}

#[test]
#[ignore = "sky-red:4d:SS-R10"]
fn sky_red_ss_r10_applies_absolute_and_relative_cosine_cuts_and_sorts_by_cosine_desc() {
    let cfg = default_search_config();
    let candidates = vec![
        RankedStarCandidate {
            star_id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R01".to_owned()),
            cosine: 0.80,
            rrf_score: 0.04,
        },
        RankedStarCandidate {
            star_id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R02".to_owned()),
            cosine: 0.68,
            rrf_score: 0.05,
        },
        RankedStarCandidate {
            star_id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R03".to_owned()),
            cosine: 0.67,
            rrf_score: 0.06,
        },
    ];
    let cut = apply_similarity_cuts(&candidates, &cfg);
    assert_eq!(cut.selected.len(), 2);
    assert_eq!(cut.below_threshold, 1);
    assert!(!cut.truncated);
    assert!(cut.selected[0].cosine >= cut.selected[1].cosine);
}

#[test]
#[ignore = "sky-red:4d:SS-R12"]
fn sky_red_ss_r12_uses_hnsw_above_50k_and_keeps_v4_v5_and_candidate_lines_disabled() {
    let cfg = default_search_config();
    let (used_hnsw, candidates_examined, candidate_lines_enabled) =
        search_flat_with_ann_fallback(55_000, 55_000, &cfg);
    assert!(used_hnsw);
    assert_eq!(candidates_examined, 256);
    assert!(
        !candidate_lines_enabled,
        "V4/V5 and candidate declared/derived lines stay disabled until Layer 5 benchmark"
    );
}

#[test]
#[ignore = "sky-red:4d:SS-R13"]
fn sky_red_ss_r13_degrades_to_lexical_bm25_with_explicit_warning_when_ollama_unavailable() {
    let cfg = default_search_config();
    let resp = search_degraded_lexical(
        &SearchQuery::Project {
            query: "shipping".to_owned(),
        },
        &sample_context(),
        &cfg,
    );
    assert_eq!(resp.degraded, Some(DegradedReason::EmbeddingsUnavailable));
    assert_eq!(
        resp.warning.as_deref(),
        Some("Semantic search is unavailable. Showing lexical results.")
    );
    assert_eq!(resp.results[0].below_threshold, 0);
    assert!(resp.results[0].stars.iter().all(|s| s.similarity.is_none()));
}

#[test]
#[ignore = "sky-red:4d:SS-R14"]
fn sky_red_ss_r14_deduplicates_stars_across_batch_groups_keeping_first_full_hit() {
    let shared_id = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";
    let groups = vec![
        QueryResultGroup {
            query_index: 0,
            coverage: Some(0.5),
            coverage_by_region: BTreeMap::new(),
            below_threshold: 0,
            truncated: false,
            stars: vec![sample_star_hit(shared_id)],
            shared_star_ids: Vec::new(),
        },
        QueryResultGroup {
            query_index: 1,
            coverage: Some(0.5),
            coverage_by_region: BTreeMap::new(),
            below_threshold: 0,
            truncated: false,
            stars: vec![sample_star_hit(shared_id)],
            shared_star_ids: Vec::new(),
        },
    ];
    let deduped = deduplicate_batch_groups(groups);
    assert_eq!(deduped[0].stars.len(), 1);
    assert_eq!(deduped[0].stars[0].also_found_by, vec![1]);
    assert!(deduped[1].stars.is_empty());
    assert_eq!(
        deduped[1].shared_star_ids,
        vec![StarId(shared_id.to_owned())]
    );
}

#[test]
#[ignore = "sky-red:4d:SS-R16"]
fn sky_red_ss_r16_records_local_search_trace_without_query_body_or_fp() {
    let probe = "TOP_SECRET_QUERY_PROBE_TOKEN";
    let trace = build_search_trace(
        &sample_context(),
        0,
        &SearchQuery::Project {
            query: probe.to_owned(),
        },
        probe,
        Some(DegradedReason::EmbeddingsUnavailable),
    );
    let serialized = serde_json::to_string(&trace).expect("serialize trace");
    assert!(!serialized.contains(probe));
    assert_eq!(trace.strategies, vec!["bm25".to_owned()]);
}

#[test]
#[ignore = "sky-red:4f:SS-R17"]
fn sky_red_ss_r17_builds_free_initial_feature_package_capped_at_12_without_charging_budget() {
    // Covers SS-R17 and Decision 2-Q6 (feature/stage initial package free of query budget).
    let cfg = SearchConfig {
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
        max_concurrent: 4,
        queue_timeout_ms: 2_000,
    };
    let stars: Vec<StarHit> = (0..13)
        .map(|idx| sample_star_hit(&format!("star_01JDXK3M9Q7Z4V8B2N6C5T{idx:04}")))
        .collect();
    let budget = SearchBudget { used: 0, limit: 3 };
    let pkg = build_initial_feature_package(&sample_context(), &stars, &budget, &cfg);
    assert_eq!(pkg.stars.len(), 12);
    assert_eq!(pkg.budget_after.used, 0);
}
