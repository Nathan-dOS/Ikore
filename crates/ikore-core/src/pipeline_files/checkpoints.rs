//! Durable human checkpoints of repository pipelines (`N11`, `N35`, `N47`, `N48`, `N117`,
//! `N121`, `N116`, `N218`, `F28 3C`). A module of `persistence_service`, beside the graph engine.
//!
//! A checkpoint is written in the same transaction that records the agent's delivery, before any
//! screen can show it, and survives a crash. Three kinds share one model: the review of an
//! agent's result (a checkpoint drawn on the block), a question the agent asked the developer,
//! and the pause after the return loop's automatic rounds. An answer is recorded only while the
//! checkpoint is still pending, so the first answer wins, and a repeated command id returns its
//! first outcome. While a checkpoint waits, the execution holds its files and nothing after the
//! agent runs.

use std::collections::BTreeMap;

use ikore_contracts::component_tree::{
    COMPONENT_TREE_SCHEMA_VERSION, ComponentTreeV1, ComponentV1, FileChange, FileEntry,
    QuestionOption, Tone, TreeProvenance,
};
use ikore_contracts::loop_contract::LoopExhaustedAction;
use ikore_contracts::pipeline_file::{AgentBlockV1, LinkKind, PipelineFileV1};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::pipeline_engine::{json, latest_nodes, now_text};
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::pipeline_files::execution::ExecutionStatus;

/// Id, execution, project, agent, creation time and the two reminder marks of a checkpoint.
type ReminderRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
);

/// Long-wait reminders, in minutes after the checkpoint appeared; never more (`N116`).
pub const REMINDER_MINUTES: [i64; 2] = [30, 240];

/// The marker an agent allowed to ask the developer puts on its own line (`N47`).
pub(crate) const ASK_MARKER: &str = "ASK ";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointKind {
    AgentReview,
    Question,
    LoopExhausted,
}

impl CheckpointKind {
    const fn as_db(self) -> &'static str {
        match self {
            Self::AgentReview => "agent_review",
            Self::Question => "question",
            Self::LoopExhausted => "loop_exhausted",
        }
    }

    fn parse(text: &str) -> Self {
        match text {
            "question" => Self::Question,
            "loop_exhausted" => Self::LoopExhausted,
            _ => Self::AgentReview,
        }
    }
}

/// A question an agent asks (`N47`): its suggestions become buttons, the recommended one first,
/// plus a free answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointQuestion {
    pub prompt: String,
    #[serde(default)]
    pub options: Vec<QuestionChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionChoice {
    pub label: String,
    #[serde(default)]
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineCheckpointView {
    pub id: String,
    pub execution_id: String,
    pub project_id: String,
    pub agent_id: String,
    pub kind: CheckpointKind,
    pub state: String,
    /// The return rounds the agent needed before this checkpoint (`N218`).
    pub rounds: u32,
    pub question: Option<CheckpointQuestion>,
    /// The host's own presentation: built at once, never waits for a model (`N228`).
    pub host_tree: ComponentTreeV1,
    /// The Visualizer's presentation, marked agent-written, when it arrived in time.
    pub agent_tree: Option<ComponentTreeV1>,
    pub visualizer_state: String,
    /// A silent pipeline's checkpoint never appears under "needs you" (`N227`).
    pub silent: bool,
    /// Files the execution holds while it waits (`N35`).
    pub files_held: Vec<String>,
    pub created_at: String,
}

/// The developer's answer to a checkpoint (`N48`, `N47`, `N218`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "decision")]
pub enum CheckpointDecision {
    Approve,
    /// The agent works again with the unsent line notes and this general note (`N121`).
    RequestAdjustment {
        note: String,
    },
    /// The developer's result replaces the agent's and goes on, attributed to the developer.
    EditAndApprove {
        output: String,
    },
    Stop,
    /// The answer to an agent's question, which reaches the agent as input (`N47`).
    Answer {
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum CheckpointOutcome {
    Applied,
    Duplicate { first_outcome: String },
    Refused { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointNoteView {
    pub id: String,
    pub agent_version: String,
    pub path: String,
    pub line_start: u32,
    pub line_end: u32,
    pub excerpt: String,
    pub comment: String,
    pub sent: bool,
    pub batch_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineNotification {
    pub id: i64,
    pub execution_id: Option<String>,
    pub checkpoint_id: Option<String>,
    pub kind: String,
    pub silent: bool,
    pub text: String,
    pub created_at: String,
}

/// Splits an answer into the answer proper and a question the agent asks (`N47`): one line
/// `ASK {"prompt": ..., "options": [{"label": ..., "recommended": true}]}`.
pub(crate) fn split_question(raw: &str) -> Option<CheckpointQuestion> {
    split_questions(raw).into_iter().next()
}

/// Parses every `ASK` line in `raw` without truncating to `MAX_QUESTIONS_AT_ONCE`, sorting
/// options with `recommended: true` first (`I63`).
pub(crate) fn parse_all_questions(raw: &str) -> Vec<CheckpointQuestion> {
    raw.lines()
        .filter_map(|line| {
            let text = line.trim_start().strip_prefix(ASK_MARKER)?;
            let mut question: CheckpointQuestion = serde_json::from_str(text.trim()).ok()?;
            if question.prompt.trim().is_empty() {
                return None;
            }
            question.options.sort_by_key(|option| !option.recommended);
            Some(question)
        })
        .collect()
}

/// Questions an agent asks at once, at most three, each on its own `ASK` line (`N47`, `R70`).
/// Options with `recommended: true` are always placed first (`I63`).
/// The developer sees one at a time; the agent runs again only when all have an answer.
pub(crate) fn split_questions(raw: &str) -> Vec<CheckpointQuestion> {
    parse_all_questions(raw)
        .into_iter()
        .take(MAX_QUESTIONS_AT_ONCE)
        .collect()
}

/// Questions an agent may ask at once (`R70`).
pub const MAX_QUESTIONS_AT_ONCE: usize = 3;

/// The text the developer's skip reaches the agent as.
pub const SKIPPED_ANSWER: &str =
    "Skipped by the developer: use your recommended option or an assumption.";

/// The questions of a batch beyond the first, the answers so far and the question shown now.
pub(crate) fn record_question_batch_in(
    db: &Connection,
    checkpoint_id: &str,
    questions: &[CheckpointQuestion],
    now: &str,
) -> Result<(), Error> {
    if questions.len() < 2 {
        return Ok(());
    }
    db.execute(
        "INSERT OR IGNORE INTO pipeline_question_batches(checkpoint_id, questions_json, updated_at)
         VALUES(?1, ?2, ?3)",
        params![checkpoint_id, json(&questions)?, now],
    )?;
    Ok(())
}

/// Questions of one batch, the answers so far and the position shown.
type QuestionBatch = (Vec<CheckpointQuestion>, Vec<String>, usize);

/// The batch of a checkpoint: its questions, the answers so far and the position shown.
fn question_batch(db: &Connection, checkpoint_id: &str) -> Result<Option<QuestionBatch>, Error> {
    let row: Option<(String, String, usize)> = db
        .query_row(
            "SELECT questions_json, answers_json, position FROM pipeline_question_batches
              WHERE checkpoint_id=?1",
            [checkpoint_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    row.map(|(questions, answers, position)| {
        Ok((
            serde_json::from_str(&questions).map_err(|error| Error::Runtime(error.to_string()))?,
            serde_json::from_str(&answers).map_err(|error| Error::Runtime(error.to_string()))?,
            position,
        ))
    })
    .transpose()
}

/// Every question of a batch with its answer, as the agent reads them.
fn batch_text(questions: &[CheckpointQuestion], answers: &[String]) -> String {
    questions
        .iter()
        .zip(answers)
        .enumerate()
        .map(|(index, (question, answer))| {
            format!(
                "Question {}: {}\nThe developer answered: {answer}",
                index + 1,
                question.prompt
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn execution_file(db: &Connection, execution_id: &str) -> Result<PipelineFileV1, Error> {
    let text: String = db.query_row(
        "SELECT definition_json FROM pipeline_executions WHERE id=?1",
        [execution_id],
        |row| row.get(0),
    )?;
    serde_json::from_str(&text).map_err(|error| Error::Runtime(error.to_string()))
}

/// Files an execution holds while it waits (`N35`).
pub(crate) fn files_held(
    db: &Connection,
    project_id: &str,
    execution_id: &str,
) -> Result<Vec<String>, Error> {
    Ok(db
        .prepare(
            "SELECT path FROM write_owners WHERE project=?1 AND execution=?2 ORDER BY path_key",
        )?
        .query_map(params![project_id, execution_id], |row| row.get(0))?
        .collect::<Result<_, _>>()?)
}

/// Files the agent wrote in this execution, for the host's presentation.
fn files_written(
    db: &Connection,
    project_id: &str,
    execution_id: &str,
    agent_id: &str,
) -> Result<Vec<FileEntry>, Error> {
    let rows: Vec<(String, Option<String>, Option<String>)> = db
        .prepare(
            "SELECT path, before_hash, after_hash FROM write_history
              WHERE project=?1 AND execution=?2 AND agent_id=?3 AND state='applied'
              ORDER BY seq",
        )?
        .query_map(params![project_id, execution_id, agent_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut files: BTreeMap<String, FileChange> = BTreeMap::new();
    for (path, before, after) in rows {
        let change = match (before.is_some(), after.is_some()) {
            (false, true) => FileChange::Added,
            (true, false) => FileChange::Deleted,
            _ => FileChange::Modified,
        };
        files
            .entry(path.replace('\\', "/"))
            .and_modify(|first| {
                if *first == FileChange::Added && change == FileChange::Deleted {
                    *first = FileChange::Deleted;
                }
            })
            .or_insert(change);
    }
    Ok(files
        .into_iter()
        .map(|(path, change)| FileEntry {
            path,
            change: Some(change),
            note: None,
        })
        .collect())
}

/// The host's presentation of a checkpoint (`N228`): deterministic, built at once, 0 tokens.
pub(crate) fn host_tree(
    kind: CheckpointKind,
    label: &str,
    rounds: u32,
    files: Vec<FileEntry>,
    output: Option<&str>,
    question: Option<&CheckpointQuestion>,
    reason: Option<&str>,
) -> ComponentTreeV1 {
    let mut children = vec![ComponentV1::Metric {
        label: "Return rounds".into(),
        value: rounds.to_string(),
        unit: None,
    }];
    if !files.is_empty() {
        children.push(ComponentV1::FileList {
            files: files
                .into_iter()
                .take(ikore_contracts::validation::MAX_LIST_ITEMS)
                .collect(),
        });
    }
    if let Some(reason) = reason.filter(|text| !text.trim().is_empty()) {
        children.push(ComponentV1::Callout {
            tone: Tone::Warning,
            text: clip(reason),
        });
    }
    if let Some(output) = output.filter(|text| !text.trim().is_empty()) {
        children.push(ComponentV1::Callout {
            tone: Tone::Info,
            text: clip(output),
        });
    }
    if let Some(question) = question {
        // The recommended suggestion first (`N47`).
        let mut options: Vec<&QuestionChoice> = question.options.iter().collect();
        options.sort_by_key(|choice| !choice.recommended);
        children.push(ComponentV1::QuestionCard {
            question_id: "q1".into(),
            prompt: clip(&question.prompt),
            options: options
                .into_iter()
                .take(ikore_contracts::validation::MAX_LIST_ITEMS)
                .enumerate()
                .map(|(index, choice)| QuestionOption {
                    id: format!("o{}", index + 1),
                    label: clip(&choice.label),
                })
                .collect(),
            allow_free_text: true,
        });
    }
    let (title, tone) = match kind {
        CheckpointKind::AgentReview => (format!("Review `{label}`"), Tone::Info),
        CheckpointKind::Question => (format!("`{label}` asks you"), Tone::Info),
        CheckpointKind::LoopExhausted => (format!("`{label}` needs your decision"), Tone::Warning),
    };
    let mut tree = ComponentTreeV1 {
        schema_version: COMPONENT_TREE_SCHEMA_VERSION,
        provenance: TreeProvenance::Host,
        root: vec![ComponentV1::CheckpointCard {
            title: clip(&title),
            summary: None,
            tone,
            children,
        }],
    };
    // The card is only a projection. Keep the question/answers, output and history intact.
    // Never offer a partial set of choices as though it were complete.
    let incomplete = question.is_some_and(|q| {
        q.options.len() > ikore_contracts::validation::MAX_LIST_ITEMS
            || q.options
                .iter()
                .any(|o| o.label.trim().is_empty() || clip(&o.label) != o.label)
    });
    if incomplete
        || !tree.within_byte_budget()
        || !tree
            .validate(ikore_contracts::component_tree::TreeProfile::CheckpointReview)
            .is_empty()
    {
        tree.root = vec![ComponentV1::CheckpointCard {
            title: "Checkpoint details".into(),
            tone,
            summary: Some(
                "This preview exceeded its limits or has invalid choices. Review the full details before answering."
                    .into(),
            ),
            children: vec![ComponentV1::Metric {
                label: "Return rounds".into(),
                value: rounds.to_string(),
                unit: None,
            }],
        }];
    }
    tree
}

/// Keeps a text within the tree's text ceiling, on a character boundary.
fn clip(text: &str) -> String {
    let limit = ikore_contracts::validation::MAX_TEXT_BYTES;
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit.saturating_sub(3);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}

pub(crate) fn notify_in(
    db: &Connection,
    project_id: &str,
    execution_id: Option<&str>,
    checkpoint_id: Option<&str>,
    kind: &str,
    silent: bool,
    text: &str,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "INSERT INTO pipeline_notifications(project_id, execution_id, checkpoint_id, kind, silent,
             text, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            project_id,
            execution_id,
            checkpoint_id,
            kind,
            silent,
            text,
            now
        ],
    )?;
    Ok(())
}

/// Records the completion of an execution, as the app's "pipeline finished" sound (`N116`).
pub(crate) fn notify_completed_in(
    db: &Connection,
    execution_id: &str,
    now: &str,
) -> Result<(), Error> {
    let (project_id, name, silent): (String, String, bool) = {
        let project: String = db.query_row(
            "SELECT project_id FROM pipeline_executions WHERE id=?1",
            [execution_id],
            |row| row.get(0),
        )?;
        let file = execution_file(db, execution_id)?;
        (project, file.name, file.silent)
    };
    notify_in(
        db,
        &project_id,
        Some(execution_id),
        None,
        "execution_completed",
        silent,
        &format!("`{name}` finished."),
        now,
    )
}

/// Writes a checkpoint for an agent's run, before anything can show it. Idempotent per run and
/// kind. Returns its id.
pub(crate) fn create_checkpoint_in(
    db: &Connection,
    execution_id: &str,
    agent: &AgentBlockV1,
    kind: CheckpointKind,
    output: Option<&str>,
    question: Option<&CheckpointQuestion>,
    reason: Option<&str>,
    now: &str,
) -> Result<String, Error> {
    let nodes = latest_nodes(db, execution_id)?;
    let node = nodes
        .get(agent.id.as_str())
        .ok_or_else(|| Error::Runtime(format!("`{}` has no run.", agent.id)))?;
    if let Some(existing) = db
        .query_row(
            "SELECT id FROM pipeline_checkpoints WHERE node_run_id=?1 AND kind=?2",
            params![node.id, kind.as_db()],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    {
        return Ok(existing);
    }
    let project_id: String = db.query_row(
        "SELECT project_id FROM pipeline_executions WHERE id=?1",
        [execution_id],
        |row| row.get(0),
    )?;
    let file = execution_file(db, execution_id)?;
    let rounds: u32 = db
        .query_row(
            "SELECT auto_rounds_used + manual_rounds_used FROM pipeline_node_loops
              WHERE execution_id=?1 AND agent_id=?2",
            params![execution_id, agent.id.as_str()],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let label = agent
        .display_name
        .clone()
        .unwrap_or_else(|| agent.id.as_str().to_owned());
    let tree = host_tree(
        kind,
        &label,
        rounds,
        files_written(db, &project_id, execution_id, agent.id.as_str())?,
        output,
        question,
        reason,
    );
    let visualizer = (kind == CheckpointKind::AgentReview)
        && agent
            .checkpoint
            .as_ref()
            .is_some_and(|checkpoint| checkpoint.visualizer.is_some());
    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO pipeline_checkpoints(id, execution_id, project_id, agent_id, node_run_id,
             agent_version, kind, state, rounds, question_json, host_tree_json, visualizer_state,
             created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, 'pending', ?8, ?9, ?10, ?11, ?12)",
        params![
            id,
            execution_id,
            project_id,
            agent.id.as_str(),
            node.id,
            node.agent_version,
            kind.as_db(),
            rounds,
            question.map(json).transpose()?,
            json(&tree)?,
            if visualizer { "queued" } else { "none" },
            now
        ],
    )?;
    notify_in(
        db,
        &project_id,
        Some(execution_id),
        Some(&id),
        "checkpoint_created",
        file.silent,
        &format!("`{}` · `{label}` is waiting for you.", file.name),
        now,
    )?;
    Ok(id)
}

/// True while the run has a checkpoint waiting: nothing after it runs (`N35`).
pub(crate) fn pending_for_run(db: &Connection, node_run_id: &str) -> Result<bool, Error> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pipeline_checkpoints WHERE node_run_id=?1 AND state='pending')",
        [node_run_id],
        |row| row.get(0),
    )?)
}

/// Marks the loop checkpoint of an agent settled once the developer answered the loop.
pub(crate) fn settle_loop_checkpoint_in(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    decision: &str,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "UPDATE pipeline_checkpoints SET state='settled', decision=?3, resolved_at=?4
          WHERE execution_id=?1 AND agent_id=?2 AND kind='loop_exhausted' AND state='pending'",
        params![execution_id, agent_id, decision, now],
    )?;
    Ok(())
}

/// The checkpoints of an execution stop with it.
pub(crate) fn stop_checkpoints_in(
    db: &Connection,
    execution_id: &str,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "UPDATE pipeline_checkpoints SET state='stopped', resolved_at=?2
          WHERE execution_id=?1 AND state='pending'",
        params![execution_id, now],
    )?;
    Ok(())
}

/// Recent conversation turns carried when the CLI cannot resume a session (ADR-016).
pub const MAX_RECENT_QUESTION_TURNS: usize = 6;

/// Native session id from the immediately preceding question turn when the CLI supports
/// pipeline session resume (`N213`, `F28-Q45`).
pub(crate) fn question_resume_session(
    db: &Connection,
    claim: &super::pipeline_engine::NodeClaim,
    backend: ikore_terminal::CliBackend,
) -> Result<Option<String>, Error> {
    if !claim.agent.permissions.ask_developer
        || !ikore_terminal::resume_capability(backend).can_resume_pipeline_session
        || claim.run_index <= 1
    {
        return Ok(None);
    }
    let session: Option<String> = db
        .query_row(
            "SELECT t.native_session_id FROM pipeline_node_runs n
               JOIN terminal_runs t ON t.id=n.terminal_run_id
              WHERE n.execution_id=?1 AND n.agent_id=?2 AND n.run_index=?3
                AND n.error='Asked the developer.'
                AND EXISTS(SELECT 1 FROM pipeline_checkpoints c
                            WHERE c.node_run_id=n.id AND c.kind='question' AND c.state='answered')",
            params![
                claim.execution_id,
                claim.agent.id.as_str(),
                claim.run_index.saturating_sub(1)
            ],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    Ok(session.filter(|id| !id.trim().is_empty()))
}

/// What the developer told the agent, for its next runs until one of them delivers: the answer
/// to its question (`N47`, keeping up to 6 recent turns per ADR-016 when the CLI does not resume)
/// or the adjustment it asked for (`N121`). A retry, a resume or a return round in between still
/// carries it.
pub(crate) fn guidance_for(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    run_index: u32,
) -> Result<Option<(CheckpointKind, String)>, Error> {
    let row: Option<(String, Option<String>, Option<String>, String)> = db
        .query_row(
            "SELECT c.kind, c.question_json, c.decision_text, c.id FROM pipeline_checkpoints c
               JOIN pipeline_node_runs r ON r.id=c.node_run_id
              WHERE c.execution_id=?1 AND c.agent_id=?2 AND r.run_index < ?3
                AND c.state IN ('answered', 'adjusting')
                AND NOT EXISTS(SELECT 1 FROM pipeline_node_runs d
                                WHERE d.execution_id=c.execution_id AND d.agent_id=c.agent_id
                                  AND d.run_index > r.run_index AND d.run_index < ?3
                                  AND d.status IN ('completed', 'reused'))
              ORDER BY r.run_index DESC, c.created_at DESC LIMIT 1",
            params![execution_id, agent_id, run_index],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((kind_raw, question, text, id)) = row else {
        return Ok(None);
    };
    let kind = CheckpointKind::parse(&kind_raw);
    if kind != CheckpointKind::Question {
        return Ok(Some((kind, text.unwrap_or_default())));
    }
    let last_delivery: u32 = db.query_row(
        "SELECT COALESCE(MAX(d.run_index), 0) FROM pipeline_node_runs d
              WHERE d.execution_id=?1 AND d.agent_id=?2 AND d.run_index < ?3
                AND d.status IN ('completed', 'reused')
                AND COALESCE(d.error, '') <> 'Asked the developer.'",
        params![execution_id, agent_id, run_index],
        |row| row.get(0),
    )?;
    let mut turns: Vec<(String, Option<String>, Option<String>)> = db
        .prepare(
            "SELECT c.id, c.question_json, c.decision_text FROM pipeline_checkpoints c
               JOIN pipeline_node_runs r ON r.id=c.node_run_id
              WHERE c.execution_id=?1 AND c.agent_id=?2
                AND r.run_index > ?3 AND r.run_index < ?4
                AND c.kind='question' AND c.state='answered'
              ORDER BY r.run_index DESC, c.created_at DESC
              LIMIT ?5",
        )?
        .query_map(
            params![
                execution_id,
                agent_id,
                last_delivery,
                run_index,
                MAX_RECENT_QUESTION_TURNS as i64
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?
        .collect::<Result<_, _>>()?;
    if turns.is_empty() {
        turns.push((id, question, text));
    } else {
        turns.reverse();
    }
    let mut formatted = Vec::with_capacity(turns.len());
    for (turn_id, turn_question, turn_text) in turns {
        let entry = if let Some((questions, answers, _)) = question_batch(db, &turn_id)? {
            batch_text(&questions, &answers)
        } else {
            let prompt = turn_question
                .and_then(|raw| serde_json::from_str::<CheckpointQuestion>(&raw).ok())
                .map(|q| q.prompt)
                .unwrap_or_default();
            format!(
                "You asked: {prompt}\nThe developer answered: {}",
                turn_text.unwrap_or_default()
            )
        };
        formatted.push(entry);
    }
    let combined = if formatted.len() == 1 {
        formatted.remove(0)
    } else {
        formatted
            .into_iter()
            .enumerate()
            .map(|(index, entry)| format!("Turn {}:\n{entry}", index + 1))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    Ok(Some((CheckpointKind::Question, combined)))
}

fn view_in(db: &Connection, id: &str) -> Result<Option<PipelineCheckpointView>, Error> {
    type Row = (
        String,
        String,
        String,
        String,
        String,
        u32,
        Option<String>,
        String,
        Option<String>,
        String,
        String,
    );
    let row: Option<Row> = db
        .query_row(
            "SELECT execution_id, project_id, agent_id, kind, state, rounds, question_json,
                    host_tree_json, agent_tree_json, visualizer_state, created_at
               FROM pipeline_checkpoints WHERE id=?1",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                ))
            },
        )
        .optional()?;
    let Some((
        execution_id,
        project_id,
        agent_id,
        kind,
        state,
        rounds,
        question,
        host_tree,
        agent_tree,
        visualizer_state,
        created_at,
    )) = row
    else {
        return Ok(None);
    };
    let files_held = files_held(db, &project_id, &execution_id)?;
    let silent = execution_file(db, &execution_id)?.silent;
    Ok(Some(PipelineCheckpointView {
        silent,
        id: id.to_owned(),
        execution_id,
        project_id,
        agent_id,
        kind: CheckpointKind::parse(&kind),
        state,
        rounds,
        question: question.and_then(|text| serde_json::from_str(&text).ok()),
        host_tree: serde_json::from_str(&host_tree)
            .map_err(|error| Error::Runtime(error.to_string()))?,
        agent_tree: agent_tree.and_then(|text| serde_json::from_str(&text).ok()),
        visualizer_state,
        files_held,
        created_at,
    }))
}

impl PersistenceService {
    /// The checkpoints of a project waiting for the developer, oldest first.
    pub fn pending_pipeline_checkpoints(
        &self,
        project_id: &str,
    ) -> Result<Vec<PipelineCheckpointView>, Error> {
        let db = self.connection()?;
        let ids: Vec<String> = db
            .prepare(
                "SELECT id FROM pipeline_checkpoints WHERE project_id=?1 AND state='pending'
                  ORDER BY created_at, id",
            )?
            .query_map([project_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut views = Vec::new();
        for id in ids {
            if let Some(view) = view_in(&db, &id)? {
                views.push(view);
            }
        }
        Ok(views)
    }

    pub fn pipeline_checkpoint(&self, id: &str) -> Result<Option<PipelineCheckpointView>, Error> {
        view_in(&*self.connection()?, id)
    }

    /// The developer's answer to a checkpoint. Recorded only while the checkpoint is pending (the
    /// first answer wins, `N117`); a repeated command id changes nothing and returns the first
    /// outcome. A loop checkpoint is answered through the loop's own three actions (`N218`).
    pub fn resolve_pipeline_checkpoint(
        &self,
        checkpoint_id: &str,
        decision: CheckpointDecision,
        command_id: &str,
    ) -> Result<CheckpointOutcome, Error> {
        self.resolve_pipeline_checkpoint_inner(checkpoint_id, decision, command_id, None)
    }

    fn resolve_pipeline_checkpoint_inner(
        &self,
        checkpoint_id: &str,
        decision: CheckpointDecision,
        command_id: &str,
        expected_question_position: Option<usize>,
    ) -> Result<CheckpointOutcome, Error> {
        if command_id.trim().is_empty() {
            return Err(Error::Validation("A command id is required.".into()));
        }
        let (execution_id, agent_id, kind, state, _node_run_id): (
            String,
            String,
            String,
            String,
            String,
        ) = self
            .connection()?
            .query_row(
                "SELECT execution_id, agent_id, kind, state, node_run_id
                   FROM pipeline_checkpoints WHERE id=?1",
                [checkpoint_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| Error::NotFound("Checkpoint not found.".into()))?;
        // A repeated command returns its first outcome, wherever it was recorded (`I37`).
        let first: Option<String> = {
            let db = self.connection()?;
            db.query_row(
                "SELECT outcome FROM pipeline_checkpoint_actions WHERE command_id=?1
                 UNION ALL
                 SELECT outcome FROM pipeline_loop_actions WHERE command_id=?1
                 LIMIT 1",
                [command_id],
                |row| row.get(0),
            )
            .optional()?
        };
        if let Some(first_outcome) = first {
            return Ok(CheckpointOutcome::Duplicate { first_outcome });
        }
        if state != "pending" {
            return Ok(CheckpointOutcome::Refused {
                reason: "This checkpoint was already answered.".into(),
            });
        }
        if CheckpointKind::parse(&kind) == CheckpointKind::LoopExhausted {
            let action = match &decision {
                CheckpointDecision::RequestAdjustment { .. } => LoopExhaustedAction::MoreRound,
                CheckpointDecision::EditAndApprove { .. } => LoopExhaustedAction::EditAndApprove,
                CheckpointDecision::Stop => LoopExhaustedAction::Stop,
                CheckpointDecision::Approve | CheckpointDecision::Answer { .. } => {
                    return Ok(CheckpointOutcome::Refused {
                        reason: "Choose one more round, edit and approve, or stop.".into(),
                    });
                }
            };
            let output = match decision {
                CheckpointDecision::EditAndApprove { output } => Some(output),
                _ => None,
            };
            return Ok(
                match self.resolve_loop_exhausted(
                    &execution_id,
                    &agent_id,
                    action,
                    command_id,
                    output,
                )? {
                    super::pipeline_loops::LoopActionOutcome::Applied => CheckpointOutcome::Applied,
                    super::pipeline_loops::LoopActionOutcome::Duplicate { first_outcome } => {
                        CheckpointOutcome::Duplicate { first_outcome }
                    }
                    super::pipeline_loops::LoopActionOutcome::Refused { reason } => {
                        CheckpointOutcome::Refused { reason }
                    }
                },
            );
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        if !matches!(decision, CheckpointDecision::Stop)
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pipeline_checkpoints cp
              JOIN forge_creations c ON c.execution_id=cp.execution_id
              JOIN forge_ruptures r ON r.creation_id=c.id
              JOIN forge_creation_artifacts a ON a.creation_id=c.id AND a.kind='assessment'
                AND a.execution_run=cp.node_run_id AND a.version=r.assessment_version
              WHERE cp.id=?1 AND cp.kind='agent_review' AND cp.state='pending'
                AND NOT EXISTS(SELECT 1 FROM pipeline_checkpoint_actions WHERE command_id=?2))",
                params![checkpoint_id, command_id],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(CheckpointOutcome::Refused {
                reason: "Review the architecture decisions and approve this assessment in Forge."
                    .into(),
            });
        }
        let (outcome, processes) = self.resolve_non_loop_checkpoint_in(
            &tx,
            checkpoint_id,
            decision,
            command_id,
            expected_question_position,
            &now,
        )?;
        tx.commit()?;
        self.cancel_node_processes(&processes);
        if matches!(outcome, CheckpointOutcome::Applied) {
            self.runtime_control.wakeup.notify_waiters();
        }
        Ok(outcome)
    }

    /// Resolves a non-loop checkpoint inside an existing `Immediate` transaction so callers such
    /// as `answer_creation_plan` and `approve_feature_creation` can commit checkpoint resolution
    /// and `forge_creations` state transitions atomically (no TOCTOU or crash split).
    pub(crate) fn resolve_non_loop_checkpoint_in(
        &self,
        tx: &Connection,
        checkpoint_id: &str,
        decision: CheckpointDecision,
        command_id: &str,
        expected_question_position: Option<usize>,
        now: &str,
    ) -> Result<(CheckpointOutcome, Vec<String>), Error> {
        if let Some(first_outcome) = tx
            .query_row(
                "SELECT outcome FROM pipeline_checkpoint_actions WHERE command_id=?1",
                [command_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            return Ok((CheckpointOutcome::Duplicate { first_outcome }, Vec::new()));
        }
        let (execution_id, agent_id, node_run_id, kind, current_state, rounds): (
            String,
            String,
            String,
            String,
            String,
            u32,
        ) = tx
            .query_row(
                "SELECT execution_id, agent_id, node_run_id, kind, state, rounds
                   FROM pipeline_checkpoints WHERE id=?1",
                [checkpoint_id],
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
            .optional()?
            .ok_or_else(|| Error::NotFound("Checkpoint not found.".into()))?;
        if current_state != "pending" {
            return Ok((
                CheckpointOutcome::Refused {
                    reason: "This checkpoint was already answered.".into(),
                },
                Vec::new(),
            ));
        }
        let fits = match (&decision, CheckpointKind::parse(&kind)) {
            (_, CheckpointKind::LoopExhausted) => false,
            (CheckpointDecision::Answer { text }, CheckpointKind::Question) => {
                !text.trim().is_empty()
            }
            (CheckpointDecision::Answer { .. }, _) => false,
            (CheckpointDecision::Stop, _) => true,
            (_, CheckpointKind::Question) => false,
            (CheckpointDecision::EditAndApprove { output }, _) => !output.trim().is_empty(),
            _ => true,
        };
        if !fits {
            return Ok((
                CheckpointOutcome::Refused {
                    reason: "This decision does not fit this checkpoint.".into(),
                },
                Vec::new(),
            ));
        }
        // Check question position atomically inside the transaction (no TOCTOU, `N117`/`I37`).
        let batch = question_batch(tx, checkpoint_id)?;
        if let Some(expected_pos) = expected_question_position {
            let current_pos = batch.as_ref().map_or(0, |(_, _, position)| *position);
            if expected_pos != current_pos {
                return Ok((
                    CheckpointOutcome::Refused {
                        reason: "This question was already answered.".into(),
                    },
                    Vec::new(),
                ));
            }
        }
        // A question of a batch: the answer is kept and the next question shown (including an
        // updated `host_tree_json`); only the last answer resumes the agent, with all of them
        // (`R70`).
        if let (CheckpointDecision::Answer { text }, CheckpointKind::Question) =
            (&decision, CheckpointKind::parse(&kind))
            && let Some((questions, mut answers, position)) = batch
            && position + 1 < questions.len()
        {
            answers.push(text.trim().to_owned());
            let next = &questions[position + 1];
            let label = execution_file(tx, &execution_id)
                .ok()
                .and_then(|file| {
                    file.agents
                        .into_iter()
                        .find(|a| a.id.as_str() == agent_id)
                        .map(|a| a.display_name.unwrap_or_else(|| a.id.as_str().to_owned()))
                })
                .unwrap_or_else(|| agent_id.clone());
            let next_tree = host_tree(
                CheckpointKind::Question,
                &label,
                rounds,
                Vec::new(),
                None,
                Some(next),
                None,
            );
            tx.execute(
                "UPDATE pipeline_question_batches SET answers_json=?2, position=?3, updated_at=?4
                  WHERE checkpoint_id=?1",
                params![checkpoint_id, json(&answers)?, position + 1, now],
            )?;
            tx.execute(
                "UPDATE pipeline_checkpoints SET question_json=?2, host_tree_json=?3
                  WHERE id=?1 AND state='pending'",
                params![checkpoint_id, json(next)?, json(&next_tree)?],
            )?;
            tx.execute(
                "INSERT INTO pipeline_checkpoint_actions(command_id, checkpoint_id, action, outcome, applied_at)
                 VALUES(?1, ?2, 'answer', 'applied', ?3)",
                params![command_id, checkpoint_id, now],
            )?;
            return Ok((CheckpointOutcome::Applied, Vec::new()));
        }
        // For `builtin:create-feature`, `EditAndApprove` must still pass host contract/secret/M6
        // checks and write canonical JSON into `forge_creation_artifacts` and `pipeline_artifacts`.
        let pipeline_id: String = tx.query_row(
            "SELECT pipeline_id FROM pipeline_executions WHERE id=?1",
            [&execution_id],
            |row| row.get(0),
        )?;
        let settled_edit = if let CheckpointDecision::EditAndApprove { output } = &decision
            && pipeline_id == crate::persistence_service::pipeline_defaults::CREATE_FEATURE
        {
            let sanitized = crate::llm::adapter::sanitize_model_text(output)
                .map_err(|error| Error::Validation(error.to_string()))?;
            match self.settle_edited_creation_in(
                tx,
                &execution_id,
                &agent_id,
                &node_run_id,
                &sanitized,
                now,
            ) {
                Ok((canonical, _)) => Some(canonical),
                Err(Error::Validation(reason)) => {
                    return Ok((CheckpointOutcome::Refused { reason }, Vec::new()));
                }
                Err(other) => return Err(other),
            }
        } else {
            None
        };
        let (next_state, decision_db, decision_text) = match &decision {
            CheckpointDecision::Approve => ("approved", "approve", None),
            CheckpointDecision::RequestAdjustment { note } => (
                "adjusting",
                "adjust",
                Some(adjustment_batch(tx, checkpoint_id, note)?),
            ),
            CheckpointDecision::EditAndApprove { output } => (
                "approved",
                "edit_and_approve",
                Some(settled_edit.clone().unwrap_or_else(|| output.clone())),
            ),
            CheckpointDecision::Stop => ("stopped", "stop", None),
            CheckpointDecision::Answer { text } => {
                let combined = match question_batch(tx, checkpoint_id)? {
                    Some((questions, mut answers, position)) => {
                        answers.push(text.trim().to_owned());
                        tx.execute(
                            "UPDATE pipeline_question_batches SET answers_json=?2, position=?3,
                                 updated_at=?4
                              WHERE checkpoint_id=?1",
                            params![checkpoint_id, json(&answers)?, position, now],
                        )?;
                        batch_text(&questions, &answers)
                    }
                    None => text.clone(),
                };
                ("answered", "answer", Some(combined))
            }
        };
        // The first answer wins: a checkpoint already answered stays as it was.
        let changed = tx.execute(
            "UPDATE pipeline_checkpoints
                SET state=?2, decision=?3, decision_text=?4, resolved_at=?5,
                    visualizer_state=CASE WHEN visualizer_state IN ('queued', 'running')
                                          THEN 'omitted' ELSE visualizer_state END
              WHERE id=?1 AND state='pending'",
            params![checkpoint_id, next_state, decision_db, decision_text, now],
        )?;
        if changed == 0 {
            return Ok((
                CheckpointOutcome::Refused {
                    reason: "This checkpoint was already answered.".into(),
                },
                Vec::new(),
            ));
        }
        let mut processes = Vec::new();
        match &decision {
            CheckpointDecision::Approve => {}
            CheckpointDecision::RequestAdjustment { .. } | CheckpointDecision::Answer { .. } => {
                // The agent works again; its prompt carries the answer or the batch.
                repeat_agent_in(tx, &execution_id, &agent_id, now)?;
                // H2: if this agent has a reviewer (`ReviewerReturnsToAuthor`), queue a fresh
                // waiting run for that reviewer and reset its loop budget so the revised output is
                // always reviewed before reopening the author's checkpoint or running downstream.
                if CheckpointKind::parse(&kind) == CheckpointKind::AgentReview
                    && let Ok(file) = execution_file(tx, &execution_id)
                {
                    let nodes = super::pipeline_engine::latest_nodes(tx, &execution_id)?;
                    for link in file.links.iter().filter(|link| {
                        link.kind
                            == ikore_contracts::pipeline_file::LinkKind::ReviewerReturnsToAuthor
                            && link.to.as_str() == agent_id
                    }) {
                        let reviewer_id = link.from.as_str();
                        tx.execute(
                            "DELETE FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
                            params![execution_id, reviewer_id],
                        )?;
                        if let Some(reviewer_node) = nodes.get(reviewer_id)
                            && reviewer_node.status
                                != crate::pipeline_files::execution::NodeStatus::Waiting
                        {
                            tx.execute(
                                "INSERT INTO pipeline_node_runs(id, execution_id, agent_id,
                                     run_index, agent_version, agent_json, status, created_at)
                                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'waiting', ?7)",
                                params![
                                    Uuid::new_v4().to_string(),
                                    execution_id,
                                    reviewer_id,
                                    reviewer_node.run_index + 1,
                                    reviewer_node.agent_version,
                                    reviewer_node.agent_json,
                                    now
                                ],
                            )?;
                        }
                    }
                }
            }
            CheckpointDecision::EditAndApprove { output } => {
                let final_output = match settled_edit {
                    Some(canonical) => canonical,
                    None => crate::llm::adapter::sanitize_model_text(output)
                        .map_err(|error| Error::Validation(error.to_string()))?,
                };
                replace_output_in(
                    tx,
                    &execution_id,
                    &agent_id,
                    &node_run_id,
                    &final_output,
                    now,
                )?;
                if pipeline_id == crate::persistence_service::pipeline_defaults::CREATE_FEATURE {
                    tx.execute(
                        "UPDATE pipeline_artifacts SET format='json' WHERE node_run_id=?1",
                        [&node_run_id],
                    )?;
                }
            }
            CheckpointDecision::Stop => {
                processes = super::pipeline_engine::stop_execution_in(
                    tx,
                    &execution_id,
                    ExecutionStatus::Cancelled,
                    Some("The developer stopped this execution at a checkpoint."),
                    now,
                )?;
            }
        }
        tx.execute(
            "INSERT INTO pipeline_checkpoint_actions(command_id, checkpoint_id, action, outcome, applied_at)
             VALUES(?1, ?2, ?3, 'applied', ?4)",
            params![command_id, checkpoint_id, decision_db, now],
        )?;
        // Only hold the execution paused on budget if there are still waiting/running nodes left;
        // if Sextant was the last node and was just approved, allow `settle_execution` to finish it.
        tx.execute(
            "UPDATE pipeline_executions SET status='running', updated_at=?2
              WHERE id=?1 AND status='paused'
                AND NOT EXISTS(SELECT 1 FROM pipeline_checkpoints
                                WHERE execution_id=?1 AND state='pending')
                AND NOT EXISTS(SELECT 1 FROM pipeline_node_loops
                                WHERE execution_id=?1 AND state='exhausted')
                AND NOT (
                    EXISTS(SELECT 1 FROM forge_creations
                            WHERE execution_id=?1 AND pause_reason='budget')
                    AND EXISTS(SELECT 1 FROM pipeline_node_runs
                                WHERE execution_id=?1 AND status IN ('waiting', 'running'))
                )",
            params![execution_id, now],
        )?;
        super::pipeline_engine::settle_execution(tx, &execution_id, now)?;
        Ok((CheckpointOutcome::Applied, processes))
    }

    /// The developer answers the question shown at `position` (the first is 0), or skips it with
    /// `None`. An answer to a question already answered is refused (`N117`); replaying the same
    /// `command_id` returns its idempotent receipt (`I37`).
    pub fn answer_pipeline_question(
        &self,
        checkpoint_id: &str,
        position: usize,
        answer: Option<&str>,
        command_id: &str,
    ) -> Result<CheckpointOutcome, Error> {
        let text = match answer {
            Some(text) if !text.trim().is_empty() => text.to_owned(),
            _ => SKIPPED_ANSWER.to_owned(),
        };
        self.resolve_pipeline_checkpoint_inner(
            checkpoint_id,
            CheckpointDecision::Answer { text },
            command_id,
            Some(position),
        )
    }

    /// A note on one line or range of the checkpoint's diff (`N121`). New notes are unsent.
    pub fn add_checkpoint_note(
        &self,
        checkpoint_id: &str,
        path: &str,
        line_start: u32,
        line_end: u32,
        excerpt: &str,
        comment: &str,
    ) -> Result<String, Error> {
        if comment.trim().is_empty() || line_start == 0 || line_end < line_start {
            return Err(Error::Validation(
                "A note needs a comment and a line range.".into(),
            ));
        }
        let relative = crate::orchestration::RelativeSourcePath::new(path)
            .map_err(|_| Error::Validation("Invalid path.".into()))?
            .as_str()
            .to_owned();
        let db = self.connection()?;
        let version: String = db
            .query_row(
                "SELECT agent_version FROM pipeline_checkpoints WHERE id=?1 AND state='pending'",
                [checkpoint_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::Validation("This checkpoint is not waiting.".into()))?;
        let id = Uuid::new_v4().to_string();
        let now = now_text(self);
        db.execute(
            "INSERT INTO pipeline_checkpoint_notes(id, checkpoint_id, agent_version, path, line_start,
                 line_end, excerpt, comment, state, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'unsent', ?9, ?9)",
            params![id, checkpoint_id, version, relative, line_start, line_end, excerpt, comment, now],
        )?;
        Ok(id)
    }

    /// Editing a note, sent or not, marks it unsent: it goes in the next batch (`N121`).
    pub fn edit_checkpoint_note(&self, note_id: &str, comment: &str) -> Result<(), Error> {
        if comment.trim().is_empty() {
            return Err(Error::Validation("A note needs a comment.".into()));
        }
        let changed = self.connection()?.execute(
            "UPDATE pipeline_checkpoint_notes SET comment=?2, state='unsent', batch_id=NULL, updated_at=?3
              WHERE id=?1",
            params![note_id, comment, now_text(self)],
        )?;
        if changed == 0 {
            return Err(Error::NotFound("Note not found.".into()));
        }
        Ok(())
    }

    /// Takes back a note the agent never received. A sent one is history and stays (`N121`).
    pub fn remove_checkpoint_note(&self, note_id: &str) -> Result<(), Error> {
        let removed = self.connection()?.execute(
            "DELETE FROM pipeline_checkpoint_notes WHERE id=?1 AND state='unsent' AND batch_id IS NULL",
            [note_id],
        )?;
        if removed == 0 {
            return Err(Error::Validation(
                "This note was already sent to the agent.".into(),
            ));
        }
        Ok(())
    }

    /// The line notes of a checkpoint's agent in this execution, sent or not.
    pub fn checkpoint_notes(&self, checkpoint_id: &str) -> Result<Vec<CheckpointNoteView>, Error> {
        let db = self.connection()?;
        let notes = db
            .prepare(
                "SELECT n.id, n.agent_version, n.path, n.line_start, n.line_end, n.excerpt, n.comment,
                        n.state, n.batch_id
                   FROM pipeline_checkpoint_notes n
                   JOIN pipeline_checkpoints c ON c.id=n.checkpoint_id
                   JOIN pipeline_checkpoints k ON k.execution_id=c.execution_id AND k.agent_id=c.agent_id
                  WHERE k.id=?1 ORDER BY n.created_at, n.id",
            )?
            .query_map([checkpoint_id], |row| {
                Ok(CheckpointNoteView {
                    id: row.get(0)?,
                    agent_version: row.get(1)?,
                    path: row.get(2)?,
                    line_start: row.get(3)?,
                    line_end: row.get(4)?,
                    excerpt: row.get(5)?,
                    comment: row.get(6)?,
                    sent: row.get::<_, String>(7)? == "sent",
                    batch_id: row.get(8)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(notes)
    }

    /// The typed events after `after_id`, oldest first: checkpoint created, execution completed,
    /// pipeline handoff and long-wait reminders (`N116`).
    pub fn pipeline_notifications(
        &self,
        project_id: &str,
        after_id: i64,
    ) -> Result<Vec<PipelineNotification>, Error> {
        let db = self.connection()?;
        let rows = db
            .prepare(
                "SELECT id, execution_id, checkpoint_id, kind, silent, text, created_at
                   FROM pipeline_notifications WHERE project_id=?1 AND id > ?2 ORDER BY id",
            )?
            .query_map(params![project_id, after_id], |row| {
                Ok(PipelineNotification {
                    id: row.get(0)?,
                    execution_id: row.get(1)?,
                    checkpoint_id: row.get(2)?,
                    kind: row.get(3)?,
                    silent: row.get(4)?,
                    text: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// The long-wait reminders due now: one at 30 min and one at 4 h per checkpoint, never more,
    /// each saying how many files it holds and how many executions wait for them (`N116`).
    /// Safe to call on every tick and after a restart: each reminder is recorded once.
    pub fn tick_checkpoint_reminders(&self) -> Result<usize, Error> {
        // A read first: the write lock is taken only while a checkpoint waits.
        let waiting: bool = self.connection()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_checkpoints WHERE state='pending')
                 OR EXISTS(SELECT 1 FROM checkpoints c JOIN pulsations p ON p.id=c.pulsation_id
                            WHERE c.status='waiting' AND p.status='checkpoint')",
            [],
            |row| row.get(0),
        )?;
        if !waiting {
            return Ok(0);
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = self.clock.now();
        let now_text = now.to_rfc3339();
        let pending: Vec<ReminderRow> = tx
            .prepare(
                "SELECT id, execution_id, project_id, agent_id, created_at, reminder_30_at,
                        reminder_240_at
                   FROM pipeline_checkpoints WHERE state='pending'",
            )?
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut sent = 0;
        for (id, execution_id, project_id, agent_id, created_at, at_30, at_240) in pending {
            let Ok(created) = chrono::DateTime::parse_from_rfc3339(&created_at) else {
                continue;
            };
            let waited = now - created.with_timezone(&chrono::Utc);
            let due = REMINDER_MINUTES
                .iter()
                .zip([at_30.is_none(), at_240.is_none()])
                .rev()
                .find(|(minutes, unsent)| *unsent && waited >= chrono::Duration::minutes(**minutes))
                .map(|(minutes, _)| *minutes);
            let Some(minutes) = due else {
                continue;
            };
            let held = files_held(&tx, &project_id, &execution_id)?;
            let waiting: u32 = tx.query_row(
                "SELECT COUNT(DISTINCT execution) FROM write_waiters
                  WHERE project=?1 AND execution<>?2 AND instr(blockers, ?2) > 0",
                params![project_id, execution_id],
                |row| row.get(0),
            )?;
            let file = execution_file(&tx, &execution_id)?;
            notify_in(
                &tx,
                &project_id,
                Some(&execution_id),
                Some(&id),
                "checkpoint_waiting",
                file.silent,
                &waiting_text(
                    &format!("`{}` · `{agent_id}`", file.name),
                    minutes,
                    held.len(),
                    waiting,
                ),
                &now_text,
            )?;
            // A late tick that passed both marks records both, so 4 h never repeats 30 min.
            tx.execute(
                "UPDATE pipeline_checkpoints
                    SET reminder_30_at=COALESCE(reminder_30_at, ?2),
                        reminder_240_at=CASE WHEN ?3 THEN COALESCE(reminder_240_at, ?2)
                                             ELSE reminder_240_at END
                  WHERE id=?1",
                params![id, now_text, minutes >= 240],
            )?;
            sent += 1;
        }
        sent += remind_pulsations_in(&tx, now, &now_text)?;
        tx.commit()?;
        Ok(sent)
    }
}

/// `3 files`, `1 file`: a count with its noun.
fn counted(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

/// What a long wait says: who waits, since when, what it holds and who waits for that (`N116`).
fn waiting_text(who: &str, minutes: i64, files: usize, runs: u32) -> String {
    let waited = if minutes >= 60 {
        format!("{} h", minutes / 60)
    } else {
        format!("{minutes} min")
    };
    let mut text = format!("The checkpoint of {who} has waited {waited}");
    if files > 0 {
        text.push_str(&format!(" and holds {}", counted(files, "file")));
        if runs > 0 {
            text.push_str(&format!(
                "; {} {} for them",
                counted(runs as usize, "execution"),
                if runs == 1 { "waits" } else { "wait" }
            ));
        }
    }
    text.push('.');
    text
}

/// The same two reminders for the checkpoints of `Implementation` (`N116`). They have no marks
/// of their own: the reminders already recorded for the checkpoint are the marks.
fn remind_pulsations_in(
    tx: &Connection,
    now: chrono::DateTime<chrono::Utc>,
    now_text: &str,
) -> Result<usize, Error> {
    let waiting: Vec<(String, String, String, String, u64, String)> = tx
        .prepare(
            "SELECT c.id, p.id, p.project_id, p.feature_name, COALESCE(p.queue_sequence, 0),
                    c.created_at
               FROM checkpoints c JOIN pulsations p ON p.id=c.pulsation_id
              WHERE c.status='waiting' AND p.status='checkpoint'",
        )?
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    let mut sent = 0;
    for (id, pulsation, project_id, name, number, created_at) in waiting {
        let Ok(created) = chrono::DateTime::parse_from_rfc3339(&created_at) else {
            continue;
        };
        let created = created.with_timezone(&chrono::Utc);
        let past: Vec<String> = tx
            .prepare(
                "SELECT created_at FROM pipeline_notifications
                  WHERE checkpoint_id=?1 AND kind='checkpoint_waiting'",
            )?
            .query_map([&id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let reached = past
            .iter()
            .filter_map(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| (at.with_timezone(&chrono::Utc) - created).num_minutes())
            .max();
        let Some(minutes) = REMINDER_MINUTES.into_iter().rev().find(|minutes| {
            now - created >= chrono::Duration::minutes(*minutes)
                && reached.is_none_or(|last| last < *minutes)
        }) else {
            continue;
        };
        let held = files_held(tx, &project_id, &pulsation)?;
        let runs: u32 = tx.query_row(
            "SELECT COUNT(DISTINCT execution) FROM write_waiters
              WHERE project=?1 AND execution<>?2 AND instr(blockers, ?2) > 0",
            params![project_id, pulsation],
            |row| row.get(0),
        )?;
        notify_in(
            tx,
            &project_id,
            Some(&pulsation),
            Some(&id),
            "checkpoint_waiting",
            false,
            &waiting_text(&format!("`{name}` #{number}"), minutes, held.len(), runs),
            now_text,
        )?;
        sent += 1;
    }
    Ok(sent)
}

/// The adjustment batch (`N121`): every unsent note on the agent in this execution, with its
/// file and lines, and the general note. The notes become sent in the transaction that records
/// the decision and starts the agent's next run; the batch itself is kept on the checkpoint, so
/// every later run of the agent until one delivers receives it.
fn adjustment_batch(db: &Connection, checkpoint_id: &str, note: &str) -> Result<String, Error> {
    let batch = Uuid::new_v4().to_string();
    let notes: Vec<(String, u32, u32, String, String)> = db
        .prepare(
            "SELECT n.path, n.line_start, n.line_end, n.excerpt, n.comment
               FROM pipeline_checkpoint_notes n
               JOIN pipeline_checkpoints c ON c.id=n.checkpoint_id
               JOIN pipeline_checkpoints k ON k.execution_id=c.execution_id AND k.agent_id=c.agent_id
              WHERE k.id=?1 AND n.state='unsent' ORDER BY n.path, n.line_start, n.created_at",
        )?
        .query_map([checkpoint_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?))
        })?
        .collect::<Result<_, _>>()?;
    db.execute(
        "UPDATE pipeline_checkpoint_notes SET state='sent', batch_id=?2
          WHERE state='unsent' AND checkpoint_id IN (
              SELECT c.id FROM pipeline_checkpoints c
                JOIN pipeline_checkpoints k ON k.execution_id=c.execution_id AND k.agent_id=c.agent_id
               WHERE k.id=?1)",
        params![checkpoint_id, batch],
    )?;
    let mut text = String::new();
    if !note.trim().is_empty() {
        text.push_str(note.trim());
        text.push('\n');
    }
    for (path, start, end, excerpt, comment) in notes {
        let lines = if start == end {
            format!("line {start}")
        } else {
            format!("lines {start}-{end}")
        };
        text.push_str(&format!("- `{path}` {lines}"));
        if !excerpt.trim().is_empty() {
            text.push_str(&format!(" (`{}`)", excerpt.trim()));
        }
        text.push_str(&format!(": {comment}\n"));
    }
    if text.trim().is_empty() {
        return Err(Error::Validation(
            "An adjustment needs a note or a line note.".into(),
        ));
    }
    Ok(text)
}

/// Inserts the agent's next run for the same work (an answer or an adjustment reaches it in its
/// prompt).
fn repeat_agent_in(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    now: &str,
) -> Result<(), Error> {
    let nodes = latest_nodes(db, execution_id)?;
    let node = nodes
        .get(agent_id)
        .ok_or_else(|| Error::Runtime(format!("`{agent_id}` has no run to repeat.")))?;
    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index, agent_version,
             agent_json, status, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'waiting', ?7)",
        params![
            id,
            execution_id,
            agent_id,
            node.run_index + 1,
            node.agent_version,
            node.agent_json,
            now
        ],
    )?;
    // A question asked during a return round: the answer's run is still that round, with its
    // excerpt and the guard of its check files (`N216`).
    super::pipeline_loops::inherit_round(db, &node.id, &id, now)
}

/// The developer's result replaces the agent's: what the agents after it receive, attributed.
pub(crate) fn replace_output_in(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
    node_run_id: &str,
    output: &str,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "UPDATE pipeline_node_runs SET output_text=?2, error='Approved by the developer after an edit.'
          WHERE id=?1",
        params![node_run_id, output],
    )?;
    db.execute(
        "DELETE FROM pipeline_artifacts WHERE node_run_id=?1",
        [node_run_id],
    )?;
    let file = execution_file(db, execution_id)?;
    for link in file
        .links
        .iter()
        .filter(|link| link.kind == LinkKind::Forward && link.from.as_str() == agent_id)
    {
        db.execute(
            "INSERT INTO pipeline_artifacts(id, execution_id, node_run_id, producer_agent,
                 recipient_agent, artifact_type, format, content, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'markdown', ?7, ?8)",
            params![
                Uuid::new_v4().to_string(),
                execution_id,
                node_run_id,
                agent_id,
                link.to.as_str(),
                link.artifact,
                output,
                now
            ],
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "checkpoints_tests.rs"]
mod tests;
