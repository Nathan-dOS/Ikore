//! Single-point unified execution timeline writer and reader (`N207`, `N138`, `N95`).
//!
//! All normalized CLI frames (`TerminalRepository::append_redacted_events` via
//! `CoreTerminalHost::record_timeline_events`) and all host-originated runtime events
//! (permission refusals, quota waits, fallback switches, compactions, subagents, renames,
//! prompts, developer replies, artifacts) converge here:
//!
//! - Every row is keyed by fixed [`AgentId`] (never only by mutable display label).
//! - Every row records the historical `agent_label_at_event` so UIs can render
//!   `"Cloud (was: Cosmic Behavior)"` after a rename (`N138`).
//! - Every text field (`summary`, `payload_json`, `identifiers_text`) is passed through
//!   `ikore_text_policy::secret_redactor::redact_secrets` BEFORE SQLite insertion; the payload
//!   name by name and text by text, before it is serialized (`timeline_redaction`).
//! - Bulk writes execute in explicit `IMMEDIATE` batched transactions (`<= ceil(n / batch_size)`)
//!   with per-item validation isolation (Lesson 1) and zero mutex locks held across SQLite I/O
//!   (Lesson 9).
//! - Timeline events stay permanently in `ikore.db` (`N95`, `N207`); raw terminal recordings
//!   and the rebuildable FTS5 cache live separately under `stage_candidates/cache/`.

use std::collections::HashMap;

use ikore_contracts::identity::AgentId;
use ikore_terminal::host::TimelineRunMetadata;
use ikore_terminal::{EventDetailV1, TerminalEvent, TerminalEventKind, ToolKind};
use rusqlite::{Connection, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::agent_names::{
    coerce_agent_id, default_stage_agent_id, default_stage_label, format_agent_display_label,
    resolve_current_label_in_tx,
};
use super::timeline_redaction::redact_value;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};
use crate::secret_redactor;

/// Default maximum events written per SQLite transaction in batch mode.
pub const DEFAULT_TIMELINE_BATCH_SIZE: usize = 250;
/// Maximum general content prefix kept in permanent `execution_timeline_events.payload_json`
/// (`G10`, `N207`, `N95`). Full output remains in `terminal_events` and the timed recording.
pub const TIMELINE_EVENT_CONTENT_MAX_BYTES: usize = 8 * 1024;
/// Maximum error-line excerpt appended when a terminal event exceeds
/// [`TIMELINE_EVENT_CONTENT_MAX_BYTES`] (`G10`).
pub const TIMELINE_EVENT_ERROR_EXCERPT_MAX_BYTES: usize = 2 * 1024;

/// Unified event category shared by CLI stream frames and host events (`N207`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineEventKind {
    PromptSent,
    TurnStarted,
    AssistantMessage,
    ToolUse,
    ToolResult,
    CommandRun,
    FileChange,
    SkyMcp,
    PermissionRefusal,
    Compaction,
    Subagent,
    QuotaWait,
    FallbackSwitch,
    AgentRenamed,
    DeveloperReply,
    Artifact,
    Warning,
    Error,
    Completed,
    System,
}

impl TimelineEventKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PromptSent => "prompt_sent",
            Self::TurnStarted => "turn_started",
            Self::AssistantMessage => "assistant_message",
            Self::ToolUse => "tool_use",
            Self::ToolResult => "tool_result",
            Self::CommandRun => "command_run",
            Self::FileChange => "file_change",
            Self::SkyMcp => "sky_mcp",
            Self::PermissionRefusal => "permission_refusal",
            Self::Compaction => "compaction",
            Self::Subagent => "subagent",
            Self::QuotaWait => "quota_wait",
            Self::FallbackSwitch => "fallback_switch",
            Self::AgentRenamed => "agent_renamed",
            Self::DeveloperReply => "developer_reply",
            Self::Artifact => "artifact",
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Completed => "completed",
            Self::System => "system",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "prompt_sent" => Some(Self::PromptSent),
            "turn_started" => Some(Self::TurnStarted),
            "assistant_message" => Some(Self::AssistantMessage),
            "tool_use" => Some(Self::ToolUse),
            "tool_result" => Some(Self::ToolResult),
            "command_run" => Some(Self::CommandRun),
            "file_change" => Some(Self::FileChange),
            "sky_mcp" => Some(Self::SkyMcp),
            "permission_refusal" => Some(Self::PermissionRefusal),
            "compaction" => Some(Self::Compaction),
            "subagent" => Some(Self::Subagent),
            "quota_wait" => Some(Self::QuotaWait),
            "fallback_switch" => Some(Self::FallbackSwitch),
            "agent_renamed" => Some(Self::AgentRenamed),
            "developer_reply" => Some(Self::DeveloperReply),
            "artifact" => Some(Self::Artifact),
            "warning" => Some(Self::Warning),
            "error" => Some(Self::Error),
            "completed" => Some(Self::Completed),
            "system" => Some(Self::System),
            _ => None,
        }
    }
}

/// Token accounting attached to a timeline event (`N207`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineTokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

/// Input event fed into the single unified timeline convergence point.
#[derive(Debug, Clone)]
pub struct TimelineEventInput {
    pub execution_id: String,
    pub run_id: String,
    pub project_id: String,
    /// Fixed agent identity (`N138`).
    pub agent_id: AgentId,
    /// Historical label at the time of the event. When `None`, resolved from `agent_identities`
    /// or falls back to `agent_id`.
    pub agent_label_at_event: Option<String>,
    /// Monotonic per-run sequence; `0` allocates `COALESCE(MAX(sequence), 0) + 1`.
    pub sequence: u64,
    pub kind: TimelineEventKind,
    pub occurred_at: String,
    pub tokens: TimelineTokenUsage,
    pub summary: String,
    pub payload: Value,
    /// Searchable identifiers (workspace paths, branches, commits, symbols).
    pub identifiers: Vec<String>,
}

/// Persisted row from `execution_timeline_events`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEventRecord {
    pub id: i64,
    pub execution_id: String,
    pub run_id: String,
    pub project_id: String,
    pub agent_id: AgentId,
    pub agent_label_at_event: String,
    /// Resolved display label using the agent's current label (`"Cloud (was: Cosmic Behavior)"`
    /// when renamed since this event occurred).
    pub display_agent_label: String,
    pub sequence: u64,
    pub kind: TimelineEventKind,
    pub occurred_at: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub summary: String,
    pub payload_json: String,
    pub identifiers_text: String,
}

/// Per-item error reported by [`PersistenceService::append_timeline_batch`] without aborting
/// valid items in the same batch (Lesson 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineBatchItemError {
    pub index: usize,
    pub run_id: String,
    pub reason: String,
}

/// Counter report returned by [`PersistenceService::append_timeline_batch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineBatchReport {
    pub written: usize,
    pub transactions_opened: usize,
    pub failed_items: Vec<TimelineBatchItemError>,
}

struct PreparedTimelineRow {
    execution_id: String,
    run_id: String,
    project_id: String,
    agent_id: String,
    agent_label_at_event: Option<String>,
    sequence: u64,
    event_kind: &'static str,
    occurred_at: String,
    input_tokens: i64,
    output_tokens: i64,
    summary: String,
    payload_json: String,
    identifiers_text: String,
}

/// Single mandatory redaction gate applied to EVERY timeline event BEFORE SQLite write (`N207`).
fn prepare_and_redact(input: &TimelineEventInput) -> Result<PreparedTimelineRow, String> {
    if input.execution_id.trim().is_empty() {
        return Err("execution_id must not be empty".into());
    }
    if input.run_id.trim().is_empty() {
        return Err("run_id must not be empty".into());
    }
    if input.project_id.trim().is_empty() {
        return Err("project_id must not be empty".into());
    }
    if input.occurred_at.trim().is_empty() {
        return Err("occurred_at must not be empty".into());
    }

    let summary = secret_redactor::redact_secrets(&input.summary)?.text;
    let mut payload = input.payload.clone();
    redact_value(&mut payload)?;
    let payload_json = serde_json::to_string(&payload)
        .map_err(|err| format!("failed to serialize timeline payload: {err}"))?;
    let identifiers_raw = input
        .identifiers
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let identifiers_text = if identifiers_raw.is_empty() {
        String::new()
    } else {
        secret_redactor::redact_secrets(&identifiers_raw)?.text
    };
    let agent_label_at_event = match &input.agent_label_at_event {
        Some(label) if !label.trim().is_empty() => {
            Some(secret_redactor::redact_secrets(label)?.text)
        }
        _ => None,
    };

    Ok(PreparedTimelineRow {
        execution_id: input.execution_id.clone(),
        run_id: input.run_id.clone(),
        project_id: input.project_id.clone(),
        agent_id: input.agent_id.as_str().to_owned(),
        agent_label_at_event,
        sequence: input.sequence,
        event_kind: input.kind.as_str(),
        occurred_at: input.occurred_at.clone(),
        input_tokens: i64::try_from(input.tokens.input_tokens).unwrap_or(i64::MAX),
        output_tokens: i64::try_from(input.tokens.output_tokens).unwrap_or(i64::MAX),
        summary,
        payload_json,
        identifiers_text,
    })
}

fn insert_prepared_in_tx(
    tx: &Connection,
    row: &PreparedTimelineRow,
    next_seq_cache: &mut HashMap<String, u64>,
) -> rusqlite::Result<i64> {
    let seq = if row.sequence > 0 {
        let entry = next_seq_cache.entry(row.run_id.clone()).or_insert(0);
        if row.sequence >= *entry {
            *entry = row.sequence.saturating_add(1);
        }
        row.sequence
    } else {
        let next = match next_seq_cache.get(&row.run_id).copied() {
            Some(cached) => cached,
            None => tx.query_row(
                "SELECT COALESCE(MAX(sequence), 0) + 1 FROM execution_timeline_events WHERE run_id = ?1",
                [&row.run_id],
                |r| r.get::<_, u64>(0),
            )?,
        };
        next_seq_cache.insert(row.run_id.clone(), next.saturating_add(1));
        next
    };

    let label = row
        .agent_label_at_event
        .clone()
        .or_else(|| resolve_current_label_in_tx(tx, &row.agent_id))
        .unwrap_or_else(|| row.agent_id.clone());

    let mut stmt = tx.prepare_cached(
        "INSERT INTO execution_timeline_events(
            execution_id, run_id, project_id, agent_id, agent_label_at_event,
            sequence, event_kind, occurred_at, input_tokens, output_tokens,
            summary, payload_json, identifiers_text
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?;
    stmt.execute(params![
        &row.execution_id,
        &row.run_id,
        &row.project_id,
        &row.agent_id,
        &label,
        seq,
        row.event_kind,
        &row.occurred_at,
        row.input_tokens,
        row.output_tokens,
        &row.summary,
        &row.payload_json,
        &row.identifiers_text,
    ])?;
    Ok(tx.last_insert_rowid())
}

/// Appends one host-originated event inside an active SQLite transaction via the single
/// unified timeline convergence point (`N207`).
pub(crate) fn append_host_event_in_tx(
    tx: &Connection,
    input: &TimelineEventInput,
) -> Result<i64, Error> {
    let prepared = prepare_and_redact(input).map_err(Error::Validation)?;
    let mut seq_cache = HashMap::new();
    Ok(insert_prepared_in_tx(tx, &prepared, &mut seq_cache)?)
}

/// Projects normalized [`TerminalEvent`]s persisted by `TerminalRepository::append_redacted_events`
/// into `execution_timeline_events` inside the SAME SQLite transaction (`N207`).
pub(crate) fn append_terminal_events_in_tx(
    tx: &Connection,
    run: &TimelineRunMetadata,
    events: &[TerminalEvent],
) -> rusqlite::Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let (agent_id, default_label) = match run.agent_role {
        Some(role) => (
            default_stage_agent_id(role),
            default_stage_label(role).to_owned(),
        ),
        None => {
            let candidate = run.agent_run_id.as_deref().unwrap_or(&run.slot_id);
            let id = coerce_agent_id(candidate);
            let label = resolve_current_label_in_tx(tx, id.as_str())
                .unwrap_or_else(|| id.as_str().to_owned());
            (id, label)
        }
    };

    let mut seq_cache = HashMap::new();
    for event in events {
        let (payload, bounded_content) = terminal_payload(
            &event.id,
            event.kind.as_str(),
            event.stream.as_deref(),
            &event.content,
            &json!(event.detail),
        );
        let (kind, identifiers) = classify_terminal_event(event, &bounded_content);
        let occurred_at = event
            .observed_at
            .clone()
            .unwrap_or_else(|| event.created_at.clone());
        let input = TimelineEventInput {
            execution_id: run.execution_id.clone(),
            run_id: run.run_id.clone(),
            project_id: run.project_id.clone(),
            agent_id: agent_id.clone(),
            agent_label_at_event: Some(default_label.clone()),
            sequence: event.sequence,
            kind,
            occurred_at,
            tokens: TimelineTokenUsage::default(),
            summary: summarize_terminal_event_line(&event.content),
            payload,
            identifiers,
        };
        let prepared = prepare_and_redact(&input).map_err(|reason| {
            rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                reason,
            )))
        })?;
        // Use INSERT OR IGNORE-safe monotonic sequence in case a host event already occupied
        // a sequence on the same run_id.
        let mut adjusted = prepared;
        let existing_conflict: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM execution_timeline_events WHERE run_id = ?1 AND sequence = ?2)",
                params![&adjusted.run_id, adjusted.sequence],
                |row| row.get(0),
            )?;
        if existing_conflict {
            adjusted.sequence = 0;
        }
        insert_prepared_in_tx(tx, &adjusted, &mut seq_cache)?;
    }
    Ok(())
}

/// The payload of a frame of a CLI, and its content as far as the payload keeps it. Also how a
/// payload is built again from the frame the terminal kept.
pub(super) fn terminal_payload(
    id: &str,
    kind: &str,
    stream: Option<&str>,
    content: &str,
    detail: &Value,
) -> (Value, String) {
    let (bounded_content, error_excerpt, content_truncated) = bound_terminal_event_content(content);
    let mut payload = json!({
        "source": "cli_terminal",
        "terminalEventId": id,
        "terminalKind": kind,
        "stream": stream,
        "content": bounded_content,
        "detail": detail,
    });
    if content_truncated && let Some(fields) = payload.as_object_mut() {
        fields.insert("contentTruncated".to_owned(), Value::Bool(true));
        fields.insert(
            "originalContentBytes".to_owned(),
            Value::from(content.len() as u64),
        );
        if !error_excerpt.is_empty() {
            fields.insert("errorLines".to_owned(), Value::String(error_excerpt));
        }
    }
    (payload, bounded_content)
}

/// Bounds raw CLI terminal output stored in permanent `execution_timeline_events` (`G10`).
///
/// Keeps the first [`TIMELINE_EVENT_CONTENT_MAX_BYTES`] plus up to
/// [`TIMELINE_EVENT_ERROR_EXCERPT_MAX_BYTES`] of error lines from the remainder so searches,
/// summaries, and failure-pattern aggregation stay accurate without duplicating megabytes of
/// raw output inside `ikore.db`.
pub(crate) fn bound_terminal_event_content(content: &str) -> (String, String, bool) {
    if content.len() <= TIMELINE_EVENT_CONTENT_MAX_BYTES {
        return (content.to_owned(), String::new(), false);
    }
    let mut prefix_end = TIMELINE_EVENT_CONTENT_MAX_BYTES;
    while prefix_end > 0 && !content.is_char_boundary(prefix_end) {
        prefix_end -= 1;
    }
    let prefix = &content[..prefix_end];
    let tail = &content[prefix_end..];
    let mut error_excerpt = String::new();
    for line in tail.lines() {
        let lower = line.to_ascii_lowercase();
        let is_error = lower.contains("error")
            || lower.contains("panic")
            || lower.contains("failed")
            || lower.contains("exception")
            || lower.contains("fatal")
            || lower.contains("denied")
            || lower.contains("traceback")
            || lower.contains("errno")
            || lower.contains("exit code")
            || lower.contains("assertion");
        if !is_error {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let needed = trimmed.len() + usize::from(!error_excerpt.is_empty());
        if error_excerpt.len().saturating_add(needed) > TIMELINE_EVENT_ERROR_EXCERPT_MAX_BYTES {
            if error_excerpt.is_empty() {
                let mut end = TIMELINE_EVENT_ERROR_EXCERPT_MAX_BYTES.min(trimmed.len());
                while end > 0 && !trimmed.is_char_boundary(end) {
                    end -= 1;
                }
                error_excerpt.push_str(&trimmed[..end]);
            }
            break;
        }
        if !error_excerpt.is_empty() {
            error_excerpt.push('\n');
        }
        error_excerpt.push_str(trimmed);
    }

    let mut bounded = String::with_capacity(prefix.len() + error_excerpt.len() + 64);
    bounded.push_str(prefix);
    if !error_excerpt.is_empty() {
        bounded.push_str("\n... [output truncated; error lines preserved] ...\n");
        bounded.push_str(&error_excerpt);
    } else {
        bounded.push_str("\n... [output truncated]");
    }
    (bounded, error_excerpt, true)
}

fn classify_terminal_event(
    event: &TerminalEvent,
    bounded_content: &str,
) -> (TimelineEventKind, Vec<String>) {
    let mut identifiers = extract_path_like_identifiers(bounded_content);
    let kind = match &event.detail {
        Some(EventDetailV1::ActionCall { kind, name, .. }) => {
            identifiers.push(name.clone());
            match kind {
                ToolKind::Shell => TimelineEventKind::CommandRun,
                ToolKind::Write | ToolKind::Edit => TimelineEventKind::FileChange,
                ToolKind::Mcp => TimelineEventKind::SkyMcp,
                ToolKind::Task => TimelineEventKind::Subagent,
                _ => TimelineEventKind::ToolUse,
            }
        }
        Some(EventDetailV1::ActionResult {
            status, exit_code, ..
        }) => {
            if let Some(code) = exit_code {
                identifiers.push(format!("exit:{code}"));
            }
            if matches!(status, ikore_terminal::ActionStatus::Error) {
                TimelineEventKind::Error
            } else if exit_code.is_some() {
                TimelineEventKind::CommandRun
            } else {
                TimelineEventKind::ToolResult
            }
        }
        Some(EventDetailV1::Withheld { .. }) => TimelineEventKind::Warning,
        None => match event.kind {
            TerminalEventKind::Message => TimelineEventKind::AssistantMessage,
            TerminalEventKind::ToolUse => TimelineEventKind::ToolUse,
            TerminalEventKind::ToolResult => TimelineEventKind::ToolResult,
            TerminalEventKind::Warning => TimelineEventKind::Warning,
            TerminalEventKind::Error => TimelineEventKind::Error,
            TerminalEventKind::Completed => TimelineEventKind::Completed,
            TerminalEventKind::Stdout | TerminalEventKind::Stderr => TimelineEventKind::CommandRun,
            TerminalEventKind::System => TimelineEventKind::System,
        },
    };
    (kind, identifiers)
}

fn summarize_terminal_event_line(content: &str) -> String {
    let first = content
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim();
    if first.chars().count() <= 240 {
        first.to_owned()
    } else {
        let mut out: String = first.chars().take(237).collect();
        out.push_str("...");
        out
    }
}

/// Extracts workspace-like paths and code identifiers containing `/`, `.`, `_`, or `-` for
/// downstream identifier indexing (`I44`).
pub(crate) fn extract_path_like_identifiers(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split_whitespace() {
        let token = raw.trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '`' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | ':'
            )
        });
        if token.len() >= 3
            && token.len() <= 200
            && (token.contains('/')
                || token.contains('\\')
                || token.contains('.')
                || token.contains('_')
                || token.contains('-'))
            && token.chars().any(|c| c.is_ascii_alphanumeric())
            && !out.iter().any(|existing| existing == token)
        {
            out.push(token.to_owned());
            if out.len() >= 32 {
                break;
            }
        }
    }
    out
}

fn map_timeline_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TimelineEventRecord> {
    let raw_agent_id: String = row.get(4)?;
    let agent_label_at_event: String = row.get(5)?;
    let current_label: Option<String> = row.get(14)?;
    let effective_current = current_label.as_deref().unwrap_or(&agent_label_at_event);
    let display_agent_label = format_agent_display_label(effective_current, &agent_label_at_event);
    let kind_raw: String = row.get(7)?;
    let kind = TimelineEventKind::parse(&kind_raw).unwrap_or(TimelineEventKind::System);
    let agent_id = coerce_agent_id(&raw_agent_id);
    Ok(TimelineEventRecord {
        id: row.get(0)?,
        execution_id: row.get(1)?,
        run_id: row.get(2)?,
        project_id: row.get(3)?,
        agent_id,
        agent_label_at_event,
        display_agent_label,
        sequence: row.get(6)?,
        kind,
        occurred_at: row.get(8)?,
        input_tokens: u64::try_from(row.get::<_, i64>(9)?.max(0)).unwrap_or(0),
        output_tokens: u64::try_from(row.get::<_, i64>(10)?.max(0)).unwrap_or(0),
        summary: row.get(11)?,
        payload_json: row.get(12)?,
        identifiers_text: row.get(13)?,
    })
}

pub(crate) fn list_timeline_events_for_agent_ids(
    db: &Connection,
    project_id: &str,
    agent_ids: &[AgentId],
) -> Result<Vec<TimelineEventRecord>, Error> {
    if agent_ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = (0..agent_ids.len())
        .map(|idx| format!("?{}", idx + 2))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT e.id, e.execution_id, e.run_id, e.project_id, e.agent_id,
                e.agent_label_at_event, e.sequence, e.event_kind, e.occurred_at,
                e.input_tokens, e.output_tokens, e.summary, e.payload_json,
                e.identifiers_text, i.current_label
         FROM execution_timeline_events e
         LEFT JOIN agent_identities i ON i.agent_id = e.agent_id
         WHERE e.project_id = ?1 AND e.agent_id IN ({placeholders})
         ORDER BY e.id ASC"
    );
    let mut stmt = db.prepare(&sql)?;
    let id_strings: Vec<&str> = agent_ids.iter().map(AgentId::as_str).collect();
    let mut bind_values: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(id_strings.len() + 1);
    bind_values.push(&project_id);
    for id in &id_strings {
        bind_values.push(id);
    }
    let rows = stmt
        .query_map(rusqlite::params_from_iter(bind_values), map_timeline_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

impl PersistenceService {
    /// Appends a single unified timeline event through the mandatory secret-redaction gate (`N207`).
    pub fn append_timeline_event(&self, input: &TimelineEventInput) -> Result<i64, Error> {
        let prepared = prepare_and_redact(input).map_err(Error::Validation)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut seq_cache = HashMap::new();
        let id = insert_prepared_in_tx(&tx, &prepared, &mut seq_cache)?;
        tx.commit()?;
        Ok(id)
    }

    /// Appends a large batch of unified timeline events using explicit `IMMEDIATE` transactions
    /// sized to `batch_size` (`transactions_opened <= ceil(n / batch_size)`) (`N207`).
    ///
    /// Invalid individual items are isolated in `failed_items` without aborting healthy items
    /// (Lesson 1); database/I/O failures still surface as errors.
    pub fn append_timeline_batch(
        &self,
        events: &[TimelineEventInput],
        batch_size: usize,
    ) -> Result<TimelineBatchReport, Error> {
        let chunk_size = batch_size.max(1);
        let mut written = 0usize;
        let mut transactions_opened = 0usize;
        let mut failed_items = Vec::new();
        let mut db = self.connection()?;

        for (chunk_idx, chunk) in events.chunks(chunk_size).enumerate() {
            let base_index = chunk_idx * chunk_size;
            let mut prepared_chunk = Vec::with_capacity(chunk.len());
            for (offset, item) in chunk.iter().enumerate() {
                match prepare_and_redact(item) {
                    Ok(prepared) => prepared_chunk.push((base_index + offset, prepared)),
                    Err(reason) => failed_items.push(TimelineBatchItemError {
                        index: base_index + offset,
                        run_id: item.run_id.clone(),
                        reason,
                    }),
                }
            }
            if prepared_chunk.is_empty() {
                continue;
            }
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            transactions_opened += 1;
            let mut seq_cache = HashMap::new();
            for (index, prepared) in &prepared_chunk {
                match insert_prepared_in_tx(&tx, prepared, &mut seq_cache) {
                    Ok(_) => written += 1,
                    Err(rusqlite::Error::SqliteFailure(err, msg))
                        if err.code == rusqlite::ErrorCode::ConstraintViolation =>
                    {
                        failed_items.push(TimelineBatchItemError {
                            index: *index,
                            run_id: prepared.run_id.clone(),
                            reason: msg.unwrap_or_else(|| err.to_string()),
                        });
                    }
                    Err(other) => return Err(Error::from(other)),
                }
            }
            tx.commit()?;
        }

        Ok(TimelineBatchReport {
            written,
            transactions_opened,
            failed_items,
        })
    }

    /// Lists all unified timeline events for an execution in insertion order (`N207`).
    pub fn list_timeline_events_for_execution(
        &self,
        execution_id: &str,
    ) -> Result<Vec<TimelineEventRecord>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT e.id, e.execution_id, e.run_id, e.project_id, e.agent_id,
                    e.agent_label_at_event, e.sequence, e.event_kind, e.occurred_at,
                    e.input_tokens, e.output_tokens, e.summary, e.payload_json,
                    e.identifiers_text, i.current_label
             FROM execution_timeline_events e
             LEFT JOIN agent_identities i ON i.agent_id = e.agent_id
             WHERE e.execution_id = ?1
             ORDER BY e.id ASC",
        )?;
        let rows = stmt
            .query_map([execution_id], map_timeline_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Lists all unified timeline events for a single run ordered by monotonic sequence (`N207`).
    pub fn list_timeline_events_for_run(
        &self,
        run_id: &str,
    ) -> Result<Vec<TimelineEventRecord>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT e.id, e.execution_id, e.run_id, e.project_id, e.agent_id,
                    e.agent_label_at_event, e.sequence, e.event_kind, e.occurred_at,
                    e.input_tokens, e.output_tokens, e.summary, e.payload_json,
                    e.identifiers_text, i.current_label
             FROM execution_timeline_events e
             LEFT JOIN agent_identities i ON i.agent_id = e.agent_id
             WHERE e.run_id = ?1
             ORDER BY e.sequence ASC, e.id ASC",
        )?;
        let rows = stmt
            .query_map([run_id], map_timeline_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Lists unified timeline events for a project strictly after `after_id` (used by the
    /// incremental FTS5 history indexer and failure-pattern aggregator).
    pub fn list_timeline_events_after(
        &self,
        after_id: i64,
        limit: usize,
    ) -> Result<Vec<TimelineEventRecord>, Error> {
        let db = self.connection()?;
        let mut stmt = db.prepare(
            "SELECT e.id, e.execution_id, e.run_id, e.project_id, e.agent_id,
                    e.agent_label_at_event, e.sequence, e.event_kind, e.occurred_at,
                    e.input_tokens, e.output_tokens, e.summary, e.payload_json,
                    e.identifiers_text, i.current_label
             FROM execution_timeline_events e
             LEFT JOIN agent_identities i ON i.agent_id = e.agent_id
             WHERE e.id > ?1
             ORDER BY e.id ASC
             LIMIT ?2",
        )?;
        let limit_i64 = i64::try_from(limit.max(1)).unwrap_or(i64::MAX);
        let rows = stmt
            .query_map(params![after_id, limit_i64], map_timeline_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }
}
