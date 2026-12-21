//! Opt-in per-agent fallback with project-filtered reserve models (`I28`, `N38`, `N42`, `N43`,
//! `N107`, `N108`).
//!
//! Replaces the legacy blind CLI ladder (`elect_next_backend`):
//! - Disabled by default (`N42`): never switches CLI or model automatically unless explicitly
//!   enabled on that agent.
//! - Triggers ONLY on `QuotaExhausted` or `AccountQuotaLimit` — **never** on timeout, turns,
//!   tokens, process crash, context full, or auth failure (`N43`, `N108`).
//! - Reserves come from `AgentFallbackConfigV1` (`backend`, `model` — never an account in the
//!   shared pipeline file) and are filtered against the project's allowed models (`N38`) and
//!   resolved against each backend's project-chosen account (`N107`).
//! - Never switches accounts on the same backend automatically (`N107`).
//! - Preserves file ownership (`N35`) and keeps requeued pulsation jobs claimable after bumping
//!   `pulsations.state_version`.

use chrono::{DateTime, Utc};
use ikore_contracts::AgentRole;
use ikore_contracts::pipeline_file::{AgentFallbackConfigV1, AgentFallbackReserveV1};
use ikore_terminal::{CliBackend, CliFailureDetails, normalize_legacy_failure_code};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::accounts::SwitchAccountOption;
use super::quota_runtime::{DEFAULT_PIPELINE_ID, format_quota_wait_status};
use crate::persistence_service::{Job, PersistenceService, PersistenceServiceError as Error};

/// Failure cause evaluated by the opt-in fallback engine (`N43`, `N108`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackTrigger {
    QuotaExhausted,
    AccountQuotaLimit,
    Timeout,
    TurnsExceeded,
    TokensExceeded,
    ProcessFailed,
    ContextFull,
    AuthExpired,
    PermissionDenied,
}

impl FallbackTrigger {
    /// Strict `N43` / `N108` guard: ONLY quota exhaustion or account usage cap may trigger
    /// automatic fallback. Timeout, turns, tokens, and other failures MUST stop the execution.
    #[must_use]
    pub const fn may_trigger_automatic_fallback(self) -> bool {
        matches!(self, Self::QuotaExhausted | Self::AccountQuotaLimit)
    }

    #[must_use]
    pub fn from_error_code(code: &str) -> Self {
        match normalize_legacy_failure_code(code) {
            "quota_exhausted" => Self::QuotaExhausted,
            "quota_limit" => Self::AccountQuotaLimit,
            "cli_timeout" | "cli_inactivity_timeout" => Self::Timeout,
            "turns_exceeded" => Self::TurnsExceeded,
            "cli_output_budget_exceeded" | "cli_output_truncated" | "tokens_exceeded" => {
                Self::TokensExceeded
            }
            "cli_context_full" => Self::ContextFull,
            "cli_auth_required" => Self::AuthExpired,
            "cli_permission_denied" => Self::PermissionDenied,
            _ => Self::ProcessFailed,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::QuotaExhausted => "quota_exhausted",
            Self::AccountQuotaLimit => "account_quota_limit",
            Self::Timeout => "timeout",
            Self::TurnsExceeded => "turns_exceeded",
            Self::TokensExceeded => "tokens_exceeded",
            Self::ProcessFailed => "process_failed",
            Self::ContextFull => "context_full",
            Self::AuthExpired => "auth_expired",
            Self::PermissionDenied => "permission_denied",
        }
    }
}

/// Reserve candidate presented first inside a human quota alert (`I28`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReserveAlertOption {
    pub backend: CliBackend,
    pub model: String,
    pub account_id: String,
    pub account_label: String,
    /// True when this reserve uses the same `(backend, account)` whose quota is exhausted.
    pub shares_exhausted_quota: bool,
    /// True when the project permits `(backend, model)` (`N38`).
    pub permitted_by_project: bool,
}

/// Human-facing alert emitted when fallback is disabled, blocked by `N43`, or has no eligible reserve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaFailureAlert {
    pub execution_id: String,
    pub exhausted_backend: CliBackend,
    pub exhausted_account_id: String,
    pub exhausted_account_label: String,
    pub wait_status_text: String,
    /// Configured reserves listed FIRST, marking those sharing the exhausted quota (`I28`).
    pub reserve_options: Vec<ReserveAlertOption>,
    /// Additional models allowed by the project after the agent's reserves.
    pub other_permitted_models: Vec<(CliBackend, String)>,
    /// Human-only `"Switch to account X"` choices (only when the project permits another account;
    /// NEVER selected automatically, `I27` / `N107`).
    pub account_switch_options: Vec<SwitchAccountOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FallbackEvaluation {
    Switched {
        to_backend: CliBackend,
        to_model: String,
        to_account_id: String,
        notice: String,
        history_id: i64,
    },
    AlertOnly {
        alert: QuotaFailureAlert,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FallbackHistoryEntry {
    pub id: i64,
    pub execution_id: String,
    pub project_id: String,
    pub agent_id: String,
    pub from_backend: CliBackend,
    pub from_model: Option<String>,
    pub from_account_id: String,
    pub to_backend: CliBackend,
    pub to_model: String,
    pub to_account_id: String,
    pub reason: String,
    pub created_at: String,
}

pub struct FallbackRequest<'a> {
    pub project_id: &'a str,
    pub pipeline_id: &'a str,
    pub execution_id: &'a str,
    pub agent_id: &'a str,
    pub current_backend: CliBackend,
    pub current_model: Option<&'a str>,
    pub trigger: FallbackTrigger,
    pub reset_at: Option<DateTime<Utc>>,
    pub auto_resume: bool,
    pub config_override: Option<&'a AgentFallbackConfigV1>,
    pub permitted_switch_account_ids: Option<&'a [String]>,
}

/// Result of evaluating opt-in reserve fallback on a real CLI failure (`G2`, `G3`, `I28`).
#[derive(Debug, Clone)]
pub(crate) enum ReserveFallbackAttempt {
    Switched,
    NotSwitched {
        alert: Option<QuotaFailureAlert>,
        backend: Option<CliBackend>,
    },
}

impl ReserveFallbackAttempt {
    #[cfg(test)]
    pub(crate) fn switched(&self) -> bool {
        matches!(self, Self::Switched)
    }
}

impl PersistenceService {
    /// Replaces the project's allowed `(backend, model)` list (`N38`).
    pub fn set_project_allowed_models(
        &self,
        project_id: &str,
        models: &[(CliBackend, String)],
    ) -> Result<(), Error> {
        let now = self.clock.now().to_rfc3339();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM project_allowed_models WHERE project_id=?1",
            [project_id],
        )?;
        for (backend, model) in models {
            let trimmed = model.trim();
            if trimmed.is_empty() {
                continue;
            }
            tx.execute(
                "INSERT INTO project_allowed_models(project_id, backend, model, updated_at)
                 VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(project_id, backend, model) DO UPDATE SET updated_at=excluded.updated_at",
                params![project_id, backend.as_str(), trimmed, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_project_allowed_models(
        &self,
        project_id: &str,
    ) -> Result<Vec<(CliBackend, String)>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT backend, model FROM project_allowed_models
             WHERE project_id=?1
             ORDER BY backend ASC, model ASC",
        )?;
        let rows = stmt
            .query_map([project_id], |row| {
                let backend_raw: String = row.get(0)?;
                Ok((
                    CliBackend::parse(&backend_raw).unwrap_or(CliBackend::Custom),
                    row.get::<_, String>(1)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Persists an agent's opt-in fallback configuration (`I28`, `N108`).
    pub fn set_agent_fallback_config(
        &self,
        project_id: &str,
        pipeline_id: &str,
        agent_id: &str,
        config: &AgentFallbackConfigV1,
    ) -> Result<(), Error> {
        let reserves_json = serde_json::to_string(&config.reserves)
            .map_err(|e| Error::Validation(e.to_string()))?;
        let db = self.connection()?;
        db.execute(
            "INSERT INTO agent_fallback_configs(project_id, pipeline_id, agent_id, enabled, reserves_json, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(project_id, pipeline_id, agent_id) DO UPDATE
               SET enabled=excluded.enabled,
                   reserves_json=excluded.reserves_json,
                   updated_at=excluded.updated_at",
            params![
                project_id,
                pipeline_id,
                agent_id,
                i64::from(config.enabled),
                reserves_json,
                self.clock.now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn agent_fallback_config(
        &self,
        project_id: &str,
        pipeline_id: &str,
        agent_id: &str,
    ) -> Result<AgentFallbackConfigV1, Error> {
        let db = self.connection()?;
        let row: Option<(i64, String)> = db
            .query_row(
                "SELECT enabled, reserves_json FROM agent_fallback_configs
                 WHERE project_id=?1 AND pipeline_id=?2 AND agent_id=?3",
                params![project_id, pipeline_id, agent_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((enabled, reserves_json)) = row else {
            return Ok(AgentFallbackConfigV1::default());
        };
        let reserves: Vec<AgentFallbackReserveV1> =
            serde_json::from_str(&reserves_json).unwrap_or_default();
        Ok(AgentFallbackConfigV1 {
            enabled: enabled != 0,
            reserves,
        })
    }

    /// Evaluates opt-in fallback for an agent failure (`I28`, `N38`, `N42`, `N43`, `N107`, `N108`).
    ///
    /// Guarantees:
    /// - Never switches on timeout, turns, tokens, or non-quota faults (`N43`).
    /// - Never rotates accounts automatically (`N107`).
    /// - Filters reserves against project-allowed models (`N38`) and skips reserves sharing the
    ///   exhausted `(backend, account)` quota.
    /// - Records every automatic reserve switch in `agent_fallback_history`.
    pub fn evaluate_agent_fallback(
        &self,
        request: FallbackRequest<'_>,
    ) -> Result<FallbackEvaluation, Error> {
        let config = match request.config_override {
            Some(cfg) => cfg.clone(),
            None => self.agent_fallback_config(
                request.project_id,
                request.pipeline_id,
                request.agent_id,
            )?,
        };
        let current_account =
            self.resolve_project_cli_account(request.project_id, request.current_backend)?;
        let allowed_models = self.list_project_allowed_models(request.project_id)?;
        let prior_switches = self.list_agent_fallback_history(request.execution_id)?;

        let mut reserve_options = Vec::with_capacity(config.reserves.len());
        for reserve in &config.reserves {
            let Some(backend) = CliBackend::parse(&reserve.backend) else {
                continue;
            };
            let reserve_account = self.resolve_project_cli_account(request.project_id, backend)?;
            let shares_exhausted_quota = backend == request.current_backend
                && reserve_account.account_id == current_account.account_id;
            let permitted_by_project = allowed_models.is_empty()
                || allowed_models
                    .iter()
                    .any(|(b, m)| *b == backend && m == &reserve.model);
            reserve_options.push(ReserveAlertOption {
                backend,
                model: reserve.model.clone(),
                account_id: reserve_account.account_id,
                account_label: reserve_account.label,
                shares_exhausted_quota,
                permitted_by_project,
            });
        }

        // Attempt automatic switch ONLY when explicitly enabled AND trigger is quota/account cap (`N43`).
        if config.enabled && request.trigger.may_trigger_automatic_fallback() {
            let candidate = reserve_options.iter().find(|opt| {
                opt.permitted_by_project
                    && !opt.shares_exhausted_quota
                    // Never rotate accounts on the same backend automatically (`N107`).
                    && opt.backend != request.current_backend
                    && !prior_switches.iter().any(|entry| {
                        entry.to_backend == opt.backend && entry.to_model == opt.model
                    })
            });
            if let Some(chosen) = candidate {
                let now = self.clock.now().to_rfc3339();
                let mut db = self.connection()?;
                let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                let (history_id, notice) =
                    record_switch_in(&tx, &request, &current_account.account_id, chosen, now)?;
                tx.commit()?;
                return Ok(FallbackEvaluation::Switched {
                    to_backend: chosen.backend,
                    to_model: chosen.model.clone(),
                    to_account_id: chosen.account_id.clone(),
                    notice,
                    history_id,
                });
            }
        }

        let other_permitted_models = allowed_models
            .into_iter()
            .filter(|(b, m)| {
                !reserve_options
                    .iter()
                    .any(|opt| opt.backend == *b && opt.model == *m)
            })
            .collect();
        let account_switch_options = self.list_project_permitted_switch_accounts(
            request.project_id,
            request.current_backend,
            &current_account.account_id,
            request.permitted_switch_account_ids,
        )?;
        Ok(FallbackEvaluation::AlertOnly {
            alert: QuotaFailureAlert {
                execution_id: request.execution_id.to_owned(),
                exhausted_backend: request.current_backend,
                exhausted_account_id: current_account.account_id,
                exhausted_account_label: current_account.label,
                wait_status_text: format_quota_wait_status(request.reset_at, request.auto_resume),
                reserve_options,
                other_permitted_models,
                account_switch_options,
            },
        })
    }

    pub fn list_agent_fallback_history(
        &self,
        execution_id: &str,
    ) -> Result<Vec<FallbackHistoryEntry>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT id, execution_id, project_id, agent_id,
                    from_backend, from_model, from_account_id,
                    to_backend, to_model, to_account_id, reason, created_at
             FROM agent_fallback_history
             WHERE execution_id=?1
             ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map([execution_id], |row| {
                let from_b: String = row.get(4)?;
                let to_b: String = row.get(7)?;
                Ok(FallbackHistoryEntry {
                    id: row.get(0)?,
                    execution_id: row.get(1)?,
                    project_id: row.get(2)?,
                    agent_id: row.get(3)?,
                    from_backend: CliBackend::parse(&from_b).unwrap_or(CliBackend::Custom),
                    from_model: row.get(5)?,
                    from_account_id: row.get(6)?,
                    to_backend: CliBackend::parse(&to_b).unwrap_or(CliBackend::Custom),
                    to_model: row.get(8)?,
                    to_account_id: row.get(9)?,
                    reason: row.get(10)?,
                    created_at: row.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Production replacement for the retired blind CLI ladder (`elect_next_backend`) (`I28`, `N108`).
    ///
    /// Called on CLI failure in `persistence_service.rs`:
    /// - Returns `NotSwitched { alert: None, .. }` immediately unless the failure is `quota_exhausted`
    ///   (or legacy `cli_rate_limited` / `quota_limit`).
    /// - Evaluates `evaluate_agent_fallback` even when opt-in fallback is disabled so the quota wait
    ///   alert (`G2`, `G3`) always carries project-filtered reserves first (marking those sharing the
    ///   exhausted quota) plus human-only `"Switch to account X"` choices.
    /// - When a permitted reserve is selected (opt-in enabled), writes `pulse_execution_overrides`,
    ///   records `agent_fallback_history`, bumps `pulsations.state_version`, and keeps the requeued
    ///   job's `state_version` in sync so it remains claimable.
    pub(crate) fn try_optional_reserve_fallback(
        &self,
        job: &Job,
        error_code: &str,
        diagnostic: &str,
        details: Option<&CliFailureDetails>,
    ) -> Result<ReserveFallbackAttempt, Error> {
        let trigger = FallbackTrigger::from_error_code(error_code);
        if !trigger.may_trigger_automatic_fallback() {
            return Ok(ReserveFallbackAttempt::NotSwitched {
                alert: None,
                backend: details.and_then(|d| d.backend),
            });
        }
        let Some(pulsation_id) = job.pulsation_id.clone() else {
            return Ok(ReserveFallbackAttempt::NotSwitched {
                alert: None,
                backend: details.and_then(|d| d.backend),
            });
        };
        let Some(stage) = Self::stage_from_job_kind(&job.kind) else {
            return Ok(ReserveFallbackAttempt::NotSwitched {
                alert: None,
                backend: details.and_then(|d| d.backend),
            });
        };
        let role = AgentRole::for_stage(stage.as_db_value());
        let pipeline_id = self
            .execution_pipeline_id(&pulsation_id)
            .unwrap_or_else(|| DEFAULT_PIPELINE_ID.to_owned());

        let (project_id, current_backend, current_model) = {
            let db = self.connection()?;
            let project_id: Option<String> = db
                .query_row(
                    "SELECT project_id FROM pulsations WHERE id=?1",
                    [&pulsation_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(project_id) = project_id else {
                return Ok(ReserveFallbackAttempt::NotSwitched {
                    alert: None,
                    backend: details.and_then(|d| d.backend),
                });
            };
            let row: Option<(Option<String>, Option<String>)> = db
                .query_row(
                    "SELECT backend, model FROM terminal_runs
                     WHERE pulsation_id=?1 AND agent_role=?2
                     ORDER BY created_at DESC LIMIT 1",
                    params![pulsation_id, role.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let (backend_from_run, model) = row.unwrap_or((None, None));
            let resolved_backend = details
                .and_then(|d| d.backend)
                .or_else(|| backend_from_run.as_deref().and_then(CliBackend::parse))
                .or_else(|| {
                    Self::resolve_role_cli_backend_in_tx(
                        &db,
                        &project_id,
                        Some(&pulsation_id),
                        role,
                    )
                });
            let Some(backend) = resolved_backend else {
                return Ok(ReserveFallbackAttempt::NotSwitched {
                    alert: None,
                    backend: None,
                });
            };
            (project_id, backend, model)
        };

        let reset_at = details
            .and_then(|d| d.quota_reset_at.as_deref())
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map(|dt| dt.with_timezone(&Utc));

        let evaluation = self.evaluate_agent_fallback(FallbackRequest {
            project_id: &project_id,
            pipeline_id: &pipeline_id,
            execution_id: &pulsation_id,
            agent_id: role.as_str(),
            current_backend,
            current_model: current_model.as_deref(),
            trigger,
            reset_at,
            auto_resume: true,
            config_override: None,
            permitted_switch_account_ids: None,
        })?;

        let (to_backend, notice) = match evaluation {
            FallbackEvaluation::Switched {
                to_backend, notice, ..
            } => (to_backend, notice),
            FallbackEvaluation::AlertOnly { alert } => {
                return Ok(ReserveFallbackAttempt::NotSwitched {
                    alert: Some(alert),
                    backend: Some(current_backend),
                });
            }
        };

        let mut connection = self.connection()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current = Self::find_pulsation_by_id(&transaction, &pulsation_id)?
            .ok_or_else(|| Error::NotFound("The job's pulsation was not found.".to_string()))?;
        if current.status != crate::persistence_service::PulsationStatus::Running
            || current.stage != stage
        {
            transaction.commit()?;
            return Ok(ReserveFallbackAttempt::NotSwitched {
                alert: None,
                backend: Some(current_backend),
            });
        }
        let now = Self::now_iso();
        transaction.execute(
            "INSERT INTO pulse_execution_overrides(pulsation_id,agent_role,execution_mode,backend,source_checkpoint_id,created_at)
             VALUES(?1,?2,'cli_process',?3,NULL,?4)
             ON CONFLICT(pulsation_id,agent_role) DO UPDATE
               SET execution_mode='cli_process', backend=excluded.backend, source_checkpoint_id=NULL",
            params![pulsation_id, role.as_str(), to_backend.as_str(), now],
        )?;
        Self::transition_pulsation(
            &transaction,
            &current,
            crate::persistence_service::PulsationStatus::Planning,
            stage,
            "cli_reserve_fallback_elected",
            Some(&notice),
        )?;
        let changed = transaction.execute(
            "UPDATE jobs SET status='pending',generation=generation+1,available_at=NULL,last_error=?2,updated_at=?3,
             state_version=(SELECT state_version FROM pulsations WHERE id=?4)
             WHERE id=?1 AND status='running'",
            params![job.id, diagnostic, now, pulsation_id],
        )?;
        if changed != 1 {
            return Err(Error::Validation(
                "The job was no longer running when the reserve fallback was applied.".to_string(),
            ));
        }
        transaction.commit()?;
        self.wake_scheduler();
        Ok(ReserveFallbackAttempt::Switched)
    }
}

/// Intersection used both when issuing a mandate and at dispatch. Resolving the
/// configured account here must be read-only inside the caller's transaction.
pub(crate) fn approved_reserves_in(
    db: &rusqlite::Connection,
    project: &str,
    role: &str,
    from: &str,
    model: &str,
) -> Result<Vec<crate::orchestration::mandate::ModelReserve>, Error> {
    let json: Option<String> = db
        .query_row(
            "SELECT reserves_json FROM agent_fallback_configs
          WHERE project_id=?1 AND pipeline_id=?2 AND agent_id=?3 AND enabled=1",
            params![project, super::quota_runtime::DEFAULT_PIPELINE_ID, role],
            |r| r.get(0),
        )
        .optional()?;
    let Some(json) = json else {
        return Ok(Vec::new());
    };
    let reserves: Vec<AgentFallbackReserveV1> = serde_json::from_str(&json)
        .map_err(|_| Error::Validation("The fallback configuration is invalid.".into()))?;
    let account = |backend: &str| -> Result<String, Error> {
        Ok(db
            .query_row(
                "SELECT account_id FROM project_cli_accounts WHERE project_id=?1 AND backend=?2",
                params![project, backend],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_else(|| super::accounts::PRIMARY_ACCOUNT_ID.into()))
    };
    let mut allowed = Vec::new();
    for reserve in reserves {
        let Some(backend) = CliBackend::parse(&reserve.backend) else {
            continue;
        };
        if backend == CliBackend::Custom
            || backend.as_str() == from
            || reserve.model.trim().is_empty()
        {
            continue;
        }
        let permitted:bool=db.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM project_allowed_models WHERE project_id=?1)
               OR EXISTS(SELECT 1 FROM project_allowed_models WHERE project_id=?1 AND backend=?2 AND model=?3)",
            params![project,backend.as_str(),reserve.model],|r|r.get(0)
        )?;
        if permitted {
            allowed.push(crate::orchestration::mandate::ModelReserve {
                role: role.to_owned(),
                from_backend: from.to_owned(),
                from_model: model.to_owned(),
                from_account_id: account(from)?,
                backend: backend.as_str().to_owned(),
                model: reserve.model,
                account_id: account(backend.as_str())?,
            });
        }
    }
    Ok(allowed)
}

/// Commit the election and timeline entry with the operation spending its permit.
pub(crate) fn record_switch_in(
    tx: &rusqlite::Connection,
    request: &FallbackRequest<'_>,
    account_id: &str,
    chosen: &ReserveAlertOption,
    now: String,
) -> Result<(i64, String), Error> {
    tx.execute(
        "INSERT INTO agent_fallback_history(
                        execution_id, project_id, agent_id,
                        from_backend, from_model, from_account_id,
                        to_backend, to_model, to_account_id, reason, created_at
                     ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            request.execution_id,
            request.project_id,
            request.agent_id,
            request.current_backend.as_str(),
            request.current_model,
            account_id,
            chosen.backend.as_str(),
            chosen.model,
            chosen.account_id,
            request.trigger.as_str(),
            now
        ],
    )?;
    let history_id = tx.last_insert_rowid();
    let notice = format!(
        "Switched {} from {} to reserve {} ({}) after {}.",
        request.agent_id,
        request.current_backend.label(),
        chosen.backend.label(),
        chosen.model,
        request.trigger.as_str()
    );
    let _ = super::timeline::append_host_event_in_tx(
        tx,
        &super::timeline::TimelineEventInput {
            execution_id: request.execution_id.to_owned(),
            run_id: format!("host-fallback:{}", request.execution_id),
            project_id: request.project_id.to_owned(),
            agent_id: super::agent_names::coerce_agent_id(request.agent_id),
            agent_label_at_event: None,
            sequence: 0,
            kind: super::timeline::TimelineEventKind::FallbackSwitch,
            occurred_at: now,
            tokens: super::timeline::TimelineTokenUsage::default(),
            summary: notice.clone(),
            payload: serde_json::json!({
                "source": "host_fallback",
                "fromBackend": request.current_backend.as_str(),
                "fromModel": request.current_model,
                "fromAccountId": account_id,
                "toBackend": chosen.backend.as_str(),
                "toModel": chosen.model,
                "toAccountId": chosen.account_id,
                "reason": request.trigger.as_str(),
            }),
            identifiers: vec![
                request.agent_id.to_owned(),
                chosen.backend.as_str().to_owned(),
                chosen.model.clone(),
            ],
        },
    )?;
    Ok((history_id, notice))
}
