#![allow(
    clippy::unwrap_used,
    reason = "Checkpoint tests drive a temporary project through claims, answers and decisions."
)]

use std::sync::{Arc, Barrier, Mutex};

use chrono::{DateTime, Duration, TimeZone, Utc};
use ikore_contracts::component_tree::{ComponentV1, TreeProfile};

use super::*;
use crate::host::policy::JobOrigin;
use crate::llm::{Clock, JitterSource};
use crate::persistence_service::CreateProjectRequest;
use crate::persistence_service::pipeline_engine::{NodeAnswer, NodeClaim};
use crate::pipeline_files::execution::{
    ExecutionTrigger, PipelineExecutionView, StartPipelineOutcome, StartPipelineRequest,
};
use crate::pipeline_files::registry::definition_relative_path;

/// A writer with a checkpoint, followed by a publisher.
const REVIEWED: &str = "\
schemaVersion: 1
name: Docs
agents:
  - id: writer
    instructions: Write the docs.
    agent: {transport: cli, backend: codex, model: gpt-5}
    checkpoint: {}
  - {id: publisher, instructions: Publish., agent: {transport: cli, backend: codex, model: gpt-5}}
links:
  - {from: writer, to: publisher, kind: forward}
input: {delivery: [writer], trigger: {kind: manual}}
";

struct TestClock(Mutex<DateTime<Utc>>);
impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}
struct ZeroJitter;
impl JitterSource for ZeroJitter {
    fn factor(&self, _key: &str, _attempt: u32) -> f64 {
        0.0
    }
}
struct NullSink;
impl crate::llm::LlmEventSink for NullSink {
    fn emit(&self, _envelope: &crate::llm::LlmEventEnvelope) {}
}
struct NullEmbedding;
impl crate::embedding_service::EmbeddingGateway for NullEmbedding {
    fn embed<'a>(
        &'a self,
        _model: &'a str,
        _prompt: &'a str,
    ) -> crate::embedding_service::EmbeddingFuture<'a> {
        Box::pin(async { Ok(vec![0.0; 4]) })
    }
}
struct NullCreds;
impl crate::llm::CredentialStore for NullCreds {
    fn get(&self, _credential_ref: &str) -> Result<Option<String>, crate::llm::LlmError> {
        Ok(None)
    }
    fn set(&self, _credential_ref: &str, _secret: &str) -> Result<(), crate::llm::LlmError> {
        Ok(())
    }
    fn delete(&self, _credential_ref: &str) -> Result<bool, crate::llm::LlmError> {
        Ok(false)
    }
}

struct Fixture {
    clock: Arc<TestClock>,
    service: PersistenceService,
    project: String,
    dir: tempfile::TempDir,
}

fn open(dir: &std::path::Path, clock: Arc<TestClock>) -> PersistenceService {
    PersistenceService::initialize_with_dependencies(
        dir,
        Arc::new(NullSink),
        Arc::new(NullCreds),
        Arc::new(NullEmbedding),
        clock,
        Arc::new(ZeroJitter),
        reqwest::Client::new(),
    )
    .unwrap()
}

fn fixture(yaml: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    let clock = Arc::new(TestClock(Mutex::new(
        Utc.timestamp_opt(1_800_000_000, 0).single().unwrap(),
    )));
    let service = open(dir.path(), Arc::clone(&clock));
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
    std::fs::write(&path, yaml).unwrap();
    let sha = service
        .pipeline_definition(&project, "flow")
        .unwrap()
        .unwrap()
        .content_sha256
        .unwrap();
    service.activate_pipeline(&project, "flow", &sha).unwrap();
    Fixture {
        dir,
        clock,
        service,
        project,
    }
}

impl Fixture {
    fn started(&self) -> String {
        match self
            .service
            .start_pipeline_execution(StartPipelineRequest {
                project_id: self.project.clone(),
                pipeline_id: "flow".into(),
                branch: None,
                trigger: ExecutionTrigger::Manual,
                origin: JobOrigin::Developer,
                input: Some("Write the guide.".into()),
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

    fn pending(&self) -> Vec<PipelineCheckpointView> {
        self.service
            .pending_pipeline_checkpoints(&self.project)
            .unwrap()
    }

    fn advance(&self, minutes: i64) {
        *self.clock.0.lock().unwrap() += Duration::minutes(minutes);
    }
}

/// The writer delivers and its checkpoint waits.
fn at_checkpoint(f: &Fixture) -> (String, PipelineCheckpointView) {
    let execution = f.started();
    let writer = f.claim().unwrap();
    f.answer(&writer, "The guide is written.");
    let mut pending = f.pending();
    assert_eq!(pending.len(), 1);
    (execution, pending.remove(0))
}

#[test]
fn a_checkpoint_is_written_with_the_delivery_and_holds_what_comes_after() {
    let f = fixture(REVIEWED);
    let (execution, checkpoint) = at_checkpoint(&f);
    assert_eq!(checkpoint.kind, CheckpointKind::AgentReview);
    assert_eq!(checkpoint.state, "pending");
    // The host's own presentation is there at once and valid (N228).
    assert!(
        checkpoint
            .host_tree
            .validate(TreeProfile::CheckpointReview)
            .is_empty()
    );
    assert!(matches!(
        &checkpoint.host_tree.root[0],
        ComponentV1::CheckpointCard { children, .. }
            if children.iter().any(|child| matches!(child, ComponentV1::Metric { label, .. } if label == "Return rounds"))
    ));
    assert!(f.claim().is_none(), "the publisher waits for the developer");
    // Only what comes after the checkpoint waits; the execution itself is not paused.
    assert_eq!(f.view(&execution).status, ExecutionStatus::Running);
    assert!(f.service.resume_pipeline_execution(&execution).is_err());
    assert_eq!(
        f.service
            .resolve_pipeline_checkpoint(&checkpoint.id, CheckpointDecision::Approve, "a1")
            .unwrap(),
        CheckpointOutcome::Applied
    );
    // The same command again changes nothing; another answer comes too late.
    assert!(matches!(
        f.service
            .resolve_pipeline_checkpoint(&checkpoint.id, CheckpointDecision::Approve, "a1")
            .unwrap(),
        CheckpointOutcome::Duplicate { .. }
    ));
    assert!(matches!(
        f.service
            .resolve_pipeline_checkpoint(&checkpoint.id, CheckpointDecision::Stop, "s1")
            .unwrap(),
        CheckpointOutcome::Refused { .. }
    ));
    let publisher = f.claim().unwrap();
    assert_eq!(publisher.agent.id.as_str(), "publisher");
    let created: i64 = f
        .service
        .pipeline_notifications(&f.project, 0)
        .unwrap()
        .iter()
        .filter(|event| event.kind == "checkpoint_created" && !event.silent)
        .count() as i64;
    assert_eq!(created, 1);
}

#[test]
fn a_pending_checkpoint_survives_the_app_dying_and_the_first_answer_wins() {
    let f = fixture(REVIEWED);
    let (execution, checkpoint) = at_checkpoint(&f);
    // The execution holds a file while it waits (N35).
    f.service
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO write_owners(project, path_key, path, execution) VALUES(?1, 'docs/guide.md', 'docs/guide.md', ?2)",
            params![f.project, execution],
        )
        .unwrap();
    // The app is killed: a new process opens the same data and recovers.
    let reopened = open(f.dir.path(), Arc::clone(&f.clock));
    reopened.recover_pipeline_executions().unwrap();
    let after = reopened.pending_pipeline_checkpoints(&f.project).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, checkpoint.id);
    assert_eq!(after[0].files_held, ["docs/guide.md"]);
    // Two connections answer at once: exactly one wins.
    let barrier = Arc::new(Barrier::new(2));
    let answers: Vec<CheckpointOutcome> = [
        (CheckpointDecision::Approve, "first"),
        (CheckpointDecision::Stop, "second"),
    ]
    .into_iter()
    .map(|(decision, command)| {
        let service = reopened.clone();
        let barrier = Arc::clone(&barrier);
        let id = checkpoint.id.clone();
        std::thread::spawn(move || {
            barrier.wait();
            service
                .resolve_pipeline_checkpoint(&id, decision, command)
                .unwrap()
        })
    })
    .collect::<Vec<_>>()
    .into_iter()
    .map(|handle| handle.join().unwrap())
    .collect();
    assert_eq!(
        answers
            .iter()
            .filter(|outcome| **outcome == CheckpointOutcome::Applied)
            .count(),
        1,
        "{answers:?}"
    );
    assert!(
        reopened
            .pending_pipeline_checkpoints(&f.project)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn an_adjustment_sends_only_the_unsent_line_notes_and_the_general_note() {
    let f = fixture(REVIEWED);
    let (_execution, checkpoint) = at_checkpoint(&f);
    let first = f
        .service
        .add_checkpoint_note(
            &checkpoint.id,
            "docs/guide.md",
            3,
            3,
            "## Setup",
            "Say which OS.",
        )
        .unwrap();
    f.service
        .add_checkpoint_note(
            &checkpoint.id,
            "docs/guide.md",
            10,
            12,
            "cargo run",
            "Use --release.",
        )
        .unwrap();
    f.service
        .resolve_pipeline_checkpoint(
            &checkpoint.id,
            CheckpointDecision::RequestAdjustment {
                note: "Shorter, please.".into(),
            },
            "adj-1",
        )
        .unwrap();
    let again = f.claim().unwrap();
    assert_eq!((again.agent.id.as_str(), again.run_index), ("writer", 2));
    let context = f.service.node_context(&again).unwrap();
    assert!(
        context
            .user
            .contains("## The developer asked for an adjustment")
    );
    assert!(context.user.contains("Shorter, please."));
    assert!(
        context.user.contains("`docs/guide.md` line 3"),
        "{}",
        context.user
    );
    assert!(context.user.contains("lines 10-12"));
    f.answer(&again, "A shorter guide.");
    // At the next checkpoint the developer edits one sent note: only it and the new general
    // note go back.
    let next = f.pending().remove(0);
    assert!(
        f.service
            .checkpoint_notes(&next.id)
            .unwrap()
            .iter()
            .all(|note| note.sent)
    );
    f.service
        .edit_checkpoint_note(&first, "Say which OS, and its version.")
        .unwrap();
    f.service
        .resolve_pipeline_checkpoint(
            &next.id,
            CheckpointDecision::RequestAdjustment {
                note: "Almost there.".into(),
            },
            "adj-2",
        )
        .unwrap();
    let third = f.claim().unwrap();
    let context = f.service.node_context(&third).unwrap();
    assert!(context.user.contains("its version"));
    assert!(context.user.contains("Almost there."));
    assert!(
        !context.user.contains("Use --release."),
        "a sent note is not sent twice"
    );
    assert!(!context.user.contains("Shorter, please."));
}

#[test]
fn edit_and_approve_hands_the_developer_result_on() {
    let f = fixture(REVIEWED);
    let (_execution, checkpoint) = at_checkpoint(&f);
    f.service
        .resolve_pipeline_checkpoint(
            &checkpoint.id,
            CheckpointDecision::EditAndApprove {
                output: "The guide, fixed by hand.".into(),
            },
            "e1",
        )
        .unwrap();
    let publisher = f.claim().unwrap();
    let context = f.service.node_context(&publisher).unwrap();
    assert!(context.user.contains("fixed by hand"));
    assert!(!context.user.contains("The guide is written."));
}

#[test]
fn an_agent_question_waits_for_the_answer_and_its_next_run_gets_it() {
    let f = fixture(&REVIEWED.replacen(
        "    checkpoint: {}\n",
        "    permissions: {askDeveloper: true}\n",
        1,
    ));
    let execution = f.started();
    let writer = f.claim().unwrap();
    assert!(
        f.service
            .node_context(&writer)
            .unwrap()
            .system
            .contains("ASK {"),
        "the agent is told how to ask"
    );
    f.answer(
        &writer,
        r#"ASK {"prompt": "Which audience?", "options": [{"label": "Beginners"}, {"label": "Experts", "recommended": true}]}"#,
    );
    let question = f.pending().remove(0);
    assert_eq!(question.kind, CheckpointKind::Question);
    let card = match &question.host_tree.root[0] {
        ComponentV1::CheckpointCard { children, .. } => children
            .iter()
            .find_map(|child| match child {
                ComponentV1::QuestionCard { options, .. } => Some(options.clone()),
                _ => None,
            })
            .unwrap(),
        other => panic!("{other:?}"),
    };
    assert_eq!(card[0].label, "Experts", "the recommended suggestion first");
    assert!(f.claim().is_none(), "nothing runs while the question waits");
    assert!(matches!(
        f.service
            .resolve_pipeline_checkpoint(&question.id, CheckpointDecision::Approve, "x")
            .unwrap(),
        CheckpointOutcome::Refused { .. }
    ));
    f.service
        .resolve_pipeline_checkpoint(
            &question.id,
            CheckpointDecision::Answer {
                text: "Experts, with links to the API.".into(),
            },
            "q1",
        )
        .unwrap();
    let again = f.claim().unwrap();
    assert_eq!(again.run_index, 2);
    let context = f.service.node_context(&again).unwrap();
    assert!(context.user.contains("You asked: Which audience?"));
    assert!(context.user.contains("Experts, with links to the API."));
    let _ = execution;
}

#[test]
fn reminders_come_at_thirty_minutes_and_four_hours_and_never_again() {
    let f = fixture(REVIEWED);
    let (execution, _checkpoint) = at_checkpoint(&f);
    // It holds a file another execution waits for.
    let db = f.service.connection().unwrap();
    db.execute(
        "INSERT INTO write_owners(project, path_key, path, execution) VALUES(?1, 'docs/guide.md', 'docs/guide.md', ?2)",
        params![f.project, execution],
    )
    .unwrap();
    db.execute(
        "INSERT INTO write_waiters(project, execution, paths, paused, blockers) VALUES(?1, 'other-run', '[\"docs/guide.md\"]', 0, ?2)",
        params![f.project, serde_json::json!([execution]).to_string()],
    )
    .unwrap();
    drop(db);
    let waiting = |f: &Fixture| {
        f.service
            .pipeline_notifications(&f.project, 0)
            .unwrap()
            .into_iter()
            .filter(|event| event.kind == "checkpoint_waiting")
            .collect::<Vec<_>>()
    };
    f.advance(29);
    assert_eq!(f.service.tick_checkpoint_reminders().unwrap(), 0);
    f.advance(1);
    assert_eq!(f.service.tick_checkpoint_reminders().unwrap(), 1);
    assert_eq!(f.service.tick_checkpoint_reminders().unwrap(), 0, "once");
    let first = waiting(&f);
    assert!(
        first[0]
            .text
            .contains("waited 30 min and holds 1 file(s); 1 execution(s) wait for them"),
        "{}",
        first[0].text
    );
    // A restart does not repeat it.
    let reopened = open(f.dir.path(), Arc::clone(&f.clock));
    assert_eq!(reopened.tick_checkpoint_reminders().unwrap(), 0);
    f.advance(210);
    assert_eq!(reopened.tick_checkpoint_reminders().unwrap(), 1);
    f.advance(24 * 60);
    assert_eq!(
        reopened.tick_checkpoint_reminders().unwrap(),
        0,
        "never more than two"
    );
    let all = waiting(&f);
    assert_eq!(all.len(), 2);
    assert!(all[1].text.contains("waited 4 h"));
}

#[test]
fn a_silent_pipeline_records_its_events_silent_and_stop_ends_its_checkpoint() {
    let f = fixture(&REVIEWED.replacen("name: Docs\n", "name: Docs\nsilent: true\n", 1));
    let (execution, checkpoint) = at_checkpoint(&f);
    let events = f.service.pipeline_notifications(&f.project, 0).unwrap();
    assert!(!events.is_empty());
    assert!(events.iter().all(|event| event.silent));
    f.service
        .resolve_pipeline_checkpoint(&checkpoint.id, CheckpointDecision::Stop, "stop")
        .unwrap();
    assert_eq!(f.view(&execution).status, ExecutionStatus::Cancelled);
    assert!(f.pending().is_empty());
}

#[test]
fn a_loop_pause_is_a_checkpoint_answered_through_the_loop() {
    let f = fixture(
        "\
schemaVersion: 1
name: Plan
artifactTypes:
  - {name: plan, format: json, jsonSchema: {type: object, required: [steps]}}
agents:
  - id: author
    instructions: Plan.
    agent: {transport: cli, backend: codex, model: gpt-5}
    loop: {enabled: true, sessionMode: new_session}
  - {id: reader, instructions: Read., agent: {transport: cli, backend: codex, model: gpt-5}}
links:
  - {from: author, to: reader, kind: forward, artifact: plan}
input: {delivery: [author], trigger: {kind: manual}}
",
    );
    let execution = f.started();
    for _ in 0..3 {
        let author = f.claim().unwrap();
        f.answer(&author, "Not JSON.");
    }
    let pause = f.pending().remove(0);
    assert_eq!(pause.kind, CheckpointKind::LoopExhausted);
    assert_eq!(pause.rounds, 2);
    assert!(matches!(
        f.service
            .resolve_pipeline_checkpoint(&pause.id, CheckpointDecision::Approve, "no")
            .unwrap(),
        CheckpointOutcome::Refused { .. }
    ));
    assert_eq!(
        f.service
            .resolve_pipeline_checkpoint(
                &pause.id,
                CheckpointDecision::RequestAdjustment {
                    note: String::new()
                },
                "more"
            )
            .unwrap(),
        CheckpointOutcome::Applied
    );
    assert!(f.pending().is_empty());
    assert_eq!(f.claim().unwrap().run_index, 4);
    let _ = execution;
}

#[test]
fn an_execution_ended_at_a_checkpoint_gives_its_files_back() {
    for decision in [CheckpointDecision::Approve, CheckpointDecision::Stop] {
        let f = fixture(&REVIEWED.replacen(
            "  - {id: publisher, instructions: Publish., agent: {transport: cli, backend: codex, model: gpt-5}}\nlinks:\n  - {from: writer, to: publisher, kind: forward}\n",
            "",
            1,
        ));
        let (execution, checkpoint) = at_checkpoint(&f);
        let db = f.service.connection().unwrap();
        db.execute(
            "INSERT INTO write_owners(project, path_key, path, execution) VALUES(?1, 'docs/guide.md', 'docs/guide.md', ?2)",
            params![f.project, execution],
        )
        .unwrap();
        drop(db);
        f.service
            .resolve_pipeline_checkpoint(&checkpoint.id, decision, "end")
            .unwrap();
        assert!(!f.view(&execution).status.is_active());
        let held: i64 = f
            .service
            .connection()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM write_owners WHERE execution=?1",
                [&execution],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(held, 0, "the files are free again");
    }
}

#[test]
fn an_answer_reaches_the_agent_even_when_its_next_run_is_repeated() {
    let f = fixture(&REVIEWED.replacen(
        "    checkpoint: {}\n",
        "    permissions: {askDeveloper: true}\n",
        1,
    ));
    let execution = f.started();
    let writer = f.claim().unwrap();
    f.answer(
        &writer,
        r#"ASK {"prompt": "Which audience?", "options": []}"#,
    );
    let question = f.pending().remove(0);
    f.service
        .resolve_pipeline_checkpoint(
            &question.id,
            CheckpointDecision::Answer {
                text: "Experts.".into(),
            },
            "q",
        )
        .unwrap();
    let second = f.claim().unwrap();
    // The app is killed while that run works; the resumed run still has the answer.
    f.service.recover_pipeline_executions().unwrap();
    f.service.resume_pipeline_execution(&execution).unwrap();
    let third = f.claim().unwrap();
    assert_eq!(third.run_index, 3);
    let context = f.service.node_context(&third).unwrap();
    assert!(
        context.user.contains("The developer answered: Experts."),
        "{}",
        context.user
    );
    let _ = second;
    // Once a run delivered, the answer is no longer repeated.
    f.answer(&third, "The guide for experts.");
    let publisher = f.claim().unwrap();
    assert_eq!(publisher.agent.id.as_str(), "publisher");
}

#[test]
fn a_rerun_never_reuses_a_question_or_an_unapproved_result() {
    let f = fixture(&REVIEWED.replacen(
        "    checkpoint: {}\n",
        "    permissions: {askDeveloper: true}\n",
        1,
    ));
    let execution = f.started();
    let writer = f.claim().unwrap();
    f.answer(
        &writer,
        r#"ASK {"prompt": "Which audience?", "options": []}"#,
    );
    f.service.stop_pipeline_execution(&execution).unwrap();
    let rerun = f
        .service
        .rerun_pipeline_execution(&execution, Some("publisher"))
        .unwrap();
    let first = f.claim().unwrap();
    assert_eq!(first.execution_id, rerun);
    assert_eq!(
        first.agent.id.as_str(),
        "writer",
        "the question run is not reused"
    );
}

#[test]
fn a_late_click_on_an_old_loop_checkpoint_is_refused() {
    let f = fixture(
        "\
schemaVersion: 1
name: Plan
artifactTypes:
  - {name: plan, format: json, jsonSchema: {type: object, required: [steps]}}
agents:
  - id: author
    instructions: Plan.
    agent: {transport: cli, backend: codex, model: gpt-5}
    loop: {enabled: true, sessionMode: new_session, maxAutoRounds: 1}
  - {id: reader, instructions: Read., agent: {transport: cli, backend: codex, model: gpt-5}}
links:
  - {from: author, to: reader, kind: forward, artifact: plan}
input: {delivery: [author], trigger: {kind: manual}}
",
    );
    let _execution = f.started();
    for _ in 0..2 {
        let author = f.claim().unwrap();
        f.answer(&author, "Not JSON.");
    }
    let first = f.pending().remove(0);
    f.service
        .resolve_pipeline_checkpoint(
            &first.id,
            CheckpointDecision::RequestAdjustment {
                note: String::new(),
            },
            "more-1",
        )
        .unwrap();
    let author = f.claim().unwrap();
    f.answer(&author, "Still not JSON.");
    let second = f.pending().remove(0);
    assert_ne!(second.id, first.id);
    // A second click on the old card is not applied to the new pause.
    assert!(matches!(
        f.service
            .resolve_pipeline_checkpoint(&first.id, CheckpointDecision::Stop, "late")
            .unwrap(),
        CheckpointOutcome::Refused { .. }
    ));
    assert_eq!(f.pending().len(), 1);
}

#[test]
fn the_review_checkpoint_comes_after_the_reviewer_approves() {
    let f = fixture(
        "\
schemaVersion: 1
name: Reviewed
artifactTypes:
  - {name: plan, format: json, jsonSchema: {type: object, required: [steps]}}
agents:
  - id: author
    instructions: Plan.
    agent: {transport: cli, backend: codex, model: gpt-5}
    loop: {enabled: true, sessionMode: new_session, triggers: {reviewerRejected: true}}
    checkpoint: {}
  - {id: reviewer, instructions: Review., agent: {transport: cli, backend: codex, model: gpt-5}}
links:
  - {from: author, to: reviewer, kind: forward, artifact: plan}
  - {from: reviewer, to: author, kind: reviewer_returns_to_author}
input: {delivery: [author], trigger: {kind: manual}}
",
    );
    let execution = f.started();
    let author = f.claim().unwrap();
    f.answer(&author, r#"{"steps": ["build"]}"#);
    assert!(f.pending().is_empty(), "no checkpoint before the review");
    let reviewer = f.claim().unwrap();
    f.answer(
        &reviewer,
        r#"{"verdict": "reject", "summary": "No tests.", "findings": [{"id": "f1", "severity": "blocking", "message": "Run the tests."}]}"#,
    );
    assert!(f.pending().is_empty(), "nor on a rejected round");
    let author = f.claim().unwrap();
    f.answer(&author, r#"{"steps": ["build", "test"]}"#);
    let reviewer = f.claim().unwrap();
    f.answer(
        &reviewer,
        r#"{"verdict": "pass", "summary": "Fine.", "findings": []}"#,
    );
    let checkpoint = f.pending().remove(0);
    assert_eq!(checkpoint.agent_id, "author");
    assert_eq!(
        checkpoint.rounds, 1,
        "it shows the rounds the loop needed (N218)"
    );
    f.service
        .resolve_pipeline_checkpoint(&checkpoint.id, CheckpointDecision::Approve, "ok")
        .unwrap();
    assert_eq!(f.view(&execution).status, ExecutionStatus::Completed);
}

#[test]
fn three_questions_at_once_are_shown_one_by_one_and_the_agent_runs_once_with_every_answer() {
    let f = fixture(&REVIEWED.replacen(
        "    checkpoint: {}\n",
        "    permissions: {askDeveloper: true}\n",
        1,
    ));
    f.started();
    let writer = f.claim().unwrap();
    f.answer(
        &writer,
        concat!(
            "ASK {\"prompt\": \"Which audience?\", \"options\": [{\"label\": \"Experts\", \"recommended\": true}, {\"label\": \"Beginners\"}]}\n",
            "ASK {\"prompt\": \"Which language?\", \"options\": []}\n",
            "ASK {\"prompt\": \"How long?\", \"options\": []}\n",
            "ASK {\"prompt\": \"A fourth question is never asked.\", \"options\": []}\n",
        ),
    );
    let question = f.pending().remove(0);
    assert_eq!(
        question.question.as_ref().unwrap().prompt,
        "Which audience?"
    );
    // The first answer shows the second question; the agent does not run.
    assert!(matches!(
        f.service
            .answer_pipeline_question(&question.id, 0, Some("Experts"), "b1")
            .unwrap(),
        CheckpointOutcome::Applied
    ));
    assert!(f.claim().is_none(), "the agent waits for every answer");
    let shown = f
        .service
        .pipeline_checkpoint(&question.id)
        .unwrap()
        .unwrap();
    assert_eq!(shown.state, "pending");
    assert_eq!(shown.question.unwrap().prompt, "Which language?");
    // An answer to the question already answered is refused.
    assert!(matches!(
        f.service
            .answer_pipeline_question(&question.id, 0, Some("Again"), "b2")
            .unwrap(),
        CheckpointOutcome::Refused { .. }
    ));
    // Skipping counts as an answer.
    f.service
        .answer_pipeline_question(&question.id, 1, None, "b3")
        .unwrap();
    assert!(f.claim().is_none());
    f.service
        .answer_pipeline_question(&question.id, 2, Some("Two weeks"), "b4")
        .unwrap();
    let again = f.claim().unwrap();
    assert_eq!(again.run_index, 2, "one run for the three answers");
    let context = f.service.node_context(&again).unwrap();
    assert!(
        context.user.contains("Question 1: Which audience?"),
        "{}",
        context.user
    );
    assert!(context.user.contains("Experts"));
    assert!(context.user.contains(SKIPPED_ANSWER));
    assert!(context.user.contains("Question 3: How long?"));
    assert!(context.user.contains("Two weeks"));
    assert!(!context.user.contains("fourth question"));
}

#[test]
fn recommended_option_comes_first_concurrent_answers_pick_one_winner_and_six_turns_stay_in_history()
{
    let f = fixture(&REVIEWED.replacen(
        "    checkpoint: {}\n",
        "    permissions: {askDeveloper: true}\n",
        1,
    ));
    f.started();
    // Turn 1: recommended option emitted second is sorted first, and two concurrent threads race
    // on position 0 — exactly one wins, the other is refused, and replaying the winner returns
    // Duplicate.
    let writer = f.claim().unwrap();
    f.answer(
        &writer,
        r#"ASK {"prompt": "Turn 1?", "options": [{"label": "Manual"}, {"label": "Auto", "recommended": true}]}"#,
    );
    let cp = f.pending().remove(0);
    let opts = &cp.question.as_ref().unwrap().options;
    assert_eq!(opts[0].label, "Auto");
    assert!(opts[0].recommended);
    assert_eq!(opts[1].label, "Manual");

    let barrier = Arc::new(Barrier::new(2));
    let s1 = f.service.clone();
    let s2 = f.service.clone();
    let id1 = cp.id.clone();
    let id2 = cp.id.clone();
    let b1 = Arc::clone(&barrier);
    let b2 = Arc::clone(&barrier);
    let t1 = std::thread::spawn(move || {
        b1.wait();
        s1.answer_pipeline_question(&id1, 0, Some("Auto"), "race-a")
            .unwrap()
    });
    let t2 = std::thread::spawn(move || {
        b2.wait();
        s2.answer_pipeline_question(&id2, 0, Some("Manual"), "race-b")
            .unwrap()
    });
    let o1 = t1.join().unwrap();
    let o2 = t2.join().unwrap();
    let applied = [
        matches!(o1, CheckpointOutcome::Applied),
        matches!(o2, CheckpointOutcome::Applied),
    ]
    .into_iter()
    .filter(|yes| *yes)
    .count();
    let refused = [
        matches!(o1, CheckpointOutcome::Refused { .. }),
        matches!(o2, CheckpointOutcome::Refused { .. }),
    ]
    .into_iter()
    .filter(|yes| *yes)
    .count();
    assert_eq!((applied, refused), (1, 1), "o1={o1:?}, o2={o2:?}");
    let winner_receipt = if matches!(o1, CheckpointOutcome::Applied) {
        "race-a"
    } else {
        "race-b"
    };
    assert!(matches!(
        f.service
            .answer_pipeline_question(&cp.id, 0, Some("Auto"), winner_receipt)
            .unwrap(),
        CheckpointOutcome::Duplicate { .. }
    ));

    // Turns 2..=6: all 6 recent answered turns remain chronologically in guidance_for when a CLI
    // cannot resume the prior session (`N219`).
    for turn in 2..=6 {
        let next = f.claim().unwrap();
        f.answer(
            &next,
            &format!(r#"ASK {{"prompt": "Turn {turn}?", "options": []}}"#),
        );
        let q = f.pending().remove(0);
        assert!(matches!(
            f.service
                .answer_pipeline_question(
                    &q.id,
                    0,
                    Some(&format!("Answer {turn}")),
                    &format!("rcpt-{turn}")
                )
                .unwrap(),
            CheckpointOutcome::Applied
        ));
    }
    let after_six = f.claim().unwrap();
    let ctx = f.service.node_context(&after_six).unwrap();
    for turn in 1..=6 {
        assert!(
            ctx.user.contains(&format!("Turn {turn}?")),
            "turn {turn} missing in:\n{}",
            ctx.user
        );
    }
    let pos_1 = ctx.user.find("Turn 1?").unwrap();
    let pos_6 = ctx.user.find("Turn 6?").unwrap();
    assert!(pos_1 < pos_6, "turns must remain chronological");

    // Turn 7 pushes out Turn 1, keeping the 6 most recent turns bounded.
    f.answer(&after_six, r#"ASK {"prompt": "Turn 7?", "options": []}"#);
    let q7 = f.pending().remove(0);
    f.service
        .answer_pipeline_question(&q7.id, 0, Some("Answer 7"), "rcpt-7")
        .unwrap();
    let after_seven = f.claim().unwrap();
    let ctx7 = f.service.node_context(&after_seven).unwrap();
    assert!(!ctx7.user.contains("Turn 1?"), "capped at 6 recent turns");
    assert!(ctx7.user.contains("Turn 2?"));
    assert!(ctx7.user.contains("Turn 7?"));
}

#[test]
fn q49_host_tree_marks_an_oversize_preview_without_offering_partial_choices() {
    let question = CheckpointQuestion {
        prompt: "Choose a policy".into(),
        options: (0..6)
            .map(|i| QuestionChoice {
                label: format!("{i}{}", "🛠".repeat(15_000)),
                recommended: i == 4,
            })
            .collect(),
    };
    let tree = host_tree(
        CheckpointKind::Question,
        "review",
        3,
        vec![],
        None,
        Some(&question),
        None,
    );
    let wire = serde_json::to_string(&tree).unwrap();
    assert!(wire.len() <= 262_144);
    assert!(wire.contains("preview exceeded") && !wire.contains("question_card"));
    assert_eq!(question.options.len(), 6);
}

#[test]
fn q49_question_previews_never_hide_an_option_or_publish_an_invalid_label() {
    let f = fixture(&REVIEWED.replacen(
        "    checkpoint: {}\n",
        "    permissions: {askDeveloper: true}\n",
        1,
    ));
    f.started();
    let writer = f.claim().unwrap();
    let options: Vec<_> = (0..257)
        .map(|n| serde_json::json!({"label":format!("Choice {n}")}))
        .collect();
    let first = serde_json::json!({"prompt":"Which one?","options":options});
    let second = serde_json::json!({"prompt":"Alternative?","options":[{"label":" "}]});
    f.answer(&writer, &format!("ASK {first}\nASK {second}"));
    for (index, n) in [257, 1].into_iter().enumerate() {
        let card = f.pending().remove(0);
        assert_eq!(card.question.as_ref().unwrap().options.len(), n);
        let tree = &card.host_tree;
        assert!(
            tree.validate(ikore_contracts::component_tree::TreeProfile::CheckpointReview)
                .is_empty()
        );
        let wire = serde_json::to_string(tree).unwrap();
        assert!(
            wire.contains("full details") && !wire.contains("question_card"),
            "invalid preview at {index}"
        );
        assert!(matches!(
            f.service
                .answer_pipeline_question(
                    &card.id,
                    index as _,
                    Some("free text"),
                    &format!("c{index}")
                )
                .unwrap(),
            CheckpointOutcome::Applied
        ));
    }
}
