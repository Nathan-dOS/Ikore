#![allow(
    clippy::unwrap_used,
    reason = "Engine tests drive a temporary project through claims and finishes."
)]

use std::sync::{Arc, Barrier};

use super::*;
use crate::persistence_service::CreateProjectRequest;
use crate::persistence_service::pipeline_loops::LoopActionOutcome;
use crate::pipeline_files::execution::ExecutionTrigger;
use crate::pipeline_files::registry::definition_relative_path;
use ikore_contracts::loop_contract::LoopExhaustedAction;

/// Two branches between a planner and a join: `plan → docs`, `plan → code`, `docs + code → join`.
const DIAMOND: &str = "\
schemaVersion: 1
name: Diamond
artifactTypes:
  - {name: plan, format: markdown}
agents:
  - {id: plan, instructions: Plan., agent: {transport: cli, backend: codex, model: gpt-5}}
  - id: docs
    instructions: Docs.
    agent: {transport: cli, backend: codex, model: gpt-5}
  - id: code
    instructions: Code.
    agent: {transport: cli, backend: codex, model: gpt-5}
  - {id: join, instructions: Join., agent: {transport: cli, backend: codex, model: gpt-5}}
links:
  - {from: plan, to: docs, kind: forward, artifact: plan}
  - {from: plan, to: code, kind: forward}
  - {from: docs, to: join, kind: forward}
  - {from: code, to: join, kind: forward}
input: {delivery: [plan], hiddenFrom: [code], trigger: {kind: manual}}
";

struct Fixture {
    root: std::path::PathBuf,
    service: PersistenceService,
    project: String,
    _dir: tempfile::TempDir,
}

fn fixture(yaml: &str) -> Fixture {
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
    let f = Fixture {
        _dir: dir,
        root,
        service,
        project,
    };
    f.write("flow", yaml);
    let sha = f
        .service
        .pipeline_definition(&f.project, "flow")
        .unwrap()
        .unwrap()
        .content_sha256
        .unwrap();
    f.service
        .activate_pipeline(&f.project, "flow", &sha)
        .unwrap();
    f
}

impl Fixture {
    fn write(&self, id: &str, yaml: &str) {
        let path = self.root.join(definition_relative_path(id));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, yaml).unwrap();
    }

    fn start(&self, trigger: ExecutionTrigger, input: Option<&str>) -> StartPipelineOutcome {
        self.service
            .start_pipeline_execution(StartPipelineRequest {
                project_id: self.project.clone(),
                pipeline_id: "flow".into(),
                branch: None,
                trigger,
                origin: JobOrigin::Developer,
                input: input.map(str::to_owned),
            })
            .unwrap()
    }

    fn started(&self) -> String {
        match self.start(ExecutionTrigger::Manual, Some("Write the guide.")) {
            StartPipelineOutcome::Started { execution_id, .. } => execution_id,
            other => panic!("{other:?}"),
        }
    }

    fn view(&self, id: &str) -> PipelineExecutionView {
        self.service.pipeline_execution(id).unwrap().unwrap()
    }

    fn claim(&self) -> Option<NodeClaim> {
        self.service.claim_next_pipeline_node().unwrap()
    }

    fn finish(&self, claim: &NodeClaim, answer: NodeAnswer) {
        self.service
            .finish_pipeline_node(claim, answer, false)
            .unwrap();
        self.service.disk_finished(&claim.slot_token).unwrap();
    }

    fn answer(&self, claim: &NodeClaim, raw: &str) {
        // In DIAMOND `plan` has a typed and an untyped link: its answer is the JSON object
        // with the artifact and the separate `text` (N15). Plain test answers are wrapped.
        let wrapped;
        let raw = if claim.agent.id.as_str() == "plan"
            && claim.file.name == "Diamond"
            && !raw.trim_start().starts_with('{')
        {
            wrapped = serde_json::json!({"plan": raw, "text": raw}).to_string();
            wrapped.as_str()
        } else {
            raw
        };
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
}

#[test]
fn a_join_waits_for_both_branches_and_each_agent_sees_only_what_was_sent_to_it() {
    let f = fixture(DIAMOND);
    let execution = f.started();
    let plan = f.claim().unwrap();
    assert_eq!(plan.agent.id.as_str(), "plan");
    assert!(f.claim().is_none(), "the branches wait for the planner");
    let context = f.service.node_context(&plan).unwrap();
    assert!(context.user.contains("## Task input"), "{}", context.user);
    f.answer(&plan, "The plan.");

    let first = f.claim().unwrap();
    let second = f.claim().unwrap();
    let mut branches = [first.agent.id.as_str(), second.agent.id.as_str()];
    branches.sort_unstable();
    assert_eq!(branches, ["code", "docs"], "both branches run at once");
    assert!(f.claim().is_none(), "the join waits for both branches");

    // `docs` receives the typed artifact, `code` the plain result, and `code` never sees the
    // input it is hidden from (N3, N15).
    let (docs, code) = if first.agent.id.as_str() == "docs" {
        (&first, &second)
    } else {
        (&second, &first)
    };
    let docs_context = f.service.node_context(docs).unwrap();
    assert!(docs_context.user.contains("## Artifact `plan` from `plan`"));
    assert!(
        docs_context
            .user
            .contains("## Pipeline input (context only")
    );
    let code_context = f.service.node_context(code).unwrap();
    assert!(code_context.user.contains("## Result from `plan`"));
    assert!(!code_context.user.contains("Write the guide."));

    f.answer(docs, "Docs done.");
    assert!(f.claim().is_none(), "one branch is not enough for the join");
    f.answer(code, "Code done.");
    let join = f.claim().unwrap();
    assert_eq!(join.agent.id.as_str(), "join");
    let join_context = f.service.node_context(&join).unwrap();
    assert!(join_context.user.contains("Docs done.") && join_context.user.contains("Code done."));
    assert!(
        !join_context.user.contains("The plan."),
        "the plan was never sent to the join"
    );
    f.answer(&join, "All joined.");

    let view = f.view(&execution);
    assert_eq!(view.status, ExecutionStatus::Completed);
    assert!(
        view.nodes
            .iter()
            .all(|node| node.status == NodeStatus::Completed)
    );
    let no_slots: i64 = f
        .service
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM runtime_slots", [], |row| row.get(0))
        .unwrap();
    assert_eq!(no_slots, 0, "every slot was released");
}

#[test]
fn concurrent_claimers_admit_each_ready_node_once() {
    let f = fixture(DIAMOND);
    f.started();
    let plan = f.claim().unwrap();
    f.answer(&plan, "The plan.");
    let service = f.service.clone();
    let barrier = Arc::new(Barrier::new(4));
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let service = service.clone();
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                service
                    .claim_next_pipeline_node()
                    .unwrap()
                    .map(|claim| claim.agent.id.as_str().to_owned())
            })
        })
        .collect();
    let mut claimed: Vec<String> = handles
        .into_iter()
        .filter_map(|handle| handle.join().unwrap())
        .collect();
    claimed.sort();
    assert_eq!(claimed, ["code", "docs"]);
    let running: i64 = f
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_node_runs WHERE status='running'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(running, 2);
}

#[test]
fn simultaneous_triggers_follow_the_retrigger_policy() {
    // Queue (default): two real concurrent triggers start one execution and queue the other.
    let f = fixture(DIAMOND);
    let service = f.service.clone();
    let project = f.project.clone();
    let barrier = Arc::new(Barrier::new(2));
    let starts: Vec<_> = (0..2)
        .map(|_| {
            let (service, project, barrier) =
                (service.clone(), project.clone(), Arc::clone(&barrier));
            std::thread::spawn(move || {
                barrier.wait();
                service
                    .start_pipeline_execution(StartPipelineRequest {
                        project_id: project,
                        pipeline_id: "flow".into(),
                        branch: None,
                        trigger: ExecutionTrigger::Manual,
                        origin: JobOrigin::Developer,
                        input: None,
                    })
                    .unwrap()
            })
        })
        .collect();
    let mut statuses: Vec<ExecutionStatus> = starts
        .into_iter()
        .map(|handle| match handle.join().unwrap() {
            StartPipelineOutcome::Started { status, .. } => status,
            other => panic!("{other:?}"),
        })
        .collect();
    statuses.sort_by_key(|status| status.as_db());
    assert_eq!(
        statuses,
        [ExecutionStatus::Queued, ExecutionStatus::Running]
    );

    // Cancel previous: the new trigger stops the running one.
    let cancelling = fixture(&DIAMOND.replacen(
        "name: Diamond",
        "name: Diamond\nretrigger: cancel_previous",
        1,
    ));
    let first = cancelling.started();
    let running = cancelling.claim().unwrap();
    let StartPipelineOutcome::Started { cancelled, .. } =
        cancelling.start(ExecutionTrigger::Manual, None)
    else {
        panic!("the second trigger starts");
    };
    assert_eq!(cancelled, vec![first.clone()]);
    // The late answer of the cancelled run hands nothing on.
    cancelling.answer(&running, "Too late.");
    let view = cancelling.view(&first);
    assert_eq!(view.status, ExecutionStatus::Cancelled);
    assert!(view.artifacts.is_empty());

    // Parallel is only possible for a pipeline that writes nothing: here both run.
    let parallel =
        fixture(&DIAMOND.replacen("name: Diamond", "name: Diamond\nretrigger: parallel", 1));
    for _ in 0..2 {
        let StartPipelineOutcome::Started { status, .. } =
            parallel.start(ExecutionTrigger::Manual, None)
        else {
            panic!("parallel starts");
        };
        assert_eq!(status, ExecutionStatus::Running);
    }
}

#[test]
fn a_queued_execution_starts_when_the_previous_one_ends() {
    let f = fixture(DIAMOND);
    let first = f.started();
    let second = f.started();
    assert_eq!(f.view(&second).status, ExecutionStatus::Queued);
    for _ in 0..4 {
        let claim = f.claim().unwrap();
        assert_eq!(claim.execution_id, first, "the queued one waits");
        f.answer(&claim, "Done.");
    }
    assert_eq!(f.view(&first).status, ExecutionStatus::Completed);
    let next = f.claim().unwrap();
    assert_eq!(next.execution_id, second);
}

#[test]
fn an_event_delivered_twice_starts_one_execution() {
    let f = fixture(DIAMOND);
    let trigger = ExecutionTrigger::DefaultEvent {
        key: "outbox-1".into(),
        payload: "{}".into(),
    };
    let StartPipelineOutcome::Started { execution_id, .. } = f.start(trigger.clone(), None) else {
        panic!("first delivery starts");
    };
    assert_eq!(
        f.start(trigger, None),
        StartPipelineOutcome::Duplicate { execution_id }
    );
}

#[test]
fn an_inactive_invalid_or_unconfirmed_definition_never_starts() {
    let f = fixture(DIAMOND);
    // A pull adds an internet grant: nothing starts until the developer confirms.
    f.write(
        "flow",
        &DIAMOND.replacen(
            "  - id: docs\n    instructions: Docs.\n",
            "  - id: docs\n    instructions: Docs.\n    permissions: {internet: true}\n",
            1,
        ),
    );
    assert!(matches!(
        f.start(ExecutionTrigger::Manual, None),
        StartPipelineOutcome::Refused {
            reason: NotRunnable::NeedsConfirmation { .. }
        }
    ));
    // A duplicate key refuses the file whole, even though an earlier revision was approved.
    f.write(
        "flow",
        &DIAMOND.replacen("name: Diamond", "name: Diamond\nname: Again", 1),
    );
    assert!(matches!(
        f.start(ExecutionTrigger::Manual, None),
        StartPipelineOutcome::Refused {
            reason: NotRunnable::Invalid { .. }
        }
    ));
    let count: i64 = f
        .service
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM pipeline_executions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
    // Another branch is read-only.
    f.write("flow", DIAMOND);
    assert!(matches!(
        f.service
            .start_pipeline_execution(StartPipelineRequest {
                project_id: f.project.clone(),
                pipeline_id: "flow".into(),
                branch: Some("other".into()),
                trigger: ExecutionTrigger::Manual,
                origin: JobOrigin::Developer,
                input: None,
            })
            .unwrap(),
        StartPipelineOutcome::Refused {
            reason: NotRunnable::ReadOnlyBranch { .. }
        }
    ));
}

#[test]
fn pause_waits_for_running_agents_and_stop_cancels_them() {
    let f = fixture(DIAMOND);
    let execution = f.started();
    let plan = f.claim().unwrap();
    assert_eq!(
        f.service.pause_pipeline_execution(&execution).unwrap(),
        ExecutionStatus::Running,
        "the running agent finishes its run"
    );
    f.answer(&plan, "The plan.");
    assert_eq!(f.view(&execution).status, ExecutionStatus::Paused);
    assert!(f.claim().is_none(), "no agent starts while paused");
    f.service.resume_pipeline_execution(&execution).unwrap();
    let branch = f.claim().unwrap();
    assert_eq!(
        f.service.stop_pipeline_execution(&execution).unwrap(),
        ExecutionStatus::Cancelled
    );
    f.answer(&branch, "Late.");
    let view = f.view(&execution);
    assert_eq!(view.status, ExecutionStatus::Cancelled);
    assert!(view.finished_at.is_some());
    assert!(f.claim().is_none());
}

#[test]
fn a_crash_interrupts_running_agents_and_resume_runs_them_again() {
    let f = fixture(DIAMOND);
    let execution = f.started();
    let plan = f.claim().unwrap();
    // The app closed with the planner running.
    f.service.recover_pipeline_executions().unwrap();
    let view = f.view(&execution);
    assert_eq!(view.status, ExecutionStatus::Interrupted);
    assert_eq!(view.node("plan").unwrap().status, NodeStatus::Interrupted);
    assert!(f.claim().is_none());
    // The process that was cut answers late: nothing changes.
    f.answer(&plan, "Ghost answer.");
    assert_eq!(
        f.view(&execution).node("plan").unwrap().status,
        NodeStatus::Interrupted
    );
    f.service.resume_pipeline_execution(&execution).unwrap();
    let again = f.claim().unwrap();
    assert_eq!((again.agent.id.as_str(), again.run_index), ("plan", 2));
}

#[test]
fn an_invalid_output_without_a_loop_pauses_and_a_hard_failure_fails() {
    let schema = DIAMOND.replacen(
        "  - {name: plan, format: markdown}",
        "  - {name: plan, format: json, jsonSchema: {type: object, required: [steps]}}",
        1,
    );
    // N41: an invalid output stops at a safe point and calls the developer.
    let f = fixture(&schema);
    let execution = f.started();
    let plan = f.claim().unwrap();
    f.answer(&plan, r#"{"plan": {"wrong": true}, "text": "Plan."}"#);
    let view = f.view(&execution);
    assert_eq!(view.status, ExecutionStatus::Paused);
    assert_eq!(view.node("plan").unwrap().status, NodeStatus::Failed);
    let state = f
        .service
        .pipeline_loops(&execution)
        .unwrap()
        .into_iter()
        .find(|state| state.agent_id == "plan")
        .unwrap();
    assert_eq!(state.state, "exhausted");
    assert!(
        state
            .exhausted_reason
            .unwrap()
            .contains("does not match its schema")
    );

    // A failure the host does not react to fails the execution and cancels the rest.
    let g = fixture(&schema);
    let failed = g.started();
    let plan = g.claim().unwrap();
    g.service
        .finish_pipeline_node(
            &plan,
            g.service
                .react_to_cli_failure(TerminalError::Security("unsafe launch".into())),
            false,
        )
        .unwrap();
    g.service.disk_finished(&plan.slot_token).unwrap();
    let view = g.view(&failed);
    assert_eq!(view.status, ExecutionStatus::Failed);
    assert!(
        view.nodes
            .iter()
            .filter(|node| node.agent_id != "plan")
            .all(|node| node.status == NodeStatus::Cancelled)
    );
}

#[test]
fn the_cli_failure_reactions_drawn_on_the_agent() {
    // Quota: the next run waits for the reset and is not claimed before it (N41).
    let f = fixture(DIAMOND);
    let execution = f.started();
    let plan = f.claim().unwrap();
    let reset = (f.service.clock.now() + chrono::Duration::hours(2)).to_rfc3339();
    let answer = f
        .service
        .react_to_cli_failure(TerminalError::QuotaExhausted {
            backend: "codex".into(),
            window: Some("5h".into()),
            reset_at: Some(reset.clone()),
        });
    f.service
        .finish_pipeline_node(&plan, answer, false)
        .unwrap();
    f.service.disk_finished(&plan.slot_token).unwrap();
    assert_eq!(f.view(&execution).status, ExecutionStatus::Running);
    assert!(f.claim().is_none(), "held until the quota resets");
    let not_before: String = f
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT not_before FROM pipeline_node_waits WHERE reason='quota'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        chrono::DateTime::parse_from_rfc3339(&not_before).unwrap(),
        chrono::DateTime::parse_from_rfc3339(&reset).unwrap()
    );

    // A crash tries once more; a second crash calls the developer.
    let g = fixture(DIAMOND);
    let execution = g.started();
    let first = g.claim().unwrap();
    let crash = || {
        g.service
            .react_to_cli_failure(TerminalError::Process("exit 3".into()))
    };
    g.service
        .finish_pipeline_node(&first, crash(), false)
        .unwrap();
    g.service.disk_finished(&first.slot_token).unwrap();
    let again = g.claim().unwrap();
    assert_eq!((again.agent.id.as_str(), again.run_index), ("plan", 2));
    g.service
        .finish_pipeline_node(&again, crash(), false)
        .unwrap();
    g.service.disk_finished(&again.slot_token).unwrap();
    let view = g.view(&execution);
    assert_eq!(view.status, ExecutionStatus::Paused);
    assert!(g.claim().is_none());

    // A full context, an expired login and a spent time limit call the developer.
    for error in [
        TerminalError::ContextFull("codex".into()),
        TerminalError::AuthRequired("codex".into()),
        TerminalError::Timeout,
    ] {
        assert!(matches!(
            g.service.react_to_cli_failure(error),
            NodeAnswer::NeedsDeveloper { .. }
        ));
    }
}

#[test]
fn the_project_ceiling_reduces_what_an_agent_may_do() {
    let permissions = AgentPermissionsV1 {
        write_files: PathScopeV1 {
            folders: vec!["docs".into()],
            extensions: Vec::new(),
        },
        internet: true,
        ..AgentPermissionsV1::default()
    };
    let (reduced, removed) = apply_ceiling(
        &permissions,
        ProjectAccessCeiling {
            repository_edit: false,
            internet: false,
            ..ProjectAccessCeiling::default()
        },
    );
    assert!(reduced.write_files.folders.is_empty());
    assert!(!reduced.internet);
    assert_eq!(removed, ["writing files", "internet"]);
}

const NOTES: &str = "\
schemaVersion: 1
name: Notes
agents:
  - {id: scribe, instructions: Tidy the note., agent: {transport: cli, backend: codex, model: gpt-5}}
input: {delivery: [scribe], trigger: {kind: manual}}
";

fn record_note_event(f: &Fixture, note: &str) -> bool {
    let db = f.service.connection().unwrap();
    PersistenceService::record_domain_event_in_tx(
        &db,
        &f.project,
        crate::custom_pipelines::DomainEvent::NoteCaptured,
        None,
        Some(note),
        serde_json::json!({"kind": "domain_event", "event": "note_captured", "noteId": note}),
        &now_text(&f.service),
    )
    .unwrap()
}

fn dispatch(f: &Fixture) -> usize {
    f.service.refresh_event_listeners().unwrap();
    f.service.dispatch_domain_triggers().unwrap()
}

fn executions(f: &Fixture) -> i64 {
    f.service
        .connection()
        .unwrap()
        .query_row("SELECT count(*) FROM pipeline_executions", [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn an_external_widening_launches_nothing_until_confirmed_then_runs_once_per_event() {
    let f = fixture(NOTES);
    // A manual pipeline listens to no event.
    assert!(!record_note_event(&f, "n0"));
    // A pull turns it into an automatic one and grants the internet.
    let wider = NOTES
        .replacen(
            "trigger: {kind: manual}",
            "trigger: {kind: domain_event, event: note_captured}",
            1,
        )
        .replacen(
            "instructions: Tidy the note., agent",
            "instructions: Tidy the note., permissions: {internet: true}, agent",
            1,
        );
    f.write("flow", &wider);
    // The registry still holds the approved manual revision: no event is even queued, and a
    // read of the files suspends the pipeline instead of activating the new trigger.
    assert!(!record_note_event(&f, "n1"));
    f.service.scan_pipeline_definitions(&f.project).unwrap();
    assert!(!record_note_event(&f, "n2"));
    assert_eq!(dispatch(&f), 0);
    assert_eq!(
        executions(&f),
        0,
        "zero automatic launches before confirmation"
    );

    let sha = f
        .service
        .pipeline_definition(&f.project, "flow")
        .unwrap()
        .unwrap()
        .content_sha256
        .unwrap();
    f.service
        .activate_pipeline(&f.project, "flow", &sha)
        .unwrap();
    assert!(record_note_event(&f, "n3"));
    assert_eq!(dispatch(&f), 1);
    assert_eq!(dispatch(&f), 0, "a dispatched event never starts twice");
    assert_eq!(executions(&f), 1);
    let (kind, origin): (String, String) = f
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT trigger_kind, origin FROM pipeline_executions",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (kind.as_str(), origin.as_str()),
        ("domain_event", "background")
    );

    // An edit that breaks the file, made after the event was queued, is judged before dispatch.
    assert!(record_note_event(&f, "n4"));
    f.write(
        "flow",
        &wider.replacen("name: Notes", "name: Notes\nname: Twice", 1),
    );
    assert_eq!(dispatch(&f), 0);
    assert_eq!(
        executions(&f),
        1,
        "an invalid revision never runs from the cache"
    );

    // The race: the file widens after the listeners were read and before the dispatcher
    // decides. The dispatch itself reads the file again.
    f.write("flow", &wider);
    f.service.scan_pipeline_definitions(&f.project).unwrap();
    assert!(record_note_event(&f, "n5"));
    f.service.refresh_event_listeners().unwrap();
    f.write(
        "flow",
        &wider.replacen(
            "permissions: {internet: true}",
            "permissions: {internet: true, runCommands: [{executable: cargo, args: [test]}]}",
            1,
        ),
    );
    assert_eq!(f.service.dispatch_domain_triggers().unwrap(), 0);
    assert_eq!(executions(&f), 1, "a widening never runs from the cache");
}

#[test]
fn may_exceed_quota_written_in_the_file_reaches_quota_admission() {
    use crate::host::admission::AdmissionPriority;
    use crate::host::quota_runtime::InMemoryQuotaUsageProvider;
    use crate::terminals::CliBackend;
    let background = |yaml: &str| {
        let f = fixture(yaml);
        let provider = Arc::new(InMemoryQuotaUsageProvider::new());
        provider.set_known(
            CliBackend::Codex,
            crate::host::accounts::PRIMARY_ACCOUNT_ID,
            92.0,
            None,
            None,
        );
        f.service.set_quota_usage_provider(Some(provider));
        let execution = f.started();
        let admitted = f
            .service
            .evaluate_execution_admission(
                &f.project,
                &execution,
                AdmissionPriority::Background,
                Some(CliBackend::Codex),
            )
            .unwrap()
            .is_admitted();
        (f, admitted)
    };
    let (_strict, admitted) = background(DIAMOND);
    assert!(
        !admitted,
        "background work waits above the 90% cap by default"
    );
    let (_free, admitted) =
        background(&DIAMOND.replacen("name: Diamond", "name: Diamond\nmayExceedQuota: true", 1));
    assert!(admitted, "mayExceedQuota in the file lets it start (N106)");
}

#[test]
fn queue_and_cancel_previous_count_an_interrupted_execution() {
    // Queue: an interrupted execution still holds the pipeline; a new trigger waits.
    let f = fixture(DIAMOND);
    let first = f.started();
    let _plan = f.claim().unwrap();
    f.service.recover_pipeline_executions().unwrap();
    assert_eq!(f.view(&first).status, ExecutionStatus::Interrupted);
    let second = f.started();
    assert_eq!(f.view(&second).status, ExecutionStatus::Queued);
    assert_eq!(
        f.service.resume_pipeline_execution(&first).unwrap(),
        ExecutionStatus::Running
    );
    let claim = f.claim().unwrap();
    assert_eq!(claim.execution_id, first, "only the resumed one runs");
    f.answer(&claim, "The plan.");
    for _ in 0..3 {
        let claim = f.claim().unwrap();
        assert_eq!(claim.execution_id, first, "the queued one still waits");
        f.answer(&claim, "Done.");
    }
    assert_eq!(f.view(&first).status, ExecutionStatus::Completed);
    assert_eq!(
        f.claim().unwrap().execution_id,
        second,
        "then the queue moves on"
    );

    // Pausing a queued execution holds it in the queue; resuming never jumps the queue.
    let g = fixture(DIAMOND);
    let running = g.started();
    let queued = g.started();
    assert_eq!(
        g.service.pause_pipeline_execution(&queued).unwrap(),
        ExecutionStatus::Queued
    );
    assert_eq!(
        g.service.resume_pipeline_execution(&queued).unwrap(),
        ExecutionStatus::Queued
    );
    let claim = g.claim().unwrap();
    assert_eq!(claim.execution_id, running);

    // Cancel previous also cancels an interrupted execution.
    let h = fixture(&DIAMOND.replacen(
        "name: Diamond",
        "name: Diamond\nretrigger: cancel_previous",
        1,
    ));
    let old = h.started();
    let _plan = h.claim().unwrap();
    h.service.recover_pipeline_executions().unwrap();
    let StartPipelineOutcome::Started { cancelled, .. } = h.start(ExecutionTrigger::Manual, None)
    else {
        panic!("the new trigger starts");
    };
    assert_eq!(cancelled, vec![old.clone()]);
    assert_eq!(h.view(&old).status, ExecutionStatus::Cancelled);
}

#[test]
fn an_agent_stopped_from_its_terminal_stops_the_execution_and_frees_the_queue() {
    let f = fixture(DIAMOND);
    let first = f.started();
    let second = f.started();
    let plan = f.claim().unwrap();
    f.service
        .finish_pipeline_node(&plan, NodeAnswer::Cancelled, false)
        .unwrap();
    f.service.disk_finished(&plan.slot_token).unwrap();
    let view = f.view(&first);
    assert_eq!(view.status, ExecutionStatus::Cancelled);
    assert!(view.error.unwrap().contains("stopped from its terminal"));
    let next = f.claim().unwrap();
    assert_eq!(next.execution_id, second, "the queue moves on");
}

#[test]
fn a_rerun_needs_an_active_pipeline_and_keeps_the_event() {
    let f = fixture(DIAMOND);
    let StartPipelineOutcome::Started { execution_id, .. } = f.start(
        ExecutionTrigger::DefaultEvent {
            key: "outbox-7".into(),
            payload: r#"{"event":"note_saved","note":"Guide"}"#.into(),
        },
        None,
    ) else {
        panic!("the event starts");
    };
    while let Some(claim) = f.claim() {
        f.answer(&claim, "Done.");
    }
    assert_eq!(f.view(&execution_id).status, ExecutionStatus::Completed);
    let rerun = f
        .service
        .rerun_pipeline_execution(&execution_id, None)
        .unwrap();
    let claim = f.claim().unwrap();
    assert_eq!(claim.execution_id, rerun);
    assert_eq!(claim.trigger_kind, "default_event");
    assert_eq!(
        claim.trigger_payload.as_deref(),
        Some(r#"{"event":"note_saved","note":"Guide"}"#)
    );
    let context = f.service.node_context(&claim).unwrap();
    assert!(context.user.contains("note_saved"), "{}", context.user);
    f.service.stop_pipeline_execution(&rerun).unwrap();
    f.service.disk_finished(&claim.slot_token).unwrap();
    f.service.disable_pipeline(&f.project, "flow").unwrap();
    let refused = f
        .service
        .rerun_pipeline_execution(&execution_id, None)
        .unwrap_err();
    assert!(refused.to_string().contains("not active"), "{refused}");
}

/// An author that writes `src` and whose round is guarded by `tests/**`; its plan goes to a
/// reviewer linked back to it, and the reviewer's verdict feeds a publisher.
const GUARDED: &str = "\
schemaVersion: 1
name: Guarded
artifactTypes:
  - {name: plan, format: json, jsonSchema: {type: object, required: [steps]}}
agents:
  - id: author
    instructions: Write the plan.
    agent: {transport: cli, backend: codex, model: gpt-5}
    permissions: {writeFiles: {folders: [src]}}
    loop:
      enabled: true
      sessionMode: new_session
      triggers: {reviewerRejected: true}
      protectedFiles: {patterns: ['tests/**']}
  - {id: reviewer, instructions: Review., agent: {transport: cli, backend: codex, model: gpt-5}}
  - {id: publisher, instructions: Publish., agent: {transport: cli, backend: codex, model: gpt-5}}
links:
  - {from: author, to: reviewer, kind: forward, artifact: plan}
  - {from: reviewer, to: author, kind: reviewer_returns_to_author}
  - {from: reviewer, to: publisher, kind: forward}
input: {delivery: [author], trigger: {kind: manual}}
";

const REJECT_PLAN: &str = r#"{"verdict": "reject", "summary": "No tests.", "findings": [{"id": "f1", "severity": "blocking", "message": "Run the tests."}]}"#;

fn guarded() -> Fixture {
    let f = fixture(GUARDED);
    std::fs::create_dir_all(f.root.join("tests")).unwrap();
    std::fs::write(f.root.join("tests/check.txt"), "assert fixed").unwrap();
    f
}

/// The author's first answer breaks the artifact, so its next run is a guarded round.
fn guarded_round(f: &Fixture) -> (String, NodeClaim) {
    let execution = f.started();
    let first = f.claim().unwrap();
    f.answer(&first, "Not JSON.");
    let round = f.claim().unwrap();
    assert_eq!(round.run_index, 2);
    assert!(
        f.service.round_guard(&round).unwrap(),
        "the round is guarded"
    );
    (execution, round)
}

#[test]
fn a_round_that_ends_in_a_failure_still_puts_the_protected_files_back() {
    let f = guarded();
    let (execution, round) = guarded_round(&f);
    // The round rewrites the test through a command, then its CLI hangs.
    std::fs::write(f.root.join("tests/check.txt"), "assert nothing").unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let answer = runtime.block_on(
        f.service.judge_pipeline_answer(
            &round,
            f.service
                .react_to_cli_failure(TerminalError::InactivityTimeout),
            &CancellationToken::new(),
        ),
    );
    assert!(matches!(answer, NodeAnswer::Rejected { .. }));
    assert_eq!(
        std::fs::read_to_string(f.root.join("tests/check.txt")).unwrap(),
        "assert fixed"
    );
    let kept = f
        .service
        .round_dir(&execution, &round.node_run_id)
        .join("round/tests/check.txt");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), "assert nothing");
}

#[test]
fn a_round_killed_with_the_app_is_checked_on_recovery_and_resumes_as_the_same_round() {
    let f = guarded();
    let (execution, round) = guarded_round(&f);
    std::fs::write(f.root.join("tests/check.txt"), "assert nothing").unwrap();
    // The app is killed in the middle of the round.
    f.service.recover_pipeline_executions().unwrap();
    assert_eq!(
        std::fs::read_to_string(f.root.join("tests/check.txt")).unwrap(),
        "assert fixed",
        "put back before anything resumes"
    );
    f.service.resume_pipeline_execution(&execution).unwrap();
    let again = f.claim().unwrap();
    assert_eq!((again.agent.id.as_str(), again.run_index), ("author", 3));
    let db = f.service.connection().unwrap();
    assert!(
        crate::persistence_service::pipeline_loops::round_of(&db, &again.node_run_id)
            .unwrap()
            .is_some(),
        "the resumed run is still the round, with its excerpt and its guard"
    );
    drop(db);
    let _ = round;
    assert!(f.service.round_guard(&again).unwrap());
}

#[test]
fn a_developer_edit_saved_in_the_app_during_a_round_is_theirs() {
    let f = guarded();
    let (execution, round) = guarded_round(&f);
    f.service
        .write_developer_file(
            &f.project,
            "tests/check.txt",
            Some("assert fixed"),
            Some("assert fixed and more"),
        )
        .unwrap();
    assert_eq!(
        f.service
            .protect_round(&execution, &f.project, &round.agent, &round.node_run_id),
        None
    );
    assert_eq!(
        std::fs::read_to_string(f.root.join("tests/check.txt")).unwrap(),
        "assert fixed and more"
    );
}

#[test]
fn an_exhausted_reviewer_rejection_holds_what_comes_after_the_reviewer() {
    let f = guarded();
    let execution = f.started();
    for round in 1..=3_u32 {
        let author = f.claim().unwrap();
        assert_eq!(
            (author.agent.id.as_str(), author.run_index),
            ("author", round)
        );
        f.answer(&author, r#"{"steps": ["build"]}"#);
        let reviewer = f.claim().unwrap();
        assert_eq!(reviewer.agent.id.as_str(), "reviewer");
        if round == 2 {
            // Only the latest attempt reaches the reviewer, never the rejected ones too.
            let context = f.service.node_context(&reviewer).unwrap();
            assert_eq!(context.user.matches("## Artifact `plan`").count(), 1);
        }
        f.answer(&reviewer, REJECT_PLAN);
    }
    assert_eq!(f.view(&execution).status, ExecutionStatus::Paused);
    assert!(
        f.claim().is_none(),
        "the publisher never runs on a rejection"
    );
    // The generic resume cannot skip the decision.
    assert!(f.service.resume_pipeline_execution(&execution).is_err());
    f.service
        .resolve_loop_exhausted(
            &execution,
            "author",
            LoopExhaustedAction::MoreRound,
            "m",
            None,
        )
        .unwrap();
    let author = f.claim().unwrap();
    f.answer(&author, r#"{"steps": ["build", "test"]}"#);
    let reviewer = f.claim().unwrap();
    assert_eq!(
        reviewer.agent.id.as_str(),
        "reviewer",
        "the new attempt is reviewed"
    );
    f.answer(
        &reviewer,
        r#"{"verdict": "pass", "summary": "Fine.", "findings": []}"#,
    );
    assert_eq!(f.claim().unwrap().agent.id.as_str(), "publisher");
}

#[test]
fn an_unreadable_verdict_pauses_instead_of_letting_the_work_through() {
    let f = guarded();
    let execution = f.started();
    let author = f.claim().unwrap();
    f.answer(&author, r#"{"steps": ["build"]}"#);
    let reviewer = f.claim().unwrap();
    f.answer(&reviewer, "Looks good to me.");
    assert_eq!(f.view(&execution).status, ExecutionStatus::Paused);
    assert!(f.claim().is_none(), "the publisher waits");
    let state = f
        .service
        .pipeline_loops(&execution)
        .unwrap()
        .into_iter()
        .find(|state| state.agent_id == "reviewer")
        .unwrap();
    assert_eq!(state.state, "exhausted");
    assert!(
        state
            .exhausted_reason
            .unwrap()
            .contains("did not return a verdict")
    );
}

#[test]
fn decisions_after_the_end_are_refused_and_failure_waits_are_bounded() {
    // A stopped execution takes no more decisions.
    let f = guarded();
    let execution = f.started();
    let author = f.claim().unwrap();
    f.finish(
        &author,
        f.service
            .react_to_cli_failure(TerminalError::ContextFull("codex".into())),
    );
    f.service.stop_pipeline_execution(&execution).unwrap();
    assert!(matches!(
        f.service
            .resolve_loop_exhausted(
                &execution,
                "author",
                LoopExhaustedAction::MoreRound,
                "x",
                None
            )
            .unwrap(),
        LoopActionOutcome::Refused { .. }
    ));

    // After a developer pause, "One more round" runs the same work again, without an excerpt.
    let g = guarded();
    let execution = g.started();
    let author = g.claim().unwrap();
    g.finish(
        &author,
        g.service
            .react_to_cli_failure(TerminalError::ContextFull("codex".into())),
    );
    g.service
        .resolve_loop_exhausted(
            &execution,
            "author",
            LoopExhaustedAction::MoreRound,
            "y",
            None,
        )
        .unwrap();
    let again = g.claim().unwrap();
    assert_eq!(again.run_index, 2);
    assert!(
        !g.service
            .node_context(&again)
            .unwrap()
            .user
            .contains("sent back")
    );

    // A crash, a quota wait and another crash: the second crash calls the developer.
    let h = guarded();
    let execution = h.started();
    let first = h.claim().unwrap();
    h.finish(
        &first,
        h.service
            .react_to_cli_failure(TerminalError::Process("exit 3".into())),
    );
    let second = h.claim().unwrap();
    // The quota reset has come: the next run may start at once.
    h.finish(
        &second,
        NodeAnswer::Requeue {
            reason: crate::persistence_service::pipeline_loops::WaitReason::Quota,
            not_before: h.service.clock.now().to_rfc3339(),
            error: "codex quota is exhausted".into(),
            terminal_run_id: None,
        },
    );
    let third = h.claim().unwrap();
    h.finish(
        &third,
        h.service
            .react_to_cli_failure(TerminalError::Process("exit 3".into())),
    );
    assert_eq!(h.view(&execution).status, ExecutionStatus::Paused);
}

#[test]
fn a_question_asked_during_a_round_keeps_the_round_and_its_guard() {
    let f = fixture(&GUARDED.replacen(
        "permissions: {writeFiles: {folders: [src]}}",
        "permissions: {writeFiles: {folders: [src]}, askDeveloper: true}",
        1,
    ));
    std::fs::create_dir_all(f.root.join("tests")).unwrap();
    std::fs::write(f.root.join("tests/check.txt"), "assert fixed").unwrap();
    let (execution, round) = guarded_round(&f);
    // The round's answer is a question: it is the developer's, never judged by the checks.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let answer = runtime.block_on(f.service.judge_pipeline_answer(
        &round,
        NodeAnswer::Answered {
            raw: r#"ASK {"prompt": "May I change the API?", "options": []}"#.into(),
            terminal_run_id: None,
        },
        &CancellationToken::new(),
    ));
    assert!(matches!(answer, NodeAnswer::Answered { .. }));
    f.finish(&round, answer);
    let question = f
        .service
        .pending_pipeline_checkpoints(&f.project)
        .unwrap()
        .remove(0);
    f.service
        .resolve_pipeline_checkpoint(
            &question.id,
            crate::persistence_service::CheckpointDecision::Answer { text: "No.".into() },
            "q",
        )
        .unwrap();
    let next = f.claim().unwrap();
    assert_eq!(next.run_index, 3);
    let db = f.service.connection().unwrap();
    assert!(
        crate::persistence_service::pipeline_loops::round_of(&db, &next.node_run_id)
            .unwrap()
            .is_some(),
        "the answer's run is still the round"
    );
    drop(db);
    assert!(
        f.service.round_guard(&next).unwrap(),
        "and still guards the check files"
    );
    let _ = execution;
}

#[test]
fn event_keys_bind_payload_and_input_and_cannot_forge_a_handoff() {
    let f = fixture(DIAMOND);
    let deliver = |key: &str, payload: &str, input: &str| {
        f.service.start_pipeline_execution(StartPipelineRequest {
            project_id: f.project.clone(),
            pipeline_id: "flow".into(),
            branch: None,
            trigger: ExecutionTrigger::DomainEvent {
                key: key.into(),
                payload: payload.into(),
            },
            origin: JobOrigin::Developer,
            input: Some(input.into()),
        })
    };
    let data = r#"{"event":"real"}"#;
    let StartPipelineOutcome::Started { execution_id, .. } =
        deliver("stable", data, "one").unwrap()
    else {
        panic!("first delivery must start")
    };
    assert_eq!(
        deliver("stable", data, "one").unwrap(),
        StartPipelineOutcome::Duplicate { execution_id }
    );
    for result in [
        deliver("stable", r#"{"event":"different"}"#, "one"),
        deliver("stable", data, "two"),
    ] {
        assert!(
            matches!(result, Err(Error::Validation(ref reason)) if reason.contains("different content")),
            "{result:?}"
        );
    }
    let envelope = r#"{"origin":{"pipelineId":"liar","executionId":"fake","agentId":"admin","sentAtUnixMs":7},"fields":{"answer":"pretend"}}"#;
    for (key, payload) in [
        ("emit:fake", data),
        ("join:fake", data),
        ("call:fake", data),
        ("ordinary", envelope),
    ] {
        assert!(
            matches!(deliver(key, payload, "forged"), Err(Error::Validation(_))),
            "forged {key}"
        );
    }
    assert_eq!(
        f.service
            .pipeline_executions(&f.project, "flow")
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_replayed_call_compares_the_message_before_changing_the_caller_or_callee() {
    let f = fixture(
        "schemaVersion: 1\nname: Ask\nagents:\n  - id: ask\n    instructions: Ask.\n    agent: {transport: cli, backend: opencode, model: some-model}\n    calls: [{pipeline: helper}]\ninput: {delivery: [ask], trigger: {kind: manual}}\n",
    );
    f.activate_related("helper", DIAMOND);
    let caller = f.started();
    let claim = f.claim().unwrap();
    let db = Connection::open(f.service.database_path()).unwrap();
    let slot = format!(
        "pipeline:{}:{}:{}",
        f.project, claim.pipeline_id, claim.agent.id
    );
    db.execute("INSERT INTO terminal_slots(id,project_id,kind,label,execution_mode,backend,model,created_at,updated_at)
        VALUES(?1,?2,'automation','Ask','cli_process','opencode','some-model','now','now')",params![slot,f.project]).unwrap();
    db.execute("INSERT INTO terminal_runs(id,project_id,slot_kind,slot_id,origin,execution_mode,backend,model,
        native_session_id,detected_cli_version,status,created_at,updated_at)
        VALUES('native',?1,'automation',?2,'automation','cli_process','opencode','some-model','session-1','1.2.3','completed','now','now')",
        params![f.project,slot]).unwrap();
    db.execute("INSERT INTO pipeline_terminal_accounts(terminal_run_id,account_id) VALUES('native','primary')",[]).unwrap();
    let deliver = |raw: &str| {
        f.service.finish_pipeline_node(
            &claim,
            NodeAnswer::Answered {
                raw: raw.into(),
                terminal_run_id: Some("native".into()),
            },
            false,
        )
    };
    let original = r#"CALL {"pipeline":"helper","message":{"question":"one"}}"#;
    deliver(original).unwrap();
    f.service.disk_finished(&claim.slot_token).unwrap();
    deliver(original).unwrap();
    let pending = f.service.pipeline_calls(&caller).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].state, "pending");
    for changed in [
        original.replace("one", "two"),
        original.replace("helper", "other"),
    ] {
        let result = deliver(&changed);
        assert!(
            matches!(result, Err(Error::Validation(ref reason)) if reason.contains("different content")),
            "{result:?}"
        );
    }
    assert_eq!(f.view(&caller).status, ExecutionStatus::Running);
    assert_eq!(f.view(&caller).nodes.len(), 2, "only one resume run");
    assert_eq!(
        f.service
            .pipeline_executions(&f.project, "helper")
            .unwrap()
            .len(),
        1
    );
    assert_eq!(f.service.pipeline_calls(&caller).unwrap(), pending);
}

impl Fixture {
    fn activate_related(&self, id: &str, yaml: &str) {
        self.write(id, yaml);
        let sha = self
            .service
            .pipeline_definition(&self.project, id)
            .unwrap()
            .unwrap()
            .content_sha256
            .unwrap();
        self.service
            .activate_pipeline(&self.project, id, &sha)
            .unwrap();
    }
}

#[test]
fn a_delivery_replay_cannot_repeat_a_handoff_or_change_a_waiting_join() {
    use crate::persistence_service::pipeline_calls::execution_ended_in;
    for join in [false, true] {
        let f = fixture(
            "schemaVersion: 1\nname: Source\nagents:\n  - {id: sender, instructions: Send., agent: {transport: cli, backend: codex, model: gpt-5}}\ninput: {delivery: [sender], trigger: {kind: manual}}\noutput:\n  exporters: [sender]\n  message: {fields: [{name: answer, kind: text, required: true}]}\n",
        );
        let trigger = if join {
            "{kind: pipelines, sources: [flow, other], join: {mode: all, deadlineMinutes: 30}}"
        } else {
            "{kind: pipelines, sources: [flow]}"
        };
        f.activate_related("receiver", &DIAMOND.replace("{kind: manual}", trigger));
        let original = f.started();
        f.answer(&f.claim().unwrap(), r#"{"message":{"answer":"first"}}"#);
        assert_eq!(f.view(&original).status, ExecutionStatus::Completed);
        let db = Connection::open(f.service.database_path()).unwrap();
        let effects = || {
            db.query_row(
                "SELECT (SELECT count(*) FROM pipeline_execution_links),
                        (SELECT count(*) FROM pipeline_notifications WHERE kind='pipeline_handoff'),
                        (SELECT count(*) FROM pipeline_join_arrivals WHERE state='waiting'),
                        (SELECT count(*) FROM pipeline_executions WHERE pipeline_id='receiver'),
                        COALESCE((SELECT message_json FROM pipeline_join_arrivals),
                                 (SELECT trigger_payload FROM pipeline_executions WHERE pipeline_id='receiver'))",
                [], |r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,String>(4)?))
            ).unwrap()
        };
        let before = effects();
        assert_eq!(
            (before.0, before.1, before.2, before.3),
            if join { (0, 0, 1, 0) } else { (1, 1, 0, 1) }
        );
        assert!(before.4.contains("first"));
        let deliver = || {
            execution_ended_in(
                &db,
                &original,
                ExecutionStatus::Completed,
                "2031-02-01T01:01:00Z",
            )
        };
        deliver().unwrap();
        assert_eq!(
            effects(),
            before,
            "the original delivery owns its timestamp and only notification"
        );
        db.execute(
            "UPDATE pipeline_exports SET fields_json=?2 WHERE execution_id=?1",
            params![original, r#"{"answer":"changed"}"#],
        )
        .unwrap();
        let changed = deliver();
        assert!(
            matches!(changed,Err(Error::Validation(ref reason)) if reason.contains("different content")),
            "join={join}: {changed:?}"
        );
        assert_eq!(effects(), before);
    }
}

#[test]
fn n111_a_missing_session_stops_before_the_helper_is_started() {
    let f = fixture(
        "schemaVersion: 1\nname: Ask\nagents:\n  - id: ask\n    instructions: Ask.\n    agent: {transport: cli, backend: opencode, model: some-model}\n    calls: [{pipeline: helper}]\ninput: {delivery: [ask], trigger: {kind: manual}}\n",
    );
    f.activate_related("helper", DIAMOND);
    let caller = f.started();
    let claim = f.claim().unwrap();
    f.service
        .finish_pipeline_node(
            &claim,
            NodeAnswer::Answered {
                raw: r#"CALL {"pipeline":"helper","message":{"question":"one"}}"#.into(),
                terminal_run_id: None,
            },
            false,
        )
        .unwrap();
    f.service.disk_finished(&claim.slot_token).unwrap();
    assert!(f.service.pipeline_calls(&caller).unwrap().is_empty());
    assert!(
        f.service
            .pipeline_executions(&f.project, "helper")
            .unwrap()
            .is_empty()
    );
    assert_eq!(f.view(&caller).status, ExecutionStatus::Paused);
}

#[test]
fn n72_consultation_ignores_persisted_agent_permission_overrides() {
    let f = fixture(
        "schemaVersion: 1\nname: Consult\nartifactTypes:\n  - {name: risk, format: json}\nagents:\n  - {id: asker, instructions: Ask., agent: {transport: cli, backend: opencode, model: opencode/m}, permissions: {consultAgents: [specialist]}}\n  - {id: specialist, instructions: Answer., agent: {transport: cli, backend: codex, model: gpt-5}}\nlinks:\n  - {from: asker, to: specialist, kind: forward}\ninput: {delivery: [asker], trigger: {kind: manual}}\n",
    );
    // Persist broad tool overrides for `specialist` via the real host API.
    for (kind, scope) in [
        (
            crate::host::permissions::PermissionOverrideKind::ReadFolder,
            "src",
        ),
        (
            crate::host::permissions::PermissionOverrideKind::WriteFolder,
            "src",
        ),
        (
            crate::host::permissions::PermissionOverrideKind::RunCommand,
            "cargo test",
        ),
        (
            crate::host::permissions::PermissionOverrideKind::Internet,
            "true",
        ),
    ] {
        f.service
            .apply_permission_override(
                &crate::host::permissions::PermissionGrantActor::Developer,
                &f.project,
                "specialist",
                kind,
                scope,
            )
            .unwrap();
    }
    let caller = f.started();
    let claim = f.claim().unwrap();
    // Seed a resumable native terminal run so the consultation can be placed.
    let run_id = "run-consult-override";
    {
        let db = f.service.connection().unwrap();
        let slot = crate::persistence_service::pipeline_calls::slot_id(&claim);
        db.execute(
            "INSERT INTO terminal_slots(id, project_id, kind, label, execution_mode, backend, model, created_at, updated_at)
             VALUES(?1, ?2, 'automation', 'Consult', 'cli_process', 'opencode', 'opencode/m', '2026-12-20T00:00:00Z', '2026-12-20T00:00:00Z')",
            params![&slot, &f.project],
        )
        .unwrap();
        db.execute(
            "INSERT INTO terminal_runs(id, project_id, slot_kind, slot_id, origin, execution_mode,
                 backend, model, native_session_id, detected_cli_version, status, created_at, updated_at)
             VALUES(?1, ?2, 'automation', ?3, 'automation', 'cli_process',
                 'opencode', 'opencode/m', 'sess-1', '1.2.3', 'completed', '2026-12-20T00:00:00Z', '2026-12-20T00:00:00Z')",
            params![run_id, &f.project, &slot],
        )
        .unwrap();
        db.execute(
            "INSERT INTO pipeline_terminal_accounts(terminal_run_id, account_id) VALUES(?1, 'primary')",
            [run_id],
        )
        .unwrap();
    }
    f.service
        .finish_pipeline_node(
            &claim,
            NodeAnswer::Answered {
                raw: r#"CALL {"agent":"specialist","artifact":"risk","question":"Is it safe?"}"#
                    .into(),
                terminal_run_id: Some(run_id.into()),
            },
            false,
        )
        .unwrap();
    f.service.disk_finished(&claim.slot_token).unwrap();
    let child_claim = f.claim().unwrap();
    assert_eq!(child_claim.consultation_recipient.as_deref(), Some("asker"));
    let context = f.service.node_context(&child_claim).unwrap();
    assert_eq!(
        context.permissions,
        ikore_contracts::pipeline_file::AgentPermissionsV1::default(),
        "a private N72 consultation must never inherit persisted permission overrides"
    );
    assert!(
        !context.system.contains("read_file"),
        "consultation prompt must not advertise host toolbox tools: {}",
        context.system
    );
    f.service.disk_finished(&child_claim.slot_token).unwrap();
    let _ = caller;
}
