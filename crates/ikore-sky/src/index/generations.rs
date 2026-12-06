use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::coordinates::default_coordinates_config;
use crate::events::{SkyEventCause, SkyEventCauseKind};
use crate::observatory::{
    ConstellationId, StarMetadataRecord, checkout_guard, default_observatory_config,
    ensure_no_symlinks_under_observatory, load_star_metadata_records,
    parse_constellation_against_index_paths, read_valid_manifest_only,
    recover_pending_publications, validate_constellation_relative_path,
};

use super::database::{
    GenerationSource, connect, index_unavailable, observatory_error, project_id,
    publish_generation_record, require_generation,
};
use super::events::record_generation_cause;
use super::metrics::{measure_checkout, write_public_symbols};
use super::projection::{
    ProjectionContext, metadata_by_id, prepare_constellation, write_constellation, write_metrics,
    write_tombstone,
};
use super::rebuild::close_projection_ranges;
use super::{GenerationIdentity, IndexError, SkyIndexHandle, pinned_embedding_model};

/// Describes the exact file to read, or an explicit removal, in an incremental publication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstellationDelta {
    Upsert {
        id: ConstellationId,
        relative_path: String,
    },
    Remove {
        id: ConstellationId,
    },
}

impl ConstellationDelta {
    fn id(&self) -> &ConstellationId {
        match self {
            Self::Upsert { id, .. } | Self::Remove { id } => id,
        }
    }
}

pub fn publish_generation_delta(
    handle: &mut SkyIndexHandle,
    previous: &GenerationIdentity,
    new_head_oid: &str,
    changed_constellations: &[ConstellationId],
) -> Result<GenerationIdentity, IndexError> {
    let connection = connect(handle, false)?;
    require_generation(&connection, project_id(handle)?, previous)?;
    let source_root: Option<String> = connection.query_row(
        "SELECT source_root FROM sky_generations WHERE generation_seq = ?1",
        [previous.seq],
        |row| row.get(0),
    )?;
    let source_root = source_root
        .map(PathBuf::from)
        .ok_or_else(index_unavailable)?;
    publish_generation_delta_from_root(
        handle,
        &source_root,
        previous,
        new_head_oid,
        changed_constellations,
    )
}

pub fn publish_generation_delta_from_root(
    handle: &mut SkyIndexHandle,
    source_root: &Path,
    previous: &GenerationIdentity,
    new_head_oid: &str,
    changed_constellations: &[ConstellationId],
) -> Result<GenerationIdentity, IndexError> {
    let connection = connect(handle, false)?;
    require_active_generation(&connection, project_id(handle)?, previous)?;
    let paths = indexed_paths(&connection, previous)?;
    let mut changes = Vec::new();
    let mut seen = HashSet::new();
    let observatory = source_root.join("observatory");
    for id in changed_constellations {
        if !seen.insert(id) {
            continue;
        }
        let path = paths.get(id).ok_or_else(index_unavailable)?;
        validate_constellation_relative_path(path).map_err(observatory_error)?;
        ensure_no_symlinks_under_observatory(&observatory, path).map_err(observatory_error)?;
        let change = match fs::symlink_metadata(observatory.join(path)) {
            Ok(metadata) if metadata.is_file() => ConstellationDelta::Upsert {
                id: id.clone(),
                relative_path: path.clone(),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ConstellationDelta::Remove { id: id.clone() }
            }
            _ => return Err(index_unavailable()),
        };
        changes.push(change);
    }
    publish_generation_delta_with_paths(handle, source_root, previous, new_head_oid, &changes)
}

/// Publishes additions, moves, edits, and removals using paths supplied by the caller.
pub fn publish_generation_delta_with_paths(
    handle: &mut SkyIndexHandle,
    source_root: &Path,
    previous: &GenerationIdentity,
    new_head_oid: &str,
    changes: &[ConstellationDelta],
) -> Result<GenerationIdentity, IndexError> {
    publish_generation_delta_with_paths_and_cause(
        handle,
        source_root,
        previous,
        new_head_oid,
        changes,
        &SkyEventCause {
            kind: SkyEventCauseKind::Reindex,
            paths: Vec::new(),
        },
    )
}

/// Publishes additions, moves, edits, and removals with an explicit event cause (`E10`, `4-Q82`).
pub fn publish_generation_delta_with_paths_and_cause(
    handle: &mut SkyIndexHandle,
    source_root: &Path,
    previous: &GenerationIdentity,
    new_head_oid: &str,
    changes: &[ConstellationDelta],
    cause: &SkyEventCause,
) -> Result<GenerationIdentity, IndexError> {
    let root = fs::canonicalize(source_root).map_err(|_| index_unavailable())?;
    if !root.is_dir() {
        return Err(index_unavailable());
    }
    let source_root = root.to_str().ok_or_else(index_unavailable)?;
    let project = project_id(handle)?;
    let mut connection = connect(handle, true)?;
    require_active_generation(&connection, project, previous)?;
    let mut paths = indexed_paths(&connection, previous)?;
    let changed: HashSet<_> = changes.iter().map(ConstellationDelta::id).collect();
    if changed.len() != changes.len() {
        return Err(index_unavailable());
    }
    for change in changes {
        match change {
            ConstellationDelta::Upsert { id, relative_path } => {
                validate_constellation_relative_path(relative_path).map_err(observatory_error)?;
                paths.insert(id.clone(), relative_path.clone());
            }
            ConstellationDelta::Remove { id } => {
                paths.remove(id).ok_or_else(index_unavailable)?;
            }
        }
    }
    let by_path: HashMap<_, _> = paths
        .iter()
        .map(|(id, path)| (path.clone(), id.clone()))
        .collect();
    if by_path.len() != paths.len() {
        return Err(index_unavailable());
    }

    let observatory = root.join("observatory");
    let lock = checkout_guard(&root);
    let (manifest, metadata, files) = {
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let manifest = read_valid_manifest_only(&root).map_err(observatory_error)?;
        recover_pending_publications(&observatory, None).map_err(observatory_error)?;
        let metadata = load_star_metadata_records(&observatory).map_err(observatory_error)?;
        let mut files = Vec::new();
        for change in changes {
            if let ConstellationDelta::Upsert { id, relative_path } = change {
                ensure_no_symlinks_under_observatory(&observatory, relative_path)
                    .map_err(observatory_error)?;
                let markdown = fs::read_to_string(observatory.join(relative_path))
                    .map_err(|_| index_unavailable())?;
                files.push((id, relative_path, markdown));
            }
        }
        (manifest, metadata, files)
    };
    let config = default_observatory_config();
    let coordinates = default_coordinates_config();
    let pin = pinned_embedding_model();
    let context = ProjectionContext {
        root: &root,
        project_id: project,
        pin: &pin,
        coordinates: &coordinates,
        metadata: metadata_by_id(&metadata),
    };
    let projections = files
        .iter()
        .map(|(id, path, markdown)| {
            let constellation =
                parse_constellation_against_index_paths(&root, path, markdown, &by_path, &config)
                    .map_err(|errors| {
                    errors
                        .into_iter()
                        .next()
                        .map_or_else(index_unavailable, observatory_error)
                })?;
            if &constellation.id != *id {
                return Err(index_unavailable());
            }
            prepare_constellation(&context, constellation, markdown)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let checkout = measure_checkout(&root, &coordinates)?;

    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    require_active_generation(&transaction, project, previous)?;
    let generation = publish_generation_record(
        &transaction,
        &GenerationSource {
            project_id: project,
            branch_ref: &previous.branch_ref,
            head_oid: new_head_oid,
            format_version: manifest.format_version,
            source_root: Some(source_root),
            pin: &pin,
        },
    )?;
    record_generation_cause(&transaction, &generation, Some(previous.seq), cause)?;
    for id in &changed {
        close_projection_ranges(&transaction, &generation, Some(id))?;
    }
    for projection in &projections {
        write_constellation(&transaction, &generation, projection)?;
    }
    for record in &metadata {
        if let StarMetadataRecord::Tombstone {
            star_id,
            constellation_id,
        } = record
            && changed.contains(constellation_id)
        {
            // The canonical metadata retires the ID even if its note was removed.
            write_tombstone(&transaction, &generation, star_id, constellation_id)?;
        }
    }
    write_public_symbols(&transaction, &generation, &checkout.symbols)?;
    write_metrics(&transaction, &generation, &checkout)?;
    transaction.commit()?;
    handle.active_generation = Some(generation.clone());
    Ok(generation)
}

fn indexed_paths(
    connection: &Connection,
    generation: &GenerationIdentity,
) -> Result<HashMap<ConstellationId, String>, IndexError> {
    let mut statement = connection.prepare(
        "SELECT id, path FROM constellations WHERE branch_ref = ?1 AND from_generation <= ?2
         AND (to_generation IS NULL OR to_generation > ?2)",
    )?;
    let rows = statement.query_map(params![generation.branch_ref, generation.seq], |row| {
        Ok((ConstellationId(row.get(0)?), row.get(1)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn require_active_generation(
    connection: &Connection,
    project: &str,
    generation: &GenerationIdentity,
) -> Result<(), IndexError> {
    require_generation(connection, project, generation)?;
    let active: bool = connection.query_row(
        "SELECT state = 'active' FROM sky_generations WHERE generation_seq = ?1",
        [generation.seq],
        |row| row.get(0),
    )?;
    if active {
        Ok(())
    } else {
        Err(index_unavailable())
    }
}

pub fn relabel_generation_same_tree(
    handle: &mut SkyIndexHandle,
    previous: &GenerationIdentity,
    new_head_oid: &str,
) -> Result<(GenerationIdentity, bool), IndexError> {
    let project = project_id(handle)?;
    let mut connection = connect(handle, true)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    require_active_generation(&transaction, project, previous)?;
    transaction.execute(
        "UPDATE sky_generations SET state = 'stale' WHERE generation_seq = ?1",
        [previous.seq],
    )?;
    let generation = transaction.query_row(
        "INSERT INTO sky_generations(project_id, branch_ref, head_oid, format_version,
                                     model, model_digest, sanitization_policy_version, source_root, state)
         SELECT project_id, branch_ref, ?1, format_version, model, model_digest,
                sanitization_policy_version, source_root, 'active'
         FROM sky_generations WHERE generation_seq = ?2
         RETURNING project_id, branch_ref, head_oid, format_version, generation_seq",
        params![new_head_oid, previous.seq],
        super::database::read_generation,
    )?;
    transaction.execute(
        "INSERT INTO sky_metrics(generation_seq, constellations, searchable_stars, unique_lines,
                                 files_by_language, lines_by_language, public_symbols, mean_degree,
                                 median_degree, p95_degree, max_degree)
         SELECT ?1, constellations, searchable_stars, unique_lines, files_by_language,
                lines_by_language, public_symbols, mean_degree, median_degree, p95_degree, max_degree
         FROM sky_metrics WHERE generation_seq = ?2",
        params![generation.seq, previous.seq],
    )?;
    transaction.commit()?;
    handle.active_generation = Some(generation.clone());
    Ok((generation, false))
}

pub fn prune_retired_generations(
    handle: &mut SkyIndexHandle,
    branch_ref: &str,
    keep_per_branch: usize,
    pinned_generations: &[u64],
) -> Result<Vec<u64>, IndexError> {
    let project = project_id(handle)?;
    let mut connection = connect(handle, true)?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let generations: Vec<u64> = {
        let mut statement = transaction.prepare(
            "SELECT generation_seq FROM sky_generations WHERE project_id = ?1 AND branch_ref = ?2
             ORDER BY generation_seq DESC",
        )?;
        statement
            .query_map(params![project, branch_ref], |row| row.get(0))?
            .collect::<Result<_, _>>()?
    };
    let pinned: HashSet<_> = pinned_generations.iter().copied().collect();
    let mut retained = Vec::new();
    {
        let mut remove =
            transaction.prepare("DELETE FROM sky_generations WHERE generation_seq = ?1")?;
        for (position, seq) in generations.into_iter().enumerate() {
            if position < keep_per_branch || pinned.contains(&seq) {
                retained.push(seq);
            } else {
                remove.execute([seq])?;
            }
        }
    }
    for table in ["constellations", "lines", "stars", "sky_public_symbols"] {
        transaction.execute(
            &format!(
                "DELETE FROM {table} AS projection WHERE branch_ref = ?1 AND NOT EXISTS (
                    SELECT 1 FROM sky_generations AS live
                    WHERE live.project_id = ?2 AND live.branch_ref = projection.branch_ref
                      AND projection.from_generation <= live.generation_seq
                      AND (projection.to_generation IS NULL OR projection.to_generation > live.generation_seq)
                 )"
            ),
            params![branch_ref, project],
        )?;
    }
    transaction.execute(
        "DELETE FROM stars_fts WHERE NOT EXISTS (SELECT 1 FROM stars WHERE stars.row_id = stars_fts.rowid)",
        [],
    )?;
    transaction.execute(
        "DELETE FROM star_embeddings WHERE NOT EXISTS (SELECT 1 FROM stars WHERE stars.id = star_embeddings.id)",
        [],
    )?;
    transaction.execute(
        "DELETE FROM constellation_embeddings WHERE NOT EXISTS (
             SELECT 1 FROM constellations WHERE constellations.id = constellation_embeddings.id
         )",
        [],
    )?;
    let active = transaction
        .query_row(
            "SELECT project_id, branch_ref, head_oid, format_version, generation_seq
         FROM sky_generations WHERE project_id = ?1 AND state = 'active'
         ORDER BY generation_seq DESC LIMIT 1",
            [project],
            super::database::read_generation,
        )
        .optional()?;
    transaction.commit()?;
    handle.active_generation = active;
    retained.reverse();
    Ok(retained)
}
