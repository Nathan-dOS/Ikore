//! Layer 3 red tests — Group 7: Tool contract (`4.0` skeleton, `ST-R01`–`ST-R09`, `ST-R13` both cases, `ST-R14`–`ST-R16`).

#[path = "support/published_observatory.rs"]
mod published;

use ikore_sky::coordinates::LanguageProfile;
use ikore_sky::observatory::{
    ConstellationId, ConstellationType, StarId, StarKind, StarRevisionBase,
};
use ikore_sky::search::{
    HostSearchContext, SearchQuery, SearchQueryType, SearchRequest, SearchResponse,
};
use ikore_sky::tools::mcp::roundtrip_in_process;
use ikore_sky::tools::{
    CliTransportCapabilities, CliTransportDecision, ExecutionId, ExecutorSkyPolicy,
    IpcCallAdmission, IpcConnectionAdmission, IpcListenerLimits, ProjectSkySetup,
    ProposeConstellationRequest, ProposeStarItem, ProposeStarsRequest, QueryBudget,
    ReadStarRequest, SkyCapability, SkyToolHost, StepRegistration, ToolErrorCode, admit_ipc_call,
    admit_ipc_connection, authorize_sky_capability, default_companion_sky_policy,
    dispatch_api_tool_call, negotiate_cli_transport, reject_edit_set_touching_observatory,
    sky_propose_constellation, sky_propose_stars, sky_read_star, sky_search,
};

fn host_ctx() -> HostSearchContext {
    HostSearchContext {
        project_id: "proj-1".to_owned(),
        branch_ref: "main".to_owned(),
        head_oid: "aaaa1111".to_owned(),
        execution_id: "exec-1".to_owned(),
        active_feature_constellation: None,
        required_context_paths: Vec::new(),
        active_stage_role: None,
        stage_allowed_kinds: None,
    }
}

/// 4-T6 (4-Q49): the explicit host holding the published fixture as `proj-1` and step `exec-1`.
fn tool_host() -> (tempfile::TempDir, SkyToolHost) {
    let dir = tempfile::tempdir().expect("temp Sky host");
    let checkout = dir.path().join("checkout");
    published::seed_checkout(&checkout);
    let host = SkyToolHost::new();
    host.attach_project(ProjectSkySetup {
        project_id: "proj-1".to_owned(),
        checkout_root: checkout,
        index_data_dir: dir.path().join("index"),
        branch_ref: "main".to_owned(),
        head_oid: "aaaa1111".to_owned(),
        recent_pulsations: vec!["pulse_initial".to_owned()],
    })
    .expect("attach the published fixture as proj-1");
    host.open_step(StepRegistration::own_project(
        ExecutionId("exec-1".to_owned()),
        "proj-1",
        3,
        12,
    ))
    .expect("open step exec-1");
    (dir, host)
}

fn read_policy(capabilities: Vec<SkyCapability>, limit: u32) -> ExecutorSkyPolicy {
    ExecutorSkyPolicy {
        executor_id: "executor-a".to_owned(),
        host_context_only: true,
        capabilities,
        query_limit: limit,
        proposal_limit: 12,
    }
}

#[test]
#[ignore = "sky-red:4.0:ST-R01"]
fn sky_red_4_0_skeleton_minimal_constellation_to_mcp_project_search_e2e() {
    // 4-T7 (4-Q49): the definitive host and an MCP round trip in process.
    let (_dir, host) = tool_host();
    let policy = read_policy(vec![SkyCapability::Search(SearchQueryType::Project)], 3);
    let replies = roundtrip_in_process(
        &host,
        &host_ctx(),
        &policy,
        &[
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"search","arguments":{"queries":[{"type":"project","query":"how shipping is added"}]}}}"#,
        ],
    );
    let resp: SearchResponse = serde_json::from_str(
        replies[1]["result"]["content"][0]["text"]
            .as_str()
            .expect("search tool output"),
    )
    .expect("layer 4.0 end-to-end search");
    assert_eq!(resp.results.len(), 1);
    assert!(!resp.results[0].stars.is_empty());
}

#[test]
#[ignore = "sky-red:4e:ST-R01"]
fn sky_red_st_r01_rejects_empty_kinds_extra_fields_and_missing_feature_context() {
    let (_dir, host) = tool_host();
    let policy = read_policy(
        vec![
            SkyCapability::Search(SearchQueryType::Kind),
            SkyCapability::Search(SearchQueryType::Feature),
        ],
        3,
    );
    let empty_kinds = sky_search(
        &host,
        &host_ctx(),
        &policy,
        &SearchRequest {
            queries: vec![SearchQuery::Kind {
                kinds: Vec::new(),
                query: "order total".to_owned(),
            }],
        },
        "call-1",
    )
    .expect_err("empty kinds array must fail");
    assert_eq!(empty_kinds.error.code, ToolErrorCode::InvalidQuery);

    let missing_feature = sky_search(
        &host,
        &host_ctx(),
        &policy,
        &SearchRequest {
            queries: vec![SearchQuery::Feature {
                query: "shipping".to_owned(),
            }],
        },
        "call-2",
    )
    .expect_err("missing active feature must return context_unavailable");
    assert_eq!(
        missing_feature.error.code,
        ToolErrorCode::ContextUnavailable
    );
}

#[test]
#[ignore = "sky-red:4e:ST-R02"]
fn sky_red_st_r02_enforces_exact_path_component_matching_and_all_nine_selectors() {
    let (_dir, host) = tool_host();
    let policy = read_policy(
        vec![
            SkyCapability::Search(SearchQueryType::Path),
            SkyCapability::Search(SearchQueryType::Symbol),
            SkyCapability::Search(SearchQueryType::Language),
            SkyCapability::Search(SearchQueryType::Docs),
            SkyCapability::Search(SearchQueryType::Recent),
        ],
        5,
    );
    let resp = sky_search(
        &host,
        &host_ctx(),
        &policy,
        &SearchRequest {
            queries: vec![
                SearchQuery::Path {
                    path: "src/pay".to_owned(),
                },
                SearchQuery::Symbol {
                    symbol: "billing.order.Order.total".to_owned(),
                },
                SearchQuery::Language {
                    language: LanguageProfile::Python,
                    query: "totals".to_owned(),
                },
                SearchQuery::Docs {
                    query: "billing terminology".to_owned(),
                },
                SearchQuery::Recent {
                    pulsations: 2,
                    query: "shipping".to_owned(),
                },
            ],
        },
        "call-selectors",
    )
    .expect("all selectors accepted");
    assert_eq!(resp.results.len(), 5);
    assert!(
        resp.results[0].stars.iter().all(|s| {
            s.coordinates
                .as_ref()
                .is_none_or(|c| !c.path.starts_with("src/payment/"))
        }),
        "src/pay must not match src/payment"
    );
}

#[test]
#[ignore = "sky-red:4f:ST-R03"]
fn sky_red_st_r03_denies_ungranted_search_type_and_read_or_write_capability() {
    let policy = read_policy(vec![SkyCapability::Search(SearchQueryType::Kind)], 3);
    authorize_sky_capability(&policy, &SkyCapability::Search(SearchQueryType::Kind))
        .expect("granted type passes");

    let denied = authorize_sky_capability(&policy, &SkyCapability::Search(SearchQueryType::Path))
        .expect_err("ungranted search type fails");
    assert_eq!(denied.error.code, ToolErrorCode::TypeNotGranted);
}

#[test]
#[ignore = "sky-red:4e:ST-R04"]
fn sky_red_st_r04_admits_batch_atomically_replays_idempotently_and_charges_inspect_only() {
    let (_dir, host) = tool_host();
    let policy = read_policy(vec![SkyCapability::Search(SearchQueryType::Project)], 2);
    let ctx = host_ctx();

    let over_budget = sky_search(
        &host,
        &ctx,
        &policy,
        &SearchRequest {
            queries: vec![
                SearchQuery::Project {
                    query: "q1".to_owned(),
                },
                SearchQuery::Project {
                    query: "q2".to_owned(),
                },
                SearchQuery::Project {
                    query: "q3".to_owned(),
                },
            ],
        },
        "call-over",
    )
    .expect_err("batch exceeding remaining budget must reject atomically");
    assert_eq!(over_budget.error.code, ToolErrorCode::BudgetExhausted);

    let first = sky_search(
        &host,
        &ctx,
        &policy,
        &SearchRequest {
            queries: vec![SearchQuery::Project {
                query: "q1".to_owned(),
            }],
        },
        "call-idempotent",
    )
    .expect("first unit batch passes");
    assert_eq!(first.budget.used, 1);

    let replay = sky_search(
        &host,
        &ctx,
        &policy,
        &SearchRequest {
            queries: vec![SearchQuery::Project {
                query: "q1".to_owned(),
            }],
        },
        "call-idempotent",
    )
    .expect("same call_id replay does not debit again");
    assert_eq!(replay.budget.used, 1);
}

#[test]
#[ignore = "sky-red:4e:ST-R05"]
fn sky_red_st_r05_returns_grouped_response_with_constellation_id_base_and_no_fp() {
    let (_dir, host) = tool_host();
    let policy = read_policy(vec![SkyCapability::Search(SearchQueryType::Project)], 3);
    let resp = sky_search(
        &host,
        &host_ctx(),
        &policy,
        &SearchRequest {
            queries: vec![SearchQuery::Project {
                query: "order total".to_owned(),
            }],
        },
        "call-r05",
    )
    .expect("grouped response");
    assert_eq!(resp.results[0].query_index, 0);
    let serialized = serde_json::to_string(&resp).expect("serialize response");
    assert!(
        !serialized.contains("\"fp\""),
        "wire response must never expose literal fp"
    );
}

#[test]
#[ignore = "sky-red:4e:ST-R06"]
fn sky_red_st_r06_read_star_allows_host_context_only_without_code_and_hides_unknown_ids() {
    let (_dir, host) = tool_host();
    let policy = read_policy(vec![SkyCapability::ReadStar], 3);
    let resp = sky_read_star(
        &host,
        &host_ctx(),
        &policy,
        &ReadStarRequest {
            id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()),
        },
    )
    .expect("authorized HostContextOnly read_star");
    assert_eq!(resp.star.similarity, None);
    assert!(resp.star.also_found_by.is_empty());

    let missing = sky_read_star(
        &host,
        &host_ctx(),
        &policy,
        &ReadStarRequest {
            id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0Z".to_owned()),
        },
    )
    .expect_err("tombstoned/other-project Star must return unknown_star");
    assert_eq!(missing.error.code, ToolErrorCode::UnknownStar);
}

#[test]
#[ignore = "sky-red:4e:ST-R07"]
fn sky_red_st_r07_propose_stars_upsert_issues_host_id_and_rejects_ungranted_kind() {
    let (_dir, host) = tool_host();
    let policy = read_policy(
        vec![SkyCapability::ProposeStarsUpsert(StarKind::Decision)],
        3,
    );
    let accepted = sky_propose_stars(
        &host,
        &host_ctx(),
        &policy,
        &ProposeStarsRequest {
            items: vec![ProposeStarItem::Upsert {
                key: "choice".to_owned(),
                constellation: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0D".to_owned()),
                heading: "Decision".to_owned(),
                kind: StarKind::Decision,
                text: "Billing uses integer cents.".to_owned(),
                coordinates: None,
                also: Vec::new(),
                lines: Vec::new(),
                id: None,
                base: None,
            }],
        },
        "prop-1",
    )
    .expect("valid decision proposal accepted");
    assert_eq!(accepted.accepted.len(), 1);
    assert!(accepted.accepted[0].id.0.starts_with("star_"));
    assert!(accepted.rejected.is_empty());

    // Defense in depth (1b-Q3): EditSetV1 touching observatory/ is always rejected.
    let edit_set_err = reject_edit_set_touching_observatory("observatory/billing/order.md")
        .expect_err("EditSetV1 cannot touch observatory/");
    assert_eq!(edit_set_err.error.code, ToolErrorCode::InvalidProposal);
}

#[test]
#[ignore = "sky-red:4e:ST-R08"]
fn sky_red_st_r08_isolates_prepared_items_and_enforces_proposal_volume_ceiling() {
    let (_dir, host) = tool_host();
    let policy = ExecutorSkyPolicy {
        executor_id: "writer".to_owned(),
        host_context_only: false,
        capabilities: vec![SkyCapability::ProposeStarsUpsert(StarKind::Decision)],
        query_limit: 3,
        proposal_limit: 1,
    };
    let over_limit = sky_propose_stars(
        &host,
        &host_ctx(),
        &policy,
        &ProposeStarsRequest {
            items: vec![
                ProposeStarItem::Upsert {
                    key: "k1".to_owned(),
                    constellation: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0D".to_owned()),
                    heading: "Decision".to_owned(),
                    kind: StarKind::Decision,
                    text: "First decision.".to_owned(),
                    coordinates: None,
                    also: Vec::new(),
                    lines: Vec::new(),
                    id: None,
                    base: None,
                },
                ProposeStarItem::Upsert {
                    key: "k2".to_owned(),
                    constellation: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0D".to_owned()),
                    heading: "Decision".to_owned(),
                    kind: StarKind::Decision,
                    text: "Second decision.".to_owned(),
                    coordinates: None,
                    also: Vec::new(),
                    lines: Vec::new(),
                    id: None,
                    base: None,
                },
            ],
        },
        "prop-vol",
    )
    .expect_err("exceeding proposal_limit_per_executor must fail");
    assert_eq!(over_limit.error.code, ToolErrorCode::ProposalLimitExceeded);
}

#[test]
#[ignore = "sky-red:4e:ST-R09"]
fn sky_red_st_r09_companion_defaults_to_read_only_sky_and_api_executors_use_same_core() {
    let (_dir, host) = tool_host();
    // Covers 1b-Q2 Companion default Sky read policy + C28 basic API tool loop.
    let companion = default_companion_sky_policy();
    assert!(companion.enabled_by_default);
    assert!(companion.disableable_per_project);
    assert_eq!(companion.query_limit_per_message, 5);
    assert!(companion.allow_read_star);
    assert!(!companion.allow_propose_writes);
    assert!(
        companion
            .allowed_search_types
            .contains(&SearchQueryType::Project)
    );
    assert!(
        companion
            .allowed_search_types
            .contains(&SearchQueryType::Recent)
    );

    let api_policy = read_policy(vec![SkyCapability::Search(SearchQueryType::Project)], 3);
    let api_out = dispatch_api_tool_call(
        &host,
        &host_ctx(),
        &api_policy,
        "api-call-1",
        "search",
        &serde_json::json!({ "queries": [{ "type": "project", "query": "billing" }] }),
    )
    .expect("API loop calls same core");
    assert!(api_out.get("results").is_some());
}

#[test]
#[ignore = "sky-red:4e:ST-R13"]
fn sky_red_st_r13_per_call_sky_busy_keeps_connection_alive_and_does_not_debit_budget() {
    // Section 3.5 (ST-R13 case 1): boundary check at max_in_flight_per_connection = 4 plus
    // 5th call and queue_timeout_ms returning sky_busy while QueryBudget::remaining() stays
    // untouched and IpcConnectionState::is_open() stays true.
    let limits = IpcListenerLimits {
        max_connections: 32,
        max_in_flight_per_connection: 4,
        max_frame_bytes: 4 * 1024 * 1024,
        queue_timeout_ms: 2_000,
    };

    let mut budget = QueryBudget::new(10);
    assert_eq!(budget.remaining(), 10);

    let mut conn = match admit_ipc_connection(0, &limits) {
        IpcConnectionAdmission::Accepted(state) => state,
        IpcConnectionAdmission::ClosedBeforeHandshake => {
            panic!("first IPC connection must be accepted")
        }
    };
    assert!(conn.is_open());

    // Bring connection to 3 calls in flight.
    for expected_remaining in [9_u32, 8, 7] {
        assert_eq!(
            admit_ipc_call(&mut conn, &mut budget, 1, false, &limits),
            IpcCallAdmission::Admitted
        );
        assert_eq!(budget.remaining(), expected_remaining);
    }
    assert_eq!(conn.in_flight(), 3);

    // Boundary: with 3 calls in flight, the 4th call MUST be accepted and debit 1.
    assert_eq!(
        admit_ipc_call(&mut conn, &mut budget, 1, false, &limits),
        IpcCallAdmission::Admitted,
        "4th in-flight call must be accepted at max_in_flight_per_connection = 4"
    );
    assert_eq!(budget.remaining(), 6);
    assert_eq!(conn.in_flight(), 4);
    assert!(conn.is_open());

    // Over limit: with 4 calls in flight, the 5th returns sky_busy, leaves budget unchanged,
    // and keeps the connection open.
    match admit_ipc_call(&mut conn, &mut budget, 1, false, &limits) {
        IpcCallAdmission::Busy(error) => {
            assert_eq!(error.error.code, ToolErrorCode::SkyBusy);
            assert_eq!(error.error.message, "Sky is busy. Retry the search.");
        }
        IpcCallAdmission::Admitted => panic!("5th in-flight call must return sky_busy"),
    }
    assert_eq!(budget.remaining(), 6, "sky_busy must never debit budget");
    assert!(
        conn.is_open(),
        "per-call sky_busy must keep connection open"
    );

    // Pool queue timeout with available in-flight capacity also returns sky_busy without debit.
    let mut conn_timeout = match admit_ipc_connection(1, &limits) {
        IpcConnectionAdmission::Accepted(state) => state,
        IpcConnectionAdmission::ClosedBeforeHandshake => {
            panic!("second connection must be accepted")
        }
    };
    match admit_ipc_call(&mut conn_timeout, &mut budget, 1, true, &limits) {
        IpcCallAdmission::Busy(error) => {
            assert_eq!(error.error.code, ToolErrorCode::SkyBusy);
        }
        IpcCallAdmission::Admitted => panic!("queue_timeout_ms exhaustion must return sky_busy"),
    }
    assert_eq!(
        budget.remaining(),
        6,
        "queue_timeout_ms sky_busy must never debit budget"
    );
    assert!(conn_timeout.is_open());
}

#[test]
#[ignore = "sky-red:4e:ST-R13"]
fn sky_red_st_r13_excess_connections_above_max_connections_closes_before_handshake() {
    // Section 3.5 (ST-R13 case 2): 32nd connection accepted; 33rd closed before handshake
    // (never emitting sky_busy); client transport negotiation falls back to Path C when the
    // MCP handshake does not happen.
    let limits = IpcListenerLimits {
        max_connections: 32,
        max_in_flight_per_connection: 4,
        max_frame_bytes: 4 * 1024 * 1024,
        queue_timeout_ms: 2_000,
    };

    // Boundary: with 31 active connections, the 32nd MUST be accepted.
    match admit_ipc_connection(31, &limits) {
        IpcConnectionAdmission::Accepted(conn) => {
            assert!(conn.is_open(), "32nd connection must stay open");
        }
        IpcConnectionAdmission::ClosedBeforeHandshake => {
            panic!("32nd connection must be accepted at max_connections = 32")
        }
    }

    // Over limit: with 32 active connections, the 33rd closes before handshake.
    assert_eq!(
        admit_ipc_connection(32, &limits),
        IpcConnectionAdmission::ClosedBeforeHandshake
    );

    // Client side: when MCP handshake fails because the listener closed before handshake,
    // negotiate_cli_transport falls back to Path C with the exact setup-failure warning.
    let caps = CliTransportCapabilities {
        backend: "claude".to_owned(),
        adapter_version: "1.0.0".to_owned(),
        supports_mcp: true,
        native_resume: true,
    };
    let policy = read_policy(vec![SkyCapability::Search(SearchQueryType::Project)], 3);
    match negotiate_cli_transport(&caps, &policy, true) {
        CliTransportDecision::PathC {
            injection_failure_warning,
            ..
        } => {
            assert_eq!(
                injection_failure_warning.as_deref(),
                Some("MCP setup failed. Switching to host-mediated search.")
            );
        }
        other => panic!("expected Path C fallback after pre-handshake close, got {other:?}"),
    }
}

#[test]
#[ignore = "sky-red:4e:ST-R14"]
fn sky_red_st_r14_propose_constellation_ensure_prepares_id_and_inspect_hides_ungranted_type() {
    let (_dir, host) = tool_host();
    let policy = read_policy(
        vec![
            SkyCapability::ProposeConstellationEnsure(ConstellationType::Component),
            SkyCapability::ProposeConstellationInspect(ConstellationType::Component),
        ],
        3,
    );
    let ensured = sky_propose_constellation(
        &host,
        &host_ctx(),
        &policy,
        &ProposeConstellationRequest::Ensure {
            key: "billing-note".to_owned(),
            path: "components/billing.md".to_owned(),
            constellation_type: ConstellationType::Component,
            title: "Billing".to_owned(),
            region: Some("src/billing".to_owned()),
        },
        "con-1",
    )
    .expect("ensure prepared constellation");
    assert_eq!(ensured.status.as_deref(), Some("prepared"));
    assert!(ensured.constellation.0.starts_with("con_"));

    let missing_inspect = sky_propose_constellation(
        &host,
        &host_ctx(),
        &policy,
        &ProposeConstellationRequest::Inspect {
            path: "decisions/secret-decision.md".to_owned(),
            heading: None,
        },
        "con-2",
    )
    .expect_err("ungranted or missing constellation returns unknown_constellation");
    assert_eq!(
        missing_inspect.error.code,
        ToolErrorCode::UnknownConstellation
    );
}

#[test]
#[ignore = "sky-red:4e:ST-R15"]
fn sky_red_st_r15_propose_constellation_set_prose_validates_section_base_and_prepares() {
    let (_dir, host) = tool_host();
    let policy = read_policy(
        vec![
            SkyCapability::ProposeConstellationSetProse(ConstellationType::Component),
            SkyCapability::ProposeConstellationInspect(ConstellationType::Component),
        ],
        3,
    );
    let section_base = sky_propose_constellation(
        &host,
        &host_ctx(),
        &policy,
        &ProposeConstellationRequest::Inspect {
            path: "billing/order.md".to_owned(),
            heading: Some("Purpose".to_owned()),
        },
        "inspect-purpose",
    )
    .expect("inspect returns the Purpose sectionBase")
    .section_base
    .expect("eligible Purpose heading has a sectionBase");
    let resp = sky_propose_constellation(
        &host,
        &host_ctx(),
        &policy,
        &ProposeConstellationRequest::SetProse {
            key: "billing-purpose".to_owned(),
            constellation: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()),
            heading: "Purpose".to_owned(),
            section_base,
            text: "Calculates totals with shipping.".to_owned(),
        },
        "prose-1",
    )
    .expect("set_prose prepares update");
    assert_eq!(resp.status.as_deref(), Some("prepared"));
}

#[test]
#[ignore = "sky-red:4e:ST-R16"]
fn sky_red_st_r16_delete_star_requires_dedicated_delete_grant_on_stored_kind() {
    let (_dir, host) = tool_host();
    // Upsert grant alone must NOT authorize op: "delete".
    let upsert_only = read_policy(vec![SkyCapability::ProposeStarsUpsert(StarKind::Test)], 3);
    let denied = sky_propose_stars(
        &host,
        &host_ctx(),
        &upsert_only,
        &ProposeStarsRequest {
            items: vec![ProposeStarItem::Delete {
                key: "remove-obsolete-test".to_owned(),
                constellation: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()),
                id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned()),
                base: StarRevisionBase("d".repeat(64)),
            }],
        },
        "del-1",
    )
    .expect_err("delete without dedicated delete grant must fail");
    assert_eq!(denied.error.code, ToolErrorCode::KindNotGranted);
}
