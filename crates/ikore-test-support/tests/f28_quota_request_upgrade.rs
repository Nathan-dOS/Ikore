//! Feature 28 4F schema upgrade (`V116 -> V117`): the history of the plan quota gains a seventh
//! source in a table of its own. The table of V48, its rows and its indexes stay as they were; the
//! new source is accepted, an invented one is refused, and the view reads both together.

#![allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]

use ikore_core::persistence_service::PersistenceService;
use ikore_core::quota::{QuotaSource, QuotaStore, SampleKind};
use ikore_core::terminals::CliBackend;
use rusqlite::Connection;

mod all_migrations {
    use refinery::embed_migrations;
    embed_migrations!("../ikore-core/migrations");
}

const ROWS: &str = "INSERT INTO quota_snapshots(id,backend,scope,window_minutes,used_percent,
    resets_at,source,plan,observed_at,kind,run_id,pulsation_id) VALUES
  (7,'codex',NULL,300,42.5,'2099-10-21T15:00:00.000Z','codex_app_server','plus',
   '2026-12-24T12:00:00.000Z','sample',NULL,NULL),
  (8,'claude','Opus',10080,61.0,NULL,'claude_stream_event',NULL,
   '2026-12-24T12:01:00.000Z','run_start','run','pulse'),
  (12,'claude',NULL,300,30.0,'2099-10-21T15:00:00.000Z','claude_stream_event',NULL,
   '2026-12-24T12:09:00.000Z','run_end','run','pulse')";

fn populated_v116_database() -> (tempfile::TempDir, std::path::PathBuf) {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    all_migrations::migrations::runner()
        .set_target(refinery::Target::Version(116))
        .run(&mut db)
        .unwrap();
    db.execute(ROWS, []).unwrap();
    (data, path)
}

fn rows(db: &Connection) -> Vec<String> {
    db.prepare(
        "SELECT json_array(id,backend,scope,window_minutes,used_percent,resets_at,source,plan,
                observed_at,kind,run_id,pulsation_id) FROM quota_snapshots ORDER BY id",
    )
    .unwrap()
    .query_map([], |row| row.get(0))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// The table and the indexes of the history, as SQLite keeps them.
fn shape(db: &Connection) -> Vec<(String, String)> {
    db.prepare(
        "SELECT name, sql FROM sqlite_master
         WHERE tbl_name='quota_snapshots' AND sql IS NOT NULL ORDER BY name",
    )
    .unwrap()
    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

#[test]
fn v116_to_v117_keeps_the_history_and_accepts_only_the_new_source() {
    let (data, path) = populated_v116_database();
    let (before, shape_before) = {
        let db = Connection::open(&path).unwrap();
        (rows(&db), shape(&db))
    };
    assert_eq!(shape_before.len(), 4, "the table and its three indexes");

    for _ in 0..2 {
        // The second open applies nothing again.
        drop(PersistenceService::initialize(data.path()).unwrap());
        let db = Connection::open(&path).unwrap();
        assert_eq!(rows(&db), before);
        assert_eq!(shape(&db), shape_before);
        let applied: i64 = db
            .query_row(
                "SELECT count(*) FROM refinery_schema_history WHERE version=117",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(applied, 1);
    }

    let db = Connection::open(&path).unwrap();
    let insert = |table: &str, source: &str, used: f64| {
        db.execute(
            &format!(
                "INSERT INTO {table}(backend,window_minutes,used_percent,source,observed_at,kind)
                 VALUES('claude',300,?1,?2,'2026-12-26T12:00:00.000Z','sample')"
            ),
            rusqlite::params![used, source],
        )
    };
    insert("quota_request_snapshots", "claude_usage_request", 40.0).unwrap();
    insert("quota_request_snapshots", "web_scrape", 40.0).unwrap_err();
    insert("quota_request_snapshots", "claude_endpoint", 40.0).unwrap_err();
    insert("quota_request_snapshots", "claude_usage_request", 100.5).unwrap_err();
    insert("quota_snapshots", "claude_usage_request", 40.0).unwrap_err();
    insert("quota_snapshots", "web_scrape", 40.0).unwrap_err();
    let together: i64 = db
        .query_row("SELECT count(*) FROM quota_history", [], |row| row.get(0))
        .unwrap();
    assert_eq!(together, 4);

    // The store of the app reads the newest of both, and the use of the old run is still there.
    let store = QuotaStore::new(&path);
    let latest = store.latest(CliBackend::Claude).unwrap().unwrap();
    assert_eq!(latest.source, QuotaSource::ClaudeUsageRequest);
    assert_eq!(latest.windows[0].used_percent, 40.0);
    assert!(store.has_run_start("run").unwrap());
    let written = store
        .record(&latest, SampleKind::RunStart, Some(("another", None)))
        .unwrap();
    assert_eq!(written, 1);
    assert!(store.has_run_start("another").unwrap());
}

#[test]
fn an_interrupted_v117_rolls_back_cleanly_and_applies_on_reopen() {
    let (data, path) = populated_v116_database();
    {
        let mut db = Connection::open(&path).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute_batch("CREATE TABLE quota_request_snapshots (id INTEGER PRIMARY KEY);")
            .unwrap();
        drop(tx);
    }
    drop(PersistenceService::initialize(data.path()).unwrap());
    let db = Connection::open(&path).unwrap();
    assert_eq!(rows(&db).len(), 3);
    let sources: i64 = db
        .query_row("SELECT count(*) FROM quota_request_snapshots", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(sources, 0);
}
