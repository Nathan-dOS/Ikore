#![allow(
    clippy::unwrap_used,
    reason = "The tests write rows by hand and fail at once when a fixture is wrong"
)]

use rusqlite::params;

use super::*;
use crate::persistence_service::{CreatePulsationRequest, EnsureProjectForWorkspaceRequest};

struct Fixture {
    _data: tempfile::TempDir,
    _workspace: tempfile::TempDir,
    service: PersistenceService,
    project: String,
}

const DEFINITION: &str = r#"{"name":"Security review","agents":[
    {"id":"first","displayName":"Cedar"},{"id":"second"}]}"#;

/// `minute` after noon of one day.
fn at(minute: i64) -> String {
    format!("2026-12-20T12:{minute:02}:00Z")
}

fn minute(minute: i64) -> i64 {
    ms(&at(minute)).unwrap()
}

impl Fixture {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let project = service
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                preferred_name: Some("ikore".into()),
            })
            .unwrap()
            .project
            .id;
        Self {
            _data: data,
            _workspace: workspace,
            service,
            project,
        }
    }

    fn sql(&self, sql: &str, params: impl rusqlite::Params) {
        self.service
            .connection()
            .unwrap()
            .execute(sql, params)
            .unwrap();
    }

    fn run(&self, id: &str, pipeline: &str, status: &str, from: i64, to: Option<i64>) {
        self.sql(
            "INSERT INTO pipeline_executions(id, project_id, pipeline_id, storage, relative_path,
                 branch, content_sha256, definition_json, trigger_kind, origin, status, created_at,
                 updated_at, finished_at)
             VALUES(?1, ?2, ?3, 'repository', 'x', 'feat/zoom', 'sha', ?4, 'manual', 'developer',
                    ?5, ?6, ?6, ?7)",
            params![
                id,
                self.project,
                pipeline,
                DEFINITION,
                status,
                at(from),
                to.map(at)
            ],
        );
    }

    fn turn(
        &self,
        run: &str,
        agent: &str,
        index: u32,
        status: &str,
        from: Option<i64>,
        to: Option<i64>,
    ) {
        self.sql(
            "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index, agent_version,
                 agent_json, status, created_at, started_at, finished_at)
             VALUES(?1, ?2, ?3, ?4, 'v', ?5, ?6, ?7, ?8, ?9)",
            params![
                format!("{run}-{agent}-{index}"),
                run,
                agent,
                index,
                if agent == "first" {
                    r#"{"displayName":"Cedar","agent":{"backend":"claude","model":"opus"}}"#
                } else {
                    r#"{"agent":{"backend":"codex"}}"#
                },
                status,
                at(from.unwrap_or(0)),
                from.map(at),
                to.map(at)
            ],
        );
    }

    fn history(&self) -> Vec<RunHistory> {
        let history = self
            .service
            .pulse_history(&self.project, &at(0), 100)
            .unwrap();
        assert!(!history.truncated);
        history.runs
    }

    fn pulsation(&self, events: &[(&str, Option<&str>, i64)], reason: Option<&str>) -> String {
        let id = self
            .service
            .create_pulsation(CreatePulsationRequest {
                project_id: self.project.clone(),
                feature_name: "Sidebar order".into(),
            })
            .unwrap()
            .pulsation
            .id;
        self.sql("DELETE FROM pulse_events WHERE pulsation_id = ?1", [&id]);
        for (index, (status, stage, when)) in events.iter().enumerate() {
            self.sql(
                "INSERT INTO pulse_events(id, pulsation_id, event_type, to_status, to_stage,
                     created_at) VALUES(?1, ?2, 'moved', ?3, ?4, ?5)",
                params![format!("{id}-{index}"), id, status, stage, at(*when)],
            );
        }
        let (status, _, last) = events.last().unwrap();
        self.sql(
            "UPDATE pulsations SET status = ?2, created_at = ?3, updated_at = ?4,
                 terminal_reason = ?5 WHERE id = ?1",
            params![id, status, at(events[0].2), at(*last), reason],
        );
        id
    }
}

#[test]
fn a_run_says_when_each_agent_worked_and_what_it_waited_for() {
    let fixture = Fixture::new();
    fixture.run("run", "security", "completed", 1, Some(30));
    fixture.turn("run", "first", 1, "completed", Some(2), Some(5));
    fixture.turn("run", "second", 1, "failed", Some(5), Some(8));
    fixture.turn("run", "second", 2, "completed", Some(12), Some(15));
    fixture.sql(
        "INSERT INTO pipeline_node_waits(node_run_id, execution_id, agent_id, reason, not_before,
             detail, created_at) VALUES('run-second-2', 'run', 'second', 'quota', ?1, '', ?2)",
        [at(12), at(8)],
    );
    fixture.sql(
        "INSERT INTO pipeline_checkpoints(id, execution_id, project_id, agent_id, node_run_id,
             agent_version, kind, state, host_tree_json, created_at, resolved_at)
         VALUES('c', 'run', ?1, 'second', 'run-second-2', 'v', 'agent_review', 'approved', '{}',
                ?2, ?3)",
        params![fixture.project, at(15), at(29)],
    );
    let runs = fixture.history();
    let run = &runs[0];
    assert_eq!(run.pipeline_name, "Security review");
    assert_eq!(run.branch.as_deref(), Some("feat/zoom"));
    assert_eq!(run.status, SessionStatus::Completed);
    assert_eq!(run.roster, ["first", "second"]);
    assert_eq!((run.start_ms, run.end_ms), (minute(1), Some(minute(30))));
    let [first, second] = &run.agents[..] else {
        panic!("{:?}", run.agents);
    };
    assert_eq!(
        (&*first.name, first.model.as_deref()),
        ("Cedar", Some("opus"))
    );
    assert_eq!(
        (&*second.name, second.model.as_deref()),
        ("second", Some("codex"))
    );
    assert_eq!(second.turns.len(), 2);
    assert_eq!(second.turns[0].end, TurnEnd::Failed);
    assert_eq!(second.turns[1].end, TurnEnd::Done);
    let waits: Vec<_> = second
        .waits
        .iter()
        .map(|wait| (wait.wait, wait.start_ms, wait.end_ms))
        .collect();
    assert_eq!(
        waits,
        [
            (WaitFor::Quota, minute(8), Some(minute(12))),
            (WaitFor::Review, minute(15), Some(minute(29))),
        ]
    );
    // Nothing said how many tokens they used: that is not a zero.
    assert_eq!(second.tokens, None);
}

#[test]
fn a_question_to_another_agent_is_a_run_of_its_own_that_comes_back() {
    let fixture = Fixture::new();
    fixture.run("asker", "security", "running", 1, None);
    fixture.turn("asker", "first", 1, "completed", Some(2), Some(5));
    fixture.run("answer", "security", "completed", 5, Some(9));
    fixture.turn("answer", "second", 1, "completed", Some(5), Some(9));
    fixture.run("other", "commit", "completed", 5, Some(7));
    for (child, kind) in [("answer", "call"), ("other", "emit")] {
        fixture.sql(
            "INSERT INTO pipeline_execution_links(execution_id, parent_execution_id,
                 parent_node_run_id, kind, source_pipeline_id, hop_count, created_at)
             VALUES(?1, 'asker', 'asker-first-1', ?2, 'security', 1, ?3)",
            [child, kind, &at(6)],
        );
    }
    fixture.sql(
        "INSERT INTO pipeline_calls(id, project_id, caller_execution_id, caller_agent_id,
             caller_node_run_id, resume_node_run_id, callee_pipeline_id, callee_execution_id,
             on_cancel, state, message_json, created_at, updated_at)
         VALUES('asker-first-1', ?1, 'asker', 'first', 'asker-first-1', 'asker-first-2',
                'security', 'answer', 'ask', 'answered', '{}', ?2, ?3)",
        params![fixture.project, at(5), at(10)],
    );
    let runs = fixture.history();
    let run = |id: &str| runs.iter().find(|run| run.id == id).unwrap();
    assert_eq!(
        run("answer").origin,
        Some(RunOrigin {
            run_id: "asker".into(),
            agent_id: Some("first".into()),
            kind: RunLinkKind::Consultation,
            fired_ms: minute(5),
            returned_ms: Some(minute(10)),
        })
    );
    let other = run("other").origin.as_ref().unwrap();
    assert_eq!((other.kind, other.returned_ms), (RunLinkKind::Emit, None));
    // The caller waited for the answer without a turn of its own: its slot was free.
    let asker = run("asker").agents.iter().find(|a| a.agent_id == "first");
    let asker = asker.unwrap();
    assert_eq!(asker.waits[0].wait, WaitFor::Call);
    assert_eq!(asker.waits[0].end_ms, Some(minute(10)));
    assert!(
        asker
            .turns
            .iter()
            .all(|turn| turn.end_ms <= Some(minute(5)))
    );
}

#[test]
fn a_pulsation_is_rebuilt_from_its_transitions() {
    let fixture = Fixture::new();
    fixture.pulsation(
        &[
            ("planning", Some("Intake"), 1),
            ("running", Some("SPECIFICATION"), 3),
            ("checkpoint", Some("SPECIFICATION"), 6),
            ("running", Some("SPECIFICATION"), 9),
            ("running", Some("Code"), 11),
            ("failed", Some("Code"), 20),
        ],
        None,
    );
    let runs = fixture.history();
    let run = &runs[0];
    assert_eq!(run.pipeline_id, IMPLEMENTATION_PIPELINE);
    assert_eq!(run.title.as_deref(), Some("Sidebar order"));
    assert_eq!(
        (run.status, run.end_ms),
        (SessionStatus::Failed, Some(minute(20)))
    );
    let turns: Vec<_> = run
        .agents
        .iter()
        .flat_map(|agent| {
            agent
                .turns
                .iter()
                .map(|turn| (&*agent.agent_id, turn.start_ms, turn.end_ms, turn.end))
        })
        .collect();
    assert_eq!(
        turns,
        [
            ("intake", minute(1), Some(minute(3)), TurnEnd::Done),
            ("specification", minute(3), Some(minute(6)), TurnEnd::Done),
            ("specification", minute(9), Some(minute(11)), TurnEnd::Done),
            ("code", minute(11), Some(minute(20)), TurnEnd::Failed),
        ]
    );
    let review = &run.agents[1].waits;
    assert_eq!(review.len(), 1);
    assert_eq!(
        (review[0].wait, review[0].start_ms, review[0].end_ms),
        (WaitFor::Review, minute(6), Some(minute(9)))
    );
}

#[test]
fn a_pulsation_the_developer_stopped_did_not_fail_and_one_that_waits_is_open() {
    let fixture = Fixture::new();
    fixture.pulsation(
        &[
            ("running", Some("Intake"), 1),
            ("failed", Some("Intake"), 4),
        ],
        Some("user_cancel"),
    );
    fixture.pulsation(
        &[
            ("running", Some("Intake"), 5),
            ("checkpoint", Some("Intake"), 8),
        ],
        None,
    );
    let runs = fixture.history();
    assert_eq!(runs[0].status, SessionStatus::Cancelled);
    assert_eq!(runs[0].agents[0].turns[0].end, TurnEnd::Cancelled);
    assert_eq!(runs[0].error, None);
    assert_eq!(
        (runs[1].status, runs[1].end_ms),
        (SessionStatus::NeedsYou, None)
    );
    assert_eq!(runs[1].agents[0].waits[0].end_ms, None);
}

#[test]
fn what_a_pulsation_starts_belongs_to_it() {
    let fixture = Fixture::new();
    let pulse = fixture.pulsation(
        &[
            ("running", Some("Intake"), 1),
            ("done", Some("Integrator"), 9),
        ],
        None,
    );
    fixture.sql(
        "INSERT INTO pipeline_trigger_outbox(id, project_id, pulsation_id, event, state_version,
             created_at) VALUES('event', ?1, ?2, 'pulsation_done', 1, ?3)",
        params![fixture.project, pulse, at(9)],
    );
    fixture.run("learning", "learning", "completed", 10, Some(12));
    fixture.sql(
        "UPDATE pipeline_executions SET trigger_kind = 'default_event', trigger_key = 'event',
             origin = 'background' WHERE id = 'learning'",
        [],
    );
    // A payload that names it says the same, for the defaults that keep a key of their own.
    fixture.run("chart", "sky-chart", "completed", 11, Some(12));
    fixture.sql(
        "UPDATE pipeline_executions SET trigger_key = 'sky-chart:1', trigger_payload = ?1
          WHERE id = 'chart'",
        [format!(r#"{{"pulsation":{{"id":"{pulse}"}}}}"#)],
    );
    // And one that is not JSON says nothing.
    fixture.run("odd", "odd", "completed", 11, Some(12));
    fixture.sql(
        "UPDATE pipeline_executions SET trigger_payload = 'text' WHERE id = 'odd'",
        [],
    );
    let runs = fixture.history();
    let origin = |id: &str| {
        let run = runs.iter().find(|run| run.id == id).unwrap();
        run.origin.as_ref().map(|origin| origin.run_id.clone())
    };
    assert_eq!(origin("learning"), Some(pulse.clone()));
    assert_eq!(origin("chart"), Some(pulse));
    assert_eq!(origin("odd"), None);
    assert!(
        runs.iter()
            .find(|run| run.id == "learning")
            .unwrap()
            .background
    );
}

#[test]
fn the_window_leaves_old_runs_out_and_says_when_there_are_more() {
    let fixture = Fixture::new();
    for index in 0..4 {
        let id = format!("run-{index}");
        fixture.run(&id, "security", "completed", index, Some(index + 1));
    }
    fixture.run("open", "security", "running", 0, None);
    let read = |since: i64, limit: usize| {
        fixture
            .service
            .pulse_history(&fixture.project, &at(since), limit)
            .unwrap()
    };
    let recent = read(3, 10);
    let ids: Vec<_> = recent.runs.iter().map(|run| &*run.id).collect();
    // What still runs is always there, however long ago it began.
    assert_eq!(ids, ["open", "run-2", "run-3"]);
    assert!(!recent.truncated);
    let newest = read(0, 2);
    assert_eq!(newest.runs.len(), 2);
    assert!(newest.truncated);
    assert!(
        fixture
            .service
            .pulse_history("another", &at(0), 10)
            .unwrap()
            .runs
            .is_empty()
    );
}

/// A run the app left in the middle did not go on until now, and one the developer runs again is
/// a cause of its own, whatever its message came from.
#[test]
fn an_interrupted_run_ended_and_a_rerun_begins_a_pulse_of_its_own() {
    let fixture = Fixture::new();
    fixture.run("parent", "build", "completed", 1, Some(4));
    fixture.turn("parent", "first", 1, "completed", Some(1), Some(4));
    for id in ["child", "again"] {
        fixture.run(id, "review", "completed", 5, Some(8));
        fixture.sql(
            "INSERT INTO pipeline_execution_links(execution_id, parent_execution_id,
                 parent_node_run_id, kind, source_pipeline_id, hop_count, created_at)
             VALUES(?1, 'parent', 'parent-first-1', 'emit', 'build', 1, ?2)",
            params![id, at(4)],
        );
    }
    fixture.sql(
        "UPDATE pipeline_executions SET trigger_kind = 'rerun' WHERE id = 'again'",
        [],
    );
    fixture.turn("again", "first", 1, "reused", Some(1), Some(4));
    fixture.run("left", "build", "interrupted", 10, None);
    fixture.sql(
        "UPDATE pipeline_executions SET updated_at = ?1 WHERE id = 'left'",
        [at(12)],
    );
    let runs = fixture.history();
    let run = |id: &str| runs.iter().find(|run| run.id == id).unwrap();
    assert_eq!(run("child").origin.as_ref().unwrap().run_id, "parent");
    assert_eq!(run("again").origin, None);
    assert!(run("again").agents.is_empty(), "done in another run");
    assert_eq!(run("left").end_ms, Some(minute(12)));
}
