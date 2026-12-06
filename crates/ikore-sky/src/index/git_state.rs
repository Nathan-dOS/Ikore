//! Index queries and projection helpers for Git branch switches, arrivals, and conflicts (`4-Q75`, `4-Q79`, `4-Q82`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::coordinates::{
    CoordinateSpec, StarState, default_coordinates_config, validate_coordinate_source_safety,
};
use crate::events::SkyEventCause;
use crate::observatory::{
    Constellation, ConstellationId, KnownConstellationIndex, Star, StarId, StarMetadataRecord,
    checkout_guard, collect_constellation_markdown_paths, default_observatory_config,
    ensure_no_symlinks_under_observatory, is_symlink_or_reparse_point, load_star_metadata_records,
    parse_manifest_version_strict, parse_star_metadata_file, recover_pending_publications,
    scan_constellation_for_human_edit_with_index,
};

use super::database::{
    GenerationSource, connect, index_unavailable, observatory_error, project_id,
    publish_generation_record, read_generation, require_generation,
};
use super::events::{active_branch_seq, record_generation_cause};
use super::metrics::{measure_checkout, write_public_symbols};
use super::projection::{
    ProjectionContext, metadata_by_id, prepare_constellation, write_constellation, write_metrics,
    write_quarantined_star, write_tombstone,
};
use super::rebuild::close_projection_ranges;
use super::{
    GenerationIdentity, IndexError, IndexErrorCode, SkyIndexHandle, pinned_embedding_model,
};

/// Action identifiers offered on a quarantined Git-arrival Star (`BS-R09`, `4-Q79`; UI is `4h`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitArrivalAction {
    Open,
    FixWithCompanion,
    KeepQuarantined,
}

/// Persisted report row stored in `sky_git_import_reports`, linked to a generation (`4-Q79`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedGitImportReport {
    pub generation_seq: u64,
    pub commit_oid: Option<String>,
    pub git_author: String,
    pub declared_publication_ids: Vec<String>,
    pub accepted_stars: Vec<StarId>,
    pub quarantined_stars: Vec<StarId>,
    pub actions: Vec<GitArrivalAction>,
    pub notice_message: Option<String>,
}

/// Outcome of a quarantine-isolating index rebuild (`BS-R09`, `BS-R10`, `4-Q75`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolatedRebuildOutcome {
    pub generation: GenerationIdentity,
    pub accepted_stars: Vec<StarId>,
    pub quarantined_stars: Vec<StarId>,
    pub isolated_constellations: Vec<String>,
    pub star_constellation_paths: HashMap<StarId, String>,
}

/// Returns the active generation for `branch_ref`, if one has been published.
pub fn active_generation_for_branch(
    handle: &SkyIndexHandle,
    branch_ref: &str,
) -> Result<Option<GenerationIdentity>, IndexError> {
    let connection = connect(handle, false)?;
    Ok(connection
        .query_row(
            "SELECT project_id, branch_ref, head_oid, format_version, generation_seq
             FROM sky_generations
             WHERE project_id = ?1 AND branch_ref = ?2 AND state = 'active'
             LIMIT 1",
            params![project_id(handle)?, branch_ref],
            read_generation,
        )
        .optional()?)
}

/// Returns the oldest retained generation timestamp across `project_id` (used for `4-Q80` cleanup).
pub fn oldest_retained_generation_created_at(
    handle: &SkyIndexHandle,
) -> Result<Option<String>, IndexError> {
    let connection = connect(handle, false)?;
    Ok(connection
        .query_row(
            "SELECT MIN(created_at) FROM sky_generations WHERE project_id = ?1",
            [project_id(handle)?],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Reads the persisted [`StarState`] of `star_id` in the active generation of `branch_ref` (`4-Q75`).
pub fn read_star_state_in_branch(
    handle: &SkyIndexHandle,
    branch_ref: &str,
    star_id: &StarId,
) -> Result<Option<StarState>, IndexError> {
    let Some(generation) = active_generation_for_branch(handle, branch_ref)? else {
        return Ok(None);
    };
    let connection = connect(handle, false)?;
    let raw: Option<String> = connection
        .query_row(
            "SELECT state FROM stars
             WHERE branch_ref = ?1 AND id = ?2
               AND from_generation <= ?3
               AND (to_generation IS NULL OR to_generation > ?3)
             LIMIT 1",
            params![generation.branch_ref, star_id.0, generation.seq],
            |row| row.get(0),
        )
        .optional()?;
    raw.map(|value| {
        serde_json::from_value::<StarState>(serde_json::Value::String(value))
            .map_err(|_| index_unavailable())
    })
    .transpose()
}

/// Returns `(constellation_id, observatory_relative_path)` for every live Constellation in `generation`.
pub fn live_constellation_paths(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
) -> Result<Vec<(ConstellationId, String)>, IndexError> {
    let connection = connect(handle, false)?;
    require_generation(&connection, project_id(handle)?, generation)?;
    let mut statement = connection.prepare(
        "SELECT id, path FROM constellations
         WHERE branch_ref = ?1 AND from_generation <= ?2
           AND (to_generation IS NULL OR to_generation > ?2)
         ORDER BY path",
    )?;
    let rows = statement.query_map(params![generation.branch_ref, generation.seq], |row| {
        Ok((ConstellationId(row.get(0)?), row.get(1)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Returns sorted distinct code paths referenced by concrete Coordinates of live Stars in `generation`.
pub fn anchored_code_paths_in_generation(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
) -> Result<Vec<String>, IndexError> {
    let connection = connect(handle, false)?;
    require_generation(&connection, project_id(handle)?, generation)?;
    let mut statement = connection.prepare(
        "SELECT DISTINCT sc.path
         FROM star_coordinates sc
         JOIN stars s ON s.row_id = sc.star_row_id
         WHERE s.branch_ref = ?1
           AND s.from_generation <= ?2
           AND (s.to_generation IS NULL OR s.to_generation > ?2)
           AND s.state IN ('verified','unverified','pending','stale')
           AND sc.path IS NOT NULL
         ORDER BY sc.path",
    )?;
    let rows = statement.query_map(params![generation.branch_ref, generation.seq], |row| {
        row.get::<_, String>(0)
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Returns distinct `(star_id, constellation_id, state)` tuples for live Stars in `generation`
/// affected by any repository-relative path in `changed_repo_paths` (note path, `.sky/stars/` path,
/// or concrete Coordinate code path) (`BS-R02`, `BS-R05`).
pub fn affected_stars_in_generation(
    handle: &SkyIndexHandle,
    generation: &GenerationIdentity,
    changed_repo_paths: &[String],
) -> Result<Vec<(StarId, ConstellationId, StarState)>, IndexError> {
    if changed_repo_paths.is_empty() {
        return Ok(Vec::new());
    }
    let changed: HashSet<String> = changed_repo_paths
        .iter()
        .map(|p| p.replace('\\', "/").trim_start_matches("./").to_owned())
        .collect();
    let changed_obs_rel: HashSet<String> = changed
        .iter()
        .filter_map(|p| p.strip_prefix("observatory/").map(str::to_owned))
        .collect();
    let changed_meta_ids: HashSet<String> = changed
        .iter()
        .filter_map(|p| {
            p.strip_prefix("observatory/.sky/stars/")
                .and_then(|rest| rest.strip_suffix(".md"))
                .map(str::to_owned)
        })
        .collect();

    let connection = connect(handle, false)?;
    require_generation(&connection, project_id(handle)?, generation)?;
    let mut statement = connection.prepare(
        "SELECT s.row_id, s.id, s.constellation_id, s.state, c.path
         FROM stars s
         LEFT JOIN constellations c
           ON c.branch_ref = s.branch_ref
          AND c.id = s.constellation_id
          AND c.from_generation <= ?2
          AND (c.to_generation IS NULL OR c.to_generation > ?2)
         WHERE s.branch_ref = ?1
           AND s.from_generation <= ?2
           AND (s.to_generation IS NULL OR s.to_generation > ?2)
           AND s.state != 'tombstone'
         ORDER BY s.id",
    )?;
    let mut coord_stmt = connection
        .prepare("SELECT path FROM star_coordinates WHERE star_row_id = ?1 AND path IS NOT NULL")?;
    let rows = statement.query_map(params![generation.branch_ref, generation.seq], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<String>>(4)?,
        ))
    })?;
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let (row_id, id, con_id, state_str, note_rel) = row?;
        let state = serde_json::from_value::<StarState>(serde_json::Value::String(state_str))
            .map_err(|_| index_unavailable())?;
        let note_hit = note_rel
            .as_deref()
            .is_some_and(|rel| changed_obs_rel.contains(rel));
        let meta_hit = changed_meta_ids.contains(&id);
        let coord_hit = if note_hit || meta_hit {
            true
        } else {
            let paths = coord_stmt.query_map([row_id], |r| r.get::<_, String>(0))?;
            let mut hit = false;
            for path in paths {
                let p = path?;
                if changed.contains(&p) {
                    hit = true;
                    break;
                }
            }
            hit
        };
        if (note_hit || meta_hit || coord_hit) && seen.insert(id.clone()) {
            out.push((StarId(id), ConstellationId(con_id), state));
        }
    }
    Ok(out)
}

/// Clones the active projection of `source` onto `target_branch` at `target_head_oid` when both
/// branches point to the exact same Git tree OID (`4-Q82`, `BS-R06`).
///
/// Avoids reparsing Markdown or running Tree-sitter again while preserving per-branch `branch_ref`
/// isolation in `constellations`, `stars`, `star_coordinates`, `lines`, and `sky_public_symbols`.
pub fn clone_generation_to_branch_same_tree(
    handle: &mut SkyIndexHandle,
    source: &GenerationIdentity,
    target_branch: &str,
    target_head_oid: &str,
    cause: &SkyEventCause,
) -> Result<GenerationIdentity, IndexError> {
    if source.branch_ref == target_branch {
        return super::relabel_generation_same_tree(handle, source, target_head_oid)
            .map(|(generation, _)| generation);
    }
    let project = project_id(handle)?;
    let mut connection = connect(handle, true)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    require_generation(&tx, project, source)?;
    let source_root: Option<String> = tx.query_row(
        "SELECT source_root FROM sky_generations WHERE generation_seq = ?1",
        [source.seq],
        |row| row.get(0),
    )?;
    let previous_target = active_branch_seq(&tx, project, target_branch)?;
    let pin = pinned_embedding_model();
    let generation = publish_generation_record(
        &tx,
        &GenerationSource {
            project_id: project,
            branch_ref: target_branch,
            head_oid: target_head_oid,
            format_version: source.format_version,
            source_root: source_root.as_deref(),
            pin: &pin,
        },
    )?;
    record_generation_cause(&tx, &generation, previous_target, cause)?;
    close_projection_ranges(&tx, &generation, None)?;

    tx.execute(
        "INSERT INTO constellations(id, path, type, title, hash, region, section_bases_json,
                                    embedding_text, cache_key_sha256, branch_ref, from_generation)
         SELECT id, path, type, title, hash, region, section_bases_json,
                embedding_text, cache_key_sha256, ?1, ?2
         FROM constellations
         WHERE branch_ref = ?3 AND from_generation <= ?4
           AND (to_generation IS NULL OR to_generation > ?4)",
        params![target_branch, generation.seq, source.branch_ref, source.seq],
    )?;

    struct ClonedStarRow {
        old_row_id: i64,
        id: String,
        con_id: String,
        heading: Option<String>,
        kind: Option<String>,
        text: Option<String>,
        text_hash: Option<String>,
        base: Option<String>,
        state: String,
        author: Option<String>,
        origin_pulse: Option<String>,
        last_pulse: Option<String>,
        embedding_text: Option<String>,
        cache_key: Option<String>,
    }

    let star_rows: Vec<ClonedStarRow> = {
        let mut stmt = tx.prepare(
            "SELECT row_id, id, constellation_id, heading, kind, text, text_hash, base, state,
                    author, origin_pulse, last_pulse, embedding_text, cache_key_sha256
             FROM stars
             WHERE branch_ref = ?1 AND from_generation <= ?2
               AND (to_generation IS NULL OR to_generation > ?2)
             ORDER BY row_id",
        )?;
        stmt.query_map(params![source.branch_ref, source.seq], |r| {
            Ok(ClonedStarRow {
                old_row_id: r.get(0)?,
                id: r.get(1)?,
                con_id: r.get(2)?,
                heading: r.get(3)?,
                kind: r.get(4)?,
                text: r.get(5)?,
                text_hash: r.get(6)?,
                base: r.get(7)?,
                state: r.get(8)?,
                author: r.get(9)?,
                origin_pulse: r.get(10)?,
                last_pulse: r.get(11)?,
                embedding_text: r.get(12)?,
                cache_key: r.get(13)?,
            })
        })?
        .collect::<Result<_, _>>()?
    };
    let titles: HashMap<String, String> = {
        let mut stmt = tx.prepare(
            "SELECT id, title FROM constellations
             WHERE branch_ref = ?1 AND from_generation = ?2",
        )?;
        stmt.query_map(params![target_branch, generation.seq], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<Result<_, _>>()?
    };

    for row in star_rows {
        let ClonedStarRow {
            old_row_id,
            id,
            con_id,
            heading,
            kind,
            text,
            text_hash,
            base,
            state,
            author,
            origin_pulse,
            last_pulse,
            embedding_text,
            cache_key,
        } = row;
        let new_row_id: i64 = tx.query_row(
            "INSERT INTO stars(id, constellation_id, heading, kind, text, text_hash, base, state,
                               author, origin_pulse, last_pulse, embedding_text, cache_key_sha256,
                               branch_ref, from_generation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             RETURNING row_id",
            params![
                id,
                con_id,
                heading,
                kind,
                text,
                text_hash,
                base,
                state,
                author,
                origin_pulse,
                last_pulse,
                embedding_text,
                cache_key,
                target_branch,
                generation.seq
            ],
            |row| row.get(0),
        )?;
        if matches!(
            state.as_str(),
            "verified" | "unverified" | "pending" | "stale"
        ) && let (Some(h), Some(t)) = (heading.as_deref(), text.as_deref())
        {
            let title = titles.get(&con_id).map(String::as_str).unwrap_or_default();
            tx.execute(
                "INSERT INTO stars_fts(rowid, title, heading, text) VALUES (?1, ?2, ?3, ?4)",
                params![new_row_id, title, h, t],
            )?;
        }
        tx.execute(
            "INSERT INTO star_coordinates(star_row_id, star_id, role, ordinal, path, symbol,
                                          resolved_symbol, pending_symbol_update, fp, state,
                                          line, verified_at_commit, from_generation)
             SELECT ?1, star_id, role, ordinal, path, symbol,
                    resolved_symbol, pending_symbol_update, fp, state,
                    line, verified_at_commit, ?2
             FROM star_coordinates
             WHERE star_row_id = ?3",
            params![new_row_id, generation.seq, old_row_id],
        )?;
    }

    tx.execute(
        "INSERT INTO lines(source_constellation, source_star, target_constellation, type,
                           branch_ref, from_generation)
         SELECT source_constellation, source_star, target_constellation, type, ?1, ?2
         FROM lines
         WHERE branch_ref = ?3 AND from_generation <= ?4
           AND (to_generation IS NULL OR to_generation > ?4)",
        params![target_branch, generation.seq, source.branch_ref, source.seq],
    )?;
    tx.execute(
        "INSERT INTO sky_public_symbols(path, locator, start_line, end_line, region,
                                        branch_ref, from_generation)
         SELECT path, locator, start_line, end_line, region, ?1, ?2
         FROM sky_public_symbols
         WHERE branch_ref = ?3 AND from_generation <= ?4
           AND (to_generation IS NULL OR to_generation > ?4)",
        params![target_branch, generation.seq, source.branch_ref, source.seq],
    )?;
    tx.execute(
        "INSERT INTO sky_metrics(generation_seq, constellations, searchable_stars, unique_lines,
                                 files_by_language, lines_by_language, public_symbols, mean_degree,
                                 median_degree, p95_degree, max_degree)
         SELECT ?1, constellations, searchable_stars, unique_lines, files_by_language,
                lines_by_language, public_symbols, mean_degree, median_degree, p95_degree, max_degree
         FROM sky_metrics WHERE generation_seq = ?2",
        params![generation.seq, source.seq],
    )?;
    tx.commit()?;
    handle.active_generation = Some(generation.clone());
    Ok(generation)
}

/// Checks whether `text` contains literal Git conflict markers at line starts (`BS-R08`, `BS-R10`).
pub fn contains_git_conflict_markers(text: &str) -> bool {
    let mut saw_start = false;
    let mut saw_mid = false;
    for raw_line in text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if line.starts_with("<<<<<<<") {
            saw_start = true;
        } else if line.starts_with("=======") && saw_start {
            saw_mid = true;
        } else if line.starts_with(">>>>>>>") && saw_start && saw_mid {
            return true;
        }
    }
    saw_start && saw_mid
}

/// Rebuilds the branch's index generation strictly enforcing `OF-R01`–`OF-R17` and `CO-R01`–`CO-R15`
/// per Star while isolating invalid Stars as `quarantined` and conflicted notes out of search
/// (`BS-R08`, `BS-R09`, `BS-R10`, `BS-R11`, `BS-R15`, `4-Q75`).
///
/// Fails closed on unsupported manifest format (`BS-R12`). Tombstones always prevail (`OF-R11`).
#[allow(clippy::too_many_arguments)]
pub fn rebuild_index_isolating_invalid_stars(
    handle: &mut SkyIndexHandle,
    checkout_root: &Path,
    branch_ref: &str,
    head_oid: &str,
    cause: &SkyEventCause,
    unmerged_repo_paths: &[String],
    note_byte_overrides: &HashMap<String, Vec<u8>>,
    forced_quarantined: &[(StarId, ConstellationId)],
) -> Result<IsolatedRebuildOutcome, IndexError> {
    let root = fs::canonicalize(checkout_root).map_err(|_| index_unavailable())?;
    let source_root = root.to_str().ok_or_else(index_unavailable)?;
    let observatory_dir = root.join("observatory");
    let unmerged_set: HashSet<String> = unmerged_repo_paths
        .iter()
        .map(|p| p.replace('\\', "/").trim_start_matches("./").to_owned())
        .collect();
    let forced_q_set: HashSet<StarId> = forced_quarantined.iter().map(|(s, _)| s.clone()).collect();

    let (format_version, metadata, raw_notes, conflicted_meta_ids) = {
        let lock = checkout_guard(&root);
        let _guard = lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match fs::symlink_metadata(&observatory_dir) {
            Ok(meta) if !is_symlink_or_reparse_point(&meta) && meta.is_dir() => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            _ => {
                return Err(IndexError {
                    code: IndexErrorCode::UnsupportedObservatoryFormat,
                    message: "This Observatory format is not supported.".to_owned(),
                });
            }
        }
        if !observatory_dir.exists() {
            (0_u32, Vec::new(), Vec::new(), HashSet::new())
        } else {
            let manifest_path = observatory_dir.join("sky.toml");
            let version = match fs::symlink_metadata(&manifest_path) {
                Ok(meta) if !is_symlink_or_reparse_point(&meta) && meta.is_file() => {
                    let bytes = fs::read(&manifest_path).map_err(|_| index_unavailable())?;
                    let text = std::str::from_utf8(&bytes).map_err(|_| IndexError {
                        code: IndexErrorCode::UnsupportedObservatoryFormat,
                        message: "This Observatory format is not supported.".to_owned(),
                    })?;
                    let v = parse_manifest_version_strict(text).ok_or_else(|| IndexError {
                        code: IndexErrorCode::UnsupportedObservatoryFormat,
                        message: "This Observatory format is not supported.".to_owned(),
                    })?;
                    if v != 1 {
                        return Err(IndexError {
                            code: IndexErrorCode::UnsupportedObservatoryFormat,
                            message: "This Observatory format is not supported.".to_owned(),
                        });
                    }
                    v
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    if crate::observatory::dir_contains_any_file_or_link(&observatory_dir)
                        .map_err(observatory_error)?
                    {
                        return Err(IndexError {
                            code: IndexErrorCode::UnsupportedObservatoryFormat,
                            message: "This Observatory format is not supported.".to_owned(),
                        });
                    }
                    0
                }
                _ => {
                    return Err(IndexError {
                        code: IndexErrorCode::UnsupportedObservatoryFormat,
                        message: "This Observatory format is not supported.".to_owned(),
                    });
                }
            };
            if version > 0 {
                recover_pending_publications(&observatory_dir, None).map_err(observatory_error)?;
            }
            let (metadata, conflicted_meta_ids) =
                load_metadata_tolerant(&observatory_dir, &unmerged_set);
            let mut rel_paths = Vec::new();
            if version > 0 {
                collect_constellation_markdown_paths(&observatory_dir, "", &mut rel_paths)
                    .map_err(observatory_error)?;
                rel_paths.sort();
            }
            let mut notes = Vec::with_capacity(rel_paths.len());
            for rel in rel_paths {
                let repo_rel = format!("observatory/{rel}");
                if let Some(bytes) = note_byte_overrides.get(&repo_rel) {
                    notes.push((rel, bytes.clone()));
                } else {
                    ensure_no_symlinks_under_observatory(&observatory_dir, &rel)
                        .map_err(observatory_error)?;
                    let bytes =
                        fs::read(observatory_dir.join(&rel)).map_err(|_| index_unavailable())?;
                    notes.push((rel, bytes));
                }
            }
            (version, metadata, notes, conflicted_meta_ids)
        }
    };

    let retired_ids: HashSet<StarId> = metadata
        .iter()
        .filter_map(|rec| match rec {
            StarMetadataRecord::Tombstone { star_id, .. } => Some(star_id.clone()),
            StarMetadataRecord::Live { .. } => None,
        })
        .collect();
    let known_index = KnownConstellationIndex::from_loaded(raw_notes.iter().map(|(rel, bytes)| {
        let text = std::str::from_utf8(bytes).ok();
        (rel.as_str(), text)
    }));
    let obs_config = default_observatory_config();
    let coord_config = default_coordinates_config();
    let pin = pinned_embedding_model();
    let project = project_id(handle)?;
    let context = ProjectionContext {
        root: &root,
        project_id: project,
        pin: &pin,
        coordinates: &coord_config,
        metadata: metadata_by_id(&metadata),
    };

    let mut prepared_constellations = Vec::new();
    let mut quarantined_rows: Vec<(StarId, ConstellationId)> = Vec::new();
    let mut accepted_stars: Vec<StarId> = Vec::new();
    let mut quarantined_stars: Vec<StarId> = Vec::new();
    let mut isolated_constellations: Vec<String> = Vec::new();
    let mut star_constellation_paths: HashMap<StarId, String> = HashMap::new();
    let mut seen_con_ids = HashSet::new();
    let mut seen_star_ids: HashSet<StarId> = retired_ids.clone();

    for (rel, bytes) in &raw_notes {
        let repo_rel = format!("observatory/{rel}");
        if unmerged_set.contains(&repo_rel) {
            isolated_constellations.push(repo_rel);
            continue;
        }
        let Ok(markdown) = std::str::from_utf8(bytes) else {
            isolated_constellations.push(repo_rel);
            continue;
        };
        if contains_git_conflict_markers(markdown) {
            isolated_constellations.push(repo_rel);
            continue;
        }
        let Ok(scan) = scan_constellation_for_human_edit_with_index(
            &root,
            markdown,
            &known_index,
            &obs_config,
        ) else {
            isolated_constellations.push(repo_rel);
            continue;
        };
        if !seen_con_ids.insert(scan.frontmatter.id.clone()) {
            isolated_constellations.push(repo_rel);
            continue;
        }
        let mut valid_stars: Vec<Star> = Vec::new();
        for star_val in scan.stars {
            let Some(star_id) = star_val.star_id else {
                continue;
            };
            if retired_ids.contains(&star_id) {
                continue;
            }
            if !seen_star_ids.insert(star_id.clone()) {
                // Duplicate live Star ID across Constellations: keep first accepted occurrence.
                continue;
            }
            if conflicted_meta_ids.contains(&star_id) || forced_q_set.contains(&star_id) {
                star_constellation_paths.insert(star_id.clone(), repo_rel.clone());
                quarantined_rows.push((star_id.clone(), scan.frontmatter.id.clone()));
                quarantined_stars.push(star_id);
                continue;
            }
            let valid_star = if star_val.errors.is_empty() {
                star_val.parsed_star.filter(|star| {
                    star.primary_coordinate
                        .iter()
                        .chain(star.also.iter())
                        .all(|spec| match spec {
                            CoordinateSpec::Pending => true,
                            CoordinateSpec::Concrete { .. } => {
                                validate_coordinate_source_safety(&root, spec, &coord_config)
                                    .is_ok()
                            }
                        })
                })
            } else {
                None
            };
            if let Some(star) = valid_star {
                star_constellation_paths.insert(star.id.clone(), repo_rel.clone());
                accepted_stars.push(star.id.clone());
                valid_stars.push(star);
            } else {
                star_constellation_paths.insert(star_id.clone(), repo_rel.clone());
                quarantined_rows.push((star_id.clone(), scan.frontmatter.id.clone()));
                quarantined_stars.push(star_id);
            }
        }
        if !scan.structural_errors.is_empty() {
            isolated_constellations.push(repo_rel);
            continue;
        }
        let constellation = Constellation {
            id: scan.frontmatter.id.clone(),
            relative_path: rel.clone(),
            constellation_type: scan.frontmatter.constellation_type,
            title: scan.frontmatter.title.clone(),
            region: scan.frontmatter.region.clone(),
            headings: scan.section_bases.keys().cloned().collect(),
            stars: valid_stars,
            lines: Vec::new(),
            human_notes: None,
        };
        if let Ok(prepared) = prepare_constellation(&context, constellation, markdown) {
            prepared_constellations.push(prepared);
        } else {
            isolated_constellations.push(repo_rel);
        }
    }

    for (star_id, con_id) in forced_quarantined {
        if !retired_ids.contains(star_id) && seen_star_ids.insert(star_id.clone()) {
            quarantined_rows.push((star_id.clone(), con_id.clone()));
            quarantined_stars.push(star_id.clone());
        }
    }

    let checkout = if format_version > 0 {
        measure_checkout(&root, &coord_config)?
    } else {
        Default::default()
    };

    let mut connection = connect(handle, true)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = active_branch_seq(&tx, project, branch_ref)?;
    let generation = publish_generation_record(
        &tx,
        &GenerationSource {
            project_id: project,
            branch_ref,
            head_oid,
            format_version,
            source_root: Some(source_root),
            pin: &pin,
        },
    )?;
    record_generation_cause(&tx, &generation, previous, cause)?;
    close_projection_ranges(&tx, &generation, None)?;

    for prepared in &prepared_constellations {
        write_constellation(&tx, &generation, prepared)?;
    }
    let mut written_ids: BTreeSet<String> = accepted_stars.iter().map(|id| id.0.clone()).collect();
    for (star_id, con_id) in &quarantined_rows {
        if written_ids.insert(star_id.0.clone()) {
            write_quarantined_star(&tx, &generation, star_id, con_id)?;
        }
    }
    for record in &metadata {
        if let StarMetadataRecord::Tombstone {
            star_id,
            constellation_id,
        } = record
            && written_ids.insert(star_id.0.clone())
        {
            write_tombstone(&tx, &generation, star_id, constellation_id)?;
        }
    }
    write_public_symbols(&tx, &generation, &checkout.symbols)?;
    write_metrics(&tx, &generation, &checkout)?;
    tx.commit()?;
    handle.active_generation = Some(generation.clone());
    Ok(IsolatedRebuildOutcome {
        generation,
        accepted_stars,
        quarantined_stars,
        isolated_constellations,
        star_constellation_paths,
    })
}

fn load_metadata_tolerant(
    observatory_dir: &Path,
    unmerged_set: &HashSet<String>,
) -> (Vec<StarMetadataRecord>, HashSet<StarId>) {
    if let Ok(records) = load_star_metadata_records(observatory_dir) {
        let conflicted: HashSet<StarId> = unmerged_set
            .iter()
            .filter_map(|p| {
                p.strip_prefix("observatory/.sky/stars/")
                    .and_then(|rest| rest.strip_suffix(".md"))
                    .map(|id| StarId(id.to_owned()))
            })
            .collect();
        return (records, conflicted);
    }
    let stars_dir = observatory_dir.join(".sky").join("stars");
    let mut records = Vec::new();
    let mut conflicted = HashSet::new();
    let Ok(entries) = fs::read_dir(&stars_dir) else {
        return (records, conflicted);
    };
    let mut files: Vec<_> = entries.filter_map(Result::ok).collect();
    files.sort_by_key(|entry| entry.file_name());
    for entry in files {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".md") else {
            continue;
        };
        let star_id = StarId(stem.to_owned());
        let repo_rel = format!("observatory/.sky/stars/{name}");
        if unmerged_set.contains(&repo_rel) {
            conflicted.insert(star_id);
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        if contains_git_conflict_markers(&content) {
            conflicted.insert(star_id);
            continue;
        }
        if let Ok(record) = parse_star_metadata_file(&star_id, &content) {
            records.push(record);
        }
    }
    (records, conflicted)
}

/// Persists a Git commit import report attached to `report.generation_seq` (`4-Q79`).
pub fn insert_git_import_report(
    handle: &SkyIndexHandle,
    report: &PersistedGitImportReport,
) -> Result<(), IndexError> {
    let connection = connect(handle, true)?;
    let declared_json =
        serde_json::to_string(&report.declared_publication_ids).map_err(|_| index_unavailable())?;
    let accepted_json =
        serde_json::to_string(&report.accepted_stars).map_err(|_| index_unavailable())?;
    let quarantined_json =
        serde_json::to_string(&report.quarantined_stars).map_err(|_| index_unavailable())?;
    let actions_json = serde_json::to_string(&report.actions).map_err(|_| index_unavailable())?;
    connection.execute(
        "INSERT INTO sky_git_import_reports(
            generation_seq, commit_oid, git_author,
            declared_publication_ids_json, accepted_stars_json,
            quarantined_stars_json, actions_json, notice_message
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            report.generation_seq,
            report.commit_oid,
            report.git_author,
            declared_json,
            accepted_json,
            quarantined_json,
            actions_json,
            report.notice_message
        ],
    )?;
    Ok(())
}

/// Reads all Git import reports attached to `generation_seq` in insertion order (`4-Q79`).
pub fn list_git_import_reports(
    handle: &SkyIndexHandle,
    generation_seq: u64,
) -> Result<Vec<PersistedGitImportReport>, IndexError> {
    let connection = connect(handle, false)?;
    let mut statement = connection.prepare(
        "SELECT generation_seq, commit_oid, git_author,
                declared_publication_ids_json, accepted_stars_json,
                quarantined_stars_json, actions_json, notice_message
         FROM sky_git_import_reports
         WHERE generation_seq = ?1
         ORDER BY report_id ASC",
    )?;
    let rows = statement.query_map([generation_seq], |row| {
        Ok((
            row.get::<_, u64>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, Option<String>>(7)?,
        ))
    })?;
    let mut reports = Vec::new();
    for row in rows {
        let (seq, commit_oid, git_author, declared, accepted, quarantined, actions, notice) = row?;
        reports.push(PersistedGitImportReport {
            generation_seq: seq,
            commit_oid,
            git_author,
            declared_publication_ids: serde_json::from_str(&declared)
                .map_err(|_| index_unavailable())?,
            accepted_stars: serde_json::from_str(&accepted).map_err(|_| index_unavailable())?,
            quarantined_stars: serde_json::from_str(&quarantined)
                .map_err(|_| index_unavailable())?,
            actions: serde_json::from_str(&actions).map_err(|_| index_unavailable())?,
            notice_message: notice,
        });
    }
    Ok(reports)
}
