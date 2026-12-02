//! Single batched audit writer over `ikore.db` (`E8`, `SS-R16`, `4c`).

use ikore_sky::search::SearchQueryType;
use rusqlite::Connection;

use crate::persistence_service::PersistenceServiceError;

/// One local Sky audit row queued for the single batched `ikore.db` writer (`E8`, `SS-R16`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditBatchRecord {
    pub project_id: String,
    pub execution_id: String,
    pub query_index: usize,
    pub query_type: SearchQueryType,
    pub head_oid: String,
    pub model_digest: String,
}

/// Test/telemetry observer invoked once per committed SQLite batch transaction (`E8`).
pub trait BatchCommitObserver {
    fn on_batch_committed(&mut self, rows_in_batch: usize);
}

/// Persists queued Sky audit rows into `ikore.db` in batches of at most `flush_rows`,
/// committing each batch in one SQLite transaction and notifying `observer` (`E8`).
pub fn flush_audit_batch_writer(
    _conn: &mut Connection,
    _records: &[AuditBatchRecord],
    _flush_rows: usize,
    _observer: &mut dyn BatchCommitObserver,
) -> Result<(), PersistenceServiceError> {
    todo!("sky:4c")
}
