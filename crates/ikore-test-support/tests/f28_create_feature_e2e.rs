#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
//! Feature 28 3F cut 1 end to end: the "Create feature" journey runs through the production
//! supervisor automation lane (`run_job_worker_until` + `TerminalService` + `cli_fixture` on PATH),
//! covering the 6 steps, reopen survival (`N249`), host contract return loops (`I65`), loop
//! exhaustion (`N218`), Companion note link (`I72`), `FeatureApproved` delivery after publication
//! (`F28-Q46`), and real Sky MCP bridge grants and cross-round budget (`I76`, `N253`).
//! No network, keyring, or real provider.

mod composition_support;

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use composition_support::SilentEvents;
use ikore_core::feature_forge::Wave;
use ikore_core::persistence_service::{
    CardDecision, CheckpointDecision, CheckpointKind, CreateProjectRequest, CreationSeed,
    CreationStep, PersistenceService, PipelineCheckpointView, ReadyAction,
};
use ikore_core::pipeline_files::registry::{
    SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
};
use ikore_core::terminals::TerminalService;
use ikore_test_support::{FixedEmbeddingGateway, MemoryCredentialStore};
use rusqlite::Connection;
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
        // SAFETY: PATH_LOCK is held, and PathRestore restores PATH on drop.
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
        Self {
            _directory: directory,
            _restore: PathRestore(original),
            _lock: lock,
        }
    }
}

struct Harness {
    data: tempfile::TempDir,
    workspace: tempfile::TempDir,
    service: PersistenceService,
    project: String,
    runtime: Option<tokio::runtime::Runtime>,
    worker: Option<tokio::task::JoinHandle<()>>,
    stop: CancellationToken,
}

fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

impl Harness {
    fn open_service(data_path: &Path) -> PersistenceService {
        let deps = ikore_core::AppCoreDependencies::default();
        PersistenceService::initialize_with_dependencies(
            data_path,
            Arc::new(SilentEvents),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(FixedEmbeddingGateway::default()),
            deps.clock,
            deps.jitter,
            deps.http_client,
        )
        .unwrap()
    }

    fn spawn_worker(
        service: &PersistenceService,
    ) -> (
        tokio::runtime::Runtime,
        tokio::task::JoinHandle<()>,
        CancellationToken,
    ) {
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
        (runtime, worker, stop)
    }

    fn start() -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(workspace.path().join("src")).unwrap();
        std::fs::write(
            workspace.path().join("src/lib.rs"),
            "pub fn charge(amount: u32) -> u32 { amount }\n",
        )
        .unwrap();
        std::fs::write(
            workspace.path().join("PROJECT_AGENT.md"),
            "# Principles\n\nKeep the checkout native.\n",
        )
        .unwrap();
        git(workspace.path(), &["init", "-q", "-b", "main"]);
        git(workspace.path(), &["config", "user.name", "Test"]);
        git(
            workspace.path(),
            &["config", "user.email", "test@example.com"],
        );
        git(workspace.path(), &["add", "."]);
        git(workspace.path(), &["commit", "-q", "-m", "initial"]);

        let service = Self::open_service(data.path());
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("ForgeE2E".into()),
            })
            .unwrap()
            .project
            .id;
        // Claude CLI on Integrator so Sky MCP injects `--mcp-config`; `haiku` matches the
        // `cli_fixture` Claude observed model (`claude-haiku-4-5-20251001`).
        Connection::open(service.database_path())
            .unwrap()
            .execute(
                "INSERT INTO cli_agent_configs(project_id, agent_role, execution_mode, backend, model,
                     created_at, updated_at)
                 VALUES(?1, 'integrator', 'cli_process', 'claude', 'haiku', 'now', 'now')",
                [&project],
            )
            .unwrap();
        let (runtime, worker, stop) = Self::spawn_worker(&service);
        Self {
            data,
            workspace,
            service,
            project,
            runtime: Some(runtime),
            worker: Some(worker),
            stop,
        }
    }

    fn reopen(&mut self) {
        self.shut_down();
        self.service = Self::open_service(self.data.path());
        let (runtime, worker, stop) = Self::spawn_worker(&self.service);
        self.runtime = Some(runtime);
        self.worker = Some(worker);
        self.stop = stop;
    }

    #[cfg(windows)]
    fn index_sky(&self) {
        let app = ikore_core::sky_host::app::sky_app(self.service.database_path());
        app.attach_persistence(self.service.clone());
        app.ensure_project(&self.project, self.workspace.path())
            .unwrap();
        app.writer().flush();
    }

    fn wait_checkpoint(&self, agent_id: &str, kind: CheckpointKind) -> PipelineCheckpointView {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let pending = self
                .service
                .pending_pipeline_checkpoints(&self.project)
                .unwrap();
            if let Some(cp) = pending
                .into_iter()
                .find(|cp| cp.agent_id == agent_id && cp.kind == kind)
            {
                return cp;
            }
            if Instant::now() >= deadline {
                let db = Connection::open(self.service.database_path()).unwrap();
                let dump = |sql: &str| -> Vec<String> {
                    db.prepare(sql)
                        .unwrap()
                        .query_map([], |row| row.get::<_, String>(0))
                        .unwrap()
                        .collect::<Result<_, _>>()
                        .unwrap()
                };
                panic!(
                    "timed out waiting for checkpoint {agent_id}/{kind:?}\nexecutions {:?}\nruns {:?}\ncheckpoints {:?}",
                    dump(
                        "SELECT id||' '||status||' '||COALESCE(error,'') FROM pipeline_executions"
                    ),
                    dump(
                        "SELECT agent_id||' #'||run_index||' '||status||' '||COALESCE(error,'') FROM pipeline_node_runs"
                    ),
                    dump("SELECT agent_id||' '||kind||' '||state FROM pipeline_checkpoints"),
                );
            }
            std::thread::sleep(Duration::from_millis(40));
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
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.shut_down();
    }
}

#[test]
fn create_feature_runs_six_steps_end_to_end_on_production_lane_and_survives_reopen() {
    let _fixtures = Fixtures::install();
    let mut harness = Harness::start();

    install_approval_listener(&harness);

    // Start from a Companion note with question round + Compass return loop (`I63`, `I65`, `I72`).
    let creation = harness
        .service
        .start_feature_creation(
            &harness.project,
            CreationSeed::Note {
                note_id: "note-e2e-1".into(),
                text: "Send order receipts [fixture:ask-once] [fixture:compass-bad-once]".into(),
            },
        )
        .unwrap();
    assert_eq!(
        harness
            .service
            .feature_links_for_note(&harness.project, "note-e2e-1")
            .unwrap(),
        vec![creation.feature_id.clone()]
    );

    // Step 1 (Conversation): Amber asks 2 questions; recommended option comes first.
    let q = harness.wait_checkpoint("amber", CheckpointKind::Question);
    assert_eq!(q.question.as_ref().unwrap().options[0].label, "Email");
    harness
        .service
        .answer_pipeline_question(&q.id, 0, Some("Email"), "e2e-q1")
        .unwrap();

    // Simulate full app close & reopen mid-question (`N249`): second question resumes cleanly.
    harness.reopen();
    let again = harness.service.pipeline_checkpoint(&q.id).unwrap().unwrap();
    assert_eq!(again.state, "pending");
    assert_eq!(
        again.question.as_ref().unwrap().prompt,
        "Include tax details?"
    );
    harness
        .service
        .answer_pipeline_question(&q.id, 1, Some("Yes"), "e2e-q2")
        .unwrap();

    // Step 2 (Plan): Compass fails round 1 (uncovered c2) and succeeds on round 2 via loop (`I65`).
    let plan_cp = harness.wait_checkpoint("compass", CheckpointKind::AgentReview);
    assert!(
        plan_cp.rounds >= 1,
        "Compass must have looped after missing criterion link: {plan_cp:?}"
    );
    harness
        .service
        .decide_creation_card(
            &creation.id,
            CreationStep::Plan,
            1,
            "t1",
            CardDecision::Accept,
            None,
        )
        .unwrap();
    harness
        .service
        .answer_creation_plan(&creation.id, 1, None)
        .unwrap();

    // Step 3 (Assessment): Sextant delivers and waits for explicit developer approval (`N251`).
    let _assessment_cp = harness.wait_checkpoint("sextant", CheckpointKind::AgentReview);
    harness
        .service
        .approve_feature_creation(&creation.id, 1, 1)
        .unwrap();

    // Step 4 & 5 (Dependencies + Wave).
    let (wave, _) = harness.service.suggest_creation_wave(&creation.id).unwrap();
    assert_eq!(wave, Wave::Current);
    harness
        .service
        .choose_creation_wave(&creation.id, wave)
        .unwrap();

    // Step 6 (Pronto): commits feature, tasks, published note, and releases `FeatureApproved` once.
    let created = harness
        .service
        .finish_feature_creation(&creation.id, ReadyAction::LeaveInWave)
        .unwrap();
    assert_eq!(created.title, "Order receipts");
    assert_eq!(created.approved_revision, Some(created.revision));
    let plan_note = harness.workspace.path().join(format!(
        "knowledge/obsidian/product/features/{}/revision-{}.md",
        created.id, created.revision
    ));
    assert!(plan_note.exists(), "plan note published to disk");
    assert_eq!(
        harness
            .service
            .feature_creation(&creation.id)
            .unwrap()
            .unwrap()
            .step,
        CreationStep::Done
    );
    // The production supervisor worker dispatches `FeatureApproved` automatically once the
    // publication is applied, running `approval-observer` to completion exactly once.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let executions = harness
            .service
            .pipeline_executions(&harness.project, "approval-observer")
            .unwrap();
        if executions.len() == 1
            && executions[0].status
                == ikore_core::pipeline_files::execution::ExecutionStatus::Completed
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for approval-observer execution: {executions:#?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let outbox_state: String = Connection::open(harness.service.database_path())
        .unwrap()
        .query_row(
            "SELECT state FROM domain_trigger_outbox WHERE event='feature_approved' AND subject_id=?1",
            [&created.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(outbox_state, "dispatched");
    assert_eq!(
        harness
            .service
            .pipeline_executions(&harness.project, "approval-observer")
            .unwrap()
            .len(),
        1
    );
}

#[cfg(windows)]
#[test]
fn create_feature_enforces_sky_mcp_grants_and_cross_round_budget_on_real_bridge() {
    let _fixtures = Fixtures::install();
    let harness = Harness::start();
    harness.index_sky();

    let creation = harness
        .service
        .start_feature_creation(
            &harness.project,
            CreationSeed::Text {
                text: "Send order receipts [fixture:sky-mcp]".into(),
            },
        )
        .unwrap();

    // Amber verifies docs search ok & symbol search refused (`type_not_granted`);
    // Compass runs 2 rounds spending 3+3 queries ok & verifying 7th refused (`budget_exhausted`).
    let plan_cp = harness.wait_checkpoint("compass", CheckpointKind::AgentReview);
    assert!(plan_cp.rounds >= 1);
    harness
        .service
        .answer_creation_plan(&creation.id, 1, None)
        .unwrap();

    // Sextant verifies kind search ok & path search refused (`type_not_granted`), zero write tools.
    let _assessment_cp = harness.wait_checkpoint("sextant", CheckpointKind::AgentReview);
    let view = harness
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert!(view.brief.is_some());
    assert!(view.plan.is_some());
    assert!(view.assessment.is_some());
}

#[test]
fn create_feature_loop_exhaustion_opens_checkpoint_and_recovers_on_production_lane() {
    let _fixtures = Fixtures::install();
    let harness = Harness::start();

    let creation = harness
        .service
        .start_feature_creation(
            &harness.project,
            CreationSeed::Text {
                text: "Send order receipts [fixture:compass-always-bad]".into(),
            },
        )
        .unwrap();

    // Compass exhausts its 2 automatic rounds -> pauses at `LoopExhausted` (`N218`), never `failed`.
    let exhausted = harness.wait_checkpoint("compass", CheckpointKind::LoopExhausted);
    let exec_status: String = Connection::open(harness.service.database_path())
        .unwrap()
        .query_row(
            "SELECT status FROM pipeline_executions WHERE id=?1",
            [&creation.execution_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(exec_status, "paused");

    // Developer grants "Mais uma volta" (`RequestAdjustment`) -> Compass delivers valid Plan.
    harness
        .service
        .resolve_pipeline_checkpoint(
            &exhausted.id,
            CheckpointDecision::RequestAdjustment {
                note: "Fix missing criterion link [fixture:compass-now-good]".into(),
            },
            "e2e-more-round",
        )
        .unwrap();
    let plan_cp = harness.wait_checkpoint("compass", CheckpointKind::AgentReview);
    assert_eq!(plan_cp.agent_id, "compass");
}

#[test]
fn create_feature_prumo_loop_exhaustion_more_round_caveats_and_ask_for_another_plan_e2e() {
    let _fixtures = Fixtures::install();
    let calls_path = _fixtures._directory.path().join("prumo-flow.calls");
    let _ = std::fs::remove_file(&calls_path);
    let harness = Harness::start();

    let creation = harness
        .service
        .start_feature_creation(
            &harness.project,
            CreationSeed::Text {
                text: "Send order receipts [fixture:prumo-flow]".into(),
            },
        )
        .unwrap();

    // Prumo rejects initial attempt + 2 automatic rounds (`N217`) -> pauses at `LoopExhausted`
    // (`N218`) before any Plan card checkpoint opens.
    let exhausted = harness.wait_checkpoint("compass", CheckpointKind::LoopExhausted);
    let paused = harness
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert_eq!(paused.pause_reason.as_deref(), Some("loop_exhausted"));
    assert_eq!(paused.plan_versions, vec![1, 2, 3]);
    let total_reviews: usize = paused
        .plan_versions
        .iter()
        .map(|v| {
            harness
                .service
                .creation_plan_reviews(&creation.id, *v)
                .unwrap()
                .len()
        })
        .sum();
    assert_eq!(
        total_reviews, 3,
        "Prumo reviewed initial attempt + 2 automatic rounds"
    );

    // Developer grants "Mais uma volta" (`RequestAdjustment`) -> Compass runs again, Prumo passes
    // with a caveat, and Plan checkpoint K1 opens with Prumo's caveat feeding the card's "why".
    harness
        .service
        .resolve_pipeline_checkpoint(
            &exhausted.id,
            CheckpointDecision::RequestAdjustment {
                note: "Address Prumo's timeout retry finding.".into(),
            },
            "prumo-e2e-more-round",
        )
        .unwrap();
    let _plan_v1_cp = harness.wait_checkpoint("compass", CheckpointKind::AgentReview);
    let v1_view = harness
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    assert!(
        v1_view
            .plan_card_why
            .get("t1")
            .is_some_and(|lines| lines.iter().any(|l| l.contains("30 seconds"))),
        "Prumo caveat must feed card why line: {:?}",
        v1_view.plan_card_why
    );
    let plan_v1_num = v1_view.plan.as_ref().unwrap().0;

    // Developer chooses "Pedir outro plano" with a card adjustment note + general note (`N121`).
    harness
        .service
        .decide_creation_card(
            &creation.id,
            CreationStep::Plan,
            plan_v1_num,
            "t1",
            CardDecision::Adjust,
            Some("Include idempotent retry key."),
        )
        .unwrap();
    harness
        .service
        .answer_creation_plan(
            &creation.id,
            plan_v1_num,
            Some("Keep receipt latency under 30 seconds."),
        )
        .unwrap();

    // Compass produces a newer plan version, Prumo reviews it again, and K1 reopens cleanly while
    // the previous plan version remains intact in history (`I66`).
    let _plan_v2_cp = harness.wait_checkpoint("compass", CheckpointKind::AgentReview);
    let v2_view = harness
        .service
        .feature_creation(&creation.id)
        .unwrap()
        .unwrap();
    let plan_v2_num = v2_view.plan.as_ref().unwrap().0;
    assert!(plan_v2_num > plan_v1_num);
    assert!(
        harness
            .service
            .creation_plan_version(&creation.id, plan_v1_num)
            .unwrap()
            .is_some(),
        "previous plan version must remain intact"
    );
    assert!(
        !harness
            .service
            .creation_plan_reviews(&creation.id, plan_v2_num)
            .unwrap()
            .is_empty(),
        "new plan version must pass through Prumo again"
    );

    // Approve the revised plan -> Sextant runs cleanly -> Assessment checkpoint opens.
    harness
        .service
        .answer_creation_plan(&creation.id, plan_v2_num, None)
        .unwrap();
    let _sextant_cp = harness.wait_checkpoint("sextant", CheckpointKind::AgentReview);
}

#[test]
fn corrective_revision_reuses_the_approved_brief_on_the_worker_after_reopen() {
    let _fixtures = Fixtures::install();
    let mut h = Harness::start();
    let seed = h
        .service
        .start_feature_creation(
            &h.project,
            CreationSeed::Text {
                text: "Send order receipts.".into(),
            },
        )
        .unwrap();
    let finish = |h: &Harness, id: &str| {
        h.service.answer_creation_plan(id, 1, None).unwrap();
        h.wait_checkpoint("sextant", CheckpointKind::AgentReview);
        h.service.approve_feature_creation(id, 1, 1).unwrap();
        h.service.suggest_creation_wave(id).unwrap();
        let view = h.service.feature_creation(id).unwrap().unwrap();
        assert_eq!(view.suggested_batches[0].story_ids, ["s1"]);
        h.service.choose_creation_wave(id, Wave::Next).unwrap();
        h.service
            .finish_feature_creation(id, ReadyAction::LeaveInWave)
            .unwrap()
    };
    h.wait_checkpoint("compass", CheckpointKind::AgentReview);
    let approved = finish(&h, &seed.id);
    let before = h.service.feature_creation(&seed.id).unwrap().unwrap();
    assert_eq!(approved.brief.stories[0].priority, 1);
    let note = h.workspace.path().join(format!(
        "knowledge/obsidian/product/features/{}/revision-{}.md",
        approved.id, approved.revision
    ));
    let bytes = std::fs::read(&note).unwrap();
    {
        let db = Connection::open(h.service.database_path()).unwrap();
        db.execute(
            "UPDATE work_tasks SET state='done' WHERE feature_id=?1",
            [&approved.id],
        )
        .unwrap();
        db.execute(
            "UPDATE forge_features SET state='ready_for_review' WHERE id=?1",
            [&approved.id],
        )
        .unwrap();
    }
    let correction = h
        .service
        .start_feature_creation(
            &h.project,
            CreationSeed::CorrectiveRevision {
                feature_id: approved.id.clone(),
                missing_criteria: vec!["c1".into()],
            },
        )
        .unwrap();
    assert_eq!(correction.brief, before.brief);
    let cp = h.wait_checkpoint("compass", CheckpointKind::AgentReview);
    h.reopen();
    assert_eq!(
        h.service
            .pipeline_checkpoint(&cp.id)
            .unwrap()
            .unwrap()
            .state,
        "pending"
    );
    let db = Connection::open(h.service.database_path()).unwrap();
    let runs = |role: &str| {
        db.query_row(
            "SELECT count(*) FROM pipeline_node_runs
        WHERE execution_id=?1 AND agent_id=?2 AND terminal_run_id IS NOT NULL",
            rusqlite::params![correction.execution_id, role],
            |r| r.get::<_, u32>(0),
        )
        .unwrap()
    };
    assert_eq!(runs("amber"), 0);
    assert_eq!(runs("compass"), 1);
    assert_eq!(runs("prumo"), 1);
    let revised = finish(&h, &correction.id);
    assert_eq!(revised.id, approved.id);
    assert_eq!(revised.revision, approved.revision + 1);
    assert_eq!(std::fs::read(&note).unwrap(), bytes);
    assert_eq!(
        h.service.feature_creation(&seed.id).unwrap().unwrap().brief,
        before.brief
    );
}

#[test]
fn raw_graph_is_delivered_by_the_cli_lane_without_persisting_observations() {
    fn check_bytes(path: &Path, marker: &str) {
        for item in std::fs::read_dir(path).unwrap() {
            let entry = item.unwrap().path();
            if entry.is_dir() {
                check_bytes(&entry, marker);
                continue;
            }
            let raw = std::fs::read(&entry).unwrap();
            assert!(
                !raw.windows(marker.len())
                    .any(|slice| slice == marker.as_bytes()),
                "raw observation in {entry:?}"
            );
        }
    }
    let _fixtures = Fixtures::install();
    let mut h = Harness::start();
    let marker = "ephemeralforge812";
    let workspace = h.workspace.path();
    std::fs::write(
        workspace.join("Cargo.toml"),
        format!("[package]\nname = \"{marker}\"\nversion=\"0.1.0\"\n"),
    )
    .unwrap();
    let c = h
        .service
        .start_feature_creation(
            &h.project,
            CreationSeed::Text {
                text: "Send receipts. [fixture:raw-graph]".into(),
            },
        )
        .unwrap();
    assert_eq!(
        c.architecture.as_ref().unwrap().context.base,
        ikore_contracts::forge::ArchitectureBaseV1::C
    );
    assert!(
        h.wait_checkpoint("compass", CheckpointKind::AgentReview)
            .rounds
            >= 1
    );
    h.service
        .decide_creation_card(
            &c.id,
            CreationStep::Plan,
            1,
            "t1",
            CardDecision::Accept,
            None,
        )
        .unwrap();
    h.service.answer_creation_plan(&c.id, 1, None).unwrap();
    h.wait_checkpoint("sextant", CheckpointKind::AgentReview);
    h.service.approve_feature_creation(&c.id, 1, 1).unwrap();
    let (wave, _) = h.service.suggest_creation_wave(&c.id).unwrap();
    h.service.choose_creation_wave(&c.id, wave).unwrap();
    h.service
        .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
        .unwrap();
    h.reopen();
    let result = h.service.feature_creation(&c.id).unwrap().unwrap();
    assert_eq!(result.step, CreationStep::Done);
    assert_eq!(
        result.assessment.unwrap().1.architecture_check.as_deref(),
        Some("not checked: project has no accepted rules")
    );
    assert_eq!(
        h.service.forge_architecture_offers(&h.project).unwrap()[0].kind,
        "save_patterns"
    );
    h.service.answer_creation_load_offer(&c.id, true).unwrap();
    assert!(h.service.architecture_rules(&h.project).unwrap().is_empty());
    h.shut_down();
    assert!(!h.workspace.path().join("observatory").exists());
    check_bytes(h.data.path(), marker);
    check_bytes(&h.workspace.path().join("knowledge"), marker);
}

/// The ledger rehearsal also exercises the actual subprocess transport, both
/// rupture routes and the publication barrier. The scratch rule is independent
/// of the three public repositories. No measurement is inferred from this run.
#[cfg(windows)]
#[test]
fn bb3_offline_cli_delivers_both_routes_and_retains_the_original_approval() {
    use ikore_contracts::forge::{ApproveRuptureV1, FitMarkV1, RuptureDecisionV1};
    use ikore_test_support::f28_bench::consumption::{Budget, CellStatus, Ledger, Next};
    let _fixtures = Fixtures::install();
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("offline.json");
    let cells = vec![
        ("fast".to_owned(), "bb3".to_owned()),
        ("full".into(), "bb3".into()),
    ];
    let mut ledger = Ledger::new(
        "bb3-cli-rehearsal-v1",
        Budget {
            total_tokens: 800_000,
            per_group_tokens: Default::default(),
        },
        &cells,
    );
    for fast in [true, false] {
        let Next::Run(id) = ledger.next_cell() else {
            panic!("missing trial")
        };
        ledger.save(&journal).unwrap();
        let start = Instant::now();
        let h = Harness::start();
        install_receipt_rule(&h);
        let s = &h.service;
        let db = Connection::open(s.database_path()).unwrap();
        let c = s
            .start_feature_creation(
                &h.project,
                CreationSeed::Text {
                    text: "Send receipts.".into(),
                },
            )
            .unwrap();
        h.wait_checkpoint("compass", CheckpointKind::AgentReview);
        s.decide_creation_card(
            &c.id,
            CreationStep::Plan,
            1,
            "t1",
            CardDecision::Accept,
            None,
        )
        .unwrap();
        s.answer_creation_plan(&c.id, 1, None).unwrap();
        let k2 = h.wait_checkpoint("sextant", CheckpointKind::AgentReview);
        let view = || {
            s.feature_creation(&c.id)
                .unwrap()
                .unwrap()
                .architecture
                .unwrap()
        };
        let a = view();
        assert_eq!(a.fits[0].mark, FitMarkV1::Breaks);
        assert_eq!(a.fits[0].broken_rules, ["R-09"]);
        assert!(s.approve_feature_creation(&c.id, 1, 1).is_err());
        let paths = vec!["src/receipts.rs".into()];
        let decision = if fast {
            RuptureDecisionV1::TemporaryException {
                paths,
                until: a.suggested_expiry,
                condition: None,
            }
        } else {
            s.request_rupture_analysis(&c.id, 1, "R-09").unwrap();
            let deadline = Instant::now() + Duration::from_secs(90);
            loop {
                let analysis = view().ruptures.remove(0);
                if analysis.state == "review" {
                    assert_eq!(
                        analysis.alternative.unwrap().tasks[0]
                            .destination_hint
                            .as_deref(),
                        Some("mail/receipts.rs")
                    );
                    assert!(
                        analysis
                            .comparison
                            .unwrap()
                            .alternative_risk
                            .contains("queue")
                    );
                    break;
                }
                assert!(Instant::now() < deadline, "{analysis:?}");
                std::thread::yield_now();
            }
            assert_eq!(
                h.wait_checkpoint("sextant", CheckpointKind::AgentReview).id,
                k2.id
            );
            RuptureDecisionV1::Exception { paths }
        };
        s.approve_creation_rupture(
            &c.id,
            &ApproveRuptureV1 {
                assessment_version: 1,
                rule_id: "R-09".into(),
                decision,
                reason: "Deliver email receipts for this release.".into(),
                decision_text: None,
                break_now: fast,
                migration: vec![],
                link_larger_migration: false,
            },
        )
        .unwrap();
        s.approve_feature_creation(&c.id, 1, 1).unwrap();
        let (wave, _) = s.suggest_creation_wave(&c.id).unwrap();
        s.choose_creation_wave(&c.id, wave).unwrap();
        let f = s
            .finish_feature_creation(&c.id, ReadyAction::LeaveInWave)
            .unwrap();
        let published:i64=db.query_row("SELECT count(*) FROM forge_rupture_publications WHERE creation_id=?1 AND state='published'",[&c.id],|r|r.get(0)).unwrap();
        assert_eq!(published, 1);
        let rounds: i64 = db
            .query_row(
                "SELECT count(*) FROM forge_rupture_runs WHERE creation_id=?1",
                [&c.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rounds, if fast { 0 } else { 2 });
        assert_eq!(f.brief.tasks.len(), 1);
        assert_eq!(
            s.architecture_rules(&h.project).unwrap()[0].exceptions[0]
                .expires_at
                .is_some(),
            fast
        );
        ledger.record(&id,CellStatus::Done{tokens:None,duration_ms:start.elapsed().as_millis() as u64,
            result:serde_json::json!({"mode":"rehearsal","published":published,"turns":rounds,"fast":fast})}).unwrap();
        ledger.save(&journal).unwrap();
        ledger = Ledger::resume(&journal, "bb3-cli-rehearsal-v1", &cells).unwrap();
    }
    assert_eq!(ledger.next_cell(), Next::Finished);
    assert!(ledger.missing().is_empty());
}

fn install_approval_listener(harness: &Harness) {
    // Activate a YAML listener on `FeatureApproved` to verify single delivery after Pronto.
    let listener_yaml = "\
schemaVersion: 1
name: Approval observer
agents:
  - id: observer
    instructions: Record approval. pipeline-step-fixture:text
    agent: {transport: cli, backend: claude, model: haiku}
input: {delivery: [observer], trigger: {kind: domain_event, event: feature_approved}}
";
    let SavePipelineDefinitionOutcome::Saved { definition } = harness
        .service
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: harness.project.clone(),
            pipeline_id: "approval-observer".into(),
            yaml: listener_yaml.into(),
            expected_sha256: None,
        })
        .unwrap()
    else {
        panic!("listener should save");
    };
    harness
        .service
        .activate_pipeline(
            &harness.project,
            "approval-observer",
            definition.content_sha256.as_deref().unwrap(),
        )
        .unwrap();
}

#[cfg(windows)]
fn install_receipt_rule(h: &Harness) {
    let root = h.workspace.path();
    std::fs::create_dir_all(root.join("observatory")).unwrap();
    std::fs::write(root.join("observatory/sky.toml"), "format_version = 1\n").unwrap();
    git(root, &["add", "observatory/sky.toml"]);
    git(root, &["commit", "-q", "-m", "Start Observatory"]);
    h.index_sky();
    let s = &h.service;
    let db = Connection::open(s.database_path()).unwrap();
    let map =
        serde_json::json!({"system":"Shop","parts":"Billing","modules":"Mail","startHere":"src"});
    db.execute(
        "INSERT INTO architecture_portraits(id,project_id,execution_id,branch_ref,head_oid,facts_json,map_json,backend,model,light,created_at)
        VALUES('p1',?1,'e1','main','abc','{}',?2,'claude','haiku',1,'now')",
        rusqlite::params![h.project, map.to_string()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO architecture_proposals(id,portrait_id,project_id,rank,key,level,band,checker,origin,divergence,queue,decision_json,fingerprint,cases,exceptions_json,state)
        VALUES('q1','p1',?1,1,'mail-only','modules','rule','app','observed',0,'queue','{}','f',5,'[]','accepted')",
        [&h.project],
    )
    .unwrap();
    let rule = serde_json::json!({"schemaVersion":1,"id":"R-09","statement":"Receipts belong in mail.","checker":"app",
        "expression":{"fact":"location","pattern":"receipts.rs","within":["mail"]},"exceptions":[],"constellation":"con-1"});
    db.execute(
        "INSERT INTO architecture_rules(id,project_id,proposal_id,checker,rule_json,created_at)
        VALUES('R-09',?1,'q1','app',?2,'now')",
        rusqlite::params![h.project, rule.to_string()],
    )
    .unwrap();
}

/// Journey 3: Portuguese note saved before any model runs, feature creation from that note seed,
/// Prumo rejection and return loop, human approval, change invalidating prior approval, M6/fit
/// conflict, rupture decision, crash at Pronto before marking publication applied, reopen and
/// reconcile, single `FeatureApproved` consumption, and real `start.rs` execution launch.
#[cfg(windows)]
#[test]
fn integrated_note_to_implementation_fences_the_approval_event_across_restart() {
    use ikore_contracts::forge::{
        ApproveRuptureV1, ArchitectureBaseV1, FitMarkV1, RuptureDecisionV1,
    };
    use ikore_core::companion_notes::{
        CaptureNoteRequest, CompanionNotesService, NoteScribeRuntime,
    };
    let _fixtures = Fixtures::install();
    let mut h = Harness::start();
    install_receipt_rule(&h);
    install_approval_listener(&h);
    let db = Connection::open(h.service.database_path()).unwrap();
    let input = "Quero receber por e-mail o comprovante de cada cobrança. [fixture:journey-plan]";
    let note = {
        // A current-thread runtime that has not yet been polled cannot dispatch a model.
        let idle = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let scribe = Arc::new(
            NoteScribeRuntime::new(
                h.service.clone(),
                Arc::new(ikore_core::AppEventBus::default()),
                idle.handle().clone(),
            )
            .unwrap(),
        );
        let submit = || {
            scribe
                .capture(CaptureNoteRequest {
                    project_id: h.project.clone(),
                    request_id: "capture-pt".into(),
                    raw_input: input.into(),
                    source_type: Default::default(),
                })
                .unwrap()
        };
        let saved = submit();
        assert_eq!(submit().id, saved.id);
        let raw: String = db
            .query_row(
                "SELECT raw_input FROM companion_notes WHERE id=?1",
                [&saved.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw, input);
        assert_eq!(
            db.query_row("SELECT count(*) FROM terminal_runs", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
            0
        );
        saved.id
    };
    h.reopen();
    h.index_sky();
    let stored = CompanionNotesService::new(h.service.clone())
        .get(&h.project, &note)
        .unwrap();
    assert_eq!(stored.raw_input, input);
    let s = &h.service;
    let c = s
        .start_feature_creation(
            &h.project,
            CreationSeed::Note {
                note_id: stored.id,
                text: stored.raw_input,
            },
        )
        .unwrap();
    assert_eq!(
        s.feature_links_for_note(&h.project, &note).unwrap(),
        std::slice::from_ref(&c.feature_id)
    );
    assert_eq!(
        c.architecture.as_ref().unwrap().context.base,
        ArchitectureBaseV1::A
    );
    let plan = h.wait_checkpoint("compass", CheckpointKind::AgentReview);
    let current = || s.feature_creation(&c.id).unwrap().unwrap();
    let view = current();
    assert_eq!(view.plan_versions, [1, 2]);
    let rejection = s.creation_plan_reviews(&c.id, 1).unwrap();
    assert_eq!(rejection.len(), 1);
    assert!(rejection[0].1.summary.contains("tighter error-handling"));
    assert_eq!(s.creation_plan_reviews(&c.id, 2).unwrap().len(), 1);
    let accept = |version| {
        s.decide_creation_card(
            &c.id,
            CreationStep::Plan,
            version,
            "t1",
            CardDecision::Accept,
            None,
        )
        .unwrap();
        s.answer_creation_plan(&c.id, version, None).unwrap();
        h.wait_checkpoint("sextant", CheckpointKind::AgentReview)
    };
    let k2 = accept(2);
    s.approve_feature_creation(&c.id, 1, 2).unwrap();
    assert_eq!(current().approved_versions, Some((1, 2)));
    s.change_feature_creation(
        &c.id,
        CreationStep::Plan,
        "Place the delivery in src/receipts.rs.",
    )
    .unwrap();
    assert!(current().approved_versions.is_none());
    let revised = h.wait_checkpoint("compass", CheckpointKind::AgentReview);
    assert_ne!(revised.id, plan.id);
    let newer = current().plan.unwrap().0;
    assert!(newer > 2);
    assert_ne!(accept(newer).id, k2.id);
    let now = current();
    let a = now.architecture.unwrap();
    assert_eq!(a.fits[0].mark, FitMarkV1::Breaks);
    assert_eq!(a.fits[0].broken_rules, ["R-09"]);
    assert!(s.approve_feature_creation(&c.id, 1, 2).is_err());
    assert!(s.approve_feature_creation(&c.id, 1, newer).is_err());
    s.approve_creation_rupture(
        &c.id,
        &ApproveRuptureV1 {
            assessment_version: now.assessment.unwrap().0,
            rule_id: "R-09".into(),
            decision: RuptureDecisionV1::TemporaryException {
                paths: vec!["src/receipts.rs".into()],
                until: a.suggested_expiry,
                condition: None,
            },
            reason: "Ship the billing change before moving the mail adapter.".into(),
            decision_text: None,
            break_now: true,
            migration: vec![],
            link_larger_migration: false,
        },
    )
    .unwrap();
    s.approve_feature_creation(&c.id, 1, newer).unwrap();
    assert_eq!(s.suggest_creation_wave(&c.id).unwrap().0, Wave::Current);
    s.choose_creation_wave(&c.id, Wave::Current).unwrap();
    db.execute_batch("CREATE TRIGGER journey_power_loss BEFORE UPDATE OF state ON forge_rupture_publications WHEN NEW.state='published' BEGIN SELECT RAISE(ABORT,'power loss after writing Sky'); END;").unwrap();
    assert!(
        s.finish_feature_creation(&c.id, ReadyAction::ImplementNow)
            .is_err()
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM forge_rupture_publications WHERE creation_id=?1 AND state='pending'",
            [&c.id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert!(
        s.pipeline_executions(&h.project, "approval-observer")
            .unwrap()
            .is_empty()
    );
    let launches = || {
        db.query_row(
            "SELECT count(DISTINCT active_pulsation_id) FROM work_tasks WHERE feature_id=?1",
            [&c.feature_id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(launches(), 0);
    h.shut_down();
    db.execute_batch("DROP TRIGGER journey_power_loss").unwrap();
    h.reopen();
    h.index_sky();
    let s = &h.service;
    s.reconcile_pending_feature_creations(&h.project).unwrap();
    assert_eq!(
        s.reconcile_pending_feature_creations(&h.project).unwrap(),
        0
    );
    assert_eq!(
        s.feature_creation(&c.id).unwrap().unwrap().step,
        CreationStep::Done
    );
    let replay = s
        .finish_feature_creation(&c.id, ReadyAction::ImplementNow)
        .unwrap();
    assert_eq!(replay.id, c.feature_id);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM forge_rupture_publications WHERE creation_id=?1 AND state='published'",
            [&c.id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM forge_commands WHERE kind='approve_and_start' AND request_id=?1",
            [format!("creation-start-{}", c.id)],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM pulsations WHERE project_id=?1",
            [&h.project],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(launches(), 1);
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let runs = s
            .pipeline_executions(&h.project, "approval-observer")
            .unwrap();
        assert!(runs.len() <= 1, "{runs:?}");
        if let Some(run) = runs.first().filter(|v| !v.status.is_active()) {
            assert_eq!(
                run.status,
                ikore_core::pipeline_files::execution::ExecutionStatus::Completed,
                "{run:?}"
            );
            assert_eq!(run.node("observer").unwrap().run_index, 1);
            assert!(run.node("observer").unwrap().terminal_run_id.is_some());
            break;
        }
        assert!(Instant::now() < deadline, "{runs:?}");
        std::thread::yield_now();
    }
    h.reopen();
    assert_eq!(
        h.service
            .pipeline_executions(&h.project, "approval-observer")
            .unwrap()
            .len(),
        1
    );
    assert_eq!(launches(), 1);
}

/// Journey 3 control (Scenario C): without Sky and without consent, feature creation still starts
/// an eligible execution through `start.rs` while leaving zero Observatory files and zero
/// persisted transient architecture observations in SQLite, logs, or `knowledge/`.
#[cfg(windows)]
#[test]
fn integrated_without_sky_starts_a_task_without_saving_a_portrait() {
    use ikore_contracts::forge::ArchitectureBaseV1;
    fn check_bytes(path: &Path, marker: &str) {
        if !path.exists() {
            return;
        }
        for item in std::fs::read_dir(path).unwrap() {
            let entry = item.unwrap().path();
            if entry.is_dir() {
                check_bytes(&entry, marker);
                continue;
            }
            let raw = std::fs::read(&entry).unwrap();
            assert!(
                !raw.windows(marker.len())
                    .any(|slice| slice == marker.as_bytes()),
                "transient Scenario C observation persisted in {entry:?}"
            );
        }
    }
    let _fixtures = Fixtures::install();
    let mut h = Harness::start();
    let marker = "ephemeralforge812";
    std::fs::write(
        h.workspace.path().join("Cargo.toml"),
        format!("[package]\nname = \"{marker}\"\nversion = \"0.1.0\"\n"),
    )
    .unwrap();
    let s = &h.service;
    let c = s
        .start_feature_creation(
            &h.project,
            CreationSeed::Text {
                text: "Send receipts. [fixture:raw-graph]".into(),
            },
        )
        .unwrap();
    assert_eq!(c.architecture.unwrap().context.base, ArchitectureBaseV1::C);
    h.wait_checkpoint("compass", CheckpointKind::AgentReview);
    s.decide_creation_card(
        &c.id,
        CreationStep::Plan,
        1,
        "t1",
        CardDecision::Accept,
        None,
    )
    .unwrap();
    s.answer_creation_plan(&c.id, 1, None).unwrap();
    h.wait_checkpoint("sextant", CheckpointKind::AgentReview);
    s.approve_feature_creation(&c.id, 1, 1).unwrap();
    s.suggest_creation_wave(&c.id).unwrap();
    s.choose_creation_wave(&c.id, Wave::Current).unwrap();
    let approved = s
        .finish_feature_creation(&c.id, ReadyAction::ImplementNow)
        .unwrap();
    h.reopen();
    let db = Connection::open(h.service.database_path()).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM architecture_portraits", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM architecture_proposals", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM architecture_rules", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap(),
        0
    );
    assert_eq!(
        db.query_row(
            "SELECT count(DISTINCT active_pulsation_id) FROM work_tasks WHERE feature_id=?1",
            [approved.id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    drop(db);
    h.shut_down();
    assert!(!h.workspace.path().join("observatory").exists());
    check_bytes(h.data.path(), marker);
    check_bytes(&h.workspace.path().join("knowledge"), marker);
}
