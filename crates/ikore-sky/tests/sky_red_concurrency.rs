//! Layer 3 red tests — Group 12 (`ikore-sky` side): IPC `max_frame_bytes` boundary (`E4`),
//! search pool `queue_timeout_ms` budget invariance (`E5`), pure batch event envelope construction
//! (`E10`), and short publication guard with observable probe and renamer fakes (`E11`).

use std::fs;
use std::io;
use std::path::Path;

use ikore_sky::coordinates::{StarState, StarStateTransition};
use ikore_sky::events::{
    SkyEventCause, SkyEventCauseKind, SkyEventKind, build_generation_event_envelopes,
};
use ikore_sky::observatory::{ConstellationId, StarId};
use ikore_sky::tools::{
    AtomicFileRenamer, ExecutionId, IpcCallAdmission, IpcConnectionAdmission, IpcListenerLimits,
    PublicationPhaseEvent, PublicationProbe, QueryBudget, ToolErrorCode, admit_ipc_call,
    admit_ipc_connection, publish_stage_proposals, validate_ipc_frame,
};

struct RecordingProbe {
    events: Vec<PublicationPhaseEvent>,
}

impl RecordingProbe {
    fn new() -> Self {
        Self { events: Vec::new() }
    }
}

impl PublicationProbe for RecordingProbe {
    fn record(&mut self, event: PublicationPhaseEvent) {
        self.events.push(event);
    }
}

struct FailingThenRealRenamer {
    fail_times: usize,
    attempts: usize,
}

impl FailingThenRealRenamer {
    fn new(fail_times: usize) -> Self {
        Self {
            fail_times,
            attempts: 0,
        }
    }
}

impl AtomicFileRenamer for FailingThenRealRenamer {
    fn atomic_rename(&mut self, from: &Path, to: &Path) -> Result<(), io::Error> {
        self.attempts += 1;
        if self.attempts <= self.fail_times {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "simulated concurrent input change during atomic rename",
            ));
        }
        fs::rename(from, to)
    }
}

fn assert_valid_guard_phase_order(events: &[PublicationPhaseEvent]) {
    let first_guard = events
        .iter()
        .position(|e| *e == PublicationPhaseEvent::GuardAcquire)
        .expect("probe must record GuardAcquire");
    let first_validate = events
        .iter()
        .position(|e| *e == PublicationPhaseEvent::Validate)
        .expect("probe must record Validate");
    let first_embed = events
        .iter()
        .position(|e| *e == PublicationPhaseEvent::Embed)
        .expect("probe must record Embed");
    assert!(
        first_validate < first_guard,
        "Validate must execute before GuardAcquire"
    );
    assert!(
        first_embed < first_guard,
        "Embed (Ollama) must execute before GuardAcquire"
    );

    let mut inside_guard = false;
    let mut saw_rename_inside_guard = false;
    for event in events {
        match event {
            PublicationPhaseEvent::GuardAcquire => {
                assert!(!inside_guard, "GuardAcquire cannot nest");
                inside_guard = true;
            }
            PublicationPhaseEvent::GuardRelease => {
                assert!(inside_guard, "GuardRelease requires prior GuardAcquire");
                inside_guard = false;
            }
            PublicationPhaseEvent::Validate | PublicationPhaseEvent::Embed => {
                assert!(
                    !inside_guard,
                    "Validate and Embed must never execute inside the checkout guard"
                );
            }
            PublicationPhaseEvent::Rename => {
                assert!(
                    inside_guard,
                    "atomic Rename must execute strictly between GuardAcquire and GuardRelease"
                );
                saw_rename_inside_guard = true;
            }
        }
    }
    assert!(!inside_guard, "GuardRelease must balance GuardAcquire");
    assert!(
        saw_rename_inside_guard,
        "probe must observe Rename inside guard"
    );
}

#[test]
#[ignore = "sky-red:4e:E4"]
fn sky_red_e4_ipc_listener_enforces_max_frame_bytes_boundary() {
    let limits = IpcListenerLimits {
        max_connections: 32,
        max_in_flight_per_connection: 4,
        max_frame_bytes: 4 * 1024 * 1024,
        queue_timeout_ms: 2_000,
    };

    let mut conn = match admit_ipc_connection(0, &limits) {
        IpcConnectionAdmission::Accepted(state) => state,
        IpcConnectionAdmission::ClosedBeforeHandshake => {
            panic!("initial IPC connection must be accepted")
        }
    };

    // Boundary: a frame of exactly 4 MiB MUST be accepted and leave the connection open.
    validate_ipc_frame(&mut conn, 4 * 1024 * 1024, &limits)
        .expect("frame of exactly 4 MiB must be accepted");
    assert!(conn.is_open());

    // Over limit: 4 MiB + 1 byte MUST be rejected with FrameTooLarge and close the connection.
    let err = validate_ipc_frame(&mut conn, 4 * 1024 * 1024 + 1, &limits)
        .expect_err("frame exceeding 4 MiB by 1 byte must be rejected");
    assert_eq!(err.error.code, ToolErrorCode::FrameTooLarge);
    assert!(
        !conn.is_open(),
        "oversized IPC frame must close the offending connection per contract"
    );
}

#[test]
#[ignore = "sky-red:4e:E5"]
fn sky_red_e5_search_pool_queue_timeout_returns_sky_busy_without_budget_debit() {
    // E12 item 3: pool queue timeout returns sky_busy and leaves the live QueryBudget untouched.
    let limits = IpcListenerLimits {
        max_connections: 32,
        max_in_flight_per_connection: 4,
        max_frame_bytes: 4 * 1024 * 1024,
        queue_timeout_ms: 2_000,
    };
    let mut budget = QueryBudget::new(5);
    let mut conn = match admit_ipc_connection(0, &limits) {
        IpcConnectionAdmission::Accepted(state) => state,
        IpcConnectionAdmission::ClosedBeforeHandshake => panic!("connection must be accepted"),
    };

    // Contraprova: a non-timed-out call succeeds and debits 1 from QueryBudget.
    assert_eq!(
        admit_ipc_call(&mut conn, &mut budget, 1, false, &limits),
        IpcCallAdmission::Admitted
    );
    assert_eq!(budget.remaining(), 4);

    // Queue timeout: returns sky_busy, keeps budget at 4, and leaves connection open.
    match admit_ipc_call(&mut conn, &mut budget, 1, true, &limits) {
        IpcCallAdmission::Busy(error) => {
            assert_eq!(error.error.code, ToolErrorCode::SkyBusy);
        }
        IpcCallAdmission::Admitted => panic!("queue timeout must return sky_busy"),
    }
    assert_eq!(
        budget.remaining(),
        4,
        "pool queue timeout must not debit QueryBudget"
    );
    assert!(conn.is_open());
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
    let exec_id = ExecutionId("exec-pub-1".to_owned());

    // Scenario 1: rename fails twice; 3rd attempt (2nd retry) succeeds and writes final bytes on disk.
    let dir_ok = tempfile::tempdir().expect("tempdir ok");
    let target_rel = "observatory/billing/order.md";
    let target_ok = dir_ok.path().join(target_rel);
    fs::create_dir_all(target_ok.parent().expect("parent")).expect("mkdir");
    fs::write(&target_ok, "# Original\n").expect("seed initial constellation");

    let mut probe_ok = RecordingProbe::new();
    let mut renamer_ok = FailingThenRealRenamer::new(2);
    publish_stage_proposals(
        dir_ok.path(),
        &exec_id,
        target_rel,
        "# Published after 2 retries\n",
        &mut probe_ok,
        &mut renamer_ok,
    )
    .expect("3rd attempt after 2 failures must succeed");
    assert_eq!(
        renamer_ok.attempts, 3,
        "must perform initial attempt plus 2 retries"
    );
    assert_valid_guard_phase_order(&probe_ok.events);
    assert_eq!(
        fs::read_to_string(&target_ok).expect("read final published file"),
        "# Published after 2 retries\n"
    );

    // Scenario 2: rename fails 3 times; fails after exactly 2 retries and leaves disk untouched.
    let dir_fail = tempfile::tempdir().expect("tempdir fail");
    let target_fail = dir_fail.path().join(target_rel);
    fs::create_dir_all(target_fail.parent().expect("parent")).expect("mkdir");
    fs::write(&target_fail, "# Untouched original\n").expect("seed original constellation");

    let mut probe_fail = RecordingProbe::new();
    let mut renamer_fail = FailingThenRealRenamer::new(3);
    let _err = publish_stage_proposals(
        dir_fail.path(),
        &exec_id,
        target_rel,
        "# Should never land\n",
        &mut probe_fail,
        &mut renamer_fail,
    )
    .expect_err("3 consecutive rename failures must abort after 2 retries");
    assert_eq!(
        renamer_fail.attempts, 3,
        "must stop after initial attempt plus exactly 2 retries"
    );
    assert_valid_guard_phase_order(&probe_fail.events);
    assert_eq!(
        fs::read_to_string(&target_fail).expect("read untouched file"),
        "# Untouched original\n",
        "failed publication must leave disk exactly as it was before"
    );
}
