//! A defect that panics inside one node ends that node as a failure and frees its slot.

use tokio_util::sync::CancellationToken;

use super::*;
use crate::persistence_service::CreateProjectRequest;
use crate::pipeline_files::execution::ExecutionTrigger;
use crate::pipeline_files::registry::definition_relative_path;

const ONE_AGENT: &str = "\
schemaVersion: 1
name: One agent
artifactTypes:
  - {name: plan, format: markdown}
agents:
  - {id: plan, instructions: Plan., agent: {transport: cli, backend: codex, model: gpt-5}}
links: []
input: {delivery: [plan], trigger: {kind: manual}}
";

#[tokio::test]
async fn a_node_that_panics_fails_with_the_reason_and_releases_its_slot() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    let service = PersistenceService::initialize(dir.path()).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: root.to_string_lossy().into_owned(),
            name: None,
        })
        .unwrap()
        .project
        .id;
    let path = root.join(definition_relative_path("flow"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, ONE_AGENT).unwrap();
    let sha = service
        .pipeline_definition(&project, "flow")
        .unwrap()
        .unwrap()
        .content_sha256
        .unwrap();
    service.activate_pipeline(&project, "flow", &sha).unwrap();
    let started = service
        .start_pipeline_execution(StartPipelineRequest {
            project_id: project.clone(),
            pipeline_id: "flow".into(),
            branch: None,
            trigger: ExecutionTrigger::Manual,
            origin: JobOrigin::Developer,
            input: Some("Write the guide.".into()),
        })
        .unwrap();
    let StartPipelineOutcome::Started { execution_id, .. } = started else {
        panic!("{started:?}");
    };
    let claim = service.claim_next_pipeline_node().unwrap().expect("claim");
    service.inject_panic("plan");

    service
        .run_pipeline_node(claim, CancellationToken::new())
        .await;

    let view = service.pipeline_execution(&execution_id).unwrap().unwrap();
    let node = &view.nodes[0];
    assert_eq!(node.status, NodeStatus::Failed, "{node:?}");
    assert!(
        node.error
            .as_deref()
            .is_some_and(|error| error.contains("panicked: injected panic in plan")),
        "{node:?}"
    );
    assert_ne!(view.status, ExecutionStatus::Running, "{:?}", view.status);
    let slots: i64 = service
        .connection()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM runtime_slots", [], |row| row.get(0))
        .unwrap();
    assert_eq!(slots, 0);
}
