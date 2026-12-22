#![allow(
    clippy::unwrap_used,
    reason = "Schedule tests drive a temporary project through a moving clock."
)]

use std::sync::{Arc, Barrier, Mutex};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use ikore_contracts::pipeline_file::{ScheduleDay, ScheduleV1};

use super::*;
use crate::llm::{Clock, JitterSource};
use crate::persistence_service::CreateProjectRequest;
use crate::pipeline_files::registry::definition_relative_path;

struct TestClock(Mutex<DateTime<Utc>>);
impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        *self.0.lock().unwrap()
    }
}
struct ZeroJitter;
impl JitterSource for ZeroJitter {
    fn factor(&self, _key: &str, _attempt: u32) -> f64 {
        0.0
    }
}
struct NullSink;
impl crate::llm::LlmEventSink for NullSink {
    fn emit(&self, _envelope: &crate::llm::LlmEventEnvelope) {}
}
struct NullEmbedding;
impl crate::embedding_service::EmbeddingGateway for NullEmbedding {
    fn embed<'a>(
        &'a self,
        _model: &'a str,
        _prompt: &'a str,
    ) -> crate::embedding_service::EmbeddingFuture<'a> {
        Box::pin(async { Ok(vec![0.0; 4]) })
    }
}
struct NullCreds;
impl crate::llm::CredentialStore for NullCreds {
    fn get(&self, _credential_ref: &str) -> Result<Option<String>, crate::llm::LlmError> {
        Ok(None)
    }
    fn set(&self, _credential_ref: &str, _secret: &str) -> Result<(), crate::llm::LlmError> {
        Ok(())
    }
    fn delete(&self, _credential_ref: &str) -> Result<bool, crate::llm::LlmError> {
        Ok(false)
    }
}

fn open(dir: &std::path::Path, clock: Arc<TestClock>) -> PersistenceService {
    PersistenceService::initialize_with_dependencies(
        dir,
        Arc::new(NullSink),
        Arc::new(NullCreds),
        Arc::new(NullEmbedding),
        clock,
        Arc::new(ZeroJitter),
        reqwest::Client::new(),
    )
    .unwrap()
}

/// A pipeline that runs at 09:00 in São Paulo, with a 60-minute tolerance.
fn yaml(at: &str, extra: &str) -> String {
    format!(
        "\
schemaVersion: 1
name: Nightly
agents:
  - {{id: writer, instructions: Write., agent: {{transport: cli, backend: codex, model: gpt-5}}}}
input:
  delivery: [writer]
  trigger:
    kind: schedule
    schedule: {{at: \"{at}\", timeZone: America/Sao_Paulo{extra}}}
"
    )
}

struct Fixture {
    dir: tempfile::TempDir,
    clock: Arc<TestClock>,
    service: PersistenceService,
    project: String,
}

/// 2027-03-01 (a Monday), at `hh:mm` São Paulo time (UTC-3).
fn sao_paulo(day: u32, hours: u32, minutes: u32) -> DateTime<Utc> {
    let zone: Tz = "America/Sao_Paulo".parse().unwrap();
    zone.with_ymd_and_hms(2027, 3, day, hours, minutes, 0)
        .single()
        .unwrap()
        .with_timezone(&Utc)
}

fn fixture(content: &str, now: DateTime<Utc>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    let clock = Arc::new(TestClock(Mutex::new(now)));
    let service = open(dir.path(), Arc::clone(&clock));
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: root.to_string_lossy().into_owned(),
            name: None,
        })
        .unwrap()
        .project
        .id;
    let path = root.join(definition_relative_path("nightly"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    let definition = service
        .pipeline_definition(&project, "nightly")
        .unwrap()
        .unwrap();
    assert!(definition.problems.is_empty(), "{:?}", definition.problems);
    service
        .activate_pipeline(
            &project,
            "nightly",
            definition.content_sha256.as_ref().unwrap(),
        )
        .unwrap();
    Fixture {
        dir,
        clock,
        service,
        project,
    }
}

impl Fixture {
    fn at(&self, now: DateTime<Utc>) {
        *self.clock.0.lock().unwrap() = now;
    }

    fn tick(&self) -> Vec<DueOccurrence> {
        self.service.tick_pipeline_schedules().unwrap()
    }

    fn events(&self) -> Vec<ScheduleEvent> {
        self.service
            .pipeline_schedule_events(&self.project)
            .unwrap()
    }

    fn stored_zone(&self) -> String {
        self.service
            .connection()
            .unwrap()
            .query_row(
                "SELECT time_zone FROM pipeline_schedules WHERE pipeline_id='nightly'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }
}

fn schedule(at: &str, days: Vec<ScheduleDay>) -> ScheduleV1 {
    ScheduleV1 {
        at: at.into(),
        days,
        time_zone: None,
        tolerance_minutes: 60,
        precheck: None,
    }
}

#[test]
fn a_time_the_clock_skips_runs_at_the_first_minute_after_it_and_a_repeated_time_runs_once() {
    let zone: Tz = "America/New_York".parse().unwrap();
    // 2027-03-14: 02:00 jumps to 03:00 in New York.
    let skipped = occurrence_on(
        &schedule("02:30", Vec::new()),
        zone,
        NaiveDate::from_ymd_opt(2027, 3, 14).unwrap(),
    )
    .unwrap();
    assert_eq!(
        skipped.to_rfc3339(),
        "2027-03-14T07:00:00+00:00",
        "03:00 EDT"
    );
    // 2027-11-07: 01:30 happens twice; the first one (EDT) is the occurrence.
    let doubled = schedule("01:30", Vec::new());
    let first = occurrence_on(
        &doubled,
        zone,
        NaiveDate::from_ymd_opt(2027, 11, 7).unwrap(),
    )
    .unwrap();
    assert_eq!(first.to_rfc3339(), "2027-11-07T05:30:00+00:00");
    let next = next_after(&doubled, zone, first).unwrap();
    assert_eq!(
        next.to_rfc3339(),
        "2027-11-08T06:30:00+00:00",
        "the second 01:30 (EST) is not another occurrence"
    );
}

#[test]
fn only_the_listed_days_run() {
    let zone: Tz = "America/Sao_Paulo".parse().unwrap();
    let weekdays = schedule(
        "09:00",
        vec![
            ScheduleDay::Mon,
            ScheduleDay::Tue,
            ScheduleDay::Wed,
            ScheduleDay::Thu,
            ScheduleDay::Fri,
        ],
    );
    // Friday 2027-03-05 at 10:00: the next run is Monday 2027-03-08 at 09:00.
    let next = next_after(&weekdays, zone, sao_paulo(5, 10, 0)).unwrap();
    assert_eq!(next, sao_paulo(8, 9, 0));
}

#[test]
fn a_new_schedule_never_fires_for_the_past_and_fires_once_when_due() {
    let fixture = fixture(&yaml("09:00", ""), sao_paulo(1, 9, 30));
    assert!(
        fixture.tick().is_empty(),
        "09:00 today passed before the schedule existed"
    );
    assert!(fixture.events().is_empty());
    fixture.at(sao_paulo(2, 9, 0));
    let due = fixture.tick();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].occurrence_utc, sao_paulo(2, 9, 0).to_rfc3339());
    fixture.at(sao_paulo(2, 9, 1));
    assert!(
        fixture.tick().is_empty(),
        "the same occurrence is taken once"
    );
    assert_eq!(fixture.events().len(), 1);
    assert_eq!(fixture.events()[0].outcome, "due");
}

#[test]
fn two_ticks_at_once_take_an_occurrence_once() {
    let fixture = fixture(&yaml("09:00", ""), sao_paulo(1, 10, 0));
    fixture.tick();
    fixture.at(sao_paulo(2, 9, 5));
    let other = open(fixture.dir.path(), Arc::clone(&fixture.clock));
    let barrier = Arc::new(Barrier::new(2));
    let taken: Vec<usize> = [fixture.service.clone(), other]
        .into_iter()
        .map(|service| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                service.tick_pipeline_schedules().unwrap().len()
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(taken.iter().sum::<usize>(), 1, "{taken:?}");
}

#[test]
fn within_tolerance_runs_once_and_past_it_one_missed_line_without_a_burst() {
    let fixture = fixture(
        &yaml("09:00", ", toleranceMinutes: 30"),
        sao_paulo(1, 10, 0),
    );
    fixture.tick();
    // The computer slept until 09:20 the next day: within 30 minutes, it runs once.
    fixture.at(sao_paulo(2, 9, 20));
    assert_eq!(fixture.tick().len(), 1);
    // Closed from then until Friday 11:00: three occurrences passed, none runs.
    fixture.at(sao_paulo(5, 11, 0));
    assert!(fixture.tick().is_empty(), "nothing fires in a burst");
    let events = fixture.events();
    assert_eq!(events.len(), 2, "{events:#?}");
    assert_eq!(events[0].outcome, "missed");
    assert_eq!(events[0].occurrence_utc, sao_paulo(5, 9, 0).to_rfc3339());
    assert!(
        events[0]
            .detail
            .as_deref()
            .unwrap()
            .contains("30-minute tolerance")
    );
    // The schedule moved on: Saturday 09:00 runs.
    fixture.at(sao_paulo(6, 9, 0));
    assert_eq!(fixture.tick().len(), 1);
}

#[test]
fn a_schedule_without_a_zone_keeps_the_one_it_was_first_seen_in() {
    let content = yaml("09:00", "").replace(", timeZone: America/Sao_Paulo", "");
    let fixture = fixture(&content, sao_paulo(1, 10, 0));
    fixture.tick();
    assert_eq!(fixture.stored_zone(), machine_zone());
    // The computer moved; the stored zone stays (`F28-Q48`).
    fixture
        .service
        .connection()
        .unwrap()
        .execute(
            "UPDATE pipeline_schedules SET time_zone='Asia/Tokyo' WHERE pipeline_id='nightly'",
            [],
        )
        .unwrap();
    fixture.at(sao_paulo(1, 10, 5));
    fixture.tick();
    assert_eq!(fixture.stored_zone(), "Asia/Tokyo");
}

#[test]
fn a_disabled_pipeline_loses_its_schedule_and_an_occurrence_left_due_is_recovered_once() {
    let fixture = fixture(&yaml("09:00", ""), sao_paulo(1, 10, 0));
    fixture.tick();
    fixture.at(sao_paulo(2, 9, 0));
    assert_eq!(fixture.tick().len(), 1);
    // The app closed before starting it: on restart, still within tolerance, it is handed back.
    fixture.at(sao_paulo(2, 9, 40));
    let left = fixture.service.left_over_schedule_occurrences().unwrap();
    assert_eq!(left.len(), 1);
    // Past the tolerance it is recorded as missed instead.
    fixture.at(sao_paulo(2, 10, 30));
    assert!(
        fixture
            .service
            .left_over_schedule_occurrences()
            .unwrap()
            .is_empty()
    );
    assert_eq!(fixture.events()[0].outcome, "missed");
    fixture
        .service
        .disable_pipeline(&fixture.project, "nightly")
        .unwrap();
    fixture.at(sao_paulo(3, 9, 0));
    assert!(fixture.tick().is_empty());
    let live: bool = fixture
        .service
        .connection()
        .unwrap()
        .query_row("SELECT live FROM pipeline_schedules", [], |row| row.get(0))
        .unwrap();
    assert!(!live, "a disabled pipeline's schedule rests");
}

#[test]
fn a_schedule_that_rests_keeps_its_zone_and_never_fires_for_the_past() {
    let content = yaml("09:00", "").replace(", timeZone: America/Sao_Paulo", "");
    let fixture = fixture(&content, sao_paulo(1, 10, 0));
    fixture.tick();
    // The zone it was first seen in, standing for a computer that later moved.
    fixture
        .service
        .connection()
        .unwrap()
        .execute(
            "UPDATE pipeline_schedules SET time_zone='America/Sao_Paulo' WHERE pipeline_id='nightly'",
            [],
        )
        .unwrap();
    fixture
        .service
        .disable_pipeline(&fixture.project, "nightly")
        .unwrap();
    fixture.at(sao_paulo(2, 9, 0));
    assert!(fixture.tick().is_empty(), "a resting schedule never fires");
    let sha = fixture
        .service
        .pipeline_definition(&fixture.project, "nightly")
        .unwrap()
        .unwrap()
        .content_sha256
        .unwrap();
    fixture
        .service
        .activate_pipeline(&fixture.project, "nightly", &sha)
        .unwrap();
    // Back at 09:30: the 09:00 it missed while resting does not fire, and the zone stayed.
    fixture.at(sao_paulo(2, 9, 30));
    assert!(fixture.tick().is_empty());
    assert_eq!(fixture.stored_zone(), "America/Sao_Paulo");
    fixture.at(sao_paulo(3, 9, 0));
    assert_eq!(fixture.tick().len(), 1);
}

#[tokio::test]
async fn a_due_occurrence_starts_one_execution_even_when_run_twice() {
    let fixture = fixture(&yaml("09:00", ""), sao_paulo(1, 10, 0));
    fixture.tick();
    fixture.at(sao_paulo(2, 9, 0));
    let due = fixture.tick().pop().unwrap();
    fixture.service.run_schedule_occurrence(due.clone()).await;
    // A restart that hands the same occurrence back does not start a second execution.
    fixture.service.run_schedule_occurrence(due).await;
    let executions = fixture
        .service
        .pipeline_executions(&fixture.project, "nightly")
        .unwrap();
    assert_eq!(executions.len(), 1);
    let events = fixture.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].outcome, "started");
    assert_eq!(
        events[0].execution_id.as_deref(),
        Some(executions[0].id.as_str())
    );
}

#[test]
fn a_schedule_with_a_bad_time_or_tolerance_is_refused_at_validation() {
    for (at, extra, code) in [
        ("9:00", "", "pipeline_file.schedule_time_invalid"),
        ("24:00", "", "pipeline_file.schedule_time_invalid"),
        (
            "09:00",
            ", toleranceMinutes: 0",
            "pipeline_file.schedule_tolerance_invalid",
        ),
        (
            "09:00",
            ", days: [mon, mon]",
            "pipeline_file.schedule_day_duplicate",
        ),
    ] {
        let file: ikore_contracts::pipeline_file::PipelineFileV1 =
            serde_yaml::from_str(&yaml(at, extra)).unwrap();
        let codes: Vec<String> = file
            .validate()
            .into_iter()
            .map(|violation| violation.code)
            .collect();
        assert!(
            codes.iter().any(|found| found == code),
            "{at}{extra}: {codes:?}"
        );
    }
}

#[test]
fn a_restart_racing_the_wake_dispatch_keeps_one_execution_and_one_notification() {
    let f = fixture(
        &yaml("09:00", ", toleranceMinutes: 30"),
        sao_paulo(1, 10, 0),
    );
    assert!(f.tick().is_empty());
    f.at(sao_paulo(2, 9, 30));
    let due = f.tick().pop().unwrap();
    let restarted = open(f.dir.path(), Arc::clone(&f.clock));
    let recovered = restarted
        .left_over_schedule_occurrences()
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(recovered, due);
    let gate = Barrier::new(2);
    let dispatch = |service: &PersistenceService, due| {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        gate.wait();
        runtime.block_on(service.run_schedule_occurrence(due));
    };
    std::thread::scope(|scope| {
        let first = scope.spawn(|| dispatch(&f.service, due));
        let second = scope.spawn(|| dispatch(&restarted, recovered));
        first.join().unwrap();
        second.join().unwrap();
    });
    assert!(f.tick().is_empty());
    assert!(
        restarted
            .left_over_schedule_occurrences()
            .unwrap()
            .is_empty()
    );
    let runs = f
        .service
        .pipeline_executions(&f.project, "nightly")
        .unwrap();
    let events = f.events();
    assert_eq!(runs.len(), 1);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].execution_id.as_deref(), Some(runs[0].id.as_str()));
    assert_eq!(events[0].outcome, "started");
    assert_eq!(events[0].occurrence_utc, sao_paulo(2, 9, 0).to_rfc3339());
}

#[tokio::test]
async fn restart_after_the_tolerance_recovers_an_existing_run_instead_of_reporting_a_miss() {
    let f = fixture(
        &yaml("09:00", ", toleranceMinutes: 30"),
        sao_paulo(1, 10, 0),
    );
    f.tick();
    f.at(sao_paulo(2, 9, 1));
    let due = f.tick().pop().unwrap();
    f.service.run_schedule_occurrence(due).await;
    let prior = f.events().remove(0);
    assert!(prior.execution_id.is_some());
    // Simulate a process exit after the execution committed and before recording the notification.
    f.service.connection().unwrap().execute(
        "UPDATE pipeline_schedule_events SET outcome='due', execution_id=NULL,detail=NULL WHERE id=?1",
        [prior.id],
    ).unwrap();
    f.at(sao_paulo(2, 10, 1));
    drop(f.service);
    let reopened = open(f.dir.path(), Arc::clone(&f.clock));
    assert!(
        reopened
            .left_over_schedule_occurrences()
            .unwrap()
            .is_empty()
    );
    let events = reopened.pipeline_schedule_events(&f.project).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].outcome, "started",
        "a committed execution outranks a late restart"
    );
    assert_eq!(events[0].execution_id, prior.execution_id);
    assert_eq!(
        reopened
            .pipeline_executions(&f.project, "nightly")
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_stale_dispatch_cannot_start_a_skipped_occurrence() {
    let f = fixture(&yaml("09:00", ""), sao_paulo(1, 10, 0));
    f.tick();
    f.at(sao_paulo(2, 9, 0));
    let due = f.tick().pop().unwrap();
    f.service
        .finish_schedule_occurrence(&due, "skipped", None, Some("Already checked."))
        .unwrap();
    f.service.run_schedule_occurrence(due).await;
    assert!(
        f.service
            .pipeline_executions(&f.project, "nightly")
            .unwrap()
            .is_empty(),
        "a stale dispatcher must respect a settled decision"
    );
    assert_eq!(f.events()[0].outcome, "skipped");
}

#[test]
fn only_the_scheduler_can_reserve_an_occurrence_key() {
    use crate::pipeline_files::execution::{ExecutionTrigger, StartPipelineRequest};
    let f = fixture(&yaml("09:00", ""), sao_paulo(1, 10, 0));
    f.tick();
    f.at(sao_paulo(2, 9, 0));
    let due = f.tick().pop().unwrap();
    let forged = f.service.start_pipeline_execution(StartPipelineRequest {
        project_id: f.project.clone(),
        pipeline_id: due.pipeline_id,
        branch: None,
        trigger: ExecutionTrigger::DomainEvent {
            key: format!("schedule:{}", due.occurrence_utc),
            payload: "{}".into(),
        },
        origin: crate::host::policy::JobOrigin::Background,
        input: Some("foreign".into()),
    });
    assert!(matches!(forged, Err(Error::Validation(_))), "{forged:?}");
}

#[tokio::test]
async fn a_stale_dispatch_refuses_a_changed_or_disabled_definition_before_approval() {
    for case in ["disabled", "edited", "ceiling"] {
        let f = fixture(
            &yaml(
                "09:00",
                ", precheck: {command: {executable: checker}, timeoutSeconds: 1}",
            ),
            sao_paulo(1, 10, 0),
        );
        f.tick();
        f.at(sao_paulo(2, 9, 0));
        let due = f.tick().pop().unwrap();
        match case {
            "disabled" => {
                f.service.disable_pipeline(&f.project, "nightly").unwrap();
            }
            "edited" => std::fs::write(
                f.dir
                    .path()
                    .join("repo")
                    .join(definition_relative_path("nightly")),
                yaml("09:00", ""),
            )
            .unwrap(),
            _ => {
                f.service
                    .set_project_access_ceiling(
                        &f.project,
                        crate::pipeline_files::registry::ProjectAccessCeiling {
                            run_commands: false,
                            ..Default::default()
                        },
                    )
                    .unwrap();
            }
        }
        f.service.run_schedule_occurrence(due).await;
        assert_eq!(f.events()[0].outcome, "refused", "{case}: {:?}", f.events());
    }
}

#[tokio::test]
async fn a_stale_dispatch_rejects_a_conflicting_trigger_on_restart() {
    let f = fixture(&yaml("09:00", ""), sao_paulo(1, 10, 0));
    f.tick();
    f.at(sao_paulo(2, 9, 0));
    let due = f.tick().pop().unwrap();
    f.service.run_schedule_occurrence(due).await;
    let event = f.events().remove(0);
    let db = f.service.connection().unwrap();
    db.execute(
        "UPDATE pipeline_executions SET input_text='foreign' WHERE id=?1",
        [event.execution_id.unwrap()],
    )
    .unwrap();
    db.execute(
        "UPDATE pipeline_schedule_events SET outcome='due',execution_id=NULL WHERE id=?1",
        [event.id],
    )
    .unwrap();
    drop(db);
    drop(f.service);
    let reopened = open(f.dir.path(), Arc::clone(&f.clock));
    for due in reopened.left_over_schedule_occurrences().unwrap() {
        reopened.run_schedule_occurrence(due).await;
    }
    let recovered = reopened
        .pipeline_schedule_events(&f.project)
        .unwrap()
        .remove(0);
    assert_eq!(recovered.outcome, "refused", "{recovered:?}");
    assert!(recovered.execution_id.is_none());
}
