//! Unit and service tests for Feature 28 Sublayer 2B:
//! structured failures (`I24`), batched quota resumption & backoff (`I25`), per-account quota
//! admission (`I26`), project-level accounts with zero automatic rotation (`I27`), opt-in agent
//! fallback (`I28`), 401x3 vs 403 & context shrink (`I29`), and context compaction (`I32`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, TimeZone, Utc};
use ikore_contracts::pipeline_file::{AgentFallbackConfigV1, AgentFallbackReserveV1};
use ikore_terminal::{
    CliBackend, CliFailureKind, backend_resume_matrix, normalize_legacy_failure_code,
    parse_structured_frame, resume_capability,
};

use crate::host::Limits;
use crate::host::accounts::{EXTRA_ACCOUNTS_TOS_NOTICE, PRIMARY_ACCOUNT_ID};
use crate::host::admission::{AdmissionDecision, AdmissionPriority, AdmissionWarning, WaitReason};
use crate::host::fallback::{FallbackEvaluation, FallbackRequest, FallbackTrigger};
use crate::host::quota_runtime::{
    AccountQuotaReading, AuthFailureClassification, DEFAULT_PIPELINE_ID,
    InMemoryQuotaUsageProvider, QuotaResumeBatchConfig, QuotaResumeExecutor, QuotaResumeItemError,
    QuotaResumeMode, QuotaResumeStepOutcome, QuotaWaitRecord, QuotaWaitStatus,
    classify_auth_failure, evaluate_quota_admission, format_quota_wait_status,
};
use crate::llm::{Clock, JitterSource};
use crate::persistence_service::{CreateProjectRequest, PersistenceService};

struct ManualTestClock {
    now: Mutex<DateTime<Utc>>,
}

impl ManualTestClock {
    fn new(secs: i64) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(Utc.timestamp_opt(secs, 0).single().unwrap()),
        })
    }

    fn advance_secs(&self, secs: i64) {
        let mut guard = self.now.lock().unwrap();
        *guard += ChronoDuration::seconds(secs);
    }

    fn advance_mins(&self, mins: i64) {
        let mut guard = self.now.lock().unwrap();
        *guard += ChronoDuration::minutes(mins);
    }
}

impl Clock for ManualTestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.now.lock().unwrap()
    }
}

struct ZeroJitter;
impl JitterSource for ZeroJitter {
    fn factor(&self, _key: &str, _attempt: u32) -> f64 {
        0.0
    }
}

struct NullLlmSink;
impl crate::llm::LlmEventSink for NullLlmSink {
    fn emit(&self, _envelope: &crate::llm::LlmEventEnvelope) {}
}

struct NullEmbedding;
impl crate::embedding_service::EmbeddingGateway for NullEmbedding {
    fn embed<'a>(
        &'a self,
        _model: &'a str,
        _prompt: &'a str,
    ) -> crate::embedding_service::EmbeddingFuture<'a> {
        Box::pin(async { Ok(vec![0.0; 4]) })
    }
}

struct NullCreds;
impl crate::llm::CredentialStore for NullCreds {
    fn get(&self, _credential_ref: &str) -> Result<Option<String>, crate::llm::LlmError> {
        Ok(None)
    }
    fn set(&self, _credential_ref: &str, _secret: &str) -> Result<(), crate::llm::LlmError> {
        Ok(())
    }
    fn delete(&self, _credential_ref: &str) -> Result<bool, crate::llm::LlmError> {
        Ok(false)
    }
}

fn service_with_clock(
    root: &std::path::Path,
    clock: Arc<ManualTestClock>,
) -> (PersistenceService, String) {
    let workspace = root.join("repo");
    std::fs::create_dir_all(&workspace).unwrap();
    let service = PersistenceService::initialize_with_dependencies(
        root,
        Arc::new(NullLlmSink),
        Arc::new(NullCreds),
        Arc::new(NullEmbedding),
        clock,
        Arc::new(ZeroJitter),
        reqwest::Client::new(),
    )
    .unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: workspace.to_string_lossy().into_owned(),
            name: Some("Quota 2B Project".into()),
        })
        .unwrap()
        .project;
    (service, project.id)
}

#[test]
fn structured_failure_codes_and_legacy_cli_rate_limited_alias() {
    assert_eq!(CliFailureKind::CliRetrying.code(), "cli_retrying");
    assert_eq!(CliFailureKind::QuotaExhausted.code(), "quota_exhausted");
    assert_eq!(
        CliFailureKind::ProviderUnavailable.code(),
        "provider_unavailable"
    );
    assert_eq!(CliFailureKind::ContextFull.code(), "cli_context_full");
    assert_eq!(
        CliFailureKind::PermissionDenied.code(),
        "cli_permission_denied"
    );
    assert_eq!(
        normalize_legacy_failure_code("cli_rate_limited"),
        "quota_exhausted"
    );
    assert_eq!(
        normalize_legacy_failure_code("provider_unavailable"),
        "provider_unavailable"
    );

    // Claude rate_limit_event with 15:00 reset yields QuotaExhausted with exact timestamp
    // regardless of text content (`I24`).
    let frame = br#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","rateLimitType":"five_hour","resetsAt":"2026-12-15T15:00:00Z"}}"#;
    let signal = parse_structured_frame(CliBackend::Claude, "stdout", frame);
    assert_eq!(signal.failure_kind, Some(CliFailureKind::QuotaExhausted));
    assert_eq!(signal.quota_window.as_deref(), Some("five_hour"));
    assert_eq!(
        signal
            .quota_reset_at
            .map(|dt| dt.format("%H:%M").to_string()),
        Some("15:00".to_owned())
    );
}

#[test]
fn resume_matrix_covers_all_five_backends_without_mutating_pipeline_isolation() {
    let matrix = backend_resume_matrix();
    assert_eq!(matrix.len(), 5);
    // Claude and Codex keep `--no-session-persistence` / `--ephemeral` (`F28-Q18`, `F28-Q29`),
    // so pipeline runs default to restarting the step instead of writing into the real home profile.
    assert!(resume_capability(CliBackend::Claude).supports_resume_flag);
    assert!(!resume_capability(CliBackend::Claude).can_resume_pipeline_session);
    assert!(resume_capability(CliBackend::Codex).supports_resume_flag);
    assert!(!resume_capability(CliBackend::Codex).can_resume_pipeline_session);
    // OpenCode stores session state inside the isolated per-run XDG dir.
    assert!(resume_capability(CliBackend::Opencode).can_resume_pipeline_session);
}

#[test]
fn quota_wait_status_texts_distinguish_auto_manual_and_unknown_reset() {
    let reset_1500 = Utc
        .with_ymd_and_hms(2026, 12, 15, 15, 0, 0)
        .single()
        .unwrap();
    assert_eq!(
        format_quota_wait_status(Some(reset_1500), true),
        "Continues at 15:00"
    );
    assert_eq!(
        format_quota_wait_status(Some(reset_1500), false),
        "May continue at 15:00"
    );
    assert_eq!(format_quota_wait_status(None, true), "Reset time unknown");
    assert_eq!(format_quota_wait_status(None, false), "Reset time unknown");
}

#[test]
fn limits_quota_limit_percent_defaults_to_90_from_legacy_json_and_validates_bounds() {
    let legacy: Limits = serde_json::from_str(r#"{"prevent_idle_sleep":true}"#).unwrap();
    assert_eq!(legacy.quota_limit_percent, 90);
    assert!(legacy.validate().is_ok());

    let at_100 = Limits {
        quota_limit_percent: 100,
        ..Default::default()
    };
    assert!(at_100.validate().is_ok());

    let zero = Limits {
        quota_limit_percent: 0,
        ..Default::default()
    };
    assert!(zero.validate().is_err());

    let over = Limits {
        quota_limit_percent: 101,
        ..Default::default()
    };
    assert!(over.validate().is_err());
}

#[test]
fn quota_admission_blocks_background_at_92_warns_developer_and_allows_when_pipeline_override_on() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_797_340_000);
    let (service, project_id) = service_with_clock(dir.path(), clock);

    let provider = Arc::new(InMemoryQuotaUsageProvider::new());
    provider.set_known(
        CliBackend::Claude,
        PRIMARY_ACCOUNT_ID,
        92.0,
        Some("5h".into()),
        None,
    );
    service.set_quota_usage_provider(Some(provider));

    // Background execution blocked at 92% > 90% default limit (`I26`, `N106`).
    let bg_decision = service
        .evaluate_execution_admission(
            &project_id,
            "exec-bg-1",
            AdmissionPriority::Background,
            Some(CliBackend::Claude),
        )
        .unwrap();
    assert_eq!(
        bg_decision,
        AdmissionDecision::Wait {
            reason: WaitReason::QuotaLimit {
                account: "Primary".to_owned(),
                used_percent: 92,
            }
        }
    );

    // Developer-triggered execution starts with a non-blocking warning (`I26`).
    let dev_decision = service
        .evaluate_execution_admission(
            &project_id,
            "exec-dev-1",
            AdmissionPriority::Developer,
            Some(CliBackend::Claude),
        )
        .unwrap();
    match dev_decision {
        AdmissionDecision::Admit { warnings } => {
            assert!(warnings.iter().any(|w| matches!(
                w,
                AdmissionWarning::QuotaLimitApproaching {
                    used_percent: 92,
                    limit_percent: 90,
                    ..
                }
            )));
        }
        other => panic!("expected developer execution to admit with warning, got {other:?}"),
    }

    // Enabling `mayExceedQuota` on the pipeline allows even Background work to start (`I26`).
    service.register_execution_pipeline("exec-bg-1", DEFAULT_PIPELINE_ID);
    service
        .set_pipeline_may_exceed_quota(&project_id, DEFAULT_PIPELINE_ID, true)
        .unwrap();
    let override_decision = service
        .evaluate_execution_admission(
            &project_id,
            "exec-bg-1",
            AdmissionPriority::Background,
            Some(CliBackend::Claude),
        )
        .unwrap();
    assert!(override_decision.is_admitted());
}

#[test]
fn quota_admission_at_100_percent_allows_below_100_and_unknown_quota_never_blocks() {
    // At 100% ceiling, 99.5% is allowed (`N106`).
    let outcome = evaluate_quota_admission(
        AccountQuotaReading::Known {
            used_percent: 99.5,
            window: Some("5h".into()),
            resets_at: None,
        },
        "Primary",
        AdmissionPriority::Background,
        100,
        false,
    );
    assert_eq!(
        outcome,
        crate::host::admission::QuotaAdmissionOutcome::Allow
    );

    // Unknown quota NEVER blocks admission; annotates explicitly (`F28-Q31`).
    let unknown = evaluate_quota_admission(
        AccountQuotaReading::Unknown {
            reason: "no channel".into(),
        },
        "Primary",
        AdmissionPriority::Background,
        90,
        false,
    );
    assert_eq!(
        unknown,
        crate::host::admission::QuotaAdmissionOutcome::AllowWithWarning(
            AdmissionWarning::QuotaUnknown {
                account: "Primary".to_owned(),
            }
        )
    );
}

#[test]
fn primary_account_keeps_real_login_and_extra_account_uses_isolated_project_dir_with_tos_notice() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_797_340_000);
    let (service, project_id) = service_with_clock(dir.path(), clock);

    assert!(EXTRA_ACCOUNTS_TOS_NOTICE.contains("prohibit rotating"));

    // Primary account: config_dir is None (never redirects HOME/CLAUDE_CONFIG_DIR/CODEX_HOME, F28-Q18).
    let primary = service
        .resolve_project_cli_account(&project_id, CliBackend::Claude)
        .unwrap();
    assert!(primary.is_primary);
    assert_eq!(primary.account_id, PRIMARY_ACCOUNT_ID);
    assert_eq!(primary.config_dir, None);
    let shown = || service.project_extra_account_name(&project_id, CliBackend::Claude);
    assert_eq!(shown().unwrap(), None);

    // Register extra account and assign it to this project (`I27`, `N107`).
    let work = service
        .register_extra_cli_account(CliBackend::Claude, "Work")
        .unwrap();
    service
        .set_project_cli_account(&project_id, CliBackend::Claude, Some(&work.id))
        .unwrap();
    assert_eq!(shown().unwrap().as_deref(), Some("Work"));
    let resolved = service
        .resolve_project_cli_account(&project_id, CliBackend::Claude)
        .unwrap();
    assert!(!resolved.is_primary);
    assert_eq!(resolved.account_id, work.id);
    assert_eq!(resolved.label, "Work");
    let config_dir = resolved
        .config_dir
        .expect("extra account gets isolated dir");
    assert!(
        config_dir.ends_with(
            std::path::Path::new("cli-accounts")
                .join(&work.id)
                .join("claude")
        )
    );
    let cmd = resolved
        .login_command
        .expect("extra account exposes manual login command");
    assert!(cmd.contains("CLAUDE_CONFIG_DIR"));
    assert!(cmd.contains("claude login"));
}

#[test]
fn zero_automatic_account_rotation_across_quota_failure_sweep_offers_switch_only_as_human_option() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_797_340_000);
    let (service, project_id) = service_with_clock(dir.path(), clock);

    let extra = service
        .register_extra_cli_account(CliBackend::Claude, "Team-B")
        .unwrap();
    // Even if fallback is enabled with another Claude model on the same CLI,
    // Ikore NEVER rotates accounts on the same backend automatically (`N107`).
    let cfg = AgentFallbackConfigV1 {
        enabled: true,
        reserves: vec![AgentFallbackReserveV1 {
            backend: "claude".into(),
            model: "claude-haiku-4-5".into(),
        }],
    };
    let permitted = vec![PRIMARY_ACCOUNT_ID.to_owned(), extra.id.clone()];
    let eval = service
        .evaluate_agent_fallback(FallbackRequest {
            project_id: &project_id,
            pipeline_id: DEFAULT_PIPELINE_ID,
            execution_id: "exec-no-rot",
            agent_id: "code",
            current_backend: CliBackend::Claude,
            current_model: Some("claude-sonnet-4-6"),
            trigger: FallbackTrigger::QuotaExhausted,
            reset_at: None,
            auto_resume: true,
            config_override: Some(&cfg),
            permitted_switch_account_ids: Some(&permitted),
        })
        .unwrap();

    match eval {
        FallbackEvaluation::AlertOnly { alert } => {
            // Account never rotated automatically; primary remains active.
            let still_active = service
                .resolve_project_cli_account(&project_id, CliBackend::Claude)
                .unwrap();
            assert_eq!(still_active.account_id, PRIMARY_ACCOUNT_ID);
            // Human-only option `"Switch to account Team-B"` is offered because project permits it.
            assert_eq!(alert.account_switch_options.len(), 1);
            assert_eq!(
                alert.account_switch_options[0].display_text,
                "Switch to account Team-B"
            );
        }
        FallbackEvaluation::Switched { .. } => {
            panic!("must never rotate accounts automatically on the same backend");
        }
    }

    // When the project does NOT permit another account, switch option is omitted (`I27`).
    let no_switch = service
        .evaluate_agent_fallback(FallbackRequest {
            project_id: &project_id,
            pipeline_id: DEFAULT_PIPELINE_ID,
            execution_id: "exec-no-rot-2",
            agent_id: "code",
            current_backend: CliBackend::Claude,
            current_model: Some("claude-sonnet-4-6"),
            trigger: FallbackTrigger::QuotaExhausted,
            reset_at: None,
            auto_resume: true,
            config_override: Some(&cfg),
            permitted_switch_account_ids: None,
        })
        .unwrap();
    match no_switch {
        FallbackEvaluation::AlertOnly { alert } => {
            assert!(alert.account_switch_options.is_empty());
        }
        other => panic!("expected AlertOnly, got {other:?}"),
    }
}

#[test]
fn fallback_disabled_by_default_lists_reserves_first_and_flags_shared_quota() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_797_340_000);
    let (service, project_id) = service_with_clock(dir.path(), clock);

    service
        .set_project_allowed_models(
            &project_id,
            &[
                (CliBackend::Claude, "claude-sonnet-4-6".into()),
                (CliBackend::Claude, "claude-haiku-4-5".into()),
                (CliBackend::Codex, "gpt-5.4".into()),
                (CliBackend::Gemini, "gemini-2.5-pro".into()),
            ],
        )
        .unwrap();
    let cfg = AgentFallbackConfigV1 {
        enabled: false,
        reserves: vec![
            AgentFallbackReserveV1 {
                backend: "claude".into(),
                model: "claude-haiku-4-5".into(),
            },
            AgentFallbackReserveV1 {
                backend: "codex".into(),
                model: "gpt-5.4".into(),
            },
        ],
    };
    let eval = service
        .evaluate_agent_fallback(FallbackRequest {
            project_id: &project_id,
            pipeline_id: DEFAULT_PIPELINE_ID,
            execution_id: "exec-disabled",
            agent_id: "code",
            current_backend: CliBackend::Claude,
            current_model: Some("claude-sonnet-4-6"),
            trigger: FallbackTrigger::QuotaExhausted,
            reset_at: Utc.with_ymd_and_hms(2026, 12, 15, 15, 0, 0).single(),
            auto_resume: true,
            config_override: Some(&cfg),
            permitted_switch_account_ids: None,
        })
        .unwrap();
    match eval {
        FallbackEvaluation::AlertOnly { alert } => {
            assert_eq!(alert.wait_status_text, "Continues at 15:00");
            assert_eq!(alert.reserve_options.len(), 2);
            assert_eq!(alert.reserve_options[0].backend, CliBackend::Claude);
            assert!(alert.reserve_options[0].shares_exhausted_quota);
            assert_eq!(alert.reserve_options[1].backend, CliBackend::Codex);
            assert!(!alert.reserve_options[1].shares_exhausted_quota);
            assert!(
                alert
                    .other_permitted_models
                    .contains(&(CliBackend::Gemini, "gemini-2.5-pro".to_owned()))
            );
        }
        other => panic!("disabled fallback must return AlertOnly, got {other:?}"),
    }
}

#[test]
fn fallback_enabled_filters_by_project_models_skips_same_quota_and_switches_claude_to_codex() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_797_340_000);
    let (service, project_id) = service_with_clock(dir.path(), clock);

    // Project allows Claude + Codex gpt-5.4, does NOT allow Gemini.
    service
        .set_project_allowed_models(
            &project_id,
            &[
                (CliBackend::Claude, "claude-sonnet-4-6".into()),
                (CliBackend::Codex, "gpt-5.4".into()),
            ],
        )
        .unwrap();
    let cfg = AgentFallbackConfigV1 {
        enabled: true,
        reserves: vec![
            // Same exhausted quota -> must be skipped.
            AgentFallbackReserveV1 {
                backend: "claude".into(),
                model: "claude-haiku-4-5".into(),
            },
            // Not allowed by project (`N38`) -> must be skipped.
            AgentFallbackReserveV1 {
                backend: "gemini".into(),
                model: "gemini-2.5-pro".into(),
            },
            // Permitted and distinct quota -> chosen!
            AgentFallbackReserveV1 {
                backend: "codex".into(),
                model: "gpt-5.4".into(),
            },
        ],
    };
    let eval = service
        .evaluate_agent_fallback(FallbackRequest {
            project_id: &project_id,
            pipeline_id: DEFAULT_PIPELINE_ID,
            execution_id: "exec-switch-1",
            agent_id: "code",
            current_backend: CliBackend::Claude,
            current_model: Some("claude-sonnet-4-6"),
            trigger: FallbackTrigger::QuotaExhausted,
            reset_at: None,
            auto_resume: true,
            config_override: Some(&cfg),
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
        other => panic!("expected Switched to Codex reserve, got {other:?}"),
    }
    let history = service
        .list_agent_fallback_history("exec-switch-1")
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].from_backend, CliBackend::Claude);
    assert_eq!(history[0].to_backend, CliBackend::Codex);
    assert_eq!(history[0].to_model, "gpt-5.4");
}

#[test]
fn fallback_never_triggers_on_timeout_turns_tokens_or_non_quota_faults() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_797_340_000);
    let (service, project_id) = service_with_clock(dir.path(), clock);

    let cfg = AgentFallbackConfigV1 {
        enabled: true,
        reserves: vec![AgentFallbackReserveV1 {
            backend: "codex".into(),
            model: "gpt-5.4".into(),
        }],
    };
    for trigger in [
        FallbackTrigger::Timeout,
        FallbackTrigger::TurnsExceeded,
        FallbackTrigger::TokensExceeded,
        FallbackTrigger::ProcessFailed,
        FallbackTrigger::ContextFull,
        FallbackTrigger::AuthExpired,
        FallbackTrigger::PermissionDenied,
    ] {
        let eval = service
            .evaluate_agent_fallback(FallbackRequest {
                project_id: &project_id,
                pipeline_id: DEFAULT_PIPELINE_ID,
                execution_id: "exec-n43",
                agent_id: "code",
                current_backend: CliBackend::Claude,
                current_model: Some("claude-sonnet-4-6"),
                trigger,
                reset_at: None,
                auto_resume: false,
                config_override: Some(&cfg),
                permitted_switch_account_ids: None,
            })
            .unwrap();
        assert!(
            matches!(eval, FallbackEvaluation::AlertOnly { .. }),
            "N43 forbids automatic fallback on {trigger:?}"
        );
    }
    assert!(
        service
            .list_agent_fallback_history("exec-n43")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn auth_401_third_attempt_names_account_as_expired_login_while_403_is_permission_denied() {
    assert_eq!(
        classify_auth_failure(CliBackend::Claude, "Work", 401, 1),
        AuthFailureClassification::TransientUnauthorized { attempt: 1 }
    );
    assert_eq!(
        classify_auth_failure(CliBackend::Claude, "Work", 401, 2),
        AuthFailureClassification::TransientUnauthorized { attempt: 2 }
    );
    match classify_auth_failure(CliBackend::Claude, "Work", 401, 3) {
        AuthFailureClassification::ExpiredLogin {
            backend,
            account_label,
            message,
        } => {
            assert_eq!(backend, CliBackend::Claude);
            assert_eq!(account_label, "Work");
            assert!(message.contains("Login expired"));
            assert!(message.contains("Work"));
        }
        other => panic!("expected ExpiredLogin on 3rd 401, got {other:?}"),
    }
    match classify_auth_failure(CliBackend::Claude, "Work", 403, 1) {
        AuthFailureClassification::PermissionDenied {
            backend,
            account_label,
            message,
        } => {
            assert_eq!(backend, CliBackend::Claude);
            assert_eq!(account_label, "Work");
            assert!(message.contains("denied permission"));
            assert!(message.contains("403"));
        }
        other => panic!("expected PermissionDenied on 403, got {other:?}"),
    }
}

#[test]
fn compaction_recording_stores_english_event_line_and_continues() {
    let dir = tempfile::tempdir().unwrap();
    let clock = ManualTestClock::new(1_797_340_000);
    let (service, _project_id) = service_with_clock(dir.path(), clock);

    let at = Utc
        .with_ymd_and_hms(2026, 12, 15, 14, 32, 0)
        .single()
        .unwrap();
    let line = service
        .record_context_compaction(
            "exec-compact-1",
            Some("run-1"),
            "Code",
            CliBackend::Claude,
            at,
        )
        .unwrap();
    assert_eq!(line, "The agent Code compacted its context at 14:32");

    let stored = service.list_context_compactions("exec-compact-1").unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0].display_text,
        "The agent Code compacted its context at 14:32"
    );
}

struct AlwaysNoHeadroomExecutor;
impl QuotaResumeExecutor for AlwaysNoHeadroomExecutor {
    fn dispatch_resume(
        &self,
        _record: &QuotaWaitRecord,
        _mode: QuotaResumeMode,
    ) -> Result<QuotaResumeStepOutcome, QuotaResumeItemError> {
        Ok(QuotaResumeStepOutcome::StillNoHeadroom {
            detail: "account still at 100%".to_owned(),
        })
    }
}

#[test]
fn batched_quota_resume_backoff_1_2_4_8_min_and_escalates_after_5_failures() {
    let dir = tempfile::tempdir().unwrap();
    let t0 = Utc
        .with_ymd_and_hms(2026, 12, 15, 15, 0, 0)
        .single()
        .unwrap();
    let clock = ManualTestClock::new(t0.timestamp());
    let (service, project_id) = service_with_clock(dir.path(), clock.clone());

    service
        .park_execution_for_quota(
            "exec-backoff",
            &project_id,
            CliBackend::Claude,
            PRIMARY_ACCOUNT_ID,
            None,
            AdmissionPriority::Developer,
            Some(t0),
            Some("5h"),
            true,
        )
        .unwrap();

    let cfg = QuotaResumeBatchConfig::default();
    let expected_backoffs = [1i64, 2, 4, 8];
    for (idx, expected_min) in expected_backoffs.iter().enumerate() {
        let rep = service
            .tick_quota_resume_batches(&AlwaysNoHeadroomExecutor, cfg)
            .unwrap();
        assert_eq!(rep.deferred_backoff, vec!["exec-backoff".to_owned()]);
        assert!(rep.escalated_needs_human.is_empty());
        let rows = service.list_quota_wait_states(Some(&project_id)).unwrap();
        assert_eq!(rows[0].status, QuotaWaitStatus::Waiting);
        assert_eq!(rows[0].consecutive_failed_resumes, (idx + 1) as u32);
        let expected_next = (clock.now() + ChronoDuration::minutes(*expected_min)).to_rfc3339();
        assert_eq!(
            rows[0].next_attempt_at.as_deref(),
            Some(expected_next.as_str())
        );
        clock.advance_mins(*expected_min);
    }

    // 5th consecutive failure stops automatic resume and calls the developer (`I25`).
    let final_rep = service
        .tick_quota_resume_batches(&AlwaysNoHeadroomExecutor, cfg)
        .unwrap();
    assert_eq!(
        final_rep.escalated_needs_human,
        vec!["exec-backoff".to_owned()]
    );
    let rows = service.list_quota_wait_states(Some(&project_id)).unwrap();
    assert_eq!(rows[0].status, QuotaWaitStatus::NeedsHuman);
    assert_eq!(rows[0].consecutive_failed_resumes, 5);
    assert!(
        rows[0]
            .last_error
            .as_deref()
            .unwrap_or_default()
            .contains("Developer action required")
    );
}

struct PoisonFirstExecutor {
    poisoned_id: String,
    resumed: Mutex<Vec<(String, QuotaResumeMode)>>,
}
impl QuotaResumeExecutor for PoisonFirstExecutor {
    fn dispatch_resume(
        &self,
        record: &QuotaWaitRecord,
        mode: QuotaResumeMode,
    ) -> Result<QuotaResumeStepOutcome, QuotaResumeItemError> {
        if record.execution_id == self.poisoned_id {
            return Err(QuotaResumeItemError::Poisoned(
                "corrupted session metadata".to_owned(),
            ));
        }
        self.resumed
            .lock()
            .unwrap()
            .push((record.execution_id.clone(), mode));
        Ok(QuotaResumeStepOutcome::Dispatched)
    }
}

#[test]
fn batched_quota_resume_isolates_poisoned_item_without_halting_healthy_batch() {
    let dir = tempfile::tempdir().unwrap();
    let t0 = Utc
        .with_ymd_and_hms(2026, 12, 15, 15, 0, 0)
        .single()
        .unwrap();
    let clock = ManualTestClock::new(t0.timestamp());
    let (service, project_id) = service_with_clock(dir.path(), clock.clone());

    // Poisoned item has highest priority, followed by two healthy items.
    service
        .park_execution_for_quota(
            "exec-poisoned",
            &project_id,
            CliBackend::Claude,
            PRIMARY_ACCOUNT_ID,
            None,
            AdmissionPriority::Viewing,
            Some(t0),
            Some("5h"),
            true,
        )
        .unwrap();
    clock.advance_secs(1);
    service
        .park_execution_for_quota(
            "exec-healthy-1",
            &project_id,
            CliBackend::Opencode,
            PRIMARY_ACCOUNT_ID,
            Some("sess-oc-1"),
            AdmissionPriority::Developer,
            Some(t0),
            Some("5h"),
            true,
        )
        .unwrap();
    clock.advance_secs(1);
    service
        .park_execution_for_quota(
            "exec-healthy-2",
            &project_id,
            CliBackend::Claude,
            PRIMARY_ACCOUNT_ID,
            Some("sess-cl-1"),
            AdmissionPriority::Background,
            Some(t0),
            Some("5h"),
            true,
        )
        .unwrap();

    let executor = PoisonFirstExecutor {
        poisoned_id: "exec-poisoned".to_owned(),
        resumed: Mutex::new(Vec::new()),
    };
    let report = service
        .tick_quota_resume_batches(&executor, QuotaResumeBatchConfig::default())
        .unwrap();

    // Poisoned item isolated; BOTH healthy items dispatched in the same batch!
    assert_eq!(report.poisoned, vec!["exec-poisoned".to_owned()]);
    assert_eq!(report.dispatched.len(), 2);
    // OpenCode resumes via saved session (`ResumeSession`), Claude restarts step (`RestartStep`, F28-Q29).
    assert_eq!(report.dispatched[0].execution_id, "exec-healthy-1");
    assert_eq!(
        report.dispatched[0].mode,
        QuotaResumeMode::ResumeSession {
            session_id: "sess-oc-1".to_owned()
        }
    );
    assert_eq!(report.dispatched[1].execution_id, "exec-healthy-2");
    assert_eq!(report.dispatched[1].mode, QuotaResumeMode::RestartStep);

    let states = service.list_quota_wait_states(Some(&project_id)).unwrap();
    let poisoned = states
        .iter()
        .find(|s| s.execution_id == "exec-poisoned")
        .unwrap();
    assert_eq!(poisoned.status, QuotaWaitStatus::Poisoned);
    assert!(service.admission_wait_reason("exec-poisoned").is_some());
}

#[test]
fn batched_quota_resume_respects_10s_interval_between_batches() {
    let dir = tempfile::tempdir().unwrap();
    let t0 = Utc
        .with_ymd_and_hms(2026, 12, 15, 15, 0, 0)
        .single()
        .unwrap();
    let clock = ManualTestClock::new(t0.timestamp());
    let (service, project_id) = service_with_clock(dir.path(), clock.clone());

    for i in 0..4 {
        service
            .park_execution_for_quota(
                &format!("exec-{i}"),
                &project_id,
                CliBackend::Claude,
                PRIMARY_ACCOUNT_ID,
                None,
                AdmissionPriority::Background,
                Some(t0),
                Some("5h"),
                true,
            )
            .unwrap();
        clock.advance_secs(1);
    }
    let executor = PoisonFirstExecutor {
        poisoned_id: "none".to_owned(),
        resumed: Mutex::new(Vec::new()),
    };
    let cfg = QuotaResumeBatchConfig {
        batch_size: 2,
        batch_interval: Duration::from_secs(10),
        ..Default::default()
    };
    let b1 = service.tick_quota_resume_batches(&executor, cfg).unwrap();
    assert_eq!(b1.dispatched.len(), 2);
    assert_eq!(b1.remaining_waiting, 2);

    // 5 seconds later: still inside 10s pacing window -> 0 dispatched.
    clock.advance_secs(5);
    let too_early = service.tick_quota_resume_batches(&executor, cfg).unwrap();
    assert!(too_early.dispatched.is_empty());
    assert_eq!(too_early.remaining_waiting, 2);

    // 5 more seconds (total 10s): next batch of 2 dispatches cleanly.
    clock.advance_secs(5);
    let b2 = service.tick_quota_resume_batches(&executor, cfg).unwrap();
    assert_eq!(b2.dispatched.len(), 2);
    assert_eq!(b2.remaining_waiting, 0);
}
