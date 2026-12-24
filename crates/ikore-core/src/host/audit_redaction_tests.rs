#![allow(
    clippy::unwrap_used,
    reason = "The tests write rows by hand and fail at once when a fixture is wrong"
)]

//! The two audit tables, `permission_refusal_events` and `cli_subagent_events`, keep no secret.

use std::path::Path;

use ikore_terminal::CliBackend;
use rusqlite::{Connection, params};

use crate::host::permissions::permission_refusal_history_text;
use crate::persistence_service::{EnsureProjectForWorkspaceRequest, PersistenceService};
use crate::secret_redactor::{MAX_REDACTION_SPANS, OMITTED_CONTENT};

/// A made-up value: nothing here opens anything.
const SECRET: &str = "fakevalue123456";

const REFUSALS: &str = "SELECT action, display_text FROM permission_refusal_events ORDER BY id";
const SUBAGENTS: &str = "SELECT subagent_name, task_summary FROM cli_subagent_events ORDER BY id";
/// The mark an app that already repaired the timeline holds.
const TIMELINE_DONE: &str = r#"{"cursor":9,"changed":1,"done":true,"compaction":false}"#;

struct Fixture {
    data: tempfile::TempDir,
    _workspace: tempfile::TempDir,
    service: PersistenceService,
    project: String,
}

impl Fixture {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let project = service
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                preferred_name: Some("audit".into()),
            })
            .unwrap()
            .project
            .id;
        Self {
            data,
            _workspace: workspace,
            service,
            project,
        }
    }

    fn refusals(&self) -> Vec<(String, String)> {
        kept(&self.service.connection().unwrap(), REFUSALS)
    }

    fn subagents(&self) -> Vec<(String, String)> {
        kept(&self.service.connection().unwrap(), SUBAGENTS)
    }

    /// A row of each table as the app wrote it before: the texts of the agent as they came.
    fn old_rows(&self, action: &str, task: &str) {
        let db = self.service.connection().unwrap();
        db.execute(
            "INSERT INTO permission_refusal_events(execution_id, project_id, agent_id,
                 agent_label, action, display_text, created_at)
             VALUES('exec', ?1, 'code', 'Code', ?2, ?3, '2026-12-24T12:00:00Z')",
            params![
                self.project,
                action,
                permission_refusal_history_text(action, "Code")
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO cli_subagent_events(execution_id, backend, agent_id, subagent_name,
                 task_summary, allowed, started_at, created_at)
             VALUES('exec', 'claude', 'code', 'Explore', ?1, 1, '2026-12-24T12:00:00Z',
                 '2026-12-24T12:00:00Z')",
            [task],
        )
        .unwrap();
    }

    fn mark_the_timeline_repaired(&self) {
        self.service
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO runtime_settings(key, value, updated_at)
                 VALUES('repair.timeline_redaction.v1', ?1, 'now')",
                [TIMELINE_DONE],
            )
            .unwrap();
    }

    fn repair(&self) {
        // Two rows at a time, so the repair goes on where it stopped.
        for _ in 0..50 {
            if !self.service.step_redaction_repair(2).unwrap() {
                return;
            }
        }
        panic!("the repair never finished");
    }
}

/// Both texts of every row of a table, as SQLite holds them.
fn kept(db: &Connection, query: &str) -> Vec<(String, String)> {
    db.prepare(query)
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn holds(path: &Path, text: &str) -> bool {
    std::fs::read(path).is_ok_and(|bytes| {
        bytes
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    })
}

/// The ways a command or a task of an agent carries a value.
fn with_a_secret() -> Vec<String> {
    vec![
        format!("deploy --password={SECRET}"),
        format!("API_KEY=\"{SECRET} with a space\" npm publish"),
        format!("curl -H \"Authorization: Bearer {SECRET}\""),
        format!("echo '{{\"password\": \"{SECRET}\"}}'"),
        format!("git clone https://user:{SECRET}@example.invalid/repo.git"),
    ]
}

#[test]
fn a_refused_action_is_kept_without_its_secret() {
    let fixture = Fixture::new();
    for action in with_a_secret() {
        let alert = fixture
            .service
            .record_permission_refusal("exec", &fixture.project, "code", "Code", &action, None)
            .unwrap();
        for text in [&alert.action, &alert.message] {
            assert!(!text.contains(SECRET), "alert of {action}: {text}");
        }
    }
    let kept = fixture.refusals();
    assert_eq!(kept.len(), with_a_secret().len());
    for (action, display) in &kept {
        assert!(!action.contains(SECRET), "action: {action}");
        assert!(!display.contains(SECRET), "display text: {display}");
        assert!(action.contains("<REDACTED_SECRET:"), "action: {action}");
        assert!(display.starts_with("The app refused "), "{display}");
        assert!(display.ends_with(" for agent Code"), "{display}");
    }
}

#[test]
fn a_refused_write_to_a_check_file_is_still_found_by_its_ending() {
    let fixture = Fixture::new();
    for path in [
        format!("out/API_KEY={SECRET}"),
        format!("out/password=\"{SECRET}"),
        "tests/check.txt".to_owned(),
    ] {
        fixture
            .service
            .record_permission_refusal(
                "exec",
                &fixture.project,
                "fixer",
                "Fixer",
                &format!("write_file({path}) to a protected check file"),
                None,
            )
            .unwrap();
    }
    // The query of the round guard of a pipeline loop.
    let found: i64 = fixture
        .service
        .connection()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM permission_refusal_events
              WHERE action LIKE '% to a protected check file'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(found, 3);
    let kept = fixture.refusals();
    assert!(kept.iter().all(|row| !row.0.contains(SECRET)), "{kept:?}");
    assert_eq!(
        kept[2].0,
        "write_file(tests/check.txt) to a protected check file"
    );
}

#[test]
fn a_run_of_a_cli_subagent_is_kept_without_its_secret() {
    let fixture = Fixture::new();
    for task in with_a_secret() {
        let record = fixture
            .service
            .record_cli_subagent_event(
                "exec",
                None,
                CliBackend::Claude,
                "code",
                &format!("token={SECRET}"),
                &task,
                true,
                "2026-12-24T12:00:00Z",
                None,
            )
            .unwrap();
        for text in [&record.subagent_name, &record.task_summary] {
            assert!(!text.contains(SECRET), "record of {task}: {text}");
        }
    }
    let kept = fixture.subagents();
    assert_eq!(kept.len(), with_a_secret().len());
    for (name, task) in &kept {
        assert!(!name.contains(SECRET), "name: {name}");
        assert!(!task.contains(SECRET), "task: {task}");
        assert!(task.contains("<REDACTED_SECRET:"), "task: {task}");
    }
}

#[test]
fn a_text_the_redaction_cannot_work_through_is_left_out() {
    let fixture = Fixture::new();
    // More values than the redaction marks in one text.
    let action = format!("TOKEN={SECRET} ").repeat(MAX_REDACTION_SPANS + 1);
    fixture
        .service
        .record_permission_refusal("exec", &fixture.project, "code", "Code", &action, None)
        .unwrap();
    let kept = fixture.refusals();
    assert_eq!(kept[0].0, OMITTED_CONTENT);
    assert!(!kept[0].1.contains(SECRET), "the history line");
}

#[test]
fn the_audit_rows_written_before_are_repaired_once_with_their_copies() {
    let fixture = Fixture::new();
    fixture.mark_the_timeline_repaired();
    for text in with_a_secret() {
        fixture.old_rows(&text, &text);
    }
    fixture.old_rows("npm install", "look for the login code");
    let clean = (fixture.refusals().pop(), fixture.subagents().pop());

    let snapshot = fixture.data.path().join(format!(
        "{}.pre-v114.{}.db",
        crate::app_names::snapshot_prefix(),
        uuid::Uuid::new_v4()
    ));
    fixture
        .service
        .connection()
        .unwrap()
        .execute("VACUUM INTO ?1", [snapshot.to_string_lossy().as_ref()])
        .unwrap();
    assert!(holds(&snapshot, SECRET));
    let database = fixture.service.database_path().to_path_buf();
    let mut log = database.clone().into_os_string();
    log.push("-wal");
    let log = std::path::PathBuf::from(log);
    assert!(holds(&database, SECRET) || holds(&log, SECRET));
    // The search cache holds nothing of these tables, so it is left as it is.
    let cache = fixture.service.history_fts_cache_dir().unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("history-index.sqlite"), "kept").unwrap();

    fixture.repair();
    // What the app does at its next opening.
    fixture.service.compact_after_redaction_repair().unwrap();

    let copy = Connection::open(&snapshot).unwrap();
    for (place, rows) in [
        ("refusals", fixture.refusals()),
        ("subagents", fixture.subagents()),
        ("refusals of the snapshot", kept(&copy, REFUSALS)),
        ("subagents of the snapshot", kept(&copy, SUBAGENTS)),
    ] {
        assert_eq!(rows.len(), with_a_secret().len() + 1, "{place}");
        for (first, second) in rows {
            assert!(!first.contains(SECRET), "{place}: {first}");
            assert!(!second.contains(SECRET), "{place}: {second}");
        }
    }
    assert_eq!((fixture.refusals().pop(), fixture.subagents().pop()), clean);
    assert!(!holds(&database, SECRET), "in the database");
    assert!(!holds(&log, SECRET), "in its log");
    assert!(!holds(&snapshot, SECRET), "in the snapshot");
    assert!(cache.join("history-index.sqlite").exists());

    let repaired = (fixture.refusals(), fixture.subagents());
    assert!(!fixture.service.step_redaction_repair(2).unwrap());
    assert_eq!((fixture.refusals(), fixture.subagents()), repaired);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_background_work_of_the_app_repairs_the_audit_rows() {
    let fixture = Fixture::new();
    fixture.mark_the_timeline_repaired();
    let text = format!("deploy --password={SECRET}");
    fixture.old_rows(&text, &text);
    let stop = tokio_util::sync::CancellationToken::new();
    let worker = tokio::spawn({
        let (service, stop) = (fixture.service.clone(), stop.clone());
        async move { service.run_job_worker_until(stop).await }
    });
    let dirty = || {
        let rows = [fixture.refusals(), fixture.subagents()].concat();
        rows.iter()
            .any(|(first, second)| first.contains(SECRET) || second.contains(SECRET))
    };
    let repaired = async {
        while dirty() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    let waited = tokio::time::timeout(std::time::Duration::from_secs(30), repaired).await;
    stop.cancel();
    worker.await.unwrap();
    assert!(waited.is_ok());
}
