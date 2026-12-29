//! The read-only tools the Companion has over every project (`I48`, `N128`, `N139`). The host
//! runs them: they query the database and nothing else, they refuse excluded projects (`N141`),
//! they answer "not recorded" for what the history does not have (`N132`), and every statement
//! about an execution comes with the place it was read from. Credentials and the conversations of
//! the Companion are never part of what they read (`N139`).

use std::collections::{HashMap, HashSet};

use ikore_contracts::line_diff::{LineDiff, line_counts, unified};
use ikore_text_policy::sensitive_paths::{is_sensitive_directory_name, is_sensitive_file_name};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Evidence, EvidenceKind, ReachProject, definition_name};
use crate::host::accounts::PRIMARY_ACCOUNT_ID;
use crate::host::quota_runtime::AccountQuotaReading;
use crate::persistence_service::PersistenceService;
use crate::terminals::CliBackend;

pub const LIST_RUNS: &str = "list_runs";
pub const INSPECT_RUN: &str = "inspect_run";
pub const READ_RUN_OUTPUT: &str = "read_run_output";
pub const READ_RUN_CHANGES: &str = "read_run_changes";
pub const READ_AGENT_SETUP: &str = "read_agent_setup";
pub const READ_APP_STATE: &str = "read_app_state";

/// Characters of one page of an output or a diff.
const PAGE_CHARS: usize = 4_000;
/// Runs one list answers with, at most.
const MAX_LIST: usize = 30;
/// Events of one timeline, the newest kept.
const MAX_EVENTS: usize = 80;
/// Changed lines one page of a diff shows.
const PAGE_LINES: usize = 160;
/// Characters of diff text one file is read up to.
const MAX_DIFF_CHARS: usize = 200_000;

pub fn is_reach_tool(name: &str) -> bool {
    matches!(
        name,
        LIST_RUNS
            | INSPECT_RUN
            | READ_RUN_OUTPUT
            | READ_RUN_CHANGES
            | READ_AGENT_SETUP
            | READ_APP_STATE
    )
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

/// The schemas the model sees, in the order the tools are offered.
pub(crate) fn schemas() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            LIST_RUNS,
            "List executions of any project the Companion reads, newest first, each with a model-less one-line summary (state, why it stopped, when it resumes, files it holds) and the link to cite. Filter by project, pipeline, agent (current or former name), state, and time.",
            object(
                json!({
                    "project": { "type": "string" },
                    "pipeline": { "type": "string" },
                    "agent": { "type": "string" },
                    "state": { "type": "string" },
                    "since": { "type": "string", "description": "RFC3339" },
                    "until": { "type": "string", "description": "RFC3339" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MAX_LIST }
                }),
                &[],
            ),
        ),
        (
            INSPECT_RUN,
            "Read one execution's timeline: the steps with agent, model and state, failures, compactions, checkpoints, loop rounds and queue waits. A step the history does not have answers not_recorded.",
            object(
                json!({
                    "runId": { "type": "string" },
                    "step": { "type": "integer", "minimum": 1 }
                }),
                &["runId"],
            ),
        ),
        (
            READ_RUN_OUTPUT,
            "Read the recorded output of one step of an execution, one page at a time.",
            object(
                json!({
                    "runId": { "type": "string" },
                    "step": { "type": "integer", "minimum": 1 },
                    "page": { "type": "integer", "minimum": 1 }
                }),
                &["runId"],
            ),
        ),
        (
            READ_RUN_CHANGES,
            "Read what an execution changed: the files with their counts, or the diff of one file, one page at a time.",
            object(
                json!({
                    "runId": { "type": "string" },
                    "path": { "type": "string" },
                    "page": { "type": "integer", "minimum": 1 }
                }),
                &["runId"],
            ),
        ),
        (
            READ_AGENT_SETUP,
            "Read how an agent is configured: model, reserves, fallback, permissions, limits and its former names. Never credentials.",
            object(
                json!({
                    "agent": { "type": "string" },
                    "project": { "type": "string" }
                }),
                &["agent"],
            ),
        ),
        (
            READ_APP_STATE,
            "Read the app's queues (slot, file, disk, quota), the quota meter of each account, resource limits and the alerts that wait for the developer.",
            object(json!({}), &[]),
        ),
    ]
}

/// A tool's answer: the JSON the model reads and the places it came from.
#[derive(Debug, Default)]
pub struct ReachAnswer {
    pub content: String,
    pub evidence: Vec<Evidence>,
}

struct Reader<'a> {
    persistence: &'a PersistenceService,
    projects: Vec<ReachProject>,
    evidence: Vec<Evidence>,
}

/// One execution of either engine.
struct Run {
    id: String,
    project_id: String,
    number: u64,
    pipeline: String,
    pipeline_id: Option<String>,
    branch: Option<String>,
    status: String,
    created_at: String,
    finished_at: Option<String>,
    definition: Option<String>,
    pulsation: bool,
}

impl Run {
    fn title(&self) -> String {
        format!("{} #{}", self.pipeline, self.number)
    }
}

const RUN_QUERY: &str =
    "SELECT e.id, e.project_id, e.rowid, e.pipeline_id, e.branch, e.status, e.created_at,
            e.finished_at, e.definition_json, 0
     FROM pipeline_executions e
     UNION ALL
     SELECT p.id, p.project_id, COALESCE(p.queue_sequence, 0), NULL, NULL, p.status,
            p.created_at, CASE WHEN p.status IN ('done','failed') THEN p.updated_at END,
            p.feature_name, 1
     FROM pulsations p";

fn run_of(row: &rusqlite::Row<'_>) -> rusqlite::Result<Run> {
    let pulsation: bool = row.get::<_, i64>(9)? == 1;
    let pipeline_id: Option<String> = row.get(3)?;
    let text: String = row.get(8)?;
    let pipeline = if pulsation {
        "Implementation".to_owned()
    } else {
        definition_name(&text, pipeline_id.as_deref().unwrap_or("pipeline"))
    };
    Ok(Run {
        id: row.get(0)?,
        project_id: row.get(1)?,
        number: row.get(2)?,
        pipeline,
        pipeline_id,
        branch: row.get(4)?,
        status: row.get(5)?,
        created_at: row.get(6)?,
        finished_at: row.get(7)?,
        definition: (!pulsation).then_some(text),
        pulsation,
    })
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListArgs {
    project: Option<String>,
    pipeline: Option<String>,
    agent: Option<String>,
    state: Option<String>,
    since: Option<String>,
    until: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunArgs {
    run_id: String,
    step: Option<usize>,
    path: Option<String>,
    page: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AgentArgs {
    agent: String,
    project: Option<String>,
}

/// The display name of an agent in the definition a run pinned.
fn display_name<'a>(definition: &'a Value, agent: &'a str) -> &'a str {
    definition["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|block| block["id"].as_str() == Some(agent))
        .and_then(|block| block["displayName"].as_str())
        .unwrap_or(agent)
}

fn model_of(definition: &Value, agent: &str) -> Option<String> {
    let block = definition["agents"]
        .as_array()?
        .iter()
        .find(|block| block["id"].as_str() == Some(agent))?;
    block["agent"]["model"]
        .as_str()
        .or_else(|| block["agent"]["backend"].as_str())
        .map(str::to_owned)
}

fn hhmm(iso: &str) -> String {
    crate::host::execution_summary::format_short_hhmm(iso)
}

/// The text with its secrets taken out, whole and before it is cut into pages: a page can end
/// in the middle of a key, and half a key is not recognised (`ADR-030`).
fn without_secrets(text: &str) -> Option<String> {
    crate::secret_redactor::redact_context(text)
        .ok()
        .map(|redacted| redacted.text)
}

/// A file the repository reader refuses to open: what changed in it is not read either.
fn holds_secrets(path: &str) -> bool {
    let mut parts = path.split(['/', '\\']).collect::<Vec<_>>();
    let name = parts.pop().unwrap_or_default();
    is_sensitive_file_name(name) || parts.iter().any(|part| is_sensitive_directory_name(part))
}

/// What exists and is kept from the Companion.
fn withheld(detail: &str) -> Value {
    json!({ "status": "withheld", "note": detail })
}

fn page_of(text: &str, page: usize) -> (String, usize) {
    let characters = text.chars().collect::<Vec<_>>();
    let pages = characters.len().div_ceil(PAGE_CHARS).max(1);
    let start = (page.max(1) - 1).saturating_mul(PAGE_CHARS);
    let body = characters
        .iter()
        .skip(start)
        .take(PAGE_CHARS)
        .collect::<String>();
    (body, pages)
}

impl Reader<'_> {
    fn project_name(&self, id: &str) -> String {
        self.projects
            .iter()
            .find(|project| project.id == id)
            .map_or_else(|| "?".to_owned(), |project| project.name.clone())
    }

    fn readable(&self, id: &str) -> bool {
        self.projects
            .iter()
            .any(|project| project.id == id && !project.excluded)
    }

    /// The readable project the model named, by id or name. An excluded one is refused.
    fn project(&self, named: &str) -> Result<String, String> {
        let found = self
            .projects
            .iter()
            .find(|project| project.id == named || project.name.eq_ignore_ascii_case(named))
            .ok_or_else(|| format!("No project is called {named}."))?;
        if found.excluded {
            return Err(format!(
                "{} is outside what the Companion reads. The developer took it out.",
                found.name
            ));
        }
        Ok(found.id.clone())
    }

    fn evidence_for(&mut self, run: &Run, kind: EvidenceKind, at: Option<&str>) -> Value {
        let project = self.project_name(&run.project_id);
        let prefix = match kind {
            EvidenceKind::Pulsation => "Pulsations",
            EvidenceKind::Pipeline => "Pipelines",
            EvidenceKind::File => "Workspace",
            EvidenceKind::Logs => "Logs",
        };
        let mut label = format!("{prefix} · {project} · {}", run.title());
        if let Some(at) = at {
            label.push_str(&format!(" · {}", hhmm(at)));
        }
        let evidence = Evidence {
            kind,
            project_id: run.project_id.clone(),
            subject_id: run.id.clone(),
            label: label.clone(),
            at: at.map(str::to_owned),
        };
        self.evidence.push(evidence);
        json!({ "label": label, "runId": run.id })
    }

    fn runs(&self) -> Result<Vec<Run>, String> {
        let db = self.persistence.connection().map_err(|e| e.to_string())?;
        let mut statement = db
            .prepare(&format!("{RUN_QUERY} ORDER BY 7 DESC, 1"))
            .map_err(|e| e.to_string())?;
        let runs = statement
            .query_map([], run_of)
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(runs
            .into_iter()
            .filter(|run| self.readable(&run.project_id))
            .collect())
    }

    fn run(&self, id: &str) -> Result<Option<Run>, String> {
        let db = self.persistence.connection().map_err(|e| e.to_string())?;
        let run = db
            .query_row(
                &format!("SELECT * FROM ({RUN_QUERY}) WHERE 1=1 AND id = ?1"),
                [id],
                run_of,
            )
            .optional()
            .map_err(|e| e.to_string())?;
        match run {
            Some(run) if !self.readable(&run.project_id) => Err(format!(
                "That execution is in {}, which the Companion does not read.",
                self.project_name(&run.project_id)
            )),
            run => Ok(run),
        }
    }

    /// The agents a run had, by the name they have now and the one they had then (`N138`).
    fn agent_names(&self, run: &Run) -> Result<Vec<String>, String> {
        let Some(definition) = &run.definition else {
            return Ok(Vec::new());
        };
        let definition: Value = serde_json::from_str(definition).unwrap_or_default();
        let current = self.current_names(&run.project_id)?;
        Ok(definition["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|block| block["id"].as_str())
            .map(|id| {
                let then = display_name(&definition, id);
                match current.get(id) {
                    Some(now) if now != then => format!("{now} (before: {then})"),
                    _ => then.to_owned(),
                }
            })
            .collect())
    }

    fn current_names(&self, project: &str) -> Result<HashMap<String, String>, String> {
        let db = self.persistence.connection().map_err(|e| e.to_string())?;
        db.prepare("SELECT agent_id, current_label FROM agent_identities WHERE project_id = ?1")
            .map_err(|e| e.to_string())?
            .query_map([project], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<HashMap<String, String>>>()
            .map_err(|e| e.to_string())
    }

    /// Every label an agent ever had, by its fixed id, in one project.
    fn labels(&self, project: &str) -> Result<HashMap<String, HashSet<String>>, String> {
        let mut labels: HashMap<String, HashSet<String>> = HashMap::new();
        for (agent, label) in self.current_names(project)? {
            labels
                .entry(agent)
                .or_default()
                .insert(label.to_lowercase());
        }
        let db = self.persistence.connection().map_err(|e| e.to_string())?;
        let mut statement = db
            .prepare(
                "SELECT h.agent_id, h.previous_label FROM agent_label_history h
                 JOIN agent_identities i ON i.agent_id = h.agent_id WHERE i.project_id = ?1",
            )
            .map_err(|e| e.to_string())?;
        for row in statement
            .query_map([project], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?
        {
            let (agent, label) = row.map_err(|e| e.to_string())?;
            labels
                .entry(agent)
                .or_default()
                .insert(label.to_lowercase());
        }
        Ok(labels)
    }

    fn had_agent(&self, run: &Run, wanted: &str) -> Result<bool, String> {
        let Some(definition) = &run.definition else {
            return Ok(false);
        };
        let definition: Value = serde_json::from_str(definition).unwrap_or_default();
        let labels = self.labels(&run.project_id)?;
        let wanted = wanted.to_lowercase();
        Ok(definition["agents"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|block| block["id"].as_str())
            .any(|id| {
                id.eq_ignore_ascii_case(&wanted)
                    || display_name(&definition, id).eq_ignore_ascii_case(&wanted)
                    || labels.get(id).is_some_and(|names| names.contains(&wanted))
            }))
    }

    fn summary_line(&self, run: &Run) -> Result<String, String> {
        let summary = self
            .persistence
            .summarize_execution_deterministic(&run.id)
            .map_err(|e| e.to_string())?;
        Ok(summary.summary_line)
    }

    fn list_runs(&mut self, args: ListArgs) -> Result<Value, String> {
        let project = args
            .project
            .as_deref()
            .map(|named| self.project(named))
            .transpose()?;
        let limit = args.limit.unwrap_or(10).clamp(1, MAX_LIST);
        let pipeline = args.pipeline.map(|text| text.to_lowercase());
        let state = args.state.map(|text| text.to_lowercase());
        let mut found = Vec::new();
        let mut total = 0usize;
        for run in self.runs()? {
            if project.as_ref().is_some_and(|id| *id != run.project_id)
                || pipeline.as_ref().is_some_and(|wanted| {
                    !run.pipeline.to_lowercase().contains(wanted)
                        && run.pipeline_id.as_deref() != Some(wanted.as_str())
                })
                || state.as_ref().is_some_and(|wanted| run.status != *wanted)
                || args
                    .since
                    .as_ref()
                    .is_some_and(|since| run.created_at < *since)
                || args
                    .until
                    .as_ref()
                    .is_some_and(|until| run.created_at > *until)
            {
                continue;
            }
            if let Some(agent) = &args.agent
                && !self.had_agent(&run, agent)?
            {
                continue;
            }
            total += 1;
            if found.len() == limit {
                continue;
            }
            let summary = self.summary_line(&run)?;
            let agents = self.agent_names(&run)?;
            let link = self.evidence_for(&run, EvidenceKind::Pulsation, None);
            found.push(json!({
                "runId": run.id,
                "project": self.project_name(&run.project_id),
                "title": run.title(),
                "branch": run.branch,
                "state": run.status,
                "startedAt": run.created_at,
                "finishedAt": run.finished_at,
                "agents": agents,
                "summary": summary,
                "link": link,
            }));
        }
        let excluded = self
            .projects
            .iter()
            .filter(|project| project.excluded)
            .map(|project| project.name.clone())
            .collect::<Vec<_>>();
        Ok(json!({
            "runs": found,
            "total": total,
            "truncated": total > limit,
            "excludedProjects": excluded,
        }))
    }

    fn inspect_run(&mut self, args: &RunArgs) -> Result<Value, String> {
        let Some(run) = self.run(&args.run_id)? else {
            return Ok(not_recorded("No execution has that id."));
        };
        let definition: Value = run
            .definition
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        let current = self.current_names(&run.project_id)?;
        let db = self.persistence.connection().map_err(|e| e.to_string())?;
        let mut steps = Vec::new();
        if !run.pulsation {
            let mut statement = db
                .prepare(
                    "SELECT agent_id, run_index, status, error, started_at, finished_at
                     FROM pipeline_node_runs WHERE execution_id = ?1
                     ORDER BY COALESCE(started_at, created_at), rowid",
                )
                .map_err(|e| e.to_string())?;
            let rows = statement
                .query_map([&run.id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, u32>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for (index, row) in rows.enumerate() {
                let (agent, round, status, error, started, finished) =
                    row.map_err(|e| e.to_string())?;
                let then = display_name(&definition, &agent).to_owned();
                let name = match current.get(&agent) {
                    Some(now) if *now != then => format!("{now} (before: {then})"),
                    _ => then,
                };
                steps.push(json!({
                    "step": index + 1,
                    "agent": name,
                    "model": model_of(&definition, &agent),
                    "round": round,
                    "state": status,
                    "error": error,
                    "startedAt": started,
                    "finishedAt": finished,
                }));
            }
        }
        let checkpoints = db
            .prepare(
                "SELECT agent_id, kind, state, rounds FROM pipeline_checkpoints
                 WHERE execution_id = ?1 ORDER BY rowid",
            )
            .map_err(|e| e.to_string())?
            .query_map([&run.id], |row| {
                Ok(json!({
                    "agent": row.get::<_, String>(0)?,
                    "kind": row.get::<_, String>(1)?,
                    "state": row.get::<_, String>(2)?,
                    "rounds": row.get::<_, i64>(3)?,
                }))
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        drop(db);
        if let Some(step) = args.step
            && step > steps.len()
        {
            return Ok(not_recorded(&format!(
                "{} has {} recorded step(s); step {step} is not in the history.",
                run.title(),
                steps.len()
            )));
        }
        let events = self
            .persistence
            .list_timeline_events_for_execution(&run.id)
            .map_err(|e| e.to_string())?;
        let skip = events.len().saturating_sub(MAX_EVENTS);
        let timeline = events
            .iter()
            .skip(skip)
            .map(|event| {
                json!({
                    "at": event.occurred_at,
                    "agent": event.display_agent_label,
                    "kind": event.kind.as_str(),
                    "summary": event.summary,
                })
            })
            .collect::<Vec<_>>();
        if let Some(step) = args.step {
            steps.retain(|entry| entry["step"].as_u64() == Some(step as u64));
        }
        let summary = self.summary_line(&run)?;
        let last = events.last().map(|event| event.occurred_at.clone());
        let logs = self.evidence_for(&run, EvidenceKind::Logs, last.as_deref());
        let pulsation = self.evidence_for(&run, EvidenceKind::Pulsation, None);
        Ok(json!({
            "runId": run.id,
            "project": self.project_name(&run.project_id),
            "title": run.title(),
            "branch": run.branch,
            "state": run.status,
            "startedAt": run.created_at,
            "finishedAt": run.finished_at,
            "summary": summary,
            "steps": steps,
            "checkpoints": checkpoints,
            "earlierEventsOmitted": skip,
            "timeline": timeline,
            "links": [logs, pulsation],
        }))
    }

    fn step_output(
        &self,
        run: &Run,
        step: Option<usize>,
    ) -> Result<Option<(usize, String)>, String> {
        let db = self.persistence.connection().map_err(|e| e.to_string())?;
        let outputs = if run.pulsation {
            db.prepare(
                "SELECT raw_output FROM agent_run_outputs WHERE pulsation_id = ?1 ORDER BY created_at",
            )
            .map_err(|e| e.to_string())?
            .query_map([&run.id], |row| row.get::<_, Option<String>>(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
        } else {
            db.prepare(
                "SELECT output_text FROM pipeline_node_runs WHERE execution_id = ?1
                 ORDER BY COALESCE(started_at, created_at), rowid",
            )
            .map_err(|e| e.to_string())?
            .query_map([&run.id], |row| row.get::<_, Option<String>>(0))
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
        }
        .map_err(|e| e.to_string())?;
        Ok(match step {
            Some(step) => outputs
                .get(step - 1)
                .and_then(|text| text.clone())
                .map(|text| (step, text)),
            None => outputs
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, text)| text.clone().map(|text| (index + 1, text))),
        })
    }

    fn read_output(&mut self, args: &RunArgs) -> Result<Value, String> {
        let Some(run) = self.run(&args.run_id)? else {
            return Ok(not_recorded("No execution has that id."));
        };
        let Some((step, text)) = self.step_output(&run, args.step)? else {
            return Ok(not_recorded("No output is recorded for that step."));
        };
        let Some(text) = without_secrets(&text) else {
            return Ok(withheld(
                "The output is too large to be checked for secrets, so it is not shown.",
            ));
        };
        let page = args.page.unwrap_or(1).max(1);
        let (body, pages) = page_of(&text, page);
        if page > pages {
            return Ok(not_recorded(&format!("The output has {pages} page(s).")));
        }
        let link = self.evidence_for(&run, EvidenceKind::Logs, None);
        Ok(json!({
            "runId": run.id,
            "step": step,
            "page": page,
            "pages": pages,
            "output": body,
            "link": link,
        }))
    }

    fn read_changes(&mut self, args: &RunArgs) -> Result<Value, String> {
        let Some(run) = self.run(&args.run_id)? else {
            return Ok(not_recorded("No execution has that id."));
        };
        let files = self
            .persistence
            .execution_changes(&run.project_id, &run.id)
            .map_err(|e| e.to_string())?;
        if files.is_empty() {
            return Ok(not_recorded(
                "No file change is recorded for this execution.",
            ));
        }
        let Some(path) = args.path.as_deref() else {
            let listed = files
                .iter()
                .map(|file| {
                    let (added, removed) = counts(file.before.as_deref(), file.after.as_deref());
                    json!({ "path": file.path, "added": added, "removed": removed })
                })
                .collect::<Vec<_>>();
            let link = self.evidence_for(&run, EvidenceKind::Pulsation, None);
            return Ok(json!({ "runId": run.id, "files": listed, "link": link }));
        };
        let Some(file) = files.iter().find(|file| file.path == path) else {
            return Ok(not_recorded("That execution did not change that file."));
        };
        if holds_secrets(&file.path) {
            return Ok(withheld(
                "By its name this file holds secrets, so its content is not read.",
            ));
        }
        let before = file.before.as_deref().unwrap_or_default();
        let after = file.after.as_deref().unwrap_or_default();
        let (Some(safe_before), Some(safe_after)) =
            (without_secrets(before), without_secrets(after))
        else {
            return Ok(withheld(
                "The file is too large to be checked for secrets, so it is not shown.",
            ));
        };
        if before != after && safe_before == safe_after {
            return Ok(withheld(
                "Only values that look like secrets changed, and they are not shown.",
            ));
        }
        let diff = unified(&safe_before, &safe_after, MAX_DIFF_CHARS);
        let (text, truncated) = match diff {
            LineDiff::Identical => return Ok(not_recorded("The file is unchanged.")),
            LineDiff::TooLarge => {
                return Ok(not_recorded("The change is too large for a line diff."));
            }
            LineDiff::Unified { text, truncated } => (text, truncated),
        };
        let lines = text.lines().map(str::to_owned).collect::<Vec<_>>();
        let page = args.page.unwrap_or(1).max(1);
        let pages = lines.len().div_ceil(PAGE_LINES).max(1);
        let body = lines
            .iter()
            .skip((page - 1) * PAGE_LINES)
            .take(PAGE_LINES)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        self.evidence.push(Evidence {
            kind: EvidenceKind::File,
            project_id: run.project_id.clone(),
            subject_id: file.path.clone(),
            label: format!(
                "Workspace · {} · {}",
                self.project_name(&run.project_id),
                file.path
            ),
            at: None,
        });
        Ok(json!({
            "runId": run.id,
            "path": file.path,
            "page": page,
            "pages": pages,
            "diff": body,
            "truncated": truncated,
        }))
    }

    fn read_agent(&mut self, args: AgentArgs) -> Result<Value, String> {
        let only = args
            .project
            .as_deref()
            .map(|named| self.project(named))
            .transpose()?;
        let wanted = args.agent.to_lowercase();
        let db = self.persistence.connection().map_err(|e| e.to_string())?;
        let definitions = db
            .prepare(
                "SELECT project_id, pipeline_id, definition_json FROM pipeline_definitions
                 WHERE definition_json IS NOT NULL ORDER BY project_id, pipeline_id",
            )
            .map_err(|e| e.to_string())?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        drop(db);
        let mut found = Vec::new();
        for (project, pipeline, text) in definitions {
            if !self.readable(&project) || only.as_ref().is_some_and(|id| *id != project) {
                continue;
            }
            let definition: Value = serde_json::from_str(&text).unwrap_or_default();
            let labels = self.labels(&project)?;
            let current = self.current_names(&project)?;
            for block in definition["agents"].as_array().into_iter().flatten() {
                let Some(id) = block["id"].as_str() else {
                    continue;
                };
                let matches = id.eq_ignore_ascii_case(&wanted)
                    || display_name(&definition, id).eq_ignore_ascii_case(&wanted)
                    || labels.get(id).is_some_and(|names| names.contains(&wanted));
                if !matches {
                    continue;
                }
                let fallback = self
                    .persistence
                    .agent_fallback_config(&project, &pipeline, id)
                    .map_err(|e| e.to_string())?;
                let overrides = self.permission_overrides(&project, id)?;
                let former = labels
                    .get(id)
                    .map(|names| {
                        let now = current.get(id).map(|name| name.to_lowercase());
                        let mut former = names
                            .iter()
                            .filter(|name| Some(*name) != now.as_ref())
                            .cloned()
                            .collect::<Vec<_>>();
                        former.sort();
                        former
                    })
                    .unwrap_or_default();
                found.push(json!({
                    "project": self.project_name(&project),
                    "pipeline": definition["name"].as_str().unwrap_or(&pipeline),
                    "agent": current.get(id).map_or_else(
                        || display_name(&definition, id).to_owned(),
                        Clone::clone,
                    ),
                    "formerNames": former,
                    "backend": block["agent"]["backend"],
                    "model": block["agent"]["model"],
                    "effort": block["agent"]["effort"],
                    "permissions": block["permissions"],
                    "localPermissions": overrides,
                    "limits": block["limits"],
                    "fallback": {
                        "enabled": fallback.enabled,
                        "reserves": fallback.reserves,
                    },
                }));
                self.evidence.push(Evidence {
                    kind: EvidenceKind::Pipeline,
                    project_id: project.clone(),
                    subject_id: pipeline.clone(),
                    label: format!(
                        "Pipelines · {} · {}",
                        self.project_name(&project),
                        definition["name"].as_str().unwrap_or(&pipeline)
                    ),
                    at: None,
                });
            }
        }
        if found.is_empty() {
            return Ok(not_recorded(
                "No pipeline the app knows has an agent by that name.",
            ));
        }
        Ok(json!({ "agents": found }))
    }

    fn permission_overrides(&self, project: &str, agent: &str) -> Result<Vec<String>, String> {
        let db = self.persistence.connection().map_err(|e| e.to_string())?;
        db.prepare(
            "SELECT action_kind || ': ' || action_value FROM agent_permission_overrides
             WHERE project_id = ?1 AND agent_id = ?2 ORDER BY 1",
        )
        .map_err(|e| e.to_string())?
        .query_map(params![project, agent], |row| row.get(0))
        .map_err(|e| e.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| e.to_string())
    }

    fn read_state(&mut self) -> Result<Value, String> {
        let provider = self.persistence.quota_usage_provider();
        let mut meter = Vec::new();
        for backend in [CliBackend::Claude, CliBackend::Codex, CliBackend::Gemini] {
            let accounts = self
                .persistence
                .list_cli_accounts(Some(backend))
                .map_err(|e| e.to_string())?;
            for account in accounts {
                let id = if account.is_primary {
                    PRIMARY_ACCOUNT_ID.to_owned()
                } else {
                    account.id.clone()
                };
                let reading = provider
                    .as_ref()
                    .map(|provider| provider.reading(backend, &id));
                meter.push(match reading {
                    Some(AccountQuotaReading::Known {
                        used_percent,
                        window,
                        resets_at,
                    }) => json!({
                        "cli": backend.label(),
                        "account": account.label,
                        "usedPercent": used_percent.round(),
                        "window": window,
                        "resetsAt": resets_at.map(|at| at.to_rfc3339()),
                    }),
                    _ => json!({
                        "cli": backend.label(),
                        "account": account.label,
                        "usedPercent": "not recorded",
                    }),
                });
            }
        }
        let db = self.persistence.connection().map_err(|e| e.to_string())?;
        let queued = db
            .prepare(
                "SELECT e.project_id, e.status, e.definition_json, e.pipeline_id, e.rowid
                 FROM pipeline_executions e WHERE e.status IN ('queued', 'paused')
                 ORDER BY e.rowid",
            )
            .map_err(|e| e.to_string())?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, u64>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        let waits = db
            .prepare(
                "SELECT project_id, backend, waiting_quota_until FROM quota_wait_states
                 WHERE status IN ('waiting', 'needs_developer')",
            )
            .map_err(|e| e.to_string())?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        let held = db
            .prepare("SELECT project, execution, count(*) FROM write_owners GROUP BY 1, 2")
            .map_err(|e| e.to_string())?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        drop(db);
        let queued = queued
            .into_iter()
            .filter(|(project, ..)| self.readable(project))
            .map(|(project, status, definition, pipeline, number)| {
                json!({
                    "project": self.project_name(&project),
                    "run": format!("{} #{number}", definition_name(&definition, &pipeline)),
                    "state": status,
                })
            })
            .collect::<Vec<_>>();
        let waits = waits
            .into_iter()
            .filter(|(project, ..)| self.readable(project))
            .map(|(project, backend, until)| {
                json!({ "project": self.project_name(&project), "cli": backend, "until": until })
            })
            .collect::<Vec<_>>();
        let held = held
            .into_iter()
            .filter(|(project, ..)| self.readable(project))
            .map(|(project, execution, files)| {
                json!({ "project": self.project_name(&project), "runId": execution, "files": files })
            })
            .collect::<Vec<_>>();
        let limits = self.persistence.host().limits();
        let disk = self
            .persistence
            .host()
            .disk_alerts()
            .into_iter()
            .map(|alert| format!("{alert:?}"))
            .collect::<Vec<_>>();
        let waiting = self
            .persistence
            .needs_you(&HashMap::new())
            .map_err(|e| e.to_string())?
            .items
            .into_iter()
            .filter(|item| self.readable(&item.project_id))
            .map(|item| {
                json!({
                    "project": item.project_name,
                    "agent": item.agent,
                    "run": item.run.map(|run| format!("{} #{}", run.name, run.number)),
                    "since": item.since,
                    "heldFiles": item.held.files,
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "quotaMeter": meter,
            "waitingForQuota": waits,
            "queued": queued,
            "heldFiles": held,
            "diskAlerts": disk,
            "limits": {
                "maxConcurrentClis": limits.max_concurrent_clis,
                "quotaLimitPercent": limits.quota_limit_percent,
            },
            "waitsForTheDeveloper": waiting,
        }))
    }
}

fn not_recorded(detail: &str) -> Value {
    json!({ "status": "not_recorded", "note": detail })
}

/// Lines added and removed, when the change is small enough to count.
fn counts(before: Option<&str>, after: Option<&str>) -> (Value, Value) {
    match line_counts(before.unwrap_or_default(), after.unwrap_or_default()) {
        Some((added, removed)) => (json!(added), json!(removed)),
        None => (json!("too large to count"), json!("too large to count")),
    }
}

/// Runs one read-only tool. Nothing here writes to the database or the repository.
pub fn run_reach_tool(
    persistence: &PersistenceService,
    name: &str,
    arguments: Value,
) -> Result<ReachAnswer, String> {
    let mut reader = Reader {
        persistence,
        projects: persistence.reach_projects().map_err(|e| e.to_string())?,
        evidence: Vec::new(),
    };
    let parse = |error: serde_json::Error| format!("Invalid arguments: {error}");
    let value = match name {
        LIST_RUNS => reader.list_runs(serde_json::from_value(arguments).map_err(parse)?)?,
        INSPECT_RUN => reader.inspect_run(&serde_json::from_value(arguments).map_err(parse)?)?,
        READ_RUN_OUTPUT => {
            reader.read_output(&serde_json::from_value(arguments).map_err(parse)?)?
        }
        READ_RUN_CHANGES => {
            reader.read_changes(&serde_json::from_value(arguments).map_err(parse)?)?
        }
        READ_AGENT_SETUP => reader.read_agent(serde_json::from_value(arguments).map_err(parse)?)?,
        READ_APP_STATE => reader.read_state()?,
        _ => return Err("Tool is not in the Companion read-only allowlist.".into()),
    };
    Ok(ReachAnswer {
        content: value.to_string(),
        evidence: reader.evidence,
    })
}

#[cfg(test)]
#[path = "tools_tests.rs"]
mod tests;
