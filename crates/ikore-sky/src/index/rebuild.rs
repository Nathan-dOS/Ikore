use std::fs;
use std::path::Path;

use rusqlite::{Connection, TransactionBehavior, params};

use crate::coordinates::default_coordinates_config;
use crate::events::{SkyEventCause, SkyEventCauseKind};
use crate::observatory::{
    ConstellationId, ObservatorySnapshot, StarMetadataRecord,
    load_observatory_snapshot_with_markdown,
};

use super::database::{
    GenerationSource, connect, index_unavailable, observatory_error, project_id,
    publish_generation_record,
};
use super::events::{active_branch_seq, record_generation_cause};
use super::metrics::{measure_checkout, write_public_symbols};
use super::projection::{
    ProjectionContext, metadata_by_id, prepare_constellation, write_constellation, write_metrics,
    write_tombstone,
};
use super::{GenerationIdentity, IndexError, SkyIndexHandle, pinned_embedding_model};

pub fn rebuild_index(
    handle: &mut SkyIndexHandle,
    checkout_root: &Path,
    branch_ref: &str,
    head_oid: &str,
) -> Result<GenerationIdentity, IndexError> {
    rebuild_index_with_cause(
        handle,
        checkout_root,
        branch_ref,
        head_oid,
        &SkyEventCause {
            kind: SkyEventCauseKind::Reindex,
            paths: Vec::new(),
        },
    )
}

/// Publishes a rebuilt generation with its immediate same-branch predecessor and event cause.
pub fn rebuild_index_with_cause(
    handle: &mut SkyIndexHandle,
    checkout_root: &Path,
    branch_ref: &str,
    head_oid: &str,
    cause: &SkyEventCause,
) -> Result<GenerationIdentity, IndexError> {
    let root = fs::canonicalize(checkout_root).map_err(|_| index_unavailable())?;
    let source_root = root.to_str().ok_or_else(index_unavailable)?;
    let (snapshot, markdown) =
        load_observatory_snapshot_with_markdown(&root).map_err(observatory_error)?;
    let ObservatorySnapshot {
        manifest,
        constellations,
        metadata,
    } = snapshot;
    let project = project_id(handle)?;
    let coordinates = default_coordinates_config();
    let pin = pinned_embedding_model();
    let context = ProjectionContext {
        root: &root,
        project_id: project,
        pin: &pin,
        coordinates: &coordinates,
        metadata: metadata_by_id(&metadata),
    };
    let projections = constellations
        .into_iter()
        .zip(&markdown)
        .map(|(constellation, (_, body))| prepare_constellation(&context, constellation, body))
        .collect::<Result<Vec<_>, _>>()?;
    let checkout = if manifest.is_some() {
        measure_checkout(&root, &coordinates)?
    } else {
        Default::default()
    };

    let mut connection = connect(handle, true)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = active_branch_seq(&transaction, project, branch_ref)?;
    let generation = publish_generation_record(
        &transaction,
        &GenerationSource {
            project_id: project,
            branch_ref,
            head_oid,
            format_version: manifest.map_or(0, |manifest| manifest.format_version),
            source_root: Some(source_root),
            pin: &pin,
        },
    )?;
    record_generation_cause(&transaction, &generation, previous, cause)?;
    close_projection_ranges(&transaction, &generation, None)?;
    for projection in &projections {
        write_constellation(&transaction, &generation, projection)?;
    }
    for record in &metadata {
        if let StarMetadataRecord::Tombstone {
            star_id,
            constellation_id,
        } = record
        {
            write_tombstone(&transaction, &generation, star_id, constellation_id)?;
        }
    }
    write_public_symbols(&transaction, &generation, &checkout.symbols)?;
    write_metrics(&transaction, &generation, &checkout)?;
    transaction.commit()?;
    handle.active_generation = Some(generation.clone());
    Ok(generation)
}

pub(super) fn close_projection_ranges(
    connection: &Connection,
    generation: &GenerationIdentity,
    constellation: Option<&ConstellationId>,
) -> Result<(), IndexError> {
    let parameters = params![
        generation.branch_ref,
        generation.seq,
        constellation.map(|id| &id.0)
    ];
    connection.execute(
        "UPDATE star_coordinates SET to_generation = ?2
         WHERE to_generation IS NULL AND star_row_id IN (
             SELECT row_id FROM stars WHERE branch_ref = ?1 AND to_generation IS NULL
               AND (?3 IS NULL OR constellation_id = ?3)
         )",
        parameters,
    )?;
    connection.execute(
        "UPDATE stars SET to_generation = ?2 WHERE branch_ref = ?1 AND to_generation IS NULL
           AND (?3 IS NULL OR constellation_id = ?3)",
        parameters,
    )?;
    connection.execute(
        "UPDATE constellations SET to_generation = ?2
         WHERE branch_ref = ?1 AND to_generation IS NULL AND (?3 IS NULL OR id = ?3)",
        parameters,
    )?;
    connection.execute(
        "UPDATE lines SET to_generation = ?2
         WHERE branch_ref = ?1 AND to_generation IS NULL AND (?3 IS NULL OR source_constellation = ?3)",
        parameters,
    )?;
    Ok(())
}
