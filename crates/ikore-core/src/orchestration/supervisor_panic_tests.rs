//! A panic inside one stage job ends that job as a failure and leaves no reservation behind.

use crate::persistence_service::CancelPulsationJobsRequest;
use crate::persistence_service::CreatePulsationRequest;
use crate::persistence_service::PersistenceService;
use crate::persistence_service::PulsationStage;
use crate::persistence_service::serial::tests::Fixture;
use rusqlite::params;

#[tokio::test]
async fn a_stage_job_that_panics_is_closed_with_the_reason_and_releases_its_slot() {
    let f = Fixture::new(PulsationStage::Specification);
    f.service
        .cancel_pulsation_jobs(CancelPulsationJobsRequest {
            pulsation_id: f.pulse.id.clone(),
        })
        .unwrap();
    f.service
        .release_runtime_slot(&PersistenceService::job_slot_token(&f.job))
        .unwrap();
    let next = f
        .service
        .create_pulsation(CreatePulsationRequest {
            project_id: f.pulse.project_id.clone(),
            feature_name: "Next task".into(),
        })
        .unwrap()
        .pulsation;
    let kind = format!("run_stage::{}", PulsationStage::Specification.as_db_value());
    {
        let db = f.service.connection().unwrap();
        db.execute(
            "UPDATE pulsations SET stage=?2 WHERE id=?1",
            params![next.id, PulsationStage::Specification.as_db_value()],
        )
        .unwrap();
        db.execute(
            "UPDATE jobs SET kind=?2 WHERE pulsation_id=?1",
            params![next.id, kind],
        )
        .unwrap();
    }
    f.service.inject_panic(&kind);

    let outcome = f.service.process_next_pending_job().await;

    let error = outcome.expect_err("the panic is reported as the job's error");
    assert!(
        error.to_string().contains("panicked: injected panic in"),
        "{error}"
    );
    assert_eq!(f.count("runtime_slots"), 0);
    let db = f.service.connection().unwrap();
    let (status, last_error): (String, Option<String>) = db
        .query_row(
            "SELECT status,last_error FROM jobs WHERE pulsation_id=?1",
            [&next.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_ne!(status, "running", "{last_error:?}");
    let running_agents: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM agent_runs a JOIN jobs j ON j.id=a.job_id
              WHERE j.pulsation_id=?1 AND a.status='running'",
            [&next.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(running_agents, 0);
}
