//! The saved state of a paused Sky step in `ikore.db` (`FD2`, `E8`, `4-Q55`, `V81`).
//!
//! A pause writes the step's state in the same transaction as the pause itself; a resume reads
//! it back; the end or cancellation of the step deletes it. After a crash without a pause, the
//! step resumes from the last saved state plus the queries the `E8` writer already stored after
//! it, so at most one flush window of debits is lost. Proposals and `F8` counts made after the
//! last pause are lost with the crash. The token never reaches this table.

use ikore_sky::tools::{ExecutionId, StepStateSnapshot};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::persistence_service::PersistenceServiceError;

fn encode(snapshot: &StepStateSnapshot) -> Result<String, PersistenceServiceError> {
    serde_json::to_string(snapshot).map_err(|_| {
        PersistenceServiceError::Validation("The Sky step state could not be encoded.".to_owned())
    })
}

fn decode(json: &str) -> Result<StepStateSnapshot, PersistenceServiceError> {
    serde_json::from_str(json).map_err(|_| {
        PersistenceServiceError::Validation("The saved Sky step state is unreadable.".to_owned())
    })
}

/// Saves the state of a pausing step inside the caller's pause transaction (`FD2`).
pub fn save_paused_step(
    transaction: &Transaction<'_>,
    snapshot: &StepStateSnapshot,
) -> Result<(), PersistenceServiceError> {
    transaction.execute(
        "INSERT INTO sky_step_state(execution_id, project_id, state_json, paused_at)
         VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT(execution_id) DO UPDATE SET
             project_id = excluded.project_id,
             state_json = excluded.state_json,
             paused_at = excluded.paused_at",
        params![
            snapshot.execution_id.0,
            snapshot.project_id,
            encode(snapshot)?
        ],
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
        .map(|json| decode(&json))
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
    let mut snapshot = decode(&json)?;
    let later: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sky_search_traces WHERE execution_id = ?1 AND created_at > ?2",
        params![execution.0, paused_at],
        |row| row.get(0),
    )?;
    snapshot.queries_used = snapshot
        .queries_used
        .saturating_add(u32::try_from(later).unwrap_or(u32::MAX));
    Ok(Some(snapshot))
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

        std::thread::sleep(std::time::Duration::from_millis(5));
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
