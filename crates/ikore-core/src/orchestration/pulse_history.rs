//! What ran in a project, for the `Pulsations` screen (`N196`, `N203`, `N204`): every run of every
//! pipeline and every pulsation, on every branch, with when each agent worked, what it waited
//! for and which run started it. Read-only, and in a handful of queries whatever the number of
//! runs: the screen reads it again whenever a run moves.
//!
//! The replay (`N202`) is rebuilt from these intervals alone. Nothing here starts an agent.

use std::collections::HashMap;

use chrono::DateTime;
use rusqlite::{Connection, params};
use serde::Serialize;

use super::{PersistenceService, PersistenceServiceError as Error, SessionStatus};

/// The pipeline id of the stages the host runs for a pulsation. They are not a file.
pub const IMPLEMENTATION_PIPELINE: &str = "implementation";

/// The stages of a pulsation as agents, by the value the database keeps.
const STAGE_AGENTS: [(&str, &str, &str); 6] = [
    ("Intake", "intake", "Intake"),
    ("SPECIFICATION", "specification", "Specification"),
    ("Contract", "contract", "Contract"),
    ("Code", "code", "Code"),
    ("Test", "test", "Test"),
    ("Integrator", "integrator", "Integrator"),
];

/// How a turn of an agent ended, or that it is still going.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnEnd {
    Running,
    Done,
    Failed,
    Cancelled,
}

/// One turn of an agent, in milliseconds since the epoch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTurn {
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub end: TurnEnd,
}

/// What an agent waited for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitFor {
    /// A checkpoint: the developer reviews.
    Review,
    /// A question the agent asked.
    Answer,
    Quota,
    /// Another pipeline, or another agent of the same one (`N72`, `N111`).
    Call,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentWait {
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub wait: WaitFor,
}

/// Everything one agent did in one run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentHistory {
    pub agent_id: String,
    pub name: String,
    pub model: Option<String>,
    /// A node the app runs itself: a commit, a pull request, a wait for checks.
    pub action: bool,
    pub turns: Vec<AgentTurn>,
    pub waits: Vec<AgentWait>,
    /// The last line it said about its work.
    pub summary: Option<String>,
    pub error: Option<String>,
    /// The names of what it handed on.
    pub artifacts: Vec<String>,
    pub tokens: Option<u64>,
}

/// How a run was started by another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunLinkKind {
    /// It started when the other one ended or handed its message on (`N10`).
    Emit,
    /// An agent asked another pipeline and waited (`N111`).
    Call,
    /// An agent asked another agent of the same pipeline (`N72`, `F28-Q74`).
    Consultation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunOrigin {
    pub run_id: String,
    pub agent_id: Option<String>,
    pub kind: RunLinkKind,
    pub fired_ms: i64,
    /// When the answer went back to who asked.
    pub returned_ms: Option<i64>,
}

/// One run of a pipeline, or one pulsation of the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunHistory {
    pub id: String,
    pub number: u64,
    pub pipeline_id: String,
    pub pipeline_name: String,
    /// The branch the project was on. A run of an old version may not say it.
    pub branch: Option<String>,
    pub status: SessionStatus,
    pub trigger_kind: String,
    pub background: bool,
    /// What the run is about, in the developer's words.
    pub title: Option<String>,
    pub error: Option<String>,
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    /// In the order they started.
    pub agents: Vec<AgentHistory>,
    /// Every agent the definition this run used has, whether or not its turn came: a branch may
    /// have one more (`N49`).
    pub roster: Vec<String>,
    pub origin: Option<RunOrigin>,
}

/// The runs of a project since a moment, the oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PulseHistory {
    pub runs: Vec<RunHistory>,
    /// There are older runs than the ones read.
    pub truncated: bool,
}

fn ms(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.timestamp_millis())
}

fn first_line(text: &str) -> Option<String> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?
        .chars()
        .take(200)
        .collect::<String>();
    Some(line)
}

fn agent_of<'a>(run: &'a mut RunHistory, id: &str, name: &str) -> &'a mut AgentHistory {
    let known = run.agents.iter().position(|agent| agent.agent_id == id);
    let index = known.unwrap_or_else(|| {
        run.agents.push(AgentHistory {
            agent_id: id.to_owned(),
            name: name.to_owned(),
            ..Default::default()
        });
        run.agents.len() - 1
    });
    &mut run.agents[index]
}

/// The runs being read, by id.
struct Runs {
    list: Vec<RunHistory>,
    index: HashMap<String, usize>,
}

impl Runs {
    fn get(&mut self, id: &str) -> Option<&mut RunHistory> {
        self.index.get(id).map(|index| &mut self.list[*index])
    }

    fn push(&mut self, run: RunHistory) {
        self.index.insert(run.id.clone(), self.list.len());
        self.list.push(run);
    }
}

impl PersistenceService {
    /// Every run of a project that was going on at `since` or later, on every branch (`N196`), at
    /// most `limit` of each engine, the newest kept.
    pub fn pulse_history(
        &self,
        project_id: &str,
        since: &str,
        limit: usize,
    ) -> Result<PulseHistory, Error> {
        let db = self.connection()?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut runs = Runs {
            list: Vec::new(),
            index: HashMap::new(),
        };
        let pipelines = read_pipeline_runs(&db, project_id, since, limit, &mut runs)?;
        let pulsations = read_pulsations(&db, project_id, since, limit, &mut runs)?;
        read_nodes(&db, project_id, since, &mut runs)?;
        read_waits(&db, project_id, &mut runs)?;
        read_outputs(&db, project_id, since, &mut runs)?;
        read_stages(&db, project_id, since, &mut runs)?;
        read_tokens(&db, project_id, &mut runs)?;
        let mut list = runs.list;
        for run in &mut list {
            run.agents.retain(|agent| {
                !agent.turns.is_empty() || !agent.waits.is_empty() || agent.error.is_some()
            });
            for agent in &mut run.agents {
                agent.turns.sort_by_key(|turn| turn.start_ms);
                agent.waits.sort_by_key(|wait| wait.start_ms);
            }
            run.agents.sort_by_key(|agent| {
                let first = agent.turns.first().map(|turn| turn.start_ms);
                first.unwrap_or(i64::MAX)
            });
        }
        list.sort_by(|a, b| a.start_ms.cmp(&b.start_ms).then(a.id.cmp(&b.id)));
        Ok(PulseHistory {
            runs: list,
            truncated: pipelines >= limit || pulsations >= limit,
        })
    }
}

fn read_pipeline_runs(
    db: &Connection,
    project_id: &str,
    since: &str,
    limit: i64,
    runs: &mut Runs,
) -> Result<i64, Error> {
    // A run may be started by another pipeline (`pipeline_execution_links`), by a pulsation that
    // passed a stage or ended (`pipeline_trigger_outbox`) or by an agent's question.
    let mut statement = db.prepare(
        "SELECT e.id, e.rowid, e.pipeline_id, json_extract(e.definition_json, '$.name') AS name,
                e.branch, e.status, e.trigger_kind, e.origin, e.input_text, e.error,
                e.created_at, COALESCE(e.finished_at,
                  CASE WHEN e.status = 'interrupted' THEN e.updated_at END) AS finished_at,
                EXISTS(SELECT 1 FROM pipeline_checkpoints c
                        WHERE c.execution_id = e.id AND c.state = 'pending')
                  AND COALESCE(json_extract(e.definition_json, '$.silent'), 0) = 0 AS needs_you,
                EXISTS(SELECT 1 FROM quota_wait_states q
                        WHERE q.execution_id = e.id AND q.status = 'waiting') AS waits_for_quota,
                l.parent_execution_id, l.kind AS link_kind, l.created_at AS linked_at,
                l.source_pipeline_id, n.agent_id AS parent_agent, n.finished_at AS parent_done,
                c.updated_at AS call_moved, c.state AS call_state,
                o.pulsation_id AS from_pulsation, o.created_at AS pulsation_at,
                CASE WHEN json_valid(e.trigger_payload)
                  THEN json_extract(e.trigger_payload, '$.pulsation.id') END AS payload_pulsation,
                (SELECT json_group_array(json_extract(a.value, '$.id'))
                   FROM json_each(e.definition_json, '$.agents') a) AS roster
           FROM pipeline_executions e
           LEFT JOIN pipeline_execution_links l ON l.execution_id = e.id
           LEFT JOIN pipeline_node_runs n ON n.id = l.parent_node_run_id
           LEFT JOIN pipeline_calls c ON c.id = l.parent_node_run_id AND l.kind = 'call'
           LEFT JOIN pipeline_trigger_outbox o ON o.id = e.trigger_key
          WHERE e.project_id = ?1 AND (e.finished_at >= ?2 OR (e.finished_at IS NULL
                AND (e.status <> 'interrupted' OR e.updated_at >= ?2)))
          ORDER BY e.created_at DESC, e.rowid DESC LIMIT ?3",
    )?;
    let rows = statement
        .query_map(params![project_id, since, limit], |row| {
            let pipeline_id: String = row.get("pipeline_id")?;
            let created: String = row.get("created_at")?;
            let start_ms = ms(&created).unwrap_or_default();
            let at = |name: &str| -> rusqlite::Result<Option<i64>> {
                Ok(row
                    .get::<_, Option<String>>(name)?
                    .and_then(|text| ms(&text)))
            };
            let parent: Option<String> = row.get("parent_execution_id")?;
            let from_pulsation: Option<String> = row
                .get::<_, Option<String>>("from_pulsation")?
                .or(row.get("payload_pulsation")?);
            let trigger_kind: String = row.get("trigger_kind")?;
            // One the developer ran again keeps where its message came from, but its cause is the
            // developer, today: it begins a pulse of its own.
            let again = trigger_kind == "rerun";
            let origin = if again {
                None
            } else if let Some(run_id) = parent {
                let link: String = row.get("link_kind")?;
                let source: String = row.get("source_pipeline_id")?;
                let answered =
                    row.get::<_, Option<String>>("call_state")?.as_deref() == Some("answered");
                Some(RunOrigin {
                    run_id,
                    agent_id: row.get("parent_agent")?,
                    kind: match link.as_str() {
                        "call" if source == pipeline_id => RunLinkKind::Consultation,
                        "call" => RunLinkKind::Call,
                        _ => RunLinkKind::Emit,
                    },
                    fired_ms: at("parent_done")?.or(at("linked_at")?).unwrap_or(start_ms),
                    returned_ms: at("call_moved")?.filter(|_| answered),
                })
            } else {
                match from_pulsation {
                    Some(run_id) => Some(RunOrigin {
                        run_id,
                        agent_id: None,
                        kind: RunLinkKind::Emit,
                        fired_ms: at("pulsation_at")?.unwrap_or(start_ms),
                        returned_ms: None,
                    }),
                    None => None,
                }
            };
            let status: String = row.get("status")?;
            Ok(RunHistory {
                id: row.get("id")?,
                number: row.get("rowid")?,
                pipeline_name: row
                    .get::<_, Option<String>>("name")?
                    .unwrap_or_else(|| pipeline_id.clone()),
                pipeline_id,
                branch: row.get("branch")?,
                status: super::project_sessions::pipeline_status(
                    &status,
                    row.get("needs_you")?,
                    row.get("waits_for_quota")?,
                ),
                trigger_kind,
                background: row.get::<_, String>("origin")? == "background",
                title: row
                    .get::<_, Option<String>>("input_text")?
                    .as_deref()
                    .and_then(first_line),
                error: row.get("error")?,
                start_ms,
                end_ms: at("finished_at")?,
                agents: Vec::new(),
                roster: serde_json::from_str(&row.get::<_, String>("roster")?).unwrap_or_default(),
                origin,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
    for run in rows {
        runs.push(run);
    }
    Ok(count)
}

fn read_pulsations(
    db: &Connection,
    project_id: &str,
    since: &str,
    limit: i64,
    runs: &mut Runs,
) -> Result<i64, Error> {
    // "Implement now" at the end of `Create feature` starts the pulsation: the same cause, the
    // same chain (`N203`). A feature left for later starts one of its own.
    let mut statement = db.prepare(
        "SELECT p.id, COALESCE(p.queue_sequence, 0) AS number, p.feature_name, p.status,
                p.terminal_reason, p.created_at, p.updated_at,
                COALESCE(s.branch, b.branch) AS branch,
                EXISTS(SELECT 1 FROM quota_wait_states q
                        WHERE q.execution_id = p.id AND q.status = 'waiting') AS waits_for_quota,
                f.execution_id AS creation, f.updated_at AS created_feature_at
           FROM pulsations p
           LEFT JOIN pulsation_commit_state s ON s.pulsation_id = p.id
           LEFT JOIN checkout_bases b ON b.project = p.project_id AND b.execution = p.id
           LEFT JOIN (
             SELECT t.pulsation_id, MIN(c.execution_id) AS execution_id,
                    MIN(c.updated_at) AS updated_at
               FROM pulsation_tasks t
               JOIN work_tasks w ON w.id = t.task_id
               JOIN forge_creations c ON c.feature_id = w.feature_id
              WHERE c.project_id = ?1 AND c.ready_action = 'implement_now'
              GROUP BY t.pulsation_id) f ON f.pulsation_id = p.id
          WHERE p.project_id = ?1 AND p.status <> 'idle'
            AND (p.status NOT IN ('done', 'failed') OR p.updated_at >= ?2)
          ORDER BY p.created_at DESC, p.rowid DESC LIMIT ?3",
    )?;
    let rows = statement
        .query_map(params![project_id, since, limit], |row| {
            let status: String = row.get("status")?;
            let reason: Option<String> = row.get("terminal_reason")?;
            let created: String = row.get("created_at")?;
            let updated: String = row.get("updated_at")?;
            let start_ms = ms(&created).unwrap_or_default();
            let state = match status.as_str() {
                "checkpoint" => SessionStatus::NeedsYou,
                "failed" if reason.as_deref() == Some("user_cancel") => SessionStatus::Cancelled,
                "failed" => SessionStatus::Failed,
                "done" => SessionStatus::Completed,
                _ if row.get("waits_for_quota")? => SessionStatus::WaitingQuota,
                _ => SessionStatus::Running,
            };
            let creation: Option<String> = row.get("creation")?;
            let fired: Option<String> = row.get("created_feature_at")?;
            Ok(RunHistory {
                id: row.get("id")?,
                number: row.get("number")?,
                pipeline_id: IMPLEMENTATION_PIPELINE.into(),
                pipeline_name: "Implementation".into(),
                branch: row.get("branch")?,
                status: state,
                trigger_kind: "manual".into(),
                background: false,
                title: row
                    .get::<_, Option<String>>("feature_name")?
                    .as_deref()
                    .and_then(first_line),
                error: reason.filter(|reason| reason != "user_cancel"),
                start_ms,
                end_ms: matches!(status.as_str(), "done" | "failed")
                    .then(|| ms(&updated))
                    .flatten(),
                agents: Vec::new(),
                roster: STAGE_AGENTS.map(|(_, id, _)| id.to_owned()).to_vec(),
                origin: creation.map(|run_id| RunOrigin {
                    run_id,
                    agent_id: None,
                    kind: RunLinkKind::Emit,
                    fired_ms: fired.as_deref().and_then(ms).unwrap_or(start_ms),
                    returned_ms: None,
                }),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let count = i64::try_from(rows.len()).unwrap_or(i64::MAX);
    for run in rows {
        runs.push(run);
    }
    Ok(count)
}

fn read_nodes(
    db: &Connection,
    project_id: &str,
    since: &str,
    runs: &mut Runs,
) -> Result<(), Error> {
    let mut statement = db.prepare(
        "SELECT n.execution_id, n.agent_id,
                COALESCE(i.current_label, json_extract(n.agent_json, '$.displayName')) AS name,
                COALESCE(json_extract(n.agent_json, '$.agent.model'),
                         json_extract(n.agent_json, '$.agent.backend')) AS model,
                json_extract(n.agent_json, '$.action') IS NOT NULL AS action,
                n.status, n.error, n.started_at, n.finished_at
           FROM pipeline_node_runs n
           JOIN pipeline_executions e ON e.id = n.execution_id
           LEFT JOIN agent_identities i
             ON i.project_id = e.project_id AND i.pipeline_id = e.pipeline_id
            AND i.agent_id = n.agent_id
          WHERE e.project_id = ?1 AND (e.finished_at IS NULL OR e.finished_at >= ?2)
          ORDER BY n.execution_id, COALESCE(n.started_at, n.created_at), n.rowid",
    )?;
    let mut rows = statement.query(params![project_id, since])?;
    while let Some(row) = rows.next()? {
        let execution: String = row.get("execution_id")?;
        let Some(run) = runs.get(&execution) else {
            continue;
        };
        let id: String = row.get("agent_id")?;
        let name: Option<String> = row.get("name")?;
        let run_end = run.end_ms;
        let agent = agent_of(run, &id, name.as_deref().unwrap_or(&id));
        agent.model = row.get("model")?;
        agent.action = row.get("action")?;
        let error: Option<String> = row.get("error")?;
        let status: String = row.get("status")?;
        let started: Option<String> = row.get("started_at")?;
        let finished: Option<String> = row.get("finished_at")?;
        agent.error = error.as_deref().and_then(first_line);
        // What a new run took from an older one was done there, not here.
        if status == "reused" {
            continue;
        }
        let Some(start_ms) = started.as_deref().and_then(ms) else {
            continue;
        };
        let end = match status.as_str() {
            "running" => TurnEnd::Running,
            "failed" | "interrupted" => TurnEnd::Failed,
            "cancelled" => TurnEnd::Cancelled,
            _ => TurnEnd::Done,
        };
        // A run that ended left nothing running, whatever its rows say.
        let end_ms = finished.as_deref().and_then(ms).or(run_end);
        agent.turns.push(AgentTurn {
            start_ms,
            end_ms,
            end: match end {
                TurnEnd::Running if end_ms.is_some() => TurnEnd::Cancelled,
                end => end,
            },
        });
    }
    Ok(())
}

fn read_waits(db: &Connection, project_id: &str, runs: &mut Runs) -> Result<(), Error> {
    let mut statement = db.prepare(
        "SELECT execution_id, agent_id, kind, created_at AS since, resolved_at AS until
           FROM pipeline_checkpoints WHERE project_id = ?1
         UNION ALL
         SELECT w.execution_id, w.agent_id, 'quota', w.created_at,
                COALESCE(n.started_at, n.finished_at)
           FROM pipeline_node_waits w
           JOIN pipeline_executions e ON e.id = w.execution_id
           JOIN pipeline_node_runs n ON n.id = w.node_run_id
          WHERE e.project_id = ?1 AND w.reason = 'quota'
         UNION ALL
         SELECT caller_execution_id, caller_agent_id, 'call', created_at,
                CASE WHEN state <> 'pending' THEN updated_at END
           FROM pipeline_calls WHERE project_id = ?1
         ORDER BY 4",
    )?;
    let mut rows = statement.query([project_id])?;
    while let Some(row) = rows.next()? {
        let execution: String = row.get(0)?;
        let Some(run) = runs.get(&execution) else {
            continue;
        };
        let agent: String = row.get(1)?;
        let kind: String = row.get(2)?;
        let since: String = row.get(3)?;
        let until: Option<String> = row.get(4)?;
        let Some(start_ms) = ms(&since) else {
            continue;
        };
        // A run that ended no longer waits.
        let end_ms = until.as_deref().and_then(ms).or(run.end_ms);
        agent_of(run, &agent, &agent).waits.push(AgentWait {
            start_ms,
            end_ms: end_ms.map(|end| end.max(start_ms)),
            wait: match kind.as_str() {
                "question" => WaitFor::Answer,
                "quota" => WaitFor::Quota,
                "call" => WaitFor::Call,
                _ => WaitFor::Review,
            },
        });
    }
    Ok(())
}

fn read_outputs(
    db: &Connection,
    project_id: &str,
    since: &str,
    runs: &mut Runs,
) -> Result<(), Error> {
    let mut statement = db.prepare(
        "SELECT DISTINCT a.execution_id, a.producer_agent, a.artifact_type
           FROM pipeline_artifacts a JOIN pipeline_executions e ON e.id = a.execution_id
          WHERE e.project_id = ?1 AND a.artifact_type IS NOT NULL
            AND (e.finished_at IS NULL OR e.finished_at >= ?2)
          ORDER BY a.execution_id, a.created_at",
    )?;
    let mut rows = statement.query(params![project_id, since])?;
    while let Some(row) = rows.next()? {
        let execution: String = row.get(0)?;
        let producer: String = row.get(1)?;
        let name: String = row.get(2)?;
        if let Some(agent) = runs.get(&execution).and_then(|run| {
            run.agents
                .iter_mut()
                .find(|agent| agent.agent_id == producer)
        }) && !agent.artifacts.contains(&name)
        {
            agent.artifacts.push(name);
        }
    }
    let mut statement = db.prepare(
        "SELECT s.execution_id, s.agent_id, s.display_line
           FROM execution_agent_summaries s JOIN pipeline_executions e ON e.id = s.execution_id
          WHERE e.project_id = ?1 AND s.valid = 1
            AND (e.finished_at IS NULL OR e.finished_at >= ?2)
          ORDER BY s.id",
    )?;
    let mut rows = statement.query(params![project_id, since])?;
    while let Some(row) = rows.next()? {
        let execution: String = row.get(0)?;
        let author: String = row.get(1)?;
        let line: String = row.get(2)?;
        if let Some(agent) = runs
            .get(&execution)
            .and_then(|run| run.agents.iter_mut().find(|agent| agent.agent_id == author))
        {
            agent.summary = first_line(&line);
        }
    }
    Ok(())
}

/// Where a pulsation is between two of its events.
struct StageWalk {
    stage: Option<usize>,
    since: i64,
    checkpoint: bool,
}

/// The stages of the pulsations, from the transitions the host recorded (`pulse_events`).
fn read_stages(
    db: &Connection,
    project_id: &str,
    since: &str,
    runs: &mut Runs,
) -> Result<(), Error> {
    let mut statement = db.prepare(
        "SELECT v.pulsation_id, v.to_status, v.to_stage, v.created_at
           FROM pulse_events v JOIN pulsations p ON p.id = v.pulsation_id
          WHERE p.project_id = ?1 AND v.to_status IS NOT NULL AND p.status <> 'idle'
            AND (p.status NOT IN ('done', 'failed') OR p.updated_at >= ?2)
          ORDER BY v.pulsation_id, v.created_at, v.rowid",
    )?;
    let mut rows = statement.query(params![project_id, since])?;
    let mut walks: HashMap<String, StageWalk> = HashMap::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let status: String = row.get(1)?;
        let stage: Option<String> = row.get(2)?;
        let at: String = row.get(3)?;
        let (Some(at), Some(run)) = (ms(&at), runs.get(&id)) else {
            continue;
        };
        let walk = walks.entry(id).or_insert(StageWalk {
            stage: None,
            since: at,
            checkpoint: false,
        });
        let next = stage
            .as_deref()
            .and_then(|stage| STAGE_AGENTS.iter().position(|(db, _, _)| *db == stage))
            .or(walk.stage);
        let working = matches!(status.as_str(), "planning" | "running");
        let checkpoint = status == "checkpoint";
        let same = next == walk.stage && checkpoint == walk.checkpoint;
        if same && (working || checkpoint) {
            continue;
        }
        close_stage(
            run,
            walk,
            Some(at),
            match status.as_str() {
                "failed" if run.status == SessionStatus::Cancelled => TurnEnd::Cancelled,
                "failed" => TurnEnd::Failed,
                _ => TurnEnd::Done,
            },
        );
        walk.stage = next.filter(|_| working || checkpoint);
        walk.since = at;
        walk.checkpoint = checkpoint;
    }
    for (id, walk) in walks {
        if let Some(run) = runs.get(&id) {
            let end = run.end_ms;
            close_stage(run, &walk, end, TurnEnd::Running);
        }
    }
    Ok(())
}

fn close_stage(run: &mut RunHistory, walk: &StageWalk, at: Option<i64>, end: TurnEnd) {
    let Some((_, id, name)) = walk.stage.map(|stage| STAGE_AGENTS[stage]) else {
        return;
    };
    let agent = agent_of(run, id, name);
    if walk.checkpoint {
        agent.waits.push(AgentWait {
            start_ms: walk.since,
            end_ms: at,
            wait: WaitFor::Review,
        });
    } else {
        agent.turns.push(AgentTurn {
            start_ms: walk.since,
            end_ms: at,
            end: if at.is_some() && end == TurnEnd::Running {
                TurnEnd::Done
            } else {
                end
            },
        });
    }
}

/// The tokens the CLIs reported, by agent. An agent whose CLI reported none keeps `None`: the
/// screen says it was not measured instead of showing a zero.
fn read_tokens(db: &Connection, project_id: &str, runs: &mut Runs) -> Result<(), Error> {
    // Nothing is spent before the first run that was read: the rest of the ledger is left alone.
    // A day of room, since the index holds the text of the moment.
    let Some(first) = runs.list.iter().map(|run| run.start_ms).min() else {
        return Ok(());
    };
    let first = chrono::DateTime::from_timestamp_millis(first - 24 * 60 * 60 * 1_000)
        .unwrap_or_default()
        .format("%Y-%m-%d")
        .to_string();
    let mut statement = db.prepare(
        "SELECT n.execution_id, n.agent_id, SUM(u.total_tokens)
           FROM token_usage_records u
           JOIN pipeline_node_runs n ON n.terminal_run_id = u.source_id
          WHERE u.source_kind = 'terminal_run' AND u.project_id = ?1
            AND u.started_at >= ?2 AND n.status <> 'reused'
          GROUP BY 1, 2
         UNION ALL
         SELECT t.pulsation_id,
                CASE t.agent_role WHEN 'intake_router' THEN 'intake'
                  WHEN 'task_specifier' THEN 'specification' WHEN 'contract_agent' THEN 'contract'
                  WHEN 'backend_agent' THEN 'code' WHEN 'test_agent' THEN 'test'
                  WHEN 'integrator' THEN 'integrator' END,
                SUM(u.total_tokens)
           FROM token_usage_records u JOIN terminal_runs t ON t.id = u.source_id
          WHERE u.source_kind = 'terminal_run' AND u.project_id = ?1
            AND u.started_at >= ?2 AND t.pulsation_id IS NOT NULL AND t.agent_role IS NOT NULL
          GROUP BY 1, 2",
    )?;
    let mut rows = statement.query([project_id, &first])?;
    while let Some(row) = rows.next()? {
        let execution: Option<String> = row.get(0)?;
        let agent: Option<String> = row.get(1)?;
        let tokens: Option<i64> = row.get(2)?;
        let (Some(execution), Some(agent), Some(tokens)) = (execution, agent, tokens) else {
            continue;
        };
        if let Some(found) = runs
            .get(&execution)
            .and_then(|run| run.agents.iter_mut().find(|known| known.agent_id == agent))
        {
            found.tokens = u64::try_from(tokens).ok();
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "pulse_history_tests.rs"]
mod tests;
