//! A panic inside a brownfield batch ends that job as a failure with its reason.

use tokio_util::sync::CancellationToken;

use super::*;
use crate::persistence_service::CreateProjectRequest;

#[tokio::test]
async fn a_mapping_batch_that_panics_fails_the_job_with_the_reason() {
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(workspace.path().join("lib.rs"), "pub fn one() {}\n").unwrap();
    let service = PersistenceService::initialize(data.path()).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: workspace.path().to_string_lossy().into_owned(),
            name: Some("Panic".into()),
        })
        .unwrap()
        .project
        .id;
    service
        .set_brownfield_onboarding_consent(&project, true)
        .unwrap();
    service.enqueue_brownfield_mapping(&project).unwrap();
    service.inject_panic("brownfield_map");

    let error = service
        .process_brownfield_mapping(&CancellationToken::new())
        .await
        .expect_err("the panic is reported as the job's error");
    assert!(
        error.to_string().contains("panicked: injected panic in"),
        "{error}"
    );
    let db = service.connection().unwrap();
    let (status, last_error): (String, Option<String>) = db
        .query_row(
            "SELECT status,last_error FROM jobs WHERE project_id=?1 AND kind='brownfield_map'",
            [&project],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(status, "failed", "{last_error:?}");
}
