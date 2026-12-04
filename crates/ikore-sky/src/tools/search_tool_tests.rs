//! Normal regressions of `search` and `read_star` over the explicit host (`ST-R01`–`ST-R06`,
//! `ST-R13`, `E5`, `FD1`, `4-Q51`–`4-Q53`). Each case would fail against a constant answer.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Barrier, Mutex};
use std::time::Duration;

use super::*;
use crate::coordinates::LanguageProfile;
use crate::index::{pinned_embedding_model, reconcile_pending_embeddings};
use crate::observatory::StarKind;
use crate::search::tests::{
    CHARGE_CODE, FEATURE_NOTE, REFUND_CODE, REFUND_NOTE, published_observatory,
};
use crate::search::{
    DegradedReason, HashingEmbeddingProvider, HostSearchContext, SearchQuery, SearchQueryType,
    WordTokenCounter,
};

const SHIPPING_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";
const CHARGE_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0G";
const REFUND_STAR: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0J";

fn write_file(root: &Path, relative: &str, content: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, content).expect("write");
}

/// The published fixture plus a note under `src/pay` and one under `src/payment`.
fn seed(root: &Path) {
    published_observatory::seed_checkout(root);
    write_file(root, "src/pay/charge.py", CHARGE_CODE);
    write_file(root, "src/payment/refund.py", REFUND_CODE);
    for (path, note) in [
        ("observatory/pay/shipping.md", FEATURE_NOTE),
        ("observatory/payment/refunds.md", REFUND_NOTE),
    ] {
        write_file(root, path, note);
        published_observatory::seed_records(root, note);
    }
}

fn attach(host: &SkyToolHost, dir: &Path, project: &str, embed: bool) {
    let checkout = dir.join(format!("checkout-{project}"));
    seed(&checkout);
    let generation = host
        .attach_project(ProjectSkySetup {
            project_id: project.to_owned(),
            checkout_root: checkout,
            index_data_dir: dir.join("index"),
            branch_ref: "main".to_owned(),
            head_oid: "head-1".to_owned(),
            recent_pulsations: vec!["pulse_initial".to_owned()],
        })
        .expect("attach");
    if embed {
        let binding = host.binding(project).expect("binding");
        reconcile_pending_embeddings(
            binding.handle(),
            &generation,
            &pinned_embedding_model(),
            &mut WordTokenCounter,
            &mut HashingEmbeddingProvider::new(),
        )
        .expect("embed");
        host.publish_generation(project, &generation)
            .expect("reload with vectors");
    }
}

fn step(host: &SkyToolHost, id: &str, project: &str, readable: &[&str]) {
    host.open_step(StepRegistration {
        execution_id: ExecutionId(id.to_owned()),
        project_id: project.to_owned(),
        readable_projects: readable
            .iter()
            .map(|p| (*p).to_owned())
            .collect::<BTreeSet<_>>(),
        query_limit: 3,
        proposal_limit: 12,
        pulse_id: Some("pulse_step".to_owned()),
    })
    .expect("open step");
}

fn context(project: &str, execution: &str) -> HostSearchContext {
    HostSearchContext {
        project_id: project.to_owned(),
        branch_ref: "main".to_owned(),
        head_oid: "head-1".to_owned(),
        execution_id: execution.to_owned(),
        active_feature_constellation: None,
        required_context_paths: Vec::new(),
        active_stage_role: None,
        stage_allowed_kinds: None,
    }
}

fn policy(types: &[SearchQueryType], limit: u32) -> ExecutorSkyPolicy {
    let mut capabilities: Vec<SkyCapability> = types
        .iter()
        .map(|kind| SkyCapability::Search(*kind))
        .collect();
    capabilities.push(SkyCapability::ReadStar);
    ExecutorSkyPolicy {
        executor_id: "executor".to_owned(),
        host_context_only: true,
        capabilities,
        query_limit: limit,
        proposal_limit: 12,
    }
}

fn all_types() -> Vec<SearchQueryType> {
    use SearchQueryType::*;
    vec![
        Project, Feature, Stage, Kind, Language, Docs, Symbol, Path, Recent,
    ]
}

fn request(queries: Vec<SearchQuery>) -> SearchToolRequest {
    SearchToolRequest {
        queries,
        projects: None,
    }
}

fn project(query: &str) -> SearchQuery {
    SearchQuery::Project {
        query: query.to_owned(),
    }
}

fn ids(response: &SearchResponse, group: usize) -> Vec<&str> {
    response.results[group]
        .stars
        .iter()
        .map(|star| star.id.0.as_str())
        .collect()
}

fn used(host: &SkyToolHost, execution: &str) -> u32 {
    host.states()
        .budget(&ExecutionId(execution.to_owned()), 3)
        .expect("budget")
        .used
}

#[derive(Default)]
struct Recorder(Mutex<Vec<ToolUseRecord>>);

impl ToolUseSink for Recorder {
    fn submit(&self, record: ToolUseRecord) {
        self.0.lock().expect("records").push(record);
    }
}

#[test]
fn a_semantic_search_finds_the_shipping_star_and_reports_the_debit() {
    let dir = tempfile::tempdir().expect("dir");
    let mut host = SkyToolHost::new();
    host.set_embedding_provider(Box::new(HashingEmbeddingProvider::new()));
    attach(&host, dir.path(), "proj-1", true);
    step(&host, "exec-1", "proj-1", &[]);
    let response = sky_search_tool(
        &host,
        &context("proj-1", "exec-1"),
        &policy(&all_types(), 3),
        &request(vec![project("shipping added to the order total")]),
        "call-1",
    )
    .expect("search");
    assert_eq!(response.degraded, None);
    assert!(
        ids(&response, 0).contains(&SHIPPING_STAR),
        "{:?}",
        ids(&response, 0)
    );
    let hit = &response.results[0].stars[0];
    assert_eq!(hit.origin.id, "proj-1");
    assert!(hit.similarity.is_some());
    assert_eq!((response.budget.used, response.budget.limit), (1, 3));
    let wire = serde_json::to_string(&response).expect("json");
    assert!(!wire.contains("\"fp\"") && !wire.contains("return subtotal"));
}

#[test]
fn the_path_selector_matches_by_component_with_positive_hits_on_both_sides() {
    let dir = tempfile::tempdir().expect("dir");
    let host = SkyToolHost::new();
    attach(&host, dir.path(), "proj-1", false);
    step(&host, "exec-1", "proj-1", &[]);
    let response = sky_search_tool(
        &host,
        &context("proj-1", "exec-1"),
        &policy(&all_types(), 3),
        &request(vec![
            SearchQuery::Path {
                path: "src/pay".to_owned(),
            },
            SearchQuery::Path {
                path: "src/payment/".to_owned(),
            },
        ]),
        "call-path",
    )
    .expect("path search");
    assert_eq!(ids(&response, 0), [CHARGE_STAR]);
    assert_eq!(ids(&response, 1), [REFUND_STAR]);
    assert_eq!(response.degraded, None, "exact selectors never degrade");
    assert_eq!(response.results[0].stars[0].similarity, None);
}

#[test]
fn without_a_provider_free_text_degrades_to_lexical_results() {
    let dir = tempfile::tempdir().expect("dir");
    let host = SkyToolHost::new();
    attach(&host, dir.path(), "proj-1", false);
    step(&host, "exec-1", "proj-1", &[]);
    let response = sky_search_tool(
        &host,
        &context("proj-1", "exec-1"),
        &policy(&all_types(), 3),
        &request(vec![
            SearchQuery::Kind {
                kinds: vec![StarKind::Test],
                query: "shipping charges".to_owned(),
            },
            SearchQuery::Symbol {
                symbol: "billing.order.Order.total".to_owned(),
            },
        ]),
        "call-lexical",
    )
    .expect("degraded search");
    assert_eq!(
        response.degraded,
        Some(DegradedReason::EmbeddingsUnavailable)
    );
    assert_eq!(ids(&response, 0), ["star_01JDXK3M9Q7Z4V8B2N6C5T1R0C"]);
    assert_eq!(ids(&response, 1), [SHIPPING_STAR]);
}

#[test]
fn the_recent_window_takes_the_newest_pulsations_only() {
    let dir = tempfile::tempdir().expect("dir");
    let host = SkyToolHost::new();
    attach(&host, dir.path(), "proj-1", false);
    host.set_recent_pulsations(
        "proj-1",
        vec!["pulse_newer".to_owned(), "pulse_initial".to_owned()],
    )
    .expect("pulsations");
    step(&host, "exec-1", "proj-1", &[]);
    let recent = |pulsations| SearchQuery::Recent {
        pulsations,
        query: "shipping".to_owned(),
    };
    let response = sky_search_tool(
        &host,
        &context("proj-1", "exec-1"),
        &policy(&all_types(), 3),
        &request(vec![recent(1), recent(2)]),
        "call-recent",
    )
    .expect("recent");
    assert!(
        ids(&response, 0).is_empty(),
        "window of 1 holds pulse_newer only"
    );
    let second = &response.results[1];
    assert!(
        second.stars.iter().any(|star| star.id.0 == SHIPPING_STAR)
            || second
                .shared_star_ids
                .iter()
                .any(|id| id.0 == SHIPPING_STAR)
    );
}

#[test]
fn every_refusal_before_the_debit_leaves_the_balance_untouched() {
    let dir = tempfile::tempdir().expect("dir");
    let host = SkyToolHost::new();
    attach(&host, dir.path(), "proj-1", false);
    step(&host, "exec-1", "proj-1", &[]);
    let granted = policy(&all_types(), 3);
    let only_project = policy(&[SearchQueryType::Project], 3);
    let cases: Vec<(
        HostSearchContext,
        ExecutorSkyPolicy,
        SearchToolRequest,
        ToolErrorCode,
    )> = vec![
        (
            context("proj-1", "exec-unknown"),
            granted.clone(),
            request(vec![project("shipping")]),
            ToolErrorCode::InvalidExecution,
        ),
        (
            context("proj-2", "exec-1"),
            granted.clone(),
            request(vec![project("shipping")]),
            ToolErrorCode::InvalidExecution,
        ),
        (
            context("proj-1", "exec-1"),
            granted.clone(),
            request(Vec::new()),
            ToolErrorCode::InvalidQuery,
        ),
        (
            context("proj-1", "exec-1"),
            granted.clone(),
            request(vec![project("   ")]),
            ToolErrorCode::InvalidQuery,
        ),
        (
            context("proj-1", "exec-1"),
            granted.clone(),
            request(vec![SearchQuery::Path {
                path: "src/../secrets".to_owned(),
            }]),
            ToolErrorCode::InvalidQuery,
        ),
        (
            context("proj-1", "exec-1"),
            granted.clone(),
            request(vec![SearchQuery::Recent {
                pulsations: 0,
                query: "x".to_owned(),
            }]),
            ToolErrorCode::InvalidQuery,
        ),
        (
            context("proj-1", "exec-1"),
            only_project,
            request(vec![
                project("shipping"),
                SearchQuery::Language {
                    language: LanguageProfile::Python,
                    query: "totals".to_owned(),
                },
            ]),
            ToolErrorCode::TypeNotGranted,
        ),
        (
            context("proj-1", "exec-1"),
            granted.clone(),
            request(vec![SearchQuery::Stage {
                query: "tests".to_owned(),
            }]),
            ToolErrorCode::ContextUnavailable,
        ),
        (
            context("proj-1", "exec-1"),
            granted,
            request(vec![project("a"), project("b"), project("c"), project("d")]),
            ToolErrorCode::BudgetExhausted,
        ),
    ];
    for (index, (ctx, policy, request, expected)) in cases.into_iter().enumerate() {
        let refused = sky_search_tool(&host, &ctx, &policy, &request, &format!("call-{index}"))
            .expect_err("refused");
        assert_eq!(refused.error.code, expected, "case {index}");
        assert_eq!(refused.error.message, expected.message());
    }
    assert_eq!(used(&host, "exec-1"), 0);
}

#[test]
fn projects_outside_the_step_grant_get_the_same_answer_as_unknown_ones() {
    let dir = tempfile::tempdir().expect("dir");
    let host = SkyToolHost::new();
    attach(&host, dir.path(), "proj-1", false);
    attach(&host, dir.path(), "proj-2", false);
    step(&host, "exec-1", "proj-1", &[]);
    step(&host, "exec-wide", "proj-1", &["proj-2"]);
    let path = || {
        vec![SearchQuery::Path {
            path: "src/pay".to_owned(),
        }]
    };
    let with_projects = |projects: &[&str]| SearchToolRequest {
        queries: path(),
        projects: Some(projects.iter().map(|p| (*p).to_owned()).collect()),
    };
    for (index, projects) in [&["proj-2"][..], &["proj-9"][..]].iter().enumerate() {
        let refused = sky_search_tool(
            &host,
            &context("proj-1", "exec-1"),
            &policy(&all_types(), 3),
            &with_projects(projects),
            &format!("call-{index}"),
        )
        .expect_err("not granted");
        assert_eq!(refused.error.code, ToolErrorCode::ProjectNotGranted);
        assert_eq!(refused.error.message, "Project is not granted.");
    }
    let duplicate = sky_search_tool(
        &host,
        &context("proj-1", "exec-wide"),
        &policy(&all_types(), 3),
        &with_projects(&["proj-2", "proj-2"]),
        "call-dup",
    )
    .expect_err("duplicate");
    assert_eq!(duplicate.error.code, ToolErrorCode::InvalidQuery);

    let both = sky_search_tool(
        &host,
        &context("proj-1", "exec-wide"),
        &policy(&all_types(), 3),
        &with_projects(&["proj-1", "proj-2"]),
        "call-both",
    )
    .expect("granted projects");
    let origins: BTreeSet<&str> = both.results[0]
        .stars
        .iter()
        .map(|star| star.origin.id.as_str())
        .collect();
    assert_eq!(origins, BTreeSet::from(["proj-1", "proj-2"]));
    assert_eq!(
        both.results[0].stars.len(),
        2,
        "same Star ID from a fork stays full twice"
    );
    assert!(both.results[0].shared_star_ids.is_empty());
}

#[test]
fn a_replay_never_debits_and_other_arguments_under_the_same_key_are_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let host = SkyToolHost::new();
    attach(&host, dir.path(), "proj-1", false);
    step(&host, "exec-1", "proj-1", &[]);
    let ctx = context("proj-1", "exec-1");
    let policy = policy(&all_types(), 3);
    let first = sky_search_tool(
        &host,
        &ctx,
        &policy,
        &request(vec![project("shipping")]),
        "k",
    )
    .expect("first");
    let again = sky_search_tool(
        &host,
        &ctx,
        &policy,
        &request(vec![project("shipping")]),
        "k",
    )
    .expect("replay");
    assert_eq!(first, again);
    assert_eq!(used(&host, "exec-1"), 1);
    let other = sky_search_tool(
        &host,
        &ctx,
        &policy,
        &request(vec![project("refunds")]),
        "k",
    )
    .expect_err("same key, other arguments");
    assert_eq!(other.error.code, ToolErrorCode::InvalidQuery);
    assert_eq!(used(&host, "exec-1"), 1);
}

#[test]
fn a_full_pool_answers_sky_busy_without_debit_and_the_slot_frees_on_release() {
    let dir = tempfile::tempdir().expect("dir");
    let mut host = SkyToolHost::new();
    host.set_search_pool(SearchPool::new(1, Duration::from_millis(40)));
    attach(&host, dir.path(), "proj-1", false);
    step(&host, "exec-1", "proj-1", &[]);
    let ctx = context("proj-1", "exec-1");
    let policy = policy(&all_types(), 3);
    let held = host.pool().acquire().expect("hold the only slot");
    let busy = sky_search_tool(
        &host,
        &ctx,
        &policy,
        &request(vec![project("shipping")]),
        "b1",
    )
    .expect_err("pool full");
    assert_eq!(busy.error.code, ToolErrorCode::SkyBusy);
    assert_eq!(used(&host, "exec-1"), 0);
    drop(held);
    sky_search_tool(
        &host,
        &ctx,
        &policy,
        &request(vec![project("shipping")]),
        "b2",
    )
    .expect("the slot is free again");
    assert_eq!(used(&host, "exec-1"), 1);
}

#[test]
fn a_failure_after_the_debit_gives_the_queries_back() {
    let host = SkyToolHost::new();
    step(&host, "exec-1", "proj-1", &[]);
    let refused = sky_search_tool(
        &host,
        &context("proj-1", "exec-1"),
        &policy(&all_types(), 3),
        &request(vec![project("shipping")]),
        "call",
    )
    .expect_err("no index attached");
    assert_eq!(refused.error.code, ToolErrorCode::IndexUnavailable);
    assert_eq!(used(&host, "exec-1"), 0);
}

#[test]
fn concurrent_searches_of_one_step_share_one_balance() {
    let dir = tempfile::tempdir().expect("dir");
    let host = SkyToolHost::new();
    attach(&host, dir.path(), "proj-1", false);
    step(&host, "exec-1", "proj-1", &[]);
    let host = Arc::new(host);
    let barrier = Arc::new(Barrier::new(6));
    let handles: Vec<_> = (0..6)
        .map(|index| {
            let host = Arc::clone(&host);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                sky_search_tool(
                    &host,
                    &context("proj-1", "exec-1"),
                    &policy(&all_types(), 2),
                    &request(vec![SearchQuery::Path {
                        path: "src".to_owned(),
                    }]),
                    &format!("call-{index}"),
                )
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread"))
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 2);
    assert!(
        results
            .iter()
            .filter_map(|result| result.as_ref().err())
            .all(|error| { error.error.code == ToolErrorCode::BudgetExhausted })
    );
}

#[test]
fn read_star_returns_the_projection_and_hides_retired_and_foreign_stars() {
    let dir = tempfile::tempdir().expect("dir");
    let host = SkyToolHost::new();
    attach(&host, dir.path(), "proj-1", false);
    step(&host, "exec-1", "proj-1", &[]);
    let ctx = context("proj-1", "exec-1");
    let read = |id: &str, policy: &ExecutorSkyPolicy| {
        sky_read_star(
            &host,
            &ctx,
            policy,
            &ReadStarRequest {
                id: crate::observatory::StarId(id.to_owned()),
            },
        )
    };
    let granted = policy(&[], 3);
    let star = read(SHIPPING_STAR, &granted).expect("read").star;
    assert_eq!(star.constellation, "observatory/billing/order.md");
    assert_eq!(
        star.text,
        "Shipping is added to the item subtotal when calculating an order total."
    );
    assert_eq!(
        star.coordinates.as_ref().map(|c| c.path.as_str()),
        Some("src/billing/order.py")
    );
    for hidden in [
        "star_01JDXK3M9Q7Z4V8B2N6C5T1R0Z",
        "star_01JDXK3M9Q7Z4V8B2N6C5T1R9Z",
        "not-a-star",
    ] {
        let error = read(hidden, &granted).expect_err("hidden");
        assert_eq!(error.error.code, ToolErrorCode::UnknownStar, "{hidden}");
    }
    let no_grant = ExecutorSkyPolicy {
        capabilities: Vec::new(),
        ..granted
    };
    let denied = read(SHIPPING_STAR, &no_grant).expect_err("no grant");
    assert_eq!(denied.error.code, ToolErrorCode::ToolNotGranted);
}

#[test]
fn tool_uses_are_recorded_with_one_trace_per_query_and_no_query_text() {
    let dir = tempfile::tempdir().expect("dir");
    let mut host = SkyToolHost::new();
    let recorder = Arc::new(Recorder::default());
    host.set_tool_use_sink(recorder.clone());
    attach(&host, dir.path(), "proj-1", false);
    step(&host, "exec-1", "proj-1", &[]);
    let probe = "probe-zebra-quartz";
    sky_search_tool(
        &host,
        &context("proj-1", "exec-1"),
        &policy(&all_types(), 3),
        &request(vec![
            project(probe),
            SearchQuery::Path {
                path: "src".to_owned(),
            },
        ]),
        "call",
    )
    .expect("search");
    let _ = sky_search_tool(
        &host,
        &context("proj-1", "exec-1"),
        &policy(&[], 3),
        &request(vec![project(probe)]),
        "call-2",
    );
    let records = recorder.0.lock().expect("records");
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].outcome, ToolUseOutcome::Allowed);
    assert_eq!(records[0].traces.len(), 2);
    assert_eq!(
        records[0].capabilities,
        ["mcp:ikore/search:path", "mcp:ikore/search:project"]
    );
    assert_eq!(
        records[1].outcome,
        ToolUseOutcome::Refused(ToolErrorCode::TypeNotGranted)
    );
    assert!(!format!("{records:?}").contains(probe));
}
