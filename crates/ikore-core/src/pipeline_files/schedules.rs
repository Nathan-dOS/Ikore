//! Scheduled repository pipelines (`N125`, `F28-Q48`, `I45`). A module of `persistence_service`.
//!
//! The scheduler looks every minute and when the app opens. Each schedule keeps the time zone
//! chosen when it was first seen. An occurrence is a civil time in that zone: a time that does
//! not exist (the clock jumps forward) runs at the first minute that does, and a time that
//! happens twice (the clock goes back) runs once. An occurrence the app missed while closed or
//! asleep runs once if it is still within the pipeline's tolerance; otherwise only the latest
//! missed occurrence is recorded as missed, and the schedule moves to its next time. Nothing
//! fires in a burst. A precheck command can skip an occurrence without spending quota. Two ticks
//! at once take an occurrence once.

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc, Weekday};
use chrono_tz::Tz;
use ikore_contracts::pipeline_file::{PipelineFileV1, PortTrigger, ScheduleDay, ScheduleV1};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{PersistenceService, PersistenceServiceError as Error};

/// The machine's IANA zone, or UTC when it cannot be read.
pub(crate) fn machine_zone() -> String {
    iana_time_zone::get_timezone()
        .ok()
        .filter(|zone| zone.parse::<Tz>().is_ok())
        .unwrap_or_else(|| "UTC".to_owned())
}

fn weekday(day: ScheduleDay) -> Weekday {
    match day {
        ScheduleDay::Mon => Weekday::Mon,
        ScheduleDay::Tue => Weekday::Tue,
        ScheduleDay::Wed => Weekday::Wed,
        ScheduleDay::Thu => Weekday::Thu,
        ScheduleDay::Fri => Weekday::Fri,
        ScheduleDay::Sat => Weekday::Sat,
        ScheduleDay::Sun => Weekday::Sun,
    }
}

/// The instant of the schedule's civil time on `date`, if the schedule runs that day. A civil
/// time skipped by a clock change runs at the first minute after it; one that happens twice
/// runs at its first instant only.
pub(crate) fn occurrence_on(
    schedule: &ScheduleV1,
    zone: Tz,
    date: NaiveDate,
) -> Option<DateTime<Utc>> {
    if !schedule.days.is_empty()
        && !schedule
            .days
            .iter()
            .any(|day| weekday(*day) == date.weekday())
    {
        return None;
    }
    let (hours, minutes) = schedule.time_of_day()?;
    let civil: NaiveDateTime = date.and_hms_opt(hours, minutes, 0)?;
    for shift in 0..=180 {
        let candidate = civil + Duration::minutes(shift);
        if let Some(instant) = zone.from_local_datetime(&candidate).earliest() {
            return Some(instant.with_timezone(&Utc));
        }
    }
    None
}

/// The first occurrence strictly after `after`.
pub(crate) fn next_after(
    schedule: &ScheduleV1,
    zone: Tz,
    after: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let start = after.with_timezone(&zone).date_naive() - Duration::days(1);
    (0..9)
        .filter_map(|offset| occurrence_on(schedule, zone, start + Duration::days(offset)))
        .find(|instant| *instant > after)
}

/// The latest occurrence at or before `now`.
pub(crate) fn latest_at_or_before(
    schedule: &ScheduleV1,
    zone: Tz,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let start = now.with_timezone(&zone).date_naive() + Duration::days(1);
    (0..9)
        .filter_map(|offset| occurrence_on(schedule, zone, start - Duration::days(offset)))
        .find(|instant| *instant <= now)
}

/// An occurrence the lane must start (or skip, after its precheck).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DueOccurrence {
    pub(crate) project_id: String,
    pub(crate) pipeline_id: String,
    pub(crate) occurrence_utc: String,
    pub(crate) schedule: ScheduleV1,
}

/// One recorded occurrence, for the history. A `started` line is also the notification the
/// developer gets when a scheduled run begins (`N125`, `F28-Q66`); `id` orders them for a reader
/// that keeps its place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleEvent {
    pub id: i64,
    pub pipeline_id: String,
    pub occurrence_utc: String,
    pub outcome: String,
    pub execution_id: Option<String>,
    pub detail: Option<String>,
}

/// The trigger of a scheduled execution. The executions table keeps its trigger kinds, so a
/// scheduled run is a domain event keyed by its occurrence (`F28-Q65`): one execution per
/// occurrence, whatever restarts in between.
pub(crate) fn schedule_trigger(
    due: &DueOccurrence,
) -> crate::pipeline_files::execution::ExecutionTrigger {
    crate::pipeline_files::execution::ExecutionTrigger::DomainEvent {
        key: format!("{SCHEDULE_KEY_PREFIX}{}", due.occurrence_utc),
        payload: serde_json::json!({ "schedule": { "occurrence": due.occurrence_utc } })
            .to_string(),
    }
}

/// The key prefix of a scheduled execution's trigger.
pub const SCHEDULE_KEY_PREFIX: &str = "schedule:";

pub(super) fn authorized_in(
    db: &rusqlite::Connection,
    project: &str,
    definition: &crate::pipeline_files::registry::RunnableDefinition,
    occurrence: &str,
) -> Result<bool, Error> {
    let Some(schedule) = schedule_of(&definition.file) else {
        return Ok(false);
    };
    if schedule.precheck.is_some()
        && !crate::pipeline_files::registry::ceiling_in(db, project)?.run_commands
    {
        return Ok(false);
    }
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pipeline_schedule_events e
        JOIN pipeline_schedule_revisions b ON b.event_id=e.id
        WHERE e.project_id=?1 AND e.pipeline_id=?2 AND e.occurrence_utc=?3 AND e.outcome='due'
          AND b.content_sha256=?4)",
        params![
            project,
            definition.pipeline_id,
            occurrence,
            definition.content_sha256
        ],
        |r| r.get(0),
    )?)
}

// After a crash, only a matching host execution can settle a pending occurrence.
// A colliding public event from an earlier version is a refusal, never a notification.
fn reconcile_in(db: &rusqlite::Connection, now: &str) -> Result<(), Error> {
    db.execute(
        "UPDATE pipeline_schedule_events AS e
        SET outcome='started',execution_id=x.id,detail='The scheduled run started.',updated_at=?1
        FROM pipeline_executions AS x
        WHERE e.outcome='due' AND x.project_id=e.project_id AND x.pipeline_id=e.pipeline_id
          AND x.trigger_key=?2 || e.occurrence_utc AND x.trigger_kind='domain_event'
          AND x.origin='background' AND x.input_text IS NULL
          AND x.trigger_payload=json_object('schedule',json_object('occurrence',e.occurrence_utc))
          AND EXISTS(SELECT 1 FROM pipeline_schedule_revisions b
              WHERE b.event_id=e.id AND b.content_sha256=x.content_sha256)",
        params![now, SCHEDULE_KEY_PREFIX],
    )?;
    db.execute("UPDATE pipeline_schedule_events AS e
        SET outcome='refused',execution_id=NULL,detail='The occurrence has no matching approved revision or event.',updated_at=?1
        WHERE e.outcome='due' AND (NOT EXISTS(SELECT 1 FROM pipeline_schedule_revisions b WHERE b.event_id=e.id)
            OR EXISTS(SELECT 1 FROM pipeline_executions x WHERE x.project_id=e.project_id
                AND x.pipeline_id=e.pipeline_id AND x.trigger_key=?2 || e.occurrence_utc))",params![now,SCHEDULE_KEY_PREFIX])?;
    Ok(())
}

fn schedule_of(file: &PipelineFileV1) -> Option<&ScheduleV1> {
    match &file.input.trigger {
        PortTrigger::Schedule { schedule } => Some(schedule),
        _ => None,
    }
}

// The app holds an exclusive data directory lock. Within it the startup lane and a
// concurrent tick may have taken the same due row. Hold its identity (never a database
// transaction) through the approved precheck and release it on cancellation, too.
#[derive(Clone, Hash, PartialEq, Eq)]
struct DispatchKey {
    database: std::path::PathBuf,
    project: String,
    pipeline: String,
    occurrence: String,
}
static DISPATCHING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<DispatchKey>>> =
    std::sync::LazyLock::new(Default::default);

struct DispatchGuard(DispatchKey);
impl DispatchGuard {
    fn acquire(service: &PersistenceService, due: &DueOccurrence) -> Option<Self> {
        let key = DispatchKey {
            database: service.database_path().to_owned(),
            project: due.project_id.clone(),
            pipeline: due.pipeline_id.clone(),
            occurrence: due.occurrence_utc.clone(),
        };
        let mut running = DISPATCHING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !running.insert(key.clone()) {
            return None;
        }
        Some(Self(key))
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        DISPATCHING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
    }
}

impl PersistenceService {
    /// Registers the schedules of activated repository pipelines and takes the occurrences that
    /// are due now. Missed occurrences past their tolerance become one "missed" line each
    /// schedule. Safe from two ticks at once and after a restart.
    pub(crate) fn tick_pipeline_schedules(&self) -> Result<Vec<DueOccurrence>, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = self.clock.now();
        let now_text = now.to_rfc3339();
        let definitions: Vec<(String, String, String)> = tx
            .prepare(
                "SELECT d.project_id, d.pipeline_id, d.definition_json FROM pipeline_definitions d
                   JOIN pipeline_activations a
                     ON a.project_id=d.project_id AND a.pipeline_id=d.pipeline_id
                  WHERE d.state='valid' AND a.state='active' AND a.approved_sha256=d.content_sha256",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut live = Vec::new();
        for (project_id, pipeline_id, json) in definitions {
            let Ok(file) = serde_json::from_str::<PipelineFileV1>(&json) else {
                continue;
            };
            let Some(schedule) = schedule_of(&file) else {
                continue;
            };
            let schedule_json = super::pipeline_engine::json(schedule)?;
            let stored: Option<(String, String, bool)> = tx
                .query_row(
                    "SELECT time_zone, schedule_json, live FROM pipeline_schedules
                      WHERE project_id=?1 AND pipeline_id=?2",
                    params![project_id, pipeline_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            // The zone the file names, else the one stored, else the computer's (`F28-Q48`).
            let zone_name = schedule
                .time_zone
                .clone()
                .or_else(|| stored.as_ref().map(|(zone, ..)| zone.clone()))
                .unwrap_or_else(machine_zone);
            let Ok(zone) = zone_name.parse::<Tz>() else {
                continue;
            };
            if stored.as_ref().is_none_or(|(zone, json, live)| {
                *zone != zone_name || *json != schedule_json || !live
            }) {
                // A new, changed or returning schedule starts from now: nothing in the past
                // fires, and the zone it was first seen in stays (`F28-Q48`).
                let next = next_after(schedule, zone, now - Duration::seconds(1))
                    .map(|instant| instant.to_rfc3339())
                    .unwrap_or_else(|| now_text.clone());
                tx.execute(
                    "INSERT INTO pipeline_schedules(project_id, pipeline_id, time_zone, schedule_json,
                         next_due_utc, updated_at)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(project_id, pipeline_id) DO UPDATE SET
                         time_zone=excluded.time_zone, schedule_json=excluded.schedule_json,
                         next_due_utc=excluded.next_due_utc, live=1,
                         updated_at=excluded.updated_at",
                    params![project_id, pipeline_id, zone_name, schedule_json, next, now_text],
                )?;
            }
            live.push((project_id, pipeline_id));
        }
        // A pipeline no longer scheduled or no longer active rests: nothing fires, and its zone
        // is kept for when it returns.
        let stored: Vec<(String, String, String, String, String)> = tx
            .prepare(
                "SELECT project_id, pipeline_id, time_zone, schedule_json, next_due_utc
                   FROM pipeline_schedules",
            )?
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut due = Vec::new();
        for (project_id, pipeline_id, zone_name, schedule_json, next_due) in stored {
            if !live.contains(&(project_id.clone(), pipeline_id.clone())) {
                tx.execute(
                    "UPDATE pipeline_schedules SET live=0 WHERE project_id=?1 AND pipeline_id=?2",
                    params![project_id, pipeline_id],
                )?;
                continue;
            }
            let (Ok(zone), Ok(schedule), Ok(next_due)) = (
                zone_name.parse::<Tz>(),
                serde_json::from_str::<ScheduleV1>(&schedule_json),
                DateTime::parse_from_rfc3339(&next_due),
            ) else {
                continue;
            };
            if next_due.with_timezone(&Utc) > now {
                continue;
            }
            let Some(latest) = latest_at_or_before(&schedule, zone, now) else {
                continue;
            };
            let late = now - latest;
            let within = late <= Duration::minutes(i64::from(schedule.tolerance_minutes));
            let occurrence = latest.to_rfc3339();
            let recorded = tx.execute(
                "INSERT OR IGNORE INTO pipeline_schedule_events(project_id, pipeline_id,
                     occurrence_utc, outcome, detail, created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                params![
                    project_id,
                    pipeline_id,
                    occurrence,
                    if within { "due" } else { "missed" },
                    (!within).then(|| format!(
                        "The app was closed or asleep past the {}-minute tolerance.",
                        schedule.tolerance_minutes
                    )),
                    now_text
                ],
            )?;
            let next = next_after(&schedule, zone, now)
                .map(|instant| instant.to_rfc3339())
                .unwrap_or_else(|| now_text.clone());
            tx.execute(
                "UPDATE pipeline_schedules SET next_due_utc=?3, updated_at=?4
                  WHERE project_id=?1 AND pipeline_id=?2",
                params![project_id, pipeline_id, next, now_text],
            )?;
            if recorded == 1 && within {
                tx.execute("INSERT INTO pipeline_schedule_revisions(event_id,content_sha256)
                  SELECT ?1,content_sha256 FROM pipeline_definitions WHERE project_id=?2 AND pipeline_id=?3",
                  params![tx.last_insert_rowid(),project_id,pipeline_id])?;
                due.push(DueOccurrence {
                    project_id,
                    pipeline_id,
                    occurrence_utc: occurrence,
                    schedule,
                });
            }
        }
        tx.commit()?;
        Ok(due)
    }

    /// After a restart: an occurrence taken but never started runs now if it is still within its
    /// tolerance, and is recorded as missed otherwise. Never twice: the lane starts each one once.
    pub(crate) fn left_over_schedule_occurrences(&self) -> Result<Vec<DueOccurrence>, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = self.clock.now();
        // A crash may have left the notification behind the committed execution.
        // Recover it before testing wall-clock tolerance or running another precheck.
        reconcile_in(&tx, &now.to_rfc3339())?;
        let rows: Vec<(String, String, String, Option<String>)> = tx
            .prepare(
                "SELECT e.project_id, e.pipeline_id, e.occurrence_utc, s.schedule_json
                   FROM pipeline_schedule_events e
                   LEFT JOIN pipeline_schedules s
                     ON s.project_id=e.project_id AND s.pipeline_id=e.pipeline_id
                  WHERE e.outcome='due'",
            )?
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut due = Vec::new();
        for (project_id, pipeline_id, occurrence_utc, schedule_json) in rows {
            let schedule =
                schedule_json.and_then(|json| serde_json::from_str::<ScheduleV1>(&json).ok());
            let within = match (&schedule, DateTime::parse_from_rfc3339(&occurrence_utc)) {
                (Some(schedule), Ok(at)) => {
                    now - at.with_timezone(&Utc)
                        <= Duration::minutes(i64::from(schedule.tolerance_minutes))
                }
                _ => false,
            };
            match schedule.filter(|_| within) {
                Some(schedule) => due.push(DueOccurrence {
                    project_id,
                    pipeline_id,
                    occurrence_utc,
                    schedule,
                }),
                None => {
                    tx.execute(
                        "UPDATE pipeline_schedule_events
                            SET outcome='missed', detail='The app closed before it started.', updated_at=?4
                          WHERE project_id=?1 AND pipeline_id=?2 AND occurrence_utc=?3",
                        params![project_id, pipeline_id, occurrence_utc, now.to_rfc3339()],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(due)
    }

    /// Records how a due occurrence ended.
    pub(crate) fn finish_schedule_occurrence(
        &self,
        due: &DueOccurrence,
        outcome: &str,
        execution_id: Option<&str>,
        detail: Option<&str>,
    ) -> Result<(), Error> {
        self.connection()?.execute(
            "UPDATE pipeline_schedule_events SET outcome=?4, execution_id=?5, detail=?6, updated_at=?7
              WHERE project_id=?1 AND pipeline_id=?2 AND occurrence_utc=?3 AND outcome='due'",
            params![
                due.project_id,
                due.pipeline_id,
                due.occurrence_utc,
                outcome,
                execution_id,
                detail,
                self.clock.now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    /// Runs one due occurrence: its precheck first, if any (an approved repository command,
    /// `N100`), then the execution as background work. Every started occurrence is the
    /// notification the developer gets (`N125`).
    pub(crate) async fn run_schedule_occurrence(&self, due: DueOccurrence) {
        let Some(_guard) = DispatchGuard::acquire(self, &due) else {
            return;
        };
        // A restart may hand back an occurrence whose execution already started: it is recorded
        // as started, and its precheck does not run again. A settled skip is final.
        if !self.schedule_authorized(&due).await {
            return;
        }
        if let Some(precheck) = &due.schedule.precheck {
            let item = crate::toolbox::approval::Declaration {
                kind: crate::toolbox::approval::Kind::Test,
                command: precheck.command.clone(),
            };
            let token = tokio_util::sync::CancellationToken::new();
            let deadline = std::time::Duration::from_secs(u64::from(precheck.timeout_seconds));
            let source = self.schedule_command_source(&due);
            let run = async {
                let resolved = self
                    .authorize_command_from(&due.project_id, &item, source.as_ref(), &token)
                    .await?;
                if !self.schedule_authorized(&due).await {
                    return Err(Error::Validation(
                        "The scheduled command is no longer authorized.".into(),
                    ));
                }
                self.execute_command(&due.project_id, &item, resolved, &token)
                    .await
            };
            let outcome = tokio::time::timeout(deadline, run).await;
            let passed = matches!(&outcome, Ok(Ok(output)) if output.success);
            if !passed {
                token.cancel();
                let detail = match outcome {
                    Ok(Ok(_)) => "The precheck said there is nothing to do.".to_owned(),
                    Ok(Err(error)) => format!("The precheck could not run: {error}"),
                    Err(_) => "The precheck ran past its time limit.".to_owned(),
                };
                let service = self.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    service.finish_schedule_occurrence(&due, "skipped", None, Some(&detail))
                })
                .await;
                return;
            }
        }
        let service = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            use crate::pipeline_files::execution::StartPipelineOutcome as Outcome;
            let started = service.start_host_execution(
                crate::pipeline_files::execution::StartPipelineRequest {
                    project_id: due.project_id.clone(),
                    pipeline_id: due.pipeline_id.clone(),
                    branch: None,
                    trigger: schedule_trigger(&due),
                    origin: crate::host::policy::JobOrigin::Background,
                    input: None,
                },
            );
            match started {
                // A restart that finds the occurrence already started records it once.
                Ok(Outcome::Started { execution_id, .. } | Outcome::Duplicate { execution_id }) => {
                    service.finish_schedule_occurrence(
                        &due,
                        "started",
                        Some(&execution_id),
                        Some("The scheduled run started."),
                    )
                }
                Ok(Outcome::Refused { reason }) => service.finish_schedule_occurrence(
                    &due,
                    "refused",
                    None,
                    Some(&format!("{reason:?}")),
                ),
                Err(error) => service.finish_schedule_occurrence(
                    &due,
                    "refused",
                    None,
                    Some(&error.to_string()),
                ),
            }
        })
        .await;
        self.runtime_control.wakeup.notify_waiters();
    }

    async fn schedule_authorized(&self, due: &DueOccurrence) -> bool {
        let service = self.clone();
        let due = due.clone();
        tokio::task::spawn_blocking(move || -> Result<bool, Error> {
            {
                let mut db = service.connection()?;
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                reconcile_in(&tx, &service.clock.now().to_rfc3339())?;
                tx.commit()?;
            }
            let verdict = service.resolve_runnable_pipeline(&due.project_id, &due.pipeline_id)?;
            let db = service.connection()?;
            if let Ok(definition) = verdict
                && schedule_of(&definition.file) == Some(&due.schedule)
                && authorized_in(&db, &due.project_id, &definition, &due.occurrence_utc)?
            {
                return Ok(true);
            }
            drop(db);
            service.finish_schedule_occurrence(
                &due,
                "refused",
                None,
                Some("The scheduled revision or its permissions changed."),
            )?;
            Ok(false)
        })
        .await
        .is_ok_and(|r| matches!(r, Ok(true)))
    }

    fn schedule_command_source(
        &self,
        due: &DueOccurrence,
    ) -> Option<crate::toolbox::approval::CommandSource> {
        let db = self.connection().ok()?;
        let (storage, path, sha): (String, String, String) = db
            .query_row(
                "SELECT storage, relative_path, content_sha256 FROM pipeline_definitions
                  WHERE project_id=?1 AND pipeline_id=?2",
                params![due.project_id, due.pipeline_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .ok()?;
        Some(if storage == "repository" {
            crate::toolbox::approval::CommandSource::Definition {
                path: std::path::PathBuf::from(path),
                sha256: Some(sha),
            }
        } else {
            crate::toolbox::approval::CommandSource::Local
        })
    }

    /// Looks at every schedule now and runs what is due, one occurrence after another. The
    /// background lane does the same every minute; this is the call for a caller that cannot
    /// wait for it.
    pub async fn run_due_pipeline_schedules(&self) -> Result<usize, Error> {
        let service = self.clone();
        let due = tokio::task::spawn_blocking(move || service.tick_pipeline_schedules())
            .await
            .map_err(|error| Error::Validation(error.to_string()))??;
        let count = due.len();
        for due in due {
            self.run_schedule_occurrence(due).await;
        }
        Ok(count)
    }

    /// The history of a project's scheduled occurrences, newest first.
    pub fn pipeline_schedule_events(&self, project_id: &str) -> Result<Vec<ScheduleEvent>, Error> {
        let db = self.connection()?;
        let events = db
            .prepare(
                "SELECT id, pipeline_id, occurrence_utc, outcome, execution_id, detail
                   FROM pipeline_schedule_events WHERE project_id=?1 ORDER BY occurrence_utc DESC, id DESC",
            )?
            .query_map([project_id], |row| {
                Ok(ScheduleEvent {
                    id: row.get(0)?,
                    pipeline_id: row.get(1)?,
                    occurrence_utc: row.get(2)?,
                    outcome: row.get(3)?,
                    execution_id: row.get(4)?,
                    detail: row.get(5)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(events)
    }
}

#[cfg(test)]
#[path = "schedules_tests.rs"]
mod tests;
