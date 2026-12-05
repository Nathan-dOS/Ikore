//! Derives an event batch from two published index generations (`CO-R16`, `E10`).

use rusqlite::{Connection, OptionalExtension, params};

use crate::coordinates::{StarState, StarStateTransition};
use crate::events::{SkyEventCause, SkyEventEnvelope, build_generation_event_envelopes};
use crate::observatory::{ConstellationId, StarId};

use super::database::{
    connect, index_unavailable, project_id, read_generation, require_generation,
};
use super::{GenerationIdentity, IndexError, SkyIndexHandle};

/// The result of deriving a generation's events, including an explicit unrecoverable gap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenerationEvents {
    Envelopes(Vec<SkyEventEnvelope>),
    PreviousGenerationPruned(u64),
}

/// Records enough publication metadata to rederive the identical envelope after a crash.
pub(super) fn record_generation_cause(
    connection: &Connection,
    generation: &GenerationIdentity,
    previous: Option<u64>,
    cause: &SkyEventCause,
) -> Result<(), IndexError> {
    let cause = serde_json::to_string(cause).map_err(|_| index_unavailable())?;
    connection.execute(
        "INSERT INTO sky_generation_causes(generation_seq, previous_generation_seq, cause_json)
         VALUES (?1, ?2, ?3)",
        params![generation.seq, previous, cause],
    )?;
    Ok(())
}

pub(super) fn active_branch_seq(
    connection: &Connection,
    project: &str,
    branch: &str,
) -> Result<Option<u64>, IndexError> {
    Ok(connection
        .query_row(
            "SELECT generation_seq FROM sky_generations WHERE project_id = ?1 AND branch_ref = ?2
         AND state = 'active'",
            params![project, branch],
            |row| row.get(0),
        )
        .optional()?)
}

/// The currently published generation of each branch, for recovery before the next rebuild.
pub fn active_branch_generations(
    handle: &SkyIndexHandle,
) -> Result<Vec<GenerationIdentity>, IndexError> {
    let connection = connect(handle, false)?;
    let mut statement = connection.prepare(
        "SELECT project_id, branch_ref, head_oid, format_version, generation_seq
         FROM sky_generations WHERE project_id = ?1 AND state = 'active' ORDER BY branch_ref",
    )?;
    let rows = statement.query_map([project_id(handle)?], read_generation)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Compares projection states in one read transaction. Only Stars present in both generations
/// can emit, including transitions from a state excluded from the search projection.
pub fn derive_generation_events(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
) -> Result<GenerationEvents, IndexError> {
    let mut connection = connect(handle, false)?;
    let transaction = connection.transaction()?;
    require_generation(&transaction, project_id(handle)?, generation)?;
    let metadata = transaction
        .query_row(
            "SELECT previous_generation_seq, cause_json FROM sky_generation_causes
         WHERE generation_seq = ?1",
            [generation.seq],
            |row| Ok((row.get::<_, Option<u64>>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((Some(previous), cause)) = metadata else {
        return Ok(GenerationEvents::Envelopes(Vec::new()));
    };
    let previous_exists: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM sky_generations WHERE generation_seq = ?1
                       AND project_id = ?2 AND branch_ref = ?3)",
        params![previous, generation.project_id, generation.branch_ref],
        |row| row.get(0),
    )?;
    if !previous_exists {
        return Ok(GenerationEvents::PreviousGenerationPruned(previous));
    }
    let mut statement = transaction.prepare(
        "SELECT current.id, current.constellation_id, previous.state, current.state
         FROM stars AS current JOIN stars AS previous
           ON previous.branch_ref = current.branch_ref AND previous.id = current.id
         WHERE current.branch_ref = ?1
           AND current.from_generation <= ?2 AND (current.to_generation IS NULL OR current.to_generation > ?2)
           AND previous.from_generation <= ?3 AND (previous.to_generation IS NULL OR previous.to_generation > ?3)
           AND current.state IN ('stale','quarantined') AND previous.state != current.state",
    )?;
    let rows = statement.query_map(
        params![generation.branch_ref, generation.seq, previous],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    )?;
    let mut transitions = Vec::new();
    for row in rows {
        let (star, constellation, previous, state) = row?;
        let parse = |value| {
            serde_json::from_value::<StarState>(serde_json::Value::String(value))
                .map_err(|_| index_unavailable())
        };
        transitions.push(StarStateTransition {
            star_id: StarId(star),
            constellation_id: ConstellationId(constellation),
            previous_state: parse(previous)?,
            state: parse(state)?,
        });
    }
    let cause = serde_json::from_str(&cause).map_err(|_| index_unavailable())?;
    Ok(GenerationEvents::Envelopes(
        build_generation_event_envelopes(
            &generation.project_id,
            &generation.branch_ref,
            &generation.head_oid,
            generation.seq,
            cause,
            &transitions,
        ),
    ))
}
