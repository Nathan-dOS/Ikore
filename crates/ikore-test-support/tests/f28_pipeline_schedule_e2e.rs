#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
//! Feature 28 Sublayer 3D end to end: scheduled repository pipelines (`N125`, `F28-Q48`). The
//! supervisor's automation lane looks at the schedules when it opens; a precheck command, played
//! by the `cli_fixture` binary on PATH like the agents' CLIs, skips an occurrence without
//! spending quota. The clock is manual. No network, keyring or real provider.

mod composition_support;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, TimeZone, Utc};
use composition_support::SilentEvents;
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService, ScheduleEvent};
use ikore_core::pipeline_files::execution::ExecutionStatus;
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
        for name in ["codex", "claude", "gemini", "opencode", "agy", "checker"] {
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

/// Runs at 09:00 in São Paulo when `checker` passes (it passes once `src/fixed.txt` exists).
const NIGHTLY: &str = "\
schemaVersion: 1
name: Nightly
agents:
  - id: writer
    instructions: Summarize the day. pipeline-step-fixture:text
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
input:
  delivery: [writer]
  trigger:
    kind: schedule
    schedule:
      at: \"09:00\"
      timeZone: America/Sao_Paulo
      toleranceMinutes: 30
      precheck: {command: {executable: checker}, timeoutSeconds: 60}
";

fn sao_paulo(day: u32, hours: u32, minutes: u32) -> DateTime<Utc> {
    // São Paulo has kept UTC-3 all year since 2019.
    let zone = chrono::FixedOffset::west_opt(3 * 3600).unwrap();
    zone.with_ymd_and_hms(2027, 3, day, hours, minutes, 0)
        .single()
        .unwrap()
        .with_timezone(&Utc)
}

struct Harness {
    _data: tempfile::TempDir,
    workspace: tempfile::TempDir,
    clock: ManualClock,
    service: PersistenceService,
    project: String,
    runtime: Option<tokio::runtime::Runtime>,
    worker: Option<tokio::task::JoinHandle<()>>,
    stop: CancellationToken,
}

impl Harness {
    /// A project with `NIGHTLY` activated and `checker` approved, the worker not started yet.
    fn new(now: DateTime<Utc>) -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let clock = ManualClock::new(now);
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
                name: Some("Scheduled".into()),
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
        // The developer approved the precheck command for this project (N100).
        service
            .save_local_command(
                &project,
                &ikore_core::toolbox::approval::Declaration {
                    kind: ikore_core::toolbox::approval::Kind::Test,
                    command: ikore_contracts::pipeline_file::AllowedCommandV1 {
                        executable: "checker".into(),
                        args: Vec::new(),
                    },
                },
            )
            .unwrap();
        let sha = match service
            .save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: project.clone(),
                pipeline_id: "nightly".into(),
                yaml: NIGHTLY.into(),
                expected_sha256: None,
            })
            .unwrap()
        {
            SavePipelineDefinitionOutcome::Saved { definition } => {
                definition.content_sha256.unwrap()
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(
            service
                .activate_pipeline(&project, "nightly", &sha)
                .unwrap(),
            DefinitionChangeOutcome::Applied
        );
        Self {
            _data: data,
            workspace,
            clock,
            service,
            project,
            runtime: Some(runtime),
            worker: None,
            stop: CancellationToken::new(),
        }
    }

    fn start_worker(&mut self) {
        let service = self.service.clone();
        let stop = self.stop.clone();
        self.worker = Some(
            self.runtime
                .as_ref()
                .unwrap()
                .spawn(async move { service.run_job_worker_until(stop).await }),
        );
    }

    fn run_due(&self) -> usize {
        self.runtime
            .as_ref()
            .unwrap()
            .block_on(self.service.run_due_pipeline_schedules())
            .unwrap()
    }

    fn events(&self) -> Vec<ScheduleEvent> {
        self.service
            .pipeline_schedule_events(&self.project)
            .unwrap()
    }

    /// Waits until the occurrence at `at` is no longer due.
    fn settled(&self, at: DateTime<Utc>) -> ScheduleEvent {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            if let Some(event) = self
                .events()
                .into_iter()
                .find(|event| event.occurrence_utc == at.to_rfc3339() && event.outcome != "due")
            {
                return event;
            }
            assert!(Instant::now() < deadline, "timed out: {:#?}", self.events());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_finished(&self, execution: &str) -> ExecutionStatus {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let view = self.service.pipeline_execution(execution).unwrap().unwrap();
            if !view.status.is_active() {
                return view.status;
            }
            assert!(Instant::now() < deadline, "timed out: {view:#?}");
            std::thread::sleep(Duration::from_millis(20));
        }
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

#[test]
fn a_scheduled_run_skips_while_its_precheck_fails_and_starts_once_it_passes() {
    let _fixtures = Fixtures::install();
    let mut harness = Harness::new(sao_paulo(1, 10, 0));
    assert_eq!(harness.run_due(), 0, "the schedule starts from now");
    // The app opens on Tuesday at 09:05: the lane takes the occurrence, and the precheck fails.
    harness
        .clock
        .advance(chrono::Duration::minutes(23 * 60 + 5));
    harness.start_worker();
    let skipped = harness.settled(sao_paulo(2, 9, 0));
    assert_eq!(skipped.outcome, "skipped", "{skipped:#?}");
    assert!(skipped.execution_id.is_none());
    assert!(
        harness
            .service
            .pipeline_executions(&harness.project, "nightly")
            .unwrap()
            .is_empty(),
        "a skipped occurrence spends no quota"
    );
    // On Wednesday the check passes: the run starts and completes.
    std::fs::create_dir_all(harness.workspace.path().join("src")).unwrap();
    std::fs::write(harness.workspace.path().join("src/fixed.txt"), "ok").unwrap();
    harness.clock.advance(chrono::Duration::hours(24));
    harness.run_due();
    let started = harness.settled(sao_paulo(3, 9, 0));
    assert_eq!(started.outcome, "started", "{started:#?}");
    let execution = started.execution_id.unwrap();
    assert_eq!(
        harness.wait_finished(&execution),
        ExecutionStatus::Completed
    );
    assert_eq!(
        harness
            .service
            .pipeline_executions(&harness.project, "nightly")
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn an_occurrence_taken_before_the_app_closed_starts_when_it_opens_again() {
    let _fixtures = Fixtures::install();
    let mut harness = Harness::new(sao_paulo(1, 10, 0));
    std::fs::create_dir_all(harness.workspace.path().join("src")).unwrap();
    std::fs::write(harness.workspace.path().join("src/fixed.txt"), "ok").unwrap();
    assert_eq!(harness.run_due(), 0);
    // The app took Tuesday's occurrence and closed before it started it.
    harness.clock.advance(chrono::Duration::minutes(23 * 60));
    let occurrence = sao_paulo(2, 9, 0).to_rfc3339();
    rusqlite::Connection::open(harness.service.database_path())
        .unwrap()
        .execute(
            "INSERT INTO pipeline_schedule_events(project_id, pipeline_id, occurrence_utc, outcome,
                 created_at, updated_at)
             VALUES(?1, 'nightly', ?2, 'due', ?2, ?2)",
            rusqlite::params![harness.project, occurrence],
        )
        .unwrap();
    // It opens again ten minutes later, within the tolerance.
    harness.clock.advance(chrono::Duration::minutes(10));
    harness.start_worker();
    let started = harness.settled(sao_paulo(2, 9, 0));
    assert_eq!(started.outcome, "started", "{started:#?}");
    assert_eq!(
        harness.wait_finished(started.execution_id.as_deref().unwrap()),
        ExecutionStatus::Completed
    );
}
