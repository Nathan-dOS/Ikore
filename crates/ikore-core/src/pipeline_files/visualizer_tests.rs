#![allow(
    clippy::unwrap_used,
    reason = "Visualizer tests drive a temporary project through a checkpoint."
)]

use super::*;
use crate::host::policy::JobOrigin;
use crate::persistence_service::pipeline_engine::NodeAnswer;
use crate::persistence_service::{CheckpointDecision, CheckpointOutcome, CreateProjectRequest};
use crate::pipeline_files::execution::{
    ExecutionTrigger, StartPipelineOutcome, StartPipelineRequest,
};
use crate::pipeline_files::registry::definition_relative_path;

const VISUALIZED: &str = "\
schemaVersion: 1
name: Docs
agents:
  - id: writer
    instructions: Write the docs.
    agent: {transport: cli, backend: codex, model: gpt-5}
    producesSummary: true
    checkpoint:
      visualizer: {transport: cli, backend: claude, model: haiku}
  - {id: publisher, instructions: Publish., agent: {transport: cli, backend: codex, model: gpt-5}}
links:
  - {from: writer, to: publisher, kind: forward}
input: {delivery: [writer], trigger: {kind: manual}}
";

const VALID_TREE: &str = r#"{"schemaVersion": 1, "provenance": "agent_written", "root": [{"kind": "checkpoint_card", "title": "The guide", "tone": "info", "children": [{"kind": "callout", "tone": "ok", "text": "Two sections were added."}]}]}"#;
const TAMPERED_TREE: &str = r#"{"schemaVersion": 1, "provenance": "agent_written", "root": [{"kind": "metric", "label": "Return rounds", "value": "0"}, {"kind": "metric", "label": "Return rounds", "value": "7"}]}"#;

struct Fixture {
    _dir: tempfile::TempDir,
    service: PersistenceService,
    project: String,
}

fn fixture() -> Fixture {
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
    std::fs::write(&path, VISUALIZED).unwrap();
    let sha = service
        .pipeline_definition(&project, "flow")
        .unwrap()
        .unwrap()
        .content_sha256
        .unwrap();
    service.activate_pipeline(&project, "flow", &sha).unwrap();
    Fixture {
        _dir: dir,
        service,
        project,
    }
}

/// The writer delivers; its checkpoint waits with the Visualizer queued.
fn checkpoint(f: &Fixture) -> String {
    let StartPipelineOutcome::Started { .. } = f
        .service
        .start_pipeline_execution(StartPipelineRequest {
            project_id: f.project.clone(),
            pipeline_id: "flow".into(),
            branch: None,
            trigger: ExecutionTrigger::Manual,
            origin: JobOrigin::Developer,
            input: None,
        })
        .unwrap()
    else {
        panic!("starts");
    };
    let writer = f.service.claim_next_pipeline_node().unwrap().unwrap();
    f.service
        .finish_pipeline_node(
            &writer,
            NodeAnswer::Answered {
                raw: "The guide.\nSUMMARY {\"action\":\"wrote the guide\",\"where\":\"docs\",\"next\":\"publish\"}".into(),
                terminal_run_id: None,
            },
            false,
        )
        .unwrap();
    f.service.disk_finished(&writer.slot_token).unwrap();
    let pending = f.service.pending_pipeline_checkpoints(&f.project).unwrap();
    assert_eq!(pending[0].visualizer_state, "queued");
    pending[0].id.clone()
}

#[test]
fn a_valid_tree_is_kept_marked_agent_written_beside_the_host_tree() {
    let f = fixture();
    let id = checkpoint(&f);
    let claim = f.service.claim_checkpoint_visualizer().unwrap().unwrap();
    assert_eq!(claim.checkpoint_id, id);
    let (system, user) = visualizer_prompt(&claim);
    assert!(system.contains("You have no tools"));
    assert!(user.contains("The guide."));
    assert!(
        f.service.claim_checkpoint_visualizer().unwrap().is_none(),
        "one run at a time"
    );
    f.service
        .finish_checkpoint_visualizer(&id, Some(VALID_TREE))
        .unwrap();
    let view = f.service.pipeline_checkpoint(&id).unwrap().unwrap();
    assert_eq!(view.visualizer_state, "ready");
    assert_eq!(
        view.agent_tree.unwrap().provenance,
        TreeProvenance::AgentWritten
    );
    assert_eq!(view.host_tree.provenance, TreeProvenance::Host);
}

#[test]
fn an_invalid_tree_gets_one_more_try_and_is_then_omitted_without_holding_the_checkpoint() {
    let f = fixture();
    let id = checkpoint(&f);
    let _ = f.service.claim_checkpoint_visualizer().unwrap().unwrap();
    f.service
        .finish_checkpoint_visualizer(&id, Some("<html>"))
        .unwrap();
    let again = f.service.claim_checkpoint_visualizer().unwrap().unwrap();
    let (_, user) = visualizer_prompt(&again);
    assert!(user.contains("## Your previous tree was refused"), "{user}");
    f.service
        .finish_checkpoint_visualizer(&id, Some(TAMPERED_TREE))
        .unwrap();
    let view = f.service.pipeline_checkpoint(&id).unwrap().unwrap();
    assert_eq!(view.visualizer_state, "omitted");
    assert!(view.agent_tree.is_none());
    assert!(f.service.claim_checkpoint_visualizer().unwrap().is_none());
    // The developer answers from the host's card all along.
    assert_eq!(
        f.service
            .resolve_pipeline_checkpoint(&id, CheckpointDecision::Approve, "ok")
            .unwrap(),
        CheckpointOutcome::Applied
    );
}

#[test]
fn a_tree_that_contradicts_the_host_or_arrives_late_is_never_kept() {
    let host = crate::persistence_service::pipeline_checkpoints::host_tree(
        crate::persistence_service::CheckpointKind::AgentReview,
        "writer",
        2,
        Vec::new(),
        Some("Done."),
        None,
        None,
    );
    let tampered: ComponentTreeV1 = serde_json::from_str(TAMPERED_TREE).unwrap();
    assert!(refuse_tree(&tampered, &host).is_some());
    // Counts and file lists are the host's facts: the Visualizer never restates them.
    let restated: ComponentTreeV1 = serde_json::from_str(
        r#"{"schemaVersion": 1, "provenance": "agent_written", "root": [{"kind": "file_list", "files": [{"path": "docs/guide.md"}]}]}"#,
    )
    .unwrap();
    assert!(refuse_tree(&restated, &host).unwrap().contains("file_list"));
    let mut forged: ComponentTreeV1 = serde_json::from_str(VALID_TREE).unwrap();
    forged.provenance = TreeProvenance::Host;
    assert!(
        refuse_tree(&forged, &host).is_some(),
        "it cannot pass as the host's"
    );

    // Delayed: the developer approves first; the late answer is dropped.
    let f = fixture();
    let id = checkpoint(&f);
    let _ = f.service.claim_checkpoint_visualizer().unwrap().unwrap();
    f.service
        .resolve_pipeline_checkpoint(&id, CheckpointDecision::Approve, "first")
        .unwrap();
    f.service
        .finish_checkpoint_visualizer(&id, Some(VALID_TREE))
        .unwrap();
    let view = f.service.pipeline_checkpoint(&id).unwrap().unwrap();
    assert!(view.agent_tree.is_none());
    assert_eq!(view.visualizer_state, "omitted");
}

#[test]
fn the_one_line_summary_never_calls_the_visualizer() {
    // The writer's summary line was recorded, and the only Visualizer run is the checkpoint's.
    let f = fixture();
    let id = checkpoint(&f);
    let runs: i64 = f
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_checkpoints WHERE visualizer_state <> 'none'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(runs, 1);
    assert!(f.service.claim_checkpoint_visualizer().unwrap().is_some());
    assert!(f.service.claim_checkpoint_visualizer().unwrap().is_none());
    let _ = id;
}
