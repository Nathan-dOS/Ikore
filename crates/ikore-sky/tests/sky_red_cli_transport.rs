//! Layer 3 red tests — Group 8: CLI MCP injection and Path C with warnings (`ST-R10`–`ST-R12`).

use ikore_sky::search::{HostSearchContext, SearchQueryType};
use ikore_sky::tools::{
    CliTransportCapabilities, CliTransportDecision, ExecutionId, ExecutorSkyPolicy, PathCOperation,
    SkyCapability, TokenRevocationEvent, ToolErrorCode, evaluate_token_revocation,
    negotiate_cli_transport, parse_and_dispatch_path_c_turn, reject_disabled_transport_call,
};

fn policy_with_project_search() -> ExecutorSkyPolicy {
    ExecutorSkyPolicy {
        executor_id: "cli-worker".to_owned(),
        host_context_only: false,
        capabilities: vec![SkyCapability::Search(SearchQueryType::Project)],
        query_limit: 3,
        proposal_limit: 12,
    }
}

#[test]
#[ignore = "sky-red:4e:ST-R10"]
fn sky_red_st_r10_injects_ikore_mcp_via_env_and_applies_token_revocation_policy() {
    let caps = CliTransportCapabilities {
        backend: "claude".to_owned(),
        adapter_version: "1.0.0".to_owned(),
        supports_mcp: true,
        native_resume: true,
    };
    let decision = negotiate_cli_transport(&caps, &policy_with_project_search(), false);
    match decision {
        CliTransportDecision::Mcp {
            bridge_binary,
            env_token_var,
            env_pipe_var,
            announced_tools,
        } => {
            assert!(
                bridge_binary
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains("ikore-mcp")
            );
            assert_eq!(env_token_var, "IKORE_MCP_TOKEN");
            assert_eq!(env_pipe_var, "IKORE_MCP_PIPE");
            assert_eq!(announced_tools, vec!["search".to_owned()]);
        }
        other => panic!("expected MCP transport, got {other:?}"),
    }

    let exec_id = ExecutionId("exec-mcp-1".to_owned());
    evaluate_token_revocation(&exec_id, "tok", TokenRevocationEvent::HostCommitSameBranch)
        .expect("host commit on same branch must keep token alive");
    evaluate_token_revocation(
        &exec_id,
        "tok",
        TokenRevocationEvent::ExternalHeadAdvanceSameBranch,
    )
    .expect("external HEAD advance on same branch must keep token alive");

    for revoke_event in [
        TokenRevocationEvent::ExecutionEnded,
        TokenRevocationEvent::ExecutionCancelled,
        TokenRevocationEvent::ProjectClosed,
        TokenRevocationEvent::ProjectDeleted,
        TokenRevocationEvent::BranchSwitched,
    ] {
        let err = evaluate_token_revocation(&exec_id, "tok", revoke_event)
            .expect_err("revoking event must invalidate execution token");
        assert_eq!(err.error.code, ToolErrorCode::InvalidExecution);
    }
}

#[test]
#[ignore = "sky-red:4e:ST-R11"]
fn sky_red_st_r11_negotiates_path_c_with_exact_warnings_and_closed_structured_turn() {
    let no_mcp_caps = CliTransportCapabilities {
        backend: "legacy-cli".to_owned(),
        adapter_version: "0.9.0".to_owned(),
        supports_mcp: false,
        native_resume: true,
    };
    let decision = negotiate_cli_transport(&no_mcp_caps, &policy_with_project_search(), false);
    match decision {
        CliTransportDecision::PathC {
            editor_warning,
            console_warning,
            injection_failure_warning,
        } => {
            assert_eq!(
                editor_warning,
                "Host-mediated search: each search costs an extra turn."
            );
            assert_eq!(
                console_warning,
                "Host-mediated search: each search costs an extra turn."
            );
            assert_eq!(injection_failure_warning, None);
        }
        other => panic!("expected Path C, got {other:?}"),
    }

    let failed_mcp_caps = CliTransportCapabilities {
        supports_mcp: true,
        ..no_mcp_caps
    };
    let fallback = negotiate_cli_transport(&failed_mcp_caps, &policy_with_project_search(), true);
    assert!(matches!(
        fallback,
        CliTransportDecision::PathC {
            injection_failure_warning: Some(ref msg),
            ..
        } if msg == "MCP setup failed. Switching to host-mediated search."
    ));

    let ctx = HostSearchContext {
        project_id: "proj-1".to_owned(),
        branch_ref: "main".to_owned(),
        head_oid: "aaaa1111".to_owned(),
        execution_id: "exec-path-c".to_owned(),
        active_feature_constellation: None,
        required_context_paths: Vec::new(),
        active_stage_role: None,
        stage_allowed_kinds: None,
    };
    let (op, _result) = parse_and_dispatch_path_c_turn(
        &ctx,
        &policy_with_project_search(),
        r#"{"search":[{"type":"project","query":"billing"}]}"#,
    )
    .expect("closed Path C search payload accepted");
    assert!(matches!(op, PathCOperation::Search(_)));
}

#[test]
#[ignore = "sky-red:4e:ST-R12"]
fn sky_red_st_r12_disables_sky_with_red_alert_when_neither_mcp_nor_resume_available() {
    let caps = CliTransportCapabilities {
        backend: "minimal-cli".to_owned(),
        adapter_version: "0.1.0".to_owned(),
        supports_mcp: false,
        native_resume: false,
    };
    let decision = negotiate_cli_transport(&caps, &policy_with_project_search(), false);
    assert_eq!(
        decision,
        CliTransportDecision::Disabled {
            red_alert: "Sky search is disabled: this executor cannot resume.".to_owned(),
            capabilities_removed: true,
        }
    );

    let err = reject_disabled_transport_call("search");
    assert_eq!(err.error.code, ToolErrorCode::TransportUnavailable);
}
