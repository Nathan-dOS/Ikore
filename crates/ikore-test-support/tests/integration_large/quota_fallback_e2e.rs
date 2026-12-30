//! Integration & boundary tests for Feature 28 Sublayer 2B:
//! - Versioned CLI fixtures (`recorded` and `synthetic-from-docs`) parsed through real adapters (`I24`)
//! - 6 quota-waiting executions resuming in 3 batches of 2 every 10s in `Viewing > Developer > Background`
//!   priority order via `ManualClock` while preserving real mediated-write file leases (`I25`, `N35`, `N78`)
//! - Per-account quota admission at 92% blocking background, warning developer, and bypassing via `mayExceedQuota` (`I26`, `N106`)
//! - Opt-in fallback switching Claude -> Codex while preserving file leases and recording history (`I28`, `N35`, `N108`)
//! - Context compaction fixture continuing + recording history vs context-full fixture stopping + shrinking context package (`I29`, `I32`, `N109`, `N112`)

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, TimeZone, Utc};
use ikore_contracts::pipeline_file::{AgentFallbackConfigV1, AgentFallbackReserveV1};
use ikore_core::host::accounts::PRIMARY_ACCOUNT_ID;
use ikore_core::host::admission::{
    AdmissionDecision, AdmissionPriority, AdmissionWarning, WaitReason,
};
use ikore_core::host::fallback::{FallbackEvaluation, FallbackRequest, FallbackTrigger};
use ikore_core::host::quota_runtime::{
    DEFAULT_PIPELINE_ID, InMemoryQuotaUsageProvider, QuotaResumeBatchConfig, QuotaResumeExecutor,
    QuotaResumeItemError, QuotaResumeMode, QuotaResumeStepOutcome, QuotaWaitRecord,
    format_quota_wait_status,
};
use ikore_core::llm::{
    Clock, CredentialStore, JitterSource, LlmError, LlmEventEnvelope, LlmEventSink,
};
use ikore_core::mediated_writes::{Actor, Outcome};
use ikore_core::orchestration::{
    CodeContextFacts, CodeSnippet, CollectionBudget, ContentSha256, ContextCoverage,
    ContextPackageV1, ContextShrinkResult, CoverageState, DocumentationAvailability,
    ExtractorRevision, RelativeSourcePath, SchemaV1, SourceRevision, shrink_context_package,
};
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::terminals::{CliBackend, CliFailureKind, parse_structured_frame};

struct ManualClock {
    now: Mutex<DateTime<Utc>>,
}

impl ManualClock {
    fn new(at: DateTime<Utc>) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(at),
        })
    }

    fn advance_secs(&self, secs: i64) {
        *self.now.lock().expect("clock lock") += ChronoDuration::seconds(secs);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> DateTime<Utc> {
        *self.now.lock().expect("clock lock")
    }
}

struct ZeroJitter;
impl JitterSource for ZeroJitter {
    fn factor(&self, _key: &str, _attempt: u32) -> f64 {
        0.0
    }
}

struct NullSink;
impl LlmEventSink for NullSink {
    fn emit(&self, _envelope: &LlmEventEnvelope) {}
}

struct NullEmbed;
impl ikore_core::embedding_service::EmbeddingGateway for NullEmbed {
    fn embed<'a>(
        &'a self,
        _model: &'a str,
        _prompt: &'a str,
    ) -> ikore_core::embedding_service::EmbeddingFuture<'a> {
        Box::pin(async { Ok(vec![0.0; 4]) })
    }
}

struct NullCreds;
impl CredentialStore for NullCreds {
    fn get(&self, _credential_ref: &str) -> Result<Option<String>, LlmError> {
        Ok(None)
    }
    fn set(&self, _credential_ref: &str, _secret: &str) -> Result<(), LlmError> {
        Ok(())
    }
    fn delete(&self, _credential_ref: &str) -> Result<bool, LlmError> {
        Ok(false)
    }
}

fn fixture_path(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("cli")
        .join(rel)
}

fn load_fixture_json_lines(rel: &str) -> (String, Vec<String>) {
    let raw = fs::read_to_string(fixture_path(rel)).expect("versioned CLI fixture should exist");
    let mut header = String::new();
    let mut lines = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            header.push_str(trimmed);
            header.push('\n');
        } else {
            lines.push(trimmed.to_owned());
        }
    }
    (header, lines)
}

fn setup_service(root: &Path, clock: Arc<ManualClock>) -> (PersistenceService, String, PathBuf) {
    let repo = root.join("repo");
    fs::create_dir_all(&repo).expect("create temp repo");
    let service = PersistenceService::initialize_with_dependencies(
        root,
        Arc::new(NullSink),
        Arc::new(NullCreds),
        Arc::new(NullEmbed),
        clock,
        Arc::new(ZeroJitter),
        reqwest::Client::new(),
    )
    .expect("initialize persistence service");
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: repo.to_string_lossy().into_owned(),
            name: Some("F28-2B E2E".into()),
        })
        .expect("create project")
        .project;
    (service, project.id, repo)
}

#[test]
fn versioned_cli_fixtures_parse_structured_failures_without_relying_on_stderr_text() {
    // 1. Claude 2.1.325 recorded 401 fixture (zero tokens, real CLI output).
    let (header, claude_auth) = load_fixture_json_lines("claude/2.1.325/auth-401.jsonl");
    assert!(header.contains("provenance: recorded"));
    let auth_assistant =
        parse_structured_frame(CliBackend::Claude, "stdout", claude_auth[1].as_bytes());
    assert_eq!(
        auth_assistant.failure_kind,
        Some(CliFailureKind::AuthenticationRequired)
    );
    assert_eq!(auth_assistant.http_status, Some(401));
    let auth_result =
        parse_structured_frame(CliBackend::Claude, "stdout", claude_auth[2].as_bytes());
    assert_eq!(
        auth_result.failure_kind,
        Some(CliFailureKind::AuthenticationRequired)
    );
    assert_eq!(auth_result.http_status, Some(401));

    // 2. Claude 2.1.325 structured failures fixture (synthetic-from-docs).
    let (header, claude_fail) = load_fixture_json_lines("claude/2.1.325/structured-failures.jsonl");
    assert!(header.contains("provenance: synthetic-from-docs"));
    // rate_limit_event with 15:00 reset -> QuotaExhausted with exact 15:00 timestamp (`I24`).
    let rl_1500 = parse_structured_frame(CliBackend::Claude, "stdout", claude_fail[0].as_bytes());
    assert_eq!(rl_1500.failure_kind, Some(CliFailureKind::QuotaExhausted));
    assert_eq!(rl_1500.quota_window.as_deref(), Some("five_hour"));
    assert_eq!(
        format_quota_wait_status(rl_1500.quota_reset_at, true),
        "Continues at 15:00"
    );
    // rate_limit_event without reset time -> "Reset time unknown" (`I25` boundary).
    let rl_unknown =
        parse_structured_frame(CliBackend::Claude, "stdout", claude_fail[1].as_bytes());
    assert_eq!(
        rl_unknown.failure_kind,
        Some(CliFailureKind::QuotaExhausted)
    );
    assert_eq!(
        format_quota_wait_status(rl_unknown.quota_reset_at, true),
        "Reset time unknown"
    );
    // api_retry -> CliRetrying.
    let retry = parse_structured_frame(CliBackend::Claude, "stdout", claude_fail[2].as_bytes());
    assert_eq!(retry.failure_kind, Some(CliFailureKind::CliRetrying));
    assert_eq!(retry.retry_attempt, Some(1));
    // 529 overloaded -> ProviderUnavailable.
    let overloaded =
        parse_structured_frame(CliBackend::Claude, "stdout", claude_fail[3].as_bytes());
    assert_eq!(
        overloaded.failure_kind,
        Some(CliFailureKind::ProviderUnavailable)
    );
    // context_length_exceeded -> ContextFull.
    let ctx_full = parse_structured_frame(CliBackend::Claude, "stdout", claude_fail[4].as_bytes());
    assert_eq!(ctx_full.failure_kind, Some(CliFailureKind::ContextFull));
    // 403 permission_denied -> PermissionDenied (distinct from 401!).
    let forbidden = parse_structured_frame(CliBackend::Claude, "stdout", claude_fail[5].as_bytes());
    assert_eq!(
        forbidden.failure_kind,
        Some(CliFailureKind::PermissionDenied)
    );
    assert_eq!(forbidden.http_status, Some(403));
    // compact_boundary -> compaction signal at 14:32 (NOT a failure!).
    let compact = parse_structured_frame(CliBackend::Claude, "stdout", claude_fail[6].as_bytes());
    assert!(compact.is_compaction);
    assert_eq!(compact.failure_kind, None);
    assert_eq!(
        compact
            .compacted_at
            .map(|dt| dt.format("%H:%M").to_string()),
        Some("14:32".to_owned())
    );

    // 3. Codex 0.155.1 structured failures fixture.
    let (header, codex_fail) = load_fixture_json_lines("codex/0.155.1/structured-failures.jsonl");
    assert!(header.contains("provenance: synthetic-from-docs"));
    let codex_rl = parse_structured_frame(CliBackend::Codex, "stdout", codex_fail[0].as_bytes());
    assert_eq!(codex_rl.failure_kind, Some(CliFailureKind::QuotaExhausted));
    assert_eq!(
        format_quota_wait_status(codex_rl.quota_reset_at, true),
        "Continues at 15:00"
    );
    let codex_unknown =
        parse_structured_frame(CliBackend::Codex, "stdout", codex_fail[1].as_bytes());
    assert_eq!(
        codex_unknown.failure_kind,
        Some(CliFailureKind::QuotaExhausted)
    );
    assert_eq!(
        format_quota_wait_status(codex_unknown.quota_reset_at, true),
        "Reset time unknown"
    );
    assert_eq!(
        parse_structured_frame(CliBackend::Codex, "stdout", codex_fail[2].as_bytes()).failure_kind,
        Some(CliFailureKind::CliRetrying)
    );
    assert_eq!(
        parse_structured_frame(CliBackend::Codex, "stdout", codex_fail[3].as_bytes()).failure_kind,
        Some(CliFailureKind::ProviderUnavailable)
    );
    assert_eq!(
        parse_structured_frame(CliBackend::Codex, "stdout", codex_fail[4].as_bytes()).failure_kind,
        Some(CliFailureKind::ContextFull)
    );
    assert_eq!(
        parse_structured_frame(CliBackend::Codex, "stdout", codex_fail[5].as_bytes()).failure_kind,
        Some(CliFailureKind::AuthenticationRequired)
    );
    assert_eq!(
        parse_structured_frame(CliBackend::Codex, "stdout", codex_fail[6].as_bytes()).failure_kind,
        Some(CliFailureKind::PermissionDenied)
    );

    // 4. OpenCode 1.18.32 recorded 401 fixture.
    let (header, oc_auth) = load_fixture_json_lines("opencode/1.18.32/auth-401.jsonl");
    assert!(header.contains("provenance: recorded"));
    let oc_sig = parse_structured_frame(CliBackend::Opencode, "stdout", oc_auth[0].as_bytes());
    assert_eq!(
        oc_sig.failure_kind,
        Some(CliFailureKind::AuthenticationRequired)
    );
    assert_eq!(oc_sig.http_status, Some(401));

    // 5. Gemini 0.60.0 structured failures fixture.
    let (header, gem_fail) = load_fixture_json_lines("gemini/0.60.0/structured-failures.jsonl");
    assert!(header.contains("provenance: synthetic-from-docs"));
    let gem_rl = parse_structured_frame(CliBackend::Gemini, "stdout", gem_fail[0].as_bytes());
    assert_eq!(gem_rl.failure_kind, Some(CliFailureKind::QuotaExhausted));
    assert_eq!(
        format_quota_wait_status(gem_rl.quota_reset_at, true),
        "Continues at 15:00"
    );
    assert_eq!(
        parse_structured_frame(CliBackend::Gemini, "stdout", gem_fail[1].as_bytes()).failure_kind,
        Some(CliFailureKind::ProviderUnavailable)
    );
    assert_eq!(
        parse_structured_frame(CliBackend::Gemini, "stdout", gem_fail[2].as_bytes()).failure_kind,
        Some(CliFailureKind::ContextFull)
    );
    assert_eq!(
        parse_structured_frame(CliBackend::Gemini, "stdout", gem_fail[3].as_bytes()).failure_kind,
        Some(CliFailureKind::AuthenticationRequired)
    );
    assert_eq!(
        parse_structured_frame(CliBackend::Gemini, "stdout", gem_fail[4].as_bytes()).failure_kind,
        Some(CliFailureKind::PermissionDenied)
    );
}

struct RecordingExecutor {
    log: Mutex<Vec<(String, AdmissionPriority, QuotaResumeMode)>>,
}
impl QuotaResumeExecutor for RecordingExecutor {
    fn dispatch_resume(
        &self,
        record: &QuotaWaitRecord,
        mode: QuotaResumeMode,
    ) -> Result<QuotaResumeStepOutcome, QuotaResumeItemError> {
        self.log.lock().expect("recording executor lock").push((
            record.execution_id.clone(),
            record.priority,
            mode,
        ));
        Ok(QuotaResumeStepOutcome::Dispatched)
    }
}

#[test]
fn six_waiting_executions_resume_in_three_batches_of_two_every_ten_seconds_in_priority_order_preserving_file_leases()
 {
    let dir = tempfile::tempdir().unwrap();
    let reset_at = Utc
        .with_ymd_and_hms(2026, 12, 15, 15, 0, 0)
        .single()
        .unwrap();
    let clock = ManualClock::new(reset_at - ChronoDuration::minutes(5));
    let (service, project_id, repo) = setup_service(dir.path(), clock.clone());

    // Acquire real mediated-write file leases (`N35`) for all 6 executions before parking.
    let specs = [
        (
            "exec-bg-1",
            AdmissionPriority::Background,
            CliBackend::Claude,
            None,
        ),
        (
            "exec-bg-2",
            AdmissionPriority::Background,
            CliBackend::Codex,
            None,
        ),
        (
            "exec-dev-1",
            AdmissionPriority::Developer,
            CliBackend::Opencode,
            Some("sess-dev-1"),
        ),
        (
            "exec-dev-2",
            AdmissionPriority::Developer,
            CliBackend::Claude,
            Some("sess-dev-2"),
        ),
        (
            "exec-view-1",
            AdmissionPriority::Viewing,
            CliBackend::Opencode,
            Some("sess-view-1"),
        ),
        (
            "exec-view-2",
            AdmissionPriority::Viewing,
            CliBackend::Claude,
            None,
        ),
    ];

    for (idx, (exec_id, priority, backend, session_id)) in specs.iter().enumerate() {
        let rel = format!("src/file_{idx}.rs");
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(repo.join(&rel), format!("// initial {idx}\n")).unwrap();
        let actor = Actor::agent(exec_id, "code", "Code", "v2");
        let receipt = service.read_for_write(&project_id, &actor, &rel).unwrap();
        let outcome = service
            .write_read_version(
                &project_id,
                &actor,
                &receipt,
                Some(&format!("// edited {idx}\n")),
            )
            .unwrap();
        assert_eq!(outcome, Outcome::Applied);
        assert_eq!(
            service.owned_paths(&project_id, exec_id).unwrap(),
            vec![rel]
        );

        service
            .park_execution_for_quota(
                exec_id,
                &project_id,
                *backend,
                PRIMARY_ACCOUNT_ID,
                *session_id,
                *priority,
                Some(reset_at),
                Some("five_hour"),
                true,
            )
            .unwrap();
        clock.advance_secs(1);
    }

    let executor = RecordingExecutor {
        log: Mutex::new(Vec::new()),
    };
    let cfg = QuotaResumeBatchConfig {
        batch_size: 2,
        batch_interval: Duration::from_secs(10),
        ..Default::default()
    };

    // Before reset time (14:55:06 < 15:00:00): 0 resumed, all 6 waiting, all leases still held (`N35`).
    let before = service.tick_quota_resume_batches(&executor, cfg).unwrap();
    assert!(before.dispatched.is_empty());
    assert_eq!(before.remaining_waiting, 6);
    for (exec_id, ..) in &specs {
        assert_eq!(service.owned_paths(&project_id, exec_id).unwrap().len(), 1);
    }

    // Advance to 15:00:00 -> Batch 1: the two Viewing executions resume first (`N78`).
    *clock.now.lock().unwrap() = reset_at;
    let batch1 = service.tick_quota_resume_batches(&executor, cfg).unwrap();
    assert_eq!(batch1.dispatched.len(), 2);
    assert_eq!(batch1.dispatched[0].execution_id, "exec-view-1");
    assert_eq!(
        batch1.dispatched[0].mode,
        QuotaResumeMode::ResumeSession {
            session_id: "sess-view-1".to_owned()
        }
    );
    assert_eq!(batch1.dispatched[1].execution_id, "exec-view-2");
    assert_eq!(batch1.dispatched[1].mode, QuotaResumeMode::RestartStep);
    assert_eq!(batch1.remaining_waiting, 4);

    // Advance 10s -> Batch 2: the two Developer executions resume.
    clock.advance_secs(10);
    let batch2 = service.tick_quota_resume_batches(&executor, cfg).unwrap();
    assert_eq!(batch2.dispatched.len(), 2);
    assert_eq!(batch2.dispatched[0].execution_id, "exec-dev-1");
    assert_eq!(
        batch2.dispatched[0].mode,
        QuotaResumeMode::ResumeSession {
            session_id: "sess-dev-1".to_owned()
        }
    );
    assert_eq!(batch2.dispatched[1].execution_id, "exec-dev-2");
    assert_eq!(batch2.dispatched[1].mode, QuotaResumeMode::RestartStep);
    assert_eq!(batch2.remaining_waiting, 2);

    // Advance 10s -> Batch 3: the two Background executions resume.
    clock.advance_secs(10);
    let batch3 = service.tick_quota_resume_batches(&executor, cfg).unwrap();
    assert_eq!(batch3.dispatched.len(), 2);
    assert_eq!(batch3.dispatched[0].execution_id, "exec-bg-1");
    assert_eq!(batch3.dispatched[1].execution_id, "exec-bg-2");
    assert_eq!(batch3.remaining_waiting, 0);

    // File leases were preserved throughout wait and resumption (`N35`).
    for (exec_id, ..) in &specs {
        assert_eq!(service.owned_paths(&project_id, exec_id).unwrap().len(), 1);
    }
}

#[test]
fn account_at_92_percent_blocks_background_in_real_admission_and_allows_with_may_exceed_quota() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualClock::new(
        Utc.with_ymd_and_hms(2026, 12, 15, 12, 0, 0)
            .single()
            .unwrap(),
    );
    let (service, project_id, _repo) = setup_service(dir.path(), clock);

    let provider = Arc::new(InMemoryQuotaUsageProvider::new());
    provider.set_known(
        CliBackend::Claude,
        PRIMARY_ACCOUNT_ID,
        92.0,
        Some("five_hour".into()),
        None,
    );
    service.set_quota_usage_provider(Some(provider));

    service.register_execution_pipeline("bg-star-repair", "star-repair");
    let blocked = service
        .evaluate_execution_admission(
            &project_id,
            "bg-star-repair",
            AdmissionPriority::Background,
            Some(CliBackend::Claude),
        )
        .unwrap();
    assert_eq!(
        blocked,
        AdmissionDecision::Wait {
            reason: WaitReason::QuotaLimit {
                account: "Primary".to_owned(),
                used_percent: 92,
            }
        }
    );
    assert!(service.admission_wait_reason("bg-star-repair").is_some());

    // Developer-triggered starts with a warning.
    let dev = service
        .evaluate_execution_admission(
            &project_id,
            "dev-run",
            AdmissionPriority::Developer,
            Some(CliBackend::Claude),
        )
        .unwrap();
    match dev {
        AdmissionDecision::Admit { warnings } => {
            assert!(
                warnings
                    .iter()
                    .any(|w| matches!(w, AdmissionWarning::QuotaLimitApproaching { .. }))
            );
        }
        other => panic!("expected developer admission with warning, got {other:?}"),
    }

    // Turning on `mayExceedQuota` for `star-repair` admits the background pipeline cleanly (`I26`).
    service
        .set_pipeline_may_exceed_quota(&project_id, "star-repair", true)
        .unwrap();
    let allowed = service
        .evaluate_execution_admission(
            &project_id,
            "bg-star-repair",
            AdmissionPriority::Background,
            Some(CliBackend::Claude),
        )
        .unwrap();
    assert!(allowed.is_admitted());
}

#[test]
fn fallback_enabled_switches_claude_to_codex_preserving_file_leases_and_recording_history() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualClock::new(
        Utc.with_ymd_and_hms(2026, 12, 15, 12, 0, 0)
            .single()
            .unwrap(),
    );
    let (service, project_id, repo) = setup_service(dir.path(), clock);

    // Execution holds a file lease (`N35`).
    fs::write(repo.join("lib.rs"), "// before\n").unwrap();
    let actor = Actor::agent("exec-fb-e2e", "code", "Code", "v2");
    let receipt = service
        .read_for_write(&project_id, &actor, "lib.rs")
        .unwrap();
    assert_eq!(
        service
            .write_read_version(&project_id, &actor, &receipt, Some("// wip\n"))
            .unwrap(),
        Outcome::Applied
    );

    service
        .set_project_allowed_models(
            &project_id,
            &[
                (CliBackend::Claude, "claude-sonnet-4-6".into()),
                (CliBackend::Codex, "gpt-5.4".into()),
            ],
        )
        .unwrap();
    service
        .set_agent_fallback_config(
            &project_id,
            DEFAULT_PIPELINE_ID,
            "code",
            &AgentFallbackConfigV1 {
                enabled: true,
                reserves: vec![AgentFallbackReserveV1 {
                    backend: "codex".into(),
                    model: "gpt-5.4".into(),
                }],
            },
        )
        .unwrap();

    let eval = service
        .evaluate_agent_fallback(FallbackRequest {
            project_id: &project_id,
            pipeline_id: DEFAULT_PIPELINE_ID,
            execution_id: "exec-fb-e2e",
            agent_id: "code",
            current_backend: CliBackend::Claude,
            current_model: Some("claude-sonnet-4-6"),
            trigger: FallbackTrigger::QuotaExhausted,
            reset_at: None,
            auto_resume: true,
            config_override: None,
            permitted_switch_account_ids: None,
        })
        .unwrap();
    match eval {
        FallbackEvaluation::Switched {
            to_backend,
            to_model,
            ..
        } => {
            assert_eq!(to_backend, CliBackend::Codex);
            assert_eq!(to_model, "gpt-5.4");
        }
        other => panic!("expected Switched, got {other:?}"),
    }

    // File lease is still held by `exec-fb-e2e` (`N35`) and switch is recorded in history (`I28`).
    assert_eq!(
        service.owned_paths(&project_id, "exec-fb-e2e").unwrap(),
        vec!["lib.rs".to_owned()]
    );
    let history = service.list_agent_fallback_history("exec-fb-e2e").unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].from_backend, CliBackend::Claude);
    assert_eq!(history[0].to_backend, CliBackend::Codex);
    assert_eq!(history[0].to_model, "gpt-5.4");
}

#[test]
fn compaction_fixture_continues_and_records_history_while_context_full_fixture_stops_and_shrinks_context()
 {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualClock::new(
        Utc.with_ymd_and_hms(2026, 12, 15, 14, 32, 0)
            .single()
            .unwrap(),
    );
    let (service, project_id, _repo) = setup_service(dir.path(), clock);

    let (_header, lines) = load_fixture_json_lines("claude/2.1.325/structured-failures.jsonl");

    // Compaction frame: continues without error and records the exact English history line (`I32`).
    let compact_sig = parse_structured_frame(CliBackend::Claude, "stdout", lines[6].as_bytes());
    assert!(compact_sig.is_compaction);
    assert_eq!(compact_sig.failure_kind, None);
    let display = service
        .record_context_compaction(
            "exec-compact-e2e",
            Some("run-compact-1"),
            "Code",
            CliBackend::Claude,
            compact_sig.compacted_at.expect("compaction timestamp"),
        )
        .unwrap();
    assert_eq!(display, "The agent Code compacted its context at 14:32");
    assert_eq!(
        service
            .list_context_compactions("exec-compact-e2e")
            .unwrap()
            .len(),
        1
    );

    // Context-full frame: stops with ContextFull (`I29`) and triggers strictly smaller context shrink.
    let full_sig = parse_structured_frame(CliBackend::Claude, "stdout", lines[4].as_bytes());
    assert_eq!(full_sig.failure_kind, Some(CliFailureKind::ContextFull));

    let body = (1..=30)
        .map(|i| format!("pub fn step_{i}(n: u64) -> u64 {{ n + {i} }}"))
        .collect::<Vec<_>>()
        .join("\n");
    let src_a = SourceRevision {
        project_id: project_id.clone(),
        relative_path: RelativeSourcePath::new("src/engine.rs").unwrap(),
        content_sha256: ContentSha256::of(body.as_bytes()),
    };
    let src_b = SourceRevision {
        project_id: project_id.clone(),
        relative_path: RelativeSourcePath::new("src/extra.rs").unwrap(),
        content_sha256: ContentSha256::of(b"pub fn extra() {}\n"),
    };
    let package = ContextPackageV1 {
        schema_version: SchemaV1,
        pulsation_id: "pulse-compact-e2e".into(),
        input_revision: 1,
        ruleset_version: "1".into(),
        observed_base_epoch: 1,
        budget: CollectionBudget::default(),
        created_at: "2026-12-15T14:32:00Z".into(),
        facts: CodeContextFacts {
            schema_version: SchemaV1,
            project_id,
            extractor: ExtractorRevision {
                name: "tree-sitter".into(),
                version: "2".into(),
                policy_version: "2".into(),
                resolution_context: None,
            },
            scope: "code".into(),
            candidate_set_sha256: None,
            sources: vec![src_a.clone(), src_b.clone()],
            snippets: vec![
                CodeSnippet {
                    source: src_a,
                    start_line: 1,
                    end_line: 30,
                    content: body.clone(),
                },
                CodeSnippet {
                    source: src_b,
                    start_line: 1,
                    end_line: 1,
                    content: "pub fn extra() {}\n".into(),
                },
            ],
            symbols: Vec::new(),
            references: Vec::new(),
            coverage: ContextCoverage {
                state: CoverageState::Complete,
                documentation: DocumentationAvailability::Unknown,
                enumerated_files: 2,
                read_bytes: body.len() as u64 + 18,
                truncated: false,
                diagnostics: Vec::new(),
            },
        },
    };
    match shrink_context_package(&package).unwrap() {
        ContextShrinkResult::Shrunk {
            previous_chars,
            new_chars,
            previous_hash,
            new_hash,
            ..
        } => {
            assert!(new_chars < previous_chars);
            assert_ne!(new_hash, previous_hash);
        }
        other => panic!("expected strictly smaller context package, got {other:?}"),
    }
}
