//! Separate, rebuildable FTS5 history index ("calm search") (`I44`, `N124`, `N95`, `F28-Q34`).
//!
//! Architecture invariants:
//! - Lives in its OWN SQLite file under `<data_root>/stage_candidates/cache/history-fts5/history-index.sqlite`,
//!   completely separate from `ikore.db` AND completely separate from Sky index databases (`N124`).
//! - Managed as a rebuildable app cache under `stage_candidates/cache/` (`N95`, `F17`).
//! - Uses `FTS5` with `tokenize = "unicode61 tokenchars '_.-/+'"` so code paths (`src/auth/login.rs`),
//!   identifiers (`cargo-test_1`), versions, and branch names stay intact as single tokens (`I44`).
//! - Query input is escaped as quoted FTS5 phrases so `-`, `/`, `.`, and `+` never cause FTS5
//!   syntax errors.
//! - Runs incrementally in batches off the event write path using a stored `cursor_event_id`.
//! - If the cache file is deleted, corrupted, or has an outdated `schema_version`, it either
//!   rebuilds cleanly from `execution_timeline_events` (`rebuild_on_miss = true`) returning
//!   identical results, or reports [`HistorySearchStatus::Rebuilding`] (`rebuild_on_miss = false`).
//! - Every indexed field is passed through `secret_redactor::redact_secrets` defensively so
//!   planted secrets can never appear in the FTS5 database.

use std::fs;
use std::path::PathBuf;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::timeline::{TimelineEventKind, TimelineEventRecord};
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};
use crate::secret_redactor;

/// Subdirectory under `<data_root>/stage_candidates/cache/`.
pub const HISTORY_FTS_CACHE_SUBDIR: &str = "history-fts5";
/// Separate SQLite filename inside `HISTORY_FTS_CACHE_SUBDIR`.
pub const HISTORY_FTS_DB_FILENAME: &str = "history-index.sqlite";
/// Current schema version stored in `meta.schema_version`.
pub const HISTORY_FTS_SCHEMA_VERSION: &str = "1";
/// Default batch size for incremental indexing off the event write path.
pub const DEFAULT_FTS_INDEX_BATCH_SIZE: usize = 200;
/// Bounded batches per supervisor background lane round (`G11`, `I44`, `N124`).
pub const DEFAULT_FTS_SUPERVISOR_MAX_BATCHES: usize = 4;
/// Events indexed per supervisor background batch (`G11`).
pub const DEFAULT_FTS_SUPERVISOR_BATCH_SIZE: usize = 100;
/// Maximum general output bytes indexed per event (error lines are preserved separately).
pub const FTS_OUTPUT_INDEX_MAX_BYTES: usize = 16 * 1024;
/// Maximum extracted error-line bytes indexed per event.
pub const FTS_ERROR_LINES_MAX_BYTES: usize = 8 * 1024;

/// Tokenization DDL preserving `_ . - / +` inside terms (`I44`, `N124`).
const CREATE_HISTORY_FTS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS history_fts USING fts5(
    event_id UNINDEXED,
    execution_id UNINDEXED,
    run_id UNINDEXED,
    project_id UNINDEXED,
    agent_id UNINDEXED,
    agent_label,
    event_kind UNINDEXED,
    occurred_at UNINDEXED,
    prompt_text,
    output_text,
    error_lines,
    artifacts_text,
    developer_reply_text,
    identifiers_text,
    tokenize = "unicode61 tokenchars '_.-/+'"
);
"#;

/// Search options for the calm history FTS5 index (`I44`, `N124`).
#[derive(Debug, Clone)]
pub struct HistorySearchOptions {
    pub project_id: String,
    pub query: String,
    pub agent_id: Option<String>,
    pub event_kinds: Vec<TimelineEventKind>,
    pub limit: usize,
    /// When `true`, a missing/corrupt/outdated cache DB is rebuilt synchronously from
    /// `execution_timeline_events` before returning hits. When `false`, returns
    /// [`HistorySearchStatus::Rebuilding`] so a caller can schedule background rebuild.
    pub rebuild_on_miss: bool,
}

impl HistorySearchOptions {
    #[must_use]
    pub fn new(project_id: impl Into<String>, query: impl Into<String>) -> Self {
        Self {
            project_id: project_id.into(),
            query: query.into(),
            agent_id: None,
            event_kinds: Vec::new(),
            limit: 50,
            rebuild_on_miss: true,
        }
    }
}

/// Availability state returned alongside history search hits (`I44`, `G11`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistorySearchStatus {
    Ready,
    /// Index exists and returned already-indexed matches, while background indexing is still
    /// catching up with newer `execution_timeline_events` (`G11`).
    Partial,
    Rebuilding,
}

/// One hit returned by [`PersistenceService::search_history_fts`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchHit {
    pub event_id: i64,
    pub execution_id: String,
    pub run_id: String,
    pub project_id: String,
    pub agent_id: String,
    pub agent_label: String,
    pub event_kind: TimelineEventKind,
    pub occurred_at: String,
    pub snippet: String,
}

/// Outcome of a calm FTS5 history query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchResult {
    pub status: HistorySearchStatus,
    #[serde(default)]
    pub partial: bool,
    pub rebuilt: bool,
    pub hits: Vec<HistorySearchHit>,
}

/// Report returned by [`PersistenceService::sync_history_fts_incremental`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryFtsSyncReport {
    pub indexed_events: usize,
    pub batches_run: usize,
    pub cursor_event_id: i64,
    pub rebuilt_from_scratch: bool,
}

/// Escapes a user search query into safe quoted FTS5 phrases so characters like `-`, `/`, `.`,
/// and `+` (`src/auth/login.rs`, `cargo-test_1`) are treated as literal token characters rather
/// than FTS5 boolean/column operators (`I44`).
#[must_use]
pub fn build_fts5_phrase_query(raw: &str) -> String {
    let mut terms = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    for ch in raw.chars() {
        match ch {
            '"' => {
                if in_quotes {
                    let trimmed = current.trim();
                    if !trimmed.is_empty() {
                        terms.push(trimmed.to_owned());
                    }
                    current.clear();
                    in_quotes = false;
                } else {
                    if !current.trim().is_empty() {
                        terms.push(current.trim().to_owned());
                        current.clear();
                    }
                    in_quotes = true;
                }
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.trim().is_empty() {
                    terms.push(current.trim().to_owned());
                    current.clear();
                }
            }
            other => current.push(other),
        }
    }
    if !current.trim().is_empty() {
        terms.push(current.trim().to_owned());
    }

    terms
        .into_iter()
        .map(|term| {
            let escaped = term.replace('"', "\"\"");
            format!("\"{escaped}\"")
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// Probes whether the bundled SQLite engine supports `FTS5` with `unicode61 tokenchars '_.-/+'`.
pub fn probe_bundled_fts5_support() -> Result<bool, Error> {
    let conn = Connection::open_in_memory()?;
    conn.execute_batch(CREATE_HISTORY_FTS_SQL)?;
    conn.execute(
        "INSERT INTO history_fts(
            event_id, execution_id, run_id, project_id, agent_id, agent_label,
            event_kind, occurred_at, prompt_text, output_text, error_lines,
            artifacts_text, developer_reply_text, identifiers_text
         ) VALUES (1, 'ex', 'r', 'p', 'a', 'Code', 'file_change', '2026-12-16T00:00:00Z',
                   '', '', '', '', '', 'src/auth/login.rs cargo-test_1')",
        [],
    )?;
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM history_fts WHERE history_fts MATCH ?1",
        [build_fts5_phrase_query("src/auth/login.rs")],
        |r| r.get(0),
    )?;
    Ok(count == 1)
}

#[derive(Default)]
struct IndexedFields {
    prompt_text: String,
    output_text: String,
    error_lines: String,
    artifacts_text: String,
    developer_reply_text: String,
    identifiers_text: String,
}

fn extract_indexed_fields(event: &TimelineEventRecord) -> Result<IndexedFields, Error> {
    let payload: Value = serde_json::from_str(&event.payload_json).unwrap_or(Value::Null);
    let mut fields = IndexedFields {
        identifiers_text: event.identifiers_text.clone(),
        ..IndexedFields::default()
    };

    let raw_content = payload
        .get("content")
        .and_then(Value::as_str)
        .or_else(|| payload.get("text").and_then(Value::as_str))
        .or_else(|| payload.get("prompt").and_then(Value::as_str))
        .unwrap_or(&event.summary);

    match event.kind {
        TimelineEventKind::PromptSent => {
            fields.prompt_text = truncate_utf8(raw_content, FTS_OUTPUT_INDEX_MAX_BYTES);
        }
        TimelineEventKind::Artifact => {
            fields.artifacts_text = truncate_utf8(
                &format!("{}\n{}", event.summary, raw_content),
                FTS_OUTPUT_INDEX_MAX_BYTES,
            );
        }
        TimelineEventKind::DeveloperReply => {
            fields.developer_reply_text = truncate_utf8(
                &format!("{}\n{}", event.summary, raw_content),
                FTS_OUTPUT_INDEX_MAX_BYTES,
            );
        }
        _ => {
            let combined = if raw_content == event.summary {
                event.summary.clone()
            } else {
                format!("{}\n{}", event.summary, raw_content)
            };
            fields.output_text = truncate_utf8(&combined, FTS_OUTPUT_INDEX_MAX_BYTES);
            fields.error_lines = extract_error_lines(&combined, FTS_ERROR_LINES_MAX_BYTES);
        }
    }

    // Also pull structured identifier keys (path/branch/commit) when present in payload JSON.
    for key in ["path", "file", "branch", "commit", "target"] {
        if let Some(val) = payload.get(key).and_then(Value::as_str)
            && !val.trim().is_empty()
            && !fields.identifiers_text.contains(val)
        {
            if !fields.identifiers_text.is_empty() {
                fields.identifiers_text.push(' ');
            }
            fields.identifiers_text.push_str(val.trim());
        }
    }

    // Defensive secret redaction BEFORE inserting into the FTS5 cache (`N207`).
    fields.prompt_text = redact_for_fts(&fields.prompt_text)?;
    fields.output_text = redact_for_fts(&fields.output_text)?;
    fields.error_lines = redact_for_fts(&fields.error_lines)?;
    fields.artifacts_text = redact_for_fts(&fields.artifacts_text)?;
    fields.developer_reply_text = redact_for_fts(&fields.developer_reply_text)?;
    fields.identifiers_text = redact_for_fts(&fields.identifiers_text)?;

    Ok(fields)
}

fn redact_for_fts(text: &str) -> Result<String, Error> {
    if text.is_empty() {
        return Ok(String::new());
    }
    secret_redactor::redact_secrets(text)
        .map(|r| r.text)
        .map_err(Error::Validation)
}

fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn extract_error_lines(text: &str, max_bytes: usize) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        let is_error_line = lower.contains("error")
            || lower.contains("failed")
            || lower.contains("panic")
            || lower.contains("exception")
            || lower.contains("refused")
            || lower.contains("exit code")
            || lower.contains("fatal");
        if is_error_line {
            if !out.is_empty() {
                out.push('\n');
            }
            if out.len() + line.len() > max_bytes {
                let remaining = max_bytes.saturating_sub(out.len());
                out.push_str(&truncate_utf8(line, remaining));
                break;
            }
            out.push_str(line);
        }
    }
    out
}

enum CacheState {
    Ready(Connection, i64),
    NeedsRebuild,
}

impl PersistenceService {
    /// Directory `<data_root>/stage_candidates/cache/history-fts5` holding the separate
    /// rebuildable FTS5 index (`N95`, `N124`, `F28-Q34`).
    pub fn history_fts_cache_dir(&self) -> Result<PathBuf, Error> {
        Ok(self.app_cache_root()?.join(HISTORY_FTS_CACHE_SUBDIR))
    }

    /// Separate SQLite file path `<data_root>/stage_candidates/cache/history-fts5/history-index.sqlite`.
    pub fn history_fts_db_path(&self) -> Result<PathBuf, Error> {
        Ok(self.history_fts_cache_dir()?.join(HISTORY_FTS_DB_FILENAME))
    }

    /// Deletes the rebuildable FTS5 history cache directory (for maintenance or rebuild testing).
    pub fn delete_history_fts_cache(&self) -> Result<(), Error> {
        let _sync_guard = self
            .host()
            .fts_sync_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = self.history_fts_cache_dir()?;
        if dir.try_exists()? {
            fs::remove_dir_all(&dir)?;
        }
        Ok(())
    }

    fn inspect_history_fts_cache(&self) -> Result<CacheState, Error> {
        let path = self.history_fts_db_path()?;
        if !path.try_exists()? {
            return Ok(CacheState::NeedsRebuild);
        }
        let Ok(conn) = Connection::open(&path) else {
            return Ok(CacheState::NeedsRebuild);
        };
        let version: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None);
        if version.as_deref() != Some(HISTORY_FTS_SCHEMA_VERSION) {
            return Ok(CacheState::NeedsRebuild);
        }
        let fts_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='history_fts')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if !fts_exists {
            return Ok(CacheState::NeedsRebuild);
        }
        let cursor: i64 = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'cursor_event_id'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .unwrap_or(None)
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        Ok(CacheState::Ready(conn, cursor))
    }

    fn recreate_history_fts_cache(&self) -> Result<Connection, Error> {
        let dir = self.history_fts_cache_dir()?;
        if dir.try_exists()? {
            fs::remove_dir_all(&dir)?;
        }
        fs::create_dir_all(&dir)?;
        let path = dir.join(HISTORY_FTS_DB_FILENAME);
        let conn = Connection::open(&path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        conn.execute_batch(CREATE_HISTORY_FTS_SQL)?;
        conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('schema_version', ?1)",
            [HISTORY_FTS_SCHEMA_VERSION],
        )?;
        conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('cursor_event_id', '0')",
            [],
        )?;
        Ok(conn)
    }

    fn latest_timeline_event_id(&self) -> Result<i64, Error> {
        let db = self.connection()?;
        let latest: i64 = db.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM execution_timeline_events",
            [],
            |row| row.get(0),
        )?;
        Ok(latest)
    }

    /// Runs one bounded background indexing step for the supervisor (`G11`, `I44`, `N124`).
    ///
    /// Respects host awake/claim state, skips empty timelines when no index exists yet, and
    /// advances at most `max_batches` batches of `batch_size` events per round while persisting
    /// `cursor_event_id` in `meta` after every batch so restarts resume cleanly.
    pub fn step_history_fts_background(
        &self,
        max_batches: usize,
        batch_size: usize,
    ) -> Result<HistoryFtsSyncReport, Error> {
        if !self.host().can_claim() || max_batches == 0 {
            return Ok(HistoryFtsSyncReport {
                indexed_events: 0,
                batches_run: 0,
                cursor_event_id: 0,
                rebuilt_from_scratch: false,
            });
        }
        let latest = self.latest_timeline_event_id()?;
        if latest == 0 {
            return Ok(HistoryFtsSyncReport {
                indexed_events: 0,
                batches_run: 0,
                cursor_event_id: 0,
                rebuilt_from_scratch: false,
            });
        }
        if let CacheState::Ready(_, cursor) = self.inspect_history_fts_cache()?
            && cursor >= latest
        {
            return Ok(HistoryFtsSyncReport {
                indexed_events: 0,
                batches_run: 0,
                cursor_event_id: cursor,
                rebuilt_from_scratch: false,
            });
        }
        self.sync_history_fts_bounded(max_batches, batch_size)
    }

    /// Incrementally indexes new rows from `execution_timeline_events` into the separate FTS5
    /// cache database in batches of `batch_size`, running off the event write path (`I44`, `N124`).
    pub fn sync_history_fts_incremental(
        &self,
        batch_size: usize,
    ) -> Result<HistoryFtsSyncReport, Error> {
        self.sync_history_fts_bounded(usize::MAX, batch_size)
    }

    fn sync_history_fts_bounded(
        &self,
        max_batches: usize,
        batch_size: usize,
    ) -> Result<HistoryFtsSyncReport, Error> {
        let _sync_guard = self
            .host()
            .fts_sync_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = self.history_fts_cache_dir()?;
        let lease = self.cache_use(&dir);
        let batch_size = batch_size.max(1);

        let (mut fts_conn, mut cursor, rebuilt_from_scratch) =
            match self.inspect_history_fts_cache()? {
                CacheState::Ready(conn, cur) => (conn, cur, false),
                CacheState::NeedsRebuild => (self.recreate_history_fts_cache()?, 0, true),
            };
        fts_conn.busy_timeout(std::time::Duration::from_secs(5))?;

        let mut indexed_events = 0usize;
        let mut batches_run = 0usize;
        let mut last_project_id: Option<String> = None;

        while batches_run < max_batches {
            let batch = self.list_timeline_events_after(cursor, batch_size)?;
            if batch.is_empty() {
                break;
            }
            batches_run += 1;
            let tx = fts_conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            {
                let mut insert = tx.prepare_cached(
                    "INSERT INTO history_fts(
                        event_id, execution_id, run_id, project_id, agent_id, agent_label,
                        event_kind, occurred_at, prompt_text, output_text, error_lines,
                        artifacts_text, developer_reply_text, identifiers_text
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                )?;
                for event in &batch {
                    let fields = extract_indexed_fields(event)?;
                    let label = redact_for_fts(&event.agent_label_at_event)?;
                    insert.execute(params![
                        event.id,
                        &event.execution_id,
                        &event.run_id,
                        &event.project_id,
                        event.agent_id.as_str(),
                        label,
                        event.kind.as_str(),
                        &event.occurred_at,
                        fields.prompt_text,
                        fields.output_text,
                        fields.error_lines,
                        fields.artifacts_text,
                        fields.developer_reply_text,
                        fields.identifiers_text,
                    ])?;
                    cursor = event.id;
                    last_project_id = Some(event.project_id.clone());
                    indexed_events += 1;
                }
            }
            tx.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES ('cursor_event_id', ?1)",
                [cursor.to_string()],
            )?;
            tx.commit()?;
            if batch.len() < batch_size {
                break;
            }
        }

        // Register cache directory for LRU accounting (`N95`, `F17`) against an existing project row
        // (`host_owned_files.project_id` has a foreign key to `projects(id)`). Even without a row,
        // `cleanup/cache.rs` still measures and LRU-evicts every child dir under `stage_candidates/cache/`.
        let owning_project: Option<String> = {
            let db = self.connection()?;
            match last_project_id {
                Some(ref pid)
                    if db
                        .query_row("SELECT 1 FROM projects WHERE id = ?1", [pid], |_| Ok(()))
                        .optional()?
                        .is_some() =>
                {
                    Some(pid.clone())
                }
                _ => db
                    .query_row("SELECT id FROM projects LIMIT 1", [], |r| r.get(0))
                    .optional()?,
            }
        };
        if let Some(project_id) = owning_project {
            self.record_owned(
                &project_id,
                "history-fts5",
                "history-index",
                true,
                &dir,
                std::iter::empty(),
            )?;
        }
        drop(lease);

        Ok(HistoryFtsSyncReport {
            indexed_events,
            batches_run,
            cursor_event_id: cursor,
            rebuilt_from_scratch,
        })
    }

    /// Queries the separate FTS5 history cache ("calm search") (`I44`, `N124`, `G11`).
    ///
    /// Automatically phrase-escapes `options.query` so paths (`src/auth/login.rs`) and
    /// hyphenated/underscored identifiers (`cargo-test_1`) match cleanly.
    ///
    /// **Never rebuilds synchronously on the caller's thread (`G11`):**
    /// - If the cache file is missing/corrupt/outdated, wakes the background supervisor and
    ///   returns [`HistorySearchStatus::Rebuilding`] immediately.
    /// - If the cache exists but lags behind the latest `execution_timeline_events.id`, wakes
    ///   the supervisor and returns already-indexed matches marked [`HistorySearchStatus::Partial`]
    ///   (`partial: true`).
    pub fn search_history_fts(
        &self,
        options: &HistorySearchOptions,
    ) -> Result<HistorySearchResult, Error> {
        let match_expr = build_fts5_phrase_query(&options.query);
        if match_expr.is_empty() {
            return Ok(HistorySearchResult {
                status: HistorySearchStatus::Ready,
                partial: false,
                rebuilt: false,
                hits: Vec::new(),
            });
        }

        let dir = self.history_fts_cache_dir()?;
        let lease = self.cache_use(&dir);

        let (conn, cursor) = match self.inspect_history_fts_cache()? {
            CacheState::Ready(conn, cursor) => (conn, cursor),
            CacheState::NeedsRebuild => {
                drop(lease);
                self.wake_scheduler();
                return Ok(HistorySearchResult {
                    status: HistorySearchStatus::Rebuilding,
                    partial: false,
                    rebuilt: false,
                    hits: Vec::new(),
                });
            }
        };

        let latest_event_id = self.latest_timeline_event_id().unwrap_or(cursor);
        let partial = latest_event_id > cursor;
        if partial {
            self.wake_scheduler();
        }
        let result = run_fts_query(&conn, options, &match_expr, partial);
        drop(lease);
        result
    }
}

fn run_fts_query(
    conn: &Connection,
    options: &HistorySearchOptions,
    match_expr: &str,
    partial: bool,
) -> Result<HistorySearchResult, Error> {
    let mut sql = String::from(
        "SELECT event_id, execution_id, run_id, project_id, agent_id, agent_label,
                event_kind, occurred_at,
                snippet(history_fts, -1, '[', ']', '...', 16)
         FROM history_fts
         WHERE history_fts MATCH ?1 AND project_id = ?2",
    );
    let mut params_vec: Vec<rusqlite::types::Value> = vec![
        rusqlite::types::Value::Text(match_expr.to_owned()),
        rusqlite::types::Value::Text(options.project_id.clone()),
    ];

    if let Some(agent_id) = &options.agent_id {
        params_vec.push(rusqlite::types::Value::Text(agent_id.clone()));
        sql.push_str(&format!(" AND agent_id = ?{}", params_vec.len()));
    }
    if !options.event_kinds.is_empty() {
        let mut placeholders = Vec::with_capacity(options.event_kinds.len());
        for kind in &options.event_kinds {
            params_vec.push(rusqlite::types::Value::Text(kind.as_str().to_owned()));
            placeholders.push(format!("?{}", params_vec.len()));
        }
        sql.push_str(&format!(" AND event_kind IN ({})", placeholders.join(", ")));
    }
    params_vec.push(rusqlite::types::Value::Integer(
        i64::try_from(options.limit.max(1)).unwrap_or(50),
    ));
    sql.push_str(&format!(
        " ORDER BY bm25(history_fts), event_id DESC LIMIT ?{}",
        params_vec.len()
    ));

    let mut stmt = conn.prepare(&sql)?;
    let hits = stmt
        .query_map(rusqlite::params_from_iter(params_vec), |row| {
            let kind_raw: String = row.get(6)?;
            Ok(HistorySearchHit {
                event_id: row.get(0)?,
                execution_id: row.get(1)?,
                run_id: row.get(2)?,
                project_id: row.get(3)?,
                agent_id: row.get(4)?,
                agent_label: row.get(5)?,
                event_kind: TimelineEventKind::parse(&kind_raw)
                    .unwrap_or(TimelineEventKind::System),
                occurred_at: row.get(7)?,
                snippet: row.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    Ok(HistorySearchResult {
        status: if partial {
            HistorySearchStatus::Partial
        } else {
            HistorySearchStatus::Ready
        },
        partial,
        rebuilt: false,
        hits,
    })
}
