//! The durable work of every project at a glance, for the shell's projects sidebar.
//!
//! Cross-project by design, and read-only: the sidebar shows what runs or waits in the projects
//! that are not open. It reads short lists from the global database and never opens a workspace.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::{PersistenceService, PersistenceServiceError, Project};
use crate::llm::AgentRole;

/// What a session is doing. Ordered by how much it asks of the developer, so the largest of a
/// project's sessions is the project's own mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Idle,
    Done,
    Failed,
    Running,
    /// A decision of the developer is pending.
    Waiting,
}

/// How a session stands, in the order the sidebar lists it (`N165`). It is read from the states
/// the host stores, never from a title or another text the developer wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    /// A decision of the developer is pending.
    NeedsYou,
    Failed,
    Running,
    /// Parked until the account's quota is back.
    WaitingQuota,
    /// The app closed while it ran, so its result was never confirmed.
    Unconfirmed,
    /// Waits for a place, or was paused by the developer.
    Queued,
    Cancelled,
    Completed,
    Idle,
}

impl SessionStatus {
    /// The coarse mark of the session, the one a project aggregates.
    pub fn state(self) -> SessionState {
        match self {
            Self::NeedsYou => SessionState::Waiting,
            Self::Failed => SessionState::Failed,
            Self::Running | Self::WaitingQuota => SessionState::Running,
            Self::Completed => SessionState::Done,
            Self::Unconfirmed | Self::Queued | Self::Cancelled | Self::Idle => SessionState::Idle,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Pulsation,
    /// A run of a pipeline kept in the repository, or of a default one.
    Pipeline,
    Feature,
    Conversation,
}

/// One agent of a run, as the sidebar names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAgent {
    /// The stage of a pulsation, or the agent's id in its pipeline.
    pub id: String,
    pub name: Option<String>,
    pub model: Option<String>,
}

/// What a run adds to its session: which one it is, who has the turn and since when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRun {
    /// The number the developer sees (`#43`). It grows with every run.
    pub number: u64,
    /// The pipeline of a [`SessionKind::Pipeline`].
    pub pipeline_id: Option<String>,
    /// The branch it started on, when it was recorded.
    pub branch: Option<String>,
    /// The agents that have the turn now; empty once the run ended.
    pub agents: Vec<SessionAgent>,
    pub started_at: String,
    pub finished_at: Option<String>,
    /// When the quota it waits for is back, if the provider said it.
    pub waiting_until: Option<String>,
    pub background: bool,
}

/// One durable piece of work: a pulsation, a pipeline run, a Forge feature or a Companion
/// conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEntry {
    pub kind: SessionKind,
    pub id: String,
    pub title: String,
    /// The stage of a pulsation, the pipeline of a run, the state of a feature, the model of a
    /// conversation.
    pub detail: String,
    pub state: SessionState,
    pub status: SessionStatus,
    /// A conversation the developer pinned; it comes before the others of its project.
    pub pinned: bool,
    pub updated_at: String,
    pub run: Option<SessionRun>,
}

/// A project and its most recent sessions of each kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSessions {
    pub project: Project,
    /// Pulsations, pipeline runs, features, then conversations; the most recent first within
    /// each.
    pub sessions: Vec<SessionEntry>,
    /// `Waiting` or `Running` when any session of the project is, listed here or not. Finished
    /// and failed work never marks a project: nothing records that the developer has seen it.
    pub state: SessionState,
}

fn pulsation_status(status: &str, waits_for_quota: bool, reason: Option<&str>) -> SessionStatus {
    match status {
        "checkpoint" => SessionStatus::NeedsYou,
        "planning" | "running" if waits_for_quota => SessionStatus::WaitingQuota,
        "planning" | "running" => SessionStatus::Running,
        "failed" if reason == Some("user_cancel") => SessionStatus::Cancelled,
        "failed" => SessionStatus::Failed,
        "done" => SessionStatus::Completed,
        _ => SessionStatus::Queued,
    }
}

pub(super) fn pipeline_status(
    status: &str,
    needs_you: bool,
    waits_for_quota: bool,
) -> SessionStatus {
    match status {
        "queued" | "running" | "paused" if needs_you => SessionStatus::NeedsYou,
        "queued" | "running" | "paused" if waits_for_quota => SessionStatus::WaitingQuota,
        "running" => SessionStatus::Running,
        "queued" | "paused" => SessionStatus::Queued,
        "completed" => SessionStatus::Completed,
        "cancelled" => SessionStatus::Cancelled,
        "interrupted" => SessionStatus::Unconfirmed,
        _ => SessionStatus::Failed,
    }
}

fn feature_status(state: &str) -> SessionStatus {
    match state {
        "ready_for_review" => SessionStatus::NeedsYou,
        "executing" => SessionStatus::Running,
        "done" => SessionStatus::Completed,
        _ => SessionStatus::Idle,
    }
}

impl PersistenceService {
    /// Every project that is not archived, in the order the projects list uses, each with its
    /// `per_kind` most recent pulsations, pipeline runs, features and conversations.
    pub fn project_sessions(
        &self,
        per_kind: usize,
    ) -> Result<Vec<ProjectSessions>, PersistenceServiceError> {
        let connection = self.connection()?;
        let mut sessions = recent_sessions(&connection, per_kind)?;
        let mut live = live_projects(&connection)?;
        let mut statement = connection.prepare(
            "SELECT id, name, workspace_path, is_archived, created_at, updated_at, last_opened_at
             FROM projects
             WHERE is_archived = 0
             ORDER BY
               CASE WHEN last_opened_at IS NULL THEN 1 ELSE 0 END ASC,
               last_opened_at DESC,
               updated_at DESC",
        )?;
        let projects = statement
            .query_map([], Self::map_project)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(projects
            .into_iter()
            .map(|project| ProjectSessions {
                sessions: sessions.remove(&project.id).unwrap_or_default(),
                state: live.remove(&project.id).unwrap_or(SessionState::Idle),
                project,
            })
            .collect())
    }
}

/// The most recent sessions of each kind, by project.
fn recent_sessions(
    connection: &Connection,
    per_kind: usize,
) -> Result<HashMap<String, Vec<SessionEntry>>, PersistenceServiceError> {
    let limit = i64::try_from(per_kind).unwrap_or(i64::MAX);
    let models = configured_models(connection)?;
    let mut sessions: HashMap<String, Vec<SessionEntry>> = HashMap::new();
    let mut read = |sql: &str,
                    entry: &dyn Fn(&rusqlite::Row<'_>) -> rusqlite::Result<SessionEntry>|
     -> Result<(), PersistenceServiceError> {
        let mut statement = connection.prepare(sql)?;
        let rows = statement.query_map(params![limit], |row| {
            Ok((row.get::<_, String>("project_id")?, entry(row)?))
        })?;
        for row in rows {
            let (project_id, entry) = row?;
            sessions.entry(project_id).or_default().push(entry);
        }
        Ok(())
    };
    read(
        "SELECT recent.*, q.execution_id IS NOT NULL AS waits_for_quota, q.waiting_quota_until
         FROM (
           SELECT p.*, ROW_NUMBER() OVER (
             PARTITION BY project_id ORDER BY updated_at DESC, id) AS position
           FROM pulsations p) recent
         LEFT JOIN quota_wait_states q
           ON q.execution_id = recent.id AND q.status = 'waiting'
         WHERE position <= ?1
         ORDER BY project_id, position",
        &|row| {
            let stage: String = row.get("stage")?;
            let status = pulsation_status(
                &row.get::<_, String>("status")?,
                row.get("waits_for_quota")?,
                row.get::<_, Option<String>>("terminal_reason")?.as_deref(),
            );
            let role = AgentRole::for_stage(&stage).as_str();
            let model = models.get(&(row.get("project_id")?, role.to_owned()));
            let updated_at: String = row.get("updated_at")?;
            let ended = ended(status);
            Ok(SessionEntry {
                kind: SessionKind::Pulsation,
                id: row.get("id")?,
                title: row.get("feature_name")?,
                state: status.state(),
                status,
                pinned: false,
                run: Some(SessionRun {
                    number: row
                        .get::<_, Option<u64>>("queue_sequence")?
                        .unwrap_or_default(),
                    pipeline_id: None,
                    branch: None,
                    agents: if ended {
                        Vec::new()
                    } else {
                        vec![SessionAgent {
                            id: stage.clone(),
                            name: None,
                            model: model.cloned(),
                        }]
                    },
                    started_at: row.get("created_at")?,
                    finished_at: ended.then(|| updated_at.clone()),
                    waiting_until: row.get("waiting_quota_until")?,
                    background: false,
                }),
                detail: stage,
                updated_at,
            })
        },
    )?;
    read(
        "SELECT recent.*, q.execution_id IS NOT NULL AS waits_for_quota, q.waiting_quota_until,
                EXISTS(SELECT 1 FROM pipeline_checkpoints c
                       WHERE c.execution_id = recent.id AND c.state = 'pending') AS checkpoint,
                (SELECT json_group_array(agent_id) FROM (
                   SELECT n.agent_id FROM pipeline_node_runs n
                   WHERE n.execution_id = recent.id
                     AND (n.status = 'running'
                       OR n.id IN (SELECT c.node_run_id FROM pipeline_checkpoints c
                                   WHERE c.execution_id = recent.id AND c.state = 'pending'))
                   GROUP BY n.agent_id ORDER BY MIN(n.created_at), n.agent_id)) AS turns
         FROM (
           SELECT e.rowid AS number, e.*, ROW_NUMBER() OVER (
             PARTITION BY project_id ORDER BY updated_at DESC, id) AS position
           FROM pipeline_executions e) recent
         LEFT JOIN quota_wait_states q
           ON q.execution_id = recent.id AND q.status = 'waiting'
         WHERE position <= ?1
         ORDER BY project_id, position",
        &|row| {
            let definition: serde_json::Value =
                serde_json::from_str(&row.get::<_, String>("definition_json")?).unwrap_or_default();
            let pipeline_id: String = row.get("pipeline_id")?;
            // A silent pipeline's checkpoint never counts as "needs you" (`N227`).
            let silent = definition["silent"].as_bool().unwrap_or_default();
            let status = pipeline_status(
                &row.get::<_, String>("status")?,
                row.get::<_, bool>("checkpoint")? && !silent,
                row.get("waits_for_quota")?,
            );
            let turns: Vec<String> =
                serde_json::from_str(&row.get::<_, String>("turns")?).unwrap_or_default();
            Ok(SessionEntry {
                kind: SessionKind::Pipeline,
                id: row.get("id")?,
                title: definition["name"]
                    .as_str()
                    .unwrap_or(&pipeline_id)
                    .to_owned(),
                detail: pipeline_id.clone(),
                state: status.state(),
                status,
                pinned: false,
                updated_at: row.get("updated_at")?,
                run: Some(SessionRun {
                    number: row.get("number")?,
                    pipeline_id: Some(pipeline_id),
                    branch: row.get("branch")?,
                    agents: if ended(status) {
                        Vec::new()
                    } else {
                        turns
                            .into_iter()
                            .map(|id| turn_of(&definition, id))
                            .collect()
                    },
                    started_at: row.get("created_at")?,
                    finished_at: row.get("finished_at")?,
                    waiting_until: row.get("waiting_quota_until")?,
                    background: row.get::<_, String>("origin")? == "background",
                }),
            })
        },
    )?;
    read(
        "SELECT id, project_id, title, state, updated_at FROM (
           SELECT f.*, ROW_NUMBER() OVER (
             PARTITION BY project_id ORDER BY updated_at DESC, id) AS position
           FROM forge_features f
           WHERE state <> 'archived')
         WHERE position <= ?1
         ORDER BY project_id, position",
        &|row| {
            let state: String = row.get("state")?;
            let status = feature_status(&state);
            Ok(SessionEntry {
                kind: SessionKind::Feature,
                id: row.get("id")?,
                title: row.get("title")?,
                state: status.state(),
                status,
                detail: state.replace('_', " "),
                pinned: false,
                updated_at: row.get("updated_at")?,
                run: None,
            })
        },
    )?;
    // Pins and archives are the Companion's marks (`chat_service::sessions`): pinned
    // conversations come first, archived ones are left out.
    read(
        "SELECT id, project_id, title, model_id_snapshot, updated_at, pinned,
                EXISTS(SELECT 1 FROM chat_messages m
                       WHERE m.conversation_id = ranked.id
                         AND m.status IN ('pending', 'streaming')) AS replying
         FROM (
           SELECT marked.*, ROW_NUMBER() OVER (
             PARTITION BY project_id ORDER BY pinned DESC, updated_at DESC, id) AS position
           FROM (
             SELECT c.id, c.project_id, c.title, c.model_id_snapshot, c.updated_at,
                    EXISTS(SELECT 1 FROM runtime_settings s,
                             json_each(CASE WHEN json_valid(s.value) THEN s.value ELSE '{}' END,
                                       '$.pinned') p
                           WHERE s.key = 'companion.marks.' || c.project_id
                             AND p.value = c.id) AS pinned
             FROM chat_conversations c
             WHERE NOT EXISTS(SELECT 1 FROM runtime_settings s,
                                json_each(CASE WHEN json_valid(s.value) THEN s.value ELSE '{}' END,
                                          '$.archived') a
                              WHERE s.key = 'companion.marks.' || c.project_id
                                AND a.value = c.id)) marked) ranked
         WHERE position <= ?1
         ORDER BY project_id, position",
        &|row| {
            let status = if row.get("replying")? {
                SessionStatus::Running
            } else {
                SessionStatus::Idle
            };
            Ok(SessionEntry {
                kind: SessionKind::Conversation,
                id: row.get("id")?,
                title: row.get("title")?,
                detail: row.get("model_id_snapshot")?,
                state: status.state(),
                status,
                pinned: row.get("pinned")?,
                updated_at: row.get("updated_at")?,
                run: None,
            })
        },
    )?;
    Ok(sessions)
}

/// The model each stage role runs at a command line, by project and role. In API mode the model is
/// a route the settings resolve for every call, so there is none to name here.
fn configured_models(
    connection: &Connection,
) -> Result<HashMap<(String, String), String>, PersistenceServiceError> {
    Ok(connection
        .prepare(
            "SELECT project_id, agent_role, COALESCE(model, backend) FROM cli_agent_configs
             WHERE execution_mode = 'cli_process'",
        )?
        .query_map([], |row| Ok(((row.get(0)?, row.get(1)?), row.get(2)?)))?
        .collect::<Result<_, _>>()?)
}

fn ended(status: SessionStatus) -> bool {
    matches!(
        status,
        SessionStatus::Failed | SessionStatus::Cancelled | SessionStatus::Completed
    )
}

/// An agent that has the turn, named by the definition its run pinned.
fn turn_of(definition: &serde_json::Value, id: String) -> SessionAgent {
    let block = definition["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|agent| agent["id"].as_str() == Some(&id));
    let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
    SessionAgent {
        name: block.and_then(|agent| text(&agent["displayName"])),
        model: block.and_then(|agent| {
            text(&agent["agent"]["model"]).or_else(|| text(&agent["agent"]["backend"]))
        }),
        id,
    }
}

/// The projects with something running or waiting, whether or not it is among the recent
/// sessions listed.
fn live_projects(
    connection: &Connection,
) -> Result<HashMap<String, SessionState>, PersistenceServiceError> {
    let mut live: HashMap<String, SessionState> = HashMap::new();
    let mut mark = |sql: &str, state: SessionState| -> Result<(), PersistenceServiceError> {
        let mut statement = connection.prepare(sql)?;
        for project_id in statement.query_map([], |row| row.get::<_, String>(0))? {
            let marked = live.entry(project_id?).or_insert(state);
            *marked = (*marked).max(state);
        }
        Ok(())
    };
    mark(
        "SELECT DISTINCT project_id FROM pulsations WHERE status IN ('planning', 'running')",
        SessionState::Running,
    )?;
    mark(
        "SELECT DISTINCT project_id FROM pipeline_executions WHERE status = 'running'",
        SessionState::Running,
    )?;
    mark(
        "SELECT DISTINCT project_id FROM forge_features WHERE state = 'executing'",
        SessionState::Running,
    )?;
    mark(
        "SELECT DISTINCT c.project_id FROM chat_conversations c
         JOIN chat_messages m ON m.conversation_id = c.id
         WHERE m.status IN ('pending', 'streaming')",
        SessionState::Running,
    )?;
    mark(
        "SELECT DISTINCT project_id FROM pulsations WHERE status = 'checkpoint'",
        SessionState::Waiting,
    )?;
    mark(
        "SELECT DISTINCT e.project_id FROM pipeline_executions e
         JOIN pipeline_checkpoints c ON c.execution_id = e.id AND c.state = 'pending'
         WHERE e.status IN ('queued', 'running', 'paused')
           AND COALESCE(json_extract(e.definition_json, '$.silent'), 0) = 0",
        SessionState::Waiting,
    )?;
    mark(
        "SELECT DISTINCT project_id FROM forge_features WHERE state = 'ready_for_review'",
        SessionState::Waiting,
    )?;
    Ok(live)
}

/// One recent run of a pipeline, enough for a tab and a tile. The nodes and artifacts of the run
/// the developer opens come from [`PersistenceService::pipeline_execution`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineRunSummary {
    pub id: String,
    pub number: u64,
    pub pipeline_id: String,
    pub status: SessionStatus,
    /// Paused by the developer, or about to be.
    pub paused: bool,
    pub trigger_kind: String,
    /// What the developer said the run is about.
    pub input: Option<String>,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub waiting_until: Option<String>,
    /// The files the run holds while it goes on (`N35`).
    pub files_held: Vec<String>,
}

impl PersistenceService {
    /// The `per_pipeline` most recent runs of every pipeline of a project, the newest first.
    pub fn recent_pipeline_runs(
        &self,
        project_id: &str,
        per_pipeline: usize,
    ) -> Result<Vec<PipelineRunSummary>, PersistenceServiceError> {
        let db = self.connection()?;
        let mut statement = db.prepare(
            "SELECT recent.*, q.execution_id IS NOT NULL AS waits_for_quota, q.waiting_quota_until,
                    EXISTS(SELECT 1 FROM pipeline_checkpoints c
                           WHERE c.execution_id = recent.id AND c.state = 'pending')
                      AND COALESCE(json_extract(recent.definition_json, '$.silent'), 0) = 0
                      AS needs_you,
                    (SELECT json_group_array(path) FROM (
                       SELECT path FROM write_owners w
                       WHERE w.project = recent.project_id AND w.execution = recent.id
                       ORDER BY path)) AS files
             FROM (
               SELECT e.rowid AS number, e.*, ROW_NUMBER() OVER (
                 PARTITION BY pipeline_id ORDER BY created_at DESC, e.rowid DESC) AS position
               FROM pipeline_executions e WHERE e.project_id = ?1) recent
             LEFT JOIN quota_wait_states q
               ON q.execution_id = recent.id AND q.status = 'waiting'
             WHERE position <= ?2
             ORDER BY recent.created_at DESC, recent.number DESC",
        )?;
        let limit = i64::try_from(per_pipeline).unwrap_or(i64::MAX);
        let runs = statement
            .query_map(params![project_id, limit], |row| {
                let raw: String = row.get("status")?;
                Ok(PipelineRunSummary {
                    id: row.get("id")?,
                    number: row.get("number")?,
                    pipeline_id: row.get("pipeline_id")?,
                    status: pipeline_status(
                        &raw,
                        row.get("needs_you")?,
                        row.get("waits_for_quota")?,
                    ),
                    paused: raw == "paused" || row.get("pause_requested")?,
                    trigger_kind: row.get("trigger_kind")?,
                    input: row.get("input_text")?,
                    started_at: row.get("created_at")?,
                    finished_at: row.get("finished_at")?,
                    waiting_until: row.get("waiting_quota_until")?,
                    files_held: serde_json::from_str(&row.get::<_, String>("files")?)
                        .unwrap_or_default(),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(runs)
    }

    /// The return rounds of the stage a pulsation is at: the run it is on and how many it may
    /// take (`N220`), or `None` while it never went back.
    pub fn pulsation_stage_rounds(
        &self,
        pulsation_id: &str,
    ) -> Result<Option<(u32, u32)>, PersistenceServiceError> {
        let db = self.connection()?;
        let found: Option<(u32, Option<u32>)> = db
            .query_row(
                "SELECT (SELECT COUNT(*) FROM stage_loop_reservations l
                         JOIN stage_invocation_reservations r ON r.id = l.reservation_id
                         WHERE r.execution_id = e.id),
                        json_extract(e.plan_json, '$.budget.loopReserve.roundsPerUnit')
                 FROM stage_executions e
                 WHERE e.pulsation_id = ?1
                 ORDER BY e.created_at DESC, e.rowid DESC LIMIT 1",
                [pulsation_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        Ok(match found {
            Some((used, Some(rounds))) if used > 0 => Some((used + 1, rounds + 1)),
            _ => None,
        })
    }

    /// The number the developer sees for every pulsation of a project (`#43`).
    pub fn pulsation_numbers(
        &self,
        project_id: &str,
    ) -> Result<HashMap<String, u64>, PersistenceServiceError> {
        Ok(self
            .connection()?
            .prepare(
                "SELECT id, COALESCE(queue_sequence, 0) FROM pulsations WHERE project_id = ?1",
            )?
            .query_map([project_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?)
    }

    /// The tokens one CLI run used, when its CLI reported them.
    pub fn tokens_of_terminal_run(&self, run_id: &str) -> Option<u64> {
        let total: Option<i64> = self
            .connection()
            .ok()?
            .query_row(
                "SELECT SUM(total_tokens) FROM token_usage_records
                  WHERE source_kind='terminal_run' AND source_id=?1",
                [run_id],
                |row| row.get(0),
            )
            .ok()?;
        total.and_then(|tokens| u64::try_from(tokens).ok())
    }

    /// The files a run holds while it goes on (`N35`); none when they cannot be read.
    pub fn files_held_by(&self, project_id: &str, run_id: &str) -> Vec<String> {
        let read = || -> Result<Vec<String>, PersistenceServiceError> {
            Ok(self
                .connection()?
                .prepare("SELECT path FROM write_owners WHERE project = ?1 AND execution = ?2 ORDER BY path")?
                .query_map(params![project_id, run_id], |row| row.get(0))?
                .collect::<Result<_, _>>()?)
        };
        read().unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence_service::{CreatePulsationRequest, EnsureProjectForWorkspaceRequest};

    struct Fixture {
        _data: tempfile::TempDir,
        _workspaces: Vec<tempfile::TempDir>,
        service: PersistenceService,
    }

    impl Fixture {
        fn new() -> Self {
            let data = tempfile::tempdir().unwrap();
            let service = PersistenceService::initialize(data.path()).unwrap();
            Self {
                _data: data,
                _workspaces: Vec::new(),
                service,
            }
        }

        fn project(&mut self, name: &str) -> String {
            let workspace = tempfile::tempdir().unwrap();
            let project = self
                .service
                .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                    workspace_path: workspace.path().to_string_lossy().into_owned(),
                    preferred_name: Some(name.into()),
                })
                .unwrap()
                .project;
            self._workspaces.push(workspace);
            project.id
        }

        fn pulsation(&self, project: &str, name: &str, status: &str, updated_at: &str) -> String {
            let pulse = self
                .service
                .create_pulsation(CreatePulsationRequest {
                    project_id: project.into(),
                    feature_name: name.into(),
                })
                .unwrap()
                .pulsation;
            self.sql(
                "UPDATE pulsations SET status = ?2, updated_at = ?3 WHERE id = ?1",
                params![pulse.id, status, updated_at],
            );
            pulse.id
        }

        fn sql(&self, sql: &str, params: impl rusqlite::Params) {
            self.service
                .connection()
                .unwrap()
                .execute(sql, params)
                .unwrap();
        }

        fn conversation(&self, project: &str, id: &str, reply: Option<&str>) {
            self.sql(
                "INSERT INTO chat_conversations
                   (id, project_id, provider_id_snapshot, model_id_snapshot, title,
                    created_at, updated_at)
                 VALUES (?1, ?2, 'openai', 'gpt-5', ?1, '2026-11-01', '2026-11-01')",
                params![id, project],
            );
            if let Some(status) = reply {
                self.sql(
                    "INSERT INTO chat_messages
                       (id, conversation_id, ordinal, role, status, created_at, updated_at)
                     VALUES (?1, ?2, 1, 'assistant', ?3, '2026-11-01', '2026-11-01')",
                    params![format!("{id}-reply"), id, status],
                );
            }
        }

        fn feature(&self, project: &str, id: &str, state: &str) {
            self.sql(
                "INSERT INTO forge_features
                   (id, project_id, title, original_idea, state, brief_json, evaluation_json,
                    created_at, updated_at)
                 VALUES (?1, ?2, ?1, 'idea', ?3, '{}', '{}', '2026-11-01', '2026-11-01')",
                params![id, project, state],
            );
        }

        fn run(&self, project: &str, id: &str, status: &str, created_at: &str) {
            let definition = serde_json::json!({
                "name": "Bug fix",
                "agents": [{"id": "fixer", "displayName": "Fixer", "agent": {"model": "sonnet"}}],
            });
            self.sql(
                "INSERT INTO pipeline_executions
                   (id, project_id, pipeline_id, storage, relative_path, content_sha256,
                    definition_json, trigger_kind, origin, status, created_at, updated_at)
                 VALUES (?1, ?2, 'bugfix', 'repository', '.ikore/pipelines/bugfix.yaml', 'sha',
                         ?3, 'manual', 'developer', ?4, ?5, ?5)",
                params![id, project, definition.to_string(), status, created_at],
            );
            self.sql(
                "INSERT INTO pipeline_node_runs
                   (id, execution_id, agent_id, run_index, agent_version, agent_json, status,
                    created_at)
                 VALUES (?1, ?2, 'fixer', 1, 'v', '{}', 'running', ?3)",
                params![format!("{id}-node"), id, created_at],
            );
        }

        fn waits_for_quota(&self, project: &str, id: &str, until: &str) {
            self.sql(
                "INSERT INTO quota_wait_states
                   (execution_id, project_id, backend, account_id, priority,
                    waiting_quota_until, created_at, updated_at)
                 VALUES (?1, ?2, 'claude', 'main', 'developer', ?3, ?3, ?3)",
                params![id, project, until],
            );
        }
    }

    fn listed(project: &ProjectSessions) -> Vec<String> {
        project
            .sessions
            .iter()
            .map(|session| format!("{} {:?}", session.title, session.state))
            .collect()
    }

    #[test]
    fn every_project_lists_its_recent_sessions_and_says_what_is_live() {
        let mut fixture = Fixture::new();
        let quiet = fixture.project("quiet");
        let busy = fixture.project("busy");
        let empty = fixture.project("empty");
        // Three pulsations, the oldest one waiting: it falls out of a list of two.
        fixture.pulsation(
            &busy,
            "old review",
            "checkpoint",
            "2026-11-01T10:00:00+00:00",
        );
        fixture.pulsation(&busy, "finished", "done", "2026-11-02T10:00:00+00:00");
        fixture.pulsation(&busy, "in flight", "running", "2026-11-03T10:00:00+00:00");
        fixture.feature(&busy, "feature-a", "executing");
        fixture.feature(&busy, "feature-gone", "archived");
        fixture.conversation(&busy, "chat-a", Some("streaming"));
        fixture.pulsation(&quiet, "broke", "failed", "2026-11-03T10:00:00+00:00");
        fixture.conversation(&quiet, "chat-b", Some("completed"));

        let projects = fixture.service.project_sessions(2).unwrap();
        let by_id = |id: &str| {
            projects
                .iter()
                .find(|entry| entry.project.id == id)
                .unwrap()
        };
        assert_eq!(projects.len(), 3);
        assert_eq!(
            listed(by_id(&busy)),
            [
                "in flight Running",
                "finished Done",
                "feature-a Running",
                "chat-a Running",
            ]
        );
        // The waiting pulsation is not among the two listed, and still marks its project.
        assert_eq!(by_id(&busy).state, SessionState::Waiting);
        let details: Vec<&str> = by_id(&busy)
            .sessions
            .iter()
            .map(|session| session.detail.as_str())
            .collect();
        assert_eq!(details[2..], ["executing", "gpt-5"]);

        // Failed and finished work shows on its row and does not mark the project.
        assert_eq!(listed(by_id(&quiet)), ["broke Failed", "chat-b Idle"]);
        assert_eq!(by_id(&quiet).state, SessionState::Idle);
        assert!(by_id(&empty).sessions.is_empty());
        assert_eq!(by_id(&empty).state, SessionState::Idle);
    }

    #[test]
    fn pinned_conversations_come_first_and_archived_ones_are_left_out() {
        let mut fixture = Fixture::new();
        let project = fixture.project("marked");
        for id in ["chat-old", "chat-mid", "chat-new"] {
            fixture.conversation(&project, id, None);
        }
        for (id, updated_at) in [
            ("chat-old", "2026-11-01T10:00:00+00:00"),
            ("chat-mid", "2026-11-02T10:00:00+00:00"),
            ("chat-new", "2026-11-03T10:00:00+00:00"),
        ] {
            fixture.sql(
                "UPDATE chat_conversations SET updated_at = ?2 WHERE id = ?1",
                params![id, updated_at],
            );
        }
        fixture.sql(
            "INSERT INTO runtime_settings(key, value, updated_at) VALUES (?1, ?2, 'now')",
            params![
                format!("companion.marks.{project}"),
                r#"{"pinned":["chat-old"],"archived":["chat-new"]}"#
            ],
        );
        let projects = fixture.service.project_sessions(5).unwrap();
        let sessions: Vec<_> = projects[0]
            .sessions
            .iter()
            .map(|session| (session.id.as_str(), session.pinned))
            .collect();
        assert_eq!(sessions, [("chat-old", true), ("chat-mid", false)]);

        // Marks that are not JSON never break the sidebar.
        fixture.sql(
            "UPDATE runtime_settings SET value = 'not json' WHERE key = ?1",
            params![format!("companion.marks.{project}")],
        );
        assert_eq!(
            fixture.service.project_sessions(5).unwrap()[0]
                .sessions
                .len(),
            3
        );
    }

    #[test]
    fn a_session_says_its_state_from_the_host_and_never_from_its_title() {
        let mut fixture = Fixture::new();
        let project = fixture.project("words");
        for (name, status) in [
            ("Fix the quota banner", "checkpoint"),
            ("Show cancelled runs", "running"),
            ("Resume unconfirmed work", "done"),
        ] {
            fixture.pulsation(&project, name, status, "2026-11-01T10:00:00+00:00");
        }
        let stopped = fixture.pulsation(
            &project,
            "Stopped by me",
            "failed",
            "2026-11-01T10:00:00+00:00",
        );
        fixture.sql(
            "UPDATE pulsations SET terminal_reason = 'user_cancel' WHERE id = ?1",
            params![stopped],
        );
        let parked = fixture.pulsation(&project, "Parked", "running", "2026-11-01T10:00:00+00:00");
        fixture.waits_for_quota(&project, &parked, "2026-11-01T15:00:00+00:00");

        let projects = fixture.service.project_sessions(9).unwrap();
        let status = |title: &str| {
            projects[0]
                .sessions
                .iter()
                .find(|session| session.title == title)
                .unwrap()
                .status
        };
        assert_eq!(status("Fix the quota banner"), SessionStatus::NeedsYou);
        assert_eq!(status("Show cancelled runs"), SessionStatus::Running);
        assert_eq!(status("Resume unconfirmed work"), SessionStatus::Completed);
        assert_eq!(status("Stopped by me"), SessionStatus::Cancelled);
        assert_eq!(status("Parked"), SessionStatus::WaitingQuota);
    }

    #[test]
    fn pipeline_runs_are_sessions_with_their_number_and_the_agent_that_has_the_turn() {
        let mut fixture = Fixture::new();
        let project = fixture.project("runs");
        fixture.run(&project, "first", "completed", "2026-11-01T10:00:00+00:00");
        fixture.run(&project, "second", "running", "2026-11-02T10:00:00+00:00");
        let projects = fixture.service.project_sessions(5).unwrap();
        let [second, first] = projects[0].sessions.as_slice() else {
            panic!("two runs are listed: {:?}", projects[0].sessions);
        };
        assert_eq!(second.kind, SessionKind::Pipeline);
        assert_eq!(
            (second.title.as_str(), second.status),
            ("Bug fix", SessionStatus::Running)
        );
        let run = second.run.as_ref().unwrap();
        assert_eq!(
            (run.number, run.pipeline_id.as_deref()),
            (2, Some("bugfix"))
        );
        assert_eq!(
            run.agents,
            [SessionAgent {
                id: "fixer".into(),
                name: Some("Fixer".into()),
                model: Some("sonnet".into()),
            }]
        );
        assert_eq!(first.status, SessionStatus::Completed);
        assert!(first.run.as_ref().unwrap().agents.is_empty());
        assert_eq!(projects[0].state, SessionState::Running);

        // The canvas reads the same runs, the newest first, as many as it asks for.
        let runs = fixture.service.recent_pipeline_runs(&project, 1).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!((runs[0].id.as_str(), runs[0].number), ("second", 2));
        assert_eq!(runs[0].status, SessionStatus::Running);
        assert!(runs[0].files_held.is_empty());
    }

    #[test]
    fn an_archived_project_is_left_out() {
        let mut fixture = Fixture::new();
        let kept = fixture.project("kept");
        let archived = fixture.project("archived");
        fixture.sql(
            "UPDATE projects SET is_archived = 1 WHERE id = ?1",
            params![archived],
        );
        let projects = fixture.service.project_sessions(5).unwrap();
        assert_eq!(
            projects
                .iter()
                .map(|entry| entry.project.id.as_str())
                .collect::<Vec<_>>(),
            [kept.as_str()]
        );
    }

    #[test]
    fn the_tokens_of_a_cli_run_are_its_own_and_unknown_stays_unknown() {
        let fixture = Fixture::new();
        let db = fixture.service.connection().unwrap();
        let add = |run: &str, unit: &str, tokens: Option<i64>| {
            db.execute(
                "INSERT INTO token_usage_records(source_kind,source_id,unit_key,transport,provider_id,
                     total_tokens,quality,started_at,updated_at)
                 VALUES('terminal_run',?1,?2,'cli','claude',?3,'complete',
                     '2026-12-22T00:00:00Z','2026-12-22T00:00:00Z')",
                params![run, unit, tokens],
            )
            .unwrap();
        };
        add("run-1", "turn-1", Some(1_200));
        add("run-1", "turn-2", Some(300));
        add("run-2", "turn-1", Some(9_000));
        add("run-3", "unavailable", None);
        assert_eq!(fixture.service.tokens_of_terminal_run("run-1"), Some(1_500));
        assert_eq!(fixture.service.tokens_of_terminal_run("run-3"), None);
        assert_eq!(fixture.service.tokens_of_terminal_run("missing"), None);
    }
}
