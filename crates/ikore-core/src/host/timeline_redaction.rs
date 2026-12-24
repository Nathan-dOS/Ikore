//! Redaction of the structured part of a timeline event, field by field (`N207`), and the
//! one-time repair of the rows written before their texts were redacted: those of the timeline,
//! of the two audit tables (`permission_refusal_events`, `cli_subagent_events`) and of the
//! summaries of the agents (`execution_agent_summaries`).
//!
//! The payload used to be redacted after it was serialized. A quote inside a text is written
//! `\"` there, so `API_KEY="value"` had its backslash hidden instead of its value: the value
//! stayed readable and the JSON broke. Every name and text is now redacted as the text it is,
//! before the payload is put together. The other three tables kept the texts of the agents as
//! they came, without any redaction.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use rusqlite::{Connection, OpenFlags, OptionalExtension as _, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::permissions::refusal_texts;
use super::summary::{AgentSummaryV1, kept_reason, kept_summary};
use super::timeline::terminal_payload;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};
use crate::secret_redactor;

/// What stands where a whole value was hidden.
const HIDDEN: &str = "<REDACTED_SECRET:SENSITIVE_VARIABLE_1>";
/// Names of fields whose rule is kept.
const KNOWN_NAMES: usize = 256;

fn redact(text: &str) -> Result<String, String> {
    Ok(secret_redactor::redact_secrets(text)?.text)
}

/// A text redacted as the text it is, and left out when the redaction cannot work through it, so
/// its row is still written and nothing of the original goes with it.
pub(super) fn redact_or_omit(text: &str) -> String {
    redact(text).unwrap_or_else(|_| secret_redactor::OMITTED_CONTENT.to_owned())
}

/// A name of a field, redacted, and whether the name alone says its value is a secret, by the
/// rule that finds `password=…` in a line. The payloads of the app use the same few names, so
/// each is worked out once.
fn name_rule(name: &str) -> Result<(String, bool), String> {
    static KNOWN: LazyLock<Mutex<HashMap<String, (String, bool)>>> = LazyLock::new(Mutex::default);
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(rule) = known().get(name) {
        return Ok(rule.clone());
    }
    let secret = secret_redactor::redact_secrets(&format!("{name}=value"))?.count > 0;
    let rule = (redact(name)?, secret);
    let mut known = known();
    // Bounded: a payload with names of its own is worked out each time.
    if known.len() < KNOWN_NAMES {
        known.insert(name.to_owned(), rule.clone());
    }
    Ok(rule)
}

/// Redacts every name and every text of a payload, keeping it the JSON it was.
pub(super) fn redact_value(value: &mut Value) -> Result<(), String> {
    match value {
        Value::String(text) => *text = redact(text)?,
        Value::Array(items) => {
            for item in items {
                redact_value(item)?;
            }
        }
        Value::Object(fields) => {
            let mut clean = Map::new();
            for (name, mut item) in std::mem::take(fields) {
                let (name, secret) = name_rule(&name)?;
                if secret && !item.is_null() {
                    item = Value::String(HIDDEN.into());
                } else {
                    redact_value(&mut item)?;
                }
                clean.insert(name, item);
            }
            *fields = clean;
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
    Ok(())
}

/// A table whose older rows are repaired once. Each has its own mark of how far its repair
/// went: the timeline was repaired by an earlier version, and its mark already says done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Repair {
    Timeline,
    Refusals,
    Subagents,
    Summaries,
}

impl Repair {
    const ALL: [Self; 4] = [
        Self::Timeline,
        Self::Refusals,
        Self::Subagents,
        Self::Summaries,
    ];

    /// Where `runtime_settings` keeps how far this repair went.
    const fn key(self) -> &'static str {
        match self {
            Self::Timeline => "repair.timeline_redaction.v1",
            Self::Refusals => "repair.permission_refusal_redaction.v1",
            Self::Subagents => "repair.cli_subagent_redaction.v1",
            Self::Summaries => "repair.agent_summary_redaction.v1",
        }
    }

    const fn table(self) -> &'static str {
        match self {
            Self::Timeline => "execution_timeline_events",
            Self::Refusals => "permission_refusal_events",
            Self::Subagents => "cli_subagent_events",
            Self::Summaries => "execution_agent_summaries",
        }
    }

    /// The rows after an id, at most so many: the id, then the texts `repair_row` reads.
    const fn select(self) -> &'static str {
        match self {
            Self::Timeline => {
                "SELECT id, run_id, payload_json FROM execution_timeline_events
                  WHERE id > ?1 ORDER BY id LIMIT ?2"
            }
            Self::Refusals => {
                "SELECT id, action, agent_label, display_text FROM permission_refusal_events
                  WHERE id > ?1 ORDER BY id LIMIT ?2"
            }
            Self::Subagents => {
                "SELECT id, subagent_name, task_summary FROM cli_subagent_events
                  WHERE id > ?1 ORDER BY id LIMIT ?2"
            }
            Self::Summaries => {
                "SELECT id, action, where_target, next_step, display_line,
                        IFNULL(invalid_reason, ''), agent_label
                   FROM execution_agent_summaries WHERE id > ?1 ORDER BY id LIMIT ?2"
            }
        }
    }
}

/// How far a repair of the older rows went.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Progress {
    cursor: i64,
    changed: u64,
    done: bool,
    /// Rows changed, and the database still has to be compacted.
    compaction: bool,
}

fn progress_of(db: &Connection, repair: Repair) -> Result<Progress, Error> {
    let kept: Option<String> = db
        .query_row(
            "SELECT value FROM runtime_settings WHERE key = ?1",
            [repair.key()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(kept
        .and_then(|kept| serde_json::from_str(&kept).ok())
        .unwrap_or_default())
}

/// What an older row should hold, when it is not what it holds. A row the redaction cannot work
/// through is withheld, so one of them never stops the repair.
fn repaired_payload(db: &Connection, run_id: &str, payload: &str) -> Result<Option<String>, Error> {
    match redacted_row(db, run_id, payload) {
        Err(Error::Validation(_)) => Ok(Some(serialize(&withheld(payload))?)),
        other => other,
    }
}

fn redacted_row(db: &Connection, run_id: &str, payload: &str) -> Result<Option<String>, Error> {
    let mut value = match serde_json::from_str::<Value>(payload) {
        Ok(value) => {
            let mut clean = value.clone();
            redact_value(&mut clean).map_err(Error::Validation)?;
            if clean == value {
                return Ok(None);
            }
            return Ok(Some(serialize(&clean)?));
        }
        // Broken by the old redaction: a frame of a CLI is built again from what the terminal
        // kept of it, already clean; what cannot be is withheld.
        Err(_) => match rebuilt_frame(db, run_id, payload)? {
            Some(value) => value,
            None => withheld(payload),
        },
    };
    redact_value(&mut value).map_err(Error::Validation)?;
    Ok(Some(serialize(&value)?))
}

fn serialize(value: &Value) -> Result<String, Error> {
    serde_json::to_string(value)
        .map_err(|error| Error::Validation(format!("unwritable payload: {error}")))
}

/// The text of a field of a payload that no longer parses. The names are written in order, so
/// the last occurrence is the field and not something quoted before it.
fn broken_field<'a>(payload: &'a str, name: &str) -> Option<&'a str> {
    payload
        .rsplit_once(&format!("\"{name}\":\""))?
        .1
        .split_once('"')
        .map(|(value, _)| value)
}

fn rebuilt_frame(db: &Connection, run_id: &str, payload: &str) -> Result<Option<Value>, Error> {
    let Some(id) = broken_field(payload, "terminalEventId") else {
        return Ok(None);
    };
    let frame = db
        .query_row(
            "SELECT kind, stream, content, detail_json FROM terminal_events
              WHERE id = ?1 AND run_id = ?2",
            params![id, run_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?;
    Ok(frame.map(|(kind, stream, content, detail)| {
        let detail = detail
            .and_then(|detail| serde_json::from_str::<Value>(&detail).ok())
            .unwrap_or(Value::Null);
        terminal_payload(id, &kind, stream.as_deref(), &content, &detail).0
    }))
}

/// What is left of a payload that cannot be read nor rebuilt.
fn withheld(payload: &str) -> Value {
    let mut value = json!({ "withheld": "redaction_repair" });
    if let Some(source) = broken_field(payload, "source") {
        value["source"] = Value::String(source.to_owned());
    }
    value
}

/// The rows after `cursor`, at most `batch` of them: the id and the texts of each.
fn rows_after(
    db: &Connection,
    repair: Repair,
    cursor: i64,
    batch: usize,
) -> Result<Vec<(i64, Vec<String>)>, Error> {
    let mut statement = db.prepare(repair.select())?;
    let last = statement.column_count();
    Ok(statement
        .query_map(
            params![cursor, i64::try_from(batch).unwrap_or(i64::MAX)],
            |row| {
                let texts = (1..last).map(|column| row.get(column));
                Ok((row.get(0)?, texts.collect::<Result<Vec<String>, _>>()?))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?)
}

/// Whether a row holds what the repair changes, changing it when `write` says so.
fn repair_row(
    db: &Connection,
    repair: Repair,
    id: i64,
    texts: &[String],
    write: bool,
) -> Result<bool, Error> {
    match (repair, texts) {
        (Repair::Timeline, [run_id, payload]) => {
            let Some(payload) = repaired_payload(db, run_id, payload)? else {
                return Ok(false);
            };
            if write {
                db.execute(
                    "UPDATE execution_timeline_events SET payload_json = ?2 WHERE id = ?1",
                    params![id, payload],
                )?;
            }
        }
        (Repair::Refusals, [first, label, line]) => {
            let (action, display_text) = refusal_texts(first, label);
            if action == *first && display_text == *line {
                return Ok(false);
            }
            if write {
                db.execute(
                    "UPDATE permission_refusal_events SET action = ?2, display_text = ?3
                      WHERE id = ?1",
                    params![id, action, display_text],
                )?;
            }
        }
        (Repair::Subagents, [first, second]) => {
            let (name, task) = (redact_or_omit(first), redact_or_omit(second));
            if name == *first && task == *second {
                return Ok(false);
            }
            if write {
                db.execute(
                    "UPDATE cli_subagent_events SET subagent_name = ?2, task_summary = ?3
                      WHERE id = ?1",
                    params![id, name, task],
                )?;
            }
        }
        (Repair::Summaries, [action, place, next_step, line, reason, label]) => {
            let (kept, kept_line) = kept_summary(
                &AgentSummaryV1 {
                    action: action.clone(),
                    where_target: place.clone(),
                    next_step: next_step.clone(),
                },
                label,
            );
            // A refused output has empty fields and no line.
            let kept_line = if line.is_empty() {
                String::new()
            } else {
                kept_line
            };
            let kept_why = kept_reason(reason);
            if kept.action == *action
                && kept.where_target == *place
                && kept.next_step == *next_step
                && kept_line == *line
                && kept_why == *reason
            {
                return Ok(false);
            }
            if write {
                db.execute(
                    "UPDATE execution_agent_summaries
                        SET action = ?2, where_target = ?3, next_step = ?4, display_line = ?5,
                            invalid_reason = CASE WHEN invalid_reason IS NULL THEN NULL ELSE ?6 END
                      WHERE id = ?1",
                    params![
                        id,
                        kept.action,
                        kept.where_target,
                        kept.next_step,
                        kept_line,
                        kept_why
                    ],
                )?;
            }
        }
        _ => {
            return Err(Error::Validation(
                "A redaction repair read the wrong columns.".into(),
            ));
        }
    }
    Ok(true)
}

/// Repairs the rows after `cursor`, at most `batch` of them, inside the caller's transaction.
/// Returns the last id seen and how many rows changed; `None` when there is none left.
fn repair_rows(
    db: &Connection,
    repair: Repair,
    cursor: i64,
    batch: usize,
) -> Result<Option<(i64, u64)>, Error> {
    let rows = rows_after(db, repair, cursor, batch)?;
    let Some(last) = rows.last().map(|row| row.0) else {
        return Ok(None);
    };
    let mut changed = 0;
    for (id, texts) in rows {
        if repair_row(db, repair, id, &texts, true)? {
            changed += 1;
        }
    }
    Ok(Some((last, changed)))
}

fn has_table(db: &Connection, repair: Repair) -> Result<bool, Error> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [repair.table()],
        |row| row.get(0),
    )?)
}

/// Whether a snapshot holds a row the repair would change. Read only.
fn needs_repair(path: &Path, repair: Repair) -> Result<bool, Error> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if !has_table(&db, repair)? {
        return Ok(false);
    }
    let mut cursor = 0;
    loop {
        let rows = rows_after(&db, repair, cursor, 500)?;
        let Some(last) = rows.last().map(|row| row.0) else {
            return Ok(false);
        };
        for (id, texts) in rows {
            if repair_row(&db, repair, id, &texts, false)? {
                return Ok(true);
            }
        }
        cursor = last;
    }
}

/// Repairs a recovery snapshot on a copy, and puts the copy in its place only once it is sound.
fn repair_snapshot(path: &Path, repair: Repair) -> Result<(), Error> {
    if !needs_repair(path, repair)? {
        return Ok(());
    }
    let directory = path.parent().unwrap_or_else(|| Path::new("."));
    let copy = tempfile::Builder::new()
        .prefix(".repair-")
        .suffix(".db")
        .tempfile_in(directory)?
        .into_temp_path();
    fs::remove_file(&copy)?;
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?
        .execute("VACUUM INTO ?1", [copy.to_string_lossy().as_ref()])?;
    {
        let mut db = Connection::open(&copy)?;
        db.pragma_update(None, "secure_delete", "ON")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut cursor = 0;
        while let Some((last, _)) = repair_rows(&tx, repair, cursor, 500)? {
            cursor = last;
        }
        tx.commit()?;
        db.execute_batch("VACUUM")?;
        let integrity: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if integrity != "ok" {
            return Err(Error::Validation(format!(
                "The repaired snapshot failed its integrity check: {integrity}"
            )));
        }
    }
    copy.persist(path).map_err(|error| Error::Io(error.error))?;
    // A log or index left beside the old file belongs to it, and must not be applied to the new
    // one.
    for suffix in ["-wal", "-shm"] {
        let mut beside = path.as_os_str().to_owned();
        beside.push(suffix);
        match fs::remove_file(beside) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}

/// The recovery snapshots the app wrote beside its database.
fn snapshots(directory: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && crate::app_names::is_snapshot_name(&entry.file_name().to_string_lossy())
        {
            found.push(entry.path());
        }
    }
    Ok(found)
}

impl PersistenceService {
    /// One bounded step of the repair of the rows written before their texts were redacted: the
    /// events of the timeline, the two audit tables and the summaries of the agents. `true` while
    /// there is more to do; once done it only reads settings.
    ///
    /// When rows changed, the recovery snapshots lose the old text too, and so does the search
    /// cache of the timeline, which is rebuilt. The pages of the database are compacted at the
    /// next opening.
    pub(crate) fn step_redaction_repair(&self, batch: usize) -> Result<bool, Error> {
        let mut db = self.connection()?;
        for repair in Repair::ALL {
            let mut progress = progress_of(&db, repair)?;
            if progress.done {
                continue;
            }
            // Overwritten content is zeroed, so the old text does not linger in freed pages.
            db.pragma_update(None, "secure_delete", "ON")?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some((cursor, changed)) =
                repair_rows(&tx, repair, progress.cursor, batch.max(1))?
            {
                progress.cursor = cursor;
                progress.changed += changed;
                save(&tx, repair, &progress)?;
                tx.commit()?;
                return Ok(true);
            }
            tx.commit()?;
            if progress.changed > 0 {
                // The search cache holds events of the timeline and nothing of the other tables.
                if repair == Repair::Timeline {
                    self.delete_history_fts_cache()?;
                }
                self.repair_snapshots(repair)?;
                progress.compaction = true;
            }
            progress.done = true;
            save(&db, repair, &progress)?;
        }
        Ok(false)
    }

    /// Rewrites the database and empties its log after a repair, so no page keeps the old text.
    /// Called while the app opens, before anything else writes: it needs the database alone.
    pub(crate) fn compact_after_redaction_repair(&self) -> Result<(), Error> {
        let db = self.connection()?;
        let mut waiting = Vec::new();
        for repair in Repair::ALL {
            let progress = progress_of(&db, repair)?;
            if progress.compaction {
                waiting.push((repair, progress));
            }
        }
        if waiting.is_empty() {
            return Ok(());
        }
        db.execute_batch("VACUUM")?;
        let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        if busy == 0 {
            for (repair, mut progress) in waiting {
                progress.compaction = false;
                save(&db, repair, &progress)?;
            }
        }
        Ok(())
    }

    fn repair_snapshots(&self, repair: Repair) -> Result<(), Error> {
        let directory = self
            .database_path()
            .parent()
            .ok_or_else(|| Error::Validation("The database has no folder.".into()))?;
        for snapshot in snapshots(directory)? {
            // One damaged snapshot must not keep the others from being cleaned.
            if let Err(error) = repair_snapshot(&snapshot, repair) {
                eprintln!("a recovery snapshot was not cleaned: {error}");
            }
        }
        Ok(())
    }
}

fn save(db: &Connection, repair: Repair, progress: &Progress) -> Result<(), Error> {
    let value = serde_json::to_string(progress)
        .map_err(|error| Error::Validation(format!("unwritable progress: {error}")))?;
    db.execute(
        "INSERT INTO runtime_settings(key, value, updated_at)
         VALUES(?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT(key) DO UPDATE SET value = ?2, updated_at = excluded.updated_at",
        params![repair.key(), value],
    )?;
    Ok(())
}
