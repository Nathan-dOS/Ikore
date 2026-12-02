//! Layer 3 red tests — Group 12 (`ikore-sky` side): Concurrency, isolation, IPC limits, `E10` batch replay, and short publication guard (`E2`–`E5`, `E10`, `E11`, `E12`).

use ikore_sky::coordinates::{StarState, StarStateTransition};
use ikore_sky::events::{
    SkyEventCause, SkyEventCauseKind, SkyEventKind, build_generation_event_envelopes,
};
use ikore_sky::observatory::{ConstellationId, StarId};
use ikore_sky::tools::{
    ExecutionId, IpcCallAdmission, IpcConnectionAdmission, IpcListenerLimits, TokenRevocationEvent,
    ToolErrorCode, admit_ipc_call, admit_ipc_connection, evaluate_token_revocation,
    publish_stage_proposals, verify_execution_isolation,
};

#[test]
#[ignore = "sky-red:4e:E2"]
fn sky_red_e2_host_commit_on_same_branch_does_not_revoke_other_execution_tokens() {
    // E12 item 2: host commit on same branch preserves tokens of concurrent executions.
    let exec_other = ExecutionId("exec-other-concurrent".to_owned());
    evaluate_token_revocation(
        &exec_other,
        "token-256bit-other",
        TokenRevocationEvent::HostCommitSameBranch,
    )
    .expect("host commit on same branch must not revoke tokens of other executions");
}

#[test]
#[ignore = "sky-red:4e:E3"]
fn sky_red_e3_execution_id_isolates_budget_proposals_replay_and_token_identity() {
    // E12 item 1: token of execution A cannot act as execution B; budgets/proposals/replay stay isolated.
    let exec_a = ExecutionId("exec-a".to_owned());
    let exec_b = ExecutionId("exec-b".to_owned());
    let err = verify_execution_isolation(&exec_a, "token-a", &exec_b, "token-a")
        .expect_err("token of A presented for B must be rejected");
    assert_eq!(err.error.code, ToolErrorCode::InvalidExecution);
}

#[test]
#[ignore = "sky-red:4e:E4"]
fn sky_red_e4_ipc_listener_enforces_in_flight_sky_busy_and_max_connections_pre_handshake_close() {
    let limits = IpcListenerLimits {
        max_connections: 32,
        max_in_flight_per_connection: 4,
        max_frame_bytes: 4 * 1024 * 1024,
        queue_timeout_ms: 2_000,
    };

    // 4 in-flight already active -> 5th returns sky_busy without debiting budget, connection stays alive.
    let busy = admit_ipc_call(4, false, &limits);
    assert!(matches!(
        busy,
        IpcCallAdmission::Busy {
            connection_remains_alive: true,
            budget_debited: false,
            ..
        }
    ));

    // 32 connections already open -> 33rd closes before handshake (never emits sky_busy).
    let closed = admit_ipc_connection(32, &limits);
    assert_eq!(
        closed,
        IpcConnectionAdmission::ClosedBeforeHandshake {
            triggers_path_c_or_disabled: true,
            emits_sky_busy: false,
        }
    );
}

#[test]
#[ignore = "sky-red:4e:E5"]
fn sky_red_e5_search_pool_queue_timeout_returns_sky_busy_without_budget_debit() {
    // E12 item 3: pool queue timeout returns sky_busy and leaves query budget untouched.
    let limits = IpcListenerLimits {
        max_connections: 32,
        max_in_flight_per_connection: 4,
        max_frame_bytes: 4 * 1024 * 1024,
        queue_timeout_ms: 2_000,
    };
    let timed_out = admit_ipc_call(1, true, &limits);
    match timed_out {
        IpcCallAdmission::Busy {
            error,
            connection_remains_alive,
            budget_debited,
        } => {
            assert_eq!(error.error.code, ToolErrorCode::SkyBusy);
            assert!(connection_remains_alive);
            assert!(!budget_debited);
        }
        IpcCallAdmission::Admitted => panic!("queue timeout must return sky_busy"),
    }
}

#[test]
#[ignore = "sky-red:4f:E10"]
fn sky_red_e10_batch_event_envelope_deduplicates_transitions_per_generation() {
    // Pure envelope construction in ikore-sky (E10): one envelope per event type and (project, branch)
    // per generation with duplicate transitions collapsed. Database persistence and startup replay
    // live in ikore-core::sky_red_tests against sky_host::events.
    let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
    let dup_stale = StarStateTransition {
        star_id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()),
        constellation_id: con_id.clone(),
        previous_state: StarState::Verified,
        state: StarState::Stale,
    };
    let quarantined = StarStateTransition {
        star_id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned()),
        constellation_id: con_id,
        previous_state: StarState::Verified,
        state: StarState::Quarantined,
    };
    let envelopes = build_generation_event_envelopes(
        "proj-1",
        "main",
        "deadbeef",
        9,
        SkyEventCause {
            kind: SkyEventCauseKind::Publication,
            paths: vec!["src/billing/order.py".to_owned()],
        },
        &[dup_stale.clone(), dup_stale, quarantined],
    );
    assert_eq!(envelopes.len(), 2);
    let stale_env = envelopes
        .iter()
        .find(|e| e.event == SkyEventKind::StarsStale)
        .expect("stars.stale batch envelope");
    assert_eq!(
        stale_env.stars.len(),
        1,
        "duplicate transition in same generation must appear once"
    );
    assert_eq!(stale_env.generation_seq, 9);
    let quar_env = envelopes
        .iter()
        .find(|e| e.event == SkyEventKind::StarsQuarantined)
        .expect("stars.quarantined batch envelope");
    assert_eq!(quar_env.stars.len(), 1);
}

#[test]
#[ignore = "sky-red:4e:E11"]
fn sky_red_e11_publication_guard_runs_validation_and_ollama_outside_guard_with_max_2_retries() {
    let dir = tempfile::tempdir().expect("tempdir");
    let report = publish_stage_proposals(dir.path(), &ExecutionId("exec-pub-1".to_owned()), 1)
        .expect("short guard publication");
    assert!(report.validation_outside_guard);
    assert!(report.ollama_outside_guard);
    assert!(report.atomic_rename_inside_guard);
    assert_eq!(report.max_retries, 2);
    assert!(report.retry_count <= report.max_retries);
}
