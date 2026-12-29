#![allow(
    clippy::unwrap_used,
    reason = "The tests write rows by hand and fail at once when a fixture is wrong"
)]

use ikore_terminal::{EventDetailV1, TerminalEvent, TerminalEventKind};
use rusqlite::params;

use super::*;
use crate::host::timeline::{TimelineEventInput, TimelineTokenUsage, append_terminal_events_in_tx};
use crate::persistence_service::EnsureProjectForWorkspaceRequest;

const DEFINITION: &str = r#"{"name":"Security review","agents":[
    {"id":"first","displayName":"Cedar"},{"id":"second"}]}"#;

fn at(minute: i64) -> String {
    format!("2026-12-20T12:{minute:02}:00.000Z")
}

fn minute(minute: i64) -> i64 {
    ms(&at(minute)).unwrap()
}

struct Fixture {
    _data: tempfile::TempDir,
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

    fn execution(&self, id: &str, status: &str, from: i64, to: Option<i64>) {
        self.sql(
            "INSERT INTO pipeline_executions(id, project_id, pipeline_id, storage, relative_path,
                 branch, content_sha256, definition_json, trigger_kind, origin, status, created_at,
                 updated_at, finished_at)
             VALUES(?1, ?2, 'security', 'repository', 'x', 'feat/zoom', 'sha', ?3, 'manual',
                    'developer', ?4, ?5, ?5, ?6)",
            params![id, self.project, DEFINITION, status, at(from), to.map(at)],
        );
    }

    /// A session of a CLI, on its own or for the node of an execution.
    fn session(&self, id: &str, status: &str, from: i64, to: Option<i64>) {
        self.sql(
            "INSERT INTO terminal_runs(id, project_id, slot_kind, free_form_slot_id,
                 free_form_label, origin, execution_mode, backend, model, status, exit_code,
                 created_at, started_at, finished_at, updated_at)
             VALUES(?1, ?2, 'free_form', ?1, 'Console', 'manual', 'cli_process', 'codex', 'gpt',
                    ?3, ?4, ?5, ?5, ?6, ?5)",
            params![
                id,
                self.project,
                status,
                (status == "failed").then_some(100),
                at(from),
                to.map(at)
            ],
        );
    }

    fn node(&self, run: &str, agent: &str, session: &str, from: i64, to: Option<i64>) {
        self.sql(
            "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index, agent_version,
                 agent_json, status, terminal_run_id, created_at, started_at, finished_at)
             VALUES(?1, ?2, ?3, 1, 'v', ?4, ?5, ?6, ?7, ?7, ?8)",
            params![
                format!("{run}-{agent}"),
                run,
                agent,
                r#"{"displayName":"Cedar"}"#,
                if to.is_some() { "completed" } else { "running" },
                session,
                at(from),
                to.map(at)
            ],
        );
    }

    /// Frames of a session as the terminal keeps them, with their place in the timeline.
    fn frames(
        &self,
        session: &str,
        execution: &str,
        frames: &[(TerminalEventKind, &str, Option<EventDetailV1>, i64)],
    ) {
        let events: Vec<TerminalEvent> = frames
            .iter()
            .enumerate()
            .map(|(index, (kind, content, detail, when))| TerminalEvent {
                id: format!("{session}-{index}"),
                run_id: session.into(),
                sequence: index as u64 + 1,
                kind: *kind,
                stream: None,
                content: (*content).into(),
                redaction_count: 0,
                redaction_categories: Vec::new(),
                created_at: at(*when),
                detail: detail.clone(),
                observed_at: Some(at(*when)),
            })
            .collect();
        for event in &events {
            self.sql(
                "INSERT INTO terminal_events(id, run_id, sequence, kind, content, created_at,
                     detail_json, observed_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?6)",
                params![
                    event.id,
                    event.run_id,
                    event.sequence,
                    event.kind.as_str(),
                    event.content,
                    event.created_at,
                    event
                        .detail
                        .as_ref()
                        .map(|detail| serde_json::to_string(detail).unwrap())
                ],
            );
        }
        let db = self.service.connection().unwrap();
        append_terminal_events_in_tx(
            &db,
            &ikore_terminal::host::TimelineRunMetadata {
                run_id: session.into(),
                project_id: self.project.clone(),
                execution_id: execution.into(),
                agent_role: None,
                slot_id: session.into(),
                agent_run_id: None,
            },
            &events,
        )
        .unwrap();
    }

    fn host_event(
        &self,
        execution: &str,
        agent: &str,
        kind: TimelineEventKind,
        summary: &str,
        when: i64,
    ) {
        self.service
            .append_timeline_event(&TimelineEventInput {
                execution_id: execution.into(),
                run_id: format!("host-permission:{execution}"),
                project_id: self.project.clone(),
                agent_id: crate::host::agent_names::coerce_agent_id(agent),
                agent_label_at_event: Some(agent.into()),
                sequence: 0,
                kind,
                occurred_at: at(when),
                tokens: TimelineTokenUsage::default(),
                summary: summary.into(),
                payload: serde_json::json!({"source": "host_permissions", "action": "cargo clean"}),
                identifiers: vec![],
            })
            .unwrap();
    }

    fn tokens(&self, session: &str, unit: &str, input: Option<i64>, output: Option<i64>) {
        self.sql(
            "INSERT INTO token_usage_records(source_kind, source_id, unit_key, project_id,
                 transport, provider_id, input_tokens, output_tokens, total_tokens, quality,
                 started_at, updated_at)
             VALUES('terminal_run', ?1, ?2, ?3, 'cli', 'codex', ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                session,
                unit,
                self.project,
                input,
                output,
                input.zip(output).map(|(a, b)| a + b),
                if input.is_some() {
                    "complete"
                } else {
                    "unavailable"
                },
                at(1)
            ],
        );
    }

    fn read(&self) -> LogsReading {
        self.service
            .logs_reading(
                &self.project,
                &LogsQuery {
                    since: at(0),
                    most_runs: 100,
                },
            )
            .unwrap()
    }
}

fn call(ordinal: u32, tool: ToolKind, name: &str) -> Option<EventDetailV1> {
    Some(EventDetailV1::ActionCall {
        v: 1,
        ordinal,
        kind: tool,
        name: name.into(),
    })
}

fn result(ordinal: u32, exit_code: i32) -> Option<EventDetailV1> {
    Some(EventDetailV1::ActionResult {
        v: 1,
        ordinal,
        status: if exit_code == 0 {
            ActionStatus::Ok
        } else {
            ActionStatus::Error
        },
        exit_code: Some(exit_code),
        lines: Some(2),
        bytes: Some(20),
        duration_ms: Some(41_000),
    })
}

#[test]
fn a_session_of_a_node_carries_the_agent_the_execution_and_what_it_did() {
    let fixture = Fixture::new();
    fixture.execution("run-1", "completed", 1, Some(9));
    fixture.session("term-1", "failed", 2, Some(6));
    fixture.node("run-1", "first", "term-1", 2, Some(6));
    let output = "Starting 3 tests\nSummary [ 41.2s] 3 tests run: 1 passed, 2 failed";
    fixture.frames(
        "term-1",
        "run-1",
        &[
            (TerminalEventKind::Message, "I will run the tests.", None, 2),
            (
                TerminalEventKind::ToolUse,
                "Bash · cargo test-ui",
                call(1, ToolKind::Shell, "Bash"),
                3,
            ),
            (TerminalEventKind::ToolResult, output, result(1, 100), 4),
        ],
    );
    fixture.tokens("term-1", "turn-1", Some(900), Some(100));
    fixture.tokens("term-1", "turn-2", None, None);

    let reading = fixture.read();
    assert!(!reading.truncated);
    let run = &reading.runs[0];
    assert_eq!(
        (run.agent.as_str(), run.agent_id.as_str(), run.number),
        ("Cedar", "first", Some(1))
    );
    assert_eq!(
        (run.pipeline.as_str(), run.branch.as_deref(), run.status),
        ("Security review", Some("feat/zoom"), LogRunStatus::Failed)
    );
    assert_eq!(
        (run.start_ms, run.end_ms, run.exit_code),
        (minute(2), Some(minute(6)), Some(100))
    );
    // One turn was measured and the other was not: the total says it is partial, and the turn
    // that was not measured is absent, never a zero.
    assert_eq!(
        run.tokens,
        Some(LogTokens {
            input: 900,
            output: 100,
            total: 1_000,
            partial: true
        })
    );
    assert_eq!(run.turn_tokens, vec![Some(1_000), None]);
    assert_eq!(run.cost_usd, None, "a CLI session has no price");

    assert_eq!(reading.events.len(), 3);
    assert!(reading.events.iter().all(|event| event.run_id == "term-1"));
    assert_eq!(
        reading.events[1].step,
        Some(LogStep::Call {
            ordinal: 1,
            tool: ToolKind::Shell,
            name: "Bash".into()
        })
    );
    // Only the failure keeps its end, where the test run sums itself up.
    assert!(reading.events[0].excerpt.is_none());
    assert!(
        reading.events[2]
            .excerpt
            .as_deref()
            .is_some_and(|text| text.contains("2 failed"))
    );
    assert_eq!(reading.events[2].kind, TimelineEventKind::Error);
}

#[test]
fn an_unmeasured_session_keeps_no_tokens_and_a_free_one_keeps_its_name() {
    let fixture = Fixture::new();
    fixture.session("term-1", "completed", 1, Some(3));
    let reading = fixture.read();
    let run = &reading.runs[0];
    assert_eq!(run.tokens, None);
    assert_eq!(
        (run.agent.as_str(), run.pipeline.as_str(), run.number),
        ("Console", "Manual", None)
    );
    assert_eq!(run.status, LogRunStatus::Done);
}

#[test]
fn what_the_app_wrote_lands_on_the_run_that_was_going_then() {
    let fixture = Fixture::new();
    fixture.execution("run-1", "running", 1, None);
    fixture.session("early", "completed", 2, Some(4));
    fixture.node("run-1", "first", "early", 2, Some(4));
    fixture.session("late", "running", 6, None);
    fixture.sql(
        "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index, agent_version,
             agent_json, status, terminal_run_id, created_at, started_at)
         VALUES('again', 'run-1', 'first', 2, 'v', '{}', 'running', 'late', ?1, ?1)",
        [at(6)],
    );
    fixture.host_event(
        "run-1",
        "first",
        TimelineEventKind::PermissionRefusal,
        "Permission refused: cargo clean",
        8,
    );

    let reading = fixture.read();
    let refused = reading
        .events
        .iter()
        .find(|event| event.kind == TimelineEventKind::PermissionRefusal)
        .unwrap();
    assert_eq!(refused.run_id, "late");
    assert_eq!(refused.source.as_deref(), Some("host_permissions"));
    assert_eq!(refused.data.as_ref().unwrap()["action"], "cargo clean");
}

#[test]
fn one_run_is_read_whole_with_its_request_and_only_by_its_project() {
    let fixture = Fixture::new();
    fixture.session("term-1", "completed", 1, Some(5));
    let long = "line\n".repeat(3_000);
    fixture.frames(
        "term-1",
        "term-1",
        &[(
            TerminalEventKind::ToolResult,
            long.as_str(),
            result(1, 0),
            2,
        )],
    );
    // The timeline keeps the beginning; the run keeps it all.
    let detail = fixture.service.log_run(&fixture.project, "term-1").unwrap();
    assert_eq!(detail.events.len(), 1);
    assert_eq!(detail.events[0].text, long);
    assert!(!detail.recorded);
    assert_eq!(detail.prompt, None);

    let mut recording = fixture
        .service
        .start_run_recording(&fixture.project, "", "term-1", 80, 24)
        .unwrap();
    recording.write_prompt("Do the thing.").unwrap();
    recording
        .append_at_ms(0, ikore_terminal::RecordedStream::Stdout, "hello\r\n")
        .unwrap();
    recording.finish().unwrap();
    let detail = fixture.service.log_run(&fixture.project, "term-1").unwrap();
    assert!(detail.recorded);
    assert_eq!(detail.prompt.as_deref(), Some("Do the thing."));
    let frames = fixture
        .service
        .log_recording(&fixture.project, "term-1")
        .unwrap()
        .unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].text, "hello\r\n");
    assert!(!frames[0].error_stream);

    let elsewhere = fixture.service.log_run("another", "term-1").unwrap();
    assert!(elsewhere.events.is_empty() && !elsewhere.recorded);
    assert_eq!(
        fixture.service.log_recording("another", "term-1").unwrap(),
        None
    );
}

#[test]
fn a_run_waiting_for_the_developer_says_so() {
    let fixture = Fixture::new();
    fixture.execution("run-1", "paused", 1, None);
    fixture.session("term-1", "running", 2, None);
    fixture.node("run-1", "first", "term-1", 2, None);
    fixture.sql(
        "INSERT INTO pipeline_checkpoints(id, execution_id, project_id, agent_id, node_run_id,
             agent_version, kind, state, host_tree_json, created_at)
         VALUES('c', 'run-1', ?1, 'first', 'run-1-first', 'v', 'agent_review', 'pending', '{}',
                ?2)",
        params![fixture.project, at(3)],
    );
    let reading = fixture.read();
    let run = &reading.runs[0];
    assert_eq!(run.status, LogRunStatus::NeedsYou);
    assert_eq!(run.waits.len(), 1);
    assert_eq!(run.waits[0].end_ms, None);
}

/// A call to a provider has no session: what was kept of it is read from the orchestration.
#[test]
fn a_provider_call_is_a_run_with_its_answer_and_its_refusal() {
    let fixture = Fixture::new();
    fixture.sql(
        "INSERT INTO jobs(id, pulsation_id, kind, status, created_at, updated_at, project_id,
             idempotency_key, last_error)
         VALUES('job', NULL, 'chat', 'failed', ?1, ?1, ?2, 'job', 'schema mismatch')",
        params![at(2), fixture.project],
    );
    fixture.sql(
        "INSERT INTO agent_runs(id, job_id, agent_name, status, input_tokens, output_tokens,
             provider, model, estimated_cost_usd, created_at, updated_at)
         VALUES('call', 'job', 'Intake', 'failed', 0, 12, 'openai', 'gpt', 0.0, ?1, ?1)",
        [at(2)],
    );
    fixture.sql(
        "INSERT INTO agent_run_outputs(id, agent_run_id, job_id, pulsation_id, request_payload,
             response_payload, raw_output, structured_output, validation_error, created_at,
             updated_at)
         VALUES('out', 'call', 'job', NULL, '{}', '{}', 'the answer API_KEY=hunter2hunter2',
                '{\"a\":1}', 'missing field', ?1, ?1)",
        [at(2)],
    );
    let reading = fixture.read();
    let run = &reading.runs[0];
    assert!(run.api);
    assert_eq!(run.agent_run_id.as_deref(), Some("call"));
    // Measured as zero is not the same as not measured, and the price is an estimate kept apart.
    assert_eq!(
        run.tokens,
        Some(LogTokens {
            input: 0,
            output: 12,
            total: 12,
            partial: false
        })
    );
    assert_eq!(run.cost_usd, Some(0.0));
    assert_eq!(run.error.as_deref(), Some("missing field"));

    let detail = fixture.service.log_run(&fixture.project, "call").unwrap();
    let kinds: Vec<_> = detail.events.iter().map(|event| event.kind).collect();
    assert_eq!(
        kinds,
        vec![
            TimelineEventKind::AssistantMessage,
            TimelineEventKind::Artifact,
            TimelineEventKind::Error
        ]
    );
    // Redacted on the way out, as the screen before this one showed it.
    assert!(detail.events[0].text.starts_with("the answer"));
    assert!(!detail.events[0].text.contains("hunter2"));
}

/// The redaction of secrets works on the serialized payload and can leave it unreadable; the
/// event keeps its summary and the reading goes on.
#[test]
fn an_event_whose_payload_does_not_parse_does_not_fail_the_reading() {
    let fixture = Fixture::new();
    fixture.execution("run-1", "running", 1, None);
    fixture.session("term-1", "running", 2, None);
    fixture.node("run-1", "first", "term-1", 2, None);
    fixture.host_event(
        "run-1",
        "first",
        TimelineEventKind::Warning,
        "a token was read",
        3,
    );
    fixture.sql(
        "UPDATE execution_timeline_events SET payload_json = ?1",
        [r#"{"content":"token = [REDACTED]"abc"}"#],
    );
    let reading = fixture.read();
    assert_eq!(reading.events.len(), 1);
    assert_eq!(reading.events[0].text, "a token was read");
    let detail = fixture.service.log_run(&fixture.project, "term-1").unwrap();
    assert_eq!(detail.events.len(), 1);
}

/// A node that is running, or whose CLI failed, does not name its session: the slot does.
#[test]
fn a_step_still_going_is_linked_to_its_session_by_the_slot() {
    let fixture = Fixture::new();
    fixture.execution("run-1", "running", 1, None);
    fixture.session("term-1", "running", 3, None);
    fixture.sql(
        "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index, agent_version,
             agent_json, status, created_at, started_at)
         VALUES('n', 'run-1', 'first', 1, 'v', ?1, 'running', ?2, ?2)",
        params![r#"{"displayName":"Cedar"}"#, at(2)],
    );
    let slot = format!("pipeline:{}:security:first", fixture.project);
    fixture.sql(
        "INSERT INTO terminal_slots(id, project_id, kind, label, created_at, updated_at)
         VALUES(?1, ?2, 'free_form', 'Security review', ?3, ?3)",
        params![slot, fixture.project, at(2)],
    );
    fixture.sql(
        "UPDATE terminal_runs SET slot_id = ?1 WHERE id = 'term-1'",
        [&slot],
    );
    let reading = fixture.read();
    let run = &reading.runs[0];
    assert_eq!(
        (run.agent.as_str(), run.agent_id.as_str(), run.number),
        ("Cedar", "first", Some(1))
    );
    assert_eq!(run.execution_id.as_deref(), Some("run-1"));
    assert_eq!(run.branch.as_deref(), Some("feat/zoom"));
}

#[test]
fn a_run_read_whole_keeps_what_the_app_said_of_another_agent_out() {
    let fixture = Fixture::new();
    fixture.execution("run-1", "completed", 1, Some(9));
    fixture.session("term-1", "completed", 2, Some(8));
    fixture.node("run-1", "first", "term-1", 2, Some(8));
    fixture.session("term-2", "completed", 2, Some(8));
    fixture.node("run-1", "second", "term-2", 2, Some(8));
    fixture.host_event(
        "run-1",
        "second",
        TimelineEventKind::PermissionRefusal,
        "Permission refused: cargo clean",
        5,
    );
    let first = fixture.service.log_run(&fixture.project, "term-1").unwrap();
    assert!(first.events.is_empty(), "{:?}", first.events);
    let second = fixture.service.log_run(&fixture.project, "term-2").unwrap();
    assert_eq!(second.events.len(), 1);
}

/// An answer of an MCP tool, which has no exit code.
fn answer(ordinal: u32) -> Option<EventDetailV1> {
    Some(EventDetailV1::ActionResult {
        v: 1,
        ordinal,
        status: ActionStatus::Ok,
        exit_code: None,
        lines: Some(1),
        bytes: Some(20),
        duration_ms: Some(900),
    })
}

#[test]
fn what_an_agent_read_of_the_sky_comes_from_the_answers_it_got() {
    let fixture = Fixture::new();
    fixture.execution("run-1", "running", 1, None);
    fixture.session("reader", "running", 2, None);
    fixture.node("run-1", "first", "reader", 2, None);
    let star = |star: &str, note: &str| {
        format!(r#"{{"id":"star_{star}","constellationId":"con_{note}","text":"It waits."}}"#)
    };
    let first = format!(
        r#"{{"results":[{{"stars":[{},{}]}}]}}"#,
        star("A", "A"),
        star("B", "B")
    );
    let second = star("C", "A");
    fixture.frames(
        "reader",
        "run-1",
        &[
            (
                TerminalEventKind::ToolUse,
                "search",
                call(1, ToolKind::Mcp, "mcp:ikore.search"),
                3,
            ),
            (TerminalEventKind::ToolResult, &first, answer(1), 4),
            // The answer of another tool is not a read, whatever it says.
            (
                TerminalEventKind::ToolUse,
                "Read · a.md",
                call(2, ToolKind::Read, "Read"),
                5,
            ),
            (TerminalEventKind::ToolResult, &star("Z", "Z"), answer(2), 5),
            (
                TerminalEventKind::ToolUse,
                "read_star",
                call(3, ToolKind::Mcp, "mcp:ikore.read_star"),
                6,
            ),
            (TerminalEventKind::ToolResult, &second, answer(3), 7),
            (TerminalEventKind::Message, "Now I know.", None, 8),
        ],
    );
    // A session that never asked the Sky is not a reader of it.
    fixture.session("other", "completed", 2, Some(5));
    fixture.frames(
        "other",
        "other",
        &[(TerminalEventKind::Message, "con_A star_A", None, 3)],
    );
    let query = LogsQuery {
        since: at(0),
        most_runs: 50,
    };
    let readers = fixture
        .service
        .sky_reading(&fixture.project, &query)
        .unwrap();
    assert_eq!(readers.len(), 1);
    let reader = &readers[0];
    assert_eq!(reader.run.execution_id.as_deref(), Some("run-1"));
    let marks: Vec<(&str, Vec<&str>, i64)> = reader
        .marks
        .iter()
        .map(|mark| {
            let stars = mark.stars.iter().map(String::as_str).collect();
            (mark.constellation_id.as_str(), stars, mark.at_ms)
        })
        .collect();
    // Each note once, at its first read, with every Star of it.
    assert_eq!(
        marks,
        [
            ("con_A", vec!["star_A", "star_C"], minute(4)),
            ("con_B", vec!["star_B"], minute(4)),
        ]
    );
    assert_eq!(
        reader.last_step_ms,
        minute(8),
        "it did something after it read"
    );
    let nobody = fixture
        .service
        .sky_reading("another-project", &query)
        .unwrap();
    assert!(nobody.is_empty());
}
