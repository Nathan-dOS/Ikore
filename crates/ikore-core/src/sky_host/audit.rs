//! Single batched audit writer over `ikore.db` (`E8`, `SS-R16`, `4c`).

use ikore_sky::search::SearchQueryType;
use rusqlite::{Connection, TransactionBehavior, params};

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
    conn: &mut Connection,
    records: &[AuditBatchRecord],
    flush_rows: usize,
    observer: &mut dyn BatchCommitObserver,
) -> Result<(), PersistenceServiceError> {
    if flush_rows == 0 {
        return Err(PersistenceServiceError::Validation(
            "Sky audit batch size must be positive.".to_owned(),
        ));
    }
    for batch in records.chunks(flush_rows) {
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut insert = transaction.prepare_cached(
                "INSERT INTO sky_search_traces(project_id, execution_id, query_index,
                                               query_type, head_oid, model_digest)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for record in batch {
                insert.execute(params![
                    record.project_id,
                    record.execution_id,
                    record.query_index,
                    query_type_name(record.query_type),
                    record.head_oid,
                    record.model_digest,
                ])?;
            }
        }
        transaction.commit()?;
        observer.on_batch_committed(batch.len());
    }
    Ok(())
}

fn query_type_name(query_type: SearchQueryType) -> &'static str {
    match query_type {
        SearchQueryType::Project => "project",
        SearchQueryType::Feature => "feature",
        SearchQueryType::Stage => "stage",
        SearchQueryType::Kind => "kind",
        SearchQueryType::Language => "language",
        SearchQueryType::Docs => "docs",
        SearchQueryType::Symbol => "symbol",
        SearchQueryType::Path => "path",
        SearchQueryType::Recent => "recent",
    }
}

#[cfg(test)]
mod tests {
    use super::{AuditBatchRecord, BatchCommitObserver, flush_audit_batch_writer};
    use crate::persistence_service::PersistenceServiceError;
    use ikore_sky::search::SearchQueryType;
    use rusqlite::Connection;

    #[derive(Default)]
    struct CommittedBatches(Vec<usize>);

    impl BatchCommitObserver for CommittedBatches {
        fn on_batch_committed(&mut self, rows_in_batch: usize) {
            self.0.push(rows_in_batch);
        }
    }

    fn fixture() -> Connection {
        let connection = Connection::open_in_memory().expect("test database");
        connection
            .execute_batch(
                "PRAGMA foreign_keys = ON;
             CREATE TABLE projects(id TEXT PRIMARY KEY);
             INSERT INTO projects VALUES ('existing-project');",
            )
            .expect("seed project");
        connection
            .execute_batch(include_str!("../../migrations/V80__sky_search_traces.sql"))
            .expect("apply search trace migration");
        connection
    }

    fn record(index: usize, project_id: &str) -> AuditBatchRecord {
        AuditBatchRecord {
            project_id: project_id.to_owned(),
            execution_id: "execution".to_owned(),
            query_index: index,
            query_type: SearchQueryType::Docs,
            head_oid: "test-head".to_owned(),
            model_digest: "test-digest".to_owned(),
        }
    }

    #[test]
    fn empty_batch_is_a_noop_and_zero_batch_size_returns_validation_error() {
        let mut conn = fixture();
        let mut batches = CommittedBatches::default();
        assert!(matches!(
            flush_audit_batch_writer(&mut conn, &[], 0, &mut batches),
            Err(PersistenceServiceError::Validation(_))
        ));
        flush_audit_batch_writer(&mut conn, &[], 4, &mut batches).expect("empty flush");
        assert!(batches.0.is_empty());
    }

    #[test]
    fn failing_batch_rolls_back_all_its_rows_without_notifying_observer() {
        let mut conn = fixture();
        let mut batches = CommittedBatches::default();
        let records = [
            record(0, "existing-project"),
            record(1, "existing-project"),
            record(2, "existing-project"),
            record(3, "missing-project"),
        ];
        assert!(flush_audit_batch_writer(&mut conn, &records, 2, &mut batches).is_err());
        assert_eq!(batches.0, vec![2]);
        let rows = conn
            .query_row(
                "SELECT group_concat(query_index) FROM (
                 SELECT query_index FROM sky_search_traces ORDER BY query_index
             )",
                [],
                |row| row.get::<_, String>(0),
            )
            .expect("read durable rows");
        assert_eq!(rows, "0,1");
    }

    #[test]
    fn traces_accept_multiple_sources_and_reject_invalid_json() {
        let mut conn = fixture();
        let mut observer = CommittedBatches::default();
        flush_audit_batch_writer(
            &mut conn,
            &[record(0, "existing-project")],
            1,
            &mut observer,
        )
        .expect("persist trace");
        let count: i64 = conn.query_row(
            "UPDATE sky_search_traces SET sources_json = ?1 RETURNING json_array_length(sources_json)",
            [r#"[{"project":"other-project"},{"nebula":"docs"}]"#],
            |row| row.get(0),
        ).expect("set distinct sources");
        assert_eq!(count, 2);
        assert!(
            conn.execute("UPDATE sky_search_traces SET sources_json = 'invalid'", [])
                .is_err()
        );
    }
}
