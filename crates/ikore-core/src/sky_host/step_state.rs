//! The saved state of a paused Sky step in `ikore.db` (`FD2`, `E8`, `4-Q55`, `V81`).
//!
//! A pause writes the step's state in the same transaction as the pause itself; a resume reads
//! it back; the end or cancellation of the step deletes it. After a crash without a pause, the
//! step resumes from the last saved state plus the queries the `E8` writer already stored after
//! it, so at most one flush window of debits is lost. Proposals and `F8` counts made after the
//! last pause are lost with the crash. The token never reaches this table.

use ikore_sky::tools::{ExecutionId, StepStateSnapshot};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::persistence_service::PersistenceServiceError;

#[derive(Serialize, Deserialize)]
struct PersistedStep {
    #[serde(flatten)]
    snapshot: StepStateSnapshot,
    #[serde(default)]
    durable_debits: Option<u32>,
}

fn encode(
    snapshot: &StepStateSnapshot,
    durable_debits: u32,
) -> Result<String, PersistenceServiceError> {
    serde_json::to_string(&PersistedStep {
        snapshot: snapshot.clone(),
        durable_debits: Some(durable_debits),
    })
    .map_err(|_| {
        PersistenceServiceError::Validation("The Sky step state could not be encoded.".to_owned())
    })
}

fn decode(json: &str) -> Result<PersistedStep, PersistenceServiceError> {
    serde_json::from_str(json).map_err(|_| {
        PersistenceServiceError::Validation("The saved Sky step state is unreadable.".to_owned())
    })
}

/// Saves the state of a pausing step inside the caller's pause transaction (`FD2`).
pub fn save_paused_step(
    transaction: &Transaction<'_>,
    snapshot: &StepStateSnapshot,
) -> Result<(), PersistenceServiceError> {
    save_paused_step_with_reason(transaction, snapshot, None)
}

/// Saves the state of a pausing step with an optional durable `pause_reason` (`V86`, `5-Q12`, `FD2`).
pub fn save_paused_step_with_reason(
    transaction: &Transaction<'_>,
    snapshot: &StepStateSnapshot,
    pause_reason: Option<&str>,
) -> Result<(), PersistenceServiceError> {
    transaction.execute(
        "INSERT INTO sky_step_state(execution_id, project_id, state_json, paused_at, pause_reason)
         VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?4)
         ON CONFLICT(execution_id) DO UPDATE SET
             project_id = excluded.project_id,
             state_json = excluded.state_json,
             paused_at = excluded.paused_at,
             pause_reason = COALESCE(excluded.pause_reason, sky_step_state.pause_reason)",
        params![
            snapshot.execution_id.0,
            snapshot.project_id,
            encode(
                snapshot,
                step_debits(transaction, &snapshot.execution_id, &snapshot.project_id)?
            )?,
            pause_reason
        ],
    )?;
    Ok(())
}

/// Returns the durable `pause_reason` recorded alongside a paused Sky step, if any (`V86`, `5-Q12`).
pub fn load_paused_step_reason(
    connection: &Connection,
    execution: &ExecutionId,
) -> Result<Option<String>, PersistenceServiceError> {
    Ok(connection
        .query_row(
            "SELECT pause_reason FROM sky_step_state WHERE execution_id = ?1",
            [&execution.0],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Target kind for durable `base_changed` pause requests (`V86`, `5-Q12`).
pub const BASE_CHANGED_TARGET_JOB: &str = "job";
/// Target kind for durable `base_changed` pause requests on custom pipeline runs (`V86`, `5-Q12`).
pub const BASE_CHANGED_TARGET_PIPELINE_RUN: &str = "pipeline_run";

/// Persists a pending `base_changed` pause request before cancellation finishes parking (`V86`, `5-Q12`).
pub fn record_pending_base_changed_pause(
    transaction: &Transaction<'_>,
    target_kind: &str,
    target_id: &str,
    project_id: &str,
    reason: &str,
    diagnostic: &str,
) -> Result<(), PersistenceServiceError> {
    transaction.execute(
        "INSERT INTO sky_pending_base_changed_pauses(
             target_kind, target_id, project_id, reason, diagnostic, requested_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT(target_kind, target_id) DO UPDATE SET
             project_id = excluded.project_id,
             reason = excluded.reason,
             diagnostic = excluded.diagnostic,
             requested_at = excluded.requested_at",
        params![target_kind, target_id, project_id, reason, diagnostic],
    )?;
    Ok(())
}

/// Returns whether a durable `base_changed` pause request is recorded for `(target_kind, target_id)` (`V86`, `5-Q12`).
pub fn has_pending_base_changed_pause(
    connection: &Connection,
    target_kind: &str,
    target_id: &str,
) -> Result<bool, PersistenceServiceError> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM sky_pending_base_changed_pauses
              WHERE target_kind = ?1 AND target_id = ?2
         )",
        params![target_kind, target_id],
        |row| row.get(0),
    )?;
    Ok(exists)
}

/// Reads and deletes a durable `base_changed` pause request for `(target_kind, target_id)` (`V86`, `5-Q12`).
pub fn take_pending_base_changed_pause(
    connection: &Connection,
    target_kind: &str,
    target_id: &str,
) -> Result<Option<String>, PersistenceServiceError> {
    let diagnostic: Option<String> = connection
        .query_row(
            "SELECT diagnostic FROM sky_pending_base_changed_pauses
              WHERE target_kind = ?1 AND target_id = ?2",
            params![target_kind, target_id],
            |row| row.get(0),
        )
        .optional()?;
    if diagnostic.is_some() {
        connection.execute(
            "DELETE FROM sky_pending_base_changed_pauses
              WHERE target_kind = ?1 AND target_id = ?2",
            params![target_kind, target_id],
        )?;
    }
    Ok(diagnostic)
}

/// Loads all pending `base_changed` pause requests for `target_kind` (`V86`, `5-Q12`).
pub fn load_all_pending_base_changed_pauses(
    connection: &Connection,
    target_kind: &str,
) -> Result<Vec<(String, String, String)>, PersistenceServiceError> {
    let mut stmt = connection.prepare(
        "SELECT target_id, reason, diagnostic
           FROM sky_pending_base_changed_pauses
          WHERE target_kind = ?1
          ORDER BY requested_at ASC, target_id ASC",
    )?;
    let rows = stmt
        .query_map([target_kind], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Deletes a durable `base_changed` pause request after crash recovery consumes it (`V86`, `5-Q12`).
pub fn delete_pending_base_changed_pause(
    connection: &Connection,
    target_kind: &str,
    target_id: &str,
) -> Result<(), PersistenceServiceError> {
    connection.execute(
        "DELETE FROM sky_pending_base_changed_pauses
          WHERE target_kind = ?1 AND target_id = ?2",
        params![target_kind, target_id],
    )?;
    Ok(())
}

/// The state saved at the last pause, if any.
pub fn load_paused_step(
    connection: &Connection,
    execution: &ExecutionId,
) -> Result<Option<StepStateSnapshot>, PersistenceServiceError> {
    connection
        .query_row(
            "SELECT state_json FROM sky_step_state WHERE execution_id = ?1",
            [&execution.0],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .map(|json| decode(&json).map(|saved| saved.snapshot))
        .transpose()
}

/// The state to resume after a crash: the last saved state plus every query the `E8` writer
/// stored for the step after it (`4-Q55`).
pub fn recover_step_after_crash(
    connection: &Connection,
    execution: &ExecutionId,
) -> Result<Option<StepStateSnapshot>, PersistenceServiceError> {
    let Some((json, paused_at)) = connection
        .query_row(
            "SELECT state_json, paused_at FROM sky_step_state WHERE execution_id = ?1",
            [&execution.0],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let PersistedStep {
        mut snapshot,
        durable_debits,
    } = decode(&json)?;
    let later = match durable_debits {
        Some(before) => {
            step_debits(connection, execution, &snapshot.project_id)?.saturating_sub(before)
        }
        None => {
            // V81 snapshots saved before the watermark was introduced use the original timestamp.
            let count: u64 = connection.query_row(
                "SELECT COUNT(*) FROM sky_search_traces WHERE execution_id = ?1 AND created_at > ?2",
                params![execution.0, paused_at], |row| row.get(0),
            )?;
            u32::try_from(count).unwrap_or(u32::MAX)
        }
    };
    snapshot.queries_used = snapshot.queries_used.saturating_add(later);
    Ok(Some(snapshot))
}

/// A step can crash before its first pause. The durable debit trace then starts
/// at zero and there is no saved proposal or replay state to restore.
pub(crate) fn step_debits(
    connection: &Connection,
    execution: &ExecutionId,
    project_id: &str,
) -> Result<u32, PersistenceServiceError> {
    let count: u64 = connection.query_row(
        "SELECT (SELECT count(*) FROM sky_search_traces WHERE execution_id=?1 AND project_id=?2)
              + (SELECT count(*) FROM capability_uses WHERE subject=?3 AND project_id=?2
                   AND outcome='allowed' AND capability LIKE 'mcp:ikore/propose_constellation:inspect:%')",
        params![execution.0, project_id, format!("sky-executor:{}", execution.0)],
        |row| row.get(0),
    )?;
    Ok(u32::try_from(count).unwrap_or(u32::MAX))
}

/// Deletes the saved state of a step that ended or was cancelled (`FD2`).
pub fn delete_step_state(
    connection: &Connection,
    execution: &ExecutionId,
) -> Result<(), PersistenceServiceError> {
    connection.execute(
        "DELETE FROM sky_step_state WHERE execution_id = ?1",
        [&execution.0],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use ikore_sky::tools::{StepRegistration, StepStateStore};

    use super::*;
    use crate::persistence_service::{CreateProjectRequest, PersistenceService};

    fn project(service: &PersistenceService, dir: &std::path::Path) -> String {
        service
            .create_project(CreateProjectRequest {
                workspace_path: dir.to_string_lossy().into_owned(),
                name: Some("Sky step state".to_owned()),
            })
            .expect("project")
            .project
            .id
    }

    #[test]
    fn a_paused_step_round_trips_and_a_crash_adds_the_later_stored_queries() {
        let data = tempfile::tempdir().expect("data");
        let workspace = tempfile::tempdir().expect("workspace");
        let service = PersistenceService::initialize(data.path()).expect("db");
        let project = project(&service, workspace.path());
        let states = StepStateStore::default();
        let execution = ExecutionId("step-1".to_owned());
        states
            .open_step(StepRegistration::own_project(
                execution.clone(),
                project.clone(),
                5,
                12,
            ))
            .expect("open");
        states.reserve_queries(&execution, 2, 5).expect("debit");
        let snapshot = states.snapshot(&execution).expect("snapshot");

        let mut db = service.connection().expect("db");
        let transaction = db.transaction().expect("tx");
        save_paused_step(&transaction, &snapshot).expect("save");
        transaction.commit().expect("commit");
        assert_eq!(
            load_paused_step(&db, &execution).expect("load"),
            Some(snapshot.clone())
        );

        db.execute(
            "INSERT INTO sky_search_traces(project_id, execution_id, query_index, query_type,
                                           head_oid, model_digest)
             VALUES (?1, 'step-1', 0, 'path', 'h', 'd'), (?1, 'step-1', 1, 'path', 'h', 'd'),
                    (?1, 'other-step', 0, 'path', 'h', 'd')",
            [&project],
        )
        .expect("traces stored after the pause");
        let recovered = recover_step_after_crash(&db, &execution)
            .expect("recover")
            .expect("state");
        assert_eq!(recovered.queries_used, 4, "2 saved + 2 stored afterwards");

        delete_step_state(&db, &execution).expect("delete");
        assert_eq!(load_paused_step(&db, &execution).expect("load"), None);
    }

    #[test]
    fn deleting_the_project_drops_its_saved_steps() {
        let data = tempfile::tempdir().expect("data");
        let workspace = tempfile::tempdir().expect("workspace");
        let service = PersistenceService::initialize(data.path()).expect("db");
        let project = project(&service, workspace.path());
        let states = StepStateStore::default();
        let execution = ExecutionId("step-2".to_owned());
        states
            .open_step(StepRegistration::own_project(
                execution.clone(),
                project.clone(),
                3,
                3,
            ))
            .expect("open");
        let mut db = service.connection().expect("db");
        let transaction = db.transaction().expect("tx");
        save_paused_step(
            &transaction,
            &states.snapshot(&execution).expect("snapshot"),
        )
        .expect("save");
        transaction.commit().expect("commit");
        db.execute("DELETE FROM projects WHERE id = ?1", [&project])
            .expect("delete project");
        assert_eq!(load_paused_step(&db, &execution).expect("load"), None);
    }
}
