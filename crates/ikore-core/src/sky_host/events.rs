//! Transactional `sky_events` and `domain_trigger_outbox` (`docs_stale`) host interface (`E10`, `4i`).

use ikore_sky::events::{
    SkyEventEnvelope, SkyEventKind, build_docs_stale_payload, format_docs_stale_subject_id,
};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};

use crate::custom_pipelines::DomainEvent;
use crate::persistence_service::{PersistenceService, PersistenceServiceError};

/// Stores a published generation's envelopes in the writer's E8 transaction.
pub fn insert_sky_event_envelopes_in_tx(
    tx: &Transaction<'_>,
    envelopes: &[SkyEventEnvelope],
) -> Result<(), PersistenceServiceError> {
    if envelopes.is_empty() {
        return Ok(());
    }
    let mut insert = tx.prepare_cached(
        "INSERT OR IGNORE INTO sky_events(project_id, branch_ref, generation_seq, event, head_oid, envelope_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for envelope in envelopes {
        let event = match envelope.event {
            SkyEventKind::StarsStale => "stars.stale",
            SkyEventKind::StarsQuarantined => "stars.quarantined",
        };
        let json = serde_json::to_string(envelope)
            .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
        insert.execute(params![
            envelope.project_id,
            envelope.branch_ref,
            envelope.generation_seq,
            event,
            envelope.head_oid,
            json
        ])?;
    }
    Ok(())
}

/// Emits `sky_events` and (for `stars.stale` when a ready `docs_stale` listener exists)
/// inserts a single deduplicated row into `domain_trigger_outbox` inside the caller's
/// `ikore.db` transaction without adding a unique index to the `V79` schema (`E10`, `4i`).
pub fn emit_sky_events_and_docs_stale_in_tx(
    tx: &Transaction<'_>,
    envelope: &SkyEventEnvelope,
) -> Result<(), PersistenceServiceError> {
    insert_sky_event_envelopes_in_tx(tx, std::slice::from_ref(envelope))?;
    // The default `star-repair` queues the stale Stars in this same transaction (`F28 3E`);
    // a failure of the queue is logged and never undoes Sky's own events.
    crate::persistence_service::pipeline_defaults::best_effort_in(tx, "star_repair_queue", |db| {
        crate::persistence_service::star_repair::enqueue_stale_in_tx(db, envelope)
    });
    let Some(payload) = build_docs_stale_payload(envelope) else {
        return Ok(());
    };
    let subject_id = format_docs_stale_subject_id(&envelope.branch_ref, envelope.generation_seq);
    let already_exists: bool = tx.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM domain_trigger_outbox
              WHERE project_id = ?1 AND event = 'docs_stale' AND subject_id = ?2
         )",
        params![envelope.project_id, subject_id],
        |row| row.get(0),
    )?;
    if already_exists {
        return Ok(());
    }
    let payload_value = serde_json::to_value(&payload)
        .map_err(|error| PersistenceServiceError::Runtime(error.to_string()))?;
    let now = chrono::Utc::now().to_rfc3339();
    PersistenceService::record_domain_event_in_tx(
        tx,
        &envelope.project_id,
        DomainEvent::DocsStale,
        None,
        Some(&subject_id),
        payload_value,
        &now,
    )?;
    Ok(())
}

/// Replays unemitted generation events on host startup over `ikore.db`, preserving
/// transactional deduplication for already-committed `(project_id, 'docs_stale', subject_id)`
/// rows (`E10`, `E12`, `4i`).
pub fn replay_unemitted_generation_events_on_startup(
    conn: &mut Connection,
    project_id: &str,
    branch_ref: &str,
    committed_generation_seq: u64,
    envelopes: &[SkyEventEnvelope],
) -> Result<(), PersistenceServiceError> {
    for envelope in envelopes {
        if envelope.project_id != project_id
            || envelope.branch_ref != branch_ref
            || envelope.generation_seq > committed_generation_seq
        {
            continue;
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        emit_sky_events_and_docs_stale_in_tx(&tx, envelope)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom_pipelines::{
        CUSTOM_PIPELINE_SCHEMA_VERSION, CustomPipelineDefinitionV1, GateStep, PipelineStep,
        PipelineTrigger, SaveCustomPipelineOutcome, SaveCustomPipelineRequest,
    };
    use crate::persistence_service::CreateProjectRequest;
    use ikore_sky::coordinates::{StarState, StarStateTransition};
    use ikore_sky::events::{SkyEventCause, SkyEventCauseKind};
    use ikore_sky::observatory::{ConstellationId, StarId};

    fn project_with_docs_stale_listener() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        PersistenceService,
        String,
    ) {
        let data = tempfile::tempdir().expect("temp data dir");
        let workspace = tempfile::tempdir().expect("temp workspace dir");
        let service = PersistenceService::initialize(data.path()).expect("initialize db");
        let project_id = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Sky events unit fixture".to_owned()),
            })
            .expect("create project")
            .project
            .id;
        let saved = service
            .save_custom_pipeline(SaveCustomPipelineRequest {
                project_id: project_id.clone(),
                pipeline_id: None,
                expected_version: None,
                scope: None,
                parent_pipeline_id: None,
                name: "Sky stale listener".to_owned(),
                description: "Listens to docs_stale.".to_owned(),
                definition: CustomPipelineDefinitionV1 {
                    schema_version: CUSTOM_PIPELINE_SCHEMA_VERSION,
                    trigger: PipelineTrigger::DomainEvent {
                        event: DomainEvent::DocsStale,
                        stage: None,
                    },
                    steps: vec![PipelineStep::Gate(GateStep {
                        id: "review".to_owned(),
                        label: "Review stale".to_owned(),
                        prompt: "Review stale Stars.".to_owned(),
                    })],
                },
            })
            .expect("save listener");
        assert!(matches!(saved, SaveCustomPipelineOutcome::Saved { .. }));
        (data, workspace, service, project_id)
    }

    fn envelope(
        project_id: &str,
        branch_ref: &str,
        generation_seq: u64,
        event: SkyEventKind,
        star_id: &str,
    ) -> SkyEventEnvelope {
        let state = match event {
            SkyEventKind::StarsStale => StarState::Stale,
            SkyEventKind::StarsQuarantined => StarState::Quarantined,
        };
        SkyEventEnvelope {
            event,
            project_id: project_id.to_owned(),
            branch_ref: branch_ref.to_owned(),
            head_oid: "deadbeef01".to_owned(),
            generation_seq,
            cause: SkyEventCause {
                kind: SkyEventCauseKind::Publication,
                paths: vec!["src/billing/order.py".to_owned()],
            },
            stars: vec![StarStateTransition {
                star_id: StarId(star_id.to_owned()),
                constellation_id: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()),
                previous_state: StarState::Verified,
                state,
            }],
        }
    }

    #[test]
    fn quarantined_envelope_never_emits_domain_trigger_outbox_row() {
        let (_data, _ws, service, project_id) = project_with_docs_stale_listener();
        let mut db = service.connection().expect("db");
        let quarantined = envelope(
            &project_id,
            "main",
            4,
            SkyEventKind::StarsQuarantined,
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
        );
        let tx = db.transaction().expect("tx");
        emit_sky_events_and_docs_stale_in_tx(&tx, &quarantined).expect("emit");
        tx.commit().expect("commit");

        let sky_events: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM sky_events WHERE project_id=?1 AND event='stars.quarantined'",
                [&project_id],
                |row| row.get(0),
            )
            .expect("sky_events count");
        let outbox_rows: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM domain_trigger_outbox WHERE project_id=?1",
                [&project_id],
                |row| row.get(0),
            )
            .expect("outbox count");
        assert_eq!(sky_events, 1);
        assert_eq!(outbox_rows, 0);
    }

    #[test]
    fn startup_replay_skips_uncommitted_generations_and_is_idempotent() {
        let (_data, _ws, service, project_id) = project_with_docs_stale_listener();
        let mut db = service.connection().expect("db");
        let committed = envelope(
            &project_id,
            "main",
            5,
            SkyEventKind::StarsStale,
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B",
        );
        let uncommitted = envelope(
            &project_id,
            "main",
            6,
            SkyEventKind::StarsStale,
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0C",
        );
        let other_branch = envelope(
            &project_id,
            "feat/other",
            5,
            SkyEventKind::StarsStale,
            "star_01JDXK3M9Q7Z4V8B2N6C5T1R0D",
        );
        let batch = [committed, uncommitted, other_branch];

        replay_unemitted_generation_events_on_startup(&mut db, &project_id, "main", 5, &batch)
            .expect("first replay");
        replay_unemitted_generation_events_on_startup(&mut db, &project_id, "main", 5, &batch)
            .expect("second replay");

        let sky_events: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM sky_events WHERE project_id=?1",
                [&project_id],
                |row| row.get(0),
            )
            .expect("sky_events");
        let subjects: Vec<String> = db
            .prepare(
                "SELECT subject_id FROM domain_trigger_outbox WHERE project_id=?1 AND event='docs_stale'",
            )
            .expect("prepare")
            .query_map([&project_id], |row| row.get(0))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect");
        assert_eq!(sky_events, 1);
        assert_eq!(subjects, vec!["sky:main:5:stars.stale".to_owned()]);
    }
}
