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
    CallDecision, CreateProjectRequest, JoinDecision, PersistenceService,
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
    std::thread::sleep(Duration::from_millis(1500));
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
    harness
        .service
        .resolve_pipeline_join(&harness.project, "joined", JoinDecision::StartWithArrived)
        .unwrap();
    harness.wait("the join with what arrived", || {
        harness.executions("joined").len() == 2
    });
}
