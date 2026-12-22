#![allow(
    clippy::unwrap_used,
    reason = "The tests write both records of a temporary project and read them back."
)]

use rusqlite::params;

use super::*;
use crate::persistence_service::CreateProjectRequest;

struct Fixture {
    _dir: tempfile::TempDir,
    service: PersistenceService,
    project: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    let service = PersistenceService::initialize(dir.path()).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: root.to_string_lossy().into_owned(),
            name: Some("ikore".into()),
        })
        .unwrap()
        .project
        .id;
    Fixture {
        _dir: dir,
        service,
        project,
    }
}

impl Fixture {
    fn notify(&self, kind: &str, text: &str, at: &str) {
        self.service
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO pipeline_notifications(project_id, kind, silent, text, created_at)
                 VALUES(?1, ?2, 0, ?3, ?4)",
                params![self.project, kind, text, at],
            )
            .unwrap();
    }

    fn schedule(&self, id: i64, outcome: &str, at: &str) {
        self.service
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO pipeline_schedule_events(id, project_id, pipeline_id, occurrence_utc,
                     outcome, created_at, updated_at)
                 VALUES(?1, ?2, 'nightly', ?3, ?4, ?3, ?3)
                 ON CONFLICT(id) DO UPDATE SET outcome=excluded.outcome,
                     updated_at=excluded.updated_at",
                params![id, self.project, at, outcome],
            )
            .unwrap();
    }

    fn read(&self, cursor: &mut EventCursor) -> Vec<String> {
        let (events, next) = self.service.activity_after(cursor).unwrap();
        *cursor = next;
        events.into_iter().map(|event| event.text).collect()
    }
}

const NIGHTLY: &str = "`nightly` started on its schedule.";

#[test]
fn both_records_read_as_one_in_the_order_things_happened() {
    let f = fixture();
    let mut cursor = f.service.event_cursor().unwrap();
    f.notify("checkpoint_created", "first", "2026-12-22T10:00:00Z");
    f.schedule(1, "started", "2026-12-22T10:01:00Z");
    f.notify("execution_completed", "third", "2026-12-22T10:02:00Z");
    assert_eq!(f.read(&mut cursor), ["first", NIGHTLY, "third"]);
    assert!(f.read(&mut cursor).is_empty(), "nothing comes twice");
    // The place is kept across a restart.
    f.service.save_event_cursor(&cursor).unwrap();
    assert_eq!(f.service.event_cursor().unwrap(), cursor);
}

#[test]
fn a_run_that_starts_late_is_read_even_after_a_newer_one() {
    let f = fixture();
    let mut cursor = f.service.event_cursor().unwrap();
    f.schedule(1, "due", "2026-12-22T10:00:00Z");
    f.schedule(2, "started", "2026-12-22T10:01:00Z");
    assert_eq!(f.read(&mut cursor), [NIGHTLY]);
    assert!(f.read(&mut cursor).is_empty());
    f.schedule(1, "started", "2026-12-22T10:03:00Z");
    assert_eq!(f.read(&mut cursor), [NIGHTLY], "the late one, once");
    assert!(f.read(&mut cursor).is_empty());
    assert_eq!(cursor.schedule, 2);
    assert!(cursor.schedule_read.is_empty(), "the place moved past both");
}

#[test]
fn a_new_reader_starts_at_the_end_and_a_missed_run_says_nothing() {
    let f = fixture();
    f.notify("execution_completed", "old", "2026-12-21T10:00:00Z");
    f.schedule(1, "started", "2026-12-21T10:00:00Z");
    f.schedule(2, "due", "2026-12-22T10:00:00Z");
    let mut cursor = f.service.event_cursor().unwrap();
    assert!(f.read(&mut cursor).is_empty());
    f.schedule(2, "missed", "2026-12-22T11:00:00Z");
    assert!(f.read(&mut cursor).is_empty());
    assert_eq!(cursor.schedule, 2);
}

#[test]
fn a_reading_cut_short_keeps_the_order_and_loses_nothing() {
    let f = fixture();
    let mut cursor = f.service.event_cursor().unwrap();
    for n in 0..MAX_EVENTS + 5 {
        f.notify(
            "execution_completed",
            &format!("{n}"),
            &format!("2026-12-22T10:{:02}:{:02}Z", n / 60, n % 60),
        );
    }
    f.schedule(1, "started", "2026-12-22T11:00:00Z");
    let first = f.read(&mut cursor);
    assert_eq!(first.len(), MAX_EVENTS);
    assert!(!first.contains(&NIGHTLY.to_owned()));
    let rest = f.read(&mut cursor);
    assert_eq!(rest.len(), 6);
    assert_eq!(rest[5], NIGHTLY);
    assert!(f.read(&mut cursor).is_empty());
}

#[test]
fn what_started_before_the_first_reading_is_the_past_even_over_one_still_due() {
    let f = fixture();
    f.schedule(1, "due", "2026-12-22T10:00:00Z");
    f.schedule(2, "started", "2026-12-22T10:01:00Z");
    let mut cursor = f.service.event_cursor().unwrap();
    assert!(f.read(&mut cursor).is_empty());
    f.schedule(1, "started", "2026-12-22T10:03:00Z");
    assert_eq!(f.read(&mut cursor), [NIGHTLY]);
}
