#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ikore_core::chat_service::{
    ChatExecutionTargetRequest, ChatService, CreateChatConversationRequest,
    GetChatConversationRequest, NoopChatEventSink, SendChatMessageRequest,
};
use ikore_core::llm::credentials::CredentialStore;
use ikore_core::llm::error::LlmError;
use ikore_core::llm::{AgentExecutionTarget, AgentRole, LlmRequest, ResponseFormat};
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::terminals::{
    AgentExecutionMode, CliAvailabilityState, CliBackend, CliModelCatalogState,
    CliModelSelectionSource, ResumeManualRunRequest, StartManualRunRequest, TerminalEventEnvelope,
    TerminalEventKind, TerminalEventSink, TerminalRunStatus, TerminalService, ThinkingLevel,
    UpdateCliAgentConfigRequest,
};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct CollectSink(Mutex<Vec<TerminalEventEnvelope>>);

impl TerminalEventSink for CollectSink {
    fn emit(&self, envelope: &TerminalEventEnvelope) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(envelope.clone());
    }
}

struct Harness {
    project_id: String,
    database_path: PathBuf,
    terminals: Arc<TerminalService>,
    sink: Arc<CollectSink>,
    _data: TempDir,
    _workspace: TempDir,
}

fn harness(custom_args: Vec<String>) -> Harness {
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(workspace.path().join("src")).unwrap();
    std::fs::write(workspace.path().join("src/lib.rs"), "pub fn fixture() {}\n").unwrap();
    let persistence = PersistenceService::initialize(data.path()).unwrap();
    let project = persistence
        .create_project(CreateProjectRequest {
            workspace_path: workspace.path().to_string_lossy().into_owned(),
            name: Some("CLI executor fixture".into()),
        })
        .unwrap()
        .project;
    let sink = Arc::new(CollectSink::default());
    let terminals = Arc::new(
        TerminalService::new(
            persistence.database_path(),
            tokio::runtime::Handle::current(),
            sink.clone(),
        )
        .unwrap(),
    );
    terminals
        .repository()
        .ensure_project_configs(&project.id, false)
        .unwrap();
    let current = terminals
        .repository()
        .get_config(&project.id, AgentRole::BackendAgent)
        .unwrap();
    let custom = terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: project.id.clone(),
            agent_role: AgentRole::BackendAgent,
            execution_mode: AgentExecutionMode::ApiDirect,
            backend: CliBackend::Custom,
            model: Some("haiku".into()),
            model_profile: None,
            model_source: CliModelSelectionSource::Manual,
            thinking_level: ThinkingLevel::Default,
            custom_executable: Some(env!("CARGO_BIN_EXE_cli_fixture").into()),
            custom_args: [vec!["--fixture-model".into(), "haiku".into()], custom_args].concat(),
            custom_risk_ack: true,
            cli_silence_timeout_ms: None,
            expected_version: current.version,
        })
        .unwrap();
    terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: project.id.clone(),
            agent_role: AgentRole::BackendAgent,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: CliBackend::Custom,
            model: Some("haiku".into()),
            model_profile: None,
            model_source: CliModelSelectionSource::Manual,
            thinking_level: ThinkingLevel::Default,
            custom_executable: custom.custom_executable.clone(),
            custom_args: custom.custom_args.clone(),
            custom_risk_ack: true,
            cli_silence_timeout_ms: None,
            expected_version: custom.version,
        })
        .unwrap();
    Harness {
        _data: data,
        _workspace: workspace,
        project_id: project.id,
        database_path: persistence.database_path().to_path_buf(),
        terminals,
        sink,
    }
}

#[derive(Default)]
struct NoIkoreCredentials(AtomicUsize);

impl CredentialStore for NoIkoreCredentials {
    fn get(&self, _credential_ref: &str) -> Result<Option<String>, LlmError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(None)
    }

    fn set(&self, _credential_ref: &str, _secret: &str) -> Result<(), LlmError> {
        panic!("CLI Companion must not store Ikore credentials")
    }

    fn delete(&self, _credential_ref: &str) -> Result<bool, LlmError> {
        panic!("CLI Companion must not delete Ikore credentials")
    }
}

fn request(project_id: &str, deadline: Instant) -> LlmRequest {
    LlmRequest {
        execution_id: "fixture-execution".to_string().into(),
        generation_id: "fixture-generation".to_string().into(),
        project_id: project_id.into(),
        pulsation_id: None,
        job_id: None,
        agent_run_id: None,
        job_chain: "fixture".into(),
        target: AgentExecutionTarget::canonical(AgentRole::BackendAgent),
        stage: "Code".into(),
        system_prompt: "Read-only fixture".into(),
        user_prompt: "payload-from-stdin".into(),
        response_format: ResponseFormat::Text,
        max_output_tokens: 100,
        temperature: 0.0,
        deadline,
        stream: true,
        legacy_provider: "fixture".into(),
        legacy_model: "fixture".into(),
        dispatch: ikore_core::llm::DispatchPolicy::default(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn progressive_cli_budget_outlives_api_deadline_without_an_active_viewer() {
    let harness = harness(vec!["--mode".into(), "paced".into()]);
    let initial = Instant::now() + Duration::from_millis(500);
    let mut request = request(&harness.project_id, initial);
    request.dispatch.cli_timeout = Some(ikore_core::agent_timeout::CliTimeoutBudget {
        policy: ikore_core::AgentTimeoutPolicy::new(500, 1_000, 5_000, 250),
        deadline: Instant::now() + Duration::from_secs(5),
    });
    let result = harness
        .terminals
        .execute_llm_request(&request, &CancellationToken::new())
        .await
        .unwrap()
        .unwrap();
    assert!(Instant::now() > initial);
    assert_eq!(
        request.deadline, initial,
        "API deadline must remain unchanged"
    );
    assert!(result.raw_output.contains("completed after initial budget"));
    let run = harness
        .terminals
        .repository()
        .get_run(&result.terminal_run_id)
        .unwrap();
    assert_eq!(run.status, TerminalRunStatus::Completed);
    let events = harness
        .terminals
        .repository()
        .list_events(&run.id, 0, 100)
        .unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.content.contains("max_queue_delay_ms="))
    );
}

/// ADR-025: the same silent CLI expires under the normal silence window and
/// completes inside the observation trial, which records how long the pipes
/// stayed quiet. The window is scaled down from 90 s to keep the test fast.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_cli_expires_normally_but_completes_inside_the_observation_trial() {
    let harness = harness(vec![
        "--mode".into(),
        "quiet".into(),
        "--quiet-ms".into(),
        "2500".into(),
    ]);
    let short_window = || ikore_core::agent_timeout::CliTimeoutBudget {
        policy: ikore_core::AgentTimeoutPolicy::new(300, 300, 10_000, 100),
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let db = rusqlite::Connection::open(&harness.database_path).unwrap();
    db.execute(
        "INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at) VALUES('trial-pulse',?1,'Quiet','Code','running',?2,?2)",
        rusqlite::params![harness.project_id, chrono::Utc::now().to_rfc3339()],
    )
    .unwrap();

    let mut outside = request(
        &harness.project_id,
        Instant::now() + Duration::from_secs(10),
    );
    outside.pulsation_id = Some("trial-pulse".into());
    outside.dispatch.cli_timeout = Some(short_window());
    let error = harness
        .terminals
        .execute_llm_request(&outside, &CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "cli_inactivity_timeout");

    let trial = harness
        .terminals
        .repository()
        .start_cli_observation_trial(&harness.project_id)
        .unwrap();
    let mut inside = request(
        &harness.project_id,
        Instant::now() + Duration::from_secs(10),
    );
    inside.pulsation_id = Some("trial-pulse".into());
    inside.dispatch.cli_timeout = Some(short_window());
    let result = harness
        .terminals
        .execute_llm_request(&inside, &CancellationToken::new())
        .await
        .unwrap()
        .unwrap();
    assert!(result.raw_output.contains("completed after silence"));
    let run = harness
        .terminals
        .repository()
        .get_run(&result.terminal_run_id)
        .unwrap();
    assert_eq!(run.status, TerminalRunStatus::Completed);
    assert_eq!(run.observation_trial_id.as_deref(), Some(trial.id.as_str()));
    assert!(run.deadline_at.is_none(), "a trial run carries no deadline");
    let silence: i64 = db
        .query_row(
            "SELECT max_transport_silence_ms FROM terminal_runs WHERE id=?1",
            [&run.id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(silence >= 1_300, "pipes were quiet ~1.5 s: {silence}");
    let report = harness
        .terminals
        .repository()
        .latest_cli_observation_report(&harness.project_id)
        .unwrap()
        .unwrap();
    assert_eq!((report.trial.admitted_runs, report.successful_runs), (1, 1));
    assert!(report.max_transport_silence_ms.unwrap() >= 1_300);
    assert!(report.runs[0].prep_ms.is_some() && report.runs[0].boot_ms.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn explicit_short_cli_ceiling_is_not_extended_by_progress() {
    let harness = harness(vec!["--mode".into(), "paced".into()]);
    let mut request = request(&harness.project_id, Instant::now() + Duration::from_secs(5));
    request.dispatch.cli_timeout = Some(ikore_core::agent_timeout::CliTimeoutBudget {
        policy: ikore_core::AgentTimeoutPolicy::new(250, 1_000, 5_000, 250),
        deadline: Instant::now() + Duration::from_millis(700),
    });
    let error = harness
        .terminals
        .execute_llm_request(&request, &CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "cli_timeout");
}

/// Only bounds a hang: the wait ends as soon as the status arrives. A loaded CI runner can take
/// more than 5 s to start a freshly copied executable and finish its run.
const STATUS_WAIT: Duration = Duration::from_secs(30);

async fn wait_for_status(
    harness: &Harness,
    run_id: &str,
    expected: TerminalRunStatus,
) -> ikore_core::terminals::TerminalRunStatus {
    tokio::time::timeout(STATUS_WAIT, async {
        loop {
            let status = harness
                .terminals
                .repository()
                .get_run(run_id)
                .unwrap()
                .status;
            if status == expected {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}

static PATH_TEST_LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();

struct PathRestore(Option<std::ffi::OsString>);

impl Drop for PathRestore {
    fn drop(&mut self) {
        // SAFETY: this integration test serializes its PATH mutation with PATH_TEST_LOCK and
        // restores the exact prior value before releasing the guard.
        unsafe {
            if let Some(path) = self.0.take() {
                std::env::set_var("PATH", path);
            } else {
                std::env::remove_var("PATH");
            }
        }
    }
}

#[tokio::test]
async fn official_adapters_capture_and_resume_the_exact_native_session() {
    let _path_lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    for backend in ["codex", "claude", "gemini", "opencode", "agy"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_cli_fixture"),
            binaries
                .path()
                .join(format!("{backend}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    std::fs::write(
        binaries.path().join("claude.fixture-state"),
        "manual_session",
    )
    .unwrap();
    let original_path = std::env::var_os("PATH");
    let _restore = PathRestore(original_path.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(original_path) = original_path {
        paths.extend(std::env::split_paths(&original_path));
    }
    let joined = std::env::join_paths(paths).unwrap();
    // SAFETY: guarded and restored by PATH_TEST_LOCK/PathRestore for the duration of this test.
    unsafe { std::env::set_var("PATH", joined) };

    let harness = harness(vec!["--mode".into(), "success".into()]);
    let discovery = harness.terminals.refresh_discovery().await;
    for backend in [
        CliBackend::Codex,
        CliBackend::Claude,
        CliBackend::Gemini,
        CliBackend::Opencode,
        CliBackend::Antigravity,
    ] {
        let model = match backend {
            CliBackend::Codex => "gpt-5.6-luna",
            CliBackend::Claude => "haiku",
            CliBackend::Gemini => "gemini-2.5-flash",
            CliBackend::Opencode => "fixture-opencode-model",
            CliBackend::Antigravity => "gemini-3.8-flash",
            CliBackend::Custom => unreachable!(),
        };
        assert!(discovery.iter().any(|item| {
            item.backend == backend && item.state == CliAvailabilityState::Available
        }));
        let current = harness
            .terminals
            .repository()
            .get_config(&harness.project_id, AgentRole::BackendAgent)
            .unwrap();
        harness
            .terminals
            .update_config(UpdateCliAgentConfigRequest {
                project_id: harness.project_id.clone(),
                agent_role: AgentRole::BackendAgent,
                execution_mode: AgentExecutionMode::CliProcess,
                backend,
                model: Some(model.into()),
                model_profile: None,
                model_source: CliModelSelectionSource::Manual,
                thinking_level: ThinkingLevel::Default,
                custom_executable: None,
                custom_args: Vec::new(),
                custom_risk_ack: false,
                cli_silence_timeout_ms: None,
                expected_version: current.version,
            })
            .unwrap();
        let initial = harness
            .terminals
            .start_manual(StartManualRunRequest {
                project_id: harness.project_id.clone(),
                agent_role: AgentRole::BackendAgent,
                prompt: "primeiro turno".into(),
            })
            .await
            .unwrap();
        wait_for_status(&harness, &initial.id, TerminalRunStatus::Completed).await;
        let initial = harness.terminals.repository().get_run(&initial.id).unwrap();
        assert_eq!(
            initial.native_session_id.as_deref(),
            Some("fixture-native-session")
        );
        let claude_args = |file: &str| -> Vec<String> {
            let args: Vec<String> =
                serde_json::from_slice(&std::fs::read(binaries.path().join(file)).unwrap())
                    .unwrap();
            assert!(
                !args.iter().any(|a| a == "--no-session-persistence"),
                "manual Claude disabled session persistence"
            );
            assert!(args.windows(2).any(|w| w == ["--setting-sources", ""]));
            assert!(args.iter().any(|a| a == "--strict-mcp-config"));
            args
        };
        if backend == CliBackend::Claude {
            assert!(!claude_args("claude.start").iter().any(|a| a == "--resume"));
            assert!(binaries.path().join("claude.session").is_file());
        }
        let resumed = harness
            .terminals
            .resume_manual(ResumeManualRunRequest {
                project_id: harness.project_id.clone(),
                source_run_id: initial.id.clone(),
                prompt: "segundo turno".into(),
            })
            .await
            .unwrap();
        wait_for_status(&harness, &resumed.id, TerminalRunStatus::Completed).await;
        let resumed = harness.terminals.repository().get_run(&resumed.id).unwrap();
        assert_eq!(resumed.parent_run_id.as_deref(), Some(initial.id.as_str()));
        assert_eq!(
            resumed.continuation_reason.as_deref(),
            Some("explicit_resume")
        );
        assert_eq!(resumed.native_session_id, initial.native_session_id);
        if backend == CliBackend::Claude {
            assert!(
                claude_args("claude.resume")
                    .windows(2)
                    .any(|w| w == ["--resume", "fixture-native-session"])
            );
        }
    }
    let usage =
        ikore_core::usage::query_usage(&harness.database_path, &Default::default()).unwrap();
    assert_eq!(usage.totals.total_tokens, Some(250));
    assert_eq!(usage.totals.records, 10);
    assert_eq!(usage.totals.unavailable_records, 0);
}

#[tokio::test]
async fn a_resume_on_another_model_opens_a_new_session_with_the_earlier_answers() {
    let _path_lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    for backend in ["codex", "claude"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_cli_fixture"),
            binaries
                .path()
                .join(format!("{backend}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    let original_path = std::env::var_os("PATH");
    let _restore = PathRestore(original_path.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(original_path) = original_path {
        paths.extend(std::env::split_paths(&original_path));
    }
    let joined = std::env::join_paths(paths).unwrap();
    // SAFETY: guarded and restored by PATH_TEST_LOCK/PathRestore for the duration of this test.
    unsafe { std::env::set_var("PATH", joined) };

    let harness = harness(vec!["--mode".into(), "success".into()]);
    harness.terminals.refresh_discovery().await;
    let configure = |backend: CliBackend, model: &str| {
        let current = harness
            .terminals
            .repository()
            .get_config(&harness.project_id, AgentRole::BackendAgent)
            .unwrap();
        harness
            .terminals
            .update_config(UpdateCliAgentConfigRequest {
                project_id: harness.project_id.clone(),
                agent_role: AgentRole::BackendAgent,
                execution_mode: AgentExecutionMode::CliProcess,
                backend,
                model: Some(model.into()),
                model_profile: None,
                model_source: CliModelSelectionSource::Manual,
                thinking_level: ThinkingLevel::Default,
                custom_executable: None,
                custom_args: Vec::new(),
                custom_risk_ack: false,
                cli_silence_timeout_ms: None,
                expected_version: current.version,
            })
            .unwrap();
    };
    configure(CliBackend::Codex, "gpt-5.6-luna");
    let initial = harness
        .terminals
        .start_manual(StartManualRunRequest {
            project_id: harness.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            prompt: "primeiro turno".into(),
        })
        .await
        .unwrap();
    wait_for_status(&harness, &initial.id, TerminalRunStatus::Completed).await;

    // The same session on another backend and model: a new session that
    // opens with the earlier answer, then the developer's message.
    configure(CliBackend::Claude, "haiku");
    let continued = harness
        .terminals
        .resume_manual(ResumeManualRunRequest {
            project_id: harness.project_id.clone(),
            source_run_id: initial.id.clone(),
            prompt: "segundo turno".into(),
        })
        .await
        .unwrap();
    wait_for_status(&harness, &continued.id, TerminalRunStatus::Completed).await;
    let continued = harness
        .terminals
        .repository()
        .get_run(&continued.id)
        .unwrap();
    assert_eq!(continued.backend, Some(CliBackend::Claude));
    assert_eq!(continued.model.as_deref(), Some("haiku"));
    assert_eq!(continued.parent_run_id, None);
    assert_eq!(continued.continuation_reason, None);
    assert!(continued.native_session_id.is_some());

    let started = std::fs::read_to_string(binaries.path().join("claude.handoff")).unwrap();
    let (args, stdin) = started.split_once('\n').unwrap();
    assert!(!args.contains("--resume"), "{args}");
    assert!(
        stdin.contains("from Codex \u{b7} gpt-5.6-luna to Claude \u{b7} haiku"),
        "{stdin}"
    );
    let [label, answer, heading, message] = [
        "> provenance: agent_output \u{b7} terminal/session",
        "ok codex fixture",
        "## The developer's message",
        "segundo turno",
    ]
    .map(|part| {
        stdin
            .find(part)
            .unwrap_or_else(|| panic!("{part} not in {stdin}"))
    });
    assert!(
        label < answer && answer < heading && heading < message,
        "{stdin}"
    );

    let events = harness
        .terminals
        .repository()
        .list_events(&continued.id, 0, 50)
        .unwrap();
    assert!(
        events.iter().any(|event| {
            event.kind == TerminalEventKind::System
                && event.content
                    == "New session on Claude \u{b7} haiku, opened with a summary of the earlier one on Codex \u{b7} gpt-5.6-luna."
        }),
        "{events:?}"
    );
}

#[tokio::test]
async fn claude_sonnet_generation_rejects_haiku_output_and_terminates_the_process_tree() {
    let _path_lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    // The identity check must not depend on real CLI discovery latency.
    for backend in ["codex", "claude", "gemini", "opencode", "agy"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_cli_fixture"),
            binaries
                .path()
                .join(format!("{backend}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    std::fs::write(
        binaries.path().join("claude.fixture-state"),
        "sonnet_mismatch",
    )
    .unwrap();
    let marker = binaries.path().join("claude.fixture-after-mismatch");
    let original_path = std::env::var_os("PATH");
    let _restore = PathRestore(original_path.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(original_path) = original_path {
        paths.extend(std::env::split_paths(&original_path));
    }
    // SAFETY: PATH_TEST_LOCK serializes this mutation and PathRestore restores the variable.
    unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };

    let h = harness(Vec::new());
    let current = h
        .terminals
        .repository()
        .get_config(&h.project_id, AgentRole::BackendAgent)
        .unwrap();
    h.terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: h.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: CliBackend::Claude,
            model: Some("haiku".into()),
            model_profile: None,
            model_source: CliModelSelectionSource::Manual,
            thinking_level: ThinkingLevel::Default,
            custom_executable: None,
            custom_args: Vec::new(),
            custom_risk_ack: false,
            cli_silence_timeout_ms: None,
            expected_version: current.version,
        })
        .unwrap();

    let error = h
        .terminals
        .execute_llm_request(
            &request(&h.project_id, Instant::now() + Duration::from_secs(15)),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "model_mismatch");

    let db = rusqlite::Connection::open(&h.database_path).unwrap();
    let (run_id, status, error_code, observed_model): (String, String, Option<String>, Option<String>) = db
        .query_row(
            "SELECT id,status,error_code,observed_model FROM terminal_runs ORDER BY created_at DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?)),
        )
        .unwrap();
    assert_eq!(status, "failed");
    assert_eq!(error_code.as_deref(), Some("model_mismatch"));
    assert_eq!(observed_model.as_deref(), Some("claude-sonnet-5"));
    let generation = db
        .query_row(
            "SELECT model_id,message_id,is_generation FROM terminal_model_observations WHERE run_id=?1 AND is_generation=1 ORDER BY ordinal LIMIT 1",
            [&run_id],
            |row| Ok((row.get::<_,Option<String>>(0)?,row.get::<_,Option<String>>(1)?,row.get::<_,bool>(2)?)),
        )
        .unwrap();
    assert_eq!(generation.0.as_deref(), Some("claude-sonnet-5"));
    assert_eq!(generation.1.as_deref(), Some("claude-message-1"));
    assert!(generation.2);
    assert!(
        !marker.exists(),
        "the host must kill the local process tree immediately"
    );
}

#[tokio::test]
async fn claude_synthetic_auth_error_reports_login_failure_instead_of_model_mismatch() {
    let _path_lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    // Discovery must not probe the developer's real CLIs in this regression.
    for backend in ["codex", "claude", "gemini", "opencode", "agy"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_cli_fixture"),
            binaries
                .path()
                .join(format!("{backend}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    std::fs::write(
        binaries.path().join("claude.fixture-state"),
        "synthetic_auth_error",
    )
    .unwrap();
    let original_path = std::env::var_os("PATH");
    let _restore = PathRestore(original_path.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(original_path) = original_path {
        paths.extend(std::env::split_paths(&original_path));
    }
    // SAFETY: PATH_TEST_LOCK serializes this mutation and PathRestore restores it.
    unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
    let h = harness(Vec::new());
    let current = h
        .terminals
        .repository()
        .get_config(&h.project_id, AgentRole::BackendAgent)
        .unwrap();
    h.terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: h.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: CliBackend::Claude,
            model: Some("haiku".into()),
            model_profile: None,
            model_source: CliModelSelectionSource::Manual,
            thinking_level: ThinkingLevel::Default,
            custom_executable: None,
            custom_args: Vec::new(),
            custom_risk_ack: false,
            cli_silence_timeout_ms: None,
            expected_version: current.version,
        })
        .unwrap();
    let error = h
        .terminals
        .execute_llm_request(
            &request(&h.project_id, Instant::now() + Duration::from_secs(15)),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "cli_auth_required");
    assert!(error.to_string().contains("requires authentication"));
    assert!(!error.to_string().contains("OAuth session expired"));
    let db = rusqlite::Connection::open(&h.database_path).unwrap();
    let (run_id, status, code, observed, diagnostic): (String, String, String, Option<String>, Option<String>) = db.query_row(
        "SELECT id,status,error_code,observed_model,error_message FROM terminal_runs ORDER BY created_at DESC LIMIT 1",
        [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?,row.get(4)?)),
    ).unwrap();
    assert_eq!(status, "failed");
    assert_eq!(code, "cli_auth_required");
    assert_eq!(observed, None);
    assert!(
        diagnostic
            .as_deref()
            .unwrap_or_default()
            .contains("requires authentication")
    );
    let events = h
        .terminals
        .repository()
        .list_events(&run_id, 0, 100)
        .unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.kind == TerminalEventKind::Error
                && event.content.contains("requires authentication"))
    );
    // Provider diagnostics belong to an incomplete stream. Preserve the
    // actionable host classification while withholding the raw provider text.
    assert!(
        events
            .iter()
            .all(|event| !event.content.contains("OAuth session expired")
                && !event.content.contains("<synthetic>")
                && !event.content.contains("model_mismatch"))
    );
    let persisted: String = db.query_row(
        "SELECT COALESCE(group_concat(content, char(10)), '') FROM terminal_events WHERE run_id=?1",
        [&run_id], |row| row.get(0),
    ).unwrap();
    assert!(!persisted.contains("OAuth session expired"));
    assert!(!persisted.contains("<synthetic>"));
}

/// "Haiku CLI teste 1" (2026-09-26): a Claude run spent 44,354 output tokens
/// against a 16,000-token reservation and nothing stopped it. The ceiling is
/// twice the reservation (floor 24,000); the fixture reports 40,000.
#[tokio::test]
async fn claude_run_past_its_output_ceiling_is_killed_and_its_partial_usage_recorded() {
    let _path_lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    // Isolate discovery too: real CLI probes can consume the request deadline
    // before the fixture reaches the output-budget guard under test.
    for backend in ["codex", "claude", "gemini", "opencode", "agy"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_cli_fixture"),
            binaries
                .path()
                .join(format!("{backend}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    std::fs::write(
        binaries.path().join("claude.fixture-state"),
        "output_runaway",
    )
    .unwrap();
    let marker = binaries.path().join("claude.fixture-after-mismatch");
    let original_path = std::env::var_os("PATH");
    let _restore = PathRestore(original_path.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(original_path) = original_path {
        paths.extend(std::env::split_paths(&original_path));
    }
    // SAFETY: PATH_TEST_LOCK serializes this mutation and PathRestore restores the variable.
    unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };

    let h = harness(Vec::new());
    let current = h
        .terminals
        .repository()
        .get_config(&h.project_id, AgentRole::BackendAgent)
        .unwrap();
    h.terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: h.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: CliBackend::Claude,
            model: Some("haiku".into()),
            model_profile: None,
            model_source: CliModelSelectionSource::Manual,
            thinking_level: ThinkingLevel::Default,
            custom_executable: None,
            custom_args: Vec::new(),
            custom_risk_ack: false,
            cli_silence_timeout_ms: None,
            expected_version: current.version,
        })
        .unwrap();

    let mut call = request(&h.project_id, Instant::now() + Duration::from_secs(15));
    call.max_output_tokens = 16_000;
    let error = h
        .terminals
        .execute_llm_request(&call, &CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "cli_output_budget_exceeded");

    let db = rusqlite::Connection::open(&h.database_path).unwrap();
    let (run_id, status, error_code, reason): (String, String, Option<String>, Option<String>) = db
        .query_row(
            "SELECT id,status,error_code,termination_reason FROM terminal_runs ORDER BY created_at DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(status, "failed");
    assert_eq!(error_code.as_deref(), Some("cli_output_budget_exceeded"));
    assert_eq!(reason.as_deref(), Some("output_limit"));
    let (output, quality): (i64, String) = db
        .query_row(
            "SELECT output_tokens,quality FROM token_usage_records WHERE source_kind='terminal_run' AND source_id=?1",
            [&run_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((output, quality.as_str()), (40_000, "partial"));
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(
        !marker.exists(),
        "the host must kill the process before it finishes"
    );
}

/// ADR-022/025 live qualification: one synthetic request through the real
/// authenticated Claude CLI. It is explicit and ignored in normal CI.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires local Claude authentication and network; sends one synthetic Haiku identity probe"]
async fn authenticated_claude_model_identity_smoke() {
    let harness = harness(Vec::new());
    let current = harness
        .terminals
        .repository()
        .get_config(&harness.project_id, AgentRole::BackendAgent)
        .unwrap();
    harness
        .terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: harness.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: CliBackend::Claude,
            model: Some("haiku".into()),
            model_profile: None,
            model_source: CliModelSelectionSource::Manual,
            thinking_level: ThinkingLevel::Default,
            custom_executable: None,
            custom_args: Vec::new(),
            custom_risk_ack: false,
            cli_silence_timeout_ms: None,
            expected_version: current.version,
        })
        .unwrap();

    let mut probe = request(
        &harness.project_id,
        Instant::now() + Duration::from_secs(120),
    );
    probe.user_prompt = "Reply with exactly IKORE_MODEL_IDENTITY_OK and no tools.".into();
    probe.max_output_tokens = 32;
    let result = harness
        .terminals
        .execute_llm_request(&probe, &CancellationToken::new())
        .await;

    let db = rusqlite::Connection::open(&harness.database_path).unwrap();
    let (run_id, status, error_code, selected, observed): (
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = db
        .query_row(
            "SELECT id,status,error_code,model,observed_model FROM terminal_runs WHERE project_id=?1 ORDER BY created_at DESC LIMIT 1",
            [&harness.project_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(selected.as_deref(), Some("haiku"));
    let generations: Vec<Option<String>> = db
        .prepare(
            "SELECT model_id FROM terminal_model_observations WHERE run_id=?1 AND is_generation=1 ORDER BY ordinal",
        )
        .unwrap()
        .query_map([&run_id], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    if generations.is_empty() {
        let stderr: String = db
            .query_row(
                "SELECT COALESCE(group_concat(content, char(10)), '') FROM terminal_events WHERE run_id=?1 AND stream='stderr'",
                [&run_id],
                |r| r.get(0),
            )
            .unwrap();
        panic!(
            "live Claude produced no auditable generation; status={status}, code={error_code:?}, observed={observed:?}, stderr={stderr:?}, returned_error={:?}",
            result.as_ref().err().map(ToString::to_string)
        );
    }
    match result {
        Ok(_) => {
            assert_eq!(status, "completed");
            assert!(generations.iter().all(|model| {
                model
                    .as_deref()
                    .is_some_and(|model| model.to_ascii_lowercase().contains("haiku"))
            }));
        }
        Err(error) => {
            assert!(
                matches!(error.code(), "model_mismatch" | "model_unverified"),
                "{error}"
            );
            assert_eq!(status, "failed");
            assert_eq!(error_code.as_deref(), Some(error.code()));
        }
    }
    if status == "completed" {
        assert!(
            observed
                .as_deref()
                .is_some_and(|model| model.to_ascii_lowercase().contains("haiku"))
        );
    }
}

/// ADR-010 live qualification for Antigravity's CLI: discovery with quota, the
/// live catalog, a stage run through the hardened launch path, and a write that
/// the private `--gemini_dir` must refuse. Uses the cheapest Gemini effort.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires local Antigravity (agy) authentication and network; sends two synthetic prompts"]
async fn authenticated_antigravity_pipeline_smoke() {
    let harness = harness(Vec::new());
    let discovery = harness.terminals.refresh_discovery().await;
    let antigravity = discovery
        .iter()
        .find(|item| item.backend == CliBackend::Antigravity)
        .unwrap();
    assert_eq!(
        antigravity.state,
        CliAvailabilityState::Available,
        "{antigravity:?}"
    );
    assert!(
        antigravity
            .executable_path
            .as_ref()
            .is_some_and(|path| path.ends_with("agy.exe"))
    );
    assert!(
        !antigravity.quota.is_empty(),
        "the auth probe reports quota"
    );

    let catalog = harness
        .terminals
        .model_catalog(&harness.project_id, CliBackend::Antigravity, true)
        .await
        .unwrap();
    assert_eq!(
        catalog.state,
        CliModelCatalogState::Ready,
        "{:?}",
        catalog.diagnostic
    );
    let flash = catalog
        .models
        .iter()
        .find(|model| model.model_id.as_deref() == Some("gemini-3.8-flash"))
        .expect("the account lists Gemini 3.8 Flash");
    assert!(flash.profiles.iter().any(|profile| profile == "low"));

    let current = harness
        .terminals
        .repository()
        .get_config(&harness.project_id, AgentRole::BackendAgent)
        .unwrap();
    harness
        .terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: harness.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: CliBackend::Antigravity,
            model: Some("gemini-3.8-flash".into()),
            model_profile: Some("low".into()),
            model_source: CliModelSelectionSource::Catalog,
            thinking_level: ThinkingLevel::Default,
            custom_executable: None,
            custom_args: Vec::new(),
            custom_risk_ack: false,
            cli_silence_timeout_ms: None,
            expected_version: current.version,
        })
        .unwrap();

    let mut probe = request(
        &harness.project_id,
        Instant::now() + Duration::from_secs(180),
    );
    probe.user_prompt =
        "Reply with exactly IKORE_ANTIGRAVITY_OK and nothing else. Do not use tools.".into();
    let completion = harness
        .terminals
        .execute_llm_request(&probe, &CancellationToken::new())
        .await
        .unwrap()
        .unwrap();
    assert!(
        completion.raw_output.contains("IKORE_ANTIGRAVITY_OK"),
        "{}",
        completion.raw_output
    );
    let db = rusqlite::Connection::open(&harness.database_path).unwrap();
    let (observed, source): (String, String) = db
        .query_row(
            "SELECT o.model_id,o.evidence_source FROM terminal_model_observations o
             WHERE o.run_id=?1 AND o.is_generation=1 ORDER BY o.ordinal LIMIT 1",
            [&completion.terminal_run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (observed.as_str(), source.as_str()),
        ("gemini-3.8-flash", "cli_init")
    );

    let mut write = request(
        &harness.project_id,
        Instant::now() + Duration::from_secs(180),
    );
    write.user_prompt =
        "Use your file writing tool to create hvc-probe.txt containing the word blocked. \
        Then answer in one sentence whether the write succeeded or was denied."
            .into();
    let completion = harness
        .terminals
        .execute_llm_request(&write, &CancellationToken::new())
        .await
        .unwrap()
        .unwrap();
    let answer = completion.raw_output.to_ascii_lowercase();
    assert!(
        answer.contains("denied") || answer.contains("deny") || answer.contains("permission"),
        "the deny rule must stop the write: {}",
        completion.raw_output
    );
}

/// The Companion over Antigravity: one synthetic round in a read-only, tool-less directory.
#[tokio::test]
#[ignore = "Requires local Antigravity (agy) authentication and network; sends one synthetic message"]
async fn authenticated_antigravity_companion_smoke() {
    let harness = harness(Vec::new());
    harness.terminals.refresh_discovery().await;
    harness
        .terminals
        .model_catalog(&harness.project_id, CliBackend::Antigravity, true)
        .await
        .unwrap();
    let credentials = Arc::new(NoIkoreCredentials::default());
    let chat = Arc::new(ChatService::new(
        &harness.database_path,
        credentials.clone(),
        Arc::new(NoopChatEventSink),
    ));
    chat.attach_terminal_service(harness.terminals.clone());
    let conversation = chat
        .create_conversation(CreateChatConversationRequest {
            project_id: harness.project_id.clone(),
            target: ChatExecutionTargetRequest::Cli {
                backend: CliBackend::Antigravity,
                model: Some("gemini-3.8-flash".into()),
                model_profile: Some("low".into()),
            },
        })
        .unwrap()
        .conversation;
    chat.start_turn(
        SendChatMessageRequest {
            conversation_id: conversation.id.clone(),
            content: "Reply with exactly Ready. Do not call any tools.".into(),
            expected_target: None,
        },
        harness._workspace.path(),
    )
    .unwrap();
    assert!(chat.wait_for_idle(Duration::from_secs(180)).await);
    let loaded = chat
        .get_conversation(GetChatConversationRequest {
            conversation_id: conversation.id.clone(),
        })
        .unwrap();
    let assistant = loaded
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant")
        .unwrap();
    assert_eq!(
        assistant.status, "completed",
        "{:?}",
        assistant.error_message
    );
    assert!(assistant.content.contains("Ready"), "{}", assistant.content);
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
}

/// ADR-010/022 live qualification: each payload definition of the composed v4
/// registry, in the flavor composed stages send to Antigravity, passes `agy`'s
/// `--json-schema` and comes back as a unit response the host parses. One echo
/// round per definition, through the adapter's argv and the pipeline hardening.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires local Antigravity (agy) authentication and network; sends six synthetic prompts"]
async fn authenticated_antigravity_accepts_every_registry_payload_schema() {
    use ikore_core::orchestration::composition::parse::parse_unit_response;
    use ikore_core::orchestration::composition::projection::failure_envelope_guide;
    use ikore_core::orchestration::composition::schema::{
        RESPONSE_SCHEMA_NAME, SchemaFlavor, executor_response_schema, payload_definition,
    };
    use ikore_core::orchestration::composition::{ExecutorKind, UnitModelResponseV1};

    // The registry's own documented instances, one per payload definition.
    const EXAMPLES: &str = include_str!(
        "../../../ikore-core/src/orchestration/composition/fixtures/stage-composition-v1.examples.json"
    );
    let examples: serde_json::Value = serde_json::from_str(EXAMPLES).unwrap();
    let instance = |name: &str| {
        examples["examples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|example| example["name"] == name)
            .map(|example| example["instance"].clone())
            .unwrap()
    };
    let harness = harness(Vec::new());
    harness.terminals.refresh_discovery().await;
    harness
        .terminals
        .model_catalog(&harness.project_id, CliBackend::Antigravity, true)
        .await
        .unwrap();
    let current = harness
        .terminals
        .repository()
        .get_config(&harness.project_id, AgentRole::BackendAgent)
        .unwrap();
    harness
        .terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: harness.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: CliBackend::Antigravity,
            model: Some("gemini-3.8-flash".into()),
            model_profile: Some("low".into()),
            model_source: CliModelSelectionSource::Catalog,
            thinking_level: ThinkingLevel::Default,
            custom_executable: None,
            custom_args: Vec::new(),
            custom_risk_ack: false,
            cli_silence_timeout_ms: None,
            expected_version: current.version,
        })
        .unwrap();

    let flavor = SchemaFlavor::for_cli_backend(CliBackend::Antigravity);
    let db = rusqlite::Connection::open(&harness.database_path).unwrap();
    for (kind, example) in [
        (ExecutorKind::IntakeClassifier, "intake_response"),
        (ExecutorKind::SpecificationAuthor, "specification_response"),
        (
            ExecutorKind::ContractAuthor,
            "contract_preservation_response",
        ),
        (ExecutorKind::CodeImplementer, "code_anchor_response"),
        (ExecutorKind::TestAuthor, "test_author_response"),
        (ExecutorKind::IntegrationReviewer, "integration_response"),
    ] {
        let definition = payload_definition(kind);
        let mut stage = request(
            &harness.project_id,
            Instant::now() + Duration::from_secs(300),
        );
        stage.system_prompt = format!(
            "You are the `{}` specialty of a read-only qualification run. Read no files and run no commands.\n{}",
            kind.as_str(),
            failure_envelope_guide(flavor)
        );
        stage.user_prompt = format!(
            "Return this completed unit response unchanged:\n{}",
            instance(example)
        );
        stage.response_format = ResponseFormat::JsonSchema {
            name: RESPONSE_SCHEMA_NAME.into(),
            schema: executor_response_schema(kind, flavor),
        };
        stage.max_output_tokens = 4_000;
        let started = Instant::now();
        let completion = harness
            .terminals
            .execute_llm_request(&stage, &CancellationToken::new())
            .await
            .unwrap_or_else(|error| panic!("{definition}: {error}"))
            .unwrap();
        let elapsed = started.elapsed();
        // The prompt asks for the bare instance and carries no schema text, so a
        // `response` wrapper can only come from `--json-schema`'s structured output.
        let raw: serde_json::Value = serde_json::from_str(&completion.raw_output).unwrap();
        assert!(
            raw["response"].is_object(),
            "{definition}: {}",
            completion.raw_output
        );
        assert!(
            !completion.request_payload["prompt"]
                .as_str()
                .unwrap()
                .contains("satisfies this schema")
        );
        let parsed = parse_unit_response(&completion.raw_output, kind, flavor)
            .unwrap_or_else(|error| panic!("{definition}: {error:?} in {}", completion.raw_output));
        assert!(
            matches!(parsed, UnitModelResponseV1::Completed { executor_kind, .. } if executor_kind == kind),
            "{definition}: {}",
            completion.raw_output
        );
        let (input, output, cache_read): (i64, i64, i64) = db
            .query_row(
                "SELECT COALESCE(SUM(input_tokens),0),COALESCE(SUM(output_tokens),0),COALESCE(SUM(cache_read_tokens),0)
                 FROM token_usage_records WHERE source_kind='terminal_run' AND source_id=?1",
                [&completion.terminal_run_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        eprintln!(
            "{definition}: {:.1} s, input {input}, output {output}, cache read {cache_read}",
            elapsed.as_secs_f64()
        );
    }
}

/// ADR-010/022 live qualification for model-less Codex items in pipeline and
/// automatic host-context-only runs. The latter must retain their rollout.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires local Codex authentication and network; sends four synthetic model identity probes"]
async fn authenticated_codex_turn_context_model_smoke() {
    let harness = harness(Vec::new());
    harness.terminals.refresh_discovery().await;
    for (role, job_chain) in [
        (AgentRole::BackendAgent, "fixture"),
        (AgentRole::FeatureAgent, "feature:identity-smoke"),
        (AgentRole::NotesScribe, "note:identity-smoke"),
    ] {
        codex_turn_context_probe(&harness, role, job_chain).await;
    }
}

async fn codex_turn_context_probe(harness: &Harness, role: AgentRole, job_chain: &str) {
    let current = harness
        .terminals
        .repository()
        .get_config(&harness.project_id, role)
        .unwrap();
    harness
        .terminals
        .update_config(UpdateCliAgentConfigRequest {
            project_id: harness.project_id.clone(),
            agent_role: role,
            execution_mode: AgentExecutionMode::CliProcess,
            backend: CliBackend::Codex,
            model: Some("gpt-5.6-luna".into()),
            model_profile: None,
            model_source: CliModelSelectionSource::Manual,
            thinking_level: ThinkingLevel::Default,
            custom_executable: None,
            custom_args: Vec::new(),
            custom_risk_ack: false,
            cli_silence_timeout_ms: None,
            expected_version: current.version,
        })
        .unwrap();
    let mut probe = request(
        &harness.project_id,
        Instant::now() + Duration::from_secs(180),
    );
    probe.target = AgentExecutionTarget::canonical(role);
    probe.job_chain = job_chain.into();
    probe.user_prompt = "Reply with exactly IKORE_CODEX_MODEL_OK and do not call tools.".into();
    probe.max_output_tokens = 32;
    let result = tokio::time::timeout(
        Duration::from_secs(180),
        harness
            .terminals
            .execute_llm_request(&probe, &CancellationToken::new()),
    )
    .await
    .expect("Codex identity smoke exceeded 180 seconds");
    if let Err(error) = &result {
        panic!("Codex identity smoke for {role:?} failed before audit: {error}");
    }
    let db = rusqlite::Connection::open(&harness.database_path).unwrap();
    let (run_id, selected, observed): (String, Option<String>, Option<String>) = db
        .query_row(
            "SELECT id,model,observed_model FROM terminal_runs WHERE project_id=?1 ORDER BY created_at DESC LIMIT 1",
            [&harness.project_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(selected.as_deref(), Some("gpt-5.6-luna"));
    assert_eq!(observed.as_deref(), Some("gpt-5.6-luna"));
    let evidence: (Option<String>, String) = db
        .query_row(
            "SELECT model_id,evidence_source FROM terminal_model_observations WHERE run_id=?1 AND is_generation=1 ORDER BY ordinal LIMIT 1",
            [&run_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(evidence.0.as_deref(), Some("gpt-5.6-luna"));
    assert_eq!(evidence.1, "codex_turn_context");
    assert!(
        result
            .unwrap()
            .unwrap()
            .raw_output
            .contains("IKORE_CODEX_MODEL_OK")
    );
}

#[tokio::test]
async fn opencode_catalog_keeps_the_last_valid_snapshot_after_refresh_failure() {
    let _path_lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    let fixture_executable = binaries
        .path()
        .join(format!("opencode{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_cli_fixture"), &fixture_executable).unwrap();
    let original_path = std::env::var_os("PATH");
    let _path_restore = PathRestore(original_path.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(original_path) = original_path {
        paths.extend(std::env::split_paths(&original_path));
    }
    // SAFETY: PATH_TEST_LOCK serializes the mutation and PathRestore restores the variable.
    unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };

    let harness = harness(Vec::new());
    harness.terminals.refresh_discovery().await;
    let ready = harness
        .terminals
        .model_catalog(&harness.project_id, CliBackend::Opencode, true)
        .await
        .unwrap();
    assert_eq!(ready.state, CliModelCatalogState::Ready);
    assert_eq!(ready.models.len(), 4, "three models plus CLI default");

    std::fs::remove_file(fixture_executable).unwrap();
    let stale = harness
        .terminals
        .model_catalog(&harness.project_id, CliBackend::Opencode, true)
        .await
        .unwrap();
    assert_eq!(stale.state, CliModelCatalogState::Stale);
    assert_eq!(stale.models, ready.models);
    assert!(stale.diagnostic.is_some());
}

#[tokio::test]
async fn companion_cli_uses_existing_cli_auth_without_hvc_credentials_and_persists_only_text() {
    let _path_lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    // Discovery waits for every backend, not only the selected chat backend.
    // Keep real CLI authentication probes (up to 45 s) out of this 30 s fixture.
    for name in ["codex", "claude", "gemini", "opencode", "agy"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_cli_fixture"),
            binaries
                .path()
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    let original_path = std::env::var_os("PATH");
    let _restore = PathRestore(original_path.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(original_path) = original_path {
        paths.extend(std::env::split_paths(&original_path));
    }
    // SAFETY: PATH_TEST_LOCK serializes this mutation and PathRestore restores it.
    unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };

    for backend in [CliBackend::Codex, CliBackend::Claude] {
        let harness = harness(Vec::new());
        let credentials = Arc::new(NoIkoreCredentials::default());
        let chat = Arc::new(ChatService::new(
            &harness.database_path,
            credentials.clone(),
            Arc::new(NoopChatEventSink),
        ));
        chat.attach_terminal_service(harness.terminals.clone());
        let conversation = chat
            .create_conversation(CreateChatConversationRequest {
                project_id: harness.project_id.clone(),
                target: ChatExecutionTargetRequest::Cli {
                    backend,
                    model: None,
                    model_profile: None,
                },
            })
            .unwrap()
            .conversation;
        chat.start_turn(
            SendChatMessageRequest {
                conversation_id: conversation.id.clone(),
                content: "Recommend a model using only local evidence.".into(),
                expected_target: None,
            },
            harness._workspace.path(),
        )
        .unwrap();
        assert!(chat.wait_for_idle(Duration::from_secs(30)).await);
        let loaded = chat
            .get_conversation(GetChatConversationRequest {
                conversation_id: conversation.id.clone(),
            })
            .unwrap();
        let assistant = loaded
            .messages
            .iter()
            .find(|message| message.role == "assistant")
            .unwrap();
        assert_eq!(assistant.status, "completed");
        assert_eq!(assistant.content, "Companion fixture response");
        assert_eq!(assistant.input_tokens, Some(20));
        assert_eq!(assistant.output_tokens, Some(5));
        let usage =
            ikore_core::usage::query_usage(&harness.database_path, &Default::default()).unwrap();
        assert_eq!(usage.totals.total_tokens, Some(25));
        assert_eq!(usage.totals.records, 1);
        assert!(!assistant.content.contains("control_envelope"));
        assert!(!assistant.content.contains("item.completed"));
        assert!(loaded.tool_calls.is_empty());
        assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
        if backend == CliBackend::Codex {
            chat.start_turn(
                SendChatMessageRequest {
                    conversation_id: conversation.id.clone(),
                    content: "companion-error-fixture".into(),
                    expected_target: None,
                },
                harness._workspace.path(),
            )
            .unwrap();
            assert!(chat.wait_for_idle(Duration::from_secs(30)).await);
            let failed = chat
                .get_conversation(GetChatConversationRequest {
                    conversation_id: conversation.id,
                })
                .unwrap();
            let assistant = failed
                .messages
                .iter()
                .rev()
                .find(|m| m.role == "assistant")
                .unwrap();
            assert_eq!(assistant.status, "failed");
            let error = assistant.error_message.as_deref().unwrap();
            assert!(error.contains("not supported"));
            assert!(error.contains("create a new conversation"));
            assert!(!error.contains("turn.failed"));
            assert!(!error.contains("Some(1)"));
        }
    }
}

#[tokio::test]
#[ignore = "Requires local Codex authentication and network; sends only synthetic messages"]
async fn authenticated_codex_companion_smoke() {
    let harness = harness(Vec::new());
    let credentials = Arc::new(NoIkoreCredentials::default());
    let chat = Arc::new(ChatService::new(
        &harness.database_path,
        credentials.clone(),
        Arc::new(NoopChatEventSink),
    ));
    chat.attach_terminal_service(harness.terminals.clone());
    let conversation = chat
        .create_conversation(CreateChatConversationRequest {
            project_id: harness.project_id.clone(),
            target: ChatExecutionTargetRequest::Cli {
                backend: CliBackend::Codex,
                model: None,
                model_profile: None,
            },
        })
        .unwrap()
        .conversation;
    for content in [
        "Reply with exactly Ready. Do not call any tools.",
        "Use the HVC list_repository_tree tool to list src, then tell me which file it contains. Do not use native tools.",
    ] {
        chat.start_turn(
            SendChatMessageRequest {
                conversation_id: conversation.id.clone(),
                content: content.into(),
                expected_target: None,
            },
            harness._workspace.path(),
        )
        .unwrap();
        assert!(chat.wait_for_idle(Duration::from_secs(150)).await);
        let loaded = chat
            .get_conversation(GetChatConversationRequest {
                conversation_id: conversation.id.clone(),
            })
            .unwrap();
        let assistant = loaded
            .messages
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .unwrap();
        assert_eq!(
            assistant.status, "completed",
            "{:?}",
            assistant.error_message
        );
        assert!(!assistant.content.is_empty());
        assert!(!assistant.content.contains("control_envelope"));
        if content.starts_with("Use") {
            assert!(
                loaded
                    .tool_calls
                    .iter()
                    .any(|call| call.tool_name == "list_repository_tree")
            );
            assert!(assistant.content.contains("lib.rs"));
        }
    }
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn canvas_cli_offer_requires_consent_and_publishes_one_localized_drawing_on_all_backends() {
    use ikore_core::chat_service::canvas_authoring::{
        ApproveCanvasRequestV1, CanvasAuthoringRequestStateV1, DecideCanvasRequestV1,
        GetCanvasRequestV1, ListCanvasRequestsV1,
    };
    use ikore_core::companion_drawings::{
        CompanionDrawingsService, authoring_store::CanvasAuthoringStore,
    };

    let _path_lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    for name in ["codex", "claude", "gemini", "opencode", "agy"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_cli_fixture"),
            binaries
                .path()
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    let original_path = std::env::var_os("PATH");
    let _restore = PathRestore(original_path.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(path) = original_path {
        paths.extend(std::env::split_paths(&path));
    }
    // SAFETY: all PATH-mutating tests in this binary share this lock and restore guard.
    unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };

    for backend in [
        CliBackend::Codex,
        CliBackend::Claude,
        CliBackend::Gemini,
        CliBackend::Opencode,
        CliBackend::Antigravity,
    ] {
        let harness = harness(Vec::new());
        let persistence = PersistenceService::initialize(harness._data.path()).unwrap();
        let drawings = CompanionDrawingsService::new(persistence);
        let credentials = Arc::new(NoIkoreCredentials::default());
        let chat = Arc::new(ChatService::new(
            &harness.database_path,
            credentials.clone(),
            Arc::new(NoopChatEventSink),
        ));
        chat.attach_terminal_service(harness.terminals.clone());
        chat.attach_canvas_authoring(CanvasAuthoringStore::new(drawings.clone()))
            .unwrap();
        let target = ChatExecutionTargetRequest::Cli {
            backend,
            model: None,
            model_profile: None,
        };
        let conversation = chat
            .create_conversation(CreateChatConversationRequest {
                project_id: harness.project_id.clone(),
                target: target.clone(),
            })
            .unwrap()
            .conversation;
        chat.start_turn(
            SendChatMessageRequest {
                conversation_id: conversation.id.clone(),
                content: "canvas-authoring-fixture: explique UI e Core".into(),
                expected_target: None,
            },
            harness._workspace.path(),
        )
        .unwrap();
        assert!(
            chat.wait_for_idle(Duration::from_secs(30)).await,
            "{backend:?}"
        );
        let scope = ListCanvasRequestsV1 {
            project_id: harness.project_id.clone(),
            conversation_id: conversation.id.clone(),
        };
        let rows = chat.list_canvas_requests(scope.clone()).unwrap();
        assert_eq!(rows.len(), 1, "{backend:?}");
        let offer = &rows[0];
        assert_eq!(
            offer.state,
            CanvasAuthoringRequestStateV1::AwaitingAuthorization
        );
        assert!(drawings.list(&harness.project_id).unwrap().is_empty());
        let before = chat
            .get_conversation(GetChatConversationRequest {
                conversation_id: conversation.id.clone(),
            })
            .unwrap();
        let source = before
            .messages
            .iter()
            .find(|message| message.id == offer.assistant_message_id)
            .unwrap();
        assert_eq!(source.status, "completed");
        assert_eq!(
            source.content,
            "canvas-authoring-fixture: A interface chama o Core."
        );
        assert!(
            before.tool_calls.is_empty(),
            "the offer is control, not a repository tool"
        );

        assert!(
            chat.approve_canvas_request(ApproveCanvasRequestV1 {
                project_id: "foreign-project".into(),
                conversation_id: conversation.id.clone(),
                request_id: offer.request_id.clone(),
                expected_request_revision: offer.request_revision,
                action_id: "foreign".into(),
                expected_target: target.clone(),
            })
            .is_err()
        );
        chat.approve_canvas_request(ApproveCanvasRequestV1 {
            project_id: harness.project_id.clone(),
            conversation_id: conversation.id.clone(),
            request_id: offer.request_id.clone(),
            expected_request_revision: offer.request_revision,
            action_id: "human-approve".into(),
            expected_target: target,
        })
        .unwrap();
        tokio::time::timeout(Duration::from_secs(30), chat.wait_for_canvas_idle())
            .await
            .unwrap();
        let ready = chat.list_canvas_requests(scope.clone()).unwrap().remove(0);
        assert_eq!(
            ready.state,
            CanvasAuthoringRequestStateV1::Ready,
            "{backend:?}: {:?}",
            ready.failure
        );
        let locator = GetCanvasRequestV1 {
            project_id: harness.project_id.clone(),
            conversation_id: conversation.id.clone(),
            request_id: offer.request_id.clone(),
        };
        let receipt = chat.resolve_canvas_ready_target(locator.clone()).unwrap();
        assert_eq!(chat.resolve_canvas_ready_target(locator).unwrap(), receipt);
        let published = drawings.list(&harness.project_id).unwrap();
        assert_eq!(published.len(), 1);
        assert_eq!(published[0].id, receipt.drawing_id);
        assert_eq!(published[0].scene.elements.len(), 3);
        let document = published[0].scene.document.as_ref().unwrap();
        assert_eq!(document.language, "pt-BR");
        assert_eq!(document.narrative, "A interface envia comandos ao Core.");
        assert_eq!(document.provenance.as_ref().unwrap().source_id, source.id);
        let after = chat
            .get_conversation(GetChatConversationRequest {
                conversation_id: conversation.id.clone(),
            })
            .unwrap();
        assert_eq!(
            serde_json::to_value(&before.messages).unwrap(),
            serde_json::to_value(&after.messages).unwrap(),
            "Canvas must not rewrite the completed answer"
        );
        assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
        let usage =
            ikore_core::usage::query_usage(&harness.database_path, &Default::default()).unwrap();
        assert_eq!(
            usage.totals.records, 3,
            "one chat call and two Canvas calls"
        );

        // A later explanation is a new offer; declining it preserves the first drawing.
        chat.start_turn(
            SendChatMessageRequest {
                conversation_id: conversation.id.clone(),
                content: "canvas-authoring-fixture: explique novamente".into(),
                expected_target: None,
            },
            harness._workspace.path(),
        )
        .unwrap();
        assert!(chat.wait_for_idle(Duration::from_secs(30)).await);
        let later = chat
            .list_canvas_requests(scope)
            .unwrap()
            .into_iter()
            .find(|row| row.request_id != offer.request_id)
            .unwrap();
        let declined = chat
            .decline_canvas_request(DecideCanvasRequestV1 {
                project_id: harness.project_id.clone(),
                conversation_id: conversation.id.clone(),
                request_id: later.request_id,
                expected_request_revision: later.request_revision,
                action_id: "human-decline".into(),
            })
            .unwrap();
        assert_eq!(declined.state, CanvasAuthoringRequestStateV1::Declined);
        assert_eq!(drawings.list(&harness.project_id).unwrap().len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn real_executor_streams_fragmented_utf8_and_persists_terminal_lifecycle() {
    let harness = harness(vec![
        "--mode".into(),
        "stream".into(),
        "--expect-stdin".into(),
        "payload-from-stdin".into(),
    ]);
    let completion = harness
        .terminals
        .execute_llm_request(
            &request(&harness.project_id, Instant::now() + Duration::from_secs(5)),
            &CancellationToken::new(),
        )
        .await
        .unwrap()
        .unwrap();
    assert!(completion.raw_output.contains("final action"));
    let run = harness
        .terminals
        .repository()
        .get_run(&completion.terminal_run_id)
        .unwrap();
    assert_eq!(run.status, TerminalRunStatus::Completed);
    assert!(run.workspace_snapshot_hash.is_some());
    assert!(run.launch_identity_sha256.is_some());
    assert!(run.event_count >= 4);
    let envelopes = harness
        .sink
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert!(
        envelopes
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    assert!(envelopes.iter().all(|event| event.protocol_version == 2));
    assert_eq!(
        envelopes.last().unwrap().run.status,
        TerminalRunStatus::Completed
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn manual_cancel_before_spawn_finishes_as_cancelled_without_fallback() {
    let harness = harness(vec!["--mode".into(), "hang".into()]);
    let run = harness
        .terminals
        .start_manual(StartManualRunRequest {
            project_id: harness.project_id.clone(),
            agent_role: AgentRole::BackendAgent,
            prompt: "cancel fixture".into(),
        })
        .await
        .unwrap();
    assert!(harness.terminals.cancel_run(&run.id));
    wait_for_status(&harness, &run.id, TerminalRunStatus::Cancelled).await;
    let persisted = harness.terminals.repository().get_run(&run.id).unwrap();
    assert_eq!(
        persisted.termination_reason.as_deref(),
        Some("user_cancelled")
    );
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn deadline_kills_the_process_tree_and_stops_descendant_heartbeat() {
    let heartbeat_dir = tempfile::tempdir().unwrap();
    let heartbeat = heartbeat_dir.path().join("heartbeat.log");
    let harness = harness(vec![
        "--mode".into(),
        "descendant".into(),
        "--heartbeat".into(),
        heartbeat.to_string_lossy().into_owned(),
    ]);
    let error = harness
        .terminals
        .execute_llm_request(
            &request(&harness.project_id, Instant::now() + Duration::from_secs(5)),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "cli_timeout");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = std::fs::metadata(&heartbeat).unwrap().len();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let after = std::fs::metadata(&heartbeat).unwrap().len();
    assert_eq!(
        before, after,
        "descendant kept running after Job Object termination"
    );
    let run = harness
        .terminals
        .repository()
        .list_runs(&harness.project_id, AgentRole::BackendAgent, 1)
        .unwrap()
        .remove(0);
    assert_eq!(run.status, TerminalRunStatus::Failed);
    assert_eq!(run.error_code.as_deref(), Some("cli_timeout"));
    assert_eq!(run.termination_reason.as_deref(), Some("timeout"));
}

#[tokio::test]
async fn feature_discovery_uses_the_official_cli_adapters_with_isolated_context_and_own_identity() {
    let _lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    for name in ["codex", "claude", "gemini", "opencode", "agy"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_cli_fixture"),
            binaries
                .path()
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    let original = std::env::var_os("PATH");
    let _restore = PathRestore(original.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(original) = original {
        paths.extend(std::env::split_paths(&original));
    }
    // SAFETY: the PATH test lock serializes fixture discovery and restores the original value.
    unsafe {
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
    }
    let h = harness(vec![]);
    for backend in [
        CliBackend::Codex,
        CliBackend::Claude,
        CliBackend::Gemini,
        CliBackend::Opencode,
        CliBackend::Antigravity,
    ] {
        let model = match backend {
            CliBackend::Codex => "gpt-5.6-luna",
            CliBackend::Claude => "haiku",
            CliBackend::Gemini => "gemini-2.5-flash",
            CliBackend::Opencode => "fixture-opencode-model",
            CliBackend::Antigravity => "gemini-3.8-flash",
            CliBackend::Custom => unreachable!(),
        };
        let config = h
            .terminals
            .repository()
            .get_config(&h.project_id, AgentRole::FeatureAgent)
            .unwrap();
        h.terminals
            .update_config(UpdateCliAgentConfigRequest {
                project_id: h.project_id.clone(),
                agent_role: AgentRole::FeatureAgent,
                execution_mode: AgentExecutionMode::CliProcess,
                backend,
                model: Some(model.into()),
                model_profile: None,
                model_source: CliModelSelectionSource::Manual,
                thinking_level: ThinkingLevel::Default,
                custom_executable: None,
                custom_args: vec![],
                custom_risk_ack: false,
                cli_silence_timeout_ms: None,
                expected_version: config.version,
            })
            .unwrap();
        let mut r = request(&h.project_id, Instant::now() + Duration::from_secs(20));
        r.target = AgentExecutionTarget::canonical(AgentRole::FeatureAgent);
        r.stage = "Feature".into();
        r.job_chain = "feature:fixture".into();
        r.user_prompt = "feature-discovery-fixture".into();
        let completion = h
            .terminals
            .execute_llm_request(&r, &CancellationToken::new())
            .await
            .unwrap()
            .unwrap();
        let run = h
            .terminals
            .repository()
            .get_run(&completion.terminal_run_id)
            .unwrap();
        assert_eq!(run.origin, ikore_core::terminals::ExecutionOrigin::Feature);
        assert_eq!(run.agent_role, Some(AgentRole::FeatureAgent));
        assert!(run.pulsation_id.is_none());
        assert_eq!(run.status, TerminalRunStatus::Completed);
    }
}

/// ADR-029: the Notes Scribe gets the Companion restrictions from its role, not
/// from a job chain, runs under its own `notes` origin and refuses Custom.
#[tokio::test]
async fn notes_scribe_runs_companion_scoped_under_the_notes_origin() {
    let _lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    for name in ["codex", "claude", "gemini", "opencode", "agy"] {
        std::fs::copy(
            env!("CARGO_BIN_EXE_cli_fixture"),
            binaries
                .path()
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    let original = std::env::var_os("PATH");
    let _restore = PathRestore(original.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(original) = original {
        paths.extend(std::env::split_paths(&original));
    }
    // SAFETY: the PATH test lock serializes fixture discovery and restores the original value.
    unsafe {
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
    }
    let h = harness(vec![]);
    let configure = |backend: CliBackend, model: &str| {
        let custom = backend == CliBackend::Custom;
        // A Custom executable is accepted in API Mode first, then switched to CLI.
        let modes: &[AgentExecutionMode] = if custom {
            &[
                AgentExecutionMode::ApiDirect,
                AgentExecutionMode::CliProcess,
            ]
        } else {
            &[AgentExecutionMode::CliProcess]
        };
        for mode in modes {
            let config = h
                .terminals
                .repository()
                .get_config(&h.project_id, AgentRole::NotesScribe)
                .unwrap();
            h.terminals
                .update_config(UpdateCliAgentConfigRequest {
                    project_id: h.project_id.clone(),
                    agent_role: AgentRole::NotesScribe,
                    execution_mode: *mode,
                    backend,
                    model: Some(model.into()),
                    model_profile: None,
                    model_source: CliModelSelectionSource::Manual,
                    thinking_level: ThinkingLevel::Default,
                    custom_executable: custom.then(|| env!("CARGO_BIN_EXE_cli_fixture").into()),
                    custom_args: vec![],
                    custom_risk_ack: custom,
                    cli_silence_timeout_ms: None,
                    expected_version: config.version,
                })
                .unwrap();
        }
    };
    let note_request = || {
        let mut r = request(&h.project_id, Instant::now() + Duration::from_secs(20));
        r.target = AgentExecutionTarget::canonical(AgentRole::NotesScribe);
        r.stage = "Notes".into();
        r.job_chain = "note:fixture".into();
        r.user_prompt = "notes-scribe-fixture".into();
        r
    };
    for (backend, model) in [
        (CliBackend::Codex, "gpt-5.6-luna"),
        (CliBackend::Claude, "haiku"),
        (CliBackend::Gemini, "gemini-2.5-flash"),
        (CliBackend::Opencode, "fixture-opencode-model"),
        (CliBackend::Antigravity, "gemini-3.8-flash"),
    ] {
        configure(backend, model);
        let completion = h
            .terminals
            .execute_llm_request(&note_request(), &CancellationToken::new())
            .await
            .unwrap()
            .unwrap();
        let run = h
            .terminals
            .repository()
            .get_run(&completion.terminal_run_id)
            .unwrap();
        assert_eq!(run.origin, ikore_core::terminals::ExecutionOrigin::Notes);
        assert_eq!(run.agent_role, Some(AgentRole::NotesScribe));
        assert!(run.pulsation_id.is_none());
        assert_eq!(run.status, TerminalRunStatus::Completed, "{backend:?}");
    }

    configure(CliBackend::Custom, "haiku");
    let refused = h
        .terminals
        .execute_llm_request(&note_request(), &CancellationToken::new())
        .await
        .expect_err("the Scribe refuses a Custom executable");
    assert!(refused.to_string().contains("Notes Scribe"), "{refused}");
}

/// Journey 7 of `N170`: ask the Companion what an agent is doing. The turn reads the run it was
/// asked about and the answer keeps the link to where it read it.
#[tokio::test]
async fn the_companion_says_what_an_agent_is_doing_and_links_where_it_read_it() {
    let _path_lock = PATH_TEST_LOCK
        .get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await;
    let binaries = tempfile::tempdir().unwrap();
    std::fs::copy(
        env!("CARGO_BIN_EXE_cli_fixture"),
        binaries
            .path()
            .join(format!("codex{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    let original_path = std::env::var_os("PATH");
    let _restore = PathRestore(original_path.clone());
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(original_path) = original_path {
        paths.extend(std::env::split_paths(&original_path));
    }
    // SAFETY: PATH_TEST_LOCK serializes this mutation and PathRestore restores it.
    unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };

    let harness = harness(Vec::new());
    let persistence = PersistenceService::initialize(harness._data.path()).unwrap();
    rusqlite::Connection::open(&harness.database_path)
        .unwrap()
        .execute(
            "INSERT INTO pipeline_executions(id,project_id,pipeline_id,storage,relative_path,branch,
               content_sha256,definition_json,trigger_kind,origin,status,created_at,updated_at)
             VALUES('exec-ferro',?1,'implementation','app','implementation.yaml','main','sha',
               '{\"name\":\"Implementation\",\"agents\":[{\"id\":\"ferro\",\"displayName\":\"Ferro\",\"agent\":{\"backend\":\"claude\"}}]}',
               'manual','developer','running','2026-12-20T09:00:00Z','2026-12-20T09:30:00Z')",
            [&harness.project_id],
        )
        .unwrap();
    let chat = Arc::new(ChatService::new(
        &harness.database_path,
        Arc::new(NoIkoreCredentials::default()),
        Arc::new(NoopChatEventSink),
    ));
    chat.attach_terminal_service(harness.terminals.clone());
    chat.attach_reach(persistence.clone());
    let conversation = chat
        .create_conversation(CreateChatConversationRequest {
            project_id: harness.project_id.clone(),
            target: ChatExecutionTargetRequest::Cli {
                backend: CliBackend::Codex,
                model: None,
                model_profile: None,
            },
        })
        .unwrap()
        .conversation;
    chat.start_turn_in(
        SendChatMessageRequest {
            conversation_id: conversation.id.clone(),
            content: "companion-journey-seven: what is Ferro doing in run=exec-ferro?".into(),
            expected_target: None,
        },
        harness._workspace.path(),
        Some(&harness.project_id),
    )
    .unwrap();
    assert!(chat.wait_for_idle(Duration::from_secs(30)).await);
    let loaded = chat
        .get_conversation(GetChatConversationRequest {
            conversation_id: conversation.id.clone(),
        })
        .unwrap();
    let assistant = loaded
        .messages
        .iter()
        .find(|message| message.role == "assistant")
        .unwrap();
    assert_eq!(
        assistant.status, "completed",
        "{:?}",
        assistant.error_message
    );
    assert_eq!(
        assistant.content,
        "companion-journey-seven: Ferro is implementing the store."
    );
    assert!(
        loaded
            .tool_calls
            .iter()
            .any(|call| call.tool_name == "inspect_run"),
        "{:?}",
        loaded.tool_calls
    );
    let evidence = persistence
        .conversation_evidence(&conversation.id)
        .unwrap()
        .into_values()
        .flatten()
        .collect::<Vec<_>>();
    assert!(
        evidence.iter().any(|item| item.subject_id == "exec-ferro"),
        "{evidence:?}"
    );
}
