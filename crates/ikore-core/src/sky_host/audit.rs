//! Single batched audit writer over `ikore.db` (`E8`, `SS-R16`, `4c`).

use ikore_sky::search::{DegradedReason, SearchQueryType, SearchTraceRecord};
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

/// Persists the full search trace rows into `ikore.db` in batches of at most `flush_rows`
/// (`E8`, `SS-R16`, `4-Q46`).
///
/// Every column of `sky_search_traces` is filled and no column holds the query text. The
/// executor project goes in `project_id`, and `sources_json` lists every source consulted. Each
/// batch is one `IMMEDIATE` transaction, and `observer` hears about it only after the commit.
/// A failing row rolls back its whole batch, earlier batches stay, and the observer is not told
/// about the failed one. [`flush_audit_batch_writer`] keeps serving the short rows of `E8`.
pub fn flush_search_trace_writer(
    conn: &mut Connection,
    records: &[SearchTraceRecord],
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
        insert_search_traces(&transaction, batch)?;
        transaction.commit()?;
        observer.on_batch_committed(batch.len());
    }
    Ok(())
}

/// Inserts full trace rows inside a transaction the caller owns, so the `E8` writer can store
/// them in the same transaction as the capability uses of the same calls (`4-Q46`).
pub(crate) fn insert_search_traces(
    transaction: &rusqlite::Transaction<'_>,
    batch: &[SearchTraceRecord],
) -> Result<(), PersistenceServiceError> {
    let mut insert = transaction.prepare_cached(
        "INSERT INTO sky_search_traces(project_id, execution_id, query_index, query_type,
                                           head_oid, model_digest, sources_json, branch_ref,
                                           generation_seq, strategies_json, metrics_json,
                                           parameters_json, seeds_count, expanded_count,
                                           before_cuts, after_cuts, degraded, truncated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                     ?17, ?18)",
    )?;
    for record in batch {
        let encoded = EncodedTrace::new(record)?;
        insert.execute(params![
            record.project_id,
            record.execution_id,
            record.query_index,
            query_type_name(record.query_type),
            record.head_oid,
            record.model_digest,
            encoded.sources,
            record.branch_ref,
            record
                .generation_seq
                .and_then(|sequence| i64::try_from(sequence).ok()),
            encoded.strategies,
            encoded.metrics,
            encoded.parameters,
            record.seeds_count,
            record.expanded_count,
            record.before_cuts,
            record.after_cuts,
            record.degraded.map(degraded_name),
            i64::from(record.truncated),
        ])?;
    }
    Ok(())
}

/// The JSON columns of one trace, serialized before the row is written.
struct EncodedTrace {
    sources: String,
    strategies: String,
    metrics: String,
    parameters: String,
}

impl EncodedTrace {
    fn new(record: &SearchTraceRecord) -> Result<Self, PersistenceServiceError> {
        let encode = |value: Result<String, serde_json::Error>| {
            value.map_err(|_| {
                PersistenceServiceError::Validation("Sky trace could not be encoded.".to_owned())
            })
        };
        Ok(Self {
            sources: encode(serde_json::to_string(&record.sources))?,
            strategies: encode(serde_json::to_string(&record.strategies))?,
            metrics: encode(serde_json::to_string(&record.metrics))?,
            parameters: encode(serde_json::to_string(&record.parameters))?,
        })
    }
}

fn degraded_name(reason: DegradedReason) -> &'static str {
    match reason {
        DegradedReason::EmbeddingsUnavailable => "embeddings_unavailable",
    }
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
    use super::{
        AuditBatchRecord, BatchCommitObserver, flush_audit_batch_writer, flush_search_trace_writer,
    };
    use crate::persistence_service::PersistenceServiceError;
    use ikore_sky::search::{
        DegradedReason, HostSearchContext, ResultOrigin, SearchQuery, SearchQueryType,
        SearchTraceRecord, build_search_trace,
    };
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

    fn trace(index: usize, project_id: &str, probe: &str) -> SearchTraceRecord {
        let context = HostSearchContext {
            project_id: project_id.to_owned(),
            branch_ref: "refs/heads/main".to_owned(),
            head_oid: "head-1".to_owned(),
            execution_id: "execution".to_owned(),
            active_feature_constellation: None,
            required_context_paths: Vec::new(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        };
        build_search_trace(
            &context,
            index,
            &SearchQuery::Project {
                query: probe.to_owned(),
            },
            probe,
            None,
        )
    }

    const PROBE: &str = "TOP_SECRET_QUERY_PROBE_TOKEN";

    #[test]
    fn full_traces_fill_every_column_with_valid_json_and_never_the_query_text() {
        let mut conn = fixture();
        let mut observer = CommittedBatches::default();
        let mut first = trace(0, "existing-project", PROBE);
        first.generation_seq = Some(7);
        first.sources = vec![
            ResultOrigin::project("existing-project"),
            ResultOrigin::project("other-project"),
        ];
        first.strategies = vec!["routed".to_owned(), "hnsw".to_owned(), "bm25".to_owned()];
        first.seeds_count = 3;
        first.expanded_count = 9;
        first.before_cuts = 14;
        first.after_cuts = 5;
        first.truncated = true;
        let mut second = trace(1, "existing-project", PROBE);
        second.degraded = Some(DegradedReason::EmbeddingsUnavailable);
        flush_search_trace_writer(&mut conn, &[first, second], 8, &mut observer)
            .expect("persist traces");
        assert_eq!(observer.0, vec![2]);

        let rows: Vec<String> = conn
            .prepare(
                "SELECT project_id || '|' || query_index || '|' || query_type || '|' || head_oid
                        || '|' || branch_ref || '|' || (generation_seq IS NOT NULL) || '|'
                        || seeds_count || '|' || expanded_count || '|' || before_cuts || '|'
                        || after_cuts || '|' || truncated
                 FROM sky_search_traces ORDER BY query_index",
            )
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        assert_eq!(
            rows,
            [
                "existing-project|0|project|head-1|refs/heads/main|1|3|9|14|5|1",
                "existing-project|1|project|head-1|refs/heads/main|0|0|0|0|0|0",
            ]
        );

        let valid: i64 = conn
            .query_row(
                "SELECT min(json_valid(sources_json) AND json_valid(strategies_json)
                            AND json_valid(metrics_json) AND json_valid(parameters_json))
                 FROM sky_search_traces",
                [],
                |row| row.get(0),
            )
            .expect("json validity");
        assert_eq!(valid, 1);
        let (sources, strategies, executor_weight): (String, String, f64) = conn
            .query_row(
                "SELECT sources_json, strategies_json,
                        json_extract(parameters_json, '$.line_weights.contracts')
                 FROM sky_search_traces WHERE query_index = 0",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("json columns");
        assert_eq!(
            sources,
            r#"[{"kind":"project","id":"existing-project"},{"kind":"project","id":"other-project"}]"#
        );
        assert_eq!(strategies, r#"["routed","hnsw","bm25"]"#);
        assert_eq!(executor_weight, 1.0);
        let degraded: Vec<Option<String>> = conn
            .prepare("SELECT degraded FROM sky_search_traces ORDER BY query_index")
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        assert_eq!(degraded, [None, Some("embeddings_unavailable".to_owned())]);

        // No column of any row may hold the query text.
        let everything: String = conn
            .query_row(
                "SELECT group_concat(
                     coalesce(project_id,'') || coalesce(execution_id,'') || coalesce(query_type,'') ||
                     coalesce(head_oid,'') || coalesce(model_digest,'') || coalesce(sources_json,'') ||
                     coalesce(branch_ref,'') || coalesce(strategies_json,'') ||
                     coalesce(metrics_json,'') || coalesce(parameters_json,'') ||
                     coalesce(degraded,''), '|')
                 FROM sky_search_traces",
                [],
                |row| row.get(0),
            )
            .expect("concatenate");
        assert!(!everything.contains(PROBE));
        assert!(everything.contains("hnsw"));
    }

    #[test]
    fn a_failing_row_rolls_back_its_batch_without_notifying_the_observer() {
        let mut conn = fixture();
        let mut observer = CommittedBatches::default();
        let records = [
            trace(0, "existing-project", PROBE),
            trace(1, "existing-project", PROBE),
            trace(2, "missing-project", PROBE),
        ];
        assert!(flush_search_trace_writer(&mut conn, &records, 3, &mut observer).is_err());
        assert!(observer.0.is_empty());
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM sky_search_traces", [], |row| {
                row.get(0)
            })
            .expect("count");
        assert_eq!(rows, 0, "the whole batch rolled back");

        // With smaller batches the first one stays and only the failing one rolls back.
        let mut observer = CommittedBatches::default();
        assert!(flush_search_trace_writer(&mut conn, &records, 2, &mut observer).is_err());
        assert_eq!(observer.0, vec![2]);
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM sky_search_traces", [], |row| {
                row.get(0)
            })
            .expect("count");
        assert_eq!(rows, 2);
    }

    #[test]
    fn the_trace_writer_rejects_a_zero_batch_size_and_treats_empty_input_as_a_noop() {
        let mut conn = fixture();
        let mut observer = CommittedBatches::default();
        assert!(matches!(
            flush_search_trace_writer(&mut conn, &[], 0, &mut observer),
            Err(PersistenceServiceError::Validation(_))
        ));
        flush_search_trace_writer(&mut conn, &[], 4, &mut observer).expect("empty flush");
        assert!(observer.0.is_empty());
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
