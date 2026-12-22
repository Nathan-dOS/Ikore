//! Feature 27 (Camada C): transactional domain trigger outbox and dispatcher.
//!
//! Domain subsystems (`feature_forge`, `companion_notes`, `sky_host`,
//! and checkpoint opening) write rows into `domain_trigger_outbox` inside
//! their own SQLite transactions only when a ready pipeline box in that
//! project listens to the event. The automation lane dispatches pending rows in
//! FIFO order and enforces idempotency (`custom_pipeline_runs_once_per_domain_event`).

use rusqlite::{Connection, TransactionBehavior, params};
use serde_json::Value;
use uuid::Uuid;

use super::custom_pipeline_store::{RunTrigger, insert_run, now};
use super::custom_pipeline_triggers::listeners;
use super::{PersistenceService, PersistenceServiceError};
use crate::custom_pipelines::{DomainEvent, PipelineTrigger};

const DISPATCH_BATCH: u32 = 32;
pub(crate) const DISCARD_NO_READY_LISTENERS: &str = "no_ready_listeners";

fn trigger_matches(trigger: &PipelineTrigger, event: DomainEvent, stage: Option<&str>) -> bool {
    match trigger {
        PipelineTrigger::DomainEvent {
            event: configured,
            stage: configured_stage,
        } if *configured == event => {
            configured_stage.is_none() || configured_stage.as_deref() == stage
        }
        _ => false,
    }
}

impl PersistenceService {
    /// Inserts a `pending` row into `domain_trigger_outbox` inside the caller's
    /// transaction when at least one ready box in `project_id` listens to the
    /// event. Returns `true` when an event row was queued.
    pub(crate) fn record_domain_event_in_tx(
        tx: &Connection,
        project_id: &str,
        event: DomainEvent,
        stage: Option<&str>,
        subject_id: Option<&str>,
        payload: Value,
        at: &str,
    ) -> Result<bool, PersistenceServiceError> {
        // F28 3A: an activated repository pipeline listens like a legacy box.
        if !listeners(tx, project_id)?
            .iter()
            .chain(super::pipeline_engine::file_listeners(tx, project_id)?.iter())
            .any(|(_, trigger)| trigger_matches(trigger, event, stage))
        {
            return Ok(false);
        }
        let payload_json = serde_json::to_string(&payload)
            .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
        tx.execute(
            "INSERT INTO domain_trigger_outbox(
               id, project_id, event, stage, subject_id, payload_json, state, created_at
             ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7)",
            params![
                Uuid::new_v4().to_string(),
                project_id,
                event.as_str(),
                stage,
                subject_id,
                payload_json,
                at,
            ],
        )?;
        Ok(true)
    }

    /// Dispatches pending `domain_trigger_outbox` rows into queued pipeline runs.
    /// Returns the number of newly started runs.
    pub(crate) fn dispatch_domain_triggers(&self) -> Result<usize, PersistenceServiceError> {
        let mut db = self.connection()?;
        // Filter out `feature_approved` rows whose Forge plan publication is not yet `applied` so
        // conflicted publications cannot cause head-of-line starvation for other outbox events.
        let pending = db
            .prepare(
                "SELECT o.id, o.project_id, o.event, o.stage, o.payload_json
                   FROM domain_trigger_outbox o
                  WHERE o.state='pending'
                    AND (
                        o.event <> 'feature_approved'
                        OR o.subject_id IS NULL
                        OR NOT EXISTS(
                            SELECT 1 FROM forge_features f WHERE f.id = o.subject_id
                        )
                        OR EXISTS(
                            SELECT 1 FROM forge_publications p
                              JOIN forge_features f ON f.id = p.feature_id
                             WHERE p.feature_id = o.subject_id
                               AND p.revision = COALESCE(
                                   CAST(json_extract(o.payload_json, '$.revision') AS INTEGER),
                                   f.approved_revision
                               )
                               AND p.state = 'applied'
                               AND NOT EXISTS(SELECT 1 FROM forge_rupture_publications s JOIN forge_creation_approvals a ON a.creation_id=s.creation_id
                                   WHERE a.feature_id=p.feature_id AND a.revision=p.revision AND s.state<>'published')
                        )
                    )
                  ORDER BY o.created_at, o.id
                  LIMIT ?1",
            )?
            .query_map([DISPATCH_BATCH], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        if pending.is_empty() {
            return Ok(0);
        }

        let mut started = 0usize;
        let mut processes = Vec::new();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let at = now();
        for (outbox_id, project_id, event_raw, stage, payload) in pending {
            let state: Option<String> = tx
                .query_row(
                    "SELECT state FROM domain_trigger_outbox WHERE id=?1",
                    [&outbox_id],
                    |row| row.get(0),
                )
                .ok();
            if state.as_deref() != Some("pending") {
                continue;
            }
            let Some(event) = DomainEvent::parse(&event_raw) else {
                tx.execute(
                    "UPDATE domain_trigger_outbox
                        SET state='discarded', discard_reason='unknown_event', dispatched_at=?2
                      WHERE id=?1",
                    params![outbox_id, at],
                )?;
                continue;
            };
            // F28 3F (`I69`, F28-Q46): an approval reaches its listeners only once the plan it
            // published is on disk; until the host reconciles the files (or the developer
            // decides a conflict), the event waits in the outbox.
            if event == DomainEvent::FeatureApproved && approval_unpublished(&tx, &outbox_id)? {
                continue;
            }
            let matching: Vec<String> = listeners(&tx, &project_id)?
                .into_iter()
                .filter(|(_, trigger)| trigger_matches(trigger, event, stage.as_deref()))
                .map(|(pipeline_id, _)| pipeline_id)
                .collect();
            let files: Vec<String> = super::pipeline_engine::file_listeners(&tx, &project_id)?
                .into_iter()
                .filter(|(_, trigger)| trigger_matches(trigger, event, stage.as_deref()))
                .map(|(pipeline_id, _)| pipeline_id)
                .collect();
            let mut started_any = false;
            for pipeline_id in &files {
                let start = super::pipeline_engine::start_from_registry_in_tx(
                    &tx,
                    &project_id,
                    pipeline_id,
                    crate::pipeline_files::execution::ExecutionTrigger::DomainEvent {
                        key: outbox_id.clone(),
                        payload: payload.clone(),
                    },
                    &at,
                )?;
                match start.outcome {
                    crate::pipeline_files::execution::StartPipelineOutcome::Started { .. } => {
                        started += 1;
                        started_any = true;
                    }
                    crate::pipeline_files::execution::StartPipelineOutcome::Duplicate {
                        ..
                    } => {
                        started_any = true;
                    }
                    crate::pipeline_files::execution::StartPipelineOutcome::Refused { .. } => {}
                }
                processes.extend(start.processes);
            }
            if matching.is_empty() && !started_any {
                tx.execute(
                    "UPDATE domain_trigger_outbox
                        SET state='discarded', discard_reason=?2, dispatched_at=?3
                      WHERE id=?1",
                    params![outbox_id, DISCARD_NO_READY_LISTENERS, at],
                )?;
                continue;
            }
            let trigger = RunTrigger::DomainEvent {
                payload,
                outbox_id: outbox_id.clone(),
            };
            for pipeline_id in matching {
                let already: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM custom_pipeline_runs WHERE pipeline_id=?1 AND domain_event_id=?2)",
                    params![pipeline_id, outbox_id],
                    |row| row.get(0),
                )?;
                if already {
                    started_any = true;
                    continue;
                }
                if insert_run(&tx, &project_id, &pipeline_id, &trigger, &at)?.is_ok() {
                    started += 1;
                    started_any = true;
                }
            }
            let (final_state, reason) = if started_any {
                ("dispatched", None)
            } else {
                ("discarded", Some(DISCARD_NO_READY_LISTENERS))
            };
            tx.execute(
                "UPDATE domain_trigger_outbox
                    SET state=?2, discard_reason=?3, dispatched_at=?4
                  WHERE id=?1",
                params![outbox_id, final_state, reason, at],
            )?;
        }
        tx.commit()?;
        self.cancel_node_processes(&processes);
        if started > 0 {
            self.runtime_control.wakeup.notify_waiters();
        }
        Ok(started)
    }
}

/// True while the Forge publication of the approved revision behind an outbox row is not applied
/// (`F28-Q46`, `I69`). Fail-closed for every real Forge feature: a missing, pending, or conflicted
/// publication row for the approved revision holds `FeatureApproved` until applied.
fn approval_unpublished(
    tx: &rusqlite::Transaction<'_>,
    outbox_id: &str,
) -> Result<bool, PersistenceServiceError> {
    use rusqlite::OptionalExtension;

    let Some((subject_id, payload_json)): Option<(Option<String>, String)> = tx
        .query_row(
            "SELECT subject_id, payload_json FROM domain_trigger_outbox WHERE id=?1",
            [outbox_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
    else {
        return Ok(false);
    };
    let Some(feature_id) = subject_id else {
        return Ok(false);
    };
    let payload_revision = serde_json::from_str::<Value>(&payload_json)
        .ok()
        .and_then(|value| value.get("revision").and_then(Value::as_u64));
    let approved_revision: Option<Option<i64>> = tx
        .query_row(
            "SELECT approved_revision FROM forge_features WHERE id=?1",
            [&feature_id],
            |row| row.get(0),
        )
        .optional()?;
    let target_revision = payload_revision
        .map(|rev| i64::try_from(rev).unwrap_or(i64::MAX))
        .or_else(|| approved_revision.flatten());
    if let Some(revision) = target_revision {
        // Real Forge approval: require an applied publication for this exact revision.
        let applied: bool = tx.query_row(
            "SELECT EXISTS(
                 SELECT 1 FROM forge_publications
                  WHERE feature_id=?1 AND revision=?2 AND state='applied'
                    AND NOT EXISTS(SELECT 1 FROM forge_rupture_publications s JOIN forge_creation_approvals a ON a.creation_id=s.creation_id
                        WHERE a.feature_id=?1 AND a.revision=?2 AND s.state<>'published'))",
            params![feature_id, revision],
            |row| row.get(0),
        )?;
        return Ok(!applied);
    }
    if approved_revision.is_some() {
        // Feature exists in Forge without an approved revision yet: hold.
        return Ok(true);
    }
    // Synthetic outbox event with no Forge feature row: only hold if a publication row is unapplied.
    Ok(tx.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM forge_publications
              WHERE feature_id=?1 AND state<>'applied')",
        [&feature_id],
        |row| row.get(0),
    )?)
}
