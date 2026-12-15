use super::*;
use crate::host::{
    Limits,
    disk::{Access, Space, full_failure},
};
use crate::mediated_writes::{Actor, Outcome, atomic::FAIL_NEXT_REPLACE};
use crate::persistence_service::{CancelPulsationJobsRequest, CreatePulsationRequest};
use std::time::Duration;

fn sample(f: &Fixture, gb: u64) {
    f.s.host().simulate_space(
        &f.workspace,
        "test",
        Space {
            total: 400 * GB,
            free: gb * GB,
        },
    );
}

#[test]
fn f14_io_sqlite_and_process_diagnostics() {
    for code in [39, 112] {
        assert!(full_failure(&Error::Io(io::Error::from_raw_os_error(code))));
    }
    assert!(full_failure(&Error::Io(io::Error::from(
        io::ErrorKind::StorageFull
    ))));
    assert!(full_failure(&Error::Db(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
        None
    ))));
    for message in [
        "rustc: No space left on device",
        "git: There is not enough space on the disk",
        "could not build (os error 112)",
        "write (os error 39)",
        "database or disk is full",
    ] {
        assert!(
            full_failure(&Error::Runtime(message.into())),
            "missed {message}"
        );
    }
    for message in [
        "exit code 112",
        "access denied",
        "os error 1120",
        "compilation failed",
    ] {
        assert!(!full_failure(&Error::Runtime(message.into())));
    }
}
#[test]
fn f14_sky_keeps_claims_until_the_journal_can_publish() {
    use crate::mediated_writes::SkyJournal;
    use ikore_sky::tools::{ExecutionId, PublicationProbe};
    let f = fixture();
    sample(&f, 80);
    let key = ExecutionId("sky-execution".into());
    let paths = ["observatory/note.md".to_string()];
    let mut journal = SkyJournal::new(Some(&f.s), &f.p, &key);
    journal.before_batch(&paths).unwrap();
    journal.write_failure("journal write (os error 112)");
    journal.finish(false).unwrap();
    let alerts = f.s.host().disk_alerts();
    assert_eq!(alerts.len(), 1);
    assert_eq!(f.s.owned_paths(&f.p, &key.0).unwrap(), paths);
    f.s.resolve_volume("test", false).unwrap();
    journal.before_batch(&paths).unwrap();
    fs::create_dir_all(f.workspace.join("observatory")).unwrap();
    fs::write(f.workspace.join(&paths[0]), "new").unwrap();
    journal.finish(true).unwrap();
    assert!(f.s.owned_paths(&f.p, &key.0).unwrap().is_empty());
    assert_eq!(f.s.write_history(&f.p, &key.0).unwrap().len(), 1);
}
#[test]
fn f14_mediated_write_and_undo_hold_the_volume() {
    let f = fixture();
    sample(&f, 80);
    assert!(f.s.fixture_disk_start(&f.p, "peer", Access::Write).unwrap());
    let actor = Actor::agent("author", "a", "agent", "1");
    let read = f.s.read_for_write(&f.p, &actor, "result.md").unwrap();
    FAIL_NEXT_REPLACE.set(true);
    assert!(
        f.s.write_read_version(&f.p, &actor, &read, Some("new"))
            .is_err()
    );
    let alerts = f.s.host().disk_alerts();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0].paused, ["author", "peer"]);
    assert_eq!(f.s.owned_paths(&f.p, "author").unwrap(), ["result.md"]);
    f.s.resolve_volume("test", false).unwrap();
    assert_eq!(
        f.s.write_read_version(&f.p, &actor, &read, Some("new"))
            .unwrap(),
        Outcome::Applied
    );
    f.s.finish_writes(&f.p, "author").unwrap();
    let undo = f.s.preview_undo(&f.p, "author").unwrap();
    FAIL_NEXT_REPLACE.set(true);
    assert!(f.s.undo_writes(&undo).is_err());
    assert_eq!(f.s.host().disk_alerts().len(), 1);
    assert_eq!(
        fs::read_to_string(f.workspace.join("result.md")).unwrap(),
        "new"
    );
    f.s.resolve_volume("test", false).unwrap();
    let preview = f.s.preview_undo(&f.p, "author").unwrap();
    f.s.undo_writes(&preview).unwrap();
    assert!(!f.workspace.join("result.md").exists());
}
#[test]
fn f14_stop_retires_the_mediated_writer() {
    let f = fixture();
    sample(&f, 80);
    let actor = Actor::agent("writer", "a", "agent", "1");
    let read = f.s.read_for_write(&f.p, &actor, "output.txt").unwrap();
    FAIL_NEXT_REPLACE.set(true);
    assert!(
        f.s.write_read_version(&f.p, &actor, &read, Some("new"))
            .is_err()
    );
    assert_eq!(f.s.owned_paths(&f.p, "writer").unwrap(), ["output.txt"]);
    f.s.resolve_volume("test", true).unwrap();
    assert!(f.s.host().disk_alerts().is_empty());
    assert!(f.s.owned_paths(&f.p, "writer").unwrap().is_empty());
    assert!(
        f.s.write_read_version(&f.p, &actor, &read, Some("new"))
            .is_err()
    );
    assert!(!f.workspace.join("output.txt").exists());
}

#[test]
fn f15_one_alert_per_volume_and_cancellation_clears_queue() {
    let f = fixture();
    let mut ids = vec![];
    for gb in [9, 10, 11] {
        let id =
            f.s.create_pulsation(CreatePulsationRequest {
                project_id: f.p.clone(),
                feature_name: format!("Queued {gb}"),
            })
            .unwrap()
            .pulsation
            .id;
        sample(&f, gb);
        assert!(!f.s.fixture_disk_start(&f.p, &id, Access::Write).unwrap());
        ids.push(id);
    }
    let alerts = f.s.host().disk_alerts();
    assert_eq!(alerts.len(), 1);
    assert!(alerts[0].message.contains("3 execution(s) queued"));
    for id in ids {
        f.s.cancel_pulsation_jobs(CancelPulsationJobsRequest {
            pulsation_id: id.clone(),
        })
        .unwrap();
        assert!(f.s.host().queue_reason(&id).is_none());
    }
    assert!(f.s.host().disk_alerts().is_empty());
}
#[test]
fn f16_alerts_do_not_wait_for_the_db_writer() {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use std::sync::mpsc;
    let f = fixture();
    sample(&f, 80);
    let lock = f.s.connection().unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    // A WAL reader upgrading its lock can return BUSY without invoking the
    // busy handler. Rendezvous at the INSERT with the other writer still held.
    let (sender, waiting) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::channel();
    let worker = f.s.clone();
    let project = f.p.clone();
    let writer = std::thread::spawn(move || {
        let mut db = worker.connection().unwrap();
        db.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |event: TraceEvent<'_>| {
                if let TraceEvent::Stmt(_, sql) = event
                    && sql.starts_with("INSERT INTO host_disk_usage")
                {
                    let _ = sender.send(());
                    let _ = resume.recv_timeout(Duration::from_secs(10));
                }
            }),
        )
        .unwrap();
        let tx = db.transaction().unwrap();
        let claim = worker
            .disk_admission(&tx, &project, "test", "reader", Access::Read, "token")
            .unwrap();
        tx.commit().unwrap();
        assert!(claim.is_some());
    });
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = f.s.clone();
    let observer = std::thread::spawn(move || tx.send(reader.host().disk_alerts()).unwrap());
    let observed = rx.recv_timeout(Duration::from_secs(1));
    lock.execute_batch("ROLLBACK").unwrap();
    release.send(()).unwrap();
    writer.join().unwrap();
    observer.join().unwrap();
    assert!(observed.is_ok(), "UI blocked behind host_disk_usage");
}
#[test]
fn f17_preexisting_and_rewritten_cache_roots_are_indivisible() {
    let f = fixture();
    let cache = f.s.data_root().unwrap().join("stage_candidates/cache");
    let a = cache.join("a");
    let b = cache.join("b");
    for dir in [&a, &b] {
        fs::create_dir_all(dir.join("target/out")).unwrap();
        fs::write(dir.join("target/out/generated"), "first").unwrap();
        fs::write(dir.join("target/fingerprint"), "state").unwrap();
    }
    let lease = f.s.cache_use(&a.join("target"));
    fs::write(b.join("target/out/generated"), "rewritten").unwrap();
    f.s.update_host_limits(Limits {
        cache_bytes: 10,
        ..Default::default()
    })
    .unwrap();
    f.s.retire_outputs(&f.p, "pulse", "next").unwrap();
    assert!(!b.exists(), "whole inactive cache still present");
    assert!(a.join("target/out/generated").exists() && a.join("target/fingerprint").exists());
    drop(lease);
    fs::write(a.join("target/out/generated"), "larger-than-budget").unwrap();
    f.s.retire_outputs(&f.p, "pulse", "next").unwrap();
    assert!(!a.exists());
}
#[test]
fn f17_raw_terminal_logs_share_the_budget_but_transcripts_survive() {
    let f = fixture();
    let db = f.s.connection().unwrap();
    for (run, status) in [("old", "completed"), ("live", "running")] {
        db.execute("INSERT INTO terminal_runs(id,project_id,agent_role,origin,execution_mode,backend,status,created_at,updated_at)
            VALUES(?1,?2,'backend_agent','manual','cli_process','codex',?3,'2024-01-01','2024-01-01')",params![run,f.p,status]).unwrap();
        for (i, kind) in ["stdout", "message", "stderr"].iter().enumerate() {
            db.execute(
                "INSERT INTO terminal_events(id,run_id,sequence,kind,stream,content,created_at)
                VALUES(?1,?2,?3,?4,'stdout','preserve','2024-01-01')",
                params![format!("{run}-{i}"), run, i + 1, kind],
            )
            .unwrap();
        }
    }
    f.s.update_host_limits(Limits {
        cache_bytes: 1,
        ..Default::default()
    })
    .unwrap();
    f.s.retire_outputs(&f.p, "pulse", "next").unwrap();
    let event = |name: &str| {
        db.query_row(
            "SELECT content FROM terminal_events WHERE id=?1",
            [name],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
    };
    assert_eq!(event("old-0"), "");
    assert_eq!(event("old-2"), "");
    for name in ["old-1", "live-0", "live-1", "live-2"] {
        assert_eq!(event(name), "preserve");
    }
}
