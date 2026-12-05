//! Transactional `sky_events` and `domain_trigger_outbox` (`docs_stale`) host interface (`E10`, `4i`).

use ikore_sky::events::{SkyEventEnvelope, SkyEventKind};
use rusqlite::{Connection, Transaction, params};

use crate::persistence_service::PersistenceServiceError;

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
    _tx: &Transaction<'_>,
    _envelope: &SkyEventEnvelope,
) -> Result<(), PersistenceServiceError> {
    todo!("sky:4i")
}

/// Replays unemitted generation events on host startup over `ikore.db`, preserving
/// transactional deduplication for already-committed `(project_id, 'docs_stale', subject_id)`
/// rows (`E10`, `E12`, `4i`).
pub fn replay_unemitted_generation_events_on_startup(
    _conn: &mut Connection,
    _project_id: &str,
    _branch_ref: &str,
    _committed_generation_seq: u64,
    _envelopes: &[SkyEventEnvelope],
) -> Result<(), PersistenceServiceError> {
    todo!("sky:4i")
}
