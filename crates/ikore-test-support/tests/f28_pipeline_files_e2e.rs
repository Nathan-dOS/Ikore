#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
//! Feature 28 Sublayer 3A end to end: a repository pipeline saved through the product path,
//! activated, and run by the supervisor's automation lane, with the official CLIs played by the
//! `cli_fixture` binary on PATH. No network, keyring or real provider.

mod composition_support;

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use composition_support::SilentEvents;
use ikore_core::host::policy::JobOrigin;
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::pipeline_files::execution::{
    ExecutionStatus, ExecutionTrigger, NodeStatus, PipelineExecutionView, StartPipelineOutcome,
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
    directory: tempfile::TempDir,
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
    _data: tempfile::TempDir,
    workspace: tempfile::TempDir,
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
        std::fs::create_dir_all(workspace.path().join("docs")).unwrap();
        std::fs::write(workspace.path().join("docs/guide.md"), "# Guide\n").unwrap();
        let deps = ikore_core::AppCoreDependencies::default();
        let service = PersistenceService::initialize_with_dependencies(
            data.path(),
            Arc::new(SilentEvents),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(FixedEmbeddingGateway::default()),
            deps.clock,
            deps.jitter,
            deps.http_client,
        )
        .unwrap();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Files".into()),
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

const REVIEW: &str = "\
schemaVersion: 1
name: Docs review
agents:
  - id: reader
    instructions: Read the guide. pipeline-step-fixture:text
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
  - id: reviewer
    instructions: Review what the reader found. pipeline-step-fixture:text
    agent: {transport: cli, backend: claude, model: haiku}
links:
  - {from: reader, to: reviewer, kind: forward}
input: {delivery: [reader], trigger: {kind: manual}}
";

#[test]
fn a_saved_yaml_runs_through_the_production_lane_and_hands_each_answer_on() {
    let fixtures = Fixtures::install();
    let mut harness = Harness::start();
    let sha = harness.save("docs-review", REVIEW, None);
    // Saved but not activated: nothing runs yet (F28-Q47).
    assert!(matches!(
        harness
            .service
            .start_pipeline_execution(StartPipelineRequest {
                project_id: harness.project.clone(),
                pipeline_id: "docs-review".into(),
                branch: None,
                trigger: ExecutionTrigger::Manual,
                origin: JobOrigin::Developer,
                input: None,
            })
            .unwrap(),
        StartPipelineOutcome::Refused { .. }
    ));
    assert_eq!(
        harness
            .service
            .activate_pipeline(&harness.project, "docs-review", &sha)
            .unwrap(),
        DefinitionChangeOutcome::Applied
    );
    let execution = harness.start_manual("docs-review", "Check the guide for typos.");
    let view = harness.wait_finished(&execution);
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    assert_eq!(
        view.content_sha256, sha,
        "the execution pins the saved revision"
    );
    for agent in ["reader", "reviewer"] {
        let node = view.node(agent).unwrap();
        assert_eq!(node.status, NodeStatus::Completed);
        assert_eq!(
            node.output_text.as_deref(),
            Some("Step text from the fixture.")
        );
        assert!(
            node.terminal_run_id.is_some(),
            "{agent} ran a real CLI process"
        );
    }
    // The reader got the task input; the reviewer got the reader's result and the input only
    // as context (every agent sees the input unless hidden from it, N3).
    let reader_prompt = fixtures.log("codex");
    assert!(
        reader_prompt.contains("Check the guide for typos."),
        "{reader_prompt}"
    );
    let reviewer_prompt = fixtures.log("claude");
    assert!(
        reviewer_prompt.contains("## Result from `reader`"),
        "{reviewer_prompt}"
    );
    assert!(reviewer_prompt.contains("Step text from the fixture."));
    assert_eq!(view.artifacts.len(), 1);
    assert_eq!(view.artifacts[0].recipient_agent, "reviewer");
    assert!(
        harness
            .root()
            .join(".ikore/pipelines/docs-review.yaml")
            .is_file()
    );
    harness.shut_down();
}

#[cfg(windows)]
const TOOLBOX: &str = "\
schemaVersion: 1
name: Docs reader
agents:
  - id: reader
    instructions: Read the guide through the host tools. pipeline-step-fixture:toolbox-mcp
    agent: {transport: cli, backend: claude, model: haiku}
    permissions:
      readFiles: {folders: [docs]}
input: {delivery: [reader], trigger: {kind: manual}}
";

/// The grant of a repository agent reaches the toolbox on the bridge (`grant_tools`): a granted
/// read succeeds, a read outside the scope is refused and recorded, with no Sky grant at all.
#[cfg(windows)]
#[test]
fn a_repository_agent_reaches_its_granted_tools_and_is_refused_outside_them() {
    let _fixtures = Fixtures::install();
    let mut harness = Harness::start();
    std::fs::create_dir_all(harness.root().join("observatory")).unwrap();
    std::fs::write(
        harness.root().join("observatory/sky.toml"),
        "format_version = 1\n",
    )
    .unwrap();
    std::fs::create_dir_all(harness.root().join("secret")).unwrap();
    std::fs::write(harness.root().join("secret/keys.txt"), "do not read").unwrap();
    let sha = harness.save("docs-reader", TOOLBOX, None);
    harness
        .service
        .activate_pipeline(&harness.project, "docs-reader", &sha)
        .unwrap();
    let execution = harness.start_manual("docs-reader", "Read it.");
    let view = harness.wait_finished(&execution);
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    let output = view.node("reader").unwrap().output_text.clone().unwrap();
    assert!(output.contains("tools=read_file"), "{output}");
    assert!(
        output.contains("# Guide"),
        "the granted read returns the file: {output}"
    );
    assert!(!output.contains("do not read"), "{output}");
    assert!(
        output.contains(ikore_core::host::permissions::REFUSED_OUTSIDE_PERMISSION_REPLY),
        "{output}"
    );
    let refusals: i64 = rusqlite::Connection::open(harness.service.database_path())
        .unwrap()
        .query_row(
            "SELECT count(*) FROM permission_refusal_events WHERE agent_id='reader'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(refusals >= 1, "the refusal is recorded");
    harness.shut_down();
}

#[cfg(windows)]
#[test]
fn only_a_granted_registered_server_crosses_the_host_bridge_and_the_ceiling_can_revoke_it() {
    use ikore_core::mcp::pool::ExternalMcpServerConfig;
    use ikore_core::pipeline_files::registry::ProjectAccessCeiling;
    let _fixtures = Fixtures::install();
    let mut h = Harness::start();
    std::fs::create_dir_all(h.root().join("observatory")).unwrap();
    std::fs::write(
        h.root().join("observatory/sky.toml"),
        "format_version = 1\n",
    )
    .unwrap();
    let yaml = TOOLBOX
        .replace(
            "pipeline-step-fixture:toolbox-mcp",
            "pipeline-step-fixture:external-mcp",
        )
        .replace("readFiles: {folders: [docs]}", "externalMcp: [docs]");
    let sha = h.save("external", &yaml, None);
    h.service
        .activate_pipeline(&h.project, "external", &sha)
        .unwrap();
    let run = || {
        let id = h.start_manual("external", "Read it.");
        h.wait_finished(&id)
    };
    let unknown = run();
    assert_eq!(unknown.status, ExecutionStatus::Failed);
    assert!(
        unknown
            .node("reader")
            .unwrap()
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("not registered"),
        "{unknown:?}"
    );
    let audit = tempfile::tempdir().unwrap();
    for id in ["docs", "private-registration"] {
        h.service
            .save_external_mcp_server(&ExternalMcpServerConfig {
                id: id.into(),
                name: id.into(),
                command: env!("CARGO_BIN_EXE_cli_fixture").into(),
                args: vec![
                    "--mode".into(),
                    "f28-external-server".into(),
                    "--audit".into(),
                    audit.path().join(id).to_string_lossy().into_owned(),
                ],
                env_var_refs: vec![],
                active_by_default: true,
            })
            .unwrap();
    }
    let blocked = || {
        let state = h
            .service
            .resolve_runnable_pipeline(&h.project, "external")
            .unwrap();
        assert!(state.is_err(), "a new server destination must be confirmed");
    };
    let approve = || {
        h.service
            .activate_pipeline(&h.project, "external", &sha)
            .unwrap();
    };
    blocked();
    approve();
    let good = run();
    assert_eq!(good.status, ExecutionStatus::Completed, "{good:?}");
    let text = good.node("reader").unwrap().output_text.as_deref().unwrap();
    assert!(
        text.contains("lookup") && text.contains("fixture-page-28"),
        "{text}"
    );
    assert_eq!(
        text.matches(ikore_core::host::permissions::REFUSED_OUTSIDE_PERMISSION_REPLY)
            .count(),
        2,
        "{text}"
    );
    assert!(!audit.path().join("private-registration").exists());
    let calls = std::fs::read_to_string(audit.path().join("docs")).unwrap();
    assert_eq!(
        calls.lines().filter(|s| s.starts_with("start ")).count(),
        1,
        "one shared session for list and call"
    );
    assert_eq!(
        calls
            .lines()
            .filter(|s| s.starts_with("call "))
            .collect::<Vec<_>>(),
        [r#"call "lookup" "28""#]
    );
    let refused:i64=rusqlite::Connection::open(h.service.database_path()).unwrap().query_row(
        "SELECT COUNT(*) FROM permission_refusal_events WHERE project_id=?1 AND agent_id='reader'",
        [&h.project],|r|r.get(0)
    ).unwrap();
    assert!(refused >= 2);
    let mut server = h.service.get_external_mcp_server("docs").unwrap().unwrap();
    let changed = audit.path().join("changed");
    server.args[3] = changed.to_string_lossy().into_owned();
    h.service.save_external_mcp_server(&server).unwrap();
    blocked();
    assert!(!changed.exists());
    approve();
    let replay = h.service.rerun_pipeline_execution(&good.id, None).unwrap();
    let refused = h.wait_finished(&replay);
    assert_ne!(
        refused.status,
        ExecutionStatus::Completed,
        "an old grant cannot reach a replacement"
    );
    assert!(!changed.exists());
    assert_eq!(run().status, ExecutionStatus::Completed);
    assert!(changed.exists());
    h.service.delete_external_mcp_server("docs").unwrap();
    server.args[3] = audit.path().join("new").to_string_lossy().into_owned();
    h.service.save_external_mcp_server(&server).unwrap();
    blocked();
    assert!(!audit.path().join("new").exists());
    approve();
    h.service
        .set_project_access_ceiling(
            &h.project,
            ProjectAccessCeiling {
                external_mcp: false,
                ..Default::default()
            },
        )
        .unwrap();
    let denied = run();
    assert_eq!(denied.status, ExecutionStatus::Failed, "{denied:?}");
    assert!(
        denied
            .node("reader")
            .unwrap()
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("project ceiling"),
        "{denied:?}"
    );
    assert_eq!(
        std::fs::read_to_string(audit.path().join("docs")).unwrap(),
        calls
    );
    h.shut_down();
}
