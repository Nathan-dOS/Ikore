//! Per-account quota admission, batched quota-reset resumption, 401x3 vs 403 auth
//! classification, and context compaction history (`I25`, `I26`, `I29`, `I32`,
//! `N55`, `N105`, `N106`, `N109`, `N112`, `F28-Q29`, `F28-Q31`).

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use ikore_terminal::{CliBackend, resume_capability};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::accounts::PRIMARY_ACCOUNT_ID;
use super::admission::{AdmissionPriority, AdmissionWarning, QuotaAdmissionOutcome, WaitReason};
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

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
            return QuotaAdmissionOutcome::Allow;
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
            .unwrap_or_else(|| DEFAULT_PIPELINE_ID.to_owned());
        let may_exceed = db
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
}

impl QuotaWaitStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Resumed => "resumed",
            Self::NeedsHuman => "needs_human",
            Self::Poisoned => "poisoned",
        }
    }

    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value {
            "resumed" => Self::Resumed,
            "needs_human" => Self::NeedsHuman,
            "poisoned" => Self::Poisoned,
            _ => Self::Waiting,
        }
    }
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
        let next_attempt_iso = until_iso.clone();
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
