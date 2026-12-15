use super::*;
use crate::mediated_writes::{Actor, Outcome};
#[test]
fn f14_custom_git_failure_keeps_the_step_attempt() {
    use crate::persistence_service::custom_pipeline_engine::StepResult;
    let f = fixture();
    let pipe = f.create("Disk full", vec![agent("write")]);
    let id = f
        .service
        .start_custom_pipeline_run(&f.project, &pipe.id)
        .unwrap();
    let claim = f.service.claim_next_automation_step().unwrap().unwrap();
    let error = StepResult::failed("git: There is not enough space on the disk (os error 112)");
    f.service
        .finish_automation_step(&claim, error, false, None)
        .unwrap();
    let alerts = f.service.host().disk_alerts();
    assert_eq!(alerts.len(), 1);
    assert!(alerts[0].paused.contains(&id));
    assert!(f.service.claim_next_automation_step().unwrap().is_none());
    let view = f.service.custom_pipeline_run(&f.project, &id).unwrap();
    assert_eq!(view.status, PipelineRunStatus::Queued);
    assert_eq!(view.step(0).unwrap().status, StepRunStatus::Queued);
    f.service.resolve_volume(&alerts[0].volume, false).unwrap();
    let new = f.service.claim_next_automation_step().unwrap().unwrap();
    assert_eq!(new.run_id, id);
    assert_eq!(new.step_index, claim.step_index);
    assert_eq!(new.attempt, claim.attempt);
}
#[test]
fn f2_queued_automation_parks_and_resumes() {
    let f = fixture();
    let pipe = f.create("Writing", vec![agent("step")]);
    let id = f
        .service
        .start_custom_pipeline_run(&f.project, &pipe.id)
        .unwrap();
    let git = f._workspace.path().join(".git");
    std::fs::create_dir_all(git.join("refs/heads")).unwrap();
    std::fs::write(git.join("HEAD"), "ref: refs/heads/main").unwrap();
    std::fs::write(git.join("refs/heads/main"), "a".repeat(40)).unwrap();
    f.service.pin_checkout(&f.project, &id, true).unwrap();
    std::fs::write(git.join("refs/heads/main"), "b".repeat(40)).unwrap();
    assert!(f.service.claim_next_automation_step().unwrap().is_none());
    let view = f.service.custom_pipeline_run(&f.project, &id).unwrap();
    assert_eq!(view.status, PipelineRunStatus::Interrupted);
    assert!(view.error.as_deref().unwrap().starts_with("base_changed:"));
    assert_eq!(view.step(0).unwrap().status, StepRunStatus::Interrupted);
    f.service
        .resume_custom_pipeline_run(&f.project, &id)
        .unwrap();
    assert!(f.service.claim_next_automation_step().unwrap().is_some());
}
fn write(f: &Fixture, run: &str, path: &str) -> Outcome {
    let a = Actor::agent(run, "agent", "test", "1");
    let r = f.service.read_for_write(&f.project, &a, path).unwrap();
    f.service
        .write_read_version(&f.project, &a, &r, Some("hello"))
        .unwrap()
}
fn terminal(cancel: bool) {
    let f = fixture();
    let pipe = f.create("Paused", vec![gate("step")]);
    let id = f
        .service
        .start_custom_pipeline_run(&f.project, &pipe.id)
        .unwrap();
    assert_eq!(write(&f, &id, "owned.md"), Outcome::Applied);
    f.service.recover_interrupted_jobs().unwrap();
    assert!(!f.service.cleanup_available(&f.project).unwrap());
    assert_eq!(
        f.service.owned_paths(&f.project, &id).unwrap(),
        ["owned.md"]
    );
    f.db()
        .execute(
            "INSERT INTO write_commands(project,execution) VALUES(?1,?2)",
            params![f.project, id],
        )
        .unwrap();
    if cancel {
        f.service
            .cancel_custom_pipeline_run(&f.project, &id)
            .unwrap();
    } else {
        f.service
            .decide_custom_pipeline_gate(DecidePipelineGateRequest {
                project_id: f.project.clone(),
                run_id: id.clone(),
                step_index: 0,
                approve: true,
                note: None,
            })
            .unwrap();
    }
    for table in [
        "write_owners",
        "write_waiters",
        "checkout_bases",
        "write_commands",
    ] {
        let n: i64 = f
            .db()
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE execution=?1"),
                [&id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0, "leaked {table}");
    }
    assert!(f.service.cleanup_available(&f.project).unwrap());
}
#[test]
fn f5_completed_run_frees_all_reservations() {
    terminal(false)
}
#[test]
fn f5_cancelled_run_frees_all_reservations() {
    terminal(true)
}
#[test]
fn f4_cancelled_waiter_does_not_block_next_owner_or_deletion() {
    let f = fixture();
    let pipe = f.create("Waiter", vec![gate("step")]);
    let b = f
        .service
        .start_custom_pipeline_run(&f.project, &pipe.id)
        .unwrap();
    assert_eq!(write(&f, "a", "shared.rs"), Outcome::Applied);
    assert!(matches!(write(&f, &b, "shared.rs"), Outcome::Waiting(_)));
    f.service.finish_writes(&f.project, "a").unwrap();
    f.service
        .cancel_custom_pipeline_run(&f.project, &b)
        .unwrap();
    assert_eq!(write(&f, "c", "shared.rs"), Outcome::Applied);
    f.service.finish_writes(&f.project, "c").unwrap();
    assert!(f.service.cleanup_available(&f.project).unwrap());
    f.service.preview_project_deletion(&f.project).unwrap();
}
