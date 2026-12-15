//! Real SQLite admission tests, always in a private, disposable directory.
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use rusqlite::Connection;
use std::{fs, path::Path};

fn future_history(root: &Path) {
    let db = Connection::open(root.join("ikore.db")).expect("future history fixture");
    db.execute_batch("CREATE TABLE future(message TEXT); INSERT INTO future VALUES ('preserve'); PRAGMA user_version=901;").expect("future history fixture");
}

#[test]
fn newer_history_is_untouched() {
    let root = tempfile::tempdir().unwrap();
    future_history(root.path());
    let db = root.path().join("ikore.db");
    let before = fs::read(&db).unwrap();
    let service = PersistenceService::initialize(root.path()).unwrap();
    assert!(service.history_notice().unwrap().contains("read-only"));
    assert_eq!(fs::read(db).unwrap(), before);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn newer_history_rejects_write() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    drop(PersistenceService::initialize(root.path()).unwrap());
    Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 900)
        .unwrap();
    let service = PersistenceService::initialize(root.path()).unwrap();
    assert!(service.history_is_read_only());
    let err = service
        .create_project(CreateProjectRequest {
            name: Some("Denied".into()),
            workspace_path: root.path().to_string_lossy().into_owned(),
        })
        .unwrap_err();
    assert!(err.to_string().contains("readonly"), "{err}");
    let db = Connection::open(path).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

fn legacy(root: &Path) -> Connection {
    let db = Connection::open(root.join("ikore.db")).expect("legacy fixture");
    db.execute_batch("CREATE TABLE marker(value TEXT); INSERT INTO marker VALUES ('old');")
        .expect("legacy fixture");
    db
}

#[test]
fn additive_schema_keeps_user_version() {
    let root = tempfile::tempdir().unwrap();
    let service = PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(service.database_path()).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        ikore_core::history::FORMAT
    );
    let max_version: i64 = db
        .query_row(
            "SELECT max(version) FROM refinery_schema_history",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        max_version >= 91,
        "expected V91+ migration to be applied, got {max_version}"
    );
}

#[test]
fn v91_migration_backups_bumps_user_version_and_old_format_rejects_writes() {
    // 1. Create a pre-V91 database (V1..V90, `user_version = 0`, single-slot `runtime_slots`
    //    with `job_class TEXT PRIMARY KEY` and one row to verify row preservation across rebuild).
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("ikore.db");
    {
        let mut conn = Connection::open(&db_path).unwrap();
        ikore_test_support::migrate_up_to(&mut conn, 90);
        conn.execute(
            "INSERT INTO runtime_slots(job_class,token,project_id,job_id,acquired_at) VALUES('main','pre-v91-slot',NULL,NULL,'2026-12-15T00:00:00Z')",
            [],
        )
        .unwrap();
        assert_eq!(ikore_core::history::version(&conn).unwrap(), 0);
    }

    // 2. Initializing on the V91 build creates a pre-upgrade backup BEFORE migrating,
    //    recreates `runtime_slots` without `job_class TEXT PRIMARY KEY`, preserves existing rows,
    //    and bumps `user_version` to 1 (`ikore_terminal::history::FORMAT`).
    let service = PersistenceService::initialize(root.path()).unwrap();
    assert!(!service.history_is_read_only());
    let backup = backup_name(root.path());
    let backup_conn = Connection::open_with_flags(
        root.path().join(&backup),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(ikore_core::history::version(&backup_conn).unwrap(), 0);
    assert_eq!(
        backup_conn
            .query_row(
                "SELECT max(version) FROM refinery_schema_history",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        90
    );
    drop(backup_conn);

    let db = Connection::open(service.database_path()).unwrap();
    assert_eq!(
        ikore_core::history::version(&db).unwrap(),
        ikore_core::history::FORMAT
    );
    assert_eq!(ikore_core::history::FORMAT, 1);
    // Preserved row survived the table rebuild AND a second 'main' row now succeeds (no PK on job_class).
    let preserved: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM runtime_slots WHERE token='pre-v91-slot'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(preserved, 1);
    db.execute(
        "INSERT INTO runtime_slots(job_class,token,project_id,job_id,acquired_at) VALUES('main','second-main-slot',NULL,NULL,'2026-12-15T00:01:00Z')",
        [],
    )
    .unwrap();
    drop(db);
    drop(service);

    // 3. An older build whose max supported format is 0 opens the migrated DB read-only and rejects writes (I21).
    assert!(
        PersistenceService::history_read_only_for_format(root.path(), 0).unwrap(),
        "an older build (FORMAT=0) must open a V91 (user_version=1) database read-only"
    );
    let old_conn = ikore_core::history::open_with_flags_for_format(
        &db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        0,
    )
    .unwrap();
    let write_err = old_conn
        .execute("DELETE FROM runtime_slots", [])
        .unwrap_err();
    assert!(
        write_err.to_string().to_lowercase().contains("readonly"),
        "expected readonly refusal from older format reader, got: {write_err}"
    );
}

fn backup_name(dir: &Path) -> std::ffi::OsString {
    let entries: Vec<_> = fs::read_dir(dir)
        .expect("backup name fixture")
        .map(|e| e.expect("backup name fixture").file_name())
        .filter(|name| {
            name.to_string_lossy()
                .starts_with(&ikore_test_support::upgrade_backup_prefix())
        })
        .collect();
    assert_eq!(entries.len(), 1);
    entries.into_iter().next().expect("backup name fixture")
}

#[test]
fn single_backup_precedes_wal() {
    let root = tempfile::tempdir().unwrap();
    drop(legacy(root.path()));
    let service = PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(service.database_path()).unwrap();
    assert_eq!(
        db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    let path = root.path().join(backup_name(root.path()));
    let backup =
        Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        backup
            .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "delete"
    );
    assert_eq!(
        backup
            .query_row("SELECT value FROM marker", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "old"
    );
    assert!(
        backup
            .prepare("SELECT * FROM refinery_schema_history")
            .is_err()
    );
    let snapshot = fs::read(&path).unwrap();
    db.execute("DELETE FROM marker", []).unwrap();
    drop((db, service, backup));
    drop(PersistenceService::initialize(root.path()).unwrap());
    assert_eq!(path.file_name().unwrap(), backup_name(root.path()));
    assert_eq!(fs::read(path).unwrap(), snapshot);
}

#[test]
fn backup_failure_blocks_wal_and_migration() {
    let root = tempfile::tempdir().unwrap();
    drop(legacy(root.path()));
    let file = root.path().join("ikore.db");
    let before = fs::read(&file).unwrap();
    let reference = tempfile::tempdir().unwrap();
    fs::copy(&file, reference.path().join("ikore.db")).unwrap();
    drop(PersistenceService::initialize(reference.path()).unwrap());
    fs::create_dir(root.path().join(backup_name(reference.path()))).unwrap();
    assert!(PersistenceService::initialize(root.path()).is_err());
    assert_eq!(fs::read(&file).unwrap(), before);
    let db = Connection::open(file).unwrap();
    assert_eq!(
        db.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "delete"
    );
    assert!(db.prepare("SELECT * FROM refinery_schema_history").is_err());
}

#[test]
fn quarantine_preserves_history() {
    let root = tempfile::tempdir().unwrap();
    let original = b"file is not a database but it contains the user's only history";
    fs::write(root.path().join("ikore.db"), original).unwrap();
    let service = PersistenceService::initialize(root.path()).unwrap();
    assert!(service.history_notice().unwrap().contains("quarantine"));
    let path = service.quarantined_history().unwrap();
    assert_eq!(fs::read(path).unwrap(), original);
    assert!(
        Connection::open(service.database_path())
            .unwrap()
            .prepare("SELECT * FROM projects")
            .is_ok()
    );
    drop(PersistenceService::initialize(root.path()).unwrap());
    assert_eq!(fs::read(path).unwrap(), original);
}

use ikore_core::host::disk::{Access, GB, Space};

fn project(s: &PersistenceService, path: &Path) -> String {
    fs::create_dir_all(path).expect("project fixture");
    s.create_project(CreateProjectRequest {
        workspace_path: path.to_string_lossy().to_string(),
        name: None,
    })
    .expect("project fixture")
    .project
    .id
}

#[test]
fn full_volume_pauses_writers() {
    let root = tempfile::tempdir().unwrap();
    let s = PersistenceService::initialize(root.path()).unwrap();
    let a = root.path().join("first");
    let b = root.path().join("other");
    let first = project(&s, &a);
    let other = project(&s, &b);
    let ample = Space {
        free: 200 * GB,
        total: 300 * GB,
    };
    s.host().simulate_space(&a, "C:", ample);
    s.host().simulate_space(&b, "D:", ample);
    for (owner, id, access) in [
        (&first, "1", Access::Write),
        (&first, "2", Access::Compile),
        (&first, "3", Access::Read),
        (&other, "4", Access::Write),
    ] {
        assert!(s.fixture_disk_start(owner, id, access).unwrap());
    }
    s.fixture_disk_failure(&first, "1", &a, 112).unwrap();
    s.fixture_disk_failure(&first, "2", &a, 39).unwrap();
    let alerts = s.host().disk_alerts();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].paused, ["1", "2"]);
    assert!(!s.fixture_disk_start(&first, "new", Access::Write).unwrap());
    assert!(
        s.fixture_disk_start(&other, "independent", Access::Write)
            .unwrap()
    );
    assert!(s.fixture_disk_start(&first, "read", Access::Read).unwrap());
    assert_eq!(s.host().disk_alerts().len(), 1);
    drop(s);
    let reopened = PersistenceService::initialize(root.path()).unwrap();
    assert_eq!(reopened.host().disk_alerts()[0].paused, ["1", "2"]);
    reopened.resolve_volume("C:", false).unwrap();
    assert!(reopened.host().disk_alerts().is_empty());
}

#[test]
fn disk_delta_survives_reopen() {
    let root = tempfile::tempdir().unwrap();
    let s = PersistenceService::initialize(root.path()).unwrap();
    let path = root.path().join("workspace");
    let id = project(&s, &path);
    let set = |free| {
        s.host().simulate_space(
            &path,
            "C:",
            Space {
                total: 400 * GB,
                free: free * GB,
            },
        )
    };
    for (run, cost) in [("oldest", 200u64), ("b", 61), ("c", 89), ("d", 33)] {
        set(250);
        assert!(s.fixture_disk_start(&id, run, Access::Compile).unwrap());
        set(250 - cost);
        s.fixture_disk_finish(run).unwrap();
    }
    drop(s);
    let s = PersistenceService::initialize(root.path()).unwrap();
    assert_eq!(s.disk_delta(&id, "c").unwrap(), Some((89 * GB) as i64));
    s.host().simulate_space(
        &path,
        "C:",
        Space {
            total: 400 * GB,
            free: 80 * GB,
        },
    );
    assert!(s.fixture_disk_start(&id, "next", Access::Compile).unwrap());
    assert!(
        s.host()
            .disk_alerts()
            .iter()
            .any(|a| a.message.contains("89.0 GB"))
    );
}

#[test]
fn flush_before_exit() {
    let root = tempfile::tempdir().unwrap();
    let service = PersistenceService::initialize(root.path()).unwrap();
    let id = project(&service, &root.path().join("workspace"));
    service.flush_history().unwrap();
    let snapshot = root.path().join("checkpointed.sqlite");
    fs::copy(service.database_path(), &snapshot).unwrap();
    let db = Connection::open(snapshot).unwrap();
    assert_eq!(
        db.query_row("SELECT id FROM projects", [], |r| r.get::<_, String>(0))
            .unwrap(),
        id
    );
}

#[test]
fn checkpoint_survives_restart() {
    use ikore_core::{AppCore, AppPaths, host::close::CloseFlow};
    let root = tempfile::tempdir().unwrap();
    let service = PersistenceService::initialize(root.path()).unwrap();
    let id = project(&service, &root.path().join("workspace"));
    let db = Connection::open(service.database_path()).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version,input_revision,state_version) VALUES('pulse',?1,'Fixture','SPECIFICATION','checkpoint','before','before',4,1,1)",[id]).unwrap();
    db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,purpose,input_revision,state_version) VALUES('cp','pulse','SPECIFICATION','waiting','before','before','clarification','clarification',1,1)",[]).unwrap();
    drop((db, service));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let app =
        AppCore::initialize(AppPaths::from_data_dir(root.path()), rt.handle().clone()).unwrap();
    assert_eq!(
        CloseFlow::request(app.running_executions()),
        CloseFlow::Close
    );
    rt.block_on(app.shutdown());
    drop(app);
    let db = Connection::open(root.path().join("ikore.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT status FROM checkpoints WHERE id='cp'", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "waiting"
    );
}

#[test]
fn future_wal_is_never_checkpointed_or_changed() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(x); PRAGMA wal_checkpoint(TRUNCATE); PRAGMA user_version=902;").unwrap();
    let snapshot = || {
        ["ikore.db", "ikore.db-wal", "ikore.db-shm"]
            .map(|file| fs::read(root.path().join(file)).unwrap())
    };
    let before = snapshot();
    let service = PersistenceService::initialize(root.path()).unwrap();
    assert!(service.history_is_read_only());
    drop(service);
    assert_eq!(snapshot(), before);
}

#[test]
fn red_between_steps_does_not_preempt_the_execution() {
    let root = tempfile::tempdir().unwrap();
    let s = PersistenceService::initialize(root.path()).unwrap();
    let path = root.path().join("workspace");
    let id = project(&s, &path);
    s.host().simulate_space(
        &path,
        "C:",
        Space {
            total: 400 * GB,
            free: 80 * GB,
        },
    );
    assert!(s.fixture_disk_start(&id, "running", Access::Write).unwrap());
    s.fixture_disk_finish("running").unwrap();
    s.host().simulate_space(
        &path,
        "C:",
        Space {
            total: 400 * GB,
            free: 12 * GB,
        },
    );
    assert!(
        s.fixture_disk_start(&id, "running", Access::Compile)
            .unwrap()
    );
    assert!(!s.fixture_disk_start(&id, "new", Access::Compile).unwrap());
    assert!(s.host().queue_reason("new").is_some());
    assert!(s.fixture_disk_start(&id, "reader", Access::Read).unwrap());
}

#[test]
fn stop_cancels_the_affected_pulsations_only() {
    use ikore_core::persistence_service::CreatePulsationRequest;
    let root = tempfile::tempdir().unwrap();
    let service = PersistenceService::initialize(root.path()).unwrap();
    let path = root.path().join("workspace");
    let project_id = project(&service, &path);
    service.host().simulate_space(
        &path,
        "C:",
        Space {
            total: 400 * GB,
            free: 80 * GB,
        },
    );
    let create = |name: &str| {
        service
            .create_pulsation(CreatePulsationRequest {
                project_id: project_id.clone(),
                feature_name: name.into(),
            })
            .unwrap()
            .pulsation
            .id
    };
    let first = create("First pulse");
    let second = create("Second pulse");
    let other = create("Other pulse");
    for id in [&first, &second] {
        assert!(
            service
                .fixture_disk_start(&project_id, id, Access::Write)
                .unwrap()
        );
    }
    let target = path.join("preserve");
    fs::write(&target, "unchanged").unwrap();
    service
        .fixture_disk_failure(&project_id, &first, &path, 112)
        .unwrap();
    service.resolve_volume("C:", true).unwrap();
    let db = Connection::open(service.database_path()).unwrap();
    let reason = |id: &str| {
        db.query_row(
            "SELECT terminal_reason FROM pulsations WHERE id=?1",
            [id],
            |r| r.get::<_, Option<String>>(0),
        )
        .unwrap()
    };
    assert_eq!(reason(&first).as_deref(), Some("user_cancel"));
    assert_eq!(reason(&second).as_deref(), Some("user_cancel"));
    assert_eq!(reason(&other), None);
    assert_eq!(fs::read_to_string(target).unwrap(), "unchanged");
}

#[test]
fn explicit_exit_does_not_requeue_cancelled_work() {
    use ikore_core::{AppCore, AppPaths, persistence_service::CreatePulsationRequest};
    let root = tempfile::tempdir().unwrap();
    // Drive the supervisor only after the close decision. A multithreaded
    // scheduler can independently claim the first job during setup.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let app =
        AppCore::initialize(AppPaths::from_data_dir(root.path()), rt.handle().clone()).unwrap();
    let service = app.persistence();
    let path = root.path().join("workspace");
    let project_id = project(service, &path);
    let create = |name: &str| {
        service
            .create_pulsation(CreatePulsationRequest {
                project_id: project_id.clone(),
                feature_name: name.into(),
            })
            .unwrap()
            .pulsation
            .id
    };
    let first = create("Finished work");
    let second = create("Still running");
    let db = Connection::open(service.database_path()).unwrap();
    for id in [&first, &second] {
        assert!(
            service
                .fixture_disk_start(&project_id, id, Access::Write)
                .unwrap()
        );
    }
    service.fixture_disk_finish(&first).unwrap();
    service.host().cancel_on_exit();
    rt.block_on(app.shutdown());
    drop(app);
    let reopened = PersistenceService::initialize(root.path()).unwrap();
    reopened.recover_interrupted_jobs().unwrap();
    let pending = |id: &str| {
        db.query_row("SELECT COUNT(*) FROM jobs WHERE pulsation_id=?1 AND status='pending' AND job_class='main'",[id],|r|r.get::<_,i64>(0)).unwrap()
    };
    assert_eq!(pending(&first), 1);
    assert_eq!(pending(&second), 0);
    let reason = |id: &str| {
        db.query_row(
            "SELECT terminal_reason FROM pulsations WHERE id=?1",
            [id],
            |r| r.get::<_, Option<String>>(0),
        )
        .unwrap()
    };
    assert_eq!(reason(&first), None);
    assert_eq!(reason(&second).as_deref(), Some("user_cancel"));
}

#[test]
fn future_format_never_starts_recovery_or_workers() {
    use ikore_core::{AppCore, AppPaths, app_core::AppCoreError};
    let root = tempfile::tempdir().unwrap();
    future_history(root.path());
    let path = root.path().join("ikore.db");
    let before = fs::read(&path).unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let result = AppCore::initialize(AppPaths::from_data_dir(root.path()), rt.handle().clone());
    let Err(AppCoreError::NewerHistory { notice, entries }) = result else {
        panic!("expected a read-only viewer")
    };
    assert!(notice.contains("read-only"));
    assert!(!entries.is_empty());
    assert_eq!(fs::read(path).unwrap(), before);
}
