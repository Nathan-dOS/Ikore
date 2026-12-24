#![allow(
    clippy::unwrap_used,
    reason = "The tests write rows by hand and fail at once when a fixture is wrong"
)]

use ikore_contracts::identity::AgentId;
use ikore_terminal::host::TimelineRunMetadata;
use ikore_terminal::{ActionStatus, EventDetailV1, TerminalEvent, TerminalEventKind};
use serde_json::{Value, json};

use crate::host::timeline::{
    TimelineEventInput, TimelineEventKind, TimelineTokenUsage, append_terminal_events_in_tx,
};
use crate::persistence_service::{EnsureProjectForWorkspaceRequest, PersistenceService};

/// A made-up value: nothing here opens anything.
const SECRET: &str = "fakevalue123456";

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
                preferred_name: Some("redaction".into()),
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

    /// An event the app writes itself, and the payload kept of it.
    fn app_event(&self, run: &str, payload: Value) -> String {
        self.service
            .append_timeline_event(&TimelineEventInput {
                execution_id: run.into(),
                run_id: run.into(),
                project_id: self.project.clone(),
                agent_id: AgentId::try_new("probe").unwrap(),
                agent_label_at_event: None,
                sequence: 0,
                kind: TimelineEventKind::Warning,
                occurred_at: "2026-12-24T12:00:00Z".into(),
                tokens: TimelineTokenUsage::default(),
                summary: "probe".into(),
                payload,
                identifiers: vec![],
            })
            .unwrap();
        self.payload(run)
    }

    fn payload(&self, run: &str) -> String {
        self.service
            .connection()
            .unwrap()
            .query_row(
                "SELECT payload_json FROM execution_timeline_events WHERE run_id = ?1",
                [run],
                |row| row.get(0),
            )
            .unwrap()
    }
}

fn parsed(payload: &str) -> Value {
    serde_json::from_str(payload).unwrap_or_else(|error| panic!("{error}: {payload}"))
}

#[test]
fn an_event_of_the_app_hides_a_quoted_secret_and_stays_json() {
    let fixture = Fixture::new();
    for (run, payload) in [
        ("env", json!({"content": format!("API_KEY=\"{SECRET}\"")})),
        (
            "code",
            json!({"content": format!("let token = \"{SECRET}\";")}),
        ),
        (
            "file",
            json!({"content": format!("{{\"password\": \"{SECRET}\"}}")}),
        ),
        ("field", json!({"password": SECRET})),
        ("nested", json!({"a": [{"client_secret": SECRET}]})),
        ("number", json!({"token": 918_273_645})),
    ] {
        let kept = fixture.app_event(run, payload);
        parsed(&kept);
        assert!(!kept.contains(SECRET), "{run}: {kept}");
        assert!(!kept.contains("918273645"), "{run}: {kept}");
        assert!(kept.contains("<REDACTED_SECRET:"), "{run}: {kept}");
    }
}

#[test]
fn a_frame_of_a_cli_that_was_cleaned_keeps_its_json_and_its_exit_code() {
    let fixture = Fixture::new();
    // What the terminal keeps: the frame already redacted once, as text.
    let content = crate::secret_redactor::redact_secrets(&format!("let token = \"{SECRET}\";"))
        .unwrap()
        .text;
    let event = TerminalEvent {
        id: "frame".into(),
        run_id: "cli".into(),
        sequence: 1,
        kind: TerminalEventKind::ToolResult,
        stream: None,
        content: content.clone(),
        redaction_count: 1,
        redaction_categories: vec![],
        created_at: "2026-12-24T12:00:00Z".into(),
        detail: Some(EventDetailV1::ActionResult {
            v: 1,
            ordinal: 1,
            status: ActionStatus::Error,
            exit_code: Some(7),
            lines: Some(1),
            bytes: Some(1),
            duration_ms: Some(1),
        }),
        observed_at: None,
    };
    append_terminal_events_in_tx(
        &fixture.service.connection().unwrap(),
        &TimelineRunMetadata {
            run_id: "cli".into(),
            project_id: fixture.project.clone(),
            execution_id: "cli".into(),
            agent_role: None,
            slot_id: "cli".into(),
            agent_run_id: None,
        },
        &[event],
    )
    .unwrap();
    let kept = parsed(&fixture.payload("cli"));
    assert_eq!(kept["content"], content.as_str());
    assert_eq!(kept["detail"]["exit_code"], 7);
}

#[test]
fn a_name_that_only_looks_like_a_secret_is_left_alone() {
    let fixture = Fixture::new();
    let payload = json!({
        "inputTokens": 5,
        "tokens": 7,
        "path": "src/token.rs",
        "action": "changed protected check files: a.rs",
    });
    assert_eq!(
        parsed(&fixture.app_event("plain", payload.clone())),
        payload
    );
}

/// A payload as the app wrote it before: serialized first, redacted after.
fn old_redaction(payload: &Value) -> String {
    crate::secret_redactor::redact_secrets(&serde_json::to_string(payload).unwrap())
        .unwrap()
        .text
}

impl Fixture {
    fn old_row(&self, run: &str, payload: &str) {
        self.service
            .connection()
            .unwrap()
            .execute(
                "INSERT INTO execution_timeline_events(execution_id, run_id, project_id, agent_id,
                     agent_label_at_event, sequence, event_kind, occurred_at, summary,
                     payload_json)
                 VALUES(?1, ?1, ?2, 'probe', 'probe', 1, 'error', '2026-12-24T12:00:00Z',
                        'probe', ?3)",
                rusqlite::params![run, self.project, payload],
            )
            .unwrap();
    }

    /// A frame the terminal kept, already cleaned as text, and the row written from it.
    fn old_frame(&self, content: &str) -> String {
        let detail = serde_json::to_value(EventDetailV1::ActionResult {
            v: 1,
            ordinal: 1,
            status: ActionStatus::Error,
            exit_code: Some(7),
            lines: Some(1),
            bytes: Some(1),
            duration_ms: Some(1),
        })
        .unwrap();
        let db = self.service.connection().unwrap();
        db.execute(
            "INSERT INTO terminal_runs(id, project_id, slot_kind, free_form_slot_id,
                 free_form_label, origin, execution_mode, backend, model, status, created_at,
                 updated_at)
             VALUES('cli', ?1, 'free_form', 'cli', 'Console', 'manual', 'cli_process', 'codex',
                    'gpt', 'completed', 'now', 'now')",
            [&self.project],
        )
        .unwrap();
        db.execute(
            "INSERT INTO terminal_events(id, run_id, sequence, kind, content, created_at,
                 detail_json)
             VALUES('frame', 'cli', 1, 'tool_result', ?1, 'now', ?2)",
            rusqlite::params![content, detail.to_string()],
        )
        .unwrap();
        let old = old_redaction(&json!({
            "source": "cli_terminal",
            "terminalEventId": "frame",
            "terminalKind": "tool_result",
            "stream": null,
            "content": content,
            "detail": detail,
        }));
        self.old_row("cli", &old);
        old
    }

    fn repair(&self) {
        // Two rows at a time, so the repair goes on where it stopped.
        for _ in 0..50 {
            if !self.service.step_timeline_redaction_repair(2).unwrap() {
                return;
            }
        }
        panic!("the repair never finished");
    }
}

fn holds(path: &std::path::Path, text: &str) -> bool {
    std::fs::read(path).is_ok_and(|bytes| {
        bytes
            .windows(text.len())
            .any(|window| window == text.as_bytes())
    })
}

fn every_payload(db: &rusqlite::Connection) -> Vec<(String, String)> {
    db.prepare("SELECT run_id, payload_json FROM execution_timeline_events ORDER BY id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn the_rows_written_before_are_repaired_once_with_their_copies() {
    let fixture = Fixture::new();
    let content = crate::secret_redactor::redact_secrets(&format!("let token = \"{SECRET}\";"))
        .unwrap()
        .text;
    let frame = fixture.old_frame(&content);
    let broken = old_redaction(&json!({
        "source": "host_subagent",
        "taskSummary": format!("ran with API_KEY=\"{SECRET}\""),
    }));
    let readable = old_redaction(&json!({
        "source": "host_permissions",
        "action": format!("{{\"password\": \"{SECRET}\"}}"),
    }));
    let clean = json!({"source": "host_compaction", "backend": "codex"}).to_string();
    // What the old redaction did, so the repair has something to do.
    assert!(serde_json::from_str::<Value>(&frame).is_err(), "{frame}");
    assert!(serde_json::from_str::<Value>(&broken).is_err(), "{broken}");
    assert!(broken.contains(SECRET) && readable.contains(SECRET));
    fixture.old_row("broken", &broken);
    fixture.old_row("readable", &readable);
    fixture.old_row("clean", &clean);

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
    let cache = fixture.service.history_fts_cache_dir().unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("history-index.sqlite"), "stale").unwrap();

    fixture.repair();
    // What the app does at its next opening.
    fixture.service.compact_after_redaction_repair().unwrap();

    let db = fixture.service.connection().unwrap();
    let kept = every_payload(&db);
    for (run, payload) in &kept {
        parsed(payload);
        assert!(!payload.contains(SECRET), "{run}: {payload}");
    }
    let of = |run: &str| parsed(&kept.iter().find(|row| row.0 == run).unwrap().1);
    assert_eq!(of("cli")["content"], content.as_str());
    assert_eq!(of("cli")["detail"]["exit_code"], 7);
    assert_eq!(
        of("broken"),
        json!({"source": "host_subagent", "withheld": "redaction_repair"})
    );
    assert_eq!(of("readable")["source"], "host_permissions");
    assert_eq!(kept.iter().find(|row| row.0 == "clean").unwrap().1, clean);

    assert!(!holds(&database, SECRET), "in the database");
    assert!(!holds(&log, SECRET), "in its log");
    assert!(!holds(&snapshot, SECRET), "in the snapshot");
    // Nothing of the copy is left, nor a log of the file it replaced.
    for entry in std::fs::read_dir(fixture.data.path()).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.starts_with(".repair-"), "{name}");
        assert!(
            !name.contains(".pre-v114.") || name.ends_with(".db"),
            "{name}"
        );
    }
    let copy = rusqlite::Connection::open(&snapshot).unwrap();
    for (run, payload) in every_payload(&copy) {
        parsed(&payload);
        assert!(!payload.contains(SECRET), "snapshot {run}");
    }
    assert!(!cache.join("history-index.sqlite").exists());
    assert!(!fixture.service.step_timeline_redaction_repair(2).unwrap());
}

#[test]
fn only_the_snapshots_of_the_app_are_taken_for_snapshots() {
    let id = uuid::Uuid::new_v4();
    for name in [
        format!("ikore.pre-v114.{id}.db"),
        format!("hard-vibe-code.after-deletion.{id}.db"),
    ] {
        assert!(crate::app_names::is_snapshot_name(&name), "{name}");
    }
    for name in [
        "ikore.db".to_owned(),
        format!("notes.pre-v1.{id}.db"),
        "ikore.pre-v114.backup.db".to_owned(),
    ] {
        assert!(!crate::app_names::is_snapshot_name(&name), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_background_work_of_the_app_repairs_what_was_written_before() {
    let fixture = Fixture::new();
    let broken = old_redaction(&json!({
        "source": "host_subagent",
        "taskSummary": format!("ran with API_KEY=\"{SECRET}\""),
    }));
    fixture.old_row("broken", &broken);
    let stop = tokio_util::sync::CancellationToken::new();
    let worker = tokio::spawn({
        let (service, stop) = (fixture.service.clone(), stop.clone());
        async move { service.run_job_worker_until(stop).await }
    });
    let repaired = async {
        while fixture.payload("broken").contains(SECRET) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    let waited = tokio::time::timeout(std::time::Duration::from_secs(30), repaired).await;
    stop.cancel();
    worker.await.unwrap();
    assert!(waited.is_ok(), "{}", fixture.payload("broken"));
    parsed(&fixture.payload("broken"));
}
