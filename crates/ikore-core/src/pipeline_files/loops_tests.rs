#![allow(
    clippy::unwrap_used,
    reason = "Loop tests drive a temporary project through claims, answers and decisions."
)]

use super::*;
use crate::host::policy::JobOrigin;
use crate::persistence_service::CreateProjectRequest;
use crate::persistence_service::pipeline_engine::{NodeAnswer, NodeClaim};
use crate::pipeline_files::execution::{
    ExecutionTrigger, PipelineExecutionView, StartPipelineOutcome, StartPipelineRequest,
};
use crate::pipeline_files::registry::definition_relative_path;

/// An author whose JSON plan goes to a reviewer that can send it back (`N213`, `N214`).
const REVIEWED: &str = "\
schemaVersion: 1
name: Reviewed
artifactTypes:
  - {name: plan, format: json, jsonSchema: {type: object, required: [steps]}}
agents:
  - id: author
    instructions: Write the plan.
    agent: {transport: cli, backend: codex, model: gpt-5}
    loop: {enabled: true, sessionMode: new_session, triggers: {reviewerRejected: true}}
  - id: reviewer
    instructions: Review the plan.
    agent: {transport: cli, backend: codex, model: gpt-5}
links:
  - {from: author, to: reviewer, kind: forward, artifact: plan}
  - {from: reviewer, to: author, kind: reviewer_returns_to_author}
input: {delivery: [author], trigger: {kind: manual}}
";

const PASS: &str = r#"{"verdict": "pass", "summary": "Fine.", "findings": []}"#;
const REJECT: &str = r#"{"verdict": "reject", "summary": "The plan skips the tests.", "findings": [{"id": "f1", "severity": "blocking", "message": "Add a step that runs the tests."}]}"#;

struct Fixture {
    _dir: tempfile::TempDir,
    service: PersistenceService,
    project: String,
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
        _dir: dir,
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
                input: Some("Plan the release.".into()),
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

    fn finish(&self, claim: &NodeClaim, answer: NodeAnswer) {
        self.service
            .finish_pipeline_node(claim, answer, false)
            .unwrap();
        self.service.disk_finished(&claim.slot_token).unwrap();
    }

    fn answer(&self, claim: &NodeClaim, raw: &str) {
        self.finish(
            claim,
            NodeAnswer::Answered {
                raw: raw.into(),
                terminal_run_id: None,
            },
        );
    }

    fn view(&self, id: &str) -> PipelineExecutionView {
        self.service.pipeline_execution(id).unwrap().unwrap()
    }

    fn loop_of(&self, execution: &str, agent: &str) -> LoopStateView {
        self.service
            .pipeline_loops(execution)
            .unwrap()
            .into_iter()
            .find(|view| view.agent_id == agent)
            .unwrap()
    }
}

#[test]
fn an_invalid_artifact_goes_back_twice_then_pauses_for_the_developer() {
    let f = fixture(REVIEWED);
    let execution = f.started();
    for round in 1..=3_u32 {
        let author = f.claim().unwrap();
        assert_eq!(
            (author.agent.id.as_str(), author.run_index),
            ("author", round)
        );
        let context = f.service.node_context(&author).unwrap();
        if round == 1 {
            assert!(!context.user.contains("sent back"));
        } else {
            // Only the bounded excerpt goes back, never the whole earlier answer (`N215`).
            assert!(
                context
                    .user
                    .contains("## Your previous attempt was sent back"),
                "{}",
                context.user
            );
            assert!(context.user.contains("does not match its schema"));
            assert!(!context.user.contains("secret earlier answer"));
        }
        f.answer(&author, r#"{"wrong": "secret earlier answer"}"#);
    }
    // Two automatic rounds (`N217`); the third failure pauses with the three choices (`N218`).
    let view = f.view(&execution);
    assert_eq!(view.status, ExecutionStatus::Paused);
    let state = f.loop_of(&execution, "author");
    assert_eq!(state.state, "exhausted");
    assert_eq!(
        (state.auto_rounds_used, state.run_index, state.runs_max),
        (2, 3, 3)
    );
    assert_eq!(state.last_trigger.as_deref(), Some("invalid_artifact"));
    let digest = state.last_digest.unwrap();
    assert_eq!(digest.trigger, LoopTrigger::InvalidArtifact);
    assert!(digest.artifact_type_diff.is_some());
    assert!(
        state
            .exhausted_reason
            .unwrap()
            .contains("2 automatic round")
    );
    assert!(f.claim().is_none(), "nothing runs while it waits");

    // "One more round" is applied once per command id (`CommandReceiptV1`).
    assert_eq!(
        f.service
            .resolve_loop_exhausted(
                &execution,
                "author",
                LoopExhaustedAction::MoreRound,
                "c1",
                None
            )
            .unwrap(),
        LoopActionOutcome::Applied
    );
    assert!(matches!(
        f.service
            .resolve_loop_exhausted(
                &execution,
                "author",
                LoopExhaustedAction::MoreRound,
                "c1",
                None
            )
            .unwrap(),
        LoopActionOutcome::Duplicate { .. }
    ));
    let state = f.loop_of(&execution, "author");
    assert_eq!((state.manual_rounds_used, state.runs_max), (1, 4));
    let author = f.claim().unwrap();
    assert_eq!(author.run_index, 4);
    assert!(f.claim().is_none(), "one click, one round");
    f.answer(&author, r#"{"steps": ["build", "test"]}"#);
    let reviewer = f.claim().unwrap();
    assert_eq!(reviewer.agent.id.as_str(), "reviewer");
    f.answer(&reviewer, PASS);
    assert_eq!(f.view(&execution).status, ExecutionStatus::Completed);
    assert_eq!(f.loop_of(&execution, "author").state, "passed");
}

#[test]
fn a_rejecting_reviewer_sends_its_opinion_back_and_reviews_the_new_attempt() {
    let f = fixture(REVIEWED);
    let execution = f.started();
    let author = f.claim().unwrap();
    f.answer(&author, r#"{"steps": ["build"]}"#);
    let reviewer = f.claim().unwrap();
    assert!(
        f.service
            .node_context(&reviewer)
            .unwrap()
            .system
            .contains("JSON verdict"),
        "the reviewer is told to answer with a verdict"
    );
    f.answer(&reviewer, REJECT);
    let state = f.loop_of(&execution, "author");
    assert_eq!(state.state, "round_scheduled");
    assert_eq!(state.last_trigger.as_deref(), Some("reviewer_rejected"));

    let again = f.claim().unwrap();
    assert_eq!((again.agent.id.as_str(), again.run_index), ("author", 2));
    let context = f.service.node_context(&again).unwrap();
    assert!(
        context.user.contains("Add a step that runs the tests."),
        "{}",
        context.user
    );
    assert!(
        f.claim().is_none(),
        "the reviewer waits for the new attempt"
    );
    f.answer(&again, r#"{"steps": ["build", "test"]}"#);

    let review = f.claim().unwrap();
    assert_eq!(
        (review.agent.id.as_str(), review.run_index),
        ("reviewer", 2)
    );
    let context = f.service.node_context(&review).unwrap();
    assert!(context.user.contains("\"test\""), "it reviews the new plan");
    f.answer(&review, PASS);
    assert_eq!(f.view(&execution).status, ExecutionStatus::Completed);
}

#[test]
fn edit_and_approve_hands_the_developer_result_on_and_stop_cancels() {
    let f = fixture(REVIEWED);
    let execution = f.started();
    for _ in 0..3 {
        let author = f.claim().unwrap();
        f.answer(&author, "Not JSON.");
    }
    assert!(matches!(
        f.service.resolve_loop_exhausted(
            &execution,
            "author",
            LoopExhaustedAction::EditAndApprove,
            "e0",
            None
        ),
        Err(Error::Validation(_))
    ));
    assert_eq!(
        f.service
            .resolve_loop_exhausted(
                &execution,
                "author",
                LoopExhaustedAction::EditAndApprove,
                "e1",
                Some(r#"{"steps": ["approved by hand"]}"#.into())
            )
            .unwrap(),
        LoopActionOutcome::Applied
    );
    assert_eq!(f.view(&execution).status, ExecutionStatus::Running);
    let reviewer = f.claim().unwrap();
    let context = f.service.node_context(&reviewer).unwrap();
    assert!(
        context.user.contains("approved by hand"),
        "{}",
        context.user
    );
    // A decision for an agent that is not waiting is refused, not applied.
    assert!(matches!(
        f.service
            .resolve_loop_exhausted(&execution, "author", LoopExhaustedAction::Stop, "s0", None)
            .unwrap(),
        LoopActionOutcome::Refused { .. }
    ));
    f.answer(&reviewer, PASS);

    let g = fixture(REVIEWED);
    let stopped = g.started();
    for _ in 0..3 {
        let author = g.claim().unwrap();
        g.answer(&author, "Not JSON.");
    }
    assert_eq!(
        g.service
            .resolve_loop_exhausted(&stopped, "author", LoopExhaustedAction::Stop, "s1", None)
            .unwrap(),
        LoopActionOutcome::Applied
    );
    assert_eq!(g.view(&stopped).status, ExecutionStatus::Cancelled);
    assert_eq!(g.loop_of(&stopped, "author").state, "stopped");
}

#[test]
fn a_failed_host_check_goes_back_and_an_unsafe_round_waits_for_the_developer() {
    let f = fixture(&REVIEWED.replacen(
        "triggers: {reviewerRejected: true}}",
        "triggers: {reviewerRejected: true}, checks: [{executable: cargo, args: [test]}]}",
        1,
    ));
    let execution = f.started();
    let author = f.claim().unwrap();
    let output = "test parser::reads_lists ... FAILED\nfailures:\n    parser::reads_lists\n\
                  test result: FAILED. 9 passed; 1 failed";
    f.finish(
        &author,
        NodeAnswer::Rejected {
            trigger: LoopTrigger::HostCheckFailed,
            digest: digest::from_check_output("cargo test", output),
            terminal_run_id: None,
        },
    );
    let state = f.loop_of(&execution, "author");
    assert_eq!(state.last_trigger.as_deref(), Some("host_check_failed"));
    let again = f.claim().unwrap();
    let context = f.service.node_context(&again).unwrap();
    assert!(
        context.user.contains("parser::reads_lists"),
        "{}",
        context.user
    );

    f.finish(
        &again,
        NodeAnswer::NeedsDeveloper {
            reason: "The check files could not be delimited.".into(),
        },
    );
    assert_eq!(f.view(&execution).status, ExecutionStatus::Paused);
    let state = f.loop_of(&execution, "author");
    assert_eq!(state.state, "exhausted");
    assert_eq!(
        state.exhausted_reason.as_deref(),
        Some("The check files could not be delimited.")
    );
}

#[test]
fn rounds_carry_the_time_already_spent() {
    let f = fixture(REVIEWED);
    let execution = f.started();
    let author = f.claim().unwrap();
    let db = f.service.connection().unwrap();
    add_elapsed(&db, &execution, "author", 1_500, "t").unwrap();
    add_elapsed(&db, &execution, "author", 700, "t").unwrap();
    drop(db);
    assert_eq!(
        f.service.node_context(&author).unwrap().elapsed_ms,
        2_200,
        "a round never renews the time limit (N217)"
    );
}

#[test]
fn protected_check_files_are_hashed_and_their_changes_found() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("tests")).unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("tests/parser.rs"), "assert!(true);").unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn f() {}").unwrap();
    let mut config: LoopConfigV1 = serde_json::from_value(serde_json::json!({
        "enabled": true,
        "sessionMode": "new_session",
        "protectedFiles": {"patterns": ["tests/**"]},
        "checks": [{"executable": "cargo", "args": ["test"]}]
    }))
    .unwrap();
    let before = protected_snapshot(root, &config).unwrap();
    assert_eq!(before.keys().collect::<Vec<_>>(), ["tests/parser.rs"]);
    std::fs::write(root.join("tests/parser.rs"), "assert!(false);").unwrap();
    std::fs::write(root.join("tests/new.rs"), "").unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn g() {}").unwrap();
    let after = protected_snapshot(root, &config).unwrap();
    assert_eq!(
        protected_changes(&before, &after),
        ["tests/new.rs", "tests/parser.rs"]
    );
    // With checks and no pattern, the files the checks use cannot be delimited.
    config.protected_files.patterns.clear();
    assert!(protected_snapshot(root, &config).is_none());
    config.checks.clear();
    assert_eq!(protected_snapshot(root, &config), Some(BTreeMap::new()));
}

#[test]
fn a_round_resumes_only_a_cli_that_really_resumes_and_otherwise_starts_new() {
    // OpenCode resumes a pipeline session; the block asks for the same session.
    let yaml = REVIEWED
        .replacen(
            "backend: codex, model: gpt-5}\n    loop",
            "backend: opencode, model: m}\n    loop",
            1,
        )
        .replacen("sessionMode: new_session", "sessionMode: same_session", 1);
    let f = fixture(&yaml);
    let execution = f.started();
    let first = f.claim().unwrap();
    let db = f.service.connection().unwrap();
    db.execute(
        "INSERT INTO terminal_runs(id,project_id,agent_role,origin,execution_mode,backend,status,
             created_at,updated_at,native_session_id)
         VALUES('run-1',?1,'backend_agent','automation','cli_process','opencode','completed','t','t','ses_42')",
        [&f.project],
    )
    .unwrap();
    drop(db);
    f.finish(
        &first,
        NodeAnswer::Answered {
            raw: "Not JSON.".into(),
            terminal_run_id: Some("run-1".into()),
        },
    );
    let round = f.claim().unwrap();
    let db = f.service.connection().unwrap();
    assert_eq!(
        round_resume_session(&db, &round, ikore_terminal::CliBackend::Opencode).unwrap(),
        Some("ses_42".into())
    );
    let mode: String = db
        .query_row(
            "SELECT session_mode FROM pipeline_loop_rounds WHERE node_run_id=?1",
            [&round.node_run_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(mode, "same_session");
    // The same block on a CLI whose pipeline runs keep no session starts a new one (N219).
    assert_eq!(
        round_resume_session(&db, &round, ikore_terminal::CliBackend::Claude).unwrap(),
        None
    );
    // The initial attempt never resumes anything.
    assert_eq!(
        round_resume_session(&db, &first, ikore_terminal::CliBackend::Opencode).unwrap(),
        None
    );
    let _ = execution;
}

#[test]
fn a_limit_of_three_makes_the_third_round_automatic_and_a_reviewer_never_loops_forever() {
    let f = fixture(&REVIEWED.replacen(
        "sessionMode: new_session,",
        "sessionMode: new_session, maxAutoRounds: 3,",
        1,
    ));
    let execution = f.started();
    for round in 1..=4_u32 {
        let author = f.claim().unwrap();
        assert_eq!(author.run_index, round);
        f.answer(&author, "Not JSON.");
    }
    let state = f.loop_of(&execution, "author");
    assert_eq!((state.auto_rounds_used, state.runs_max), (3, 4));
    assert_eq!(f.view(&execution).status, ExecutionStatus::Paused);

    // A reviewer that always rejects spends the author's rounds and then pauses.
    let g = fixture(REVIEWED);
    let reviewed = g.started();
    for _ in 0..3 {
        let author = g.claim().unwrap();
        g.answer(&author, r#"{"steps": ["build"]}"#);
        let reviewer = g.claim().unwrap();
        g.answer(&reviewer, REJECT);
    }
    assert_eq!(g.view(&reviewed).status, ExecutionStatus::Paused);
    assert!(
        g.claim().is_none(),
        "no further round without the developer"
    );
}

#[test]
fn a_contested_finding_goes_to_the_developer_without_spending_a_round() {
    let f = fixture(REVIEWED);
    let execution = f.started();
    let author = f.claim().unwrap();
    f.answer(&author, r#"{"steps": ["build"]}"#);
    let reviewer = f.claim().unwrap();
    f.answer(&reviewer, REJECT);
    // The round tells the author how to contest.
    let again = f.claim().unwrap();
    let context = f.service.node_context(&again).unwrap();
    assert!(
        context.user.contains("CONTEST <finding id>"),
        "{}",
        context.user
    );
    f.answer(
        &again,
        "{\"steps\": [\"build\"]}\nCONTEST f1: The release job already runs the tests in CI.",
    );
    let review = f.claim().unwrap();
    let context = f.service.node_context(&review).unwrap();
    assert!(
        !context.user.contains("CONTEST"),
        "the contest is not part of the artifact"
    );
    f.answer(&review, REJECT);
    // Every blocking finding was contested: no third run, the developer decides.
    assert_eq!(f.view(&execution).status, ExecutionStatus::Paused);
    let state = f.loop_of(&execution, "author");
    assert_eq!(state.auto_rounds_used, 1, "the contest spent no round");
    let reason = state.exhausted_reason.unwrap();
    assert!(
        reason.contains("Add a step that runs the tests."),
        "{reason}"
    );
    assert!(reason.contains("already runs the tests in CI"), "{reason}");
    assert!(f.claim().is_none());
    // The developer sides with the author: the approved result goes on, and the reviewer does
    // not review it again.
    assert_eq!(
        f.service
            .resolve_loop_exhausted(
                &execution,
                "author",
                LoopExhaustedAction::EditAndApprove,
                "approve-1",
                Some(r#"{"steps": ["build"]}"#.into()),
            )
            .unwrap(),
        LoopActionOutcome::Applied
    );
    assert!(f.claim().is_none());
    assert_eq!(f.view(&execution).status, ExecutionStatus::Completed);
    let artifacts: i64 = f
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_artifacts a JOIN pipeline_node_runs r ON r.id=a.node_run_id
              WHERE a.execution_id=?1 AND a.producer_agent='author'
                AND r.run_index=(SELECT MAX(run_index) FROM pipeline_node_runs
                                  WHERE execution_id=?1 AND agent_id='author')",
            [&execution],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(artifacts, 1, "one set of artifacts for the approved run");
}

#[test]
fn a_contested_pause_then_one_more_round_carries_the_reviewer_opinion() {
    let f = fixture(REVIEWED);
    let execution = f.started();
    let author = f.claim().unwrap();
    f.answer(&author, r#"{"steps": ["build"]}"#);
    let reviewer = f.claim().unwrap();
    f.answer(&reviewer, REJECT);
    let again = f.claim().unwrap();
    f.answer(
        &again,
        "{\"steps\": [\"build\"]}\nCONTEST f1: CI runs them.",
    );
    let review = f.claim().unwrap();
    f.answer(&review, REJECT);
    f.service
        .resolve_loop_exhausted(
            &execution,
            "author",
            LoopExhaustedAction::MoreRound,
            "m1",
            None,
        )
        .unwrap();
    let round = f.claim().unwrap();
    assert_eq!(round.agent.id.as_str(), "author");
    let context = f.service.node_context(&round).unwrap();
    assert!(
        context.user.contains("Add a step that runs the tests."),
        "{}",
        context.user
    );
    f.answer(&round, r#"{"steps": ["build", "test"]}"#);
    // The reviewer reviews the new attempt; the old contest no longer counts.
    let review = f.claim().unwrap();
    assert_eq!(review.agent.id.as_str(), "reviewer");
    f.answer(&review, PASS);
    assert_eq!(f.view(&execution).status, ExecutionStatus::Completed);
}

#[test]
fn an_uncontested_blocking_finding_still_spends_a_round() {
    let f = fixture(REVIEWED);
    let execution = f.started();
    let author = f.claim().unwrap();
    f.answer(&author, r#"{"steps": ["build"]}"#);
    let reviewer = f.claim().unwrap();
    f.answer(&reviewer, REJECT);
    let again = f.claim().unwrap();
    // A contest of a finding the reviewer did not raise does not cover `t1`.
    f.answer(&again, "{\"steps\": [\"build\"]}\nCONTEST t9: Not raised.");
    let review = f.claim().unwrap();
    f.answer(&review, REJECT);
    assert_eq!(f.loop_of(&execution, "author").auto_rounds_used, 2);
    assert_eq!(f.claim().unwrap().run_index, 3, "the author's third run");
}
