//! Redaction of the structured part of a timeline event, field by field (`N207`), and the
//! one-time repair of the rows written before it.
//!
//! The payload used to be redacted after it was serialized. A quote inside a text is written
//! `\"` there, so `API_KEY="value"` had its backslash hidden instead of its value: the value
//! stayed readable and the JSON broke. Every name and text is now redacted as the text it is,
//! before the payload is put together.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use rusqlite::{Connection, OpenFlags, OptionalExtension as _, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::timeline::terminal_payload;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};
use crate::secret_redactor;

/// What stands where a whole value was hidden.
const HIDDEN: &str = "<REDACTED_SECRET:SENSITIVE_VARIABLE_1>";
/// Names of fields whose rule is kept.
const KNOWN_NAMES: usize = 256;
/// Where `runtime_settings` keeps how far the repair went.
const REPAIR_KEY: &str = "repair.timeline_redaction.v1";

fn redact(text: &str) -> Result<String, String> {
    Ok(secret_redactor::redact_secrets(text)?.text)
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

/// How far the repair of the older rows went.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Progress {
    cursor: i64,
    changed: u64,
    done: bool,
    /// Rows changed, and the database still has to be compacted.
    compaction: bool,
}

fn progress_of(db: &Connection) -> Result<Progress, Error> {
    let kept: Option<String> = db
        .query_row(
            "SELECT value FROM runtime_settings WHERE key = ?1",
            [REPAIR_KEY],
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

/// Repairs the rows after `cursor`, at most `batch` of them, inside the caller's transaction.
/// Returns the last id seen and how many rows changed; `None` when there is none left.
fn repair_rows(db: &Connection, cursor: i64, batch: usize) -> Result<Option<(i64, u64)>, Error> {
    let rows = db
        .prepare(
            "SELECT id, run_id, payload_json FROM execution_timeline_events
              WHERE id > ?1 ORDER BY id LIMIT ?2",
        )?
        .query_map(
            params![cursor, i64::try_from(batch).unwrap_or(i64::MAX)],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;
    let Some(last) = rows.last().map(|row| row.0) else {
        return Ok(None);
    };
    let mut changed = 0;
    for (id, run_id, payload) in rows {
        if let Some(clean) = repaired_payload(db, &run_id, &payload)? {
            db.execute(
                "UPDATE execution_timeline_events SET payload_json = ?2 WHERE id = ?1",
                params![id, clean],
            )?;
            changed += 1;
        }
    }
    Ok(Some((last, changed)))
}

fn has_timeline(db: &Connection) -> Result<bool, Error> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master
          WHERE type = 'table' AND name = 'execution_timeline_events')",
        [],
        |row| row.get(0),
    )?)
}

/// Whether a snapshot holds a row the repair would change. Read only.
fn needs_repair(path: &Path) -> Result<bool, Error> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if !has_timeline(&db)? {
        return Ok(false);
    }
    let mut statement = db.prepare("SELECT run_id, payload_json FROM execution_timeline_events")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let run_id: String = row.get(0)?;
        let payload: String = row.get(1)?;
        if repaired_payload(&db, &run_id, &payload)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Repairs a recovery snapshot on a copy, and puts the copy in its place only once it is sound.
fn repair_snapshot(path: &Path) -> Result<(), Error> {
    if !needs_repair(path)? {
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
        while let Some((last, _)) = repair_rows(&tx, cursor, 500)? {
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
    /// One bounded step of the repair of the events written before the payload was redacted
    /// field by field. `true` while there is more to do; once done it only reads a setting.
    ///
    /// When rows changed, the search cache, which is rebuilt, and the recovery snapshots lose
    /// the old text too. The pages of the database are compacted at the next opening.
    pub(crate) fn step_timeline_redaction_repair(&self, batch: usize) -> Result<bool, Error> {
        let mut db = self.connection()?;
        let mut progress = progress_of(&db)?;
        if progress.done {
            return Ok(false);
        }
        // Overwritten content is zeroed, so the old text does not linger in freed pages.
        db.pragma_update(None, "secure_delete", "ON")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((cursor, changed)) = repair_rows(&tx, progress.cursor, batch.max(1))? {
            progress.cursor = cursor;
            progress.changed += changed;
            save(&tx, &progress)?;
            tx.commit()?;
            return Ok(true);
        }
        tx.commit()?;
        if progress.changed > 0 {
            self.delete_history_fts_cache()?;
            self.repair_snapshots()?;
            progress.compaction = true;
        }
        progress.done = true;
        save(&db, &progress)?;
        Ok(false)
    }

    /// Rewrites the database and empties its log after a repair, so no page keeps the old text.
    /// Called while the app opens, before anything else writes: it needs the database alone.
    pub(crate) fn compact_after_redaction_repair(&self) -> Result<(), Error> {
        let db = self.connection()?;
        let mut progress = progress_of(&db)?;
        if !progress.compaction {
            return Ok(());
        }
        db.execute_batch("VACUUM")?;
        let busy: i64 = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
        if busy == 0 {
            progress.compaction = false;
            save(&db, &progress)?;
        }
        Ok(())
    }

    fn repair_snapshots(&self) -> Result<(), Error> {
        let directory = self
            .database_path()
            .parent()
            .ok_or_else(|| Error::Validation("The database has no folder.".into()))?;
        for snapshot in snapshots(directory)? {
            // One damaged snapshot must not keep the others from being cleaned.
            if let Err(error) = repair_snapshot(&snapshot) {
                eprintln!("a recovery snapshot was not cleaned: {error}");
            }
        }
        Ok(())
    }
}

fn save(db: &Connection, progress: &Progress) -> Result<(), Error> {
    let value = serde_json::to_string(progress)
        .map_err(|error| Error::Validation(format!("unwritable progress: {error}")))?;
    db.execute(
        "INSERT INTO runtime_settings(key, value, updated_at)
         VALUES(?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT(key) DO UPDATE SET value = ?2, updated_at = excluded.updated_at",
        params![REPAIR_KEY, value],
    )?;
    Ok(())
}
