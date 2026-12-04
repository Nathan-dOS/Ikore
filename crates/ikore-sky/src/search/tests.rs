//! Counter-proofs for the full scoped search over a real index (`SS-R05`–`SS-R16`, `ST-R02`, `4-Q40`–`4-Q46`).
//!
//! Every test rebuilds an index from the published fixture, fills its embeddings with the
//! deterministic provider, and searches through the explicit API. None of them could pass if
//! the search returned a constant.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use rusqlite::Connection;

use crate::coordinates::{CoordinateState, LanguageProfile, StarState};
use crate::index::{
    EmbeddingProvider, GenerationIdentity, SkyIndexHandle, open_sky_index, pinned_embedding_model,
    rebuild_index, reconcile_pending_embeddings,
};
use crate::observatory::{ConstellationId, StarKind};
use crate::tools::ToolErrorCode;

use super::*;

// The fixture helper is shared by file with the index tests, as the integration tests do.
#[allow(clippy::duplicate_mod)]
#[path = "../../tests/support/published_observatory.rs"]
pub(crate) mod published_observatory;

pub(crate) const FEATURE_NOTE: &str = "---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0F
title: Shipping rates
region: src/pay
---
## Purpose

Shipping rates combine carrier fees with the order weight.

link:: [[billing/order]]

## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0G · behavior
> Carrier fees are added to the shipping rate.
> coordinates: `src/pay/charge.py` · symbol: `pay.charge.charge_total` · fp: `return amount + fee + 100`

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0H · gotcha
> Weight above the threshold doubles the rate.
";

pub(crate) const REFUND_NOTE: &str = "---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0P
title: Payment refunds
region: src/payment
---
## Purpose

Refunds return the amount minus the processing fee.

## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0J · behavior
> A refund subtracts the processing fee from the amount.
> coordinates: `src/payment/refund.py` · symbol: `payment.refund.refund_amount` · fp: `return amount - fee`
";

pub(crate) const CHARGE_CODE: &str =
    "def charge_total(amount, fee):\n    return amount + fee + 100\n";
pub(crate) const REFUND_CODE: &str = "def refund_amount(amount, fee):\n    return amount - fee\n";

const ORDER_NOTE_ID: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";

struct Project {
    root: tempfile::TempDir,
    handle: SkyIndexHandle,
    generation: GenerationIdentity,
}

impl Project {
    fn source(&self) -> SearchSource {
        self.source_with(&[], &[])
    }

    fn source_with(&self, changed: &[&str], pulses: &[&str]) -> SearchSource {
        SearchSource::load(
            &self.handle,
            &self.generation,
            Some(self.root.path().to_path_buf()),
            changed.iter().map(|path| (*path).to_owned()).collect(),
            pulses.iter().map(|pulse| (*pulse).to_owned()).collect(),
        )
        .expect("load source")
    }

    fn database(&self) -> Connection {
        Connection::open(&self.handle.sqlite_path).expect("open index")
    }
}

fn write_file(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("parent folder")).expect("create folder");
    fs::write(path, content).expect("write file");
}

/// Builds a project index: the published fixture plus the shipping and refund notes.
fn fixture_project(data: &Path, project_id: &str) -> Project {
    let root = tempfile::tempdir().expect("checkout");
    published_observatory::seed_checkout(root.path());
    write_file(root.path(), "src/pay/charge.py", CHARGE_CODE);
    write_file(root.path(), "src/payment/refund.py", REFUND_CODE);
    for (path, note) in [
        ("observatory/pay/shipping.md", FEATURE_NOTE),
        ("observatory/payment/refunds.md", REFUND_NOTE),
    ] {
        write_file(root.path(), path, note);
        published_observatory::seed_records(root.path(), note);
    }
    index_project(data, project_id, root)
}

fn index_project(data: &Path, project_id: &str, root: tempfile::TempDir) -> Project {
    let mut handle = open_sky_index(data, project_id).expect("open index");
    let generation = rebuild_index(&mut handle, root.path(), "main", "head-1").expect("rebuild");
    reconcile_pending_embeddings(
        &handle,
        &generation,
        &pinned_embedding_model(),
        &mut WordTokenCounter,
        &mut HashingEmbeddingProvider::new(),
    )
    .expect("embed the generation");
    Project {
        root,
        handle,
        generation,
    }
}

fn context(project_id: &str) -> HostSearchContext {
    HostSearchContext {
        project_id: project_id.to_owned(),
        branch_ref: "main".to_owned(),
        head_oid: "head-1".to_owned(),
        execution_id: "exec-1".to_owned(),
        active_feature_constellation: None,
        required_context_paths: Vec::new(),
        active_stage_role: None,
        stage_allowed_kinds: None,
    }
}

#[test]
fn small_initial_feature_package_preserves_document_order_and_budget() {
    let feature_id = ConstellationId("con_feature".to_owned());
    let mut context = context("project");
    context.active_feature_constellation = Some(feature_id.clone());
    let stars = ["star_z", "star_a"].map(|id| StarHit {
        id: StarId(id.to_owned()),
        origin: ResultOrigin::project("project"),
        base: StarRevisionBase("base".to_owned()),
        kind: StarKind::Behavior,
        state: StarState::Pending,
        constellation: "observatory/features/feature.md".to_owned(),
        constellation_id: feature_id.clone(),
        heading: "Stars".to_owned(),
        text: "The feature has pending documentation.".to_owned(),
        coordinates: None,
        also: Vec::new(),
        lines: Vec::new(),
        similarity: None,
        also_found_by: Vec::new(),
    });
    let budget = SearchBudget { used: 2, limit: 3 };
    let package =
        build_initial_feature_package(&context, &stars, &budget, &default_search_config());
    assert_eq!(package.constellation_id, feature_id);
    assert_eq!(package.stars, stars);
    assert_eq!(package.budget_after, budget);
}

/// No cosine cuts and no neighbor filter, so a test sees the whole universe.
fn relaxed() -> SearchConfig {
    SearchConfig {
        absolute_cosine_nomic: 0.0,
        relative_cut: 0.0,
        neighbor_min_cosine: -1.0,
        max_stars: 50,
        ..default_search_config()
    }
}

fn project_query(text: &str) -> SearchQuery {
    SearchQuery::Project {
        query: text.to_owned(),
    }
}

fn run_with(
    sources: &[SearchSource],
    context: &HostSearchContext,
    queries: Vec<SearchQuery>,
    config: &SearchConfig,
    ablations: SearchAblations,
    provider: Option<&mut dyn EmbeddingProvider>,
) -> Result<SearchOutcome, crate::tools::ToolErrorEnvelope> {
    let request = SearchRequest { queries };
    let query_vectors = embed_search_queries(&request, provider)?;
    execute_search(&SearchInputs {
        context,
        request: &request,
        config,
        ablations,
        sources,
        query_vectors: &query_vectors,
        budget: SearchBudget { used: 1, limit: 3 },
    })
}

fn run(
    sources: &[SearchSource],
    context: &HostSearchContext,
    queries: Vec<SearchQuery>,
    config: &SearchConfig,
) -> SearchOutcome {
    let mut provider = HashingEmbeddingProvider::new();
    run_with(
        sources,
        context,
        queries,
        config,
        SearchAblations::default(),
        Some(&mut provider),
    )
    .expect("search")
}

/// The last character of each Star ID, which names the fixture Stars (B, C, E, G, H, J).
///
/// A Star an earlier group already delivered counts too: it stays in the group as a shared
/// reference after the batch deduplication.
fn letters(group: &QueryResultGroup) -> BTreeSet<char> {
    group
        .stars
        .iter()
        .map(|star| &star.id)
        .chain(&group.shared_star_ids)
        .filter_map(|id| id.0.chars().last())
        .collect()
}

fn set(letters: &str) -> BTreeSet<char> {
    letters.chars().collect()
}

fn single(project: &Project, queries: Vec<SearchQuery>, config: &SearchConfig) -> SearchOutcome {
    let ctx = context(&project.generation.project_id);
    run(&[project.source()], &ctx, queries, config)
}

#[test]
fn semantic_query_types_select_their_own_universe() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let config = relaxed();
    let mut ctx = context("p1");
    ctx.active_feature_constellation = Some(ConstellationId(ORDER_NOTE_ID.to_owned()));
    ctx.active_stage_role = Some("Test".to_owned());
    ctx.stage_allowed_kinds = Some(vec![StarKind::Test, StarKind::Behavior]);
    let queries = vec![
        project_query("shipping order total"),
        SearchQuery::Feature {
            query: "shipping order total".to_owned(),
        },
        SearchQuery::Stage {
            query: "shipping order total".to_owned(),
        },
        SearchQuery::Kind {
            kinds: vec![StarKind::Test],
            query: "shipping order total".to_owned(),
        },
        SearchQuery::Kind {
            kinds: vec![StarKind::Decision, StarKind::Gotcha],
            query: "shipping order total".to_owned(),
        },
        SearchQuery::Language {
            language: LanguageProfile::Python,
            query: "shipping order total".to_owned(),
        },
        SearchQuery::Language {
            language: LanguageProfile::Rust,
            query: "shipping order total".to_owned(),
        },
        SearchQuery::Language {
            language: LanguageProfile::TypeScript,
            query: "shipping order total".to_owned(),
        },
        SearchQuery::Docs {
            query: "shipping order total".to_owned(),
        },
        SearchQuery::Recent {
            pulsations: 1,
            query: "shipping order total".to_owned(),
        },
    ];
    let source = project.source_with(&[], &["pulse_initial"]);
    let outcome = run(&[source], &ctx, queries, &config);
    let groups = &outcome.response.results;
    assert_eq!(
        letters(&groups[0]),
        set("BCEGHJ"),
        "project: every eligible Star"
    );
    // The feature note, the notes it reaches by Lines, and nothing else (J is unlinked).
    assert_eq!(letters(&groups[1]), set("BCEGH"), "feature");
    assert_eq!(letters(&groups[2]), set("BCGJ"), "stage: kinds filter");
    assert_eq!(letters(&groups[3]), set("C"), "kind test");
    assert_eq!(letters(&groups[4]), set("EH"), "kind union");
    assert_eq!(letters(&groups[5]), set("BCGJ"), "python");
    assert_eq!(letters(&groups[6]), set("C"), "rust");
    assert!(groups[7].stars.is_empty(), "typescript");
    assert_eq!(
        letters(&groups[8]),
        set("EH"),
        "docs: decision notes and Stars without Coordinates"
    );
    assert_eq!(
        letters(&groups[9]),
        set("BCEGHJ"),
        "recent: the supplied pulses"
    );
}

#[test]
fn recent_uses_only_the_pulses_the_host_supplied() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let ctx = context("p1");
    let recent = |query: &str| SearchQuery::Recent {
        pulsations: 1,
        query: query.to_owned(),
    };
    let none = run(
        &[project.source_with(&[], &[])],
        &ctx,
        vec![recent("shipping")],
        &relaxed(),
    );
    assert!(none.response.results[0].stars.is_empty());
    let other = run(
        &[project.source_with(&[], &["pulse_other"])],
        &ctx,
        vec![recent("shipping")],
        &relaxed(),
    );
    assert!(other.response.results[0].stars.is_empty());
}

#[test]
fn exact_selectors_match_resolved_symbols_and_whole_path_components() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let queries = vec![
        SearchQuery::Symbol {
            symbol: "billing.order.Order.total".to_owned(),
        },
        SearchQuery::Symbol {
            symbol: "crate::billing::order::Order::total".to_owned(),
        },
        SearchQuery::Symbol {
            symbol: "crate::billing::Order::total".to_owned(),
        },
        SearchQuery::Symbol {
            symbol: "pay.charge.charge_total".to_owned(),
        },
        SearchQuery::Path {
            path: "src/pay".to_owned(),
        },
        SearchQuery::Path {
            path: "src/payment".to_owned(),
        },
        SearchQuery::Path {
            path: "src/pay/".to_owned(),
        },
        SearchQuery::Path {
            path: "src/billing".to_owned(),
        },
        SearchQuery::Path {
            path: "src/billing/order.rs".to_owned(),
        },
        SearchQuery::Path {
            path: "src/bill".to_owned(),
        },
    ];
    let outcome = single(&project, queries, &relaxed());
    let groups = &outcome.response.results;
    assert_eq!(letters(&groups[0]), set("B"));
    assert_eq!(
        letters(&groups[1]),
        set("C"),
        "the resolved symbol of a relocated Coordinate is found at once"
    );
    assert!(
        groups[2].stars.is_empty(),
        "the stale declared name no longer matches (CO-R12)"
    );
    assert_eq!(letters(&groups[3]), set("G"));
    assert_eq!(
        letters(&groups[4]),
        set("G"),
        "src/pay does not include src/payment"
    );
    assert_eq!(letters(&groups[5]), set("J"));
    assert_eq!(letters(&groups[6]), set("G"), "a trailing slash is ignored");
    assert_eq!(letters(&groups[7]), set("BC"));
    assert_eq!(
        letters(&groups[8]),
        set("C"),
        "a secondary Coordinate matches too"
    );
    assert!(
        groups[9].stars.is_empty(),
        "a path matches whole components only"
    );
    for group in &groups[..10] {
        assert!(group.stars.iter().all(|star| star.similarity.is_none()));
        assert_eq!(group.below_threshold, 0);
    }
    assert_eq!(
        outcome.response.degraded, None,
        "exact selectors never degrade"
    );
    assert_eq!(outcome.response.warning, None);
    let ordered: Vec<_> = groups[7].stars.iter().map(|s| s.id.0.clone()).collect();
    let mut sorted = ordered.clone();
    sorted.sort();
    assert_eq!(ordered, sorted, "exact selectors are ordered by ID");
    for trace in &outcome.traces {
        assert_eq!(trace.strategies, ["exact"]);
    }
}

#[test]
fn feature_and_stage_refuse_the_batch_without_their_context() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let source = [project.source()];
    let attempt = |ctx: &HostSearchContext, query: SearchQuery| {
        let mut provider = HashingEmbeddingProvider::new();
        run_with(
            &source,
            ctx,
            vec![project_query("shipping"), query],
            &relaxed(),
            SearchAblations::default(),
            Some(&mut provider),
        )
    };
    let feature = SearchQuery::Feature {
        query: "shipping".to_owned(),
    };
    let stage = SearchQuery::Stage {
        query: "shipping".to_owned(),
    };
    for (ctx, query) in [
        (context("p1"), feature.clone()),
        (context("p1"), stage),
        // A feature the executor's generation does not hold is unavailable too.
        (
            HostSearchContext {
                active_feature_constellation: Some(ConstellationId("con_missing".to_owned())),
                ..context("p1")
            },
            feature,
        ),
    ] {
        let error = attempt(&ctx, query).expect_err("context is required");
        assert_eq!(error.error.code, ToolErrorCode::ContextUnavailable);
        assert_eq!(
            error.error.message,
            "Required search context is unavailable."
        );
    }
}

/// Reads the stored embedding text of every live Star, to recompute the cosines independently.
fn star_texts(project: &Project) -> Vec<(String, String)> {
    let database = project.database();
    let mut statement = database
        .prepare(
            "SELECT id, embedding_text FROM stars
             WHERE to_generation IS NULL AND state <> 'tombstone' ORDER BY id",
        )
        .expect("prepare");
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

fn expected_cosine(provider: &HashingEmbeddingProvider, query: &str, star_text: &str) -> f64 {
    let q = provider.vector_for(&format!("search_query: {query}"));
    let s = provider.vector_for(&format!("search_document: {star_text}"));
    q.iter()
        .zip(&s)
        .map(|(a, b)| f64::from(*a) * f64::from(*b))
        .sum()
}

#[test]
fn similarity_is_the_real_cosine_and_the_cuts_follow_the_contract() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let provider = HashingEmbeddingProvider::new();
    let query = "Order billing Stars Shipping is added to the item subtotal when calculating an order total";
    let texts = star_texts(&project);
    assert_eq!(texts.len(), 6);
    let cosines: Vec<(String, f64)> = texts
        .iter()
        .map(|(id, text)| (id.clone(), expected_cosine(&provider, query, text)))
        .collect();
    let best = cosines.iter().map(|(_, c)| *c).fold(f64::MIN, f64::max);

    for (relative, absolute) in [(0.85, 0.35), (0.40, 0.0), (0.0, 0.0)] {
        let config = SearchConfig {
            relative_cut: relative,
            absolute_cosine_nomic: absolute,
            max_stars: 50,
            ..default_search_config()
        };
        let outcome = single(&project, vec![project_query(query)], &config);
        let group = &outcome.response.results[0];
        let mut expected: Vec<(String, f64)> = cosines
            .iter()
            .filter(|(_, c)| *c >= absolute && *c >= relative * best)
            .cloned()
            .collect();
        expected.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let delivered: Vec<(String, f64)> = group
            .stars
            .iter()
            .map(|s| (s.id.0.clone(), s.similarity.expect("similarity")))
            .collect();
        assert_eq!(
            delivered.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            expected.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            "survivors and order for relative {relative}"
        );
        for ((_, got), (_, want)) in delivered.iter().zip(&expected) {
            assert!((got - want).abs() < 1e-5, "{got} against {want}");
        }
        assert_eq!(group.below_threshold, 6 - expected.len());
        assert!(!group.truncated);
        if relative == 0.85 {
            assert!(
                !expected.is_empty() && expected.len() < 6,
                "a real cut happened"
            );
        }
    }
}

#[test]
fn the_cap_truncates_and_a_high_floor_counts_every_cut_star() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let capped = SearchConfig {
        max_stars: 2,
        ..relaxed()
    };
    let outcome = single(
        &project,
        vec![project_query("shipping order total")],
        &capped,
    );
    let group = &outcome.response.results[0];
    assert_eq!(group.stars.len(), 2);
    assert!(group.truncated);
    assert_eq!(group.below_threshold, 0);
    assert!(group.stars[0].similarity >= group.stars[1].similarity);
    assert!(outcome.traces[0].truncated);

    let strict = SearchConfig {
        absolute_cosine_nomic: 0.999,
        ..default_search_config()
    };
    let none = single(
        &project,
        vec![project_query("zzz unrelated words")],
        &strict,
    );
    let group = &none.response.results[0];
    assert!(group.stars.is_empty());
    assert_eq!(group.below_threshold, 6);
    assert!(!group.truncated);
    assert_eq!(group.coverage, None);
    assert!(group.coverage_by_region.is_empty());
}

#[test]
fn a_changed_file_is_resolved_again_before_the_exact_symbol_filter() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let ctx = context("p1");
    let order = project.root.path().join("src/billing/order.py");
    let original = fs::read_to_string(&order).expect("read code");
    // Rename the method: the fingerprint still exists, inside the renamed symbol (CO-R12).
    fs::write(
        &order,
        original.replace("def total(self):", "def amount(self):"),
    )
    .expect("edit");
    let symbol = |name: &str| SearchQuery::Symbol {
        symbol: name.to_owned(),
    };
    let queries = vec![
        symbol("billing.order.Order.amount"),
        symbol("billing.order.Order.total"),
        project_query("shipping total"),
    ];
    let fresh = run(
        &[project.source_with(&["src/billing/order.py"], &[])],
        &ctx,
        queries.clone(),
        &relaxed(),
    );
    assert_eq!(
        letters(&fresh.response.results[0]),
        set("B"),
        "new name, first query"
    );
    assert!(
        fresh.response.results[1].stars.is_empty(),
        "old name is gone"
    );
    let hit = fresh.response.results[0]
        .stars
        .iter()
        .find(|s| s.id.0.ends_with('B'))
        .expect("star B");
    let coordinate = hit.coordinates.as_ref().expect("coordinate");
    assert_eq!(
        coordinate.symbol.as_deref(),
        Some("billing.order.Order.amount")
    );
    assert_eq!(coordinate.state, CoordinateState::Verified);

    let stale = run(&[project.source()], &ctx, queries, &relaxed());
    assert_eq!(
        letters(&stale.response.results[1]),
        set("B"),
        "without the changed-file list the stored generation answers"
    );
    assert!(stale.response.results[0].stars.is_empty());
}

#[test]
fn a_lost_fingerprint_marks_the_star_stale_without_a_line() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let ctx = context("p1");
    let order = project.root.path().join("src/billing/order.py");
    let original = fs::read_to_string(&order).expect("read code");
    fs::write(
        &order,
        original.replace("return subtotal + shipping", "return subtotal"),
    )
    .expect("edit");
    let outcome = run(
        &[project.source_with(&["src/billing/order.py"], &[])],
        &ctx,
        vec![SearchQuery::Path {
            path: "src/billing/order.py".to_owned(),
        }],
        &relaxed(),
    );
    let hit = outcome.response.results[0]
        .stars
        .iter()
        .find(|s| s.id.0.ends_with('B'))
        .expect("star B stays eligible while stale");
    assert_eq!(hit.state, StarState::Stale);
    let coordinate = hit.coordinates.as_ref().expect("coordinate");
    assert_eq!(coordinate.state, CoordinateState::Stale);
    assert_eq!(coordinate.line, None);
}

#[test]
fn a_batch_deduplicates_stars_and_reports_the_coverage_computed_by_hand() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let queries = vec![
        project_query("shipping order total"),
        SearchQuery::Path {
            path: "src/billing".to_owned(),
        },
    ];
    let outcome = single(&project, queries, &relaxed());
    let groups = &outcome.response.results;
    assert_eq!(letters(&groups[0]), set("BCEGHJ"));
    assert!(
        groups[1].stars.is_empty(),
        "the path hits already came in group 0"
    );
    let shared: BTreeSet<char> = groups[1]
        .shared_star_ids
        .iter()
        .filter_map(|id| id.0.chars().last())
        .collect();
    assert_eq!(shared, set("BC"));
    for star in &groups[0].stars {
        let expected = if matches!(star.id.0.chars().last(), Some('B' | 'C')) {
            vec![1]
        } else {
            Vec::new()
        };
        assert_eq!(star.also_found_by, expected);
    }

    // Coverage by hand: public lines of the delivered Regions, and the lines of those
    // definitions that a verified Star documents through a verified Coordinate.
    let database = project.database();
    let by_hand = |regions: &[&str]| -> Option<f64> {
        let (mut total, mut documented) = (0_i64, 0_i64);
        for region in regions {
            let (all, covered): (i64, i64) = database
                .query_row(
                    "SELECT COALESCE(SUM(p.end_line - p.start_line + 1), 0),
                            COALESCE(SUM(CASE WHEN EXISTS (
                                SELECT 1 FROM star_coordinates c JOIN stars s ON s.row_id = c.star_row_id
                                WHERE s.state = 'verified' AND s.to_generation IS NULL
                                  AND c.state = 'verified' AND c.to_generation IS NULL
                                  AND c.path = p.path AND c.resolved_symbol = p.locator)
                              THEN p.end_line - p.start_line + 1 ELSE 0 END), 0)
                     FROM sky_public_symbols p WHERE p.to_generation IS NULL AND p.region = ?1",
                    [region],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .expect("coverage by hand");
            total += all;
            documented += covered;
        }
        (total > 0).then(|| documented as f64 / total as f64)
    };
    let billing = by_hand(&["src/billing"]).expect("billing symbols exist");
    assert!(
        billing > 0.0 && billing < 1.0,
        "partly documented: {billing}"
    );
    let regions = ["src/billing", "src/pay", "src/payment"];
    assert_eq!(
        groups[0]
            .coverage_by_region
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        regions
    );
    assert!((groups[0].coverage_by_region["src/billing"] - billing).abs() < 1e-12);
    assert!(
        (groups[0].coverage.expect("coverage") - by_hand(&regions).expect("all")).abs() < 1e-12
    );
    // The second group delivers only shared references and still reports its own coverage.
    assert!((groups[1].coverage.expect("coverage") - billing).abs() < 1e-12);
    assert_eq!(
        groups[1]
            .coverage_by_region
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["src/billing"]
    );
}

#[test]
fn projections_carry_origin_lines_and_coordinates_but_never_a_fingerprint() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let outcome = single(
        &project,
        vec![project_query("shipping order total")],
        &relaxed(),
    );
    let stars = &outcome.response.results[0].stars;
    let star_c = stars
        .iter()
        .find(|s| s.id.0.ends_with('C'))
        .expect("star C");
    assert_eq!(star_c.origin, ResultOrigin::project("p1"));
    assert_eq!(star_c.constellation, "observatory/billing/order.md");
    assert_eq!(star_c.constellation_id.0, ORDER_NOTE_ID);
    assert_eq!(star_c.kind, StarKind::Test);
    assert_eq!(star_c.base.0.len(), 64);
    let primary = star_c.coordinates.as_ref().expect("primary");
    assert_eq!(primary.path, "src/billing/order.py");
    assert_eq!(star_c.also.len(), 1);
    assert_eq!(star_c.also[0].path, "src/billing/order.rs");
    assert_eq!(
        star_c.also[0].symbol.as_deref(),
        Some("crate::billing::order::Order::total"),
        "the resolved symbol is delivered"
    );
    assert_eq!(star_c.lines.len(), 1);
    assert_eq!(
        star_c.lines[0].line_type,
        crate::observatory::LineType::TestedBy
    );
    let star_e = stars
        .iter()
        .find(|s| s.id.0.ends_with('E'))
        .expect("star E");
    assert!(star_e.coordinates.is_none() && star_e.also.is_empty());
    let json = serde_json::to_string(&outcome.response).expect("json");
    for fingerprint in ["return subtotal + shipping", "assert order.total() == 125"] {
        assert!(
            !json.contains(fingerprint),
            "{fingerprint} must not leave the host"
        );
    }
    assert!(json.contains("\"origin\":{\"kind\":\"project\",\"id\":\"p1\"}"));
}

#[test]
fn missing_providers_digests_and_vectors_degrade_to_lexical_results() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let ctx = context("p1");
    let sources = [project.source()];
    let config = relaxed();
    let lexical = || vec![project_query("shipping")];
    let degrade = |outcome: &SearchOutcome| {
        assert_eq!(
            outcome.response.degraded,
            Some(DegradedReason::EmbeddingsUnavailable)
        );
        assert_eq!(
            outcome.response.warning.as_deref(),
            Some("Semantic search is unavailable. Showing lexical results.")
        );
        let group = &outcome.response.results[0];
        assert!(!group.stars.is_empty(), "BM25 still finds `shipping`");
        assert_eq!(group.below_threshold, 0);
        assert!(group.stars.iter().all(|s| s.similarity.is_none()));
        assert_eq!(outcome.traces[0].strategies, ["bm25"]);
        assert_eq!(
            outcome.traces[0].degraded,
            Some(DegradedReason::EmbeddingsUnavailable)
        );
    };
    // No provider at all.
    let missing = run_with(
        &sources,
        &ctx,
        lexical(),
        &config,
        SearchAblations::default(),
        None,
    )
    .expect("search");
    degrade(&missing);
    let expected: BTreeSet<char> = letters(&missing.response.results[0]);
    assert!(expected.contains(&'B') && !expected.contains(&'J'));
    // A provider whose model digest differs from the pinned manifest.
    let mut changed = HashingEmbeddingProvider::with_digest("0".repeat(64));
    let digest = run_with(
        &sources,
        &ctx,
        lexical(),
        &config,
        SearchAblations::default(),
        Some(&mut changed),
    )
    .expect("search");
    degrade(&digest);
    // A vector with NaN, and one with the wrong dimension.
    for bad in [vec![f32::NAN; 768], vec![0.5_f32; 12], vec![0.0_f32; 768]] {
        let request = SearchRequest { queries: lexical() };
        let outcome = execute_search(&SearchInputs {
            context: &ctx,
            request: &request,
            config: &config,
            ablations: SearchAblations::default(),
            sources: &sources,
            query_vectors: &QueryEmbeddings::new(vec![QueryVector::Ready(bad)]),
            budget: SearchBudget { used: 1, limit: 3 },
        })
        .expect("search");
        degrade(&outcome);
    }
    // No hits at all: an empty group with the same warning.
    let silent = run_with(
        &sources,
        &ctx,
        vec![project_query("zzzzqqqq")],
        &config,
        SearchAblations::default(),
        None,
    )
    .expect("search");
    assert!(silent.response.results[0].stars.is_empty());
    assert_eq!(
        silent.response.degraded,
        Some(DegradedReason::EmbeddingsUnavailable)
    );
    // A batch of exact selectors does not degrade even with no provider.
    let exact = run_with(
        &sources,
        &ctx,
        vec![SearchQuery::Path {
            path: "src".to_owned(),
        }],
        &config,
        SearchAblations::default(),
        None,
    )
    .expect("search");
    assert_eq!(exact.response.degraded, None);
    assert_eq!(exact.response.warning, None);
    assert!(!exact.response.results[0].stars.is_empty());
}

#[test]
fn a_star_without_a_vector_degrades_only_the_queries_whose_universe_holds_it() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let database = project.database();
    let removed = database
        .execute("DELETE FROM star_embeddings WHERE id LIKE '%R0B'", [])
        .expect("remove the vector of Star B");
    assert_eq!(removed, 1);
    let outcome = single(
        &project,
        vec![
            SearchQuery::Kind {
                kinds: vec![StarKind::Test],
                query: "shipping total".to_owned(),
            },
            project_query("shipping total"),
        ],
        &relaxed(),
    );
    assert_eq!(
        outcome.traces[0].degraded, None,
        "Star B is outside the `test` universe"
    );
    assert_eq!(
        outcome.traces[1].degraded,
        Some(DegradedReason::EmbeddingsUnavailable)
    );
    assert!(outcome.response.results[0].stars[0].similarity.is_some());
    assert!(
        outcome.response.results[1]
            .stars
            .iter()
            .all(|s| s.similarity.is_none())
    );
    assert_eq!(
        outcome.response.degraded,
        Some(DegradedReason::EmbeddingsUnavailable)
    );
}

#[test]
fn an_index_that_predates_the_symbol_table_or_the_base_asks_for_a_rebuild() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let ctx = context("p1");
    let attempt = |project: &Project| {
        let source = project.source();
        let outcome = run_with(
            &[source],
            &ctx,
            vec![project_query("shipping")],
            &relaxed(),
            SearchAblations::default(),
            None,
        );
        outcome.expect_err("rebuild required").error
    };
    let database = project.database();
    database
        .execute("UPDATE stars SET base = NULL", [])
        .expect("simulate rows written before the base column");
    let error = attempt(&project);
    assert_eq!(error.code, ToolErrorCode::IndexUnavailable);
    assert_eq!(error.message, "The Sky index is not ready.");
    assert!(project.source().snapshot().needs_rebuild());

    let other = fixture_project(data.path(), "p2");
    other
        .database()
        .execute("DELETE FROM sky_public_symbols", [])
        .expect("simulate an index without symbol rows");
    assert_eq!(attempt(&other).code, ToolErrorCode::IndexUnavailable);
}

#[test]
fn hnsw_serves_the_flat_list_only_for_the_whole_population() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let exact = single(
        &project,
        vec![project_query("shipping order total")],
        &relaxed(),
    );
    assert_eq!(exact.traces[0].strategies, ["routed", "flat", "bm25"]);
    assert!(!exact.traces[0].parameters.scale[0].use_hnsw);

    let approximate_config = SearchConfig {
        flat_exact_max_stars: 1,
        ..relaxed()
    };
    let queries = vec![
        project_query("shipping order total"),
        SearchQuery::Kind {
            kinds: vec![StarKind::Test],
            query: "shipping order total".to_owned(),
        },
    ];
    let approximate = single(&project, queries, &approximate_config);
    assert_eq!(approximate.traces[0].strategies, ["routed", "hnsw", "bm25"]);
    assert!(approximate.traces[0].parameters.scale[0].use_hnsw);
    assert_eq!(
        approximate.traces[1].strategies,
        ["routed", "flat", "bm25"],
        "a filtered subset uses the exact search"
    );
    // Six Stars are fewer than the candidate limit, so the index examines all of them and the
    // result equals the exact one.
    assert_eq!(
        letters(&approximate.response.results[0]),
        letters(&exact.response.results[0])
    );
    let order = |outcome: &SearchOutcome| -> Vec<String> {
        outcome.response.results[0]
            .stars
            .iter()
            .map(|s| s.id.0.clone())
            .collect()
    };
    assert_eq!(order(&approximate), order(&exact));
}

#[test]
fn the_trace_records_counts_parameters_and_sources_without_the_query() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let probe = "ZEBRA_PROBE_TOKEN shipping";
    let outcome = single(
        &project,
        vec![project_query(probe)],
        &default_search_config(),
    );
    let trace = &outcome.traces[0];
    assert_eq!(trace.execution_id, "exec-1");
    assert_eq!(trace.project_id, "p1");
    assert_eq!(trace.branch_ref, "main");
    assert_eq!(trace.generation_seq, Some(project.generation.seq));
    assert_eq!(trace.model_digest, pinned_embedding_model().manifest_sha256);
    assert_eq!(trace.sources, [ResultOrigin::project("p1")]);
    assert_eq!(trace.query_type, SearchQueryType::Project);
    assert_eq!(trace.seeds_count, 3);
    assert!(trace.expanded_count >= trace.seeds_count);
    assert_eq!(trace.before_cuts, 6);
    let group = &outcome.response.results[0];
    assert_eq!(trace.after_cuts, group.stars.len());
    assert_eq!(group.below_threshold, trace.before_cuts - trace.after_cuts);
    assert_eq!(trace.metrics.flat_list, 6);
    assert!(trace.metrics.lexical_list >= 1 && trace.metrics.routed_list >= 1);
    assert_eq!(trace.parameters.scale.len(), 1);
    assert_eq!(trace.parameters.scale[0].constellation_cap, 12);
    assert_eq!(trace.parameters.scale[0].expansion_depth, 2);
    assert_eq!(trace.parameters.max_stars, 12);
    let json = serde_json::to_string(trace).expect("json");
    assert!(!json.contains("ZEBRA_PROBE_TOKEN"));
    assert!(!json.contains("return subtotal"));
    assert!(serde_json::from_str::<SearchTraceRecord>(&json).is_ok());
}

#[test]
fn an_oversized_query_is_refused_and_never_truncated() {
    let request = SearchRequest {
        queries: vec![project_query(&"word ".repeat(2_000))],
    };
    let mut provider = HashingEmbeddingProvider::new();
    let error = embed_search_queries(&request, Some(&mut provider)).expect_err("too long");
    assert_eq!(error.error.code, ToolErrorCode::InvalidQuery);
    assert_eq!(error.error.message, "Invalid search query.");
    let empty = SearchRequest {
        queries: vec![project_query("   ")],
    };
    assert!(embed_search_queries(&empty, Some(&mut provider)).is_err());
}

#[test]
fn query_embeddings_are_normalized_cached_per_batch_and_skip_exact_selectors() {
    let request = SearchRequest {
        queries: vec![
            project_query("shipping total"),
            SearchQuery::Path {
                path: "src".to_owned(),
            },
            project_query("shipping total"),
        ],
    };
    let mut provider = HashingEmbeddingProvider::new();
    let vectors = embed_search_queries(&request, Some(&mut provider)).expect("embed");
    let QueryVector::Ready(first) = &vectors.vectors()[0] else {
        panic!("a semantic query gets a vector");
    };
    assert_eq!(first.len(), 768);
    let norm: f64 = first
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>()
        .sqrt();
    assert!((norm - 1.0).abs() < 1e-5);
    assert_eq!(vectors.vectors()[1], QueryVector::NotNeeded);
    assert_eq!(vectors.vectors()[0], vectors.vectors()[2]);
    let unavailable = embed_search_queries(&request, None).expect("no provider");
    assert_eq!(unavailable.vectors()[0], QueryVector::Unavailable);
    assert_eq!(unavailable.vectors()[1], QueryVector::NotNeeded);
    let mut wrong_model = HashingEmbeddingProvider::with_digest("1".repeat(64));
    let rejected = embed_search_queries(&request, Some(&mut wrong_model)).expect("digest");
    assert_eq!(rejected.vectors()[0], QueryVector::Unavailable);
}

#[test]
fn a_star_that_cannot_be_resolved_safely_leaves_before_the_cap_and_the_next_one_takes_its_place() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let ctx = context("p1");
    let query = "Order billing Stars Shipping is added to the item subtotal when calculating an order total";
    let capped = SearchConfig {
        max_stars: 2,
        ..relaxed()
    };
    // A Coordinate path that no longer passes validation: resolving it is an error, not a
    // stale state, so the Star cannot be served safely.
    project
        .database()
        .execute(
            "UPDATE star_coordinates SET path = '../outside.py' WHERE star_id LIKE '%R0B'",
            [],
        )
        .expect("tamper with one Coordinate");
    let before = run(
        &[project.source()],
        &ctx,
        vec![project_query(query)],
        &capped,
    );
    assert!(letters(&before.response.results[0]).contains(&'B'));
    let after = run(
        &[project.source_with(&["../outside.py"], &[])],
        &ctx,
        vec![project_query(query)],
        &capped,
    );
    let group = &after.response.results[0];
    assert_eq!(
        group.stars.len(),
        2,
        "the vacancy was filled by the next eligible Star"
    );
    assert!(!letters(group).contains(&'B'), "Star B left before the cap");
}

/// A fork of the fixture: the same IDs, with a Star text that only partly matches the probe.
fn forked_project(data: &Path, project_id: &str) -> Project {
    let root = tempfile::tempdir().expect("checkout");
    published_observatory::seed_checkout(root.path());
    let note = root.path().join("observatory/billing/order.md");
    let text = fs::read_to_string(&note).expect("read note");
    let edited = text.replace(
        "Shipping is added to the item subtotal when calculating an order total.",
        "Shipping is added to the item.",
    );
    assert_ne!(text, edited);
    fs::write(&note, &edited).expect("edit note");
    published_observatory::seed_records(root.path(), &edited);
    index_project(data, project_id, root)
}

const PROBE: &str =
    "Order billing Stars Shipping is added to the item subtotal when calculating an order total";

fn origins(group: &QueryResultGroup) -> BTreeSet<(String, char)> {
    group
        .stars
        .iter()
        .filter_map(|star| Some((star.origin.id.clone(), star.id.0.chars().last()?)))
        .collect()
}

#[test]
fn the_cuts_of_two_sources_use_the_best_cosine_of_both() {
    let data = tempfile::tempdir().expect("data");
    let first = fixture_project(data.path(), "p1");
    let fork = forked_project(data.path(), "p2");
    let provider = HashingEmbeddingProvider::new();
    let fork_b = star_texts(&fork)
        .into_iter()
        .find(|(id, _)| id.ends_with('B'))
        .map(|(_, text)| expected_cosine(&provider, PROBE, &text))
        .expect("fork star B");
    assert!(
        (0.35..0.85).contains(&fork_b),
        "premise: the fork Star passes the floor but not 0.85 of a perfect match ({fork_b})"
    );
    let config = default_search_config();
    let alone = run(
        &[fork.source()],
        &context("p2"),
        vec![project_query(PROBE)],
        &config,
    );
    assert_eq!(
        origins(&alone.response.results[0]),
        BTreeSet::from([("p2".to_owned(), 'B')]),
        "by itself the fork keeps its best Star"
    );
    let both = run(
        &[first.source(), fork.source()],
        &context("p1"),
        vec![project_query(PROBE)],
        &config,
    );
    let kept = origins(&both.response.results[0]);
    assert!(kept.contains(&("p1".to_owned(), 'B')));
    assert!(
        !kept.iter().any(|(origin, _)| origin == "p2"),
        "the relative cut follows the global best: {kept:?}"
    );
    assert_eq!(both.traces[0].sources.len(), 2);
}

#[test]
fn hits_carry_their_origin_and_regions_are_prefixed_with_the_project_when_there_are_two_sources() {
    let data = tempfile::tempdir().expect("data");
    let first = fixture_project(data.path(), "p1");
    let fork = forked_project(data.path(), "p2");
    let outcome = run(
        &[fork.source(), first.source()],
        &context("p1"),
        vec![
            project_query("shipping order total"),
            SearchQuery::Path {
                path: "src/billing".to_owned(),
            },
        ],
        &relaxed(),
    );
    let group = &outcome.response.results[0];
    let delivered = origins(group);
    assert_eq!(
        delivered
            .iter()
            .filter(|(origin, _)| origin == "p1")
            .count(),
        6
    );
    assert_eq!(
        delivered
            .iter()
            .filter(|(origin, _)| origin == "p2")
            .count(),
        3
    );
    let keys: Vec<&str> = group
        .coverage_by_region
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "p1:src/billing",
            "p1:src/pay",
            "p1:src/payment",
            "p2:src/billing"
        ]
    );
    // The same Star ID in two origins is two hits. An ID held by two origins is never
    // referenced by ID: every group delivers both Stars in full (`4-Q51`).
    for star in group
        .stars
        .iter()
        .filter(|s| matches!(s.id.0.chars().last(), Some('B' | 'C')))
    {
        assert!(
            star.also_found_by.is_empty(),
            "{} of {}",
            star.id.0,
            star.origin.id
        );
    }
    let later = origins(&outcome.response.results[1]);
    assert_eq!(later.len(), 4, "{later:?}");
    assert!(outcome.response.results[1].shared_star_ids.is_empty());
}

#[test]
fn fixations_belong_to_the_executor_and_a_feature_query_reads_only_its_source() {
    let data = tempfile::tempdir().expect("data");
    let first = fixture_project(data.path(), "p1");
    let second = fixture_project(data.path(), "p2");
    let mut ctx = context("p1");
    ctx.active_feature_constellation = Some(ConstellationId(ORDER_NOTE_ID.to_owned()));
    ctx.active_stage_role = Some("Test".to_owned());
    let sources = [second.source(), first.source()];
    let config = relaxed();
    let outcome = run(
        &sources,
        &ctx,
        vec![
            project_query("shipping"),
            SearchQuery::Stage {
                query: "shipping".to_owned(),
            },
            SearchQuery::Feature {
                query: "shipping".to_owned(),
            },
        ],
        &config,
    );
    // Four notes per source. Project: 3 + 3 seeds. Stage: the executor pins its feature and
    // routes 3 others, the other source routes 3 plain seeds. No pin leaks into it.
    assert_eq!(outcome.traces[0].seeds_count, 6);
    assert_eq!(outcome.traces[1].seeds_count, 7);
    assert_eq!(
        outcome.traces[2].sources,
        [ResultOrigin::project("p1")],
        "a feature query reads the executor only"
    );
    assert!(
        origins(&outcome.response.results[2])
            .iter()
            .all(|(origin, _)| origin == "p1")
    );
}

#[test]
fn the_lexical_lists_of_every_source_join_the_fusion() {
    let data = tempfile::tempdir().expect("data");
    let first = fixture_project(data.path(), "p1");
    let fork = forked_project(data.path(), "p2");
    let mut expected = 0;
    for project in [&first, &fork] {
        expected +=
            crate::index::fts5_search_stars(&project.handle, &project.generation, "shipping", None)
                .expect("lexical hits")
                .len();
    }
    let outcome = run(
        &[first.source(), fork.source()],
        &context("p1"),
        vec![project_query("shipping")],
        &relaxed(),
    );
    assert_eq!(outcome.traces[0].metrics.lexical_list, expected);
    assert!(expected >= 4);
}

// ---------------------------------------------------------------------------------------------
// Ablations over a small graph with controlled Constellation vectors
// ---------------------------------------------------------------------------------------------

const GRAPH_HUB: &str = "---
type: hub
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R1A
title: Graph hub
---
## Purpose

The hub of the ablation graph.

contracts:: [[graph/y]]
tested-by:: [[graph/z]]

## Map

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T2R1A · gotcha
> The hub star keeps the map together.
";

fn graph_note(letter: char, title: &str, extra_line: &str) -> String {
    format!(
        "---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R1{letter}
title: {title}
---
## Purpose

A note of the ablation graph.
{extra_line}
## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T2R1{letter} · gotcha
> The {title} star holds one fact.
"
    )
}

/// R (hub) contracts Y and is tested by Z. W links back to R. X only shares title words.
fn graph_project(data: &Path) -> Project {
    graph_project_named(data, "graph")
}

fn graph_project_named(data: &Path, project_id: &str) -> Project {
    let root = tempfile::tempdir().expect("checkout");
    write_file(root.path(), "observatory/sky.toml", "format_version = 1\n");
    let notes = [
        ("observatory/graph/r.md", GRAPH_HUB.to_owned()),
        (
            "observatory/graph/y.md",
            graph_note('B', "Contract target", ""),
        ),
        ("observatory/graph/z.md", graph_note('C', "Test target", "")),
        (
            "observatory/graph/w.md",
            graph_note('D', "Backlink source", "\nlink:: [[graph/r]]\n"),
        ),
        ("observatory/graph/x.md", graph_note('E', "Zebra alpha", "")),
    ];
    for (path, note) in &notes {
        write_file(root.path(), path, note);
        published_observatory::seed_records(root.path(), note);
    }
    index_project(data, project_id, root)
}

/// A unit vector whose cosine with the unit vector of `query` is `cosine`.
fn vector_with_cosine(query: &str, cosine: f64) -> Vec<u8> {
    let provider = HashingEmbeddingProvider::new();
    let q: Vec<f64> = provider
        .vector_for(&format!("search_query: {query}"))
        .iter()
        .map(|v| f64::from(*v))
        .collect();
    let basis: Vec<f64> = provider
        .vector_for("search_document: orthogonal basis words")
        .iter()
        .map(|v| f64::from(*v))
        .collect();
    let along: f64 = basis.iter().zip(&q).map(|(a, b)| a * b).sum();
    let mut ortho: Vec<f64> = basis.iter().zip(&q).map(|(a, b)| a - along * b).collect();
    let norm = ortho.iter().map(|v| v * v).sum::<f64>().sqrt();
    ortho.iter_mut().for_each(|v| *v /= norm);
    let side = (1.0 - cosine * cosine).sqrt();
    q.iter()
        .zip(&ortho)
        .flat_map(|(a, b)| ((cosine * a + side * b) as f32).to_le_bytes())
        .collect()
}

/// Replaces the Constellation vectors so each has the requested cosine with `query`.
fn force_cosines(project: &Project, query: &str, cosines: &[(char, f64)]) {
    let database = project.database();
    for (letter, cosine) in cosines {
        let id = format!("con_01JDXK3M9Q7Z4V8B2N6C5T1R1{letter}");
        let changed = database
            .execute(
                "UPDATE constellation_embeddings SET vector = ?1 WHERE id = ?2",
                rusqlite::params![vector_with_cosine(query, *cosine), id],
            )
            .expect("replace vector");
        assert_eq!(changed, 1, "{id}");
    }
}

/// Replaces Star vectors so each Star (by the suffix of its ID) has the requested cosine with `query`.
fn force_star_cosines(project: &Project, query: &str, cosines: &[(&str, f64)]) {
    let database = project.database();
    for (suffix, cosine) in cosines {
        let changed = database
            .execute(
                "UPDATE star_embeddings SET vector = ?1 WHERE id LIKE ?2",
                rusqlite::params![vector_with_cosine(query, *cosine), format!("%{suffix}")],
            )
            .expect("replace vector");
        assert_eq!(changed, 1, "star {suffix}");
    }
}

fn routed_only() -> SearchAblations {
    SearchAblations {
        flat_list: false,
        lexical_list: false,
        ..SearchAblations::default()
    }
}

fn graph_letters(
    project: &Project,
    ctx: &HostSearchContext,
    query: SearchQuery,
    config: &SearchConfig,
    ablations: SearchAblations,
) -> (BTreeSet<char>, SearchOutcome) {
    let mut provider = HashingEmbeddingProvider::new();
    let outcome = run_with(
        &[project.source()],
        ctx,
        vec![query],
        config,
        ablations,
        Some(&mut provider),
    )
    .expect("search");
    let group = &outcome.response.results[0];
    let ids = group
        .stars
        .iter()
        .filter_map(|star| {
            let id = star.id.0.as_str();
            // star_…T2R1<letter>: the note letter after `R1`.
            id.rsplit_once("R1")
                .and_then(|(_, rest)| rest.chars().next())
        })
        .collect();
    (ids, outcome)
}

#[test]
fn the_title_boost_switch_changes_which_note_seeds_the_search() {
    let data = tempfile::tempdir().expect("data");
    let project = graph_project(data.path());
    let query = "zebra alpha";
    force_cosines(
        &project,
        query,
        &[('A', 0.90), ('B', 0.2), ('C', 0.2), ('D', 0.2), ('E', 0.87)],
    );
    let config = SearchConfig {
        seeds: 1,
        ..relaxed()
    };
    let ctx = context("graph");
    let off_lines = SearchAblations {
        line_expansion: false,
        ..routed_only()
    };
    let boosted = graph_letters(&project, &ctx, project_query(query), &config, off_lines);
    assert_eq!(
        boosted.0,
        set("E"),
        "Zebra alpha wins with the title boost (0.87 + 0.05)"
    );
    let plain = graph_letters(
        &project,
        &ctx,
        project_query(query),
        &config,
        SearchAblations {
            title_boost: false,
            ..off_lines
        },
    );
    assert_eq!(
        plain.0,
        set("A"),
        "without it the hub wins by cosine (0.90)"
    );
    assert_eq!(boosted.1.traces[0].strategies, ["routed"]);
    assert!(!plain.1.traces[0].parameters.ablations.title_boost);
}

#[test]
fn line_expansion_and_backlink_switches_change_the_reached_notes() {
    let data = tempfile::tempdir().expect("data");
    let project = graph_project(data.path());
    let query = "unrelated phrase";
    force_cosines(
        &project,
        query,
        &[('A', 0.90), ('B', 0.5), ('C', 0.5), ('D', 0.5), ('E', 0.4)],
    );
    let config = SearchConfig {
        seeds: 1,
        ..relaxed()
    };
    let ctx = context("graph");
    let reached =
        |ablations| graph_letters(&project, &ctx, project_query(query), &config, ablations).0;
    assert_eq!(
        reached(routed_only()),
        set("ABCD"),
        "R, its two targets, and the backlink"
    );
    assert_eq!(
        reached(SearchAblations {
            backlinks: false,
            ..routed_only()
        }),
        set("ABC")
    );
    assert_eq!(
        reached(SearchAblations {
            line_expansion: false,
            ..routed_only()
        }),
        set("A")
    );
}

#[test]
fn the_stage_weights_switch_changes_which_neighbor_a_cluster_keeps() {
    let data = tempfile::tempdir().expect("data");
    let project = graph_project(data.path());
    let query = "unrelated phrase";
    force_cosines(
        &project,
        query,
        &[('A', 0.90), ('B', 0.5), ('C', 0.5), ('D', 0.5), ('E', 0.4)],
    );
    // The hub is a Cluster, and a fanout of one keeps only its best neighbor.
    let config = SearchConfig {
        seeds: 1,
        cluster_fanout: 1,
        ..relaxed()
    };
    let mut ctx = context("graph");
    ctx.active_stage_role = Some("Test".to_owned());
    let stage = || SearchQuery::Stage {
        query: query.to_owned(),
    };
    let with_role = graph_letters(&project, &ctx, stage(), &config, routed_only());
    assert_eq!(
        with_role.0,
        set("AC"),
        "role Test prefers tested-by (1.0 against 0.6)"
    );
    assert_eq!(with_role.1.traces[0].parameters.line_weights.tested_by, 1.0);
    let without = graph_letters(
        &project,
        &ctx,
        stage(),
        &config,
        SearchAblations {
            stage_weights: false,
            ..routed_only()
        },
    );
    assert_eq!(
        without.0,
        set("AB"),
        "default weights prefer contracts (1.0 against 0.9)"
    );
    assert_eq!(without.1.traces[0].parameters.line_weights.contracts, 1.0);
    assert_eq!(without.1.traces[0].parameters.line_weights.tested_by, 0.9);
}

#[test]
fn each_list_switch_removes_its_strategy_and_changes_the_result() {
    let data = tempfile::tempdir().expect("data");
    let project = graph_project(data.path());
    let query = "unrelated phrase hub";
    force_cosines(
        &project,
        query,
        &[('A', 0.90), ('B', 0.5), ('C', 0.5), ('D', 0.5), ('E', 0.4)],
    );
    let config = SearchConfig {
        seeds: 1,
        ..relaxed()
    };
    let ctx = context("graph");
    let run_with_switches =
        |ablations| graph_letters(&project, &ctx, project_query(query), &config, ablations);
    let all = SearchAblations {
        line_expansion: false,
        ..SearchAblations::default()
    };
    let (everything, full) = run_with_switches(all);
    assert_eq!(full.traces[0].strategies, ["routed", "flat", "bm25"]);
    assert_eq!(
        everything,
        set("ABCDE"),
        "the flat list reaches the whole universe"
    );

    let (only_flat_and_lexical, no_routed) = run_with_switches(SearchAblations {
        routed_list: false,
        ..all
    });
    assert_eq!(no_routed.traces[0].strategies, ["flat", "bm25"]);
    assert_eq!(no_routed.traces[0].metrics.routed_list, 0);
    assert_eq!(only_flat_and_lexical, set("ABCDE"));

    let (only_routed_and_lexical, no_flat) = run_with_switches(SearchAblations {
        flat_list: false,
        ..all
    });
    assert_eq!(no_flat.traces[0].strategies, ["routed", "bm25"]);
    assert_eq!(no_flat.traces[0].metrics.flat_list, 0);
    assert_eq!(
        only_routed_and_lexical,
        set("A"),
        "only the seed note and the `hub` word remain"
    );

    let (only_routed_and_flat, no_lexical) = run_with_switches(SearchAblations {
        lexical_list: false,
        ..all
    });
    assert_eq!(no_lexical.traces[0].strategies, ["routed", "flat"]);
    assert_eq!(no_lexical.traces[0].metrics.lexical_list, 0);
    assert_eq!(only_routed_and_flat, set("ABCDE"));
    assert!(full.traces[0].metrics.lexical_list >= 1);
}

// ---------------------------------------------------------------------------------------------
// The relative cut follows the best eligible Star, not only the retrieved ones (SS-R10, 4-Q42)
// ---------------------------------------------------------------------------------------------

/// Star cosines of the graph project: the hub Star (note A) is the one a single seed retrieves.
const GRAPH_STARS: [&str; 5] = ["T2R1A", "T2R1B", "T2R1C", "T2R1D", "T2R1E"];

fn graph_star_cosines(hub: f64, others: f64, zebra: f64) -> Vec<(&'static str, f64)> {
    GRAPH_STARS
        .iter()
        .map(|suffix| {
            let cosine = match *suffix {
                "T2R1A" => hub,
                "T2R1E" => zebra,
                _ => others,
            };
            (*suffix, cosine)
        })
        .collect()
}

/// One seed, no Line expansion: only the hub note is reached, so the routed list holds only the hub Star.
fn single_seed_config() -> SearchConfig {
    SearchConfig {
        seeds: 1,
        neighbor_min_cosine: -1.0,
        ..default_search_config()
    }
}

fn without_flat_list() -> SearchAblations {
    SearchAblations {
        flat_list: false,
        line_expansion: false,
        ..SearchAblations::default()
    }
}

#[test]
fn the_relative_cut_follows_the_best_eligible_star_when_the_flat_list_is_off() {
    let data = tempfile::tempdir().expect("data");
    let project = graph_project(data.path());
    let query = "unrelated phrase";
    force_cosines(
        &project,
        query,
        &[('A', 0.90), ('B', 0.5), ('C', 0.5), ('D', 0.5), ('E', 0.4)],
    );
    // The routed list retrieves the hub Star at 0.75. Star E, in a note no seed reaches, is the
    // best eligible Star at 0.95, so the floor is 0.85 × 0.95 = 0.8075 and 0.75 does not pass.
    force_star_cosines(&project, query, &graph_star_cosines(0.75, 0.2, 0.95));
    let ctx = context("graph");
    let config = single_seed_config();
    let (letters_kept, outcome) = graph_letters(
        &project,
        &ctx,
        project_query(query),
        &config,
        without_flat_list(),
    );
    assert!(
        letters_kept.is_empty(),
        "0.75 is below 0.85 of the best eligible Star (0.95): {letters_kept:?}"
    );
    let group = &outcome.response.results[0];
    assert_eq!(
        group.below_threshold, 1,
        "the one retrieved candidate was cut"
    );
    assert!(!group.truncated);
    assert_eq!(outcome.traces[0].before_cuts, 1);
    assert_eq!(outcome.traces[0].after_cuts, 0);
    assert_eq!(outcome.traces[0].strategies, ["routed", "bm25"]);

    // With the flat list on, Star E is retrieved: it stays, and the hub Star is cut by the same floor.
    let (with_flat, full) = graph_letters(
        &project,
        &ctx,
        project_query(query),
        &config,
        SearchAblations::default(),
    );
    assert_eq!(with_flat, set("E"));
    assert_eq!(full.response.results[0].below_threshold, 4);

    // The floor is inclusive: 0.95 × 0.85 = 0.8075 keeps a retrieved Star right at the line.
    force_star_cosines(&project, query, &graph_star_cosines(0.8075, 0.2, 0.95));
    let (at_the_line, _) = graph_letters(
        &project,
        &ctx,
        project_query(query),
        &config,
        without_flat_list(),
    );
    assert!(
        at_the_line.len() <= 1,
        "only the hub Star can be retrieved: {at_the_line:?}"
    );
}

#[test]
fn the_reference_is_the_best_eligible_star_of_every_participating_source() {
    let data = tempfile::tempdir().expect("data");
    let first = graph_project_named(data.path(), "graph1");
    let second = graph_project_named(data.path(), "graph2");
    let query = "unrelated phrase";
    for project in [&first, &second] {
        force_cosines(
            project,
            query,
            &[('A', 0.90), ('B', 0.5), ('C', 0.5), ('D', 0.5), ('E', 0.4)],
        );
    }
    // First source: its retrieved hub Star is at 0.75 and nothing better exists there.
    force_star_cosines(&first, query, &graph_star_cosines(0.75, 0.2, 0.2));
    // Second source: its retrieved hub Star is at 0.60, and an unreached Star is at 0.95.
    force_star_cosines(&second, query, &graph_star_cosines(0.60, 0.2, 0.95));
    let config = single_seed_config();
    let ctx = context("graph1");
    let mut provider = HashingEmbeddingProvider::new();
    let alone = run_with(
        &[first.source()],
        &ctx,
        vec![project_query(query)],
        &config,
        without_flat_list(),
        Some(&mut provider),
    )
    .expect("search");
    assert_eq!(
        origins(&alone.response.results[0]),
        BTreeSet::from([("graph1".to_owned(), 'A')]),
        "by itself the first source keeps its Star"
    );
    let both = run_with(
        &[first.source(), second.source()],
        &ctx,
        vec![project_query(query)],
        &config,
        without_flat_list(),
        Some(&mut provider),
    )
    .expect("search");
    let group = &both.response.results[0];
    assert!(
        group.stars.is_empty(),
        "0.75 is below 0.85 of the best eligible Star of the other source (0.95): {:?}",
        origins(group)
    );
    assert_eq!(group.below_threshold, 2, "both retrieved Stars were cut");
    assert_eq!(both.traces[0].before_cuts, 2);
}

#[test]
fn the_reference_covers_only_the_filtered_universe() {
    let data = tempfile::tempdir().expect("data");
    let project = fixture_project(data.path(), "p1");
    let query = "shipping order total";
    // The `behavior` Star B is the best of the whole Sky; the `test` Star C is the best `test` Star.
    force_star_cosines(
        &project,
        query,
        &[
            ("T1R0B", 0.95),
            ("T1R0C", 0.75),
            ("T1R0E", 0.2),
            ("T1R0G", 0.2),
            ("T1R0H", 0.2),
            ("T1R0J", 0.2),
        ],
    );
    let config = default_search_config();
    let outcome = single(
        &project,
        vec![
            project_query(query),
            SearchQuery::Kind {
                kinds: vec![StarKind::Test],
                query: query.to_owned(),
            },
        ],
        &config,
    );
    let groups = &outcome.response.results;
    assert_eq!(letters(&groups[0]), set("B"), "project: 0.75 < 0.85 × 0.95");
    assert_eq!(
        letters(&groups[1]),
        set("C"),
        "kind test: the best `test` Star is the reference, not the best of the Sky"
    );
    assert_eq!(groups[1].below_threshold, 0);
}

#[test]
fn equal_cosines_still_present_by_rrf_and_identifier_under_a_reference() {
    let data = tempfile::tempdir().expect("data");
    let project = graph_project(data.path());
    let query = "unrelated phrase";
    force_cosines(
        &project,
        query,
        &[('A', 0.90), ('B', 0.5), ('C', 0.5), ('D', 0.5), ('E', 0.4)],
    );
    force_star_cosines(&project, query, &graph_star_cosines(0.9, 0.9, 0.9));
    let ctx = context("graph");
    let config = SearchConfig {
        max_stars: 3,
        ..single_seed_config()
    };
    let (_, outcome) = graph_letters(
        &project,
        &ctx,
        project_query(query),
        &config,
        SearchAblations::default(),
    );
    let group = &outcome.response.results[0];
    assert_eq!(group.stars.len(), 3);
    assert!(group.truncated);
    let ids: Vec<&str> = group.stars.iter().map(|s| s.id.0.as_str()).collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    assert_eq!(
        group
            .stars
            .iter()
            .map(|s| s.similarity)
            .collect::<Vec<_>>()
            .windows(2)
            .filter(|pair| pair[0] == pair[1])
            .count(),
        2,
        "all three delivered Stars tie on cosine"
    );
    assert_eq!(ids.len(), sorted.len());
}

// ---------------------------------------------------------------------------------------------
// The approximate case: the best eligible Star is not among the HNSW candidates
// ---------------------------------------------------------------------------------------------

const BASE_ULID: &str = "01JDXK3M9Q7Z4V8B2N6C5T";
const MANY_NOTES: usize = 8;
const STARS_PER_NOTE: usize = 5;

/// An index of `MANY_NOTES × STARS_PER_NOTE` Stars with no Coordinates, in Star ID order.
fn many_star_project(data: &Path) -> Project {
    let root = tempfile::tempdir().expect("checkout");
    write_file(root.path(), "observatory/sky.toml", "format_version = 1\n");
    for note in 0..MANY_NOTES {
        let mut text = format!(
            "---\ntype: component\nid: con_{BASE_ULID}C{note:03}\ntitle: Note {note}\n---\n## Purpose\n\nA note of the approximate search.\n\n## Stars\n"
        );
        for star in 0..STARS_PER_NOTE {
            let number = note * STARS_PER_NOTE + star;
            text.push_str(&format!(
                "\n> [!star] star_{BASE_ULID}S{number:03} · gotcha\n> Star number {number} holds one fact.\n"
            ));
        }
        write_file(root.path(), &format!("observatory/many/n{note}.md"), &text);
        published_observatory::seed_records(root.path(), &text);
    }
    index_project(data, "many", root)
}

/// A small deterministic generator of unit vectors.
struct Unit(u64);

impl Unit {
    fn next(&mut self, dimension: usize) -> Vec<f32> {
        let mut raw = Vec::with_capacity(dimension);
        for _ in 0..dimension {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            raw.push((((self.0 >> 33) as f64) / f64::from(u32::MAX >> 1)) * 2.0 - 1.0);
        }
        let norm = raw.iter().map(|v| v * v).sum::<f64>().sqrt();
        raw.into_iter().map(|v| (v / norm) as f32).collect()
    }
}

fn dot_f64(a: &[f32], b: &[f32]) -> f64 {
    a.iter()
        .zip(b)
        .map(|(x, y)| f64::from(*x) * f64::from(*y))
        .sum()
}

/// Star vectors and a query for which the greedy single-candidate HNSW search misses the best Star
/// and lands on a Star whose cosine passes the absolute floor but not the relative one.
struct Trap {
    vectors: Vec<Vec<f32>>,
    query: Vec<f32>,
    best: f64,
    found: f64,
}

fn find_trap(params: HnswParams, count: usize, dimension: usize) -> Trap {
    for seed in 1..400_u64 {
        let mut generator = Unit(seed);
        let vectors: Vec<Vec<f32>> = (0..count).map(|_| generator.next(dimension)).collect();
        let flat: Vec<f32> = vectors.iter().flatten().copied().collect();
        let index = HnswIndex::build(dimension, std::sync::Arc::new(flat), params)
            .expect("index over the vectors");
        for _ in 0..40 {
            let query = generator.next(dimension);
            let best = vectors
                .iter()
                .map(|v| dot_f64(&query, v))
                .fold(f64::MIN, f64::max);
            let Some(&(_, found)) = index.search(&query, 1).first() else {
                continue;
            };
            if (found - best).abs() > 1e-9 && found >= 0.40 && found < 0.85 * best - 0.02 {
                return Trap {
                    vectors,
                    query,
                    best,
                    found,
                };
            }
        }
    }
    panic!("no vector set makes the greedy search miss the best Star by enough");
}

#[test]
fn the_best_eligible_star_outside_the_hnsw_candidates_still_sets_the_floor() {
    let data = tempfile::tempdir().expect("data");
    let project = many_star_project(data.path());
    let config = SearchConfig {
        flat_exact_max_stars: 1,
        ann_candidates: 1,
        hnsw_m: 2,
        hnsw_ef_construction: 2,
        hnsw_ef_search: 1,
        hnsw_seed: 42,
        neighbor_min_cosine: -1.0,
        ..default_search_config()
    };
    let trap = find_trap(
        HnswParams::from_config(&config),
        MANY_NOTES * STARS_PER_NOTE,
        8,
    );
    assert!(trap.found >= 0.40 && trap.found < 0.85 * trap.best);

    // Give each Star one of the vectors, in Star ID order, which is the order of the graph rows.
    let database = project.database();
    let ids: Vec<String> = database
        .prepare("SELECT id FROM stars WHERE state <> 'tombstone' ORDER BY id")
        .expect("prepare")
        .query_map([], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("ids");
    assert_eq!(ids.len(), trap.vectors.len());
    for (id, vector) in ids.iter().zip(&trap.vectors) {
        let blob: Vec<u8> = vector.iter().flat_map(|v| v.to_le_bytes()).collect();
        database
            .execute(
                "UPDATE star_embeddings SET vector = ?1 WHERE id = ?2",
                rusqlite::params![blob, id],
            )
            .expect("replace vector");
    }
    let request = SearchRequest {
        queries: vec![project_query("any words")],
    };
    let vectors = QueryEmbeddings::new(vec![QueryVector::Ready(trap.query.clone())]);
    let run_with_config = |config: &SearchConfig| {
        execute_search(&SearchInputs {
            context: &context("many"),
            request: &request,
            config,
            ablations: SearchAblations {
                routed_list: false,
                lexical_list: false,
                ..SearchAblations::default()
            },
            sources: &[project.source()],
            query_vectors: &vectors,
            budget: SearchBudget { used: 1, limit: 1 },
        })
        .expect("search")
    };

    let approximate = run_with_config(&config);
    assert_eq!(approximate.traces[0].strategies, ["hnsw"]);
    let group = &approximate.response.results[0];
    assert!(
        group.stars.is_empty(),
        "the one candidate ({:.3}) is below 0.85 of the best eligible Star ({:.3})",
        trap.found,
        trap.best
    );
    assert_eq!(group.below_threshold, 1);
    assert_eq!(approximate.traces[0].before_cuts, 1);

    // The exact search retrieves the best Star, which is the one that stays.
    let exact_config = SearchConfig {
        flat_exact_max_stars: 50_000,
        ..config.clone()
    };
    let exact = run_with_config(&exact_config);
    assert_eq!(exact.traces[0].strategies, ["flat"]);
    let top = exact.response.results[0].stars.first().expect("best Star");
    assert!((top.similarity.expect("similarity") - trap.best).abs() < 1e-5);
}
