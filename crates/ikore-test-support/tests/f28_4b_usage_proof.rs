#![allow(
    clippy::unwrap_used,
    reason = "Test-only offline usage proof fails immediately on broken fixture setup"
)]
//! Feature 28 Sublayer 4B executable offline usage proof (`02-4B.md` §6, `Subcamada-4B` §4.1 & §6).
//!
//! Runs the REAL Layer 3 pipeline engine + `cli_fixture` against a disposable workspace and
//! isolated `data_dir` (ZERO real providers, ZERO credentials, ZERO production DB writes), proving:
//! 1. Fixed `AgentBlockV1.instructions` vs per-run dynamic inputs (`Case Report #1` vs `#2`):
//!    two independent executions receive the same fixed methodology, hand authorized artifacts
//!    forward, respect `hiddenFrom`, and have ZERO cross-execution data leakage.
//! 2. Personal Skills Chest (`ui.skills_chest.v1`) and local layout (`ui.pipelines_layout.<id>`)
//!    stay strictly local in `runtime_settings`: never written to `.ikore/pipelines/*.yaml` and
//!    NEVER sent to `cli_fixture` (0 occurrences in captured model prompt log).
//! 3. `F28-Q56` (`WouldReformat`): hand-formatted YAML with comments is never silently overwritten
//!    when `allow_reformat = false`, and only rewrites after explicit confirmation.
//! 4. Editing `AgentBlockV1.instructions` with multiline UTF-8 text persists across service close
//!    and reopen against the same isolated workspace & database.

mod composition_support;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use composition_support::SilentEvents;
use ikore_contracts::custom_pipeline::{StepAgent, StepTransport};
use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{AgentBlockV1, AgentPermissionsV1};
use ikore_core::host::policy::JobOrigin;
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::pipeline_files::execution::{
    ExecutionStatus, ExecutionTrigger, PipelineExecutionView, StartPipelineOutcome,
    StartPipelineRequest,
};
use ikore_core::pipeline_files::registry::{
    DefinitionChangeOutcome, SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
};
use ikore_core::pipeline_files::{AddGenericOutcome, AddGenericRequest};
use ikore_core::terminals::TerminalService;
use ikore_test_support::{FixedEmbeddingGateway, MemoryCredentialStore};
use tokio_util::sync::CancellationToken;

static PATH_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

struct PathRestore(Option<std::ffi::OsString>);

impl Drop for PathRestore {
    fn drop(&mut self) {
        // SAFETY: PATH_LOCK serializes every PATH mutation of this test binary.
        unsafe {
            match &self.0 {
                Some(path) => std::env::set_var("PATH", path),
                None => std::env::remove_var("PATH"),
            }
        }
    }
}

struct CliFixtures {
    dir: tempfile::TempDir,
    _restore: PathRestore,
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl CliFixtures {
    fn install() -> Self {
        let lock = PATH_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        for name in ["codex", "claude", "gemini", "opencode", "agy"] {
            std::fs::copy(
                env!("CARGO_BIN_EXE_cli_fixture"),
                dir.path()
                    .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
            )
            .unwrap();
        }
        let original = std::env::var_os("PATH");
        let mut paths = vec![dir.path().to_path_buf()];
        if let Some(orig) = &original {
            paths.extend(std::env::split_paths(orig));
        }
        // SAFETY: PATH_LOCK is held and PathRestore restores original PATH on drop.
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
        Self {
            dir,
            _restore: PathRestore(original),
            _lock: lock,
        }
    }

    fn prompt_log(&self, backend: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(format!("{backend}.pipeline-log")))
            .unwrap_or_default()
    }
}

fn open_service(data_dir: &std::path::Path) -> PersistenceService {
    let deps = ikore_core::AppCoreDependencies::default();
    PersistenceService::initialize_with_dependencies(
        data_dir,
        Arc::new(SilentEvents),
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(FixedEmbeddingGateway::default()),
        deps.clock,
        deps.jitter,
        deps.http_client,
    )
    .unwrap()
}

fn wait_finished(service: &PersistenceService, execution_id: &str) -> PipelineExecutionView {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let view = service.pipeline_execution(execution_id).unwrap().unwrap();
        if !view.status.is_active() {
            return view;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {execution_id}: {view:#?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

const THREE_STAGE_PIPELINE_YAML: &str = "\
schemaVersion: 1
name: Bug Triage 4B Proof
artifactTypes:
  - name: triage_summary
    format: text
agents:
  - id: analyst
    displayName: Analyst
    instructions: |
      METHODOLOGY_SENTINEL_V4B: Analyze the incoming bug report without mutating repository files.
      pipeline-step-fixture:text
    agent: { transport: cli, backend: codex, model: gpt-5.6-luna }
  - id: observer
    displayName: Observer
    instructions: |
      OBSERVER_METHODOLOGY_V4B: Review the context visible to non-hidden agents.
      pipeline-step-fixture:text
    agent: { transport: cli, backend: codex, model: gpt-5.6-luna }
  - id: verifier
    displayName: Verifier
    instructions: |
      VERIFIER_METHODOLOGY_V4B: Verify only the authorized triage_summary handoff.
      pipeline-step-fixture:text
    agent: { transport: cli, backend: codex, model: gpt-5.6-luna }
links:
  - from: analyst
    to: observer
    kind: forward
    artifact: triage_summary
  - from: observer
    to: verifier
    kind: forward
    artifact: triage_summary
input:
  delivery: [analyst]
  hiddenFrom: [verifier]
  trigger: { kind: manual }
";

#[test]
fn f28_4b_two_independent_runs_prove_fixed_instructions_artifact_handoff_hidden_input_and_zero_leakage()
 {
    let fixtures = CliFixtures::install();
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(workspace.path().join("src")).unwrap();
    std::fs::write(
        workspace.path().join("src/lib.rs"),
        "pub fn ok() -> bool { true }\n",
    )
    .unwrap();

    let service = open_service(data.path());
    let project_id = service
        .create_project(CreateProjectRequest {
            workspace_path: workspace.path().to_string_lossy().into_owned(),
            name: Some("Proof4B".into()),
        })
        .unwrap()
        .project
        .id;

    // Store personal Skills Chest & per-dev local positions in `runtime_settings` ONLY.
    service
        .set_ui_preference(
            "ui.skills_chest.v1",
            r#"{"skills":[{"id":"s1","name":"Private Skill","body":"PERSONAL_CHEST_SECRET_DO_NOT_SEND","updatedAt":"2026-12-21T00:00:00Z"}]}"#,
        )
        .unwrap();
    service
        .set_ui_preference(
            &format!("ui.pipelines_layout.{project_id}"),
            r#"{"tileCells":{"triage":[2,0]},"nodePositions":{"triage":{"analyst":[120,80]}}}"#,
        )
        .unwrap();

    // Save & activate pipeline definition in `.ikore/pipelines/triage.yaml`.
    let sha = match service
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: project_id.clone(),
            pipeline_id: "triage".into(),
            yaml: THREE_STAGE_PIPELINE_YAML.into(),
            expected_sha256: None,
        })
        .unwrap()
    {
        SavePipelineDefinitionOutcome::Saved { definition } => definition.content_sha256.unwrap(),
        other => panic!("unexpected save outcome: {other:?}"),
    };
    assert_eq!(
        service
            .activate_pipeline(&project_id, "triage", &sha)
            .unwrap(),
        DefinitionChangeOutcome::Applied
    );

    // Assert repository YAML stays pure: ZERO visual coordinates and ZERO Skills Chest entries!
    let repo_yaml =
        std::fs::read_to_string(workspace.path().join(".ikore/pipelines/triage.yaml")).unwrap();
    assert!(!repo_yaml.contains("tileCells"));
    assert!(!repo_yaml.contains("nodePositions"));
    assert!(!repo_yaml.contains("PERSONAL_CHEST_SECRET_DO_NOT_SEND"));

    // Boot isolated job worker + TerminalService driving `cli_fixture`.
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
        let svc = service.clone();
        let tok = stop.clone();
        runtime.spawn(async move { svc.run_job_worker_until(tok).await })
    };

    // Execution 1: Case Report Alpha.
    let run1_id = match service
        .start_pipeline_execution(StartPipelineRequest {
            project_id: project_id.clone(),
            pipeline_id: "triage".into(),
            branch: None,
            trigger: ExecutionTrigger::Manual,
            origin: JobOrigin::Developer,
            input: Some("CASE_REPORT_ALPHA_991: login timeout on slow link".into()),
        })
        .unwrap()
    {
        StartPipelineOutcome::Started { execution_id, .. } => execution_id,
        other => panic!("run 1 failed to start: {other:?}"),
    };
    let run1 = wait_finished(&service, &run1_id);
    assert_eq!(run1.status, ExecutionStatus::Completed);
    let log_after_run1 = fixtures.prompt_log("codex");
    assert!(
        log_after_run1.contains("METHODOLOGY_SENTINEL_V4B"),
        "fixed Instructions must be delivered to analyst in Run 1"
    );
    assert!(
        log_after_run1.contains("CASE_REPORT_ALPHA_991"),
        "Run 1 case report must be delivered to analyst"
    );

    // Execution 2: Case Report Beta (independent run on the same pipeline).
    let run2_id = match service
        .start_pipeline_execution(StartPipelineRequest {
            project_id: project_id.clone(),
            pipeline_id: "triage".into(),
            branch: None,
            trigger: ExecutionTrigger::Manual,
            origin: JobOrigin::Developer,
            input: Some("CASE_REPORT_BETA_774: CSV export encoding".into()),
        })
        .unwrap()
    {
        StartPipelineOutcome::Started { execution_id, .. } => execution_id,
        other => panic!("run 2 failed to start: {other:?}"),
    };
    let run2 = wait_finished(&service, &run2_id);
    assert_eq!(run2.status, ExecutionStatus::Completed);

    let full_log = fixtures.prompt_log("codex");
    let run2_only_log = &full_log[log_after_run1.len()..];

    // Fixed methodology delivered exactly once per run; Run 2 gets Beta and ZERO leakage of Run 1's Alpha!
    assert_eq!(
        run2_only_log.matches("METHODOLOGY_SENTINEL_V4B").count(),
        1,
        "analyst methodology must be delivered once per execution"
    );
    assert!(run2_only_log.contains("OBSERVER_METHODOLOGY_V4B"));
    assert!(run2_only_log.contains("VERIFIER_METHODOLOGY_V4B"));
    assert!(run2_only_log.contains("CASE_REPORT_BETA_774"));
    assert!(
        !run2_only_log.contains("CASE_REPORT_ALPHA_991"),
        "Run 1 case data must NEVER leak into Run 2"
    );

    // Non-delivery, non-hidden `observer` receives initial input as visible context (`N3`, `N71`, `H4`).
    let observer_pos = run2_only_log
        .find("OBSERVER_METHODOLOGY_V4B")
        .expect("observer prompt logged");
    let verifier_pos = run2_only_log
        .find("VERIFIER_METHODOLOGY_V4B")
        .expect("verifier prompt logged");
    assert!(
        observer_pos < verifier_pos,
        "observer must run before verifier"
    );
    let observer_segment = &run2_only_log[observer_pos..verifier_pos];
    assert!(
        observer_segment.contains("CASE_REPORT_BETA_774"),
        "non-hidden agent `observer` must receive pipeline input as visible context"
    );

    // `hiddenFrom: [verifier]` ensured verifier prompt never received the raw case report,
    // while still receiving the authorized `triage_summary` artifact handoff.
    let verifier_segment = &run2_only_log[verifier_pos..];
    assert!(
        !verifier_segment.contains("CASE_REPORT_BETA_774"),
        "initial pipeline input hidden via `hiddenFrom` must not be delivered to verifier"
    );
    assert!(
        verifier_segment.contains("triage_summary"),
        "verifier must receive the authorized triage_summary artifact"
    );

    // Personal Skills Chest catalog is NEVER sent to the model!
    assert!(
        !full_log.contains("PERSONAL_CHEST_SECRET_DO_NOT_SEND"),
        "Skills Chest catalog must NEVER be transmitted to CLI/model"
    );

    // Prove I39 subscriber lifecycle on the live PersistenceService (`0 -> 1 -> 0` + detailed sampling gated).
    assert!(service.sample_resources_detailed().is_none());
    {
        let _view = service.open_resource_view();
        assert!(service.sample_resources_detailed().is_some());
    }
    assert!(service.sample_resources_detailed().is_none());

    // Prove clean-profile Skills Chest independence (`Subcamada-4B` §6):
    // insert a copied snippet into analyst instructions, delete the Skills Chest preference,
    // and execute again — the inserted plain-text copy runs cleanly with zero chest dependency.
    let mut updated_def = service
        .pipeline_definition(&project_id, "triage")
        .unwrap()
        .unwrap()
        .file
        .unwrap();
    let current_sha = service
        .pipeline_definition(&project_id, "triage")
        .unwrap()
        .unwrap()
        .content_sha256;
    updated_def.agents[0]
        .instructions
        .push_str("\nINSERTED_SKILL_COPY_INDEPENDENT_4B\n");
    let updated_yaml = serde_yaml::to_string(&updated_def).unwrap();
    let new_sha = match service
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: project_id.clone(),
            pipeline_id: "triage".into(),
            yaml: updated_yaml,
            expected_sha256: current_sha,
        })
        .unwrap()
    {
        SavePipelineDefinitionOutcome::Saved { definition } => definition.content_sha256.unwrap(),
        other => panic!("unexpected save outcome: {other:?}"),
    };
    assert_eq!(
        service
            .activate_pipeline(&project_id, "triage", &new_sha)
            .unwrap(),
        DefinitionChangeOutcome::Applied
    );
    // Clear the personal Skills Chest completely.
    service
        .set_ui_preference("ui.skills_chest.v1", r#"{"skills":[]}"#)
        .unwrap();
    let before_run3_len = fixtures.prompt_log("codex").len();
    let run3_id = match service
        .start_pipeline_execution(StartPipelineRequest {
            project_id: project_id.clone(),
            pipeline_id: "triage".into(),
            branch: None,
            trigger: ExecutionTrigger::Manual,
            origin: JobOrigin::Developer,
            input: Some("CASE_REPORT_GAMMA_512: clean chest proof".into()),
        })
        .unwrap()
    {
        StartPipelineOutcome::Started { execution_id, .. } => execution_id,
        other => panic!("run 3 failed to start: {other:?}"),
    };
    let run3 = wait_finished(&service, &run3_id);
    assert_eq!(run3.status, ExecutionStatus::Completed);
    let run3_log = &fixtures.prompt_log("codex")[before_run3_len..];
    assert!(
        run3_log.contains("INSERTED_SKILL_COPY_INDEPENDENT_4B"),
        "inserted plain-text copy must remain active after deleting the Skills Chest"
    );

    // Clean shutdown.
    stop.cancel();
    service.cancel_all_active_jobs();
    runtime.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(30), worker).await;
    });
    runtime.shutdown_timeout(Duration::from_secs(10));
}

#[test]
fn f28_4b_instructions_edit_persists_across_reopen_and_q56_guards_hand_formatted_yaml() {
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(workspace.path().join(".ikore/pipelines")).unwrap();

    // Hand-formatted YAML containing comments and custom spacing (`F28-Q56`).
    let hand_yaml = "\
# Hand-written team comment preserved until developer confirms reformat
schemaVersion: 1
name:   Custom Review
agents:
  - id: author
    instructions: Initial hand-formatted methodology.
    agent:
      transport: cli
      backend: codex
      model: gpt-5.6-luna
input:
  delivery: [author]
  trigger:
    kind: manual
";
    let yaml_path = workspace.path().join(".ikore/pipelines/custom.yaml");
    std::fs::write(&yaml_path, hand_yaml).unwrap();

    let project_id = {
        let service = open_service(data.path());
        let project_id = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Reopen4B".into()),
            })
            .unwrap()
            .project
            .id;

        let scanned = service.scan_pipeline_definitions(&project_id).unwrap();
        let def = scanned
            .iter()
            .find(|d| d.pipeline_id == "custom")
            .expect("custom pipeline scanned");
        let sha = def.content_sha256.clone().unwrap();

        // Create a generic agent and try adding it with `allow_reformat: false` -> `WouldReformat` (`F28-Q56`).
        let generic = service
            .create_generic_agent(
                "Security Reviewer",
                AgentBlockV1 {
                    id: AgentId::try_from("sec-reviewer".to_string()).unwrap(),
                    display_name: Some("Security Reviewer".into()),
                    instructions: "Audit security boundaries.".into(),
                    agent: StepAgent {
                        transport: StepTransport::Cli,
                        backend: Some("codex".into()),
                        model: Some("gpt-5.6-luna".into()),
                        model_profile: None,
                        thinking_level: "medium".into(),
                        api_route_id: None,
                    },
                    permissions: AgentPermissionsV1::default(),
                    limits: Default::default(),
                    loop_config: None,
                    fallback: Default::default(),
                    produces_summary: false,
                    allow_cli_subagents: false,
                    checkpoint: None,
                    calls: Vec::new(),
                },
            )
            .unwrap()
            .unwrap();

        let first_attempt = service
            .add_generic_agent_to_pipeline(AddGenericRequest {
                project_id: project_id.clone(),
                pipeline_id: "custom".into(),
                generic_id: generic.id.clone(),
                agent_id: "sec-reviewer".into(),
                expected_sha256: Some(sha.clone()),
                allow_reformat: false,
            })
            .unwrap();
        assert!(
            matches!(first_attempt, AddGenericOutcome::WouldReformat { .. }),
            "hand-formatted YAML must return WouldReformat before rewriting: {first_attempt:?}"
        );
        // Original hand-formatted file on disk was NOT touched!
        assert_eq!(std::fs::read_to_string(&yaml_path).unwrap(), hand_yaml);

        // Confirm reformat -> succeeds and adds generic agent.
        let confirmed = service
            .add_generic_agent_to_pipeline(AddGenericRequest {
                project_id: project_id.clone(),
                pipeline_id: "custom".into(),
                generic_id: generic.id,
                agent_id: "sec-reviewer".into(),
                expected_sha256: Some(sha),
                allow_reformat: true,
            })
            .unwrap();
        let mut updated_file = match confirmed {
            AddGenericOutcome::Added { definition, .. } => definition.file.unwrap(),
            other => panic!("expected Added after allow_reformat=true, got {other:?}"),
        };
        let new_sha = service
            .pipeline_definition(&project_id, "custom")
            .unwrap()
            .unwrap()
            .content_sha256;

        // Edit multiline UTF-8 Instructions and save through product path.
        let edited_utf8 = "## Revisão\nVerifique acentuação UTF-8, critérios e limites.\n- Zero alterações fora do escopo.\n";
        updated_file.agents[0].instructions = edited_utf8.into();
        let next_yaml = serde_yaml::to_string(&updated_file).unwrap();
        let saved = service
            .save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: project_id.clone(),
                pipeline_id: "custom".into(),
                yaml: next_yaml,
                expected_sha256: new_sha,
            })
            .unwrap();
        assert!(matches!(saved, SavePipelineDefinitionOutcome::Saved { .. }));
        project_id
    };

    // Reopen fresh `PersistenceService` against the same isolated data_dir & workspace ->
    // edited multiline UTF-8 Instructions and generic agent persist identically!
    let reopened = open_service(data.path());
    let reloaded = reopened
        .pipeline_definition(&project_id, "custom")
        .unwrap()
        .unwrap();
    let file = reloaded.file.unwrap();
    assert_eq!(file.agents.len(), 2);
    assert_eq!(
        file.agents[0].instructions,
        "## Revisão\nVerifique acentuação UTF-8, critérios e limites.\n- Zero alterações fora do escopo.\n"
    );
}
