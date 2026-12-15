use super::*;
use crate::host::{Limits, cleanup::Recipe};
use crate::orchestration::upgrade::backup_before_upgrade;

fn extra_migration() -> refinery::Runner {
    let mut migrations = embedded::migrations::runner().get_migrations().clone();
    migrations.push(refinery::Migration::unapplied("V9999__future_additive",
        "CREATE TABLE future_additive(value TEXT); INSERT INTO future_additive VALUES ('keep');").unwrap());
    refinery::Runner::new(&migrations)
}

#[test]
fn f10_next_migration_snapshots_current_wal_once() {
    let dir = tempfile::tempdir().unwrap();
    let s = PersistenceService::initialize(dir.path()).unwrap();
    let mut db = Connection::open(s.database_path()).unwrap();
    let runner = extra_migration();
    let snapshots = || {
        std::fs::read_dir(dir.path())
            .unwrap()
            .map(|x| x.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("ikore.pre-v9999.")
            })
            .collect::<Vec<_>>()
    };
    backup_before_upgrade(&db, dir.path(), &runner).unwrap();
    let paths = snapshots();
    assert_eq!(paths.len(), 1, "missing snapshot for next migration");
    let bytes = std::fs::read(&paths[0]).unwrap();
    backup_before_upgrade(&db, dir.path(), &runner).unwrap();
    runner.run(&mut db).unwrap();
    backup_before_upgrade(&db, dir.path(), &runner).unwrap();
    assert_eq!(snapshots(), paths);
    assert_eq!(std::fs::read(&paths[0]).unwrap(), bytes);
    let old = Connection::open(&paths[0]).unwrap();
    assert!(old.prepare("SELECT value FROM future_additive").is_err());
}

#[test]
fn f11_additive_future_is_preserved_and_writable() {
    let dir = tempfile::tempdir().unwrap();
    let s = PersistenceService::initialize(dir.path()).unwrap();
    let mut db = Connection::open(s.database_path()).unwrap();
    drop(s);
    extra_migration().run(&mut db).unwrap();
    drop(db);
    let s = PersistenceService::initialize(dir.path()).unwrap();
    let workspace = tempfile::tempdir().unwrap();
    s.create_project(CreateProjectRequest {
        name: None,
        workspace_path: workspace.path().to_string_lossy().into_owned(),
    })
    .unwrap();
    let db = s.connection().unwrap();
    assert_eq!(
        ikore_terminal::history::version(&db).unwrap(),
        ikore_terminal::history::FORMAT
    );
    assert_eq!(
        db.query_row("SELECT value FROM future_additive", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "keep"
    );
    assert_eq!(
        db.query_row(
            "SELECT name FROM refinery_schema_history WHERE version=9999",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "future_additive"
    );
    db.execute(
        "UPDATE refinery_schema_history SET checksum='12' WHERE version=1",
        [],
    )
    .unwrap();
    drop(db);
    drop(s);
    assert!(matches!(
        PersistenceService::initialize(dir.path()),
        Err(PersistenceServiceError::Migration(_))
    ));
}

#[test]
fn f12_clean_shutdown_truncates_wal() {
    let dir = tempfile::tempdir().unwrap();
    let s = PersistenceService::initialize(dir.path()).unwrap();
    let conn = s.connection().unwrap();
    conn.execute_batch("CREATE TABLE flush_marker(x);INSERT INTO flush_marker VALUES(1);")
        .unwrap();
    let wal = dir.path().join("ikore.db-wal");
    assert!(wal.metadata().unwrap().len() > 0);
    s.flush_history().unwrap();
    assert_eq!(wal.metadata().unwrap().len(), 0);
}

#[test]
fn f12_pending_wal_needs_no_scratch_space() {
    // Only the subprocess gets an unavailable temp directory. Leave the
    // parent environment and every other test untouched.
    if let Some(root) = std::env::var_os("IKORE_WAL_FIXTURE") {
        let s = PersistenceService::initialize(std::path::Path::new(&root)).unwrap();
        assert!(!s.history_is_read_only());
        assert_eq!(
            s.connection()
                .unwrap()
                .query_row("SELECT x FROM dirty_marker", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            7
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let s = PersistenceService::initialize(dir.path()).unwrap();
    let conn = s.connection().unwrap();
    conn.execute_batch("CREATE TABLE dirty_marker(x); INSERT INTO dirty_marker VALUES(7);")
        .unwrap();
    let bad = dir.path().join("no-space");
    std::fs::write(&bad, "unusable").unwrap();
    let mut process = std::process::Command::new(std::env::current_exe().unwrap());
    for key in ["TMP", "TEMP", "TMPDIR"] {
        process.env(key, &bad);
    }
    let status = process
        .env("IKORE_WAL_FIXTURE", dir.path())
        .args([
            "--exact",
            "persistence_service::review_upgrade::f12_pending_wal_needs_no_scratch_space",
            "--nocapture",
        ])
        .status()
        .unwrap();
    assert!(
        status.success(),
        "opening a pending WAL required scratch space"
    );
}

#[test]
fn f13_old_limits_and_recipe_use_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let s = PersistenceService::initialize(dir.path()).unwrap();
    let db = s.connection().unwrap();
    db.execute("INSERT OR REPLACE INTO runtime_settings(key,value,updated_at) VALUES('host.limits.v1',?1,'now')",[r#"{"yellow_percent":32}"#]).unwrap();
    drop(db);
    drop(s);
    let s = PersistenceService::initialize(dir.path()).unwrap();
    let expected = Limits {
        yellow_percent: 32,
        ..Limits::default()
    };
    assert_eq!(s.host().limits(), expected);
    let recipe: Recipe =
        serde_json::from_str(r#"{"executable":"tool","directory":"build"}"#).unwrap();
    assert!(recipe.args.is_empty());
}
#[test]
fn f13_zero_cache_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let s = PersistenceService::initialize(dir.path()).unwrap();
    assert!(
        s.update_host_limits(Limits {
            cache_bytes: 0,
            ..Limits::default()
        })
        .is_err()
    );
    assert_eq!(s.host().limits(), Limits::default());
}
