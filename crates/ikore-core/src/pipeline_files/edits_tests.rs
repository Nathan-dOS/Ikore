#![allow(
    clippy::unwrap_used,
    reason = "Live edit tests drive a temporary project through claims and finishes."
)]

use super::*;
use crate::host::policy::JobOrigin;
use crate::persistence_service::CreateProjectRequest;
use crate::persistence_service::pipeline_engine::{NodeAnswer, NodeClaim};
use crate::pipeline_files::execution::{
    ExecutionTrigger, PipelineExecutionView, StartPipelineOutcome, StartPipelineRequest,
};
use crate::pipeline_files::registry::definition_relative_path;

const DIAMOND: &str = "\
schemaVersion: 1
name: Diamond
agents:
  - {id: plan, instructions: Plan., agent: {transport: cli, backend: codex, model: gpt-5}}
  - id: docs
    instructions: Docs.
    agent: {transport: cli, backend: codex, model: gpt-5}
    permissions: {writeFiles: {folders: [docs]}}
  - id: code
    instructions: Code.
    agent: {transport: cli, backend: codex, model: gpt-5}
    permissions: {writeFiles: {folders: [src]}}
  - {id: join, instructions: Join., agent: {transport: cli, backend: codex, model: gpt-5}}
links:
  - {from: plan, to: docs, kind: forward}
  - {from: plan, to: code, kind: forward}
  - {from: docs, to: join, kind: forward}
  - {from: code, to: join, kind: forward}
input: {delivery: [plan], trigger: {kind: manual}}
";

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
    std::fs::write(path, DIAMOND).unwrap();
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

impl Fixture {
    fn start(&self) -> String {
        match self
            .service
            .start_pipeline_execution(StartPipelineRequest {
                project_id: self.project.clone(),
                pipeline_id: "flow".into(),
                branch: None,
                trigger: ExecutionTrigger::Manual,
                origin: JobOrigin::Developer,
                input: None,
            })
            .unwrap()
        {
            StartPipelineOutcome::Started { execution_id, .. } => execution_id,
            other => panic!("{other:?}"),
        }
    }

    fn claim(&self) -> Option<NodeClaim> {
        self.service.claim_next_pipeline_node().unwrap()
    }

    fn answer(&self, claim: &NodeClaim, raw: &str) {
        self.service
            .finish_pipeline_node(
                claim,
                NodeAnswer::Answered {
                    raw: raw.into(),
                    terminal_run_id: None,
                },
                false,
            )
            .unwrap();
        self.service.disk_finished(&claim.slot_token).unwrap();
    }

    fn view(&self, id: &str) -> PipelineExecutionView {
        self.service.pipeline_execution(id).unwrap().unwrap()
    }

    fn block(&self, execution: &str, agent: &str) -> AgentBlockV1 {
        self.view(execution)
            .definition
            .agents
            .into_iter()
            .find(|block| block.id.as_str() == agent)
            .unwrap()
    }

    /// Runs every ready agent of an execution to the end, answering with the agent's id.
    fn drain(&self) {
        while let Some(claim) = self.claim() {
            let answer = format!("{} done.", claim.agent.id);
            self.answer(&claim, &answer);
        }
    }
}

#[test]
fn an_agent_edited_before_it_runs_waits_for_the_save_and_runs_the_edit() {
    let f = fixture();
    let execution = f.start();
    let plan = f.claim().unwrap();
    assert_eq!(
        f.service.begin_node_edit(&execution, "docs").unwrap(),
        NodeEditStart::ThisExecution
    );
    let original = f.block(&execution, "docs");
    // The planner delivers while `docs` is open: `code` starts, `docs` waits (N8).
    f.answer(&plan, "The plan.");
    let code = f.claim().unwrap();
    assert_eq!(code.agent.id.as_str(), "code");
    assert!(
        f.claim().is_none(),
        "the edited agent waits for the edit to end"
    );

    let mut edited = original.clone();
    edited.instructions = "Docs, in British English.".into();
    let NodeEditSaved::ThisExecution { agent_version } = f
        .service
        .save_node_edit(&execution, edited.clone())
        .unwrap()
    else {
        panic!("a waiting agent takes the edit");
    };
    let docs = f.claim().unwrap();
    assert_eq!(docs.agent.instructions, "Docs, in British English.");
    assert_eq!(docs.agent_version, agent_version);
    assert_ne!(
        agent_version,
        crate::pipeline_files::execution::agent_version(&original)
    );
    f.answer(&docs, "Docs done.");
    f.answer(&code, "Code done.");
    f.drain();
    let view = f.view(&execution);
    assert_eq!(view.status, ExecutionStatus::Completed);
    // The history keeps the version each agent ran with (N65).
    assert_eq!(view.node("docs").unwrap().agent_version, agent_version);
}

#[test]
fn cancelling_an_edit_runs_the_original_and_a_second_edit_is_refused() {
    let f = fixture();
    let execution = f.start();
    f.service.begin_node_edit(&execution, "join").unwrap();
    assert!(matches!(
        f.service.begin_node_edit(&execution, "join").unwrap(),
        NodeEditStart::Refused { .. }
    ));
    f.service.cancel_node_edit(&execution, "join").unwrap();
    f.drain();
    let view = f.view(&execution);
    assert_eq!(view.status, ExecutionStatus::Completed);
    assert_eq!(
        view.node("join").unwrap().agent_version,
        crate::pipeline_files::execution::agent_version(&f.block(&execution, "join"))
    );
}

#[test]
fn editing_a_running_agent_never_changes_or_pauses_the_execution() {
    let f = fixture();
    let execution = f.start();
    let plan = f.claim().unwrap();
    assert_eq!(
        f.service.begin_node_edit(&execution, "plan").unwrap(),
        NodeEditStart::OnlyOnRerun { running: true }
    );
    let mut edited = plan.agent.clone();
    edited.instructions = "Plan better.".into();
    assert!(matches!(
        f.service.save_node_edit(&execution, edited).unwrap(),
        NodeEditSaved::OnlyOnRerun { .. }
    ));
    assert_eq!(f.block(&execution, "plan").instructions, "Plan.");
    f.answer(&plan, "The plan.");
    assert_eq!(f.view(&execution).status, ExecutionStatus::Running);
}

#[test]
fn an_edit_that_breaks_the_pipeline_or_its_structure_is_refused_whole() {
    let f = fixture();
    let execution = f.start();
    f.service.begin_node_edit(&execution, "code").unwrap();
    let mut crossing = f.block(&execution, "code");
    crossing.permissions.write_files.folders = vec!["docs/api".into()];
    let NodeEditSaved::Invalid { problems } =
        f.service.save_node_edit(&execution, crossing).unwrap()
    else {
        panic!("two parallel writers of docs/ are refused");
    };
    assert_eq!(
        problems[0].code,
        "pipeline_file.parallel_write_scopes_overlap"
    );
    assert_eq!(
        f.block(&execution, "code").permissions.write_files.folders,
        ["src"]
    );
}

#[test]
fn a_partial_rerun_redoes_the_edited_agent_and_what_follows_and_reuses_the_rest() {
    let f = fixture();
    let execution = f.start();
    f.drain();
    assert_eq!(f.view(&execution).status, ExecutionStatus::Completed);
    let old = f.view(&execution);

    assert!(matches!(
        f.service.begin_node_edit(&execution, "code").unwrap(),
        NodeEditStart::Refused { .. }
    ));
    let rerun = f
        .service
        .rerun_pipeline_execution(&execution, Some("code"))
        .unwrap();
    let view = f.view(&rerun);
    assert_eq!(view.rerun_of.as_deref(), Some(execution.as_str()));
    assert_eq!(view.rerun_from_agent.as_deref(), Some("code"));
    for agent in ["plan", "docs"] {
        let node = view.node(agent).unwrap();
        assert_eq!(node.status, NodeStatus::Reused);
        assert_eq!(node.output_text, old.node(agent).unwrap().output_text);
        assert_eq!(node.agent_version, old.node(agent).unwrap().agent_version);
    }
    assert_eq!(view.node("code").unwrap().status, NodeStatus::Waiting);
    assert_eq!(view.node("join").unwrap().status, NodeStatus::Waiting);
    // `code` starts at once: its inputs come from the reused planner.
    let code = f.claim().unwrap();
    assert_eq!(
        (code.execution_id.as_str(), code.agent.id.as_str()),
        (rerun.as_str(), "code")
    );
    let context = f.service.node_context(&code).unwrap();
    assert!(context.user.contains("plan done."));
    f.answer(&code, "Code again.");
    let join = f.claim().unwrap();
    let context = f.service.node_context(&join).unwrap();
    assert!(context.user.contains("docs done.") && context.user.contains("Code again."));
    f.answer(&join, "Joined again.");
    assert_eq!(f.view(&rerun).status, ExecutionStatus::Completed);

    // A whole re-run starts every agent again.
    let whole = f
        .service
        .rerun_pipeline_execution(&execution, None)
        .unwrap();
    assert!(
        f.view(&whole)
            .nodes
            .iter()
            .all(|node| node.status == NodeStatus::Waiting)
    );
}

#[test]
fn a_rerun_uses_the_edit_saved_for_it() {
    let f = fixture();
    let execution = f.start();
    let plan = f.claim().unwrap();
    f.service.begin_node_edit(&execution, "plan").unwrap();
    let mut edited = plan.agent.clone();
    edited.instructions = "Plan in two steps.".into();
    f.service.save_node_edit(&execution, edited).unwrap();
    f.answer(&plan, "The plan.");
    f.drain();
    let rerun = f
        .service
        .rerun_pipeline_execution(&execution, Some("plan"))
        .unwrap();
    let again = f.claim().unwrap();
    assert_eq!(again.execution_id, rerun);
    assert_eq!(again.agent.instructions, "Plan in two steps.");
    // A pipeline with an active execution queues the re-run behind it.
    let busy = f.start();
    assert_eq!(f.view(&busy).status, ExecutionStatus::Queued);
}
