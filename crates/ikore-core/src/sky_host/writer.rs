//! The single batched writer of Sky tool uses into `ikore.db` (`E8`, `SS-R16`, `ADR-043`, `4-Q46`).
//!
//! Tools submit one record per call. The writer keeps them in a bounded channel of 4,096 items
//! and blocks the caller when it is full (back-pressure, never a drop). A worker writes a batch
//! every 200 ms or 256 records, whichever comes first, in one `IMMEDIATE` transaction holding
//! the capability uses and the full search traces of the same calls. `flush` waits until
//! everything queued before it is stored; the host calls it on pause, step end, and shutdown.
//! Records of a project the database does not know are skipped, never an error.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ikore_sky::events::SkyEventEnvelope;
use ikore_sky::tools::{ToolUseOutcome, ToolUseRecord, ToolUseSink};
use rusqlite::{Connection, TransactionBehavior, params};

use super::audit::insert_search_traces;
use super::events::emit_sky_events_and_docs_stale_in_tx;
use crate::persistence_service::PersistenceServiceError;

/// `sky.writer.flush_ms`, `sky.writer.flush_rows`, and the channel capacity of `E8`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriterSettings {
    pub flush_interval: Duration,
    pub flush_rows: usize,
    pub capacity: usize,
}

impl Default for WriterSettings {
    fn default() -> Self {
        Self {
            flush_interval: Duration::from_millis(200),
            flush_rows: 256,
            capacity: 4_096,
        }
    }
}

enum Message {
    Record(Box<ToolUseRecord>),
    GenerationEvents(
        Vec<SkyEventEnvelope>,
        SyncSender<Result<(), PersistenceServiceError>>,
    ),
    Flush(SyncSender<()>),
    Stop,
}

/// Handle of the running writer.
pub struct SkyAuditWriter {
    sender: SyncSender<Message>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for SkyAuditWriter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SkyAuditWriter")
            .finish_non_exhaustive()
    }
}

fn open(db_path: &PathBuf) -> rusqlite::Result<Connection> {
    let connection = ikore_terminal::history::open(db_path)?;
    connection.pragma_update(None, "foreign_keys", "ON")?;
    connection.busy_timeout(Duration::from_secs(5))?;
    Ok(connection)
}

/// Writes one batch in a single transaction (`E8`, `4-Q46`).
pub(crate) fn write_batch(
    connection: &mut Connection,
    records: &[ToolUseRecord],
    envelopes: &[SkyEventEnvelope],
) -> Result<(), PersistenceServiceError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let now = chrono::Utc::now().to_rfc3339();
    let mut traces = Vec::new();
    {
        let mut known = transaction.prepare_cached("SELECT 1 FROM projects WHERE id = ?1")?;
        let mut insert = transaction.prepare_cached(
            "INSERT INTO capability_uses(id, project_id, subject, capability, grant_id, outcome,
                                         reason, status, arguments_json, result_bytes,
                                         duration_ms, error, used_at)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7, NULL, NULL, NULL, NULL, ?8)",
        )?;
        for record in records {
            if !known.exists([&record.project_id])? {
                continue;
            }
            let (outcome, reason, status) = match record.outcome {
                ToolUseOutcome::Allowed => ("allowed", None, Some("completed")),
                ToolUseOutcome::Refused(code) => ("refused", Some(code.as_str()), None),
            };
            let capabilities = if record.capabilities.is_empty() {
                vec![format!("mcp:ikore/{}", record.tool)]
            } else {
                record.capabilities.clone()
            };
            for capability in capabilities {
                insert.execute(params![
                    uuid::Uuid::new_v4().to_string(),
                    record.project_id,
                    format!("sky-executor:{}", record.executor_id),
                    capability,
                    outcome,
                    reason,
                    status,
                    now,
                ])?;
            }
            traces.extend(record.traces.iter().cloned());
        }
    }
    insert_search_traces(&transaction, &traces)?;
    for envelope in envelopes {
        emit_sky_events_and_docs_stale_in_tx(&transaction, envelope)?;
    }
    transaction.commit()?;
    Ok(())
}

fn run(db_path: PathBuf, settings: WriterSettings, inbox: Receiver<Message>) {
    let mut connection = open(&db_path).ok();
    let mut pending: Vec<ToolUseRecord> = Vec::new();
    let mut deadline = Instant::now() + settings.flush_interval;
    let mut store = |pending: &mut Vec<ToolUseRecord>, envelopes: &[SkyEventEnvelope]| {
        if pending.is_empty() && envelopes.is_empty() {
            return Ok(());
        }
        let result = (|| {
            if connection.is_none() {
                connection = Some(open(&db_path)?);
            }
            let db = connection.as_mut().expect("writer connection");
            write_batch(db, pending, envelopes)
        })();
        // The in-memory balance stays authoritative for dropped audit rows. A failed event write
        // is returned to the publisher, which leaves the index generation available for recovery.
        pending.clear();
        result
    };
    loop {
        let wait = deadline.saturating_duration_since(Instant::now());
        match inbox.recv_timeout(wait) {
            Ok(Message::Record(record)) => {
                pending.push(*record);
                if pending.len() >= settings.flush_rows {
                    let _ = store(&mut pending, &[]);
                    deadline = Instant::now() + settings.flush_interval;
                }
            }
            Ok(Message::GenerationEvents(envelopes, done)) => {
                let _ = done.send(store(&mut pending, &envelopes));
                deadline = Instant::now() + settings.flush_interval;
            }
            Ok(Message::Flush(done)) => {
                let _ = store(&mut pending, &[]);
                let _ = done.send(());
                deadline = Instant::now() + settings.flush_interval;
            }
            Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => {
                let _ = store(&mut pending, &[]);
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                let _ = store(&mut pending, &[]);
                deadline = Instant::now() + settings.flush_interval;
            }
        }
    }
}

impl SkyAuditWriter {
    /// Returns only after the envelopes commit. The index can retire its predecessor afterwards.
    pub fn write_generation_events(
        &self,
        envelopes: Vec<SkyEventEnvelope>,
    ) -> Result<(), PersistenceServiceError> {
        if envelopes.is_empty() {
            return Ok(());
        }
        let (done, result) = mpsc::sync_channel(0);
        let disconnected =
            || PersistenceServiceError::Runtime("The Sky writer is unavailable.".into());
        self.sender
            .send(Message::GenerationEvents(envelopes, done))
            .map_err(|_| disconnected())?;
        result.recv().map_err(|_| disconnected())?
    }

    /// Starts the worker over the database at `db_path`.
    pub fn start(db_path: PathBuf, settings: WriterSettings) -> std::io::Result<Self> {
        let (sender, inbox) = mpsc::sync_channel(settings.capacity.max(1));
        let worker = std::thread::Builder::new()
            .name("sky-audit-writer".to_owned())
            .spawn(move || run(db_path, settings, inbox))?;
        Ok(Self {
            sender,
            worker: Mutex::new(Some(worker)),
        })
    }

    /// Waits until every record submitted before this call is stored (`E8`).
    pub fn flush(&self) {
        let (done, wait) = mpsc::sync_channel(1);
        if self.sender.send(Message::Flush(done)).is_ok() {
            let _ = wait.recv();
        }
    }

    /// Stores what is queued and stops the worker; later submissions are dropped silently.
    pub fn shutdown(&self) {
        let _ = self.sender.send(Message::Stop);
        if let Some(worker) = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = worker.join();
        }
    }
}

impl Drop for SkyAuditWriter {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl ToolUseSink for SkyAuditWriter {
    fn submit(&self, record: ToolUseRecord) {
        let _ = self.sender.send(Message::Record(Box::new(record)));
    }
}

#[cfg(test)]
mod tests {
    use ikore_sky::search::{
        HostSearchContext, SearchQuery, SearchTraceRecord, build_search_trace,
    };
    use ikore_sky::tools::ToolErrorCode;

    use super::*;
    use crate::persistence_service::{CreateProjectRequest, PersistenceService};

    fn trace(project: &str, index: usize) -> SearchTraceRecord {
        build_search_trace(
            &HostSearchContext {
                project_id: project.to_owned(),
                branch_ref: "main".to_owned(),
                head_oid: "head".to_owned(),
                execution_id: "exec-1".to_owned(),
                active_feature_constellation: None,
                required_context_paths: Vec::new(),
                active_stage_role: None,
                stage_allowed_kinds: None,
            },
            index,
            &SearchQuery::Path {
                path: "src".to_owned(),
            },
            "",
            None,
        )
    }

    fn record(project: &str, outcome: ToolUseOutcome, traces: usize) -> ToolUseRecord {
        ToolUseRecord {
            project_id: project.to_owned(),
            execution_id: "exec-1".to_owned(),
            executor_id: "cli".to_owned(),
            tool: "search".to_owned(),
            capabilities: vec!["mcp:ikore/search:path".to_owned()],
            outcome,
            traces: (0..traces).map(|index| trace(project, index)).collect(),
        }
    }

    #[test]
    fn uses_and_traces_land_together_on_flush_and_unknown_projects_are_skipped() {
        let data = tempfile::tempdir().expect("data");
        let service = PersistenceService::initialize(data.path()).expect("db");
        let workspace = tempfile::tempdir().expect("workspace");
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Sky writer".to_owned()),
            })
            .expect("project")
            .project
            .id;
        let writer = SkyAuditWriter::start(
            data.path().join(crate::app_names::DATABASE_FILE_NAME),
            WriterSettings {
                flush_interval: Duration::from_secs(3_600),
                ..WriterSettings::default()
            },
        )
        .expect("writer");
        writer.submit(record(&project, ToolUseOutcome::Allowed, 2));
        writer.submit(record(
            &project,
            ToolUseOutcome::Refused(ToolErrorCode::SkyBusy),
            0,
        ));
        writer.submit(record("no-such-project", ToolUseOutcome::Allowed, 1));
        let db = service.connection().expect("connection");
        let count = |sql: &str| -> i64 { db.query_row(sql, [], |row| row.get(0)).expect("count") };
        assert_eq!(
            count("SELECT COUNT(*) FROM capability_uses"),
            0,
            "nothing before flush"
        );
        writer.flush();
        assert_eq!(count("SELECT COUNT(*) FROM capability_uses"), 2);
        assert_eq!(count("SELECT COUNT(*) FROM sky_search_traces"), 2);
        assert_eq!(
            count(
                "SELECT COUNT(*) FROM capability_uses WHERE outcome='refused' AND reason='sky_busy'"
            ),
            1
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM capability_uses WHERE arguments_json IS NOT NULL"),
            0,
            "no query text is stored"
        );
        writer.shutdown();
    }

    #[test]
    fn a_full_batch_is_written_without_waiting_for_the_interval() {
        let data = tempfile::tempdir().expect("data");
        let service = PersistenceService::initialize(data.path()).expect("db");
        let workspace = tempfile::tempdir().expect("workspace");
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Sky writer".to_owned()),
            })
            .expect("project")
            .project
            .id;
        let writer = SkyAuditWriter::start(
            data.path().join(crate::app_names::DATABASE_FILE_NAME),
            WriterSettings {
                flush_interval: Duration::from_secs(3_600),
                flush_rows: 3,
                capacity: 2,
            },
        )
        .expect("writer");
        for _ in 0..3 {
            writer.submit(record(&project, ToolUseOutcome::Allowed, 0));
        }
        let db = service.connection().expect("connection");
        let mut stored = 0_i64;
        for _ in 0..200 {
            stored = db
                .query_row("SELECT COUNT(*) FROM capability_uses", [], |row| row.get(0))
                .expect("count");
            if stored == 3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(stored, 3, "the third record fills the batch");
        writer.shutdown();
    }
}
