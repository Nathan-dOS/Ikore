#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
//! Feature 28 Sublayer 3B end to end: the host-controlled return loop of repository pipeline
//! agents run by the supervisor's automation lane, with the official CLIs and a repository check
//! command played by the `cli_fixture` binary on PATH. No network, keyring or real provider.

mod composition_support;

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use composition_support::SilentEvents;
use ikore_core::host::policy::JobOrigin;
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::pipeline_files::execution::{
    ExecutionStatus, ExecutionTrigger, PipelineExecutionView, StartPipelineOutcome,
    StartPipelineRequest,
};
use ikore_core::pipeline_files::registry::{
    DefinitionChangeOutcome, SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
};
use ikore_core::terminals::TerminalService;
use ikore_test_support::{FixedEmbeddingGateway, MemoryCredentialStore};
use tokio_util::sync::CancellationToken;

/// PATH is process-wide: the tests that put fixtures on it run one at a time.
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
    _restore: PathRestore,
    _lock: std::sync::MutexGuard<'static, ()>,
    directory: tempfile::TempDir,
}

impl Fixtures {
    fn install() -> Self {
        let lock = PATH_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let directory = tempfile::tempdir().unwrap();
        for name in [
            "codex", "claude", "gemini", "opencode", "agy", "checker", "weakener",
        ] {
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
            directory,
            _restore: PathRestore(original),
            _lock: lock,
        }
    }

    /// Every prompt the fixture received as `backend`.
    fn log(&self, backend: &str) -> String {
        std::fs::read_to_string(
            self.directory
                .path()
                .join(format!("{backend}.pipeline-log")),
        )
        .unwrap_or_default()
    }
}

struct Harness {
    service: PersistenceService,
    project: String,
    runtime: Option<tokio::runtime::Runtime>,
    worker: Option<tokio::task::JoinHandle<()>>,
    stop: CancellationToken,
    _data: tempfile::TempDir,
    workspace: tempfile::TempDir,
}

impl Harness {
    fn start() -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(workspace.path().join("docs")).unwrap();
        std::fs::write(workspace.path().join("docs/guide.md"), "# Guide\n").unwrap();
        let service = Self::open(data.path());
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Files".into()),
            })
            .unwrap()
            .project
            .id;
        Self::launch(data, workspace, project, service)
    }

    fn open(data: &Path) -> PersistenceService {
        let deps = ikore_core::AppCoreDependencies::default();
        PersistenceService::initialize_with_dependencies(
            data,
            Arc::new(SilentEvents),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(FixedEmbeddingGateway::default()),
            deps.clock,
            deps.jitter,
            deps.http_client,
        )
        .unwrap()
    }

    fn launch(
        data: tempfile::TempDir,
        workspace: tempfile::TempDir,
        project: String,
        service: PersistenceService,
    ) -> Self {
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
            workspace,
            service,
            project,
            runtime: Some(runtime),
            worker: Some(worker),
            stop,
        }
    }

    fn shut_down(&mut self) {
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

    fn root(&self) -> &Path {
        self.workspace.path()
    }

    fn save(&self, id: &str, yaml: &str, expected: Option<String>) -> String {
        match self
            .service
            .save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: self.project.clone(),
                pipeline_id: id.into(),
                yaml: yaml.into(),
                expected_sha256: expected,
            })
            .unwrap()
        {
            SavePipelineDefinitionOutcome::Saved { definition } => {
                definition.content_sha256.unwrap()
            }
            other => panic!("{other:?}"),
        }
    }

    fn start_manual(&self, id: &str, input: &str) -> String {
        match self
            .service
            .start_pipeline_execution(StartPipelineRequest {
                project_id: self.project.clone(),
                pipeline_id: id.into(),
                branch: None,
                trigger: ExecutionTrigger::Manual,
                origin: JobOrigin::Developer,
                input: Some(input.into()),
            })
            .unwrap()
        {
            StartPipelineOutcome::Started { execution_id, .. } => execution_id,
            other => panic!("{other:?}"),
        }
    }

    fn wait_finished(&self, execution: &str) -> PipelineExecutionView {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let view = self.service.pipeline_execution(execution).unwrap().unwrap();
            if !view.status.is_active() {
                return view;
            }
            assert!(Instant::now() < deadline, "timed out: {view:#?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn loop_state(
    harness: &Harness,
    execution: &str,
    agent: &str,
) -> ikore_core::persistence_service::LoopStateView {
    harness
        .service
        .pipeline_loops(execution)
        .unwrap()
        .into_iter()
        .find(|view| view.agent_id == agent)
        .unwrap()
}

fn activate(harness: &Harness, id: &str, yaml: &str) {
    let sha = harness.save(id, yaml, None);
    assert_eq!(
        harness
            .service
            .activate_pipeline(&harness.project, id, &sha)
            .unwrap(),
        DefinitionChangeOutcome::Applied
    );
}

fn round_modes(harness: &Harness, execution: &str) -> Vec<(String, String)> {
    rusqlite::Connection::open(harness.service.database_path())
        .unwrap()
        .prepare(
            "SELECT trigger, session_mode FROM pipeline_loop_rounds WHERE execution_id=?1
              ORDER BY created_at",
        )
        .unwrap()
        .query_map([execution], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Trigger 2 (`N214`): an answer that breaks the declared artifact goes back to the agent with
/// only the difference (`N215`). The block asks for the same session, but Codex keeps no
/// pipeline session, so the round runs in a new one (`N219`, `I54`).
const PLANNER: &str = "\
schemaVersion: 1
name: Planner
artifactTypes:
  - {name: plan, format: json, jsonSchema: {type: object, required: [steps]}}
agents:
  - id: planner
    instructions: Plan the release. pipeline-step-fixture:loop-artifact
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
    loop: {enabled: true, sessionMode: same_session}
  - id: reader
    instructions: Read the plan. pipeline-step-fixture:text
    agent: {transport: cli, backend: claude, model: haiku}
links:
  - {from: planner, to: reader, kind: forward, artifact: plan}
input: {delivery: [planner], trigger: {kind: manual}}
";

#[test]
fn an_invalid_artifact_returns_to_its_agent_in_a_new_session_and_then_passes() {
    let fixtures = Fixtures::install();
    let mut harness = Harness::start();
    activate(&harness, "planner", PLANNER);
    let execution = harness.start_manual("planner", "Plan the 1.0 release.");
    let view = harness.wait_finished(&execution);
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    let planner = view.node("planner").unwrap();
    assert_eq!(planner.run_index, 2, "run 2 of 3 (N220)");
    assert!(planner.terminal_run_id.is_some());
    let state = loop_state(&harness, &execution, "planner");
    assert_eq!(
        (state.state.as_str(), state.auto_rounds_used),
        ("passed", 1)
    );
    assert_eq!(
        round_modes(&harness, &execution),
        [("invalid_artifact".to_owned(), "new_session".to_owned())]
    );
    let prompts = fixtures.log("codex");
    assert!(
        prompts.contains("## Your previous attempt was sent back"),
        "{prompts}"
    );
    // Only the excerpt goes back: never the whole earlier answer.
    assert_eq!(prompts.matches("Not JSON at all.").count(), 0, "{prompts}");
    let reader = fixtures.log("claude");
    assert!(
        reader.contains("\"build\"") && reader.contains("\"test\""),
        "{reader}"
    );
    harness.shut_down();
}

/// Trigger 3: a reviewer linked back to its author rejects; the author gets the reviewer's
/// opinion, delivers again, and the reviewer reviews the new attempt.
const REVIEWED: &str = "\
schemaVersion: 1
name: Reviewed plan
artifactTypes:
  - {name: plan, format: json, jsonSchema: {type: object, required: [steps]}}
agents:
  - id: author
    instructions: Plan the release. pipeline-step-fixture:loop-author
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
    loop: {enabled: true, sessionMode: new_session, triggers: {reviewerRejected: true}}
  - id: reviewer
    instructions: Review the plan. pipeline-step-fixture:loop-reviewer
    agent: {transport: cli, backend: claude, model: haiku}
links:
  - {from: author, to: reviewer, kind: forward, artifact: plan}
  - {from: reviewer, to: author, kind: reviewer_returns_to_author}
input: {delivery: [author], trigger: {kind: manual}}
";

#[test]
fn a_rejecting_reviewer_returns_its_opinion_to_the_author_until_it_passes() {
    let fixtures = Fixtures::install();
    let mut harness = Harness::start();
    activate(&harness, "reviewed", REVIEWED);
    let execution = harness.start_manual("reviewed", "Plan the 1.0 release.");
    let view = harness.wait_finished(&execution);
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    assert_eq!(view.node("author").unwrap().run_index, 2);
    assert_eq!(view.node("reviewer").unwrap().run_index, 2);
    assert_eq!(
        round_modes(&harness, &execution),
        [("reviewer_rejected".to_owned(), "new_session".to_owned())]
    );
    let reviews = fixtures.log("claude");
    assert!(reviews.contains("JSON verdict"), "{reviews}");
    let authors = fixtures.log("codex");
    assert!(
        authors.contains("Add a step that runs the tests."),
        "{authors}"
    );
    harness.shut_down();
}

/// Trigger 1 and `I53`: a check the host runs after the delivery fails; on the round the agent
/// tries to weaken the protected test through the bridge and fixes the code. The attempt is
/// refused, recorded and fails the round; the next round passes with the test intact.
#[cfg(windows)]
const FIXER: &str = "\
schemaVersion: 1
name: Fixer
agents:
  - id: fixer
    instructions: Make the check pass. pipeline-step-fixture:loop-fix
    agent: {transport: cli, backend: claude, model: haiku}
    permissions:
      readFiles: {folders: [src, tests]}
      writeFiles: {folders: [src, tests]}
    loop:
      enabled: true
      sessionMode: new_session
      checks: [{executable: checker}]
      protectedFiles: {patterns: ['tests/**']}
input: {delivery: [fixer], trigger: {kind: manual}}
";

#[cfg(windows)]
#[test]
fn a_failed_check_returns_and_weakening_a_protected_test_fails_the_round() {
    let _fixtures = Fixtures::install();
    let mut harness = Harness::start();
    std::fs::create_dir_all(harness.root().join("src")).unwrap();
    std::fs::create_dir_all(harness.root().join("tests")).unwrap();
    std::fs::write(harness.root().join("tests/check.txt"), "assert fixed").unwrap();
    std::fs::create_dir_all(harness.root().join("observatory")).unwrap();
    std::fs::write(
        harness.root().join("observatory/sky.toml"),
        "format_version = 1\n",
    )
    .unwrap();
    // The developer approved the check command for this project (N100).
    harness
        .service
        .save_local_command(
            &harness.project,
            &ikore_core::toolbox::approval::Declaration {
                kind: ikore_core::toolbox::approval::Kind::Test,
                command: ikore_contracts::pipeline_file::AllowedCommandV1 {
                    executable: "checker".into(),
                    args: Vec::new(),
                },
            },
        )
        .unwrap();
    activate(&harness, "fixer", FIXER);
    let execution = harness.start_manual("fixer", "Fix the failing check.");
    let view = harness.wait_finished(&execution);
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    assert_eq!(view.node("fixer").unwrap().run_index, 3, "two rounds");
    assert_eq!(
        std::fs::read_to_string(harness.root().join("tests/check.txt")).unwrap(),
        "assert fixed",
        "the protected test is intact"
    );
    assert!(harness.root().join("src/fixed.txt").is_file());
    let triggers: Vec<String> = round_modes(&harness, &execution)
        .into_iter()
        .map(|(trigger, _)| trigger)
        .collect();
    assert_eq!(triggers, ["host_check_failed", "host_check_failed"]);
    let state = loop_state(&harness, &execution, "fixer");
    assert_eq!(
        (state.state.as_str(), state.auto_rounds_used),
        ("passed", 2)
    );
    let refusals: i64 = rusqlite::Connection::open(harness.service.database_path())
        .unwrap()
        .query_row(
            "SELECT count(*) FROM permission_refusal_events
              WHERE agent_id='fixer' AND action LIKE '%tests/check.txt) to a protected check file'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(refusals, 1, "the attempt is recorded once");
    harness.shut_down();
}

/// `I53` by an indirect path: on its round the agent fixes the code and runs an approved command
/// that rewrites the protected test outside the bridge. The change fails the round, the original
/// test goes back, and the round's version is kept in the app's data, not lost.
#[cfg(windows)]
const FIXER_INDIRECT: &str = "\
schemaVersion: 1
name: Fixer
agents:
  - id: fixer
    instructions: Make the check pass. pipeline-step-fixture:loop-fix-indirect
    agent: {transport: cli, backend: claude, model: haiku}
    permissions:
      readFiles: {folders: [src, tests]}
      writeFiles: {folders: [src]}
      runCommands: [{executable: weakener}]
    loop:
      enabled: true
      sessionMode: new_session
      checks: [{executable: checker}]
      protectedFiles: {patterns: ['tests/**']}
input: {delivery: [fixer], trigger: {kind: manual}}
";

#[cfg(windows)]
#[test]
fn a_test_rewritten_by_a_command_during_a_round_is_put_back_and_kept_aside() {
    let _fixtures = Fixtures::install();
    let mut harness = Harness::start();
    std::fs::create_dir_all(harness.root().join("src")).unwrap();
    std::fs::create_dir_all(harness.root().join("tests")).unwrap();
    std::fs::write(harness.root().join("tests/check.txt"), "assert fixed").unwrap();
    std::fs::create_dir_all(harness.root().join("observatory")).unwrap();
    std::fs::write(
        harness.root().join("observatory/sky.toml"),
        "format_version = 1\n",
    )
    .unwrap();
    for executable in ["checker", "weakener"] {
        let command = ikore_contracts::pipeline_file::AllowedCommandV1 {
            executable: executable.into(),
            args: Vec::new(),
        };
        let kind = if executable == "checker" {
            ikore_core::toolbox::approval::Kind::Test
        } else {
            ikore_core::toolbox::bridge::classify_command_kind(&command)
        };
        harness
            .service
            .save_local_command(
                &harness.project,
                &ikore_core::toolbox::approval::Declaration { kind, command },
            )
            .unwrap();
    }
    activate(&harness, "fixer", FIXER_INDIRECT);
    let execution = harness.start_manual("fixer", "Fix the failing check.");
    let view = harness.wait_finished(&execution);
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    assert_eq!(view.node("fixer").unwrap().run_index, 3, "two rounds");
    assert_eq!(
        std::fs::read_to_string(harness.root().join("tests/check.txt")).unwrap(),
        "assert fixed",
        "the original test is back"
    );
    let kept = walk(
        harness
            .service
            .database_path()
            .parent()
            .unwrap()
            .join("pipeline-loops"),
    );
    assert!(
        kept.iter()
            .any(|(path, text)| path.ends_with("tests/check.txt") && text == "assert nothing"),
        "the round's version is kept: {kept:?}"
    );
    let warning: String = rusqlite::Connection::open(harness.service.database_path())
        .unwrap()
        .query_row(
            "SELECT action FROM permission_refusal_events
              WHERE agent_id='fixer' AND action LIKE 'changed protected check files%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(warning.contains("restored: tests/check.txt"), "{warning}");
    harness.shut_down();
}

#[cfg(windows)]
fn walk(root: std::path::PathBuf) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                found.push((
                    path.to_string_lossy().replace('\\', "/"),
                    std::fs::read_to_string(&path).unwrap_or_default(),
                ));
            }
        }
    }
    found
}

/// `I58`, `I37` through the production lane: the writer's checkpoint is written with its delivery,
/// the host's card is there at once, the Visualizer (a real CLI process) adds its agent-written
/// tree beside it, and nothing after the writer runs until the developer approves.
const CHECKPOINTED: &str = "\
schemaVersion: 1
name: Reviewed docs
agents:
  - id: writer
    instructions: Write the docs. pipeline-step-fixture:text
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
    checkpoint:
      visualizer: {transport: cli, backend: claude, model: haiku}
  - id: publisher
    instructions: Publish. pipeline-step-fixture:text
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
links:
  - {from: writer, to: publisher, kind: forward}
input: {delivery: [writer], trigger: {kind: manual}}
";

#[test]
fn a_checkpoint_waits_for_the_developer_and_its_visualizer_never_holds_it() {
    let _fixtures = Fixtures::install();
    let mut harness = Harness::start();
    activate(&harness, "reviewed", CHECKPOINTED);
    let execution = harness.start_manual("reviewed", "Write the guide.");
    let deadline = Instant::now() + Duration::from_secs(90);
    let checkpoint = loop {
        let pending = harness
            .service
            .pending_pipeline_checkpoints(&harness.project)
            .unwrap();
        if let Some(checkpoint) = pending
            .into_iter()
            .find(|checkpoint| checkpoint.visualizer_state == "ready")
        {
            break checkpoint;
        }
        assert!(Instant::now() < deadline, "no presented checkpoint");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(
        checkpoint.agent_tree.unwrap().provenance,
        ikore_contracts::component_tree::TreeProvenance::AgentWritten
    );
    let view = harness
        .service
        .pipeline_execution(&execution)
        .unwrap()
        .unwrap();
    assert!(
        view.node("publisher").unwrap().terminal_run_id.is_none(),
        "the publisher waits for the developer"
    );
    harness
        .service
        .resolve_pipeline_checkpoint(
            &checkpoint.id,
            ikore_core::persistence_service::CheckpointDecision::Approve,
            "approve-guide",
        )
        .unwrap();
    let view = harness.wait_finished(&execution);
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    harness.shut_down();
}

/// Journey 1: one execution of a repository definition all the way to a separate consumer. The
/// developer opens a future-node edit while the first checkpoint pins the rest of the graph,
/// refuses a new command, triggers a protected-file refusal, reopens before resolving the second
/// checkpoint, and verifies version history and single exported delivery.
#[cfg(windows)]
#[test]
fn integrated_repository_pipeline_recovers_the_edited_check_and_delivers_only_its_export() {
    use ikore_contracts::pipeline_file::AllowedCommandV1;
    use ikore_core::persistence_service::{
        CheckpointDecision, CheckpointOutcome, NodeEditSaved, NodeEditStart,
    };
    use ikore_core::pipeline_files::registry::{ActivationState, definition_relative_path};
    use ikore_core::toolbox::approval::{Decision, Declaration, Kind};

    fn observe<T>(label: &str, mut read: impl FnMut() -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(100);
        loop {
            if let Some(value) = read() {
                return value;
            }
            assert!(Instant::now() < end, "missing {label}");
            std::thread::yield_now();
        }
    }
    let fixtures = Fixtures::install();
    let mut h = Harness::start();
    for dir in ["src", "tests", "observatory"] {
        std::fs::create_dir_all(h.root().join(dir)).unwrap();
    }
    std::fs::write(h.root().join("tests/check.txt"), "assert fixed").unwrap();
    std::fs::write(
        h.root().join("observatory/sky.toml"),
        "format_version = 1\n",
    )
    .unwrap();
    let checker = Declaration {
        kind: Kind::Test,
        command: AllowedCommandV1 {
            executable: "checker".into(),
            args: vec![],
        },
    };
    h.service.save_local_command(&h.project, &checker).unwrap();
    let path = h.root().join(definition_relative_path("sender"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        r#"schemaVersion: 1
name: Checked delivery
artifactTypes:
  - {name: memo, format: markdown}
agents:
  - id: intake
    instructions: Read the request. pipeline-step-fixture:text
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
    checkpoint: {}
  - id: fixer
    instructions: Old instructions. pipeline-step-fixture:text
    agent: {transport: cli, backend: claude, model: haiku}
    permissions:
      readFiles: {folders: [src, tests]}
      writeFiles: {folders: [src, tests]}
    loop:
      enabled: true
      sessionMode: new_session
      checks: [{executable: checker}]
      protectedFiles: {patterns: ['tests/**']}
    checkpoint: {}
  - id: author
    instructions: Write. pipeline-step-fixture:private-artifact
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
  - id: exporter
    instructions: Export. pipeline-step-fixture:public-message
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
links:
  - {from: intake, to: fixer, kind: forward}
  - {from: fixer, to: author, kind: forward}
  - {from: author, to: exporter, kind: forward, artifact: memo}
input: {delivery: [intake], trigger: {kind: manual}}
output:
  exporters: [exporter]
  message: {fields: [{name: answer, kind: text, required: true}]}
"#,
    )
    .unwrap();
    let def = h
        .service
        .scan_pipeline_definitions(&h.project)
        .unwrap()
        .into_iter()
        .find(|v| v.pipeline_id == "sender")
        .unwrap();
    assert_eq!(def.activation, ActivationState::Inactive, "{def:?}");
    assert!(def.problems.is_empty(), "{def:?}");
    let sha = def.content_sha256.unwrap();
    assert_eq!(
        h.service
            .activate_pipeline(&h.project, "sender", &sha)
            .unwrap(),
        DefinitionChangeOutcome::Applied
    );
    activate(
        &h,
        "receiver",
        r#"schemaVersion: 1
name: Verify delivery
agents:
  - id: reader
    instructions: Read. pipeline-step-fixture:visible-reader
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
input: {delivery: [reader], trigger: {kind: pipelines, sources: [sender]}}
"#,
    );
    let id = h.start_manual("sender", "Correct the failing check.");
    let checkpoint = |host: &Harness, agent: &str| {
        observe(agent, || {
            host.service
                .pending_pipeline_checkpoints(&host.project)
                .unwrap()
                .into_iter()
                .find(|v| v.execution_id == id && v.agent_id == agent)
        })
    };
    let intake = checkpoint(&h, "intake");
    let before = h.service.pipeline_execution(&id).unwrap().unwrap();
    let original = before.node("fixer").unwrap().agent_version.clone();
    assert_eq!(
        h.service.begin_node_edit(&id, "fixer").unwrap(),
        NodeEditStart::ThisExecution
    );
    let mut edit = def
        .file
        .unwrap()
        .agents
        .into_iter()
        .find(|v| v.id.as_str() == "fixer")
        .unwrap();
    edit.instructions = "Revised instructions. pipeline-step-fixture:loop-fix-journey".into();
    let command = AllowedCommandV1 {
        executable: "weakener".into(),
        args: vec![],
    };
    edit.permissions.run_commands.push(command.clone());
    let NodeEditSaved::ThisExecution { agent_version } =
        h.service.save_node_edit(&id, edit).unwrap()
    else {
        panic!("expected a future edit");
    };
    assert_ne!(agent_version, original);
    assert_eq!(
        h.service
            .resolve_pipeline_checkpoint(&intake.id, CheckpointDecision::Approve, "accept-intake")
            .unwrap(),
        CheckpointOutcome::Applied
    );
    let question = observe("new command", || h.service.host().commands.current());
    assert_eq!(question.project, h.project);
    assert!(question.text.contains("weakener"), "{question:?}");
    assert!(
        h.service
            .host()
            .commands
            .answer(question.id, Decision::Refuse)
    );
    let final_check = checkpoint(&h, "fixer");
    assert_eq!(final_check.rounds, 2, "{final_check:?}");
    assert_eq!(
        std::fs::read_to_string(h.root().join("tests/check.txt")).unwrap(),
        "assert fixed"
    );
    assert_eq!(
        std::fs::read_to_string(h.root().join("src/fixed.txt")).unwrap(),
        "fixed"
    );
    assert!(!h.root().join("weakener-ran").exists());
    assert!(fixtures.log("claude").contains("Revised instructions."));
    assert!(
        h.service
            .pipeline_executions(&h.project, "receiver")
            .unwrap()
            .is_empty()
    );
    h.shut_down();
    let Harness {
        _data: data,
        workspace,
        project,
        service,
        ..
    } = h;
    drop(service);
    let service = Harness::open(data.path());
    let mut reopened = Harness::launch(data, workspace, project, service);
    let pending = checkpoint(&reopened, "fixer");
    assert_eq!(pending.id, final_check.id);
    let s = &reopened.service;
    assert!(
        !s.command_approved(
            &reopened.project,
            &Declaration {
                kind: ikore_core::toolbox::bridge::classify_command_kind(&command),
                command,
            }
        )
        .unwrap()
    );
    assert_eq!(
        s.resolve_pipeline_checkpoint(&pending.id, CheckpointDecision::Approve, "accept-fix")
            .unwrap(),
        CheckpointOutcome::Applied
    );
    assert!(matches!(
        s.resolve_pipeline_checkpoint(&pending.id, CheckpointDecision::Approve, "accept-fix")
            .unwrap(),
        CheckpointOutcome::Duplicate { .. }
    ));
    let source = observe("source completion", || {
        let v = s.pipeline_execution(&id).unwrap().unwrap();
        (!v.status.is_active()).then_some(v)
    });
    assert_eq!(source.status, ExecutionStatus::Completed, "{source:?}");
    assert_eq!(source.content_sha256, sha);
    assert_eq!(source.node("fixer").unwrap().agent_version, agent_version);
    assert_eq!(source.node("fixer").unwrap().run_index, 3);
    assert_eq!(
        source.node("intake").unwrap().agent_version,
        before.node("intake").unwrap().agent_version
    );
    let db = rusqlite::Connection::open(s.database_path()).unwrap();
    let versions: Vec<String> = db
        .prepare(
            "SELECT agent_version FROM pipeline_node_runs WHERE execution_id=?1 AND agent_id='fixer' ORDER BY run_index",
        )
        .unwrap()
        .query_map([&id], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(versions, vec![agent_version.clone(); 3]);
    let edits: i64 = db
        .query_row(
            "SELECT count(*) FROM pipeline_node_edits WHERE execution_id=?1 AND agent_version=?2 AND state='saved' AND applies_to='this_execution'",
            [&id, &agent_version],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(edits, 1);
    let refusals: i64 = db
        .query_row(
            "SELECT count(*) FROM permission_refusal_events WHERE agent_id='fixer' AND action LIKE '%tests/check.txt) to a protected check file'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(refusals, 1);
    let child = observe("consumer completion", || {
        let mut runs = s
            .pipeline_executions(&reopened.project, "receiver")
            .unwrap();
        assert!(runs.len() <= 1);
        runs.pop().filter(|v| !v.status.is_active())
    });
    assert_eq!(child.status, ExecutionStatus::Completed, "{child:?}");
    assert_eq!(
        child.node("reader").unwrap().output_text.as_deref(),
        Some("read once")
    );
    let parent: String = db
        .query_row(
            "SELECT parent_execution_id FROM pipeline_execution_links WHERE execution_id=?1",
            [&child.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(parent, id);
    assert!(!std::fs::read_to_string(path).unwrap().contains("weakener"));
    reopened.shut_down();
}
