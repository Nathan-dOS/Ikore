//! Runtime agent permissions, actionable permission refusals (`I33`, `N113`),
//! local permission overrides (`N9`), and CLI subagent audit records (`I35`, `N115`).

use std::collections::HashMap;
use std::sync::PoisonError;

use chrono::Utc;
use ikore_contracts::custom_pipeline::AgentSkyRole;
use ikore_contracts::pipeline_file::{AgentPermissionsV1, AllowedCommandV1};
use ikore_contracts::stages::PulsationStage;
use ikore_terminal::{CliBackend, RecordedSubagentRun};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::timeline_redaction::redact_or_omit;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

/// Exact reply returned to an agent when a bridged tool call falls outside its grant (`I33`).
pub const REFUSED_OUTSIDE_PERMISSION_REPLY: &str = "refused: outside permission";

/// History entry text for a refused tool request (`I33`, `N113`).
#[must_use]
pub fn permission_refusal_history_text(action: &str, agent_label: &str) -> String {
    format!("The app refused {action} for agent {agent_label}")
}

/// What the audit row of a refusal keeps: the action, and the history line built from texts
/// already redacted, never redacted after they are put together.
pub(super) fn refusal_texts(action: &str, agent_label: &str) -> (String, String) {
    let action = redact_or_omit(action);
    let display_text = permission_refusal_history_text(&action, &redact_or_omit(agent_label));
    (action, display_text)
}

/// Non-blocking alert text for a refused tool request (`I33`, `N113`).
///
/// Intentionally carries no changing counter so alerts deduplicate cleanly by
/// `(execution_id, agent_id, action)` (Lesson 8).
#[must_use]
pub fn permission_refusal_alert_text(agent_label: &str, action: &str) -> String {
    format!(
        "Agent {agent_label} requested {action}, which is not in its permission. Make the prompt more specific or add the permission."
    )
}

/// Which permission bucket a local override extends for subsequent executions (`N9`, `N60`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionOverrideKind {
    ReadFolder,
    WriteFolder,
    RunCommand,
    ExternalMcp,
    AskDeveloper,
    Internet,
}

impl PermissionOverrideKind {
    pub const fn as_db_value(self) -> &'static str {
        match self {
            Self::ReadFolder => "read_folder",
            Self::WriteFolder => "write_folder",
            Self::RunCommand => "run_command",
            Self::ExternalMcp => "external_mcp",
            Self::AskDeveloper => "ask_developer",
            Self::Internet => "internet",
        }
    }

    pub fn parse_db_value(raw: &str) -> Option<Self> {
        match raw {
            "read_folder" => Some(Self::ReadFolder),
            "write_folder" => Some(Self::WriteFolder),
            "run_command" => Some(Self::RunCommand),
            "external_mcp" => Some(Self::ExternalMcp),
            "ask_developer" => Some(Self::AskDeveloper),
            "internet" => Some(Self::Internet),
            _ => None,
        }
    }
}

/// Typed suggestion carried by a non-blocking permission refusal alert (`I33`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionRefusalAction {
    /// "Edit the prompt"
    EditPrompt { agent_id: String, label: String },
    /// "Add to the agent's permission" (takes effect on subsequent executions, `N9`).
    AddPermission {
        project_id: String,
        agent_id: String,
        action_kind: PermissionOverrideKind,
        action_value: String,
        label: String,
    },
}

/// Who is attempting to approve a permission override (`I33`: no agent may approve another agent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionGrantActor {
    Developer,
    Agent { agent_id: String },
}

/// One local permission as Settings lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionOverrideRow {
    pub agent_id: String,
    pub agent_label: String,
    pub kind: PermissionOverrideKind,
    pub value: String,
}

/// Suggested override extracted from a refused tool call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestedPermissionOverride {
    pub kind: PermissionOverrideKind,
    pub value: String,
}

/// Deduplicated non-blocking alert emitted for `(execution_id, agent_id, action)` (`I33`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRefusalAlert {
    pub execution_id: String,
    pub project_id: String,
    pub agent_id: String,
    pub agent_label: String,
    pub action: String,
    pub message: String,
    pub count: u64,
    pub actions: Vec<PermissionRefusalAction>,
}

/// One persisted audit record from `permission_refusal_events` (`V93`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionRefusalRecord {
    pub id: i64,
    pub execution_id: String,
    pub project_id: String,
    pub agent_id: String,
    pub agent_label: String,
    pub action: String,
    pub display_text: String,
    pub created_at: String,
}

/// One persisted CLI subagent record from `cli_subagent_events` (`V93`, `I35`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliSubagentRecord {
    pub id: i64,
    pub execution_id: String,
    pub run_id: Option<String>,
    pub backend: String,
    pub agent_id: String,
    pub subagent_name: String,
    pub task_summary: String,
    pub allowed: bool,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct AlertKey {
    execution_id: String,
    agent_id: String,
    action: String,
}

#[derive(Default)]
pub(crate) struct PermissionAlertState {
    alerts: HashMap<AlertKey, PermissionRefusalAlert>,
}

impl PermissionAlertState {
    fn upsert(
        &mut self,
        execution_id: &str,
        project_id: &str,
        agent_id: &str,
        agent_label: &str,
        action: &str,
        suggested: Option<&SuggestedPermissionOverride>,
    ) -> PermissionRefusalAlert {
        let key = AlertKey {
            execution_id: execution_id.to_owned(),
            agent_id: agent_id.to_owned(),
            action: action.to_owned(),
        };
        let entry = self.alerts.entry(key).or_insert_with(|| {
            let mut actions = vec![PermissionRefusalAction::EditPrompt {
                agent_id: agent_id.to_owned(),
                label: "Edit the prompt".to_owned(),
            }];
            if let Some(suggestion) = suggested {
                actions.push(PermissionRefusalAction::AddPermission {
                    project_id: project_id.to_owned(),
                    agent_id: agent_id.to_owned(),
                    action_kind: suggestion.kind,
                    action_value: suggestion.value.clone(),
                    label: "Add to the agent's permission".to_owned(),
                });
            }
            PermissionRefusalAlert {
                execution_id: execution_id.to_owned(),
                project_id: project_id.to_owned(),
                agent_id: agent_id.to_owned(),
                agent_label: agent_label.to_owned(),
                action: action.to_owned(),
                message: permission_refusal_alert_text(agent_label, action),
                count: 0,
                actions,
            }
        });
        entry.count = entry.count.saturating_add(1);
        entry.clone()
    }

    fn list_for_execution(&self, execution_id: &str) -> Vec<PermissionRefusalAlert> {
        let mut out: Vec<PermissionRefusalAlert> = self
            .alerts
            .values()
            .filter(|alert| alert.execution_id == execution_id)
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            a.agent_id
                .cmp(&b.agent_id)
                .then_with(|| a.action.cmp(&b.action))
        });
        out
    }

    fn clear_execution(&mut self, execution_id: &str) {
        self.alerts
            .retain(|key, _| key.execution_id != execution_id);
    }
}

/// Default toolbox permissions for every built-in pulsation stage (`G4`, `N53`, `F28-Q32`
/// confirmed by Nathan on 2026-12-16).
///
/// Built-in default stages are strictly **read-only** (`read_files: ["."]`, zero `write_files`,
/// zero `run_commands`, zero `external_mcp`): repository changes flow through host-owned
/// candidates and publications, and offered toolbox tools are `read_file`, `git_status`, and
/// `git_diff` only. `write_file` and `run_command` appear ONLY when granted explicitly by a
/// custom pipeline contract (`3A`) or a local developer override (`agent_permission_overrides`).
#[must_use]
pub fn default_stage_permissions(_stage: PulsationStage) -> AgentPermissionsV1 {
    let mut permissions = AgentPermissionsV1::default();
    permissions.read_files.folders.push(".".to_owned());
    permissions
}

/// Default toolbox permissions inferred from an [`AgentSkyRole`] when a stage is not supplied.
#[must_use]
pub fn default_permissions_for_sky_role(role: AgentSkyRole) -> AgentPermissionsV1 {
    match role {
        AgentSkyRole::Intake => default_stage_permissions(PulsationStage::Intake),
        AgentSkyRole::Specification => default_stage_permissions(PulsationStage::Specification),
        AgentSkyRole::Contract => default_stage_permissions(PulsationStage::Contract),
        AgentSkyRole::Code => default_stage_permissions(PulsationStage::Code),
        AgentSkyRole::Test => default_stage_permissions(PulsationStage::Test),
        AgentSkyRole::Integrator => default_stage_permissions(PulsationStage::Integrator),
        AgentSkyRole::Learning => {
            let mut permissions = AgentPermissionsV1::default();
            permissions.read_files.folders.push(".".to_owned());
            permissions
        }
    }
}

fn parse_override_command(raw: &str) -> Option<AllowedCommandV1> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = serde_json::from_str::<AllowedCommandV1>(trimmed)
        && !parsed.executable.trim().is_empty()
    {
        return Some(parsed);
    }
    let mut parts = trimmed.split_whitespace();
    let executable = parts.next()?.to_owned();
    let args = parts.map(str::to_owned).collect();
    Some(AllowedCommandV1 { executable, args })
}

fn apply_override_to_permissions(
    permissions: &mut AgentPermissionsV1,
    kind: PermissionOverrideKind,
    value: &str,
) {
    let value = value.trim();
    if value.is_empty() {
        return;
    }
    match kind {
        PermissionOverrideKind::ReadFolder => {
            if !permissions.read_files.folders.iter().any(|f| f == value) {
                permissions.read_files.folders.push(value.to_owned());
            }
        }
        PermissionOverrideKind::WriteFolder => {
            if !permissions.write_files.folders.iter().any(|f| f == value) {
                permissions.write_files.folders.push(value.to_owned());
            }
            if !permissions.read_files.folders.iter().any(|f| f == value) {
                permissions.read_files.folders.push(value.to_owned());
            }
        }
        PermissionOverrideKind::RunCommand => {
            if let Some(cmd) = parse_override_command(value)
                && !permissions.run_commands.contains(&cmd)
            {
                permissions.run_commands.push(cmd);
            }
        }
        PermissionOverrideKind::ExternalMcp => {
            if !permissions.external_mcp.iter().any(|id| id == value) {
                permissions.external_mcp.push(value.to_owned());
            }
        }
        PermissionOverrideKind::AskDeveloper => {
            if value.eq_ignore_ascii_case("true") || value == "1" {
                permissions.ask_developer = true;
            }
        }
        PermissionOverrideKind::Internet => {
            if value.eq_ignore_ascii_case("true") || value == "1" {
                permissions.internet = true;
            }
        }
    }
}

fn load_overrides_in_conn(
    db: &Connection,
    project_id: &str,
    agent_id: &str,
) -> Result<Vec<(PermissionOverrideKind, String)>, Error> {
    let mut stmt = db.prepare(
        "SELECT action_kind, action_value
         FROM agent_permission_overrides
         WHERE project_id = ?1 AND agent_id = ?2
         ORDER BY created_at ASC, action_kind ASC, action_value ASC",
    )?;
    let rows = stmt
        .query_map(params![project_id, agent_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut overrides = Vec::with_capacity(rows.len());
    for (raw_kind, value) in rows {
        if let Some(kind) = PermissionOverrideKind::parse_db_value(&raw_kind) {
            overrides.push((kind, value));
        }
    }
    Ok(overrides)
}

impl PersistenceService {
    /// Records a refused out-of-permission tool request (`I33`, `N113`).
    ///
    /// Writes the audit row to `permission_refusal_events` first, then updates the
    /// deduplicated in-memory alert counter without holding the memory lock during SQLite I/O
    /// (Lesson 9). The action is the agent's text: it is redacted before anything keeps it. The
    /// suggested override stays as it came, since it has to match the next request.
    pub fn record_permission_refusal(
        &self,
        execution_id: &str,
        project_id: &str,
        agent_id: &str,
        agent_label: &str,
        action: &str,
        suggested: Option<&SuggestedPermissionOverride>,
    ) -> Result<PermissionRefusalAlert, Error> {
        let (action, display_text) = refusal_texts(action, agent_label);
        let action = action.as_str();
        let now = Utc::now().to_rfc3339();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO permission_refusal_events(
                execution_id, project_id, agent_id, agent_label, action, display_text, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                execution_id,
                project_id,
                agent_id,
                agent_label,
                action,
                display_text,
                now
            ],
        )?;
        let _ = super::timeline::append_host_event_in_tx(
            &tx,
            &super::timeline::TimelineEventInput {
                execution_id: execution_id.to_owned(),
                run_id: format!("host-permission:{execution_id}"),
                project_id: project_id.to_owned(),
                agent_id: super::agent_names::coerce_agent_id(agent_id),
                agent_label_at_event: Some(agent_label.to_owned()),
                sequence: 0,
                kind: super::timeline::TimelineEventKind::PermissionRefusal,
                occurred_at: now,
                tokens: super::timeline::TimelineTokenUsage::default(),
                summary: display_text,
                payload: serde_json::json!({
                    "source": "host_permissions",
                    "action": action,
                    "agentId": agent_id,
                    "agentLabel": agent_label,
                }),
                identifiers: vec![action.to_owned(), agent_id.to_owned()],
            },
        )?;
        tx.commit()?;

        let alert = self
            .host
            .permissions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .upsert(
                execution_id,
                project_id,
                agent_id,
                agent_label,
                action,
                suggested,
            );
        Ok(alert)
    }

    /// Lists active deduplicated permission refusal alerts for `execution_id` (`I33`).
    pub fn list_permission_refusal_alerts(
        &self,
        execution_id: &str,
    ) -> Vec<PermissionRefusalAlert> {
        self.host
            .permissions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .list_for_execution(execution_id)
    }

    /// Clears active refusal alerts for a completed or cancelled execution so no ghost alerts
    /// survive (Lesson 8). The persistent audit trail in `permission_refusal_events` remains intact.
    pub fn clear_execution_permission_alerts(&self, execution_id: &str) {
        self.host
            .permissions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear_execution(execution_id);
    }

    /// Lists the permanent audit history of permission refusals for `execution_id` (`I33`).
    pub fn list_permission_refusal_history(
        &self,
        execution_id: &str,
    ) -> Result<Vec<PermissionRefusalRecord>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT id, execution_id, project_id, agent_id, agent_label, action, display_text, created_at
             FROM permission_refusal_events
             WHERE execution_id = ?1
             ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map([execution_id], |row| {
                Ok(PermissionRefusalRecord {
                    id: row.get(0)?,
                    execution_id: row.get(1)?,
                    project_id: row.get(2)?,
                    agent_id: row.get(3)?,
                    agent_label: row.get(4)?,
                    action: row.get(5)?,
                    display_text: row.get(6)?,
                    created_at: row.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Persists a local permission override ("Add to the agent's permission") for future
    /// executions (`I33`, `N9`).
    ///
    /// Strictly refuses any approval attempt originating from an agent (`I33`: "No agent approves
    /// requests of another").
    pub fn apply_permission_override(
        &self,
        actor: &PermissionGrantActor,
        project_id: &str,
        agent_id: &str,
        kind: PermissionOverrideKind,
        action_value: &str,
    ) -> Result<(), Error> {
        if let PermissionGrantActor::Agent { agent_id: caller } = actor {
            return Err(Error::Validation(format!(
                "Agent {caller} cannot approve permission requests for another agent."
            )));
        }
        let value = action_value.trim();
        if value.is_empty() {
            return Err(Error::Validation(
                "Permission override value cannot be empty.".into(),
            ));
        }
        if matches!(
            kind,
            PermissionOverrideKind::ReadFolder | PermissionOverrideKind::WriteFolder
        ) && value != "."
            && value != "**"
            && crate::orchestration::RelativeSourcePath::new(value).is_err()
        {
            return Err(Error::Validation(
                "Folder permission override must be repository-relative without traversal.".into(),
            ));
        }
        if kind == PermissionOverrideKind::RunCommand && parse_override_command(value).is_none() {
            return Err(Error::Validation(
                "Command permission override must specify an executable.".into(),
            ));
        }
        let now = Utc::now().to_rfc3339();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO agent_permission_overrides(
                project_id, agent_id, action_kind, action_value, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(project_id, agent_id, action_kind, action_value)
             DO UPDATE SET updated_at = excluded.updated_at",
            params![project_id, agent_id, kind.as_db_value(), value, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Every local permission the developer granted in a project, for Settings (`S13`).
    pub fn list_permission_overrides(
        &self,
        project_id: &str,
    ) -> Result<Vec<PermissionOverrideRow>, Error> {
        let db = self.connection()?;
        let rows = db
            .prepare(
                "SELECT o.agent_id, i.current_label, o.action_kind, o.action_value
                 FROM agent_permission_overrides o
                 LEFT JOIN agent_identities i ON i.agent_id = o.agent_id
                 WHERE o.project_id = ?1
                 ORDER BY o.agent_id, o.action_kind, o.action_value",
            )?
            .query_map([project_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(agent_id, label, kind, value)| {
                Some(PermissionOverrideRow {
                    agent_label: label.unwrap_or_else(|| agent_id.clone()),
                    agent_id,
                    kind: PermissionOverrideKind::parse_db_value(&kind)?,
                    value,
                })
            })
            .collect())
    }

    /// Takes a local permission back; the next execution of the agent runs without it.
    pub fn remove_permission_override(
        &self,
        project_id: &str,
        agent_id: &str,
        kind: PermissionOverrideKind,
        value: &str,
    ) -> Result<bool, Error> {
        let removed = self.connection()?.execute(
            "DELETE FROM agent_permission_overrides
             WHERE project_id = ?1 AND agent_id = ?2 AND action_kind = ?3 AND action_value = ?4",
            params![project_id, agent_id, kind.as_db_value(), value],
        )?;
        Ok(removed > 0)
    }

    /// Resolves effective agent permissions for the next execution by merging persisted local
    /// overrides (`agent_permission_overrides`) onto `base` (`N9`, `I33`).
    pub fn resolve_effective_agent_permissions(
        &self,
        project_id: &str,
        agent_id: &str,
        base: &AgentPermissionsV1,
    ) -> Result<AgentPermissionsV1, Error> {
        let db = self.connection()?;
        let overrides = load_overrides_in_conn(&db, project_id, agent_id)?;
        let mut resolved = base.clone();
        for (kind, value) in overrides {
            apply_override_to_permissions(&mut resolved, kind, &value);
        }
        Ok(resolved)
    }

    /// Records a detected CLI subagent invocation in `cli_subagent_events` (`I35`, `N115`).
    #[allow(clippy::too_many_arguments)]
    pub fn record_cli_subagent_event(
        &self,
        execution_id: &str,
        run_id: Option<&str>,
        backend: CliBackend,
        agent_id: &str,
        subagent_name: &str,
        task_summary: &str,
        allowed: bool,
        started_at: &str,
        finished_at: Option<&str>,
    ) -> Result<CliSubagentRecord, Error> {
        // The CLI reports both as the agent wrote them.
        let subagent_name = redact_or_omit(subagent_name);
        let task_summary = redact_or_omit(task_summary);
        let (subagent_name, task_summary) = (subagent_name.as_str(), task_summary.as_str());
        let now = Utc::now().to_rfc3339();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO cli_subagent_events(
                execution_id, run_id, backend, agent_id, subagent_name, task_summary,
                allowed, started_at, finished_at, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                execution_id,
                run_id,
                backend.as_str(),
                agent_id,
                subagent_name,
                task_summary,
                i32::from(allowed),
                started_at,
                finished_at,
                now
            ],
        )?;
        let id = tx.last_insert_rowid();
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
        let summary = if allowed {
            format!("CLI subagent {subagent_name} ran: {task_summary}")
        } else {
            format!("CLI subagent {subagent_name} forbidden: {task_summary}")
        };
        let _ = super::timeline::append_host_event_in_tx(
            &tx,
            &super::timeline::TimelineEventInput {
                execution_id: execution_id.to_owned(),
                run_id: run_id
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("host-subagent:{execution_id}")),
                project_id: resolved_project,
                agent_id: super::agent_names::coerce_agent_id(agent_id),
                agent_label_at_event: None,
                sequence: 0,
                kind: super::timeline::TimelineEventKind::Subagent,
                occurred_at: started_at.to_owned(),
                tokens: super::timeline::TimelineTokenUsage::default(),
                summary,
                payload: serde_json::json!({
                    "source": "host_subagent",
                    "backend": backend.as_str(),
                    "subagentName": subagent_name,
                    "taskSummary": task_summary,
                    "allowed": allowed,
                    "startedAt": started_at,
                    "finishedAt": finished_at,
                }),
                identifiers: vec![subagent_name.to_owned(), backend.as_str().to_owned()],
            },
        )?;
        tx.commit()?;
        Ok(CliSubagentRecord {
            id,
            execution_id: execution_id.to_owned(),
            run_id: run_id.map(str::to_owned),
            backend: backend.as_str().to_owned(),
            agent_id: agent_id.to_owned(),
            subagent_name: subagent_name.to_owned(),
            task_summary: task_summary.to_owned(),
            allowed,
            started_at: started_at.to_owned(),
            finished_at: finished_at.map(str::to_owned),
            created_at: now,
        })
    }

    /// Persists all subagent runs captured on a [`ikore_terminal::CliCompletion`] (`I35`).
    pub fn record_completion_subagent_runs(
        &self,
        execution_id: &str,
        run_id: Option<&str>,
        backend: CliBackend,
        agent_id: &str,
        allowed: bool,
        runs: &[RecordedSubagentRun],
    ) -> Result<Vec<CliSubagentRecord>, Error> {
        let mut recorded = Vec::with_capacity(runs.len());
        for run in runs {
            recorded.push(self.record_cli_subagent_event(
                execution_id,
                run_id,
                backend,
                agent_id,
                &run.name,
                &run.task,
                allowed,
                &run.started_at,
                run.finished_at.as_deref(),
            )?);
        }
        Ok(recorded)
    }

    /// Lists recorded CLI subagent events for `execution_id` in chronological order (`I35`).
    pub fn list_cli_subagent_events(
        &self,
        execution_id: &str,
    ) -> Result<Vec<CliSubagentRecord>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT id, execution_id, run_id, backend, agent_id, subagent_name, task_summary,
                    allowed, started_at, finished_at, created_at
             FROM cli_subagent_events
             WHERE execution_id = ?1
             ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map([execution_id], |row| {
                Ok(CliSubagentRecord {
                    id: row.get(0)?,
                    execution_id: row.get(1)?,
                    run_id: row.get(2)?,
                    backend: row.get(3)?,
                    agent_id: row.get(4)?,
                    subagent_name: row.get(5)?,
                    task_summary: row.get(6)?,
                    allowed: row.get::<_, i32>(7)? != 0,
                    started_at: row.get(8)?,
                    finished_at: row.get(9)?,
                    created_at: row.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
