use super::*;
use crate::mediated_writes::{Actor, Author, Liveness, Outcome};
use crate::persistence_service::{ResolveStageFailureRequest, StageFailureDecision};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn prepared() -> Fixture {
    let f = Fixture::new(PulsationStage::Code);
    f.accept(&f.output("advance", Some("shared.md"), "agent\n"))
        .unwrap();
    pin_main(&f);
    f
}
fn pin_main(f: &Fixture) {
    let git = f.workspace.path().join(".git");
    fs::create_dir_all(git.join("refs/heads")).unwrap();
    fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(git.join("refs/heads/main"), "a".repeat(40)).unwrap();
    f.service
        .connection()
        .unwrap()
        .execute("DELETE FROM checkout_bases", [])
        .unwrap();
    f.service
        .pin_checkout(&f.pulse.project_id, &f.pulse.id, true)
        .unwrap();
}
fn change(f: &Fixture) {
    fs::write(
        f.workspace.path().join(".git/refs/heads/main"),
        "b".repeat(40),
    )
    .unwrap();
}
fn retry(f: &Fixture) {
    let db = f.service.connection().unwrap();
    let (checkpoint_id, state_version):(String,u64)=db.query_row("SELECT c.id,c.state_version FROM checkpoints c JOIN stage_failure_requests r ON r.checkpoint_id=c.id WHERE c.pulsation_id=?1 AND c.status='waiting' AND r.error_code='base_changed' AND r.allow_retry=1",[&f.pulse.id],|r|Ok((r.get(0)?,r.get(1)?))).expect("visible base_changed decision");
    assert_eq!(f.state().status, PulsationStatus::Checkpoint);
    f.service
        .resolve_stage_failure(ResolveStageFailureRequest {
            checkpoint_id,
            expected_state_version: state_version,
            decision: StageFailureDecision::RetryStage,
            feedback: None,
        })
        .unwrap();
}
fn other_job(f: &Fixture) {
    let w = tempfile::tempdir().unwrap();
    let p = f
        .service
        .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
            workspace_path: w.path().to_string_lossy().into_owned(),
            preferred_name: None,
        })
        .unwrap()
        .project;
    let other = f
        .service
        .create_pulsation(CreatePulsationRequest {
            project_id: p.id,
            feature_name: "Independent work".into(),
        })
        .unwrap()
        .pulsation;
    let (job, _) = f
        .service
        .claim_next_pending_job()
        .unwrap()
        .expect("another project must progress");
    assert_eq!(job.pulsation_id.as_deref(), Some(other.id.as_str()));
    f.service
        .release_runtime_slot(&PersistenceService::job_slot_token(&job))
        .unwrap();
}
#[test]
fn f1_unpublished_change_recovers_and_retries_without_replaying_code() {
    let f = prepared();
    change(&f);
    f.service.reconcile_publications().unwrap();
    f.service.recover_interrupted_jobs().unwrap();
    assert!(!f.workspace.path().join("shared.md").exists());
    other_job(&f);
    retry(&f);
    f.service.reconcile_publications().unwrap();
    assert_eq!(
        fs::read_to_string(f.workspace.path().join("shared.md")).unwrap(),
        "agent\n"
    );
    assert_eq!(f.count("agent_runs"), 1);
}
#[test]
fn f14_sqlite_full_during_requeue_can_settle_after_space_returns() {
    let f = Fixture::new(PulsationStage::Code);
    let db = f.service.connection().unwrap();
    db.execute_batch(
        "CREATE TABLE disk_probe(payload BLOB);
        CREATE TRIGGER fail_disk_transition BEFORE UPDATE OF status ON jobs
        WHEN OLD.status='running' AND NEW.status='pending' BEGIN
          INSERT INTO disk_probe VALUES(zeroblob(8388608));
        END;",
    )
    .unwrap();
    let _: i64 = db
        .query_row("PRAGMA max_page_count=1", [], |row| row.get(0))
        .unwrap();
    let full = db
        .execute("INSERT INTO disk_probe VALUES(zeroblob(8388608))", [])
        .unwrap_err();
    assert_eq!(
        full.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DiskFull)
    );
    drop(db);
    f.service
        .close_abandoned_claim(&f.job, &PersistenceServiceError::Db(full))
        .unwrap();
    let alerts = f.service.host().disk_alerts();
    assert_eq!(alerts.len(), 1);
    let db = f.service.connection().unwrap();
    assert_eq!(
        db.query_row("SELECT status FROM jobs WHERE id=?1", [&f.job.id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "running"
    );
    let _: i64 = db
        .query_row("PRAGMA max_page_count=100000", [], |row| row.get(0))
        .unwrap();
    db.execute_batch("DROP TRIGGER fail_disk_transition")
        .unwrap();
    drop(db);
    f.service.resolve_volume(&alerts[0].volume, false).unwrap();
    let (retried, _) = f.service.claim_next_pending_job().unwrap().unwrap();
    assert_eq!(retried.id, f.job.id);
    assert_eq!(retried.attempts, f.job.attempts);
    assert_eq!(f.count("stage_failure_requests"), 0);
}

#[test]
fn f14_job_disk_faults_do_not_charge_the_attempt() {
    for diagnostic in [
        PersistenceServiceError::Validation("candidate: write failed (os error 112)".into()),
        PersistenceServiceError::Runtime(
            "rustc: LLVM ERROR: IO failure on output stream: No space left on device".into(),
        ),
        PersistenceServiceError::Db(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
            None,
        )),
    ] {
        let f = Fixture::new(PulsationStage::Code);
        f.service
            .close_abandoned_claim(&f.job, &diagnostic)
            .unwrap();
        f.service
            .release_runtime_slot(&PersistenceService::job_slot_token(&f.job))
            .unwrap();
        let alerts = f.service.host().disk_alerts();
        assert_eq!(alerts.len(), 1, "{diagnostic}");
        assert_eq!(
            alerts[0].paused.as_slice(),
            std::slice::from_ref(&f.pulse.id)
        );
        assert_eq!(f.count("stage_failure_requests"), 0);
        assert!(f.service.claim_next_pending_job().unwrap().is_none());
        f.service.resolve_volume(&alerts[0].volume, false).unwrap();
        let (job, _) = f.service.claim_next_pending_job().unwrap().unwrap();
        assert_eq!(job.id, f.job.id);
        assert_eq!(job.attempts, f.job.attempts);
    }
}

#[test]
fn f14_serial_outbox_replays_the_same_bytes() {
    let f = prepared();
    crate::mediated_writes::atomic::FAIL_NEXT_REPLACE.set(true);
    f.service.reconcile_publications().unwrap();
    let alerts = f.service.host().disk_alerts();
    assert_eq!(alerts.len(), 1);
    assert!(alerts[0].paused.contains(&f.pulse.id));
    assert_eq!(f.count("stage_failure_requests"), 0);
    f.service.resolve_volume(&alerts[0].volume, false).unwrap();
    f.service.reconcile_publications().unwrap();
    assert_eq!(
        fs::read_to_string(f.workspace.path().join("shared.md")).unwrap(),
        "agent\n"
    );
    assert_eq!(f.count("agent_runs"), 1);
}
#[test]
fn f1_retry_after_base_change_respects_external_content() {
    let f = prepared();
    change(&f);
    let path = f.workspace.path().join("shared.md");
    fs::write(&path, "external").unwrap();
    f.service.recover_interrupted_jobs().unwrap();
    retry(&f);
    f.service.reconcile_publications().unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "external");
    assert_eq!(f.count("artifact_publications WHERE state='conflict'"), 1);
}
#[test]
fn f1_final_integration_retries_only_the_approved_publication() {
    let f = Fixture::new(PulsationStage::Integrator);
    f.accept(&f.output("advance", Some("integration.md"), "approved"))
        .unwrap();
    pin_main(&f);
    change(&f);
    f.service
        .apply_hitl_decision(f.decision(HitlDecision::Approve))
        .unwrap();
    retry(&f);
    f.service.reconcile_publications().unwrap();
    assert_eq!(f.state().status, PulsationStatus::Done);
    assert_eq!(f.count("agent_runs"), 1);
    assert_eq!(
        fs::read_to_string(f.workspace.path().join("integration.md")).unwrap(),
        "approved"
    );
}
#[test]
fn f1_released_writer_ends_without_stopping_recovery() {
    let f = prepared();
    let p = &f.pulse.project_id;
    let review = f
        .service
        .release_prompt(p, &f.pulse.id, Liveness::Unknown)
        .unwrap();
    f.service.confirm_release(&review).unwrap();
    f.service.recover_interrupted_jobs().unwrap();
    assert_eq!(f.state().status, PulsationStatus::Failed);
    assert_eq!(
        f.count("artifact_publications WHERE state='cancelled' AND last_error LIKE '%release%'"),
        1
    );
    other_job(&f);
    assert!(!f.workspace.path().join("shared.md").exists());
}
#[test]
fn f1_archived_project_does_not_block_startup() {
    let f = prepared();
    f.service
        .connection()
        .unwrap()
        .execute(
            "UPDATE projects SET is_archived=1 WHERE id=?1",
            [&f.pulse.project_id],
        )
        .unwrap();
    f.service.recover_interrupted_jobs().unwrap();
    assert!(!f.workspace.path().join("shared.md").exists());
    other_job(&f);
}
#[test]
fn f1_stopped_operation_waits_without_starvation() {
    let f = prepared();
    let marker = f.workspace.path().join(".git/MERGE_HEAD");
    fs::write(&marker, "c".repeat(40)).unwrap();
    f.service.recover_interrupted_jobs().unwrap();
    other_job(&f);
    assert!(!f.workspace.path().join("shared.md").exists());
    fs::remove_file(marker).unwrap();
    change(&f);
    f.service.reconcile_publications().unwrap();
    retry(&f);
}
#[test]
fn f2_pending_stage_offers_retry_and_is_claimed() {
    let f = prepared();
    f.service.reconcile_publications().unwrap();
    change(&f);
    assert!(f.service.claim_next_pending_job().unwrap().is_none());
    retry(&f);
    assert_eq!(
        f.service.claim_next_pending_job().unwrap().unwrap().0.kind,
        "run_stage::Test"
    );
}
#[test]
fn f2_restart_rescans_change_before_claim() {
    let f = prepared();
    f.service.reconcile_publications().unwrap();
    change(&f);
    f.service.recover_interrupted_jobs().unwrap();
    retry(&f);
}
#[test]
fn f3_developer_save_after_change_keeps_revision_and_author() {
    use crate::workspace_service::{
        ReadWorkspaceFileRequest, WriteWorkspaceFileAtomicRequest, read_workspace_file,
    };
    let f = prepared();
    f.service.reconcile_publications().unwrap();
    change(&f);
    let path = f.workspace.path().canonicalize().unwrap();
    let read = read_workspace_file(
        &path,
        ReadWorkspaceFileRequest {
            relative_path: "shared.md".into(),
        },
    )
    .unwrap();
    let edit = || WriteWorkspaceFileAtomicRequest {
        relative_path: "shared.md".into(),
        expected_revision: read.revision.clone(),
        content: "developer\n".into(),
    };
    f.service.save_workspace_edit(&path, edit()).unwrap();
    assert!(f.service.save_workspace_edit(&path, edit()).is_err());
    let history = f
        .service
        .write_history(&f.pulse.project_id, &f.pulse.id)
        .unwrap();
    assert_eq!(history.last().unwrap().writer.author, Author::Developer);
    assert_eq!(history.len(), 2);
}
#[tokio::test]
async fn f4_queued_publication_yields_the_supervisor() {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    let f = prepared();
    let p = &f.pulse.project_id;
    let put = |e: &str| {
        let actor = Actor::agent(e, "test", "actor", "1");
        let receipt = f.service.read_for_write(p, &actor, "shared.md").unwrap();
        f.service
            .write_read_version(p, &actor, &receipt, Some("owned"))
            .unwrap()
    };
    f.service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO write_owners VALUES(?1,'shared.md','shared.md','a')",
            [p],
        )
        .unwrap();
    assert!(matches!(put("b"), Outcome::Waiting(_)));
    f.service.finish_writes(p, "a").unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let mut leases: Vec<_> = (0..8).map(|_| f.service.connection().unwrap()).collect();
    for db in &mut leases {
        let counter = count.clone();
        db.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |_: TraceEvent<'_>| {
                counter.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
    }
    drop(leases);
    f.service.process_next_pending_job().await.unwrap();
    let queries = count.load(Ordering::Relaxed);
    assert!(
        (1..100).contains(&queries),
        "scheduler issued {queries} statements"
    );
    assert!(
        !f.service.reconcile_publications_until(None).unwrap(),
        "waiting is not progress"
    );
    other_job(&f);
    fs::write(f.workspace.path().join("shared.md"), "owned").unwrap();
    f.service.finish_writes(p, "b").unwrap();
    f.service.reconcile_publications().unwrap();
    assert_eq!(
        fs::read_to_string(f.workspace.path().join("shared.md")).unwrap(),
        "owned"
    );
    assert_eq!(f.count("artifact_publications WHERE state='conflict'"), 1);
}
