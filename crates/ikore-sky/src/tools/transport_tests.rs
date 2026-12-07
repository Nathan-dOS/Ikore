//! Normal regressions for the pure transport rules of the `4e` slice (`E4`, `E5`, `ST-R10`–`ST-R13`,
//! `C25`, `1b-Q2`, `1b-Q3`). Each case would fail against a constant answer.

use super::*;
use crate::observatory::{ConstellationType, StarKind, is_root_observatory_path};

fn limits(max_connections: usize, max_in_flight: usize, max_frame: usize) -> IpcListenerLimits {
    IpcListenerLimits {
        max_connections,
        max_in_flight_per_connection: max_in_flight,
        max_frame_bytes: max_frame,
        queue_timeout_ms: 2_000,
    }
}

fn policy(capabilities: Vec<SkyCapability>) -> ExecutorSkyPolicy {
    ExecutorSkyPolicy {
        executor_id: "executor".to_owned(),
        host_context_only: false,
        capabilities,
        query_limit: 3,
        proposal_limit: 12,
    }
}

fn caps(supports_mcp: bool, native_resume: bool) -> CliTransportCapabilities {
    CliTransportCapabilities {
        backend: "fake".to_owned(),
        adapter_version: "1.0.0".to_owned(),
        supports_mcp,
        native_resume,
    }
}

#[test]
fn a_batch_that_does_not_fit_is_refused_whole_and_a_refund_gives_back_the_queries() {
    let mut budget = QueryBudget::new(2);
    let refused = budget.try_debit(3).expect_err("3 queries do not fit in 2");
    assert_eq!(refused.error.code, ToolErrorCode::BudgetExhausted);
    assert_eq!(refused.error.message, "Search budget exhausted.");
    assert_eq!((budget.used(), budget.remaining()), (0, 2));
    budget.try_debit(2).expect("2 queries fit exactly");
    assert_eq!((budget.used(), budget.remaining()), (2, 0));
    budget.refund(1);
    assert_eq!((budget.used(), budget.remaining()), (1, 1));
    budget.set_limit(1);
    assert_eq!(
        budget.remaining(),
        0,
        "a smaller policy limit leaves nothing"
    );
    assert_eq!(QueryBudget::with_used(4, 5).remaining(), 1);
}

#[test]
fn call_admission_keeps_budget_and_slots_on_every_refusal_and_frees_a_finished_slot() {
    let limits = limits(32, 2, 16);
    let mut budget = QueryBudget::new(3);
    let mut conn = IpcConnectionState::open(7);
    assert_eq!(conn.connection_id(), 7);

    match admit_ipc_call(&mut conn, &mut budget, 4, false, &limits) {
        IpcCallAdmission::Busy(error) => {
            assert_eq!(error.error.code, ToolErrorCode::BudgetExhausted);
        }
        IpcCallAdmission::Admitted => panic!("a batch larger than the balance is refused"),
    }
    assert_eq!((budget.remaining(), conn.in_flight()), (3, 0));

    for _ in 0..2 {
        assert_eq!(
            admit_ipc_call(&mut conn, &mut budget, 1, false, &limits),
            IpcCallAdmission::Admitted
        );
    }
    assert_eq!((budget.remaining(), conn.in_flight()), (1, 2));
    assert!(matches!(
        admit_ipc_call(&mut conn, &mut budget, 1, false, &limits),
        IpcCallAdmission::Busy(ref error) if error.error.code == ToolErrorCode::SkyBusy
    ));
    conn.finish_call();
    assert_eq!(conn.in_flight(), 1);
    assert_eq!(
        admit_ipc_call(&mut conn, &mut budget, 1, false, &limits),
        IpcCallAdmission::Admitted,
        "the slot of a finished call is free again"
    );
    assert_eq!(budget.remaining(), 0);

    conn.close();
    assert!(matches!(
        admit_ipc_call(&mut conn, &mut budget, 0, false, &limits),
        IpcCallAdmission::Busy(ref error) if error.error.code == ToolErrorCode::TransportUnavailable
    ));
}

#[test]
fn connection_admission_closes_at_the_limit_and_numbers_the_slot() {
    let two = limits(2, 4, 16);
    match admit_ipc_connection(1, &two) {
        IpcConnectionAdmission::Accepted(conn) => {
            assert_eq!(conn.connection_id(), 1);
            assert!(conn.is_open());
            assert_eq!(conn.in_flight(), 0);
        }
        IpcConnectionAdmission::ClosedBeforeHandshake => panic!("second slot of two is free"),
    }
    assert_eq!(
        admit_ipc_connection(2, &two),
        IpcConnectionAdmission::ClosedBeforeHandshake
    );
    assert_eq!(
        admit_ipc_connection(0, &limits(0, 4, 16)),
        IpcConnectionAdmission::ClosedBeforeHandshake
    );
}

#[test]
fn an_oversized_frame_closes_the_connection_and_nothing_is_read_after() {
    let limits = limits(32, 4, 10);
    let mut conn = IpcConnectionState::open(0);
    validate_ipc_frame(&mut conn, 0, &limits).expect("an empty frame fits");
    validate_ipc_frame(&mut conn, 10, &limits).expect("a frame at the limit fits");
    let error = validate_ipc_frame(&mut conn, 11, &limits).expect_err("limit + 1 is refused");
    assert_eq!(error.error.code, ToolErrorCode::FrameTooLarge);
    assert_eq!(error.error.message, "Message frame is too large.");
    assert!(!conn.is_open());
    let after = validate_ipc_frame(&mut conn, 1, &limits).expect_err("closed connection");
    assert_eq!(after.error.code, ToolErrorCode::TransportUnavailable);
}

#[test]
fn negotiation_covers_every_transport_combination() {
    let search = policy(vec![SkyCapability::Search(SearchQueryType::Project)]);
    let bridge = PathBuf::from("C:/app/ikore-mcp.exe");
    match negotiate_cli_transport_with_bridge(&caps(true, false), &search, false, bridge.clone()) {
        CliTransportDecision::Mcp { bridge_binary, .. } => assert_eq!(bridge_binary, bridge),
        other => panic!("MCP without resume still uses MCP, got {other:?}"),
    }
    assert_eq!(
        negotiate_cli_transport_with_bridge(&caps(true, false), &search, true, bridge.clone()),
        CliTransportDecision::Disabled {
            red_alert: TRANSPORT_DISABLED_ALERT.to_owned(),
            capabilities_removed: true,
        },
        "a failed injection without resume cannot fall back to Path C"
    );
    assert_eq!(
        negotiate_cli_transport_with_bridge(&caps(false, true), &search, true, bridge.clone()),
        CliTransportDecision::PathC {
            editor_warning: PATH_C_WARNING.to_owned(),
            console_warning: PATH_C_WARNING.to_owned(),
            injection_failure_warning: None,
        },
        "an adapter without MCP never reports an injection failure"
    );
    assert_eq!(
        reject_disabled_transport_call("read_star").error.message,
        "Sky tool transport is unavailable."
    );
}

#[test]
fn only_granted_tool_families_are_announced_in_a_fixed_order() {
    assert!(announced_sky_tools(&policy(Vec::new())).is_empty());
    assert_eq!(
        announced_sky_tools(&policy(vec![
            SkyCapability::ProposeConstellationInspect(ConstellationType::Component),
            SkyCapability::ProposeStarsDelete(StarKind::Test),
            SkyCapability::ReadStar,
        ])),
        vec!["read_star", "propose_stars", "propose_constellation"]
    );
    assert_eq!(
        announced_sky_tools(&policy(vec![
            SkyCapability::Search(SearchQueryType::Path),
            SkyCapability::Search(SearchQueryType::Kind),
            SkyCapability::ProposeStarsUpsert(StarKind::Decision),
        ])),
        vec!["search", "propose_stars"]
    );
}

#[test]
fn the_companion_reads_seven_types_and_never_writes() {
    let policy = default_companion_sky_policy();
    assert_eq!(policy.allowed_search_types.len(), 7);
    assert!(
        !policy
            .allowed_search_types
            .contains(&SearchQueryType::Feature)
    );
    assert!(
        !policy
            .allowed_search_types
            .contains(&SearchQueryType::Stage)
    );
    assert_eq!(policy.query_limit_per_message, 5);
}

#[test]
fn the_root_observatory_is_matched_by_component_after_normalization() {
    for inside in [
        "observatory",
        "observatory/",
        "observatory/sky.toml",
        "./observatory/billing/order.md",
        "observatory\\.sky\\stars\\star.md",
        "Observatory/billing.md",
        "OBSERVATORY./billing.md",
        "observatory /billing.md",
        "src/../observatory/billing.md",
        "src//..//observatory//billing.md",
    ] {
        assert!(is_root_observatory_path(inside), "{inside} is inside");
        assert!(
            reject_edit_set_touching_observatory(inside).is_err(),
            "{inside}"
        );
        assert!(
            crate::observatory::is_excluded_from_cli_snapshot(inside),
            "{inside}"
        );
    }
    for outside in [
        "",
        "src/observatory/notes.md",
        "observatory-old/sky.toml",
        "observatoryx",
        "../observatory/sky.toml",
        "/observatory/sky.toml",
        "//observatory/sky.toml",
        "C:/repo/observatory/sky.toml",
        "src\\observatory\\x.md",
    ] {
        assert!(!is_root_observatory_path(outside), "{outside} is outside");
        assert!(
            reject_edit_set_touching_observatory(outside).is_ok(),
            "{outside}"
        );
    }
    let refused = reject_edit_set_touching_observatory("observatory/x.md").expect_err("refused");
    assert_eq!(refused.error.message, "Invalid star proposal.");
}

#[test]
fn propose_stars_schema_documents_concrete_verbatim_fp_coordinate_format() {
    let tools = super::mcp::tools_for_policy(&policy(vec![SkyCapability::ProposeStarsUpsert(
        StarKind::Behavior,
    )]));
    let propose = tools
        .iter()
        .find(|tool| tool["name"] == "propose_stars")
        .expect("propose_stars descriptor");
    let description = propose["description"].as_str().expect("description");
    assert!(
        description.contains("verbatim") && description.contains("not a hash"),
        "propose_stars description must clarify that fp is a verbatim source-line substring, not a hash"
    );
    let examples = propose["inputSchema"]["examples"]
        .as_array()
        .expect("examples");
    assert!(
        examples
            .iter()
            .any(|ex| ex.pointer("/items/0/coordinates/kind")
                == Some(&serde_json::json!("concrete"))),
        "propose_stars examples must demonstrate a concrete coordinate with path, symbol, and fp"
    );
}
