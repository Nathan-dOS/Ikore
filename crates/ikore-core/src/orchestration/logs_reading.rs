//! What each agent did, for the `Logs` screen (`N206`, `N207`, `N208`, `N220`): every session of
//! an agent in a project since a moment, with who it was, what it waited for, what it cost, and
//! what the host kept of it. A "log" is one run of an agent: the chain stays in `Pulsations`.
//!
//! Read-only, and in a handful of queries whatever the number of runs. Nothing here calls a model:
//! the screen groups, filters and finds patterns by itself.
//!
//! The numbers of the executions, their names and the waits of their agents are the ones
//! `Pulsations` reads (`pulse_history`), so a run is called the same on both screens.

use std::collections::{HashMap, HashSet};

use chrono::DateTime;
use ikore_terminal::{ActionStatus, EventDetailV1, ToolKind};
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::Serialize;
use serde_json::Value;

use super::{AgentWait, PersistenceService, PersistenceServiceError as Error, RunHistory, WaitFor};
use crate::host::agent_names::{default_stage_agent_id, default_stage_label};
use crate::host::timeline::TimelineEventKind;

/// How far before the start of a run, and after its end, a host event still belongs to it: the
/// host writes what happened a moment after it did.
const SLACK_MS: i64 = 5_000;
/// How much of the end of a failed result the summary reading keeps, for the patterns.
const EXCERPT_CHARS: i64 = 4_000;

/// The window of a reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogsQuery {
    /// Runs going on at this moment or later (RFC 3339).
    pub since: String,
    /// Runs of each engine at most, the newest kept.
    pub most_runs: usize,
}

/// How a run of an agent stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogRunStatus {
    Queued,
    Running,
    /// Its execution waits for the developer at this agent.
    NeedsYou,
    /// It waits for the quota of its account.
    Quota,
    Done,
    Failed,
    Cancelled,
}

/// What an agent of a run waited for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LogWait {
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub wait: WaitFor,
}

/// The tokens a CLI or a provider reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LogTokens {
    pub input: u64,
    pub output: u64,
    pub total: u64,
    /// Some turn of it was not measured.
    pub partial: bool,
}

/// One run of one agent.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LogRun {
    pub id: String,
    /// A call to a provider, with no session of a CLI behind it.
    pub api: bool,
    pub execution_id: Option<String>,
    /// The number of the execution, as `Pulsations` shows it.
    pub number: Option<u64>,
    pub pipeline_id: Option<String>,
    /// The pipeline, or where the session was started from.
    pub pipeline: String,
    pub branch: Option<String>,
    /// What the execution is about, in the developer's words.
    pub title: Option<String>,
    /// The same agent keeps the same id in all its runs (`N138`).
    pub agent_id: String,
    pub agent: String,
    /// The role of a built-in stage, as the database keeps it.
    pub role: Option<String>,
    pub backend: Option<String>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub status: LogRunStatus,
    pub start_ms: i64,
    pub end_ms: Option<i64>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub tokens: Option<LogTokens>,
    /// The tokens of each turn, in order, when the CLI reported them.
    pub turn_tokens: Vec<Option<u64>>,
    /// An estimate of the price, for a provider call. A CLI session has none.
    pub cost_usd: Option<f64>,
    /// The last line it said about its work.
    pub summary: Option<String>,
    pub waits: Vec<LogWait>,
    /// The run of the orchestration behind it, which other screens name it by.
    pub agent_run_id: Option<String>,
}

/// Which half of a tool use an event is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LogStep {
    Call {
        ordinal: u32,
        tool: ToolKind,
        name: String,
    },
    Result {
        ordinal: u32,
        status: ActionStatus,
        exit_code: Option<i32>,
        lines: Option<u32>,
        bytes: Option<u64>,
        duration_ms: Option<u64>,
    },
    /// The app kept only the summaries of the run.
    Withheld,
}

/// One thing the host kept of a run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LogEvent {
    pub run_id: String,
    pub at_ms: i64,
    /// Events of the same millisecond keep the order they were written in.
    pub order: u64,
    pub kind: TimelineEventKind,
    /// The first line, or the whole redacted content in the reading of one run.
    pub text: String,
    pub step: Option<LogStep>,
    /// The end of a failed result, in the reading of the whole window.
    pub excerpt: Option<String>,
    /// Written by the app and not by the CLI: which part of it.
    pub source: Option<String>,
    /// What the app wrote beside a host event.
    pub data: Option<Value>,
}

/// Everything the screen reads of a project.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LogsReading {
    /// The oldest first.
    pub runs: Vec<LogRun>,
    /// The oldest first.
    pub events: Vec<LogEvent>,
    /// There are older runs than the ones read.
    pub truncated: bool,
}

/// One run with everything that was kept of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct LogRunDetail {
    pub run_id: String,
    pub events: Vec<LogEvent>,
    /// What the app sent to the CLI, redacted, while the recording is kept.
    pub prompt: Option<String>,
    /// The raw output can still be played back.
    pub recorded: bool,
}

/// One piece of the raw output of a run, as it came out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogFrame {
    /// Milliseconds since the start of the run.
    pub elapsed_ms: u64,
    pub error_stream: bool,
    pub text: String,
}

pub(super) fn ms(text: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.timestamp_millis())
}

fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(line.chars().take(200).collect())
}

/// Where a session of a CLI was started from, when no pipeline was.
fn origin_name(origin: &str) -> &'static str {
    match origin {
        "learning" => "Learning",
        "manual" => "Manual",
        "feature" => "Feature",
        "review" => "Review",
        "notes" => "Notes",
        "reconciliation" => "Reconciliation",
        "automation" => "Automation",
        "verification" => "Verification",
        _ => "Terminal",
    }
}

/// The stage of a pulsation an agent role runs, as `Pulsations` names it.
fn stage_of(role: &str) -> Option<&'static str> {
    Some(match role {
        "intake_router" => "intake",
        "task_specifier" => "specification",
        "contract_agent" => "contract",
        "backend_agent" => "code",
        "test_agent" => "test",
        "integrator" => "integrator",
        _ => return None,
    })
}

fn role_of(key: &str) -> Option<ikore_contracts::AgentRole> {
    ikore_contracts::AgentRole::parse(key)
}

fn status_of(status: &str) -> LogRunStatus {
    match status {
        "queued" => LogRunStatus::Queued,
        "starting" | "running" | "awaiting_fallback" => LogRunStatus::Running,
        "completed" | "done" | "succeeded" => LogRunStatus::Done,
        "cancelled" => LogRunStatus::Cancelled,
        _ => LogRunStatus::Failed,
    }
}

/// The waits of an agent that touch the span of one of its runs.
fn waits_during(waits: &[AgentWait], from: i64, to: Option<i64>) -> Vec<LogWait> {
    waits
        .iter()
        .filter(|wait| {
            to.is_none_or(|to| wait.start_ms <= to + SLACK_MS)
                && wait.end_ms.is_none_or(|end| end + SLACK_MS >= from)
        })
        .map(|wait| LogWait {
            start_ms: wait.start_ms,
            end_ms: wait.end_ms,
            wait: wait.wait,
        })
        .collect()
}

/// A run whose execution waits at it says so.
pub(super) fn settle(run: &mut LogRun, history: Option<&RunHistory>) {
    if !matches!(run.status, LogRunStatus::Running | LogRunStatus::Queued) {
        return;
    }
    let open = run.waits.iter().rev().find(|wait| wait.end_ms.is_none());
    match open.map(|wait| wait.wait) {
        Some(WaitFor::Quota) => run.status = LogRunStatus::Quota,
        Some(WaitFor::Review | WaitFor::Answer) => run.status = LogRunStatus::NeedsYou,
        _ => {
            // A turn the history closed left nothing running, whatever the session says.
            let ended = history.is_some_and(|history| history.end_ms.is_some());
            if ended {
                run.status = LogRunStatus::Cancelled;
            }
        }
    }
}

/// The ids of the runs of a reading, by what a host event names them by.
struct Places<'a> {
    by_execution: HashMap<&'a str, Vec<usize>>,
    ids: HashSet<&'a str>,
}

impl<'a> Places<'a> {
    fn new(runs: &'a [LogRun]) -> Self {
        let mut by_execution: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, run) in runs.iter().enumerate() {
            if let Some(execution) = &run.execution_id {
                by_execution.entry(execution).or_default().push(index);
            }
        }
        Self {
            by_execution,
            ids: runs.iter().map(|run| run.id.as_str()).collect(),
        }
    }

    /// Which run an event belongs to. Its own id when it is one of the runs; otherwise the run of
    /// its execution that was going then, of its agent when more than one was.
    fn run_of(
        &self,
        runs: &[LogRun],
        run_id: &str,
        execution: &str,
        agent: &str,
        label: &str,
        at_ms: i64,
    ) -> Option<usize> {
        if self.ids.contains(run_id) {
            return runs.iter().position(|run| run.id == run_id);
        }
        let candidates = self.by_execution.get(execution)?;
        let mine = |index: &&usize| {
            let run = &runs[**index];
            run.agent_id == agent || run.agent.eq_ignore_ascii_case(label)
        };
        let live = |index: &&usize| {
            let run = &runs[**index];
            run.start_ms - SLACK_MS <= at_ms && run.end_ms.is_none_or(|end| at_ms <= end + SLACK_MS)
        };
        candidates
            .iter()
            .filter(mine)
            .rfind(live)
            .or_else(|| candidates.iter().rfind(live))
            .or_else(|| candidates.iter().rfind(mine))
            .copied()
    }
}

/// One row of `execution_timeline_events`, before it is placed.
struct Row {
    id: i64,
    execution: String,
    run: String,
    agent: String,
    label: String,
    sequence: u64,
    kind: TimelineEventKind,
    at_ms: i64,
    text: String,
    step: Option<LogStep>,
    excerpt: Option<String>,
    source: Option<String>,
    data: Option<Value>,
}

fn step_of(detail: Option<String>) -> Option<LogStep> {
    let detail: EventDetailV1 = serde_json::from_str(&detail?).ok()?;
    Some(match detail {
        EventDetailV1::ActionCall {
            ordinal,
            kind,
            name,
            ..
        } => LogStep::Call {
            ordinal,
            tool: kind,
            name,
        },
        EventDetailV1::ActionResult {
            ordinal,
            status,
            exit_code,
            lines,
            bytes,
            duration_ms,
            ..
        } => LogStep::Result {
            ordinal,
            status,
            exit_code,
            lines,
            bytes,
            duration_ms,
        },
        EventDetailV1::Withheld { .. } => LogStep::Withheld,
    })
}

/// The payload of a host event without what only says where it came from.
fn host_data(payload: Option<String>) -> Option<Value> {
    let mut value: Value = serde_json::from_str(&payload?).ok()?;
    if let Some(map) = value.as_object_mut() {
        map.remove("source");
    }
    Some(value)
}

/// The payload of an event when it still reads as JSON. The redaction of secrets works on the
/// serialized text and can leave one that does not; such an event keeps its summary.
pub(super) const READABLE_PAYLOAD: &str =
    "(CASE WHEN json_valid(e.payload_json) THEN e.payload_json ELSE '{}' END)";

/// What the app itself wrote, as opposed to what came from the frames of a CLI.
const WRITTEN_BY_THE_APP: &str = "COALESCE(json_extract(
    (CASE WHEN json_valid(e.payload_json) THEN e.payload_json ELSE '{}' END), '$.source'), '')
    <> 'cli_terminal'";

/// The node a session ran. A finished node names its session; one still going, or whose CLI
/// failed, does not, so the slot of the session says which step of which pipeline it was.
const SESSION_NODE: &str = "
    LEFT JOIN pipeline_node_runs n ON n.id = COALESCE(
        (SELECT m.id FROM pipeline_node_runs m
          WHERE m.terminal_run_id = t.id AND m.status <> 'reused' LIMIT 1),
        CASE WHEN t.slot_id LIKE 'pipeline:%' THEN
          (SELECT m.id FROM pipeline_executions x
             JOIN pipeline_node_runs m ON m.execution_id = x.id
            WHERE x.project_id = t.project_id AND m.status <> 'reused'
              AND t.slot_id IN (
                    'pipeline:' || x.project_id || ':' || x.pipeline_id || ':' || m.agent_id,
                    'pipeline:' || x.project_id || ':' || x.pipeline_id || ':' || x.id || ':'
                        || m.agent_id)
              AND julianday(m.started_at) <= julianday(t.created_at) + 5.0 / 86400.0
              AND (m.finished_at IS NULL
                   OR julianday(m.finished_at) >= julianday(t.created_at) - 5.0 / 86400.0)
            ORDER BY julianday(m.started_at) DESC LIMIT 1)
        END)";

fn read_rows(
    db: &Connection,
    condition: &str,
    values: &[&dyn rusqlite::ToSql],
) -> Result<Vec<Row>, Error> {
    // A failed result keeps its end, where a test run sums itself up; everything else only its
    // first line. The payload is read only for what needs it.
    let payload = READABLE_PAYLOAD;
    let sql = format!(
        "SELECT e.id, e.execution_id, e.run_id, e.agent_id, e.agent_label_at_event, e.sequence,
                e.event_kind, e.occurred_at, e.summary,
                json_extract({payload}, '$.detail') AS detail,
                json_extract({payload}, '$.source') AS source,
                CASE WHEN e.event_kind IN ('error', 'warning')
                       OR COALESCE(json_extract({payload}, '$.detail.exit_code'), 0) <> 0
                       OR json_extract({payload}, '$.detail.status') IN ('error', 'denied')
                     THEN substr(COALESCE(json_extract({payload}, '$.errorLines'), '')
                                 || char(10)
                                 || COALESCE(json_extract({payload}, '$.content'), ''),
                                 -{EXCERPT_CHARS}) END AS excerpt,
                CASE WHEN COALESCE(json_extract({payload}, '$.source'), '') <> 'cli_terminal'
                     THEN {payload} END AS host_payload
           FROM execution_timeline_events e
          WHERE {condition}
          ORDER BY e.id ASC"
    );
    let mut statement = db.prepare(&sql)?;
    let rows = statement
        .query_map(values, |row| {
            let at: String = row.get("occurred_at")?;
            let kind: String = row.get("event_kind")?;
            let source: Option<String> = row.get("source")?;
            let excerpt: Option<String> = row.get("excerpt")?;
            Ok(Row {
                id: row.get("id")?,
                execution: row.get("execution_id")?,
                run: row.get("run_id")?,
                agent: row.get("agent_id")?,
                label: row.get("agent_label_at_event")?,
                sequence: row.get("sequence")?,
                kind: TimelineEventKind::parse(&kind).unwrap_or(TimelineEventKind::System),
                at_ms: ms(&at).unwrap_or_default(),
                text: row.get("summary")?,
                step: step_of(row.get("detail")?),
                excerpt: excerpt.filter(|text| !text.trim().is_empty()),
                data: host_data(row.get("host_payload")?),
                source: source.filter(|source| source != "cli_terminal"),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

impl PersistenceService {
    /// Every run of an agent of a project going on at `query.since` or later, with what the host
    /// kept of it.
    pub fn logs_reading(&self, project_id: &str, query: &LogsQuery) -> Result<LogsReading, Error> {
        let history = self.pulse_history(project_id, &query.since, query.most_runs)?;
        let executions: HashMap<&str, &RunHistory> = history
            .runs
            .iter()
            .map(|run| (run.id.as_str(), run))
            .collect();
        let db = self.connection()?;
        let limit = i64::try_from(query.most_runs).unwrap_or(i64::MAX);
        let (mut runs, sessions) =
            read_sessions(&db, project_id, &query.since, limit, &executions, None)?;
        let api = read_provider_calls(&db, project_id, &query.since, limit, &executions)?;
        let truncated = history.truncated || sessions >= limit || api.len() as i64 >= limit;
        runs.extend(api);
        read_session_tokens(&db, project_id, &mut runs)?;
        read_session_summaries(&db, project_id, &query.since, &mut runs)?;
        for run in &mut runs {
            let history = run
                .execution_id
                .as_deref()
                .and_then(|id| executions.get(id))
                .copied();
            settle(run, history);
        }
        runs.sort_by(|a, b| a.start_ms.cmp(&b.start_ms).then_with(|| a.id.cmp(&b.id)));

        let rows = read_rows(
            &db,
            "e.project_id = ?1 AND e.occurred_at >= ?2",
            params![project_id, query.since],
        )?;
        let events = place(&runs, rows);
        Ok(LogsReading {
            runs,
            events,
            truncated,
        })
    }

    /// One run with the whole content of what was kept, the request the app sent and whether the
    /// raw output can still be played back.
    pub fn log_run(&self, project_id: &str, run_id: &str) -> Result<LogRunDetail, Error> {
        let db = self.connection()?;
        // A session of another project is not read, whatever its id.
        let session: Option<(String, Option<i64>, Option<i64>)> = db
            .query_row(
                &format!(
                    "SELECT COALESCE(n.execution_id, t.pulsation_id, t.id), t.started_at,
                            t.finished_at
                       FROM terminal_runs t
                       {SESSION_NODE}
                      WHERE t.id = ?1 AND t.project_id = ?2 LIMIT 1"
                ),
                params![run_id, project_id],
                |row| {
                    let at = |index: usize| -> rusqlite::Result<Option<i64>> {
                        Ok(row
                            .get::<_, Option<String>>(index)?
                            .and_then(|text| ms(&text)))
                    };
                    Ok((row.get(0)?, at(1)?, at(2)?))
                },
            )
            .optional()?;
        let Some((execution, from, to)) = session else {
            return Ok(LogRunDetail {
                run_id: run_id.to_owned(),
                events: read_provider_output(&db, project_id, run_id)?,
                ..Default::default()
            });
        };
        let mut events = read_session_events(&db, run_id)?;
        // What the app itself wrote about this session or about its execution while it ran.
        let host = read_rows(
            &db,
            &format!(
                "e.project_id = ?1 AND (e.run_id = ?2 OR e.execution_id = ?3)
                   AND {WRITTEN_BY_THE_APP}"
            ),
            params![project_id, run_id, execution],
        )?
        .into_iter()
        .filter(|row| {
            from.is_none_or(|from| row.at_ms + SLACK_MS >= from)
                && to.is_none_or(|to| row.at_ms <= to + SLACK_MS)
        })
        .collect::<Vec<_>>();
        // Placed as the week places them, among the runs of the execution: another agent's
        // refusal stays with that agent.
        let (siblings, _) = read_sessions(
            &db,
            project_id,
            "",
            i64::MAX,
            &HashMap::new(),
            Some(&execution),
        )?;
        if siblings.iter().any(|sibling| sibling.id == run_id) {
            events.extend(
                place(&siblings, host)
                    .into_iter()
                    .filter(|event| event.run_id == run_id),
            );
        } else {
            events.extend(
                host.into_iter()
                    .map(|row| row.into_event(run_id.to_owned())),
            );
        }
        events.sort_by_key(|event| (event.at_ms, event.order));
        let reader = self.open_run_recording_reader(run_id)?;
        Ok(LogRunDetail {
            run_id: run_id.to_owned(),
            events,
            prompt: reader
                .as_ref()
                .and_then(|reader| reader.read_prompt().ok().flatten()),
            recorded: reader.is_some(),
        })
    }

    /// The raw output of a session of the project, piece by piece, while it is kept.
    pub fn log_recording(
        &self,
        project_id: &str,
        run_id: &str,
    ) -> Result<Option<Vec<LogFrame>>, Error> {
        let known: i64 = self.connection()?.query_row(
            "SELECT COUNT(*) FROM terminal_runs WHERE id = ?1 AND project_id = ?2",
            params![run_id, project_id],
            |row| row.get(0),
        )?;
        if known == 0 {
            return Ok(None);
        }
        let Some(reader) = self.open_run_recording_reader(run_id)? else {
            return Ok(None);
        };
        let frames = reader
            .read_all_frames()
            .map_err(|error| Error::Validation(format!("unreadable recording: {error}")))?;
        Ok(Some(
            frames
                .into_iter()
                .map(|frame| LogFrame {
                    elapsed_ms: frame.elapsed_ms,
                    error_stream: matches!(frame.stream, ikore_terminal::RecordedStream::Stderr),
                    text: frame.text,
                })
                .collect(),
        ))
    }
}

impl Row {
    fn into_event(self, run_id: String) -> LogEvent {
        // Host events have no sequence of the session: they order by when they were written.
        let order = match &self.source {
            Some(_) => u64::try_from(self.id).unwrap_or(u64::MAX),
            None => self.sequence,
        };
        LogEvent {
            run_id,
            at_ms: self.at_ms,
            order,
            kind: self.kind,
            text: self.text,
            step: self.step,
            excerpt: self.excerpt,
            source: self.source,
            data: self.data,
        }
    }
}

/// Puts each row on its run. Rows of runs that were not read are left out.
fn place(runs: &[LogRun], rows: Vec<Row>) -> Vec<LogEvent> {
    let places = Places::new(runs);
    let mut events: Vec<LogEvent> = rows
        .into_iter()
        .filter_map(|row| {
            let index = places.run_of(
                runs,
                &row.run,
                &row.execution,
                &row.agent,
                &row.label,
                row.at_ms,
            )?;
            Some(row.into_event(runs[index].id.clone()))
        })
        .collect();
    events.sort_by_key(|event| (event.at_ms, event.order));
    events
}

/// The sessions of the CLIs, with the node of a pipeline or the stage of a pulsation they ran.
/// The step named by the slot of a pipeline session: `pipeline:{project}:{pipeline}:…:{agent}`.
fn agent_of_pipeline_slot(slot: &str) -> Option<&str> {
    let rest = slot.strip_prefix("pipeline:")?;
    rest.rsplit(':').next().filter(|agent| !agent.is_empty())
}

pub(super) fn read_sessions(
    db: &Connection,
    project_id: &str,
    since: &str,
    limit: i64,
    executions: &HashMap<&str, &RunHistory>,
    only: Option<&str>,
) -> Result<(Vec<LogRun>, i64), Error> {
    let mut statement = db.prepare(&format!(
        "SELECT t.id, t.agent_role, t.free_form_label, t.origin, t.backend,
                COALESCE(t.observed_model, t.model) AS model, t.status, t.exit_code,
                t.error_message, t.error_code, t.created_at, t.started_at, t.finished_at,
                t.pulsation_id, t.agent_run_id, t.slot_id,
                n.execution_id AS node_execution, n.agent_id AS node_agent,
                json_extract(n.agent_json, '$.displayName') AS node_name,
                i.current_label AS label
           FROM terminal_runs t
           {SESSION_NODE}
           LEFT JOIN pipeline_executions e ON e.id = n.execution_id
           LEFT JOIN agent_identities i
             ON i.project_id = t.project_id AND i.pipeline_id = e.pipeline_id
            AND i.agent_id = n.agent_id
          WHERE t.project_id = ?1
            AND (t.finished_at >= ?2
                 OR (t.finished_at IS NULL
                     AND (t.status IN ('queued', 'starting', 'running', 'awaiting_fallback')
                          OR t.updated_at >= ?2)))
            AND (?4 IS NULL OR n.execution_id = ?4 OR t.pulsation_id = ?4)
          ORDER BY t.created_at DESC, t.rowid DESC LIMIT ?3"
    ))?;
    let mut seen = HashSet::new();
    let mut count = 0_i64;
    let mut runs = Vec::new();
    let mut rows = statement.query(params![project_id, since, limit, only])?;
    while let Some(row) = rows.next()? {
        count += 1;
        let id: String = row.get("id")?;
        if !seen.insert(id.clone()) {
            continue;
        }
        let role: Option<String> = row.get("agent_role")?;
        let origin: String = row.get("origin")?;
        let node_execution: Option<String> = row.get("node_execution")?;
        let pulsation: Option<String> = row.get("pulsation_id")?;
        let execution_id = node_execution.clone().or(pulsation);
        let history = execution_id
            .as_deref()
            .and_then(|id| executions.get(id))
            .copied();

        // Who it was: the agent of the node, the stage of the pulsation, or the session itself.
        let node_agent: Option<String> = row.get("node_agent")?;
        let stage = role.as_deref().and_then(stage_of);
        let free: Option<String> = row.get("free_form_label")?;
        let slot: Option<String> = row.get("slot_id")?;
        let session_agent: Option<String> = row.get("agent_run_id")?;
        let (agent_id, agent, history_agent) = if let Some(agent_id) = node_agent {
            let name: Option<String> = row.get("label")?;
            let name = name.or(row.get("node_name")?);
            let history_agent =
                history.and_then(|run| run.agents.iter().find(|agent| agent.agent_id == agent_id));
            let name = name
                .or_else(|| history_agent.map(|agent| agent.name.clone()))
                .unwrap_or_else(|| agent_id.clone());
            (agent_id, name, history_agent)
        } else if let Some(role) = role.as_deref().and_then(role_of) {
            let history_agent = history.and_then(|run| {
                run.agents
                    .iter()
                    .find(|agent| Some(agent.agent_id.as_str()) == stage)
            });
            (
                default_stage_agent_id(role).as_str().to_owned(),
                default_stage_label(role).to_owned(),
                history_agent,
            )
        } else if let Some(agent_id) = slot.as_deref().and_then(agent_of_pipeline_slot) {
            (agent_id.to_owned(), agent_id.to_owned(), None)
        } else {
            let agent_id = session_agent.clone().or(slot).unwrap_or_else(|| id.clone());
            (
                crate::host::agent_names::coerce_agent_id(&agent_id)
                    .as_str()
                    .to_owned(),
                free.clone().unwrap_or_else(|| "Terminal".into()),
                None,
            )
        };

        let created: String = row.get("created_at")?;
        let started: Option<String> = row.get("started_at")?;
        let finished: Option<String> = row.get("finished_at")?;
        let start_ms = started
            .as_deref()
            .and_then(ms)
            .or_else(|| ms(&created))
            .unwrap_or_default();
        let end_ms = finished.as_deref().and_then(ms);
        let status: String = row.get("status")?;
        let error: Option<String> = row.get("error_message")?;
        let code: Option<String> = row.get("error_code")?;
        let waits = history_agent
            .map(|agent| waits_during(&agent.waits, start_ms, end_ms))
            .unwrap_or_default();
        runs.push(LogRun {
            id,
            api: false,
            number: history.map(|run| run.number),
            pipeline_id: history.map(|run| run.pipeline_id.clone()),
            pipeline: history
                .map(|run| run.pipeline_name.clone())
                .unwrap_or_else(|| origin_name(&origin).into()),
            branch: history.and_then(|run| run.branch.clone()),
            title: history.and_then(|run| run.title.clone()),
            execution_id,
            agent_id,
            agent,
            role,
            backend: row.get("backend")?,
            model: row.get("model")?,
            provider: None,
            status: status_of(&status),
            start_ms,
            end_ms,
            exit_code: row.get("exit_code")?,
            error: error
                .as_deref()
                .map(super::sanitized_observation_text)
                .as_deref()
                .and_then(first_line)
                .or(code),
            tokens: None,
            turn_tokens: Vec::new(),
            cost_usd: None,
            summary: history_agent.and_then(|agent| agent.summary.clone()),
            waits,
            agent_run_id: session_agent,
        });
    }
    Ok((runs, count))
}

/// The calls to providers that no session of a CLI ran: the other half of the runs.
fn read_provider_calls(
    db: &Connection,
    project_id: &str,
    since: &str,
    limit: i64,
    executions: &HashMap<&str, &RunHistory>,
) -> Result<Vec<LogRun>, Error> {
    let mut statement = db.prepare(
        "SELECT a.id, a.agent_name, a.status, a.input_tokens, a.output_tokens, a.provider, a.model,
                a.estimated_cost_usd, a.created_at, a.updated_at, j.last_error, j.started_at,
                j.finished_at, j.pulsation_id, o.validation_error
           FROM agent_runs a
           JOIN jobs j ON j.id = a.job_id
           LEFT JOIN pulsations p ON p.id = j.pulsation_id
           LEFT JOIN agent_run_outputs o ON o.agent_run_id = a.id
          WHERE (p.project_id = ?1 OR j.project_id = ?1) AND a.updated_at >= ?2
            AND NOT EXISTS (SELECT 1 FROM terminal_runs t WHERE t.agent_run_id = a.id)
          ORDER BY a.created_at DESC, a.rowid DESC LIMIT ?3",
    )?;
    let mut rows = statement.query(params![project_id, since, limit])?;
    let mut runs = Vec::new();
    while let Some(row) = rows.next()? {
        let execution: Option<String> = row.get("pulsation_id")?;
        let history = execution
            .as_deref()
            .and_then(|id| executions.get(id))
            .copied();
        let name: String = row.get("agent_name")?;
        let status: String = row.get("status")?;
        let created: String = row.get("created_at")?;
        let started: Option<String> = row.get("started_at")?;
        let finished: Option<String> = row.get("finished_at")?;
        let updated: String = row.get("updated_at")?;
        let start_ms = started
            .as_deref()
            .and_then(ms)
            .or_else(|| ms(&created))
            .unwrap_or_default();
        let status = status_of(&status);
        let end_ms = finished.as_deref().and_then(ms).or_else(|| {
            (!matches!(status, LogRunStatus::Running | LogRunStatus::Queued))
                .then(|| ms(&updated))
                .flatten()
        });
        let input: Option<i64> = row.get("input_tokens")?;
        let output: Option<i64> = row.get("output_tokens")?;
        let tokens = (input.is_some() || output.is_some()).then(|| {
            let input = u64::try_from(input.unwrap_or(0)).unwrap_or(0);
            let output = u64::try_from(output.unwrap_or(0)).unwrap_or(0);
            LogTokens {
                input,
                output,
                total: input + output,
                partial: false,
            }
        });
        let invalid: Option<String> = row.get("validation_error")?;
        let last: Option<String> = row.get("last_error")?;
        let id: String = row.get("id")?;
        runs.push(LogRun {
            agent_run_id: Some(id.clone()),
            id,
            api: true,
            number: history.map(|run| run.number),
            pipeline_id: history.map(|run| run.pipeline_id.clone()),
            pipeline: history
                .map(|run| run.pipeline_name.clone())
                .unwrap_or_else(|| "Provider".into()),
            branch: history.and_then(|run| run.branch.clone()),
            title: history.and_then(|run| run.title.clone()),
            execution_id: execution,
            agent_id: crate::host::agent_names::coerce_agent_id(&name)
                .as_str()
                .to_owned(),
            agent: name,
            role: None,
            backend: None,
            model: row.get("model")?,
            provider: row.get("provider")?,
            status,
            start_ms,
            end_ms,
            exit_code: None,
            error: invalid
                .or(last)
                .as_deref()
                .map(super::sanitized_observation_text)
                .as_deref()
                .and_then(first_line),
            tokens,
            turn_tokens: Vec::new(),
            cost_usd: row.get("estimated_cost_usd")?,
            summary: None,
            waits: Vec::new(),
        });
    }
    Ok(runs)
}

/// The tokens the CLIs reported, by session and by turn. A session whose CLI reported none keeps
/// `None`: the screen says it was not measured instead of showing a zero.
fn read_session_tokens(
    db: &Connection,
    project_id: &str,
    runs: &mut [LogRun],
) -> Result<(), Error> {
    let index: HashMap<String, usize> = runs
        .iter()
        .enumerate()
        .filter(|(_, run)| !run.api)
        .map(|(index, run)| (run.id.clone(), index))
        .collect();
    let Some(first) = runs.iter().map(|run| run.start_ms).min() else {
        return Ok(());
    };
    let first = DateTime::from_timestamp_millis(first - 24 * 60 * 60 * 1_000)
        .unwrap_or_default()
        .format("%Y-%m-%d")
        .to_string();
    let mut statement = db.prepare(
        "SELECT source_id, unit_key, input_tokens, output_tokens, total_tokens, quality
           FROM token_usage_records
          WHERE source_kind = 'terminal_run' AND project_id = ?1 AND started_at >= ?2",
    )?;
    let mut rows = statement.query([project_id, &first])?;
    while let Some(row) = rows.next()? {
        let source: String = row.get(0)?;
        let Some(run) = index.get(&source).map(|index| &mut runs[*index]) else {
            continue;
        };
        let unit: String = row.get(1)?;
        let input: Option<i64> = row.get(2)?;
        let output: Option<i64> = row.get(3)?;
        let total: Option<i64> = row.get(4)?;
        let quality: String = row.get(5)?;
        let input_count = u64::try_from(input.unwrap_or(0)).unwrap_or(0);
        let output_count = u64::try_from(output.unwrap_or(0)).unwrap_or(0);
        let counted = total
            .and_then(|total| u64::try_from(total).ok())
            .or_else(|| (input.is_some() || output.is_some()).then(|| input_count + output_count));
        if let Some(turn) = unit
            .strip_prefix("turn-")
            .and_then(|number| number.parse::<usize>().ok())
            .filter(|turn| (1..=10_000).contains(turn))
        {
            if run.turn_tokens.len() < turn {
                run.turn_tokens.resize(turn, None);
            }
            run.turn_tokens[turn - 1] = counted;
        }
        match counted {
            Some(count) => {
                let tokens = run.tokens.get_or_insert(LogTokens {
                    input: 0,
                    output: 0,
                    total: 0,
                    partial: false,
                });
                tokens.input += input_count;
                tokens.output += output_count;
                tokens.total += count;
                tokens.partial |= quality != "complete";
            }
            None => {
                if let Some(tokens) = &mut run.tokens {
                    tokens.partial = true;
                }
            }
        }
    }
    Ok(())
}

/// The last line each agent wrote about its work.
fn read_session_summaries(
    db: &Connection,
    project_id: &str,
    since: &str,
    runs: &mut [LogRun],
) -> Result<(), Error> {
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
        for run in runs.iter_mut() {
            if run.execution_id.as_deref() == Some(execution.as_str()) && run.agent_id == author {
                run.summary = first_line(&line);
            }
        }
    }
    Ok(())
}

/// When a call ended, its raw answer, what was read out of it, why it was invalid, the last
/// error of its job and the trace of its tools.
type KeptOutput = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// What was kept of a call to a provider: its answer, what the app read out of it, and why it
/// was refused. No session ran, so there is nothing else to tell.
fn read_provider_output(
    db: &Connection,
    project_id: &str,
    run_id: &str,
) -> Result<Vec<LogEvent>, Error> {
    let kept: Option<KeptOutput> = db
        .query_row(
            "SELECT a.updated_at, o.raw_output, o.structured_output, o.validation_error,
                    j.last_error, o.tool_trace
               FROM agent_runs a
               JOIN jobs j ON j.id = a.job_id
               LEFT JOIN pulsations p ON p.id = j.pulsation_id
               LEFT JOIN agent_run_outputs o ON o.agent_run_id = a.id
              WHERE a.id = ?1 AND (p.project_id = ?2 OR j.project_id = ?2)",
            params![run_id, project_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    let Some((at, raw, structured, invalid, last, trace)) = kept else {
        return Ok(Vec::new());
    };
    let at_ms = ms(&at).unwrap_or_default();
    // Redacted on the way out: what a provider answered was stored as it came.
    let structured = structured.map(|text| match serde_json::from_str::<Value>(&text) {
        Ok(value) => super::sanitized_observation_json(&value).to_string(),
        Err(_) => super::sanitized_observation_text(&text),
    });
    let text = |kept: Option<String>| kept.map(|kept| super::sanitized_observation_text(&kept));
    let trace = trace.filter(|trace| !matches!(trace.trim(), "" | "[]" | "{}" | "null"));
    let parts = [
        (TimelineEventKind::AssistantMessage, text(raw), None),
        (
            TimelineEventKind::Artifact,
            structured,
            Some("host_provider"),
        ),
        (
            TimelineEventKind::Artifact,
            text(trace),
            Some("host_provider_trace"),
        ),
        (TimelineEventKind::Error, text(invalid.or(last)), None),
    ];
    Ok(parts
        .into_iter()
        .filter_map(|(kind, text, source)| Some((kind, text?, source)))
        .filter(|(_, text, _)| !text.trim().is_empty())
        .enumerate()
        .map(|(order, (kind, text, source))| LogEvent {
            run_id: run_id.to_owned(),
            at_ms,
            order: order as u64,
            kind,
            text,
            step: None,
            excerpt: None,
            source: source.map(str::to_owned),
            data: None,
        })
        .collect())
}

/// Every event of one session with its whole redacted content.
fn read_session_events(db: &Connection, run_id: &str) -> Result<Vec<LogEvent>, Error> {
    let mut statement = db.prepare(
        "SELECT sequence, kind, content, detail_json, COALESCE(observed_at, created_at)
           FROM terminal_events WHERE run_id = ?1 ORDER BY sequence",
    )?;
    let events = statement
        .query_map([run_id], |row| {
            let kind: String = row.get(1)?;
            let detail: Option<String> = row.get(3)?;
            let at: String = row.get(4)?;
            let step = step_of(detail);
            Ok(LogEvent {
                run_id: run_id.to_owned(),
                at_ms: ms(&at).unwrap_or_default(),
                order: row.get(0)?,
                kind: kind_of_frame(&kind, step.as_ref()),
                text: row.get(2)?,
                step,
                excerpt: None,
                source: None,
                data: None,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(events)
}

/// The category of a frame of a CLI, as the unified timeline gives it.
fn kind_of_frame(kind: &str, step: Option<&LogStep>) -> TimelineEventKind {
    match step {
        Some(LogStep::Call { tool, .. }) => match tool {
            ToolKind::Shell => TimelineEventKind::CommandRun,
            ToolKind::Write | ToolKind::Edit => TimelineEventKind::FileChange,
            ToolKind::Mcp => TimelineEventKind::SkyMcp,
            ToolKind::Task => TimelineEventKind::Subagent,
            _ => TimelineEventKind::ToolUse,
        },
        Some(LogStep::Result {
            status, exit_code, ..
        }) => {
            if matches!(status, ActionStatus::Error) {
                TimelineEventKind::Error
            } else if exit_code.is_some() {
                TimelineEventKind::CommandRun
            } else {
                TimelineEventKind::ToolResult
            }
        }
        Some(LogStep::Withheld) => TimelineEventKind::Warning,
        None => match kind {
            "message" => TimelineEventKind::AssistantMessage,
            "tool_use" => TimelineEventKind::ToolUse,
            "tool_result" => TimelineEventKind::ToolResult,
            "warning" => TimelineEventKind::Warning,
            "error" => TimelineEventKind::Error,
            "completed" => TimelineEventKind::Completed,
            "stdout" | "stderr" => TimelineEventKind::CommandRun,
            _ => TimelineEventKind::System,
        },
    }
}

#[cfg(test)]
#[path = "logs_reading_tests.rs"]
mod tests;
