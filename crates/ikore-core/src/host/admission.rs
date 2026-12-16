//! Unified multi-project CLI admission, priority ordering, and visible wait reasons
//! (`N34`, `N78`, `N150`, `N153`, `F28-Q4`, `F28-Q27`).

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use ikore_terminal::CliBackend;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::Limits;
use super::policy::{AgentRuntimePolicy, JobOrigin};
use super::resources::ResourceBand;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

const MIB: u64 = 1024 * 1024;

/// Scheduling priority tier (`N78`): viewing > developer-triggered > background.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdmissionPriority {
    Viewing = 0,
    Developer = 1,
    Background = 2,
}

impl AdmissionPriority {
    #[must_use]
    pub fn classify(origin: JobOrigin, policy: &AgentRuntimePolicy, is_viewing: bool) -> Self {
        if is_viewing {
            Self::Viewing
        } else if origin == JobOrigin::Developer || policy.always_foreground {
            Self::Developer
        } else {
            Self::Background
        }
    }
}

/// Extensible reason why a queued execution was not admitted yet (Lessons 1 & 2).
/// Sublayer `2B` plugs `QuotaLimit` into this same enum.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WaitReason {
    GlobalCliCap {
        active: u32,
        cap: u32,
    },
    ProjectCliCap {
        project_id: String,
        active: u32,
        cap: u32,
    },
    InsufficientFreeRam {
        available_bytes: u64,
        required_bytes: u64,
        reserve_bytes: u64,
    },
    DiskSpaceRed {
        volume: String,
    },
    DiskVolumePaused {
        volume: String,
    },
    BranchSwitch {
        project_id: String,
    },
    QuotaLimit {
        account: String,
        used_percent: u8,
    },
    PoisonedState {
        detail: String,
    },
    HostClosing,
    WakeDeferral,
}

impl WaitReason {
    #[must_use]
    pub fn display_message(&self) -> String {
        match self {
            Self::GlobalCliCap { active, cap } => {
                format!("Waiting: global CLI limit reached ({active}/{cap}).")
            }
            Self::ProjectCliCap { active, cap, .. } => {
                format!("Waiting: project CLI limit reached ({active}/{cap}).")
            }
            Self::InsufficientFreeRam {
                available_bytes,
                required_bytes,
                reserve_bytes,
            } => format!(
                "Waiting: free RAM ({} MiB) would drop below the {} MiB reserve after adding {} MiB.",
                available_bytes / MIB,
                reserve_bytes / MIB,
                required_bytes / MIB
            ),
            Self::DiskSpaceRed { volume } => {
                format!("Waiting: disk free space on {volume} is in the red zone.")
            }
            Self::DiskVolumePaused { volume } => {
                format!("Waiting: writes on volume {volume} are paused after disk full.")
            }
            Self::BranchSwitch { .. } => {
                "Waiting: branch switch is in progress for this project.".to_owned()
            }
            Self::QuotaLimit {
                account,
                used_percent,
            } => format!("Waiting: account {account} reached {used_percent}% of its quota limit."),
            Self::PoisonedState { detail } => {
                format!("Waiting: execution state needs attention ({detail}).")
            }
            Self::HostClosing => "Waiting: Ikore is closing.".to_owned(),
            Self::WakeDeferral => {
                "Waiting: deferring new starts briefly after system wake.".to_owned()
            }
        }
    }
}

/// Non-blocking advisory warning emitted alongside an [`AdmissionDecision::Admit`].
/// Deduplicated strictly by [`Self::cause_key`] (Lesson 8: one alert per cause).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AdmissionWarning {
    CpuForegroundKnee {
        active_cpu_units: u32,
        knee: u32,
    },
    ManualExceedsGlobalCap {
        active: u32,
        cap: u32,
    },
    ManualExceedsProjectCap {
        project_id: String,
        active: u32,
        cap: u32,
    },
    ManualLowRam {
        available_bytes: u64,
        reserve_bytes: u64,
    },
    /// Developer/viewing execution started while account quota is at or above the configured ceiling (`I26`, `N106`).
    QuotaLimitApproaching {
        account: String,
        used_percent: u8,
        limit_percent: u8,
    },
    /// Quota meter reading is unavailable; admission proceeds without blocking (`F28-Q31`).
    QuotaUnknown {
        account: String,
    },
}

impl AdmissionWarning {
    /// Stable dedup key without fluctuating counters (Lesson 8).
    #[must_use]
    pub fn cause_key(&self) -> String {
        match self {
            Self::CpuForegroundKnee { .. } => "cpu_foreground_knee".to_owned(),
            Self::ManualExceedsGlobalCap { .. } => "manual_exceeds_global_cap".to_owned(),
            Self::ManualExceedsProjectCap { project_id, .. } => {
                format!("manual_exceeds_project_cap:{project_id}")
            }
            Self::ManualLowRam { .. } => "manual_low_ram".to_owned(),
            Self::QuotaLimitApproaching { account, .. } => {
                format!("quota_limit_approaching:{account}")
            }
            Self::QuotaUnknown { account } => format!("quota_unknown:{account}"),
        }
    }

    #[must_use]
    pub fn display_message(&self) -> &'static str {
        match self {
            Self::CpuForegroundKnee { .. } => {
                "High active CPU load across running CLIs; foreground responsiveness may degrade."
            }
            Self::ManualExceedsGlobalCap { .. } => {
                "Manual execution started above the configured global CLI limit."
            }
            Self::ManualExceedsProjectCap { .. } => {
                "Manual execution started above the configured project CLI limit."
            }
            Self::ManualLowRam { .. } => {
                "Manual execution started while free RAM is near the safety reserve."
            }
            Self::QuotaLimitApproaching { .. } => {
                "Account quota usage is at or above the configured limit; execution started because it was triggered directly."
            }
            Self::QuotaUnknown { .. } => {
                "Account quota unknown; admission proceeded without blocking."
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdmissionDecision {
    Admit { warnings: Vec<AdmissionWarning> },
    Wait { reason: WaitReason },
}

impl AdmissionDecision {
    #[must_use]
    pub fn is_admitted(&self) -> bool {
        matches!(self, Self::Admit { .. })
    }

    #[must_use]
    pub fn wait_reason(&self) -> Option<&WaitReason> {
        match self {
            Self::Wait { reason } => Some(reason),
            Self::Admit { .. } => None,
        }
    }
}

/// Outcome of the Sublayer `2B` quota admission check (`I26`, `N106`, `F28-Q31`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuotaAdmissionOutcome {
    /// Execution does not use a CLI backend (API direct or local host task); CLI quota does not apply (`G1`).
    NotApplicable,
    Allow,
    AllowWithWarning(AdmissionWarning),
    Wait(WaitReason),
}

/// Extension hook for Sublayer `2B` quota-based admission checks.
pub trait QuotaAdmissionHook: Send + Sync {
    fn check_quota(
        &self,
        project_id: &str,
        execution_id: &str,
        priority: AdmissionPriority,
        backend: Option<CliBackend>,
        limit_percent: u8,
    ) -> QuotaAdmissionOutcome;
}

/// Estimated RAM footprint per CLI backend used for predictive free-RAM admission (`F28-Q2`, `F28-Q4`).
///
/// Claude Code, Codex, and `OpenCode` weights come from the 2026-12-15 zero-token idle Job-Object
/// measurement (`quality/f28-2a-cli-idle-memory-2026-12-15.md`: max working set + 64 MiB headroom).
/// Unchecked CLIs (Gemini, Antigravity) and unknown backends retain the 0B M2 synthetic
/// `heavy_384mb_duty20` fallback (`384 MiB`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliMemoryWeights {
    pub claude_bytes: u64,
    pub codex_bytes: u64,
    pub gemini_bytes: u64,
    pub opencode_bytes: u64,
    pub antigravity_bytes: u64,
    pub default_bytes: u64,
}

impl Default for CliMemoryWeights {
    fn default() -> Self {
        Self {
            // F28-Q2 measured 2026-12-15 (max idle working set + 64 MiB bridge/turn headroom):
            // Claude Code 2.1.325: 183.89 MiB -> 256 MiB
            // Codex 0.155.1: 32.12 MiB -> 96 MiB
            // OpenCode 1.18.32: 1194.27 MiB -> 1280 MiB
            claude_bytes: 256 * MIB,
            codex_bytes: 96 * MIB,
            // Unchecked in 1B -> retain 0B M2 heavy_384mb_duty20 fallback.
            gemini_bytes: 384 * MIB,
            opencode_bytes: 1280 * MIB,
            antigravity_bytes: 384 * MIB,
            default_bytes: 384 * MIB,
        }
    }
}

impl CliMemoryWeights {
    #[must_use]
    pub fn bytes_for(self, backend: Option<CliBackend>) -> u64 {
        match backend {
            Some(CliBackend::Claude) => self.claude_bytes,
            Some(CliBackend::Codex) => self.codex_bytes,
            Some(CliBackend::Gemini) => self.gemini_bytes,
            Some(CliBackend::Opencode) => self.opencode_bytes,
            Some(CliBackend::Antigravity) => self.antigravity_bytes,
            Some(CliBackend::Custom) | None => self.default_bytes,
        }
    }
}

/// Snapshot of admission state for the sidebar, Pipelines view (`4B`), and diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdmissionStatusSnapshot {
    pub active_automatic_clis: u32,
    pub active_manual_clis: u32,
    pub total_active_clis: u32,
    pub global_cli_cap: u32,
    pub active_cpu_units: u32,
    pub cpu_warning_knee: u32,
    pub ram_band: ResourceBand,
    pub load_band: ResourceBand,
    pub viewing_execution: Option<String>,
    pub waiting: BTreeMap<String, WaitReason>,
    pub warnings: Vec<AdmissionWarning>,
}

/// Input to pure capacity evaluation.
#[derive(Debug, Clone, Copy)]
pub struct CapacityInput<'a> {
    pub project_id: &'a str,
    pub execution_id: &'a str,
    pub priority: AdmissionPriority,
    pub total_active: u32,
    pub project_active: u32,
    pub project_cap: Option<u32>,
    pub active_cpu_units: u32,
    pub total_ram_bytes: u64,
    pub available_ram_bytes: u64,
    /// Sum of weights of already-admitted executions whose Job Object has not yet appeared
    /// in the light OS memory probe (`G6`, `I39`).
    pub pending_reserved_bytes: u64,
    pub cli_weight_bytes: u64,
    pub limits: Limits,
}

/// Pure admission capacity evaluator (`N78`, `N150`, `F28-Q4`).
#[must_use]
pub fn evaluate_capacity(input: CapacityInput<'_>) -> AdmissionDecision {
    if input.total_active >= input.limits.max_concurrent_clis {
        return AdmissionDecision::Wait {
            reason: WaitReason::GlobalCliCap {
                active: input.total_active,
                cap: input.limits.max_concurrent_clis,
            },
        };
    }
    if let Some(project_cap) = input.project_cap
        && input.project_active >= project_cap
    {
        return AdmissionDecision::Wait {
            reason: WaitReason::ProjectCliCap {
                project_id: input.project_id.to_owned(),
                active: input.project_active,
                cap: project_cap,
            },
        };
    }
    if input.total_ram_bytes > 0 {
        let reserve_bytes = (u128::from(input.total_ram_bytes)
            * u128::from(input.limits.ram_reserve_percent)
            / 100) as u64;
        let effective_available = input
            .available_ram_bytes
            .saturating_sub(input.pending_reserved_bytes);
        let projected_free = effective_available.saturating_sub(input.cli_weight_bytes);
        if projected_free < reserve_bytes {
            return AdmissionDecision::Wait {
                reason: WaitReason::InsufficientFreeRam {
                    available_bytes: effective_available,
                    required_bytes: input.cli_weight_bytes,
                    reserve_bytes,
                },
            };
        }
    }
    let mut warnings = Vec::new();
    let projected_cpu = input.active_cpu_units.saturating_add(1);
    if projected_cpu >= input.limits.cpu_warning_active_units {
        warnings.push(AdmissionWarning::CpuForegroundKnee {
            active_cpu_units: projected_cpu,
            knee: input.limits.cpu_warning_active_units,
        });
    }
    AdmissionDecision::Admit { warnings }
}

/// Pending RAM reservation held for an execution admitted in a burst before its Job Object
/// appears in the light OS memory probe (`G6`, `I39`, `N150`).
#[derive(Debug, Clone)]
pub(crate) struct PendingRamReservation {
    pub(crate) weight_bytes: u64,
    pub(crate) admitted_at: DateTime<Utc>,
    pub(crate) admitted_awake: tokio::time::Instant,
}

/// In-memory admission state owned by [`super::Host`]. Never held across SQLite writes (Lesson 9).
#[derive(Default)]
pub(crate) struct AdmissionState {
    /// `(execution_id, marked_at)` with TTL expiration (`G8`, `N78`).
    pub(crate) viewing_execution: Option<(String, DateTime<Utc>)>,
    pub(crate) waiting: BTreeMap<String, WaitReason>,
    pub(crate) warnings: BTreeMap<String, AdmissionWarning>,
    /// `execution_id -> project_id` for developer-launched manual runs (`F28-Q27`).
    pub(crate) manual_executions: BTreeMap<String, String>,
    /// Pending RAM reservations for recently admitted automatic and manual executions (`G6`).
    pub(crate) pending_ram_reservations: BTreeMap<String, PendingRamReservation>,
    /// Last admitted backend per execution so live Job Object peak RAM can raise static idle weights (`G6`).
    pub(crate) admitted_backends: BTreeMap<String, Option<CliBackend>>,
    pub(crate) weights: CliMemoryWeights,
    pub(crate) quota_hook: Option<Arc<dyn QuotaAdmissionHook>>,
    pub(crate) active_cpu_units_override: Option<u32>,
}

impl AdmissionState {
    pub(crate) fn manual_total(&self) -> u32 {
        self.manual_executions.len().min(u32::MAX as usize) as u32
    }

    pub(crate) fn manual_for_project(&self, project_id: &str) -> u32 {
        self.manual_executions
            .values()
            .filter(|pid| pid.as_str() == project_id)
            .count()
            .min(u32::MAX as usize) as u32
    }

    pub(crate) fn sync_warnings(&mut self, warnings: &[AdmissionWarning]) {
        for warning in warnings {
            self.warnings.insert(warning.cause_key(), warning.clone());
        }
    }

    /// Prunes pending RAM reservations whose Job Object is now visible in the light probe or
    /// whose grace period elapsed (preventing double counting, `G6`), and returns the remaining
    /// reserved bytes excluding `exclude_execution_id`.
    pub(crate) fn reconcile_pending_ram(
        &mut self,
        measured_execution_ids: &HashSet<String>,
        now: DateTime<Utc>,
        now_awake: tokio::time::Instant,
        grace_ms: u64,
        exclude_execution_id: &str,
    ) -> u64 {
        let grace_i64 = i64::try_from(grace_ms).unwrap_or(i64::MAX);
        let grace_dur = Duration::from_millis(grace_ms);
        self.pending_ram_reservations.retain(|exec_id, res| {
            if measured_execution_ids.contains(exec_id) {
                return false;
            }
            let clock_elapsed_ms = now
                .signed_duration_since(res.admitted_at)
                .num_milliseconds();
            let awake_elapsed = now_awake.saturating_duration_since(res.admitted_awake);
            clock_elapsed_ms < grace_i64 && awake_elapsed < grace_dur
        });
        self.pending_ram_reservations
            .iter()
            .filter(|(exec_id, _)| exec_id.as_str() != exclude_execution_id)
            .map(|(_, res)| res.weight_bytes)
            .fold(0u64, u64::saturating_add)
    }

    pub(crate) fn clear_execution(&mut self, execution_id: &str) {
        self.waiting.remove(execution_id);
        self.pending_ram_reservations.remove(execution_id);
        self.admitted_backends.remove(execution_id);
        if self.manual_executions.remove(execution_id).is_some()
            && self.manual_executions.is_empty()
        {
            self.warnings.retain(|key, _| !key.starts_with("manual_"));
        }
    }
}

/// RAII guard for a developer-started manual execution (`F28-Q27`).
/// Counts toward used capacity while alive, never blocks, and cleans up on drop.
pub struct ManualExecutionGuard {
    service: PersistenceService,
    execution_id: String,
    warnings: Vec<AdmissionWarning>,
}

impl ManualExecutionGuard {
    #[must_use]
    pub fn warnings(&self) -> &[AdmissionWarning] {
        &self.warnings
    }

    #[must_use]
    pub fn execution_id(&self) -> &str {
        &self.execution_id
    }
}

impl Drop for ManualExecutionGuard {
    fn drop(&mut self) {
        self.service
            .clear_execution_admission_state(&self.execution_id);
        self.service.wake_scheduler();
    }
}

impl PersistenceService {
    /// Sets or renews the execution the developer is currently viewing (`N78`, `G8`).
    ///
    /// Renewing the same execution ID extends its TTL without spurious scheduler wakeups;
    /// changing or clearing the target wakes the scheduler immediately.
    pub fn set_viewing_execution(&self, execution_id: Option<String>) {
        let now = self.clock.now();
        let changed = {
            let mut state = self
                .host
                .admission
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let prev_id = state.viewing_execution.as_ref().map(|(id, _)| id.clone());
            state.viewing_execution = execution_id.clone().map(|id| (id, now));
            prev_id != execution_id
        };
        if changed {
            self.wake_scheduler();
        }
    }

    /// Returns the currently viewed execution ID if its TTL has not expired (`N78`, `G8`).
    #[must_use]
    pub fn viewing_execution(&self) -> Option<String> {
        let ttl_ms = i64::try_from(self.host.limits().viewing_execution_ttl_ms).unwrap_or(30_000);
        let now = self.clock.now();
        let mut state = self
            .host
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let expired = state
            .viewing_execution
            .as_ref()
            .is_some_and(|(_, marked_at)| {
                now.signed_duration_since(*marked_at).num_milliseconds() >= ttl_ms
            });
        if expired {
            state.viewing_execution = None;
            return None;
        }
        state.viewing_execution.as_ref().map(|(id, _)| id.clone())
    }

    /// Installs or clears the Sublayer `2B` quota admission hook.
    pub fn set_quota_admission_hook(&self, hook: Option<Arc<dyn QuotaAdmissionHook>>) {
        self.host
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .quota_hook = hook;
    }

    /// Overrides the CLI memory weights table (used for measured `F28-Q2` weights or tests).
    pub fn set_cli_memory_weights(&self, weights: CliMemoryWeights) {
        self.host
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .weights = weights;
    }

    /// Overrides active CPU-heavy units count for deterministic unit/integration testing.
    pub fn set_active_cpu_units_override(&self, active_cpu_units: Option<u32>) {
        self.host
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active_cpu_units_override = active_cpu_units;
    }

    /// Persists or clears the optional per-project CLI cap (`N78`).
    pub fn set_project_cli_limit(&self, project_id: &str, limit: Option<u32>) -> Result<(), Error> {
        if let Some(cap) = limit
            && (cap == 0 || cap > 256)
        {
            return Err(Error::Validation(
                "Project CLI limit must be between 1 and 256.".into(),
            ));
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        match limit {
            Some(cap) => {
                tx.execute(
                    "INSERT INTO project_cli_limits(project_id, max_concurrent_clis, updated_at)
                     VALUES(?1, ?2, ?3)
                     ON CONFLICT(project_id) DO UPDATE
                       SET max_concurrent_clis=excluded.max_concurrent_clis,
                           updated_at=excluded.updated_at",
                    params![project_id, i64::from(cap), self.clock.now().to_rfc3339()],
                )?;
            }
            None => {
                tx.execute(
                    "DELETE FROM project_cli_limits WHERE project_id=?1",
                    [project_id],
                )?;
            }
        }
        tx.commit()?;
        self.wake_scheduler();
        Ok(())
    }

    pub fn project_cli_limit(&self, project_id: &str) -> Result<Option<u32>, Error> {
        let db = self.connection()?;
        Self::project_cli_limit_in_tx(&db, project_id)
    }

    pub(crate) fn project_cli_limit_in_tx(
        db: &Connection,
        project_id: &str,
    ) -> Result<Option<u32>, Error> {
        let cap: Option<i64> = db
            .query_row(
                "SELECT max_concurrent_clis FROM project_cli_limits WHERE project_id=?1",
                [project_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(cap.and_then(|v| u32::try_from(v).ok()))
    }

    /// Counts currently held automatic slots across `runtime_slots` (excluding publication locks)
    /// and `automation_slots`, globally and for `project_id`.
    pub(crate) fn active_slot_counts_in_tx(
        db: &Connection,
        project_id: &str,
    ) -> Result<(u32, u32), Error> {
        let runtime_total: i64 = db.query_row(
            "SELECT COUNT(*) FROM runtime_slots WHERE token NOT LIKE 'publication:%'",
            [],
            |r| r.get(0),
        )?;
        let runtime_project: i64 = db.query_row(
            "SELECT COUNT(*) FROM runtime_slots
             WHERE project_id=?1 AND token NOT LIKE 'publication:%'",
            [project_id],
            |r| r.get(0),
        )?;
        let auto_total: i64 =
            db.query_row("SELECT COUNT(*) FROM automation_slots", [], |r| r.get(0))?;
        let auto_project: i64 = db.query_row(
            "SELECT COUNT(*) FROM automation_slots WHERE project_id=?1",
            [project_id],
            |r| r.get(0),
        )?;
        let total = (runtime_total + auto_total).max(0).min(i64::from(u32::MAX)) as u32;
        let project = (runtime_project + auto_project)
            .max(0)
            .min(i64::from(u32::MAX)) as u32;
        Ok((total, project))
    }

    /// Evaluates unified admission for an automatic execution inside an active DB transaction.
    /// Never writes to SQLite while holding in-memory host locks (Lesson 9).
    pub(crate) fn admit_execution_in_tx(
        &self,
        db: &Connection,
        project_id: &str,
        execution_id: &str,
        priority: AdmissionPriority,
        backend: Option<CliBackend>,
    ) -> Result<AdmissionDecision, Error> {
        if self.host.closing() {
            self.record_wait_reason(execution_id, WaitReason::HostClosing);
            return Ok(AdmissionDecision::Wait {
                reason: WaitReason::HostClosing,
            });
        }
        if !ikore_terminal::awake::queue_ready() {
            self.record_wait_reason(execution_id, WaitReason::WakeDeferral);
            return Ok(AdmissionDecision::Wait {
                reason: WaitReason::WakeDeferral,
            });
        }
        let (auto_total, auto_project) = Self::active_slot_counts_in_tx(db, project_id)?;
        let project_cap = Self::project_cli_limit_in_tx(db, project_id)?;
        let limits = self.host.limits();

        let (manual_total, manual_project, weights, quota_hook, cpu_override) = {
            let state = self
                .host
                .admission
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (
                state.manual_total(),
                state.manual_for_project(project_id),
                state.weights,
                state.quota_hook.clone(),
                state.active_cpu_units_override,
            )
        };

        let mut quota_warnings = Vec::new();
        let quota_outcome = if let Some(hook) = quota_hook {
            hook.check_quota(
                project_id,
                execution_id,
                priority,
                backend,
                limits.quota_limit_percent,
            )
        } else {
            self.evaluate_host_quota_admission_in_tx(
                db,
                project_id,
                execution_id,
                priority,
                backend,
                limits.quota_limit_percent,
            )
        };
        match quota_outcome {
            QuotaAdmissionOutcome::NotApplicable | QuotaAdmissionOutcome::Allow => {}
            QuotaAdmissionOutcome::AllowWithWarning(warning) => {
                quota_warnings.push(warning);
            }
            QuotaAdmissionOutcome::Wait(reason) => {
                self.record_wait_reason(execution_id, reason.clone());
                return Ok(AdmissionDecision::Wait { reason });
            }
        }

        let terminal_manual_total = self
            .terminal_service
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map_or(0u32, |svc| {
                svc.manual_run_count().min(u32::MAX as usize) as u32
            });
        let effective_manual_total = manual_total.max(terminal_manual_total);

        let total_active = auto_total.saturating_add(effective_manual_total);
        let project_active = auto_project.saturating_add(manual_project);
        let light = self.sample_resources_light(total_active);
        let active_cpu_units = cpu_override.unwrap_or(light.active_cpu_units);

        // G6: expire reservations whose Job Object is now measured by the light probe (or past
        // grace), sum remaining pending unmeasured weights, and raise idle static weight if live
        // Job Object telemetry already observed a higher per-CLI peak.
        let now = self.clock.now();
        let now_awake = ikore_terminal::awake::now();
        let measured_execution_ids: HashSet<String> = light
            .owners
            .iter()
            .filter(|o| o.active_processes > 0 || o.working_set_bytes > 0 || o.private_bytes > 0)
            .filter_map(|o| o.execution_id.clone())
            .collect();
        let (pending_reserved_bytes, effective_cli_weight) = {
            let mut state = self
                .host
                .admission
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let reserved = state.reconcile_pending_ram(
                &measured_execution_ids,
                now,
                now_awake,
                limits.ram_reservation_grace_ms,
                execution_id,
            );
            let live_max = light
                .owners
                .iter()
                .filter(|owner| {
                    owner
                        .execution_id
                        .as_deref()
                        .and_then(|eid| state.admitted_backends.get(eid).copied())
                        == Some(backend)
                })
                .map(|owner| owner.working_set_bytes.max(owner.private_bytes))
                .max()
                .unwrap_or(0);
            (reserved, weights.bytes_for(backend).max(live_max))
        };

        let mut decision = evaluate_capacity(CapacityInput {
            project_id,
            execution_id,
            priority,
            total_active,
            project_active,
            project_cap,
            active_cpu_units,
            total_ram_bytes: light.system_memory.total_bytes,
            available_ram_bytes: light.system_memory.available_bytes,
            pending_reserved_bytes,
            cli_weight_bytes: effective_cli_weight,
            limits,
        });
        if let AdmissionDecision::Admit { warnings } = &mut decision {
            warnings.extend(quota_warnings);
        }

        let mut state = self
            .host
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match &decision {
            AdmissionDecision::Admit { warnings } => {
                state.waiting.remove(execution_id);
                state
                    .admitted_backends
                    .insert(execution_id.to_owned(), backend);
                if !measured_execution_ids.contains(execution_id) {
                    state.pending_ram_reservations.insert(
                        execution_id.to_owned(),
                        PendingRamReservation {
                            weight_bytes: effective_cli_weight,
                            admitted_at: now,
                            admitted_awake: now_awake,
                        },
                    );
                }
                state.sync_warnings(warnings);
                if warnings.is_empty()
                    && active_cpu_units.saturating_add(1) < limits.cpu_warning_active_units
                {
                    state.warnings.remove("cpu_foreground_knee");
                }
            }
            AdmissionDecision::Wait { reason } => {
                state
                    .waiting
                    .insert(execution_id.to_owned(), reason.clone());
            }
        }
        Ok(decision)
    }

    /// Public entry point for unified automatic admission outside a caller transaction.
    pub fn evaluate_execution_admission(
        &self,
        project_id: &str,
        execution_id: &str,
        priority: AdmissionPriority,
        backend: Option<CliBackend>,
    ) -> Result<AdmissionDecision, Error> {
        let db = self.connection()?;
        self.admit_execution_in_tx(&db, project_id, execution_id, priority, backend)
    }

    /// Registers a developer-triggered manual execution (`F28-Q27`).
    ///
    /// Manual runs count toward used capacity so automatic scheduling accounts for them,
    /// but they NEVER block and NEVER enter the queue — above the cap or RAM reserve they
    /// return advisory warnings only.
    pub fn admit_manual_execution(
        &self,
        project_id: &str,
        execution_id: &str,
        backend: Option<CliBackend>,
    ) -> Result<ManualExecutionGuard, Error> {
        let db = self.connection()?;
        let (auto_total, auto_project) = Self::active_slot_counts_in_tx(&db, project_id)?;
        let project_cap = Self::project_cli_limit_in_tx(&db, project_id)?;
        let limits = self.host.limits();

        let (manual_total_after, manual_project_after, weights) = {
            let mut state = self
                .host
                .admission
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state
                .manual_executions
                .insert(execution_id.to_owned(), project_id.to_owned());
            state.waiting.remove(execution_id);
            (
                state.manual_total(),
                state.manual_for_project(project_id),
                state.weights,
            )
        };

        let total_after = auto_total.saturating_add(manual_total_after);
        let project_after = auto_project.saturating_add(manual_project_after);
        let light = self.sample_resources_light(total_after);
        let now = self.clock.now();
        let now_awake = ikore_terminal::awake::now();
        let measured_execution_ids: HashSet<String> = light
            .owners
            .iter()
            .filter(|o| o.active_processes > 0 || o.working_set_bytes > 0 || o.private_bytes > 0)
            .filter_map(|o| o.execution_id.clone())
            .collect();
        let (pending_reserved_bytes, required) = {
            let mut state = self
                .host
                .admission
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let reserved = state.reconcile_pending_ram(
                &measured_execution_ids,
                now,
                now_awake,
                limits.ram_reservation_grace_ms,
                execution_id,
            );
            let live_max = light
                .owners
                .iter()
                .filter(|owner| {
                    owner
                        .execution_id
                        .as_deref()
                        .and_then(|eid| state.admitted_backends.get(eid).copied())
                        == Some(backend)
                })
                .map(|owner| owner.working_set_bytes.max(owner.private_bytes))
                .max()
                .unwrap_or(0);
            let weight = weights.bytes_for(backend).max(live_max);
            state
                .admitted_backends
                .insert(execution_id.to_owned(), backend);
            if !measured_execution_ids.contains(execution_id) {
                state.pending_ram_reservations.insert(
                    execution_id.to_owned(),
                    PendingRamReservation {
                        weight_bytes: weight,
                        admitted_at: now,
                        admitted_awake: now_awake,
                    },
                );
            }
            (reserved, weight)
        };
        let mut warnings = Vec::new();
        if total_after > limits.max_concurrent_clis {
            warnings.push(AdmissionWarning::ManualExceedsGlobalCap {
                active: total_after,
                cap: limits.max_concurrent_clis,
            });
        }
        if let Some(cap) = project_cap
            && project_after > cap
        {
            warnings.push(AdmissionWarning::ManualExceedsProjectCap {
                project_id: project_id.to_owned(),
                active: project_after,
                cap,
            });
        }
        if light.system_memory.total_bytes > 0 {
            let reserve_bytes = (u128::from(light.system_memory.total_bytes)
                * u128::from(limits.ram_reserve_percent)
                / 100) as u64;
            let effective_available = light
                .system_memory
                .available_bytes
                .saturating_sub(pending_reserved_bytes);
            if effective_available.saturating_sub(required) < reserve_bytes {
                warnings.push(AdmissionWarning::ManualLowRam {
                    available_bytes: effective_available,
                    reserve_bytes,
                });
            }
        }
        if !warnings.is_empty() {
            let mut state = self
                .host
                .admission
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.sync_warnings(&warnings);
        }
        Ok(ManualExecutionGuard {
            service: self.clone(),
            execution_id: execution_id.to_owned(),
            warnings,
        })
    }

    pub(crate) fn record_wait_reason(&self, execution_id: &str, reason: WaitReason) {
        let mut state = self
            .host
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.pending_ram_reservations.remove(execution_id);
        state.waiting.insert(execution_id.to_owned(), reason);
    }

    /// Removes wait reasons and manual-run accounting when an execution ends, cancels, or is deleted (Lesson 8).
    pub fn clear_execution_admission_state(&self, execution_id: &str) {
        self.host
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear_execution(execution_id);
    }

    #[must_use]
    pub fn admission_wait_reason(&self, execution_id: &str) -> Option<WaitReason> {
        self.host
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .waiting
            .get(execution_id)
            .cloned()
    }

    pub fn admission_status(&self) -> Result<AdmissionStatusSnapshot, Error> {
        let db = self.connection()?;
        let (auto_total, _) = Self::active_slot_counts_in_tx(&db, "")?;
        let limits = self.host.limits();
        let viewing_execution = self.viewing_execution();
        let (manual_total, waiting, warnings, cpu_override) = {
            let state = self
                .host
                .admission
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (
                state.manual_total(),
                state.waiting.clone(),
                state.warnings.values().cloned().collect::<Vec<_>>(),
                state.active_cpu_units_override,
            )
        };
        let terminal_manual_total = self
            .terminal_service
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map_or(0u32, |svc| {
                svc.manual_run_count().min(u32::MAX as usize) as u32
            });
        let effective_manual_total = manual_total.max(terminal_manual_total);
        let total_active = auto_total.saturating_add(effective_manual_total);
        let light = self.sample_resources_light(total_active);
        let active_cpu_units = cpu_override.unwrap_or(light.active_cpu_units);
        Ok(AdmissionStatusSnapshot {
            active_automatic_clis: auto_total,
            active_manual_clis: effective_manual_total,
            total_active_clis: total_active,
            global_cli_cap: limits.max_concurrent_clis,
            active_cpu_units,
            cpu_warning_knee: limits.cpu_warning_active_units,
            ram_band: light.ram_band,
            load_band: light.load_band,
            viewing_execution,
            waiting,
            warnings,
        })
    }
}
