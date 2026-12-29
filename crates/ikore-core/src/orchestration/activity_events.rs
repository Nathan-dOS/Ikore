//! The typed events the app turns into a notice or a sound (`N116`, `N125`, `F28-Q66`). A module
//! of `persistence_service`.
//!
//! Two records feed one reading: the notifications of the pipelines and the `started` lines of
//! the schedule. A schedule line gets its id when it falls due and only later becomes
//! `started`, so its place in the reading stops below the first line still due and remembers the
//! ones already read past it: nothing is skipped and nothing comes twice.

use std::collections::BTreeSet;

use rusqlite::params;
use serde::{Deserialize, Serialize};

use super::{PersistenceService, PersistenceServiceError as Error};

const CURSOR_KEY: &str = "ui.activity.cursor";
/// Events read at once: a first reading after a long time never floods the screen.
const MAX_EVENTS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    CheckpointCreated,
    /// 30 minutes, or 4 hours, without an answer.
    CheckpointWaiting,
    ExecutionCompleted,
    /// A pipeline passed something to another.
    Handoff,
    /// A scheduled run began, even one the developer set (`N125`).
    ScheduleStarted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEvent {
    pub kind: ActivityKind,
    pub project_id: String,
    pub project_name: String,
    pub execution_id: Option<String>,
    pub checkpoint_id: Option<String>,
    /// A silent pipeline's: neither a notice nor a sound (`N227`).
    pub silent: bool,
    pub text: String,
    pub at: String,
}

/// Where a reader is in the two records.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventCursor {
    pub notification: i64,
    pub schedule: i64,
    /// Schedule lines above `schedule` already read.
    #[serde(default)]
    pub schedule_read: BTreeSet<i64>,
}

fn kind_of(kind: &str) -> ActivityKind {
    match kind {
        "checkpoint_created" => ActivityKind::CheckpointCreated,
        "checkpoint_waiting" => ActivityKind::CheckpointWaiting,
        "execution_completed" => ActivityKind::ExecutionCompleted,
        _ => ActivityKind::Handoff,
    }
}

impl PersistenceService {
    /// Where the app stopped reading; a new database starts at its end, so the past is quiet.
    pub fn event_cursor(&self) -> Result<EventCursor, Error> {
        if let Some(cursor) = self
            .get_ui_preference(CURSOR_KEY)?
            .and_then(|text| serde_json::from_str(&text).ok())
        {
            return Ok(cursor);
        }
        let db = self.connection()?;
        let (notification, schedule): (i64, i64) = db.query_row(
            "SELECT (SELECT COALESCE(MAX(id), 0) FROM pipeline_notifications),
                    (SELECT COALESCE(MIN(id) - 1, (SELECT COALESCE(MAX(id), 0)
                                                     FROM pipeline_schedule_events))
                       FROM pipeline_schedule_events WHERE outcome='due')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        // The lines above one still due that already started are the past too.
        let schedule_read = db
            .prepare("SELECT id FROM pipeline_schedule_events WHERE id > ?1 AND outcome='started'")?
            .query_map([schedule], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(EventCursor {
            notification,
            schedule,
            schedule_read,
        })
    }

    pub fn save_event_cursor(&self, cursor: &EventCursor) -> Result<(), Error> {
        let text =
            serde_json::to_string(cursor).map_err(|error| Error::Runtime(error.to_string()))?;
        self.set_ui_preference(CURSOR_KEY, &text)?;
        Ok(())
    }

    /// The events of every project after `cursor`, in the order they happened, and where to go
    /// on from.
    pub fn activity_after(
        &self,
        cursor: &EventCursor,
    ) -> Result<(Vec<ActivityEvent>, EventCursor), Error> {
        let mut db = self.connection()?;
        // One snapshot for both records and for the place they leave the reader at.
        let tx = db.transaction()?;
        let mut next = cursor.clone();
        let mut events: Vec<(ActivityEvent, u8, i64)> = Vec::new();
        {
            let mut read = tx.prepare(
                "SELECT n.id, n.project_id, p.name, n.execution_id, n.checkpoint_id, n.kind,
                        n.silent, n.text, n.created_at
                   FROM pipeline_notifications n JOIN projects p ON p.id=n.project_id
                  WHERE n.id > ?1 ORDER BY n.id LIMIT ?2",
            )?;
            let rows = read.query_map(params![cursor.notification, MAX_EVENTS as i64], |row| {
                Ok((
                    ActivityEvent {
                        kind: kind_of(&row.get::<_, String>(5)?),
                        project_id: row.get(1)?,
                        project_name: row.get(2)?,
                        execution_id: row.get(3)?,
                        checkpoint_id: row.get(4)?,
                        silent: row.get(6)?,
                        text: row.get(7)?,
                        at: row.get(8)?,
                    },
                    row.get::<_, i64>(0)?,
                ))
            })?;
            for row in rows {
                let (event, id) = row?;
                next.notification = next.notification.max(id);
                events.push((event, 0, id));
            }
        }
        // A reading cut short leaves the later lines of the schedule for the next one: they come
        // after what was not read yet.
        let horizon = (events.len() == MAX_EVENTS)
            .then(|| events.last().map(|(event, _, _)| event.at.clone()))
            .flatten();
        {
            let mut read = tx.prepare(
                "SELECT e.id, e.project_id, p.name, e.execution_id, e.updated_at, e.outcome,
                        e.pipeline_id, x.definition_json
                   FROM pipeline_schedule_events e JOIN projects p ON p.id=e.project_id
                   LEFT JOIN pipeline_executions x ON x.id=e.execution_id
                  WHERE e.id > ?1 ORDER BY e.id",
            )?;
            let rows = read.query_map(params![cursor.schedule], |row| {
                let definition: Option<String> = row.get(7)?;
                let definition: serde_json::Value = definition
                    .and_then(|text| serde_json::from_str(&text).ok())
                    .unwrap_or_default();
                let pipeline: String = row.get(6)?;
                let name = definition["name"].as_str().unwrap_or(&pipeline);
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(5)?,
                    ActivityEvent {
                        kind: ActivityKind::ScheduleStarted,
                        project_id: row.get(1)?,
                        project_name: row.get(2)?,
                        execution_id: row.get(3)?,
                        checkpoint_id: None,
                        silent: definition["silent"].as_bool().unwrap_or_default(),
                        text: format!("`{name}` started on its schedule."),
                        at: row.get(4)?,
                    },
                ))
            })?;
            let mut settled = true;
            for row in rows {
                let (id, outcome, event) = row?;
                let later = horizon.as_ref().is_some_and(|horizon| event.at > *horizon);
                settled &= outcome != "due" && !later;
                if settled {
                    next.schedule = id;
                }
                if outcome == "started" && !later && !cursor.schedule_read.contains(&id) {
                    next.schedule_read.insert(id);
                    events.push((event, 1, id));
                }
            }
            next.schedule_read = next.schedule_read.split_off(&(next.schedule + 1));
        }
        events.sort_by(|(a, source_a, id_a), (b, source_b, id_b)| {
            (&a.at, source_a, id_a).cmp(&(&b.at, source_b, id_b))
        });
        Ok((
            events.into_iter().map(|(event, _, _)| event).collect(),
            next,
        ))
    }
}

#[cfg(test)]
#[path = "activity_events_tests.rs"]
mod tests;
