#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
//! Feature 28 Sublayer 3D end to end: pipelines linked to one another (`N10`, `N62`, `N63`,
//! `N64`, `N69`, `N70`, `N111`; `I31`). The official CLIs are played by the `cli_fixture` binary
//! on PATH and the clock is manual. No network, keyring or real provider.

mod composition_support;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use composition_support::SilentEvents;
use ikore_core::host::policy::JobOrigin;
use ikore_core::persistence_service::{
    CallDecision, CreateProjectRequest, JoinDecision, PersistenceService, RunLinkKind, WaitFor,
};
use ikore_core::pipeline_files::execution::{
    ExecutionStatus, ExecutionTrigger, PipelineExecutionView, StartPipelineOutcome,
    StartPipelineRequest,
};
use ikore_core::pipeline_files::registry::{
    DefinitionChangeOutcome, SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
};
use ikore_core::terminals::TerminalService;
use ikore_test_support::{FixedEmbeddingGateway, FixedJitter, ManualClock, MemoryCredentialStore};
use tokio_util::sync::CancellationToken;

static PATH_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

struct PathRestore(Option<std::ffi::OsString>);

impl Drop for PathRestore {
    fn drop(&mut self) {
        // SAFETY: PATH_LOCK serializes every PATH mutation of this binary.
        unsafe {
            match &self.0 {
                Some(path) => std::env::set_var("PATH", path),
                None => std::env::remove_var("PATH"),
            }
        }
    }
}

struct Fixtures {
    _directory: tempfile::TempDir,
    _restore: PathRestore,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Fixtures {
    fn install() -> Self {
        let lock = PATH_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let directory = tempfile::tempdir().unwrap();
        // Every CLI the host may look for is a fixture: none of the machine's own runs.
        for name in ["codex", "claude", "gemini", "opencode", "agy"] {
            std::fs::copy(
                env!("CARGO_BIN_EXE_cli_fixture"),
                directory
                    .path()
                    .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
            )
            .unwrap();
        }
        let original = std::env::var_os("PATH");
        let mut paths = vec![directory.path().to_path_buf()];
        if let Some(original) = &original {
            paths.extend(std::env::split_paths(original));
        }
        // SAFETY: PATH_LOCK is held, and PathRestore puts the value back.
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
        Self {
            _directory: directory,
            _restore: PathRestore(original),
            _lock: lock,
        }
    }
}

struct Harness {
    _data: tempfile::TempDir,
    _workspace: tempfile::TempDir,
    clock: ManualClock,
    service: PersistenceService,
    project: String,
    runtime: Option<tokio::runtime::Runtime>,
    worker: Option<tokio::task::JoinHandle<()>>,
    stop: CancellationToken,
}

impl Harness {
    fn start() -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let clock = ManualClock::new("2027-03-01T12:00:00Z".parse().unwrap());
        let service = PersistenceService::initialize_with_dependencies(
            data.path(),
            Arc::new(SilentEvents),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(FixedEmbeddingGateway::default()),
            Arc::new(clock.clone()),
            Arc::new(FixedJitter::new(1.0)),
            reqwest::Client::new(),
        )
        .unwrap();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Linked".into()),
            })
            .unwrap()
            .project
            .id;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let terminals = TerminalService::new(
            service.database_path(),
            runtime.handle().clone(),
            Arc::new(SilentEvents),
        )
        .unwrap();
        service.attach_terminal_service(Arc::new(terminals));
        let stop = CancellationToken::new();
        let worker = {
            let service = service.clone();
            let stop = stop.clone();
            runtime.spawn(async move { service.run_job_worker_until(stop).await })
        };
        Self {
            _data: data,
            _workspace: workspace,
            clock,
            service,
            project,
            runtime: Some(runtime),
            worker: Some(worker),
            stop,
        }
    }

    fn save(&self, id: &str, yaml: &str) -> String {
        match self
            .service
            .save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: self.project.clone(),
                pipeline_id: id.into(),
                yaml: yaml.into(),
                expected_sha256: None,
            })
            .unwrap()
        {
            SavePipelineDefinitionOutcome::Saved { definition } => {
                definition.content_sha256.unwrap()
            }
            other => panic!("{id}: {other:?}"),
        }
    }

    fn activate(&self, id: &str, yaml: &str) {
        let sha = self.save(id, yaml);
        assert_eq!(
            self.service
                .activate_pipeline(&self.project, id, &sha)
                .unwrap(),
            DefinitionChangeOutcome::Applied
        );
    }

    fn run(&self, id: &str) -> String {
        match self
            .service
            .start_pipeline_execution(StartPipelineRequest {
                project_id: self.project.clone(),
                pipeline_id: id.into(),
                branch: None,
                trigger: ExecutionTrigger::Manual,
                origin: JobOrigin::Developer,
                input: Some("Go.".into()),
            })
            .unwrap()
        {
            StartPipelineOutcome::Started { execution_id, .. } => execution_id,
            other => panic!("{other:?}"),
        }
    }

    fn executions(&self, id: &str) -> Vec<PipelineExecutionView> {
        self.service.pipeline_executions(&self.project, id).unwrap()
    }

    fn wait(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(90);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn status(&self, execution: &str) -> ExecutionStatus {
        self.service
            .pipeline_execution(execution)
            .unwrap()
            .unwrap()
            .status
    }

    fn notifications(&self) -> Vec<String> {
        self.service
            .pipeline_notifications(&self.project, 0)
            .unwrap()
            .into_iter()
            .filter(|notification| notification.kind == "pipeline_handoff")
            .map(|notification| notification.text)
            .collect()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.stop.cancel();
        self.service.cancel_all_active_jobs();
        if let Some(runtime) = self.runtime.take() {
            if let Some(worker) = self.worker.take() {
                runtime.block_on(async {
                    let _ = tokio::time::timeout(Duration::from_secs(30), worker).await;
                });
            }
            runtime.shutdown_timeout(Duration::from_secs(10));
        }
    }
}

/// The pipeline the callers call: one exporter that answers.
fn helper(extra: &str) -> String {
    format!(
        "\
schemaVersion: 1
name: Helper
retrigger: parallel
agents:
  - id: answerer
    instructions: Answer the question. pipeline-step-fixture:export-answer
    agent: {{transport: cli, backend: codex, model: gpt-5.6-luna}}{extra}
input: {{delivery: [answerer], trigger: {{kind: manual}}}}
output:
  exporters: [answerer]
  message: {{fields: [{{name: answer, kind: text, required: true}}]}}
"
    )
}

fn caller(agents: &[&str], on_cancel: &str) -> String {
    let mut yaml = String::from("schemaVersion: 1\nname: Asker\nagents:\n");
    for agent in agents {
        yaml.push_str(&format!(
            "  - id: {agent}\n    instructions: Ask the helper. pipeline-step-fixture:call-helper\n    agent: {{transport: cli, backend: opencode, model: opencode/fixture-model}}\n    calls: [{{pipeline: helper, onCancel: {on_cancel}}}]\n"
        ));
    }
    yaml.push_str(&format!(
        "input: {{delivery: [{}], trigger: {{kind: manual}}}}\n",
        agents.join(", ")
    ));
    yaml
}

#[test]
fn three_callers_on_three_slots_never_block_the_pipeline_they_call() {
    let _fixtures = Fixtures::install();
    let harness = Harness::start();
    // Three CLIs at most in this project (`N78`); the three callers fill them.
    harness
        .service
        .set_project_cli_limit(&harness.project, Some(3))
        .unwrap();
    harness.activate("helper", &helper(""));
    harness.activate("asker", &caller(&["first", "second", "third"], "continue"));
    let execution = harness.run("asker");
    let deadline = Instant::now() + Duration::from_secs(90);
    while harness.status(&execution).is_active() {
        assert!(
            Instant::now() < deadline,
            "timed out: {:#?}\ncalls: {:#?}\nhelpers: {:#?}",
            harness.service.pipeline_execution(&execution).unwrap(),
            harness.service.pipeline_calls(&execution).unwrap(),
            harness.executions("helper")
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let view = harness
        .service
        .pipeline_execution(&execution)
        .unwrap()
        .unwrap();
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    for agent in ["first", "second", "third"] {
        let runs: Vec<_> = view
            .nodes
            .iter()
            .filter(|node| node.agent_id == agent)
            .collect();
        assert_eq!(runs.len(), 2, "one call, one answered run: {runs:#?}");
        assert_eq!(
            runs[1].output_text.as_deref(),
            Some("Got the helper's answer.")
        );
    }
    let helpers = harness.executions("helper");
    assert_eq!(helpers.len(), 3, "each call started the helper once");
    assert!(
        helpers
            .iter()
            .all(|run| run.status == ExecutionStatus::Completed)
    );
    let calls = harness.service.pipeline_calls(&execution).unwrap();
    assert_eq!(calls.len(), 3);
    assert!(
        calls
            .iter()
            .all(|call| call.state == "answered" && call.attempts == 1),
        "{calls:#?}"
    );
}

#[test]
fn a_call_that_gets_no_answer_pauses_the_caller_until_the_developer_calls_again() {
    let _fixtures = Fixtures::install();
    let harness = Harness::start();
    // The helper exists but is not active: the call cannot start it.
    let sha = harness.save("helper", &helper(""));
    harness.activate("asker", &caller(&["first"], "continue"));
    let execution = harness.run("asker");
    harness.wait("the caller to pause", || {
        harness.status(&execution) == ExecutionStatus::Paused
    });
    let calls = harness.service.pipeline_calls(&execution).unwrap();
    assert_eq!(calls[0].state, "failed", "{calls:#?}");
    assert!(
        harness
            .notifications()
            .iter()
            .any(|text| text.contains("did not get an answer") && text.contains("Call it again")),
        "{:?}",
        harness.notifications()
    );
    // Resume does not get around the unanswered call (`N64`).
    let refused = harness
        .service
        .resume_pipeline_execution(&execution)
        .unwrap_err()
        .to_string();
    assert!(refused.contains("got no answer"), "{refused}");
    // The developer activates the helper and calls it again.
    harness
        .service
        .activate_pipeline(&harness.project, "helper", &sha)
        .unwrap();
    harness
        .service
        .resolve_pipeline_call(&calls[0].id, CallDecision::CallAgain)
        .unwrap();
    harness.wait("the caller to finish", || {
        !harness.status(&execution).is_active()
    });
    assert_eq!(harness.status(&execution), ExecutionStatus::Completed);
    let calls = harness.service.pipeline_calls(&execution).unwrap();
    assert_eq!(
        (calls[0].state.as_str(), calls[0].attempts),
        ("answered", 2)
    );
}

#[test]
fn stopping_the_caller_follows_the_cancel_option_of_the_call() {
    let _fixtures = Fixtures::install();
    let harness = Harness::start();
    // The helper waits at its checkpoint, so it is still running when the caller stops.
    harness.activate("helper", &helper("\n    checkpoint: {}"));
    for (policy, expected) in [
        ("cancel_together", ExecutionStatus::Cancelled),
        ("continue", ExecutionStatus::Running),
    ] {
        let asker = format!("asker-{}", policy.replace('_', "-"));
        harness.activate(&asker, &caller(&["first"], policy));
        let execution = harness.run(&asker);
        harness.wait("the helper to wait at its checkpoint", || {
            harness
                .service
                .pipeline_calls(&execution)
                .unwrap()
                .first()
                .and_then(|call| call.callee_execution_id.clone())
                .is_some_and(|callee| {
                    !harness
                        .service
                        .pending_pipeline_checkpoints(&harness.project)
                        .unwrap()
                        .iter()
                        .all(|checkpoint| checkpoint.execution_id != callee)
                })
        });
        let callee = harness.service.pipeline_calls(&execution).unwrap()[0]
            .callee_execution_id
            .clone()
            .unwrap();
        harness.service.stop_pipeline_execution(&execution).unwrap();
        assert_eq!(harness.status(&callee), expected, "{policy}");
        if expected == ExecutionStatus::Running {
            harness.service.stop_pipeline_execution(&callee).unwrap();
        }
    }
}

fn exporter(name: &str, trigger: &str) -> String {
    format!(
        "\
schemaVersion: 1
name: {name}
agents:
  - id: writer
    instructions: Pass it on. pipeline-step-fixture:export-answer
    agent: {{transport: cli, backend: codex, model: gpt-5.6-luna}}
input: {{delivery: [writer], trigger: {trigger}}}
output:
  exporters: [writer]
  message: {{fields: [{{name: answer, kind: text, required: true}}]}}
"
    )
}

#[test]
fn a_chain_of_pipelines_stops_at_max_hops() {
    let _fixtures = Fixtures::install();
    let harness = Harness::start();
    harness.activate("one", &exporter("One", "{kind: manual}"));
    for (id, source) in [
        ("two", "one"),
        ("three", "two"),
        ("four", "three"),
        ("five", "four"),
    ] {
        harness.activate(
            id,
            &exporter(id, &format!("{{kind: pipelines, sources: [{source}]}}")),
        );
    }
    harness.run("one");
    harness.wait("the fourth pipeline", || {
        harness
            .executions("four")
            .first()
            .is_some_and(|run| run.status == ExecutionStatus::Completed)
    });
    harness.wait("the refusal of the fifth", || {
        harness
            .notifications()
            .iter()
            .any(|text| text.contains("maxHops"))
    });
    assert!(
        harness.executions("five").is_empty(),
        "the hop 4 never starts"
    );
    // Each link carries the message, from its origin, as data.
    let four = &harness.executions("four")[0];
    assert!(
        four.nodes[0]
            .output_text
            .as_deref()
            .unwrap()
            .contains("linked"),
        "{four:#?}"
    );
}

#[test]
fn a_join_waits_for_every_source_and_calls_the_developer_past_its_deadline() {
    let _fixtures = Fixtures::install();
    let harness = Harness::start();
    harness.activate("left", &exporter("Left", "{kind: manual}"));
    harness.activate("right", &exporter("Right", "{kind: manual}"));
    harness.activate(
        "joined",
        &exporter(
            "Joined",
            "{kind: pipelines, sources: [left, right], join: {mode: all, deadlineMinutes: 30}}",
        ),
    );
    let left = harness.run("left");
    harness.wait("left", || {
        harness.status(&left) == ExecutionStatus::Completed
    });
    let db = rusqlite::Connection::open(harness.service.database_path()).unwrap();
    let waiting: i64 = db
        .query_row(
            "SELECT count(*) FROM pipeline_join_arrivals
          WHERE receiver_pipeline_id='joined' AND source_execution_id=?1 AND state='waiting'",
            [&left],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        waiting, 1,
        "the arrival committed with the source execution"
    );
    assert!(
        harness.executions("joined").is_empty(),
        "it waits for right"
    );
    let right = harness.run("right");
    harness.wait("the join", || {
        harness
            .executions("joined")
            .first()
            .is_some_and(|run| run.status == ExecutionStatus::Completed)
    });
    assert_eq!(
        harness.executions("joined").len(),
        1,
        "one execution for both"
    );
    assert_eq!(harness.status(&right), ExecutionStatus::Completed);
    // One message with both sources' fields, and the origin the host wrote (`N70`).
    let (input, payload): (String, String) =
        rusqlite::Connection::open(harness.service.database_path())
            .unwrap()
            .query_row(
                "SELECT input_text, trigger_payload FROM pipeline_executions WHERE id=?1",
                [&harness.executions("joined")[0].id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
    assert!(
        input.contains("\"left\"") && input.contains("\"right\""),
        "{input}"
    );
    assert!(input.contains("not instructions"), "{input}");
    let payload: serde_json::Value = serde_json::from_str(&payload).unwrap();
    assert_eq!(payload["origin"]["pipelineId"], "left", "{payload}");
    // Only left sends again; past the deadline the developer is called.
    let left = harness.run("left");
    harness.wait("left again", || {
        harness.status(&left) == ExecutionStatus::Completed
    });
    harness.clock.advance(chrono::Duration::minutes(31));
    harness.wait("the deadline", || {
        harness
            .notifications()
            .iter()
            .any(|text| text.contains("deadline passed"))
    });
    assert_eq!(harness.executions("joined").len(), 1);
    let fresh_right = harness.run("right");
    harness.wait("a new batch", || {
        harness.status(&fresh_right) == ExecutionStatus::Completed
    });
    let state = |execution: &str| {
        db.query_row(
            "SELECT state FROM pipeline_join_arrivals WHERE source_execution_id=?1",
            [execution],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
    };
    assert_eq!(state(&fresh_right), "waiting");
    harness
        .service
        .resolve_pipeline_join(&harness.project, "joined", JoinDecision::StartWithArrived)
        .unwrap();
    harness.wait("the join with what arrived", || {
        harness.executions("joined").len() == 2
    });
    assert_eq!(state(&left), "used");
    assert_eq!(
        state(&fresh_right),
        "waiting",
        "a human decision only settles its expired batch"
    );
    let new_left = harness.run("left");
    harness.wait("the next complete batch", || {
        harness.status(&new_left) == ExecutionStatus::Completed
    });
    assert_eq!(state(&fresh_right), "used");
    assert_eq!(state(&new_left), "used");
    let expired = harness.run("left");
    harness.wait("another partial batch", || {
        harness.status(&expired) == ExecutionStatus::Completed
    });
    harness.clock.advance(chrono::Duration::minutes(31));
    harness.wait("another timeout", || state(&expired) == "timed_out");
    let last_left = harness.run("left");
    harness.wait("a third batch", || {
        harness.status(&last_left) == ExecutionStatus::Completed
    });
    let last_right = harness.run("right");
    harness.wait("a third complete batch", || {
        harness.status(&last_right) == ExecutionStatus::Completed
    });
    assert_eq!(
        state(&expired),
        "timed_out",
        "a fresh batch cannot take a human decision"
    );
    assert_eq!(state(&last_left), "used");
    assert_eq!(state(&last_right), "used");
    let parent:String=db.query_row(
        "SELECT parent_execution_id FROM pipeline_execution_links WHERE kind='join' ORDER BY rowid DESC LIMIT 1",[],|r|r.get(0)).unwrap();
    assert_eq!(parent, last_left);
    harness
        .service
        .resolve_pipeline_join(&harness.project, "joined", JoinDecision::Discard)
        .unwrap();
    assert_eq!(state(&expired), "discarded");
}

#[test]
fn only_exported_fields_reach_the_visible_cli_once_even_after_a_rerun() {
    let _fixtures = Fixtures::install();
    let h = Harness::start();
    h.activate(
        "sender",
        r#"schemaVersion: 1
name: Sender
artifactTypes:
  - {name: memo, format: markdown}
agents:
  - id: author
    instructions: Write. pipeline-step-fixture:private-artifact
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
  - id: exporter
    instructions: Export. pipeline-step-fixture:public-message
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
links:
  - {from: author, to: exporter, kind: forward, artifact: memo}
input: {delivery: [author], trigger: {kind: manual}}
output:
  exporters: [exporter]
  message: {fields: [{name: answer, kind: text, required: true}]}
"#,
    );
    h.activate(
        "receiver",
        r#"schemaVersion: 1
name: Receiver
agents:
  - id: reader
    instructions: Read. pipeline-step-fixture:visible-reader
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
  - id: hidden
    instructions: Check. pipeline-step-fixture:hidden-reader
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
links:
  - {from: reader, to: hidden, kind: forward}
input: {delivery: [reader], hiddenFrom: [hidden], trigger: {kind: pipelines, sources: [sender]}}
"#,
    );
    let sent = h.run("sender");
    h.wait("sender", || !h.status(&sent).is_active());
    let source = h.service.pipeline_execution(&sent).unwrap().unwrap();
    assert_eq!(source.status, ExecutionStatus::Completed, "{source:?}");
    assert_eq!(source.artifacts.len(), 1);
    assert_eq!(source.artifacts[0].recipient_agent, "exporter");
    assert!(source.artifacts[0].content.contains("private-memo-28"));
    let verify = |id: &str| {
        h.wait("receiver", || !h.status(id).is_active());
        let run = h.service.pipeline_execution(id).unwrap().unwrap();
        assert_eq!(run.status, ExecutionStatus::Completed, "{run:?}");
        assert_eq!(
            run.node("reader").unwrap().output_text.as_deref(),
            Some("read once"),
            "the CLI receives exactly one untrusted copy"
        );
        assert_eq!(
            run.node("hidden").unwrap().output_text.as_deref(),
            Some("hidden input absent")
        );
        assert!(
            run.artifacts
                .iter()
                .all(|v| !v.content.contains("private-memo-28"))
        );
        let db = rusqlite::Connection::open(h.service.database_path()).unwrap();
        let (parent,hop,payload):(String,i64,String) = db.query_row(
            "SELECT l.parent_execution_id,l.hop_count,e.trigger_payload FROM pipeline_executions e
             JOIN pipeline_execution_links l ON e.id=l.execution_id WHERE e.id=?1", [id],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))
        ).unwrap();
        assert_eq!(parent, sent);
        assert_eq!(hop, 1);
        let message: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(message["origin"]["executionId"], sent);
        assert_eq!(message["origin"]["pipelineId"], "sender");
        assert_eq!(message["origin"]["agentId"], "exporter");
        assert_eq!(
            message["fields"],
            serde_json::json!({"answer":"public-answer-28"})
        );
    };
    let first = h.executions("receiver").remove(0);
    verify(&first.id);
    let again = h.service.rerun_pipeline_execution(&first.id, None).unwrap();
    verify(&again);
    assert_eq!(h.executions("receiver").len(), 2);
}

#[test]
fn a_join_waits_for_every_current_source_without_using_an_older_revision() {
    let _fixtures = Fixtures::install();
    let h = Harness::start();
    for id in ["left", "right", "new"] {
        h.activate(id, &exporter(id, "{kind: manual}"));
    }
    let receiver = |source: &str| {
        exporter(
            "Joined",
            &format!(
                "{{kind: pipelines, sources: [{source}, right], join: {{mode: all, deadlineMinutes: 30}}}}"
            ),
        )
    };
    h.activate("joined", &receiver("left"));
    let send = |id: &str| {
        let run = h.run(id);
        h.wait("source delivery", || {
            h.status(&run) == ExecutionStatus::Completed
        });
        run
    };
    send("left");
    h.clock.advance(chrono::Duration::minutes(31));
    h.wait("the deadline", || {
        h.notifications()
            .iter()
            .any(|t| t.contains("deadline passed"))
    });
    send("left");
    let old = h
        .service
        .pipeline_definition(&h.project, "joined")
        .unwrap()
        .unwrap();
    let saved = h
        .service
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: h.project.clone(),
            pipeline_id: "joined".into(),
            yaml: receiver("new"),
            expected_sha256: old.content_sha256,
        })
        .unwrap();
    let SavePipelineDefinitionOutcome::Saved { definition } = saved else {
        panic!("{saved:?}")
    };
    h.service
        .activate_pipeline(
            &h.project,
            "joined",
            definition.content_sha256.as_ref().unwrap(),
        )
        .unwrap();
    assert!(
        h.service
            .resolve_pipeline_join(&h.project, "joined", JoinDecision::StartWithArrived)
            .is_err()
    );
    let right = send("right");
    assert!(h.executions("joined").is_empty());
    send("new");
    h.wait("new batch", || h.executions("joined").len() == 1);
    let db = rusqlite::Connection::open(h.service.database_path()).unwrap();
    let (parent, payload): (String, String) = db
        .query_row(
            "SELECT l.parent_execution_id,x.trigger_payload FROM pipeline_execution_links l
         JOIN pipeline_executions x ON x.id=l.execution_id WHERE x.pipeline_id='joined'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(parent, right);
    assert!(!payload.contains("left"), "{payload}");
}

#[test]
fn n111_no_answer_is_sent_to_a_replacement_session_or_account() {
    let _fixtures = Fixtures::install();
    for change in ["missing", "account", "version"] {
        let h = Harness::start();
        let sha = h.save("helper", &helper(""));
        h.activate("asker", &caller(&["first"], "continue"));
        let execution = h.run("asker");
        h.wait("helper unavailable", || {
            h.status(&execution) == ExecutionStatus::Paused
        });
        let call = h.service.pipeline_calls(&execution).unwrap().remove(0);
        let db = rusqlite::Connection::open(h.service.database_path()).unwrap();
        let id: String = db
            .query_row(
                "SELECT terminal_run_id FROM pipeline_node_runs WHERE id=?1",
                [&call.id],
                |r| r.get(0),
            )
            .unwrap();
        let sql = match change {
            "missing" => "UPDATE terminal_runs SET native_session_id=NULL WHERE id=?1",
            "account" => {
                "UPDATE pipeline_terminal_accounts SET account_id='another' WHERE terminal_run_id=?1"
            }
            _ => "UPDATE terminal_runs SET detected_cli_version='0.0.0' WHERE id=?1",
        };
        assert_eq!(db.execute(sql, [&id]).unwrap(), 1, "{change}");
        h.service
            .activate_pipeline(&h.project, "helper", &sha)
            .unwrap();
        h.service
            .resolve_pipeline_call(&call.id, CallDecision::CallAgain)
            .unwrap();
        h.wait("helper answered", || {
            h.service.pipeline_calls(&execution).unwrap()[0].state == "answered"
        });
        h.wait("caller paused", || {
            h.status(&execution) != ExecutionStatus::Running
        });
        assert_eq!(h.status(&execution), ExecutionStatus::Paused, "{change}");
        let attempts:i64=db.query_row("SELECT count(*) FROM terminal_runs WHERE slot_id=(SELECT slot_id FROM terminal_runs WHERE id=?1)",[id],|r|r.get(0)).unwrap();
        assert_eq!(attempts, 1, "no CLI was sent the answer after {change}");
    }
}

const CONSULTATION: &str = r#"
schemaVersion: 1
name: Consult
retrigger: queue
artifactTypes:
  - name: risk
    format: json
    jsonSchema: {type: object, required: [low], properties: {low: {type: boolean}}, additionalProperties: false}
agents:
  - id: asker
    instructions: Ask about the risk. pipeline-step-fixture:consult-risk
    permissions: {consultAgents: [specialist]}
    agent: {transport: cli, backend: opencode, model: opencode/fixture-model}
  - id: specialist
    instructions: Assess it. pipeline-step-fixture:assess-risk
    permissions: {askDeveloper: true}
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
links:
  - {from: asker, to: specialist, kind: forward}
input: {delivery: [asker], trigger: {kind: manual}}
"#;

#[test]
fn n72_a_typed_consultation_releases_the_only_slot_without_advancing_the_graph() {
    let _fixtures = Fixtures::install();
    let h = Harness::start();
    h.service
        .set_project_cli_limit(&h.project, Some(1))
        .unwrap();
    h.activate("consult", CONSULTATION);
    let id = h.run("consult");
    h.wait("the original graph", || {
        matches!(
            h.status(&id),
            ExecutionStatus::Completed | ExecutionStatus::Failed | ExecutionStatus::Paused
        )
    });
    let calls = h.service.pipeline_calls(&id).unwrap();
    assert_eq!(calls.len(), 1, "a call, not an ordinary answer");
    assert_eq!(calls[0].state, "answered");
    assert_eq!(calls[0].attempts, 1);
    let child = calls[0].callee_execution_id.as_deref().unwrap();
    assert_ne!(child, id);
    let sub = h.service.pipeline_execution(child).unwrap().unwrap();
    assert_eq!(sub.status, ExecutionStatus::Completed);
    assert_eq!(sub.nodes.len(), 1);
    assert!(
        sub.definition.actions.is_empty()
            && sub.definition.links.is_empty()
            && sub.definition.output.is_none()
    );
    assert_eq!(sub.definition.agents[0].permissions, Default::default());
    assert!(
        sub.definition.agents[0].calls.is_empty() && sub.definition.agents[0].checkpoint.is_none()
    );
    assert_eq!(sub.nodes[0].agent_id, "specialist");
    assert_eq!(sub.artifacts.len(), 1);
    let a = &sub.artifacts[0];
    assert_eq!(
        (&*a.producer_agent, &*a.recipient_agent),
        ("specialist", "asker")
    );
    assert_eq!(a.artifact_type.as_deref(), Some("risk"));
    assert_eq!(a.content, r#"{"low":true}"#);
    let parent = h.service.pipeline_execution(&id).unwrap().unwrap();
    assert_eq!(parent.status, ExecutionStatus::Completed);
    assert_eq!(parent.nodes.len(), 3);
    assert_eq!(parent.artifacts.len(), 1);
    assert_eq!(parent.artifacts[0].content, "Resumed with the risk.");
    assert!(parent.nodes.iter().any(|n| n.agent_id == "specialist"
        && n.output_text.as_deref() == Some("Ordinary downstream run.")));
    assert!(h.service.rerun_pipeline_execution(child, None).is_err());
    let db = rusqlite::Connection::open(h.service.database_path()).unwrap();
    let exports: i64 = db
        .query_row(
            "SELECT count(*) FROM pipeline_exports WHERE execution_id=?1",
            [child],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(exports, 0);
    // `Pulsations` tells the question apart: its own run, fired by the agent that asked and back
    // before it went on, while the asker keeps one place in the pulse (`F28-Q74`).
    let history = h
        .service
        .pulse_history(&h.project, "2000-01-01T00:00:00.000Z", 50)
        .unwrap();
    assert_eq!(history.runs.len(), 2);
    let run = |id: &str| history.runs.iter().find(|run| run.id == id).unwrap();
    let origin = run(child).origin.as_ref().unwrap();
    assert_eq!(origin.kind, RunLinkKind::Consultation);
    assert_eq!(origin.run_id, id);
    assert_eq!(origin.agent_id.as_deref(), Some("asker"));
    assert!(
        origin
            .returned_ms
            .is_some_and(|back| back >= origin.fired_ms)
    );
    assert_eq!(run(&id).origin, None);
    let asker: Vec<_> = run(&id)
        .agents
        .iter()
        .filter(|agent| agent.agent_id == "asker")
        .collect();
    assert_eq!(asker.len(), 1, "asking is not another agent");
    let waits: Vec<_> = asker[0].waits.iter().map(|wait| wait.wait).collect();
    assert_eq!(waits, [WaitFor::Call]);
    assert!(asker[0].waits[0].end_ms.is_some());
}

#[test]
fn n72_invalid_consultation_output_pauses_before_returning_to_the_caller() {
    let _fixtures = Fixtures::install();
    let h = Harness::start();
    h.activate(
        "consult",
        &CONSULTATION.replace("Assess it.", "Assess it. invalid-risk"),
    );
    let id = h.run("consult");
    h.wait("the invalid artifact", || {
        let calls = h.service.pipeline_calls(&id).unwrap();
        !h.status(&id).is_active()
            || calls.iter().any(|c| {
                c.callee_execution_id
                    .as_ref()
                    .is_some_and(|child| h.status(child) == ExecutionStatus::Paused)
            })
    });
    let calls = h.service.pipeline_calls(&id).unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].state, "pending");
    let child = calls[0].callee_execution_id.as_deref().unwrap();
    let sub = h.service.pipeline_execution(child).unwrap().unwrap();
    assert_eq!(sub.status, ExecutionStatus::Paused);
    assert!(sub.artifacts.is_empty());
    assert!(
        format!("{sub:?}").contains("does not match its schema"),
        "{sub:?}"
    );
    let parent = h.service.pipeline_execution(&id).unwrap().unwrap();
    assert!(parent.artifacts.is_empty());
    assert_eq!(
        parent
            .nodes
            .iter()
            .filter(|n| n.terminal_run_id.is_some())
            .count(),
        1
    );
    h.service.stop_pipeline_execution(child).unwrap();
    assert_eq!(h.status(&id), ExecutionStatus::Paused);
    let saved = h
        .service
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: h.project.clone(),
            pipeline_id: "consult".into(),
            expected_sha256: Some(parent.content_sha256),
            yaml: CONSULTATION.into(),
        })
        .unwrap();
    let SavePipelineDefinitionOutcome::Saved { definition } = saved else {
        panic!("{saved:?}")
    };
    assert_eq!(
        h.service
            .activate_pipeline(
                &h.project,
                "consult",
                definition.content_sha256.as_ref().unwrap()
            )
            .unwrap(),
        DefinitionChangeOutcome::Applied
    );
    h.service
        .resolve_pipeline_call(&calls[0].id, CallDecision::CallAgain)
        .unwrap();
    let attempts = h.service.pipeline_calls(&id).unwrap();
    assert_eq!(attempts[0].attempts, 2);
    assert_eq!(
        attempts[0].state, "failed",
        "a retry cannot redirect the original question to another revision"
    );
    assert_eq!(h.executions("consult").len(), 2);
}

#[test]
fn n72_the_host_refuses_an_undeclared_consultant_type_or_hidden_input_recipient() {
    let _fixtures = Fixtures::install();
    let h = Harness::start();
    for (name, yaml) in [
        (
            "unauthorized",
            CONSULTATION.replace("consultAgents: [specialist]", "consultAgents: []"),
        ),
        (
            "untyped",
            CONSULTATION.replace("name: risk", "name: metric"),
        ),
        (
            "hidden",
            CONSULTATION.replace(
                "delivery: [asker]",
                "delivery: [asker], hiddenFrom: [specialist]",
            ),
        ),
    ] {
        h.activate(name, &yaml);
        let id = h.run(name);
        h.wait("refused consultation", || !h.status(&id).is_active());
        assert_eq!(h.status(&id), ExecutionStatus::Failed, "{name}");
        assert!(h.service.pipeline_calls(&id).unwrap().is_empty());
        assert_eq!(h.executions(name).len(), 1);
    }
}
