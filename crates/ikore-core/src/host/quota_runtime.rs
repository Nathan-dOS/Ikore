//! Per-account quota admission, batched quota-reset resumption, 401x3 vs 403 auth
//! classification, and context compaction history (`I25`, `I26`, `I29`, `I32`,
//! `N55`, `N105`, `N106`, `N109`, `N112`, `F28-Q29`, `F28-Q31`).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use ikore_contracts::AgentRole;
use ikore_terminal::{CliBackend, CliFailureDetails, resume_capability};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::accounts::PRIMARY_ACCOUNT_ID;
use super::admission::{AdmissionPriority, AdmissionWarning, QuotaAdmissionOutcome, WaitReason};
use super::fallback::{FallbackEvaluation, FallbackRequest, FallbackTrigger, QuotaFailureAlert};
use crate::orchestration::{ContextPackageV1, ContextShrinkResult, shrink_context_package};
use crate::persistence_service::{
    CliFallbackDecision, Job, PersistenceService, PersistenceServiceError as Error,
    PulsationStatus, ResolveCliFallbackRequest,
};

const QUOTA_PARKED_AVAILABLE_AT: &str = "9999-12-31T23:59:59Z";

pub(crate) fn cli_alert_setting_key(execution_id: &str) -> String {
    format!("host.cli_alert.{execution_id}")
}

pub(crate) fn stage_context_package_key(pulsation_id: &str) -> String {
    format!("stage.context_package.{pulsation_id}")
}

pub(crate) fn stage_shrunk_context_package_key(pulsation_id: &str) -> String {
    format!("stage.shrunk_context_package.{pulsation_id}")
}

pub(crate) fn stage_resume_session_key(pulsation_id: &str) -> String {
    format!("stage.resume_session.{pulsation_id}")
}

/// Default pipeline identifier used for the built-in pulsation pipeline (`I26`).
pub const DEFAULT_PIPELINE_ID: &str = "default";

/// Normalized per-account quota usage snapshot returned by [`QuotaUsageProvider`].
#[derive(Debug, Clone, PartialEq)]
pub enum AccountQuotaReading {
    Known {
        used_percent: f64,
        window: Option<String>,
        resets_at: Option<DateTime<Utc>>,
    },
    Unknown {
        reason: String,
    },
}

/// Pluggable quota meter source per `(CliBackend, account_id)` (`I26`, `I27`).
///
/// Production wires [`Adr028QuotaUsageProvider`] backed by ADR-028's `QuotaMeter`;
/// unit and integration tests inject [`InMemoryQuotaUsageProvider`] without touching
/// real credentials or network endpoints (`AGENTS.md`).
pub trait QuotaUsageProvider: Send + Sync {
    fn reading(&self, backend: CliBackend, account_id: &str) -> AccountQuotaReading;
}

/// Production bridge reading ADR-028's [`ikore_terminal::quota::QuotaMeter`] cached state.
pub struct Adr028QuotaUsageProvider {
    meter: Arc<ikore_terminal::quota::QuotaMeter>,
}

impl Adr028QuotaUsageProvider {
    #[must_use]
    pub fn new(meter: Arc<ikore_terminal::quota::QuotaMeter>) -> Self {
        Self { meter }
    }
}

impl QuotaUsageProvider for Adr028QuotaUsageProvider {
    fn reading(&self, backend: CliBackend, account_id: &str) -> AccountQuotaReading {
        // ADR-028 currently caches primary-account snapshots by backend; extra accounts
        // report Unknown until their dedicated meter channel is observed (`F28-Q31`).
        if account_id != PRIMARY_ACCOUNT_ID {
            return AccountQuotaReading::Unknown {
                reason: "quota unknown for extra account".to_owned(),
            };
        }
        let overview = self.meter.overview();
        if let Some(window) = overview
            .backend(backend)
            .and_then(|item| item.tightest(overview.checked_at))
        {
            return AccountQuotaReading::Known {
                used_percent: window.used_percent,
                window: Some(window.label()),
                resets_at: window.resets_at,
            };
        }
        AccountQuotaReading::Unknown {
            reason: "quota unknown".to_owned(),
        }
    }
}

/// Deterministic in-memory quota provider for fixture/unit/integration tests.
#[derive(Default)]
pub struct InMemoryQuotaUsageProvider {
    readings: Mutex<HashMap<(CliBackend, String), AccountQuotaReading>>,
}

impl InMemoryQuotaUsageProvider {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_known(
        &self,
        backend: CliBackend,
        account_id: impl Into<String>,
        used_percent: f64,
        window: Option<String>,
        resets_at: Option<DateTime<Utc>>,
    ) {
        self.readings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                (backend, account_id.into()),
                AccountQuotaReading::Known {
                    used_percent,
                    window,
                    resets_at,
                },
            );
    }

    pub fn set_unknown(
        &self,
        backend: CliBackend,
        account_id: impl Into<String>,
        reason: impl Into<String>,
    ) {
        self.readings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(
                (backend, account_id.into()),
                AccountQuotaReading::Unknown {
                    reason: reason.into(),
                },
            );
    }
}

impl QuotaUsageProvider for InMemoryQuotaUsageProvider {
    fn reading(&self, backend: CliBackend, account_id: &str) -> AccountQuotaReading {
        self.readings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&(backend, account_id.to_owned()))
            .cloned()
            .unwrap_or_else(|| AccountQuotaReading::Unknown {
                reason: "quota unknown".to_owned(),
            })
    }
}

/// Default production quota admission check executed directly inside [`PersistenceService::admit_execution_in_tx`]
/// using the caller's open SQLite connection (zero nested connection lease, zero `Arc` cycle).
impl PersistenceService {
    /// Single-source-of-truth CLI backend resolution for a stage or canonical role (`G1`).
    ///
    /// Matches dispatch precedence in `TerminalService::execute_llm_sky_turn`:
    /// 1. Per-pulsation `pulse_execution_overrides` (`api_direct` -> `None`, `cli_process` -> `backend`).
    /// 2. Per-project `cli_agent_configs` (`cli_process` -> `backend`, otherwise `None`).
    pub(crate) fn resolve_role_cli_backend_in_tx(
        db: &rusqlite::Connection,
        project_id: &str,
        pulsation_id: Option<&str>,
        role: AgentRole,
    ) -> Option<CliBackend> {
        if let Some(pulsation_id) = pulsation_id {
            let override_row: Option<(String, Option<String>)> = db
                .query_row(
                    "SELECT execution_mode, backend FROM pulse_execution_overrides
                     WHERE pulsation_id=?1 AND agent_role=?2",
                    params![pulsation_id, role.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .ok()
                .flatten();
            if let Some((mode, backend)) = override_row {
                return if mode == "cli_process" {
                    backend.as_deref().and_then(CliBackend::parse)
                } else {
                    None
                };
            }
        }
        let configured: Option<(String, String)> = db
            .query_row(
                "SELECT execution_mode, backend FROM cli_agent_configs
                 WHERE project_id=?1 AND agent_role=?2",
                params![project_id, role.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        configured.and_then(|(mode, backend)| {
            (mode == "cli_process")
                .then(|| CliBackend::parse(&backend))
                .flatten()
        })
    }

    /// Resolves the CLI backend for any `jobs` row before admission (`G1`).
    /// Returns `None` for non-CLI host work (e.g. `prepare_context`, `brownfield_map`) or API-direct stages.
    pub(crate) fn resolve_job_cli_backend_in_tx(
        db: &rusqlite::Connection,
        project_id: &str,
        pulsation_id: Option<&str>,
        job_kind: &str,
    ) -> Option<CliBackend> {
        if let Some(stage) = Self::stage_from_job_kind(job_kind) {
            let role = AgentRole::for_stage(stage.as_db_value());
            return Self::resolve_role_cli_backend_in_tx(db, project_id, pulsation_id, role);
        }
        if job_kind == "learning_report" {
            return Self::resolve_role_cli_backend_in_tx(
                db,
                project_id,
                pulsation_id,
                AgentRole::LearningAgent,
            );
        }
        None
    }

    /// Resolves the CLI backend for a custom pipeline step before admission (`G1`).
    pub(crate) fn resolve_custom_step_cli_backend_in_tx(
        db: &rusqlite::Connection,
        project_id: &str,
        definition_json: &str,
        step_index: u32,
    ) -> Option<CliBackend> {
        let definition = crate::custom_pipelines::parse_definition(definition_json).ok()?;
        let step = definition.steps.get(usize::try_from(step_index).ok()?)?;
        match step {
            ikore_contracts::custom_pipeline::PipelineStep::Agent(agent_step) => {
                if agent_step.agent.transport
                    == ikore_contracts::custom_pipeline::StepTransport::Cli
                {
                    agent_step
                        .agent
                        .backend
                        .as_deref()
                        .and_then(CliBackend::parse)
                } else {
                    None
                }
            }
            ikore_contracts::custom_pipeline::PipelineStep::Canonical(canonical_step) => {
                Self::resolve_role_cli_backend_in_tx(
                    db,
                    project_id,
                    None,
                    canonical_step.role.to_agent_role(),
                )
            }
            ikore_contracts::custom_pipeline::PipelineStep::HostTool(_)
            | ikore_contracts::custom_pipeline::PipelineStep::Gate(_) => None,
        }
    }

    pub(crate) fn evaluate_host_quota_admission_in_tx(
        &self,
        db: &rusqlite::Connection,
        project_id: &str,
        execution_id: &str,
        priority: AdmissionPriority,
        backend: Option<CliBackend>,
        limit_percent: u8,
    ) -> QuotaAdmissionOutcome {
        let Some(backend) = backend else {
            return QuotaAdmissionOutcome::NotApplicable;
        };
        let Some(provider) = self.quota_usage_provider() else {
            return QuotaAdmissionOutcome::Allow;
        };
        let account_row: Option<(String, String)> = db
            .query_row(
                "SELECT p.account_id, COALESCE(a.label, p.account_id)
                 FROM project_cli_accounts p
                 LEFT JOIN cli_accounts a ON a.id = p.account_id
                 WHERE p.project_id=?1 AND p.backend=?2",
                params![project_id, backend.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let (account_id, account_label) = match account_row {
            Some((id, label)) if !id.trim().is_empty() && id != PRIMARY_ACCOUNT_ID => (id, label),
            _ => (PRIMARY_ACCOUNT_ID.to_owned(), "Primary".to_owned()),
        };

        let pipeline_id = self
            .execution_pipeline_id(execution_id)
            .or_else(|| {
                db.query_row(
                    "SELECT pipeline_id FROM custom_pipeline_runs WHERE id=?1",
                    [execution_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
            })
            .or_else(|| {
                // F28 3A: a repository pipeline execution answers with its own pipeline.
                db.query_row(
                    "SELECT pipeline_id FROM pipeline_executions WHERE id=?1",
                    [execution_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
            })
            .unwrap_or_else(|| DEFAULT_PIPELINE_ID.to_owned());
        // `mayExceedQuota` written in the repository definition the execution pinned (`N106`).
        let file_may_exceed = db
            .query_row(
                "SELECT COALESCE(json_extract(definition_json, '$.mayExceedQuota'), 0)
                   FROM pipeline_executions WHERE id=?1",
                [execution_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(0)
            != 0;
        let may_exceed = file_may_exceed || db
            .query_row(
                "SELECT may_exceed_quota FROM pipeline_quota_overrides WHERE project_id=?1 AND pipeline_id=?2",
                params![project_id, pipeline_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(0)
            != 0;

        evaluate_quota_admission(
            provider.reading(backend, &account_id),
            &account_label,
            priority,
            limit_percent,
            may_exceed,
        )
    }
}

/// Pure policy function evaluating per-account quota admission (`I26`, `N106`, `F28-Q31`).
#[must_use]
pub fn evaluate_quota_admission(
    reading: AccountQuotaReading,
    account_label: &str,
    priority: AdmissionPriority,
    limit_percent: u8,
    may_exceed_quota: bool,
) -> QuotaAdmissionOutcome {
    match reading {
        AccountQuotaReading::Unknown { .. } => {
            // F28-Q31: unknown meter state never blocks admission; annotate explicitly.
            QuotaAdmissionOutcome::AllowWithWarning(AdmissionWarning::QuotaUnknown {
                account: account_label.to_owned(),
            })
        }
        AccountQuotaReading::Known { used_percent, .. } => {
            let clamped_used = used_percent.round().clamp(0.0, 100.0) as u8;
            // N106: at 100%, any pipeline may use quota all the way until truly exhausted (100%).
            let exceeds = if limit_percent >= 100 {
                used_percent >= 100.0
            } else {
                used_percent >= f64::from(limit_percent)
            };
            if !exceeds || may_exceed_quota {
                return QuotaAdmissionOutcome::Allow;
            }
            match priority {
                AdmissionPriority::Background => {
                    QuotaAdmissionOutcome::Wait(WaitReason::QuotaLimit {
                        account: account_label.to_owned(),
                        used_percent: clamped_used,
                    })
                }
                AdmissionPriority::Developer | AdmissionPriority::Viewing => {
                    QuotaAdmissionOutcome::AllowWithWarning(
                        AdmissionWarning::QuotaLimitApproaching {
                            account: account_label.to_owned(),
                            used_percent: clamped_used,
                            limit_percent,
                        },
                    )
                }
            }
        }
    }
}

/// Exact English wait-state wording required by `I25` / `N105`:
/// - automatic resume with known reset -> `"Continues at HH:MM"`
/// - developer-dependent resume with known reset -> `"May continue at HH:MM"`
/// - missing reset timestamp -> `"Reset time unknown"`
#[must_use]
pub fn format_quota_wait_status(reset_at: Option<DateTime<Utc>>, auto_resume: bool) -> String {
    match (reset_at, auto_resume) {
        (Some(dt), true) => format!("Continues at {}", dt.format("%H:%M")),
        (Some(dt), false) => format!("May continue at {}", dt.format("%H:%M")),
        (None, _) => "Reset time unknown".to_owned(),
    }
}

/// Persisted status of one quota-waiting execution (`I25`, `N105`, Lesson 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaWaitStatus {
    Waiting,
    Resumed,
    NeedsHuman,
    Poisoned,
    Cancelled,
}

impl QuotaWaitStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Resumed => "resumed",
            Self::NeedsHuman => "needs_human",
            Self::Poisoned => "poisoned",
            Self::Cancelled => "cancelled",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value {
            "resumed" => Self::Resumed,
            "needs_human" => Self::NeedsHuman,
            "poisoned" => Self::Poisoned,
            "cancelled" => Self::Cancelled,
            _ => Self::Waiting,
        }
    }
}

/// Read-model view of a quota-waiting execution surfaced in [`crate::persistence_service::PulsationRuntimeSnapshot`]
/// (`I25`, `N55`, `G2`, `F28-Q35`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWaitSnapshot {
    pub record: QuotaWaitRecord,
    pub account_label: String,
    /// Immediate non-blocking alert (`N55`) with `"wait until T"` preselected (`record.auto_resume`),
    /// listing project-filtered reserves first (marking `shares_exhausted_quota`) and human-only
    /// `"Switch to account X"` options (`G3`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alert: Option<QuotaFailureAlert>,
}

/// Typed non-quota CLI alerts requiring developer action (`I29`, `N109`, `G3`, `F28-Q35`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CliFailureAlert {
    AuthExpired {
        execution_id: String,
        backend: CliBackend,
        account_id: String,
        account_label: String,
        attempts: u32,
        message: String,
    },
    PermissionDenied {
        execution_id: String,
        backend: CliBackend,
        account_id: String,
        account_label: String,
        message: String,
    },
    ContextFull {
        execution_id: String,
        backend: CliBackend,
        message: String,
        can_retry_with_smaller_context: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        irreducible_reason: Option<String>,
    },
}

/// Outcome of the developer clicking `"Retry with smaller context"` (`I29`, `N109`, `G3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RetrySmallerContextOutcome {
    Requeued {
        previous_chars: usize,
        new_chars: usize,
        previous_hash: String,
        new_hash: String,
        removed_items: Vec<String>,
    },
    Irreducible {
        chars: usize,
        hash: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWaitRecord {
    pub execution_id: String,
    pub project_id: String,
    pub backend: CliBackend,
    pub account_id: String,
    pub session_id: Option<String>,
    pub priority: AdmissionPriority,
    pub waiting_quota_until: Option<String>,
    pub quota_window: Option<String>,
    pub auto_resume: bool,
    pub consecutive_failed_resumes: u32,
    pub next_attempt_at: Option<String>,
    pub status: QuotaWaitStatus,
    pub last_error: Option<String>,
    pub display_status: String,
    pub created_at: String,
}

/// How an execution resumes after a quota reset (`I25`, `N105`, `F28-Q29`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum QuotaResumeMode {
    /// Resumes the saved CLI session directly (`--resume` / `--session`).
    ResumeSession { session_id: String },
    /// Restarts the agent step cleanly when pipeline sessions are not persisted (`F28-Q29`).
    RestartStep,
}

/// Tunable parameters for batched quota-reset resumption (`I25`, `N105`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaResumeBatchConfig {
    pub batch_size: usize,
    pub batch_interval: Duration,
    pub backoff_minutes: [u64; 4],
    pub max_consecutive_failed_resumes: u32,
}

impl Default for QuotaResumeBatchConfig {
    fn default() -> Self {
        Self {
            batch_size: 2,
            batch_interval: Duration::from_secs(10),
            backoff_minutes: [1, 2, 4, 8],
            max_consecutive_failed_resumes: 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuotaResumeStepOutcome {
    /// Execution resumed or restarted successfully.
    Dispatched,
    /// Account still lacks quota headroom; schedule exponential backoff (1, 2, 4, 8 min).
    StillNoHeadroom { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuotaResumeItemError {
    /// Item-specific corruption/invalid state: isolate this execution and keep batch running (Lesson 1).
    Poisoned(String),
    /// Host/storage infrastructure failure: abort the tick cleanly.
    Infrastructure(String),
}

/// Executor invoked by [`PersistenceService::tick_quota_resume_batches`] for each ready item.
pub trait QuotaResumeExecutor: Send + Sync {
    /// Defaults to the authoritative backend resume matrix (`F28-Q29`), overridable for fixture tests
    /// exercising both `ResumeSession` and `RestartStep`.
    fn can_resume_session(&self, backend: CliBackend) -> bool {
        resume_capability(backend).can_resume_pipeline_session
    }

    fn dispatch_resume(
        &self,
        record: &QuotaWaitRecord,
        mode: QuotaResumeMode,
    ) -> Result<QuotaResumeStepOutcome, QuotaResumeItemError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchedQuotaResume {
    pub execution_id: String,
    pub priority: AdmissionPriority,
    pub mode: QuotaResumeMode,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaResumeTickReport {
    pub dispatched: Vec<DispatchedQuotaResume>,
    pub deferred_backoff: Vec<String>,
    pub escalated_needs_human: Vec<String>,
    pub poisoned: Vec<String>,
    pub remaining_waiting: usize,
}

/// Auth failure distinction (`I29`, `N109`):
/// - 401 repeated on the 3rd attempt -> expired login naming the account (stops & alerts developer)
/// - 403 -> permission denied with distinct message (stops & alerts developer immediately)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthFailureClassification {
    TransientUnauthorized {
        attempt: u32,
    },
    ExpiredLogin {
        backend: CliBackend,
        account_label: String,
        message: String,
    },
    PermissionDenied {
        backend: CliBackend,
        account_label: String,
        message: String,
    },
}

#[must_use]
pub fn classify_auth_failure(
    backend: CliBackend,
    account_label: &str,
    http_status: u16,
    consecutive_401_attempts: u32,
) -> AuthFailureClassification {
    if http_status == 403 {
        return AuthFailureClassification::PermissionDenied {
            backend,
            account_label: account_label.to_owned(),
            message: format!(
                "{} (account {}) denied permission for this request (HTTP 403). Check account permissions before retrying.",
                backend.label(),
                account_label
            ),
        };
    }
    if consecutive_401_attempts >= 3 {
        return AuthFailureClassification::ExpiredLogin {
            backend,
            account_label: account_label.to_owned(),
            message: format!(
                "Login expired for {} (account {}). Sign in again before retrying.",
                backend.label(),
                account_label
            ),
        };
    }
    AuthFailureClassification::TransientUnauthorized {
        attempt: consecutive_401_attempts.max(1),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextCompactionRecord {
    pub id: i64,
    pub execution_id: String,
    pub run_id: Option<String>,
    pub agent_label: String,
    pub backend: CliBackend,
    pub compacted_at: String,
    pub display_text: String,
}

#[must_use]
pub fn format_compaction_event(agent_label: &str, compacted_at: DateTime<Utc>) -> String {
    format!(
        "The agent {} compacted its context at {}",
        agent_label.trim(),
        compacted_at.format("%H:%M")
    )
}

#[derive(Default)]
pub(crate) struct QuotaRuntimeState {
    pub usage_provider: Option<Arc<dyn QuotaUsageProvider>>,
    pub last_batch_dispatched_at: Option<DateTime<Utc>>,
    pub execution_pipelines: BTreeMap<String, String>,
    pub quota_alerts: HashMap<String, QuotaFailureAlert>,
}

impl PersistenceService {
    /// Installs or replaces the quota usage provider (`Adr028QuotaUsageProvider` in production,
    /// `InMemoryQuotaUsageProvider` in tests).
    pub fn set_quota_usage_provider(&self, provider: Option<Arc<dyn QuotaUsageProvider>>) {
        self.host
            .quota_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .usage_provider = provider;
    }

    #[must_use]
    pub fn quota_usage_provider(&self) -> Option<Arc<dyn QuotaUsageProvider>> {
        self.host
            .quota_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .usage_provider
            .clone()
    }

    /// Associates a running or queued execution with its pipeline id so `mayExceedQuota` resolves
    /// per pipeline (`I26`, `N106`). Defaults to [`DEFAULT_PIPELINE_ID`].
    pub fn register_execution_pipeline(&self, execution_id: &str, pipeline_id: &str) {
        self.host
            .quota_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .execution_pipelines
            .insert(execution_id.to_owned(), pipeline_id.to_owned());
    }

    #[must_use]
    pub fn execution_pipeline_id(&self, execution_id: &str) -> Option<String> {
        self.host
            .quota_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .execution_pipelines
            .get(execution_id)
            .cloned()
    }

    /// Sets the per-pipeline `"may exceed quota"` override (`I26`, `N106`).
    /// Applies to every pipeline, including [`DEFAULT_PIPELINE_ID`]; defaults to `false`.
    pub fn set_pipeline_may_exceed_quota(
        &self,
        project_id: &str,
        pipeline_id: &str,
        may_exceed: bool,
    ) -> Result<(), Error> {
        let db = self.connection()?;
        db.execute(
            "INSERT INTO pipeline_quota_overrides(project_id, pipeline_id, may_exceed_quota, updated_at)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(project_id, pipeline_id) DO UPDATE
               SET may_exceed_quota=excluded.may_exceed_quota, updated_at=excluded.updated_at",
            params![
                project_id,
                pipeline_id,
                i64::from(may_exceed),
                self.clock.now().to_rfc3339()
            ],
        )?;
        self.wake_scheduler();
        Ok(())
    }

    /// Reads whether `(project_id, pipeline_id)` is allowed to exceed the account quota limit (`I26`).
    pub fn pipeline_may_exceed_quota(
        &self,
        project_id: &str,
        pipeline_id: &str,
    ) -> Result<bool, Error> {
        let db = self.connection()?;
        let flag: Option<i64> = db
            .query_row(
                "SELECT may_exceed_quota FROM pipeline_quota_overrides WHERE project_id=?1 AND pipeline_id=?2",
                params![project_id, pipeline_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(flag.unwrap_or(0) != 0)
    }

    /// Parks an execution in visible `"waiting quota until T"` state (`I25`, `N105`).
    ///
    /// Preserves any existing `session_id` and **never releases** active file ownership leases (`N35`).
    #[allow(clippy::too_many_arguments)]
    pub fn park_execution_for_quota(
        &self,
        execution_id: &str,
        project_id: &str,
        backend: CliBackend,
        account_id: &str,
        session_id: Option<&str>,
        priority: AdmissionPriority,
        waiting_quota_until: Option<DateTime<Utc>>,
        quota_window: Option<&str>,
        auto_resume: bool,
    ) -> Result<QuotaWaitRecord, Error> {
        let now = self.clock.now();
        let now_iso = now.to_rfc3339();
        let until_iso = waiting_quota_until.map(|dt| dt.to_rfc3339());
        // G2: when reset timestamp is unknown and auto-resume is active, schedule the first
        // backoff probe (+1 min) so the execution waits via backoff with "Reset time unknown".
        let next_attempt_iso = until_iso
            .clone()
            .or_else(|| auto_resume.then(|| (now + chrono::Duration::minutes(1)).to_rfc3339()));
        let priority_str = priority_to_str(priority);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO quota_wait_states(
                execution_id, project_id, backend, account_id, session_id, priority,
                waiting_quota_until, quota_window, auto_resume, consecutive_failed_resumes,
                next_attempt_at, status, last_error, created_at, updated_at
             ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, ?10, 'waiting', NULL, ?11, ?11)
             ON CONFLICT(execution_id) DO UPDATE SET
                backend=excluded.backend,
                account_id=excluded.account_id,
                session_id=COALESCE(excluded.session_id, quota_wait_states.session_id),
                priority=excluded.priority,
                waiting_quota_until=excluded.waiting_quota_until,
                quota_window=excluded.quota_window,
                auto_resume=excluded.auto_resume,
                consecutive_failed_resumes=0,
                next_attempt_at=excluded.next_attempt_at,
                status='waiting',
                last_error=NULL,
                updated_at=excluded.updated_at",
            params![
                execution_id,
                project_id,
                backend.as_str(),
                account_id,
                session_id,
                priority_str,
                until_iso,
                quota_window,
                i64::from(auto_resume),
                next_attempt_iso,
                now_iso
            ],
        )?;
        let display_status = format_quota_wait_status(waiting_quota_until, auto_resume);
        let _ = super::timeline::append_host_event_in_tx(
            &tx,
            &super::timeline::TimelineEventInput {
                execution_id: execution_id.to_owned(),
                run_id: format!("host-quota:{execution_id}"),
                project_id: project_id.to_owned(),
                agent_id: super::agent_names::coerce_agent_id("host-quota"),
                agent_label_at_event: Some("Host".to_owned()),
                sequence: 0,
                kind: super::timeline::TimelineEventKind::QuotaWait,
                occurred_at: now_iso.clone(),
                tokens: super::timeline::TimelineTokenUsage::default(),
                summary: format!(
                    "Waiting on {} ({account_id}) quota: {display_status}",
                    backend.label()
                ),
                payload: serde_json::json!({
                    "source": "host_quota_wait",
                    "backend": backend.as_str(),
                    "accountId": account_id,
                    "sessionId": session_id,
                    "waitingQuotaUntil": until_iso,
                    "quotaWindow": quota_window,
                    "autoResume": auto_resume,
                    "displayStatus": display_status,
                }),
                identifiers: vec![backend.as_str().to_owned(), account_id.to_owned()],
            },
        )?;
        tx.commit()?;
        self.record_wait_reason(
            execution_id,
            WaitReason::QuotaLimit {
                account: account_id.to_owned(),
                used_percent: 100,
            },
        );
        Ok(QuotaWaitRecord {
            execution_id: execution_id.to_owned(),
            project_id: project_id.to_owned(),
            backend,
            account_id: account_id.to_owned(),
            session_id: session_id.map(str::to_owned),
            priority,
            waiting_quota_until: until_iso,
            quota_window: quota_window.map(str::to_owned),
            auto_resume,
            consecutive_failed_resumes: 0,
            next_attempt_at: next_attempt_iso,
            status: QuotaWaitStatus::Waiting,
            last_error: None,
            display_status,
            created_at: now_iso,
        })
    }

    /// Lists persisted quota wait records ordered by scheduling priority (`Viewing > Developer > Background`).
    pub fn list_quota_wait_states(
        &self,
        project_id: Option<&str>,
    ) -> Result<Vec<QuotaWaitRecord>, Error> {
        let db = self.connection()?;
        let sql = if project_id.is_some() {
            "SELECT execution_id, project_id, backend, account_id, session_id, priority,
                    waiting_quota_until, quota_window, auto_resume, consecutive_failed_resumes,
                    next_attempt_at, status, last_error, created_at
             FROM quota_wait_states
             WHERE project_id=?1
             ORDER BY
               CASE priority WHEN 'viewing' THEN 0 WHEN 'developer' THEN 1 ELSE 2 END ASC,
               created_at ASC,
               execution_id ASC"
        } else {
            "SELECT execution_id, project_id, backend, account_id, session_id, priority,
                    waiting_quota_until, quota_window, auto_resume, consecutive_failed_resumes,
                    next_attempt_at, status, last_error, created_at
             FROM quota_wait_states
             ORDER BY
               CASE priority WHEN 'viewing' THEN 0 WHEN 'developer' THEN 1 ELSE 2 END ASC,
               created_at ASC,
               execution_id ASC"
        };
        let mut stmt = db.prepare(sql)?;
        let rows = if let Some(pid) = project_id {
            stmt.query_map([pid], map_quota_wait_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            stmt.query_map([], map_quota_wait_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(rows)
    }

    /// Runs one deterministic quota-resume scheduler tick using the injected [`Clock`] (`I25`, `N105`).
    ///
    /// Guarantees:
    /// - Dispatches at most `config.batch_size` (2) executions every `config.batch_interval` (10 s).
    /// - Strictly respects `2A` priority (`Viewing > Developer > Background`), then `created_at`.
    /// - When headroom is still absent, applies exponential backoff (`1, 2, 4, 8 min`) and escalates
    ///   to `needs_human` after `config.max_consecutive_failed_resumes` (5) consecutive failed attempts.
    /// - Lesson 1: a poisoned execution is marked `poisoned` without halting the rest of the batch.
    pub fn tick_quota_resume_batches(
        &self,
        executor: &dyn QuotaResumeExecutor,
        config: QuotaResumeBatchConfig,
    ) -> Result<QuotaResumeTickReport, Error> {
        let now = self.clock.now();
        let batch_size = config.batch_size.max(1);
        let interval = chrono::Duration::from_std(config.batch_interval)
            .unwrap_or_else(|_| chrono::Duration::seconds(10));

        let last_dispatched = self
            .host
            .quota_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_batch_dispatched_at;
        let all = self.list_quota_wait_states(None)?;
        let waiting_total = all
            .iter()
            .filter(|r| r.status == QuotaWaitStatus::Waiting)
            .count();

        if let Some(last) = last_dispatched
            && now.signed_duration_since(last) < interval
        {
            return Ok(QuotaResumeTickReport {
                remaining_waiting: waiting_total,
                ..Default::default()
            });
        }

        let due: Vec<QuotaWaitRecord> = all
            .into_iter()
            .filter(|record| {
                record.status == QuotaWaitStatus::Waiting
                    && record.auto_resume
                    && is_due_at(record, now)
            })
            .collect();

        let mut report = QuotaResumeTickReport::default();
        let mut dispatched_this_tick = 0usize;

        for record in due {
            if dispatched_this_tick >= batch_size {
                break;
            }
            let mode = if executor.can_resume_session(record.backend)
                && let Some(session_id) = record.session_id.clone()
            {
                QuotaResumeMode::ResumeSession { session_id }
            } else {
                QuotaResumeMode::RestartStep
            };
            match executor.dispatch_resume(&record, mode.clone()) {
                Ok(QuotaResumeStepOutcome::Dispatched) => {
                    let db = self.connection()?;
                    db.execute(
                        "UPDATE quota_wait_states
                         SET status='resumed', last_error=NULL, updated_at=?2
                         WHERE execution_id=?1",
                        params![record.execution_id, now.to_rfc3339()],
                    )?;
                    self.clear_execution_admission_state(&record.execution_id);
                    report.dispatched.push(DispatchedQuotaResume {
                        execution_id: record.execution_id,
                        priority: record.priority,
                        mode,
                    });
                    dispatched_this_tick += 1;
                }
                Ok(QuotaResumeStepOutcome::StillNoHeadroom { detail }) => {
                    let failures = record.consecutive_failed_resumes.saturating_add(1);
                    let db = self.connection()?;
                    if failures >= config.max_consecutive_failed_resumes {
                        let human_msg = format!(
                            "Stopped automatic quota resume after {failures} attempts without headroom ({detail}). Developer action required."
                        );
                        db.execute(
                            "UPDATE quota_wait_states
                             SET status='needs_human',
                                 consecutive_failed_resumes=?2,
                                 last_error=?3,
                                 updated_at=?4
                             WHERE execution_id=?1",
                            params![
                                record.execution_id,
                                i64::from(failures),
                                human_msg,
                                now.to_rfc3339()
                            ],
                        )?;
                        let _ = db.execute(
                            "INSERT INTO pulse_events(id,pulsation_id,event_type,message,created_at)
                             SELECT ?1, id, 'quota_resume_needs_human', ?3, ?4
                             FROM pulsations WHERE id=?2",
                            params![
                                Uuid::new_v4().to_string(),
                                record.execution_id,
                                human_msg,
                                now.to_rfc3339()
                            ],
                        );
                        report.escalated_needs_human.push(record.execution_id);
                    } else {
                        let idx = usize::try_from(failures.saturating_sub(1))
                            .unwrap_or(0)
                            .min(config.backoff_minutes.len().saturating_sub(1));
                        let backoff_mins = config.backoff_minutes[idx];
                        let next_at = now + chrono::Duration::minutes(backoff_mins as i64);
                        db.execute(
                            "UPDATE quota_wait_states
                             SET consecutive_failed_resumes=?2,
                                 next_attempt_at=?3,
                                 last_error=?4,
                                 updated_at=?5
                             WHERE execution_id=?1",
                            params![
                                record.execution_id,
                                i64::from(failures),
                                next_at.to_rfc3339(),
                                detail,
                                now.to_rfc3339()
                            ],
                        )?;
                        report.deferred_backoff.push(record.execution_id);
                    }
                    dispatched_this_tick += 1;
                }
                Err(QuotaResumeItemError::Poisoned(detail)) => {
                    // Lesson 1: isolate the poisoned item and keep resuming healthy executions.
                    let db = self.connection()?;
                    db.execute(
                        "UPDATE quota_wait_states
                         SET status='poisoned', last_error=?2, updated_at=?3
                         WHERE execution_id=?1",
                        params![record.execution_id, detail, now.to_rfc3339()],
                    )?;
                    self.record_wait_reason(
                        &record.execution_id,
                        WaitReason::PoisonedState { detail },
                    );
                    report.poisoned.push(record.execution_id);
                }
                Err(QuotaResumeItemError::Infrastructure(err)) => {
                    return Err(Error::Runtime(err));
                }
            }
        }

        if dispatched_this_tick > 0 {
            self.host
                .quota_runtime
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .last_batch_dispatched_at = Some(now);
        }
        report.remaining_waiting = self
            .list_quota_wait_states(None)?
            .into_iter()
            .filter(|r| r.status == QuotaWaitStatus::Waiting)
            .count();
        Ok(report)
    }

    /// Records a context compaction event emitted by a CLI stream (`I32`, `N112`).
    pub fn record_context_compaction(
        &self,
        execution_id: &str,
        run_id: Option<&str>,
        agent_label: &str,
        backend: CliBackend,
        compacted_at: DateTime<Utc>,
    ) -> Result<String, Error> {
        let display_text = format_compaction_event(agent_label, compacted_at);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO context_compaction_events(
                execution_id, run_id, agent_label, backend, compacted_at, display_text, created_at
             ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                execution_id,
                run_id,
                agent_label,
                backend.as_str(),
                compacted_at.to_rfc3339(),
                display_text,
                self.clock.now().to_rfc3339()
            ],
        )?;
        let resolved_project: String = run_id
            .and_then(|rid| {
                tx.query_row(
                    "SELECT project_id FROM terminal_runs WHERE id = ?1",
                    [rid],
                    |row| row.get::<_, String>(0),
                )
                .ok()
            })
            .unwrap_or_else(|| "host".to_owned());
        let _ = super::timeline::append_host_event_in_tx(
            &tx,
            &super::timeline::TimelineEventInput {
                execution_id: execution_id.to_owned(),
                run_id: run_id
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("host-compaction:{execution_id}")),
                project_id: resolved_project,
                agent_id: super::agent_names::coerce_agent_id(agent_label),
                agent_label_at_event: Some(agent_label.to_owned()),
                sequence: 0,
                kind: super::timeline::TimelineEventKind::Compaction,
                occurred_at: compacted_at.to_rfc3339(),
                tokens: super::timeline::TimelineTokenUsage::default(),
                summary: display_text.clone(),
                payload: serde_json::json!({
                    "source": "host_compaction",
                    "backend": backend.as_str(),
                    "agentLabel": agent_label,
                    "compactedAt": compacted_at.to_rfc3339(),
                }),
                identifiers: vec![backend.as_str().to_owned(), agent_label.to_owned()],
            },
        )?;
        tx.commit()?;
        Ok(display_text)
    }

    /// Lists recorded context compactions for an execution in chronological order (`I32`).
    pub fn list_context_compactions(
        &self,
        execution_id: &str,
    ) -> Result<Vec<ContextCompactionRecord>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT id, execution_id, run_id, agent_label, backend, compacted_at, display_text
             FROM context_compaction_events
             WHERE execution_id=?1
             ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map([execution_id], |row| {
                let backend_raw: String = row.get(4)?;
                Ok(ContextCompactionRecord {
                    id: row.get(0)?,
                    execution_id: row.get(1)?,
                    run_id: row.get(2)?,
                    agent_label: row.get(3)?,
                    backend: CliBackend::parse(&backend_raw).unwrap_or(CliBackend::Custom),
                    compacted_at: row.get(5)?,
                    display_text: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Production supervisor step that resumes due quota-waiting executions in batches of 2 every 10 s
    /// in `Viewing > Developer > Background` priority order (`G2`, `I25`, `N105`).
    pub fn step_quota_resume_batches(&self) -> Result<QuotaResumeTickReport, Error> {
        let executor = ProductionQuotaResumeExecutor::new(self.clone());
        let report =
            self.tick_quota_resume_batches(&executor, QuotaResumeBatchConfig::default())?;
        if !report.dispatched.is_empty() {
            self.wake_scheduler();
        }
        Ok(report)
    }

    /// Parks a running stage job into visible quota-wait state (`G2`, `I25`, `N55`, `N105`).
    ///
    /// - Releases the runtime slot when the caller returns `Ok(())`.
    /// - Keeps file ownership (`write_owners`) intact (`N35`).
    /// - Never opens a blocking `cli_fallback` checkpoint (`N55`).
    /// - Caches the typed [`QuotaFailureAlert`] carrying project-filtered reserves first (marking
    ///   `shares_exhausted_quota`) and human-only `"Switch to account X"` options (`G3`).
    pub(crate) fn park_stage_for_quota_wait(
        &self,
        job: &Job,
        agent_run_id: &str,
        details: Option<&CliFailureDetails>,
        alert_from_fallback: Option<QuotaFailureAlert>,
        resolved_backend: Option<CliBackend>,
    ) -> Result<QuotaWaitRecord, Error> {
        let pulsation_id = job.pulsation_id.as_deref().ok_or_else(|| {
            Error::Validation("Quota wait requested without a pulsation reference.".to_owned())
        })?;
        let stage = Self::stage_from_job_kind(&job.kind).ok_or_else(|| {
            Error::Validation("Quota wait requested on a non-stage job.".to_owned())
        })?;
        let role = AgentRole::for_stage(stage.as_db_value());

        let (project_id, origin_raw, backend, current_model, session_from_run) = {
            let db = self.connection()?;
            let project_id: String = db.query_row(
                "SELECT project_id FROM pulsations WHERE id=?1",
                [pulsation_id],
                |r| r.get(0),
            )?;
            let origin_raw: String = db
                .query_row(
                    "SELECT COALESCE(origin,'developer') FROM jobs WHERE id=?1",
                    [&job.id],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or_else(|| "developer".to_owned());
            let run_row: Option<(Option<String>, Option<String>, Option<String>)> = db
                .query_row(
                    "SELECT backend, model, native_session_id FROM terminal_runs
                     WHERE pulsation_id=?1 AND agent_role=?2
                     ORDER BY created_at DESC LIMIT 1",
                    params![pulsation_id, role.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let (run_backend, run_model, run_session) = run_row.unwrap_or((None, None, None));
            let backend = resolved_backend
                .or_else(|| details.and_then(|d| d.backend))
                .or_else(|| run_backend.as_deref().and_then(CliBackend::parse))
                .or_else(|| {
                    Self::resolve_role_cli_backend_in_tx(&db, &project_id, Some(pulsation_id), role)
                })
                .unwrap_or(CliBackend::Custom);
            (project_id, origin_raw, backend, run_model, run_session)
        };

        let account = self.resolve_project_cli_account(&project_id, backend)?;
        let origin = crate::host::policy::JobOrigin::parse_db_value(&origin_raw)
            .unwrap_or(crate::host::policy::JobOrigin::Developer);
        let policy = crate::host::policy::resolve_agent_runtime_policy(None, role.as_str());
        let is_viewing = self
            .viewing_execution()
            .as_deref()
            .is_some_and(|v| v == pulsation_id || v == job.id);
        let priority = AdmissionPriority::classify(origin, &policy, is_viewing);

        let waiting_quota_until = details
            .and_then(|d| d.quota_reset_at.as_deref())
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map(|dt| dt.with_timezone(&Utc));
        let quota_window = details.and_then(|d| d.quota_window.as_deref());
        let session_id = details
            .and_then(|d| d.session_id.as_deref())
            .or(session_from_run.as_deref());

        let record = self.park_execution_for_quota(
            pulsation_id,
            &project_id,
            backend,
            &account.account_id,
            session_id,
            priority,
            waiting_quota_until,
            quota_window,
            true,
        )?;

        let alert = match alert_from_fallback {
            Some(alert) => Some(alert),
            None => {
                let pipeline_id = self
                    .execution_pipeline_id(pulsation_id)
                    .unwrap_or_else(|| DEFAULT_PIPELINE_ID.to_owned());
                match self.evaluate_agent_fallback(FallbackRequest {
                    project_id: &project_id,
                    pipeline_id: &pipeline_id,
                    execution_id: pulsation_id,
                    agent_id: role.as_str(),
                    current_backend: backend,
                    current_model: current_model.as_deref(),
                    trigger: FallbackTrigger::QuotaExhausted,
                    reset_at: waiting_quota_until,
                    auto_resume: true,
                    config_override: None,
                    permitted_switch_account_ids: None,
                }) {
                    Ok(FallbackEvaluation::AlertOnly { alert }) => Some(alert),
                    _ => None,
                }
            }
        };
        if let Some(alert) = alert {
            self.host
                .quota_runtime
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .quota_alerts
                .insert(pulsation_id.to_owned(), alert);
        }

        self.flush_sky_stage();
        let mut conn = self.connection()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = Self::find_pulsation_by_id(&tx, pulsation_id)?
            .ok_or_else(|| Error::NotFound("The job's pulsation was not found.".to_owned()))?;
        let now = Self::now_iso();
        if current.status == PulsationStatus::Running && current.stage == stage {
            let notice = format!(
                "Waiting on {} ({}) quota: {}",
                backend.label(),
                account.label,
                record.display_status
            );
            Self::transition_pulsation(
                &tx,
                &current,
                PulsationStatus::Planning,
                stage,
                "quota_wait_parked",
                Some(&notice),
            )?;
            tx.execute(
                "UPDATE jobs
                 SET status='pending',
                     generation=generation+1,
                     available_at=?2,
                     last_error=?3,
                     updated_at=?4,
                     state_version=(SELECT state_version FROM pulsations WHERE id=?5)
                 WHERE id=?1 AND status='running'",
                params![job.id, QUOTA_PARKED_AVAILABLE_AT, notice, now, pulsation_id],
            )?;
            tx.execute(
                "UPDATE agent_runs SET status='waiting_quota', updated_at=?2 WHERE id=?1",
                params![agent_run_id, now],
            )?;
            // Note: deliberately do NOT close or release file ownership (`N35`) and do NOT open
            // a blocking `cli_fallback` checkpoint (`N55`).
            self.close_sky_stage_in_tx(&tx, &job.id, true)?;
        }
        tx.commit()?;
        self.wake_scheduler();
        Ok(record)
    }

    /// Classifies and surfaces a 401x3 expired-login or 403 permission-denied alert (`G3`, `I29`, `N109`).
    pub(crate) fn open_auth_failure_alert(
        &self,
        job: &Job,
        agent_run_id: &str,
        error_code: &str,
        raw_diagnostic: &str,
        details: Option<&CliFailureDetails>,
    ) -> Result<(), Error> {
        let Some(pulsation_id) = job.pulsation_id.as_deref() else {
            return self.open_cli_fallback(job, agent_run_id, error_code, raw_diagnostic);
        };
        let Some(stage) = Self::stage_from_job_kind(&job.kind) else {
            return self.open_cli_fallback(job, agent_run_id, error_code, raw_diagnostic);
        };
        let role = AgentRole::for_stage(stage.as_db_value());
        let (project_id, backend) = {
            let db = self.connection()?;
            let project_id: String = db.query_row(
                "SELECT project_id FROM pulsations WHERE id=?1",
                [pulsation_id],
                |r| r.get(0),
            )?;
            let backend = details
                .and_then(|d| d.backend)
                .or_else(|| {
                    Self::resolve_role_cli_backend_in_tx(&db, &project_id, Some(pulsation_id), role)
                })
                .unwrap_or(CliBackend::Custom);
            (project_id, backend)
        };
        let account = self.resolve_project_cli_account(&project_id, backend)?;
        let http_status = details.and_then(|d| d.http_status).unwrap_or(
            if error_code == "cli_permission_denied" {
                403
            } else {
                401
            },
        );
        let attempts = details.map_or(0, |d| d.consecutive_auth_failures);
        let classification = classify_auth_failure(backend, &account.label, http_status, attempts);

        match classification {
            AuthFailureClassification::ExpiredLogin {
                backend,
                account_label,
                message,
            } => {
                let alert = CliFailureAlert::AuthExpired {
                    execution_id: pulsation_id.to_owned(),
                    backend,
                    account_id: account.account_id.clone(),
                    account_label,
                    attempts,
                    message: message.clone(),
                };
                self.persist_cli_failure_alert(pulsation_id, &project_id, &alert)?;
                self.open_cli_fallback(job, agent_run_id, "cli_auth_required", &message)
            }
            AuthFailureClassification::PermissionDenied {
                backend,
                account_label,
                message,
            } => {
                let alert = CliFailureAlert::PermissionDenied {
                    execution_id: pulsation_id.to_owned(),
                    backend,
                    account_id: account.account_id.clone(),
                    account_label,
                    message: message.clone(),
                };
                self.persist_cli_failure_alert(pulsation_id, &project_id, &alert)?;
                self.open_cli_fallback(job, agent_run_id, "cli_permission_denied", &message)
            }
            AuthFailureClassification::TransientUnauthorized { .. } => {
                self.open_cli_fallback(job, agent_run_id, error_code, raw_diagnostic)
            }
        }
    }

    /// Surfaces a `cli_context_full` alert probing whether the stage's context package can be shrunk
    /// (`G3`, `I29`, `N109`).
    pub(crate) fn open_context_full_alert(
        &self,
        job: &Job,
        agent_run_id: &str,
        raw_diagnostic: &str,
        details: Option<&CliFailureDetails>,
    ) -> Result<(), Error> {
        let Some(pulsation_id) = job.pulsation_id.as_deref() else {
            return self.open_cli_fallback(job, agent_run_id, "cli_context_full", raw_diagnostic);
        };
        let Some(stage) = Self::stage_from_job_kind(&job.kind) else {
            return self.open_cli_fallback(job, agent_run_id, "cli_context_full", raw_diagnostic);
        };
        let role = AgentRole::for_stage(stage.as_db_value());
        let (project_id, backend, package) = {
            let db = self.connection()?;
            let project_id: String = db.query_row(
                "SELECT project_id FROM pulsations WHERE id=?1",
                [pulsation_id],
                |r| r.get(0),
            )?;
            let backend = details
                .and_then(|d| d.backend)
                .or_else(|| {
                    Self::resolve_role_cli_backend_in_tx(&db, &project_id, Some(pulsation_id), role)
                })
                .unwrap_or(CliBackend::Custom);
            let pkg = Self::load_active_context_package_in_tx(&db, pulsation_id)?;
            (project_id, backend, pkg)
        };

        let (can_retry, irreducible_reason) = match package.as_ref() {
            Some(pkg) => match shrink_context_package(pkg) {
                Ok(ContextShrinkResult::Shrunk { .. }) => (true, None),
                Ok(ContextShrinkResult::Irreducible { message, .. }) => (false, Some(message)),
                Err(err) => (
                    false,
                    Some(format!("Context package could not be inspected: {err}")),
                ),
            },
            None => (
                false,
                Some(
                    "No shrinkable context package is attached to this stage. Narrow the task scope or edit the prompt manually."
                        .to_owned(),
                ),
            ),
        };

        let message = if let Some(reason) = &irreducible_reason {
            format!("{} reached its context limit. {}", backend.label(), reason)
        } else {
            format!(
                "{} reached its context limit. Retry with smaller context or narrow the task scope.",
                backend.label()
            )
        };
        let alert = CliFailureAlert::ContextFull {
            execution_id: pulsation_id.to_owned(),
            backend,
            message: message.clone(),
            can_retry_with_smaller_context: can_retry,
            irreducible_reason,
        };
        self.persist_cli_failure_alert(pulsation_id, &project_id, &alert)?;
        self.open_cli_fallback(job, agent_run_id, "cli_context_full", &message)
    }

    /// Developer action handler for `"Retry with smaller context"` after `cli_context_full`
    /// (`G3`, `I29`, `N109`).
    ///
    /// Calls [`shrink_context_package`], persists the strictly smaller package (with a new SHA-256
    /// hash) for the next stage execution, clears the alert, and requeues the stage. When the
    /// package is already [`ContextShrinkResult::Irreducible`], returns `Irreducible` without
    /// requeuing and updates the alert so the option is no longer offered.
    pub fn retry_with_smaller_context(
        &self,
        pulsation_id: &str,
    ) -> Result<RetrySmallerContextOutcome, Error> {
        let pulsation_id = Self::normalize_pulsation_id(pulsation_id)?;
        let (project_id, package, checkpoint, existing_backend) = {
            let db = self.connection()?;
            let project_id: String = db
                .query_row(
                    "SELECT project_id FROM pulsations WHERE id=?1",
                    [&pulsation_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| Error::NotFound("Pulsation not found.".to_owned()))?;
            let pkg = Self::load_active_context_package_in_tx(&db, &pulsation_id)?;
            let checkpoint: Option<(String, u64)> = db
                .query_row(
                    "SELECT c.id, p.state_version
                     FROM checkpoints c
                     JOIN pulsations p ON p.id=c.pulsation_id
                     WHERE c.pulsation_id=?1 AND c.purpose='cli_fallback' AND c.status='waiting'
                     ORDER BY c.created_at DESC LIMIT 1",
                    [&pulsation_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let existing_alert: Option<CliFailureAlert> =
                Self::read_runtime_setting(&db, &cli_alert_setting_key(&pulsation_id))?
                    .and_then(|raw| serde_json::from_str(&raw).ok());
            let backend = match existing_alert {
                Some(CliFailureAlert::ContextFull { backend, .. }) => backend,
                _ => CliBackend::Claude,
            };
            (project_id, pkg, checkpoint, backend)
        };

        let Some(pkg) = package else {
            let message = "No shrinkable context package is attached to this stage. Narrow the task scope or edit the prompt manually.".to_owned();
            let alert = CliFailureAlert::ContextFull {
                execution_id: pulsation_id.clone(),
                backend: existing_backend,
                message: message.clone(),
                can_retry_with_smaller_context: false,
                irreducible_reason: Some(message.clone()),
            };
            self.persist_cli_failure_alert(&pulsation_id, &project_id, &alert)?;
            return Ok(RetrySmallerContextOutcome::Irreducible {
                chars: 0,
                hash: String::new(),
                message,
            });
        };

        match shrink_context_package(&pkg).map_err(|e| Error::Runtime(e.to_string()))? {
            ContextShrinkResult::Irreducible {
                chars,
                hash,
                message,
            } => {
                let alert = CliFailureAlert::ContextFull {
                    execution_id: pulsation_id.clone(),
                    backend: existing_backend,
                    message: format!(
                        "{} reached its context limit. {}",
                        existing_backend.label(),
                        message
                    ),
                    can_retry_with_smaller_context: false,
                    irreducible_reason: Some(message.clone()),
                };
                self.persist_cli_failure_alert(&pulsation_id, &project_id, &alert)?;
                Ok(RetrySmallerContextOutcome::Irreducible {
                    chars,
                    hash,
                    message,
                })
            }
            ContextShrinkResult::Shrunk {
                package: shrunk,
                previous_chars,
                new_chars,
                previous_hash,
                new_hash,
                removed_items,
            } => {
                let serialized =
                    serde_json::to_string(&shrunk).map_err(|e| Error::Runtime(e.to_string()))?;
                let now = self.clock.now().to_rfc3339();
                {
                    let mut db = self.connection()?;
                    let tx =
                        db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                    tx.execute(
                        "INSERT INTO runtime_settings(key,value,updated_at) VALUES(?1,?2,?3)
                         ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
                        params![stage_shrunk_context_package_key(&pulsation_id), serialized, now],
                    )?;
                    tx.execute(
                        "INSERT INTO runtime_settings(key,value,updated_at) VALUES(?1,?2,?3)
                         ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
                        params![stage_context_package_key(&pulsation_id), serialized, now],
                    )?;
                    tx.execute(
                        "DELETE FROM runtime_settings WHERE key=?1",
                        [cli_alert_setting_key(&pulsation_id)],
                    )?;
                    tx.commit()?;
                }
                if let Some((checkpoint_id, state_version)) = checkpoint {
                    self.resolve_cli_fallback(ResolveCliFallbackRequest {
                        checkpoint_id,
                        expected_state_version: state_version,
                        decision: CliFallbackDecision::RetryCli,
                    })?;
                } else {
                    let mut db = self.connection()?;
                    let tx =
                        db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                    tx.execute(
                        "UPDATE jobs
                         SET status='pending',
                             available_at=NULL,
                             state_version=(SELECT state_version FROM pulsations WHERE id=?1),
                             updated_at=?2
                         WHERE pulsation_id=?1 AND status IN ('pending','interrupted')
                           AND cancellation_reason IS NULL",
                        params![pulsation_id, now],
                    )?;
                    tx.commit()?;
                    self.wake_scheduler();
                }
                Ok(RetrySmallerContextOutcome::Requeued {
                    previous_chars,
                    new_chars,
                    previous_hash,
                    new_hash,
                    removed_items,
                })
            }
        }
    }

    pub(crate) fn save_active_context_package(
        &self,
        pulsation_id: &str,
        package: &ContextPackageV1,
    ) -> Result<(), Error> {
        let serialized =
            serde_json::to_string(package).map_err(|e| Error::Runtime(e.to_string()))?;
        let now = self.clock.now().to_rfc3339();
        let db = self.connection()?;
        db.execute(
            "INSERT INTO runtime_settings(key,value,updated_at) VALUES(?1,?2,?3)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
            params![stage_context_package_key(pulsation_id), serialized, now],
        )?;
        Ok(())
    }

    pub(crate) fn load_shrunk_context_package_in_tx(
        db: &rusqlite::Connection,
        pulsation_id: &str,
    ) -> Result<Option<ContextPackageV1>, Error> {
        let raw = Self::read_runtime_setting(db, &stage_shrunk_context_package_key(pulsation_id))?;
        Ok(raw.and_then(|s| serde_json::from_str::<ContextPackageV1>(&s).ok()))
    }

    pub(crate) fn load_active_context_package_in_tx(
        db: &rusqlite::Connection,
        pulsation_id: &str,
    ) -> Result<Option<ContextPackageV1>, Error> {
        if let Some(pkg) = Self::load_shrunk_context_package_in_tx(db, pulsation_id)? {
            return Ok(Some(pkg));
        }
        if let Some(raw) = Self::read_runtime_setting(db, &stage_context_package_key(pulsation_id))?
            && let Ok(pkg) = serde_json::from_str::<ContextPackageV1>(&raw)
        {
            return Ok(Some(pkg));
        }
        let artifact_content: Option<String> = db
            .query_row(
                "SELECT content FROM artifacts
                 WHERE pulsation_id=?1 AND kind='code_context' AND content IS NOT NULL
                 ORDER BY created_at DESC LIMIT 1",
                [pulsation_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(artifact_content.and_then(|s| serde_json::from_str::<ContextPackageV1>(&s).ok()))
    }

    pub(crate) fn persist_cli_failure_alert(
        &self,
        execution_id: &str,
        project_id: &str,
        alert: &CliFailureAlert,
    ) -> Result<(), Error> {
        let serialized = serde_json::to_string(alert).map_err(|e| Error::Runtime(e.to_string()))?;
        let now = self.clock.now().to_rfc3339();
        let (summary, backend_str) = match alert {
            CliFailureAlert::AuthExpired {
                message, backend, ..
            }
            | CliFailureAlert::PermissionDenied {
                message, backend, ..
            }
            | CliFailureAlert::ContextFull {
                message, backend, ..
            } => (message.clone(), backend.as_str()),
        };
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO runtime_settings(key,value,updated_at) VALUES(?1,?2,?3)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
            params![cli_alert_setting_key(execution_id), serialized, now],
        )?;
        let _ = super::timeline::append_host_event_in_tx(
            &tx,
            &super::timeline::TimelineEventInput {
                execution_id: execution_id.to_owned(),
                run_id: format!("host-cli-alert:{execution_id}"),
                project_id: project_id.to_owned(),
                agent_id: super::agent_names::coerce_agent_id("host-cli-alert"),
                agent_label_at_event: Some("Host".to_owned()),
                sequence: 0,
                kind: super::timeline::TimelineEventKind::Warning,
                occurred_at: now,
                tokens: super::timeline::TimelineTokenUsage::default(),
                summary,
                payload: serde_json::to_value(alert).unwrap_or(serde_json::Value::Null),
                identifiers: vec![backend_str.to_owned(), execution_id.to_owned()],
            },
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn clear_execution_quota_alerts(&self, execution_id: &str) {
        self.host
            .quota_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .quota_alerts
            .remove(execution_id);
    }

    pub(crate) fn clear_all_quota_alerts(&self) {
        self.host
            .quota_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .quota_alerts
            .clear();
    }

    pub(crate) fn take_stage_resume_session(&self, pulsation_id: &str) -> Option<String> {
        let key = stage_resume_session_key(pulsation_id);
        let db = self.connection().ok()?;
        let value = Self::read_runtime_setting(&db, &key).ok().flatten()?;
        let _ = db.execute("DELETE FROM runtime_settings WHERE key=?1", [&key]);
        (!value.trim().is_empty()).then_some(value)
    }

    /// Builds active quota wait read-model entries for [`crate::persistence_service::PulsationRuntimeSnapshot`]
    /// (`G2`, `G3`, `F28-Q35`). Rebuilds alert metadata on demand after app restart.
    pub(crate) fn project_quota_wait_snapshots(
        &self,
        db: &rusqlite::Connection,
        project_id: &str,
    ) -> Result<Vec<QuotaWaitSnapshot>, Error> {
        let mut stmt = db.prepare(
            "SELECT execution_id, project_id, backend, account_id, session_id, priority,
                    waiting_quota_until, quota_window, auto_resume, consecutive_failed_resumes,
                    next_attempt_at, status, last_error, created_at
             FROM quota_wait_states
             WHERE project_id=?1 AND status IN ('waiting','needs_human','poisoned')
             ORDER BY
               CASE priority WHEN 'viewing' THEN 0 WHEN 'developer' THEN 1 ELSE 2 END ASC,
               created_at ASC,
               execution_id ASC",
        )?;
        let records = stmt
            .query_map([project_id], map_quota_wait_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let cached_alerts = self
            .host
            .quota_runtime
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .quota_alerts
            .clone();

        let mut snapshots = Vec::with_capacity(records.len());
        for record in records {
            let account_label = if record.account_id == PRIMARY_ACCOUNT_ID {
                "Primary".to_owned()
            } else {
                db.query_row(
                    "SELECT label FROM cli_accounts WHERE id=?1",
                    [&record.account_id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .unwrap_or_else(|| record.account_id.clone())
            };
            let alert = if let Some(cached) = cached_alerts.get(&record.execution_id) {
                Some(cached.clone())
            } else {
                let stage_role = db
                    .query_row(
                        "SELECT stage FROM pulsations WHERE id=?1",
                        [&record.execution_id],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                    .map(|stage| AgentRole::for_stage(&stage).as_str().to_owned())
                    .unwrap_or_else(|| "agent".to_owned());
                let reset_at = record
                    .waiting_quota_until
                    .as_deref()
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                    .map(|dt| dt.with_timezone(&Utc));
                let pipeline_id = self
                    .execution_pipeline_id(&record.execution_id)
                    .unwrap_or_else(|| DEFAULT_PIPELINE_ID.to_owned());
                match self.evaluate_agent_fallback(FallbackRequest {
                    project_id: &record.project_id,
                    pipeline_id: &pipeline_id,
                    execution_id: &record.execution_id,
                    agent_id: &stage_role,
                    current_backend: record.backend,
                    current_model: None,
                    trigger: FallbackTrigger::QuotaExhausted,
                    reset_at,
                    auto_resume: record.auto_resume,
                    config_override: None,
                    permitted_switch_account_ids: None,
                }) {
                    Ok(FallbackEvaluation::AlertOnly { alert }) => Some(alert),
                    _ => None,
                }
            };
            snapshots.push(QuotaWaitSnapshot {
                record,
                account_label,
                alert,
            });
        }
        Ok(snapshots)
    }

    /// Reads active non-quota CLI failure alerts for pulsations in `project_id` (`G3`, `F28-Q35`).
    pub(crate) fn project_cli_failure_alerts(
        &self,
        db: &rusqlite::Connection,
        project_id: &str,
    ) -> Result<Vec<CliFailureAlert>, Error> {
        let mut stmt = db.prepare(
            "SELECT s.value
             FROM runtime_settings s
             JOIN pulsations p ON s.key = 'host.cli_alert.' || p.id
             WHERE p.project_id=?1
             ORDER BY p.queue_sequence ASC",
        )?;
        let rows = stmt
            .query_map([project_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut alerts = Vec::new();
        for raw in rows {
            if let Ok(alert) = serde_json::from_str::<CliFailureAlert>(&raw) {
                alerts.push(alert);
            }
        }
        Ok(alerts)
    }
}

/// Production [`QuotaResumeExecutor`] wired into the supervisor loop (`G2`, `I25`, `N105`).
pub struct ProductionQuotaResumeExecutor {
    service: PersistenceService,
}

impl ProductionQuotaResumeExecutor {
    #[must_use]
    pub fn new(service: PersistenceService) -> Self {
        Self { service }
    }
}

impl QuotaResumeExecutor for ProductionQuotaResumeExecutor {
    fn dispatch_resume(
        &self,
        record: &QuotaWaitRecord,
        mode: QuotaResumeMode,
    ) -> Result<QuotaResumeStepOutcome, QuotaResumeItemError> {
        // 1. Check account quota headroom before releasing the execution back into the queue.
        if let Some(provider) = self.service.quota_usage_provider()
            && let AccountQuotaReading::Known { used_percent, .. } =
                provider.reading(record.backend, &record.account_id)
        {
            let limits = self.service.host.limits();
            let pipeline_id = self
                .service
                .execution_pipeline_id(&record.execution_id)
                .unwrap_or_else(|| DEFAULT_PIPELINE_ID.to_owned());
            let may_exceed = self
                .service
                .pipeline_may_exceed_quota(&record.project_id, &pipeline_id)
                .unwrap_or(false);
            let still_exhausted = used_percent >= 100.0
                || (!may_exceed
                    && record.priority == AdmissionPriority::Background
                    && used_percent >= f64::from(limits.quota_limit_percent));
            if still_exhausted {
                return Ok(QuotaResumeStepOutcome::StillNoHeadroom {
                    detail: format!(
                        "{} ({}) still at {:.0}% quota usage",
                        record.backend.label(),
                        record.account_id,
                        used_percent
                    ),
                });
            }
        }

        // 2. Re-enable the parked stage job (keeping its fence synced) or isolate poisoned rows.
        let mut db = self
            .service
            .connection()
            .map_err(|e| QuotaResumeItemError::Infrastructure(e.to_string()))?;
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| QuotaResumeItemError::Infrastructure(e.to_string()))?;
        let pulsation_row: Option<(String, String)> = tx
            .query_row(
                "SELECT status, stage FROM pulsations WHERE id=?1",
                [&record.execution_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| QuotaResumeItemError::Infrastructure(e.to_string()))?;

        let now = self.service.clock.now().to_rfc3339();
        if let Some((status, stage)) = pulsation_row {
            if matches!(status.as_str(), "done" | "failed") {
                return Err(QuotaResumeItemError::Poisoned(format!(
                    "Pulsation is already in terminal state '{status}'."
                )));
            }
            if let QuotaResumeMode::ResumeSession { session_id } = &mode {
                tx.execute(
                    "INSERT INTO runtime_settings(key,value,updated_at) VALUES(?1,?2,?3)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
                    params![stage_resume_session_key(&record.execution_id), session_id, now],
                )
                .map_err(|e| QuotaResumeItemError::Infrastructure(e.to_string()))?;
            }
            let updated = tx
                .execute(
                    "UPDATE jobs
                     SET available_at=NULL,
                         state_version=(SELECT state_version FROM pulsations WHERE id=?1),
                         updated_at=?2
                     WHERE pulsation_id=?1 AND status='pending' AND cancellation_reason IS NULL",
                    params![record.execution_id, now],
                )
                .map_err(|e| QuotaResumeItemError::Infrastructure(e.to_string()))?;
            if updated == 0 {
                return Err(QuotaResumeItemError::Poisoned(
                    "No pending stage job found to resume after quota reset.".to_owned(),
                ));
            }
            let mode_text = match &mode {
                QuotaResumeMode::ResumeSession { session_id } => {
                    format!("Resumed CLI session {session_id} after quota reset.")
                }
                QuotaResumeMode::RestartStep => {
                    "Restarted stage step after quota reset.".to_owned()
                }
            };
            let _ = tx.execute(
                "INSERT INTO pulse_events(id,pulsation_id,event_type,from_status,to_status,from_stage,to_stage,message,created_at)
                 VALUES(?1,?2,'quota_wait_resumed',?3,?3,?4,?4,?5,?6)",
                params![
                    Uuid::new_v4().to_string(),
                    record.execution_id,
                    status,
                    stage,
                    mode_text,
                    now
                ],
            );
            tx.commit()
                .map_err(|e| QuotaResumeItemError::Infrastructure(e.to_string()))?;
            self.service
                .clear_execution_quota_alerts(&record.execution_id);
            return Ok(QuotaResumeStepOutcome::Dispatched);
        }

        // Custom pipeline run fallback.
        let run_status: Option<String> = tx
            .query_row(
                "SELECT status FROM custom_pipeline_runs WHERE id=?1",
                [&record.execution_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| QuotaResumeItemError::Infrastructure(e.to_string()))?;
        match run_status.as_deref() {
            Some("queued" | "running") => {
                tx.commit()
                    .map_err(|e| QuotaResumeItemError::Infrastructure(e.to_string()))?;
                self.service
                    .clear_execution_quota_alerts(&record.execution_id);
                Ok(QuotaResumeStepOutcome::Dispatched)
            }
            Some(other) => Err(QuotaResumeItemError::Poisoned(format!(
                "Custom pipeline run is in non-resumable state '{other}'."
            ))),
            None => Err(QuotaResumeItemError::Poisoned(
                "Waiting execution no longer exists.".to_owned(),
            )),
        }
    }
}

fn is_due_at(record: &QuotaWaitRecord, now: DateTime<Utc>) -> bool {
    let target = record
        .next_attempt_at
        .as_deref()
        .or(record.waiting_quota_until.as_deref());
    let Some(raw) = target else {
        return false;
    };
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc) <= now)
        .unwrap_or(false)
}

fn priority_to_str(priority: AdmissionPriority) -> &'static str {
    match priority {
        AdmissionPriority::Viewing => "viewing",
        AdmissionPriority::Developer => "developer",
        AdmissionPriority::Background => "background",
    }
}

fn parse_priority(value: &str) -> AdmissionPriority {
    match value {
        "viewing" => AdmissionPriority::Viewing,
        "developer" => AdmissionPriority::Developer,
        _ => AdmissionPriority::Background,
    }
}

fn map_quota_wait_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<QuotaWaitRecord> {
    let backend_raw: String = row.get(2)?;
    let priority_raw: String = row.get(5)?;
    let waiting_until: Option<String> = row.get(6)?;
    let auto_resume = row.get::<_, i64>(8)? != 0;
    let parsed_until = waiting_until
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc));
    Ok(QuotaWaitRecord {
        execution_id: row.get(0)?,
        project_id: row.get(1)?,
        backend: CliBackend::parse(&backend_raw).unwrap_or(CliBackend::Custom),
        account_id: row.get(3)?,
        session_id: row.get(4)?,
        priority: parse_priority(&priority_raw),
        waiting_quota_until: waiting_until,
        quota_window: row.get(7)?,
        auto_resume,
        consecutive_failed_resumes: u32::try_from(row.get::<_, i64>(9)?.max(0)).unwrap_or(0),
        next_attempt_at: row.get(10)?,
        status: QuotaWaitStatus::parse(&row.get::<_, String>(11)?),
        last_error: row.get(12)?,
        display_status: format_quota_wait_status(parsed_until, auto_resume),
        created_at: row.get(13)?,
    })
}
