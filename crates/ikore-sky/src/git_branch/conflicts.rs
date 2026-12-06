//! Merge conflict isolation & resolution for Constellations (`BS-R10`), per-Star metadata files
//! (`BS-R15`), and duplicate Star ID resolution with explicit approval (`BS-R11`, `4-Q84`, `4-Q86`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::coordinates::StarState;
use crate::events::{SkyEventCause, SkyEventCauseKind};
use crate::index::{
    GenerationIdentity, contains_git_conflict_markers, read_star_state_in_branch,
    rebuild_index_isolating_invalid_stars,
};
use crate::observatory::{
    ConstellationId, StarAuthor, StarId, StarMetadataRecord, collect_constellation_markdown_paths,
    default_observatory_config, detect_line_ending, is_valid_star_id, issue_star_id,
    parse_and_validate_constellation, parse_constellation_frontmatter, parse_star_metadata_file,
    remove_callout_span, render_star_metadata_file, scan_star_callout_spans, write_file_atomically,
};

use super::context::SkyGitHostContext;
use super::git_runner::{
    GitRunner, git_error, normalize_repo_path, read_conflict_stages, read_revision_file,
    read_unmerged_paths,
};
use super::pure::check_manifest_format_version_impl;
use super::switch::{map_index_error, read_current_branch_name, read_head_oid};
use super::{
    BranchSwitchError, BranchSwitchErrorCode, ConflictSide, ConstellationIsolationStatus,
    ConstellationRuntimeStatus, DuplicateIdOutcome, MergeConflictResolutionOutcome,
};

/// Fixed error message when a Constellation merge conflict cannot be admitted (`BS-R10`).
pub const MERGE_CONFLICT_MESSAGE: &str = "Resolve the constellation merge conflict.";
/// Fixed error message when Star callout and metadata disagree (`BS-R15`).
pub const STAR_METADATA_CONFLICT_MESSAGE: &str = "Resolve the star and its metadata together.";
/// Fixed error message when a Star ID appears more than once (`BS-R11`).
pub const DUPLICATE_STAR_ID_MESSAGE: &str = "Star identifier occurs more than once.";

/// Per-Star conflict sides prepared for the `4h` conflict resolver (`BS-R10`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StarConflictSides {
    pub star_id: StarId,
    /// `None` means the Star was deleted on the `ours` side.
    pub ours_callout: Option<String>,
    /// `None` means the Star was deleted on the `theirs` side.
    pub theirs_callout: Option<String>,
}

/// Per-Star metadata conflict side summary prepared for `4h` (`BS-R15`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetadataConflictSide {
    /// Explicit canonical `live` or `tombstone` metadata record.
    Record(StarMetadataRecord),
    /// Metadata file absent on this side (distinct from an explicit tombstone, `BS-R15`).
    Absent,
    /// Unparseable bytes on this side.
    Malformed,
}

/// Complete view of a conflicted `.sky/stars/<id>.md` file (`BS-R15`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StarMetadataConflictView {
    pub star_id: StarId,
    pub ours: MetadataConflictSide,
    pub theirs: MetadataConflictSide,
    pub disk_callout: Option<String>,
}

/// Result of resolving a Constellation or metadata merge conflict together with the new generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictResolutionExecutionResult {
    pub outcome: MergeConflictResolutionOutcome,
    pub generation: GenerationIdentity,
    pub staged_paths: Vec<String>,
}

/// Computes a Constellation's isolation status dynamically from Git index unmerged entries or
/// on-disk conflict markers, never from a stored flag (`BS-R10`, `BS-R15`, `4-Q84`).
pub fn read_constellation_runtime_state_with(
    ctx: &SkyGitHostContext<'_>,
    constellation_path: &str,
) -> Result<ConstellationRuntimeStatus, BranchSwitchError> {
    let repo_rel = normalize_observatory_repo_path(constellation_path);
    let unmerged = read_unmerged_paths(ctx.git, ctx.repo_root).unwrap_or_default();
    if unmerged.iter().any(|path| path == &repo_rel) {
        return Ok(ConstellationRuntimeStatus {
            constellation_path: constellation_path.to_owned(),
            status: ConstellationIsolationStatus::IsolatedConflict,
        });
    }
    let disk_path = ctx.repo_root.join(&repo_rel);
    if let Ok(text) = fs::read_to_string(&disk_path)
        && contains_git_conflict_markers(&text)
    {
        return Ok(ConstellationRuntimeStatus {
            constellation_path: constellation_path.to_owned(),
            status: ConstellationIsolationStatus::IsolatedConflict,
        });
    }
    Ok(ConstellationRuntimeStatus {
        constellation_path: constellation_path.to_owned(),
        status: ConstellationIsolationStatus::Searchable,
    })
}

/// Extracts `ours` and `theirs` per-Star conflict sides for a Constellation note from Git stages
/// 2 and 3, falling back to conflict marker blocks on disk (`BS-R10`, `4-Q78`).
pub fn read_constellation_conflict_sides_with(
    git: &dyn GitRunner,
    repo_root: &Path,
    constellation_path: &str,
) -> Result<Vec<StarConflictSides>, BranchSwitchError> {
    let repo_rel = normalize_observatory_repo_path(constellation_path);
    let (ours_md, theirs_md) = load_conflict_markdown_sides(git, repo_root, &repo_rel)?;
    let ours_map = extract_star_callouts(ours_md.as_deref());
    let theirs_map = extract_star_callouts(theirs_md.as_deref());

    let mut all_ids = BTreeSet::new();
    for id in ours_map.keys().chain(theirs_map.keys()) {
        all_ids.insert(id.clone());
    }
    let mut sides = Vec::new();
    for star_id in all_ids {
        let ours_callout = ours_map
            .get(&star_id)
            .map(|entry| entry.raw_callout.clone());
        let theirs_callout = theirs_map
            .get(&star_id)
            .map(|entry| entry.raw_callout.clone());
        if ours_callout != theirs_callout {
            sides.push(StarConflictSides {
                star_id,
                ours_callout,
                theirs_callout,
            });
        }
    }
    Ok(sides)
}

/// Extracts `ours` and `theirs` sides for a conflicted `.sky/stars/<id>.md` file (`BS-R15`, `4-Q78`).
pub fn read_star_metadata_conflict_sides_with(
    git: &dyn GitRunner,
    repo_root: &Path,
    star_id: &StarId,
) -> Result<StarMetadataConflictView, BranchSwitchError> {
    let meta_rel = star_metadata_repo_path(star_id);
    let (ours_text, theirs_text) = load_conflict_markdown_sides(git, repo_root, &meta_rel)?;
    let parse_side = |text: Option<&str>| -> MetadataConflictSide {
        match text {
            None => MetadataConflictSide::Absent,
            Some(content) => match parse_star_metadata_file(star_id, content) {
                Ok(record) => MetadataConflictSide::Record(record),
                Err(_) => MetadataConflictSide::Malformed,
            },
        }
    };
    let disk_callout = locate_star_callout_on_disk(repo_root, star_id)
        .ok()
        .flatten()
        .map(|found| found.raw_callout);
    Ok(StarMetadataConflictView {
        star_id: star_id.clone(),
        ours: parse_side(ours_text.as_deref()),
        theirs: parse_side(theirs_text.as_deref()),
        disk_callout,
    })
}

/// Resolves a textual merge conflict in a Constellation note using per-Star side choices, revalidates
/// the entire note under `OF-R01`–`OF-R17`, updates coherent Star metadata/tombstones, stages ONLY
/// the resolved paths (`git add -- <paths>`), and NEVER commits or touches `MERGE_HEAD` (`BS-R10`, `4-Q84`).
pub fn resolve_constellation_merge_conflict_with(
    ctx: &mut SkyGitHostContext<'_>,
    constellation_path: &str,
    choices: &[(StarId, ConflictSide)],
) -> Result<ConflictResolutionExecutionResult, BranchSwitchError> {
    check_manifest_format_version_impl(ctx.repo_root, 1)?;
    let repo_rel = normalize_observatory_repo_path(constellation_path);
    let obs_rel = repo_rel
        .strip_prefix("observatory/")
        .ok_or_else(|| git_error(BranchSwitchErrorCode::MergeConflict, MERGE_CONFLICT_MESSAGE))?
        .to_owned();
    if obs_rel.starts_with(".sky/") || !obs_rel.ends_with(".md") {
        return Err(git_error(
            BranchSwitchErrorCode::MergeConflict,
            MERGE_CONFLICT_MESSAGE,
        ));
    }

    let (ours_md, theirs_md) = load_conflict_markdown_sides(ctx.git, ctx.repo_root, &repo_rel)?;
    let ours_map = extract_star_callouts(ours_md.as_deref());
    let theirs_map = extract_star_callouts(theirs_md.as_deref());

    let choice_map: HashMap<StarId, ConflictSide> = choices
        .iter()
        .map(|(id, side)| (id.clone(), *side))
        .collect();

    // Every Star that differs between `ours` and `theirs` must have an explicit choice (`BS-R10`).
    let mut differing_stars = BTreeSet::new();
    for star_id in ours_map.keys().chain(theirs_map.keys()) {
        let ours_text = ours_map.get(star_id).map(|e| e.raw_callout.as_str());
        let theirs_text = theirs_map.get(star_id).map(|e| e.raw_callout.as_str());
        if ours_text != theirs_text {
            differing_stars.insert(star_id.clone());
        }
    }
    for star_id in &differing_stars {
        if !choice_map.contains_key(star_id) {
            return Err(git_error(
                BranchSwitchErrorCode::MergeConflict,
                MERGE_CONFLICT_MESSAGE,
            ));
        }
    }

    // If disk still has conflict hunks outside any Star callout, verify non-Star skeleton matches.
    let mut resolved_md = match (&ours_md, &theirs_md) {
        (Some(ours), Some(theirs)) => {
            let ours_skeleton = strip_all_star_callouts(ours);
            let theirs_skeleton = strip_all_star_callouts(theirs);
            if ours_skeleton != theirs_skeleton {
                return Err(git_error(
                    BranchSwitchErrorCode::MergeConflict,
                    MERGE_CONFLICT_MESSAGE,
                ));
            }
            ours.clone()
        }
        (Some(ours), None) => ours.clone(),
        (None, Some(theirs)) => theirs.clone(),
        (None, None) => {
            return Err(git_error(
                BranchSwitchErrorCode::MergeConflict,
                MERGE_CONFLICT_MESSAGE,
            ));
        }
    };

    let eol = detect_line_ending(&resolved_md).to_owned();
    let (frontmatter, _) = parse_constellation_frontmatter(&resolved_md)
        .map_err(|_| git_error(BranchSwitchErrorCode::MergeConflict, MERGE_CONFLICT_MESSAGE))?;
    let constellation_id = frontmatter.id.clone();

    // Apply every `(star_id, ConflictSide)` choice deterministically to `resolved_md`.
    for (star_id, side) in choices {
        let chosen = match side {
            ConflictSide::Ours => ours_map.get(star_id),
            ConflictSide::Theirs => theirs_map.get(star_id),
        };
        let current_spans = scan_star_callout_spans(&resolved_md, &constellation_id)
            .map_err(|_| git_error(BranchSwitchErrorCode::MergeConflict, MERGE_CONFLICT_MESSAGE))?;
        let existing = current_spans.iter().find(|span| &span.star_id == star_id);

        match (existing, chosen) {
            (Some(span), Some(target)) => {
                let mut next = String::with_capacity(
                    resolved_md.len() - (span.end_byte - span.start_byte)
                        + target.raw_callout.len(),
                );
                next.push_str(&resolved_md[..span.start_byte]);
                next.push_str(&target.raw_callout);
                next.push_str(&resolved_md[span.end_byte..]);
                resolved_md = next;
            }
            (Some(span), None) => {
                // Absence on chosen side deletes the Star callout (`BS-R10`).
                resolved_md = remove_callout_span(&resolved_md, span);
            }
            (None, Some(target)) => {
                resolved_md = insert_callout_under_h2(
                    &resolved_md,
                    target.enclosing_h2.as_deref(),
                    &target.raw_callout,
                    &eol,
                );
            }
            (None, None) => {}
        }
    }

    if contains_git_conflict_markers(&resolved_md) {
        return Err(git_error(
            BranchSwitchErrorCode::MergeConflict,
            MERGE_CONFLICT_MESSAGE,
        ));
    }

    // Strict full-note revalidation before readmission (`4-Q84`, `BS-R10`, `OF-R01`–`OF-R17`).
    let known_paths = collect_known_constellation_paths(ctx.repo_root, &obs_rel)?;
    let obs_config = default_observatory_config();
    let validated = parse_and_validate_constellation(
        ctx.repo_root,
        &obs_rel,
        &resolved_md,
        &known_paths,
        &obs_config,
    )
    .map_err(|_| git_error(BranchSwitchErrorCode::MergeConflict, MERGE_CONFLICT_MESSAGE))?;

    // Prepare coherent metadata/tombstone updates for every chosen Star (`BS-R10`).
    let final_spans = scan_star_callout_spans(&resolved_md, &validated.id)
        .map_err(|_| git_error(BranchSwitchErrorCode::MergeConflict, MERGE_CONFLICT_MESSAGE))?;
    let mut metadata_writes: Vec<(String, String)> = Vec::new();
    for (star_id, side) in choices {
        let meta_rel = star_metadata_repo_path(star_id);
        let maybe_span = final_spans.iter().find(|span| &span.star_id == star_id);
        if let Some(span) = maybe_span {
            let side_meta = read_star_metadata_for_side(ctx.git, ctx.repo_root, star_id, *side);
            let (author, origin_pulse, last_pulse) = match side_meta {
                Some(StarMetadataRecord::Live {
                    author,
                    origin_pulse,
                    last_pulse,
                    ..
                }) => (author, origin_pulse, last_pulse),
                _ => (StarAuthor::Human, None, None),
            };
            let record = StarMetadataRecord::Live {
                star_id: star_id.clone(),
                constellation_id: validated.id.clone(),
                base: span.base.clone(),
                author,
                origin_pulse,
                last_pulse,
            };
            metadata_writes.push((meta_rel, render_star_metadata_file(&record)));
        } else {
            let record = StarMetadataRecord::Tombstone {
                star_id: star_id.clone(),
                constellation_id: validated.id.clone(),
            };
            metadata_writes.push((meta_rel, render_star_metadata_file(&record)));
        }
    }

    // Write chosen note and coherent metadata atomically, then stage ONLY those paths (`4-Q84`).
    let note_disk = ctx.repo_root.join(&repo_rel);
    write_file_atomically(&note_disk, resolved_md.as_bytes())
        .map_err(|_| git_error(BranchSwitchErrorCode::MergeConflict, MERGE_CONFLICT_MESSAGE))?;
    let mut staged_paths = vec![repo_rel];
    for (meta_rel, content) in &metadata_writes {
        let meta_disk = ctx.repo_root.join(meta_rel);
        write_file_atomically(&meta_disk, content.as_bytes())
            .map_err(|_| git_error(BranchSwitchErrorCode::MergeConflict, MERGE_CONFLICT_MESSAGE))?;
        staged_paths.push(meta_rel.clone());
    }
    stage_resolved_paths_only(ctx.git, ctx.repo_root, &staged_paths)?;

    let (outcome, generation) = rebuild_conflict_resolution_outcome(ctx, &staged_paths, None)?;
    Ok(ConflictResolutionExecutionResult {
        outcome,
        generation,
        staged_paths,
    })
}

/// Resolves a merge conflict isolated to `observatory/.sky/stars/<id>.md` (`BS-R15`, `4-Q84`).
///
/// Enforces real callout + metadata coherence:
/// - `Live`: verifies the Star callout exists in a non-conflicted Constellation note with matching
///   `star_id`, `constellation_id`, AND computed `base`. Divergent pairs fail with
///   `star_metadata_conflict` leaving the Star isolated.
/// - `Tombstone`: verifies the Constellation note is not conflicted, removes any remaining callout
///   for `star_id`, revalidates the updated note, writes both files, and stages ONLY them.
/// - Absence without explicit tombstone fails with `star_metadata_conflict`.
pub fn resolve_star_metadata_conflict_with(
    ctx: &mut SkyGitHostContext<'_>,
    star_id: &StarId,
    chosen_side: ConflictSide,
) -> Result<ConflictResolutionExecutionResult, BranchSwitchError> {
    check_manifest_format_version_impl(ctx.repo_root, 1)?;
    let meta_rel = star_metadata_repo_path(star_id);
    let (ours_text, theirs_text) = load_conflict_markdown_sides(ctx.git, ctx.repo_root, &meta_rel)?;
    let chosen_raw = match chosen_side {
        ConflictSide::Ours => ours_text,
        ConflictSide::Theirs => theirs_text,
    }
    .ok_or_else(|| {
        // Absence on one side without an explicit tombstone never proves retirement (`BS-R15`).
        git_error(
            BranchSwitchErrorCode::StarMetadataConflict,
            STAR_METADATA_CONFLICT_MESSAGE,
        )
    })?;

    if contains_git_conflict_markers(&chosen_raw) {
        return Err(git_error(
            BranchSwitchErrorCode::StarMetadataConflict,
            STAR_METADATA_CONFLICT_MESSAGE,
        ));
    }

    let record = parse_star_metadata_file(star_id, &chosen_raw).map_err(|_| {
        git_error(
            BranchSwitchErrorCode::StarMetadataConflict,
            STAR_METADATA_CONFLICT_MESSAGE,
        )
    })?;

    let unmerged = read_unmerged_paths(ctx.git, ctx.repo_root).unwrap_or_default();
    let mut staged_paths = Vec::new();
    let expected_override: Option<(StarId, StarState)> = match &record {
        StarMetadataRecord::Live {
            star_id: rec_star_id,
            constellation_id: rec_con_id,
            base: rec_base,
            ..
        } => {
            if rec_star_id != star_id {
                return Err(git_error(
                    BranchSwitchErrorCode::StarMetadataConflict,
                    STAR_METADATA_CONFLICT_MESSAGE,
                ));
            }
            let found = locate_star_callout_on_disk(ctx.repo_root, star_id)?.ok_or_else(|| {
                git_error(
                    BranchSwitchErrorCode::StarMetadataConflict,
                    STAR_METADATA_CONFLICT_MESSAGE,
                )
            })?;

            // BS-R15: if the Constellation note itself is still in textual conflict, BS-R10 holds.
            if unmerged.iter().any(|p| p == &found.repo_rel)
                || contains_git_conflict_markers(&found.note_text)
            {
                return Err(git_error(
                    BranchSwitchErrorCode::MergeConflict,
                    MERGE_CONFLICT_MESSAGE,
                ));
            }

            // 4-Q84: exact coherence check on Constellation ID and real computed `base`.
            if &found.constellation_id != rec_con_id || &found.span.base != rec_base {
                return Err(git_error(
                    BranchSwitchErrorCode::StarMetadataConflict,
                    STAR_METADATA_CONFLICT_MESSAGE,
                ));
            }

            let rendered = render_star_metadata_file(&record);
            write_file_atomically(&ctx.repo_root.join(&meta_rel), rendered.as_bytes()).map_err(
                |_| {
                    git_error(
                        BranchSwitchErrorCode::StarMetadataConflict,
                        STAR_METADATA_CONFLICT_MESSAGE,
                    )
                },
            )?;
            staged_paths.push(meta_rel);
            None
        }
        StarMetadataRecord::Tombstone {
            star_id: rec_star_id,
            constellation_id: rec_con_id,
        } => {
            if rec_star_id != star_id {
                return Err(git_error(
                    BranchSwitchErrorCode::StarMetadataConflict,
                    STAR_METADATA_CONFLICT_MESSAGE,
                ));
            }

            if let Some(found) = locate_star_callout_on_disk(ctx.repo_root, star_id)? {
                if unmerged.iter().any(|p| p == &found.repo_rel)
                    || contains_git_conflict_markers(&found.note_text)
                {
                    return Err(git_error(
                        BranchSwitchErrorCode::MergeConflict,
                        MERGE_CONFLICT_MESSAGE,
                    ));
                }
                if &found.constellation_id != rec_con_id {
                    return Err(git_error(
                        BranchSwitchErrorCode::StarMetadataConflict,
                        STAR_METADATA_CONFLICT_MESSAGE,
                    ));
                }
                let updated_note = remove_callout_span(&found.note_text, &found.span);
                let obs_rel = found
                    .repo_rel
                    .strip_prefix("observatory/")
                    .unwrap_or(&found.repo_rel);
                let known_paths = collect_known_constellation_paths(ctx.repo_root, obs_rel)?;
                let obs_config = default_observatory_config();
                parse_and_validate_constellation(
                    ctx.repo_root,
                    obs_rel,
                    &updated_note,
                    &known_paths,
                    &obs_config,
                )
                .map_err(|_| {
                    git_error(
                        BranchSwitchErrorCode::StarMetadataConflict,
                        STAR_METADATA_CONFLICT_MESSAGE,
                    )
                })?;
                write_file_atomically(
                    &ctx.repo_root.join(&found.repo_rel),
                    updated_note.as_bytes(),
                )
                .map_err(|_| {
                    git_error(
                        BranchSwitchErrorCode::StarMetadataConflict,
                        STAR_METADATA_CONFLICT_MESSAGE,
                    )
                })?;
                staged_paths.push(found.repo_rel);
            }

            let rendered = render_star_metadata_file(&record);
            write_file_atomically(&ctx.repo_root.join(&meta_rel), rendered.as_bytes()).map_err(
                |_| {
                    git_error(
                        BranchSwitchErrorCode::StarMetadataConflict,
                        STAR_METADATA_CONFLICT_MESSAGE,
                    )
                },
            )?;
            staged_paths.push(meta_rel);
            Some((star_id.clone(), StarState::Tombstone))
        }
    };

    stage_resolved_paths_only(ctx.git, ctx.repo_root, &staged_paths)?;
    let (outcome, generation) =
        rebuild_conflict_resolution_outcome(ctx, &staged_paths, expected_override)?;
    Ok(ConflictResolutionExecutionResult {
        outcome,
        generation,
        staged_paths,
    })
}

/// Detects and isolates a duplicate Star ID while honoring any existing tombstone on disk (`BS-R11`, `4-Q86`).
///
/// Proposes a fresh canonical ULID via `observatory::issue_star_id` without rewriting files until
/// approved through [`apply_approved_duplicate_star_id_with`].
pub fn resolve_duplicate_star_id_with(
    ctx: &mut SkyGitHostContext<'_>,
    star_id: &StarId,
    occurrences: &[(String, usize)],
    previously_accepted_path: Option<&str>,
) -> Result<(DuplicateIdOutcome, GenerationIdentity), BranchSwitchError> {
    check_manifest_format_version_impl(ctx.repo_root, 1)?;
    if occurrences.len() < 2 {
        return Err(git_error(
            BranchSwitchErrorCode::DuplicateStarId,
            DUPLICATE_STAR_ID_MESSAGE,
        ));
    }

    let mut sorted: Vec<(String, usize)> = occurrences
        .iter()
        .map(|(path, line)| (normalize_repo_path(path), *line))
        .collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let kept_path = previously_accepted_path
        .map(normalize_repo_path)
        .filter(|prev| sorted.iter().any(|(path, _)| path == prev))
        .unwrap_or_else(|| sorted[0].0.clone());

    let quarantined_path = sorted
        .iter()
        .find(|(path, _)| path != &kept_path)
        .map(|(path, _)| path.clone())
        .unwrap_or_else(|| sorted[1].0.clone());

    let meta_path = ctx.repo_root.join(star_metadata_repo_path(star_id));
    let tombstone_exists = fs::read_to_string(&meta_path)
        .ok()
        .and_then(|content| parse_star_metadata_file(star_id, &content).ok())
        .is_some_and(|record| matches!(record, StarMetadataRecord::Tombstone { .. }));

    let branch =
        read_current_branch_name(ctx.git, ctx.repo_root).unwrap_or_else(|_| "HEAD".to_owned());
    let head_oid = read_head_oid(ctx.git, ctx.repo_root).unwrap_or_default();
    let unmerged = read_unmerged_paths(ctx.git, ctx.repo_root).unwrap_or_default();
    let cause = SkyEventCause {
        kind: SkyEventCauseKind::GitArrival,
        paths: sorted.iter().map(|(p, _)| p.clone()).collect(),
    };
    let rebuilt = rebuild_index_isolating_invalid_stars(
        ctx.index,
        ctx.repo_root,
        &branch,
        &head_oid,
        &cause,
        &unmerged,
        &HashMap::new(),
        &[],
    )
    .map_err(map_index_error)?;

    let proposed_new_id = if tombstone_exists {
        None
    } else {
        Some(generate_unused_star_id(ctx.repo_root, star_id))
    };

    Ok((
        DuplicateIdOutcome {
            kept_path,
            quarantined_path,
            proposed_new_id,
            error_code: BranchSwitchErrorCode::DuplicateStarId,
        },
        rebuilt.generation,
    ))
}

/// Applies a user-approved new canonical Star ID to a duplicate Star callout on disk (`BS-R11`, `4-Q86`).
///
/// Rewrites only the duplicate callout's ID in `duplicate_note_path`, strictly revalidates the entire
/// note, writes the new canonical `.sky/stars/<approved_new_id>.md` live metadata file, and publishes
/// an updated index generation. Never creates a Git commit.
pub fn apply_approved_duplicate_star_id_with(
    ctx: &mut SkyGitHostContext<'_>,
    duplicate_note_path: &str,
    duplicate_star_id: &StarId,
    occurrence_index: usize,
    approved_new_id: &StarId,
    author: StarAuthor,
) -> Result<GenerationIdentity, BranchSwitchError> {
    check_manifest_format_version_impl(ctx.repo_root, 1)?;
    if approved_new_id == duplicate_star_id || !is_valid_star_id(&approved_new_id.0) {
        return Err(git_error(
            BranchSwitchErrorCode::DuplicateStarId,
            DUPLICATE_STAR_ID_MESSAGE,
        ));
    }
    let new_meta_rel = star_metadata_repo_path(approved_new_id);
    if ctx.repo_root.join(&new_meta_rel).exists() {
        return Err(git_error(
            BranchSwitchErrorCode::DuplicateStarId,
            DUPLICATE_STAR_ID_MESSAGE,
        ));
    }

    let repo_rel = normalize_observatory_repo_path(duplicate_note_path);
    let obs_rel = repo_rel
        .strip_prefix("observatory/")
        .ok_or_else(|| {
            git_error(
                BranchSwitchErrorCode::DuplicateStarId,
                DUPLICATE_STAR_ID_MESSAGE,
            )
        })?
        .to_owned();
    let note_disk = ctx.repo_root.join(&repo_rel);
    let raw_note = fs::read_to_string(&note_disk).map_err(|_| {
        git_error(
            BranchSwitchErrorCode::DuplicateStarId,
            DUPLICATE_STAR_ID_MESSAGE,
        )
    })?;
    let (frontmatter, _) = parse_constellation_frontmatter(&raw_note).map_err(|_| {
        git_error(
            BranchSwitchErrorCode::DuplicateStarId,
            DUPLICATE_STAR_ID_MESSAGE,
        )
    })?;
    let spans = scan_star_callout_spans(&raw_note, &frontmatter.id).map_err(|_| {
        git_error(
            BranchSwitchErrorCode::DuplicateStarId,
            DUPLICATE_STAR_ID_MESSAGE,
        )
    })?;
    let matching: Vec<_> = spans
        .iter()
        .filter(|span| &span.star_id == duplicate_star_id)
        .collect();
    let target = matching.get(occurrence_index).copied().ok_or_else(|| {
        git_error(
            BranchSwitchErrorCode::DuplicateStarId,
            DUPLICATE_STAR_ID_MESSAGE,
        )
    })?;

    let old_callout = &raw_note[target.start_byte..target.end_byte];
    let updated_callout = old_callout.replacen(&duplicate_star_id.0, &approved_new_id.0, 1);
    let mut updated_note = String::with_capacity(raw_note.len() + 32);
    updated_note.push_str(&raw_note[..target.start_byte]);
    updated_note.push_str(&updated_callout);
    updated_note.push_str(&raw_note[target.end_byte..]);

    let known_paths = collect_known_constellation_paths(ctx.repo_root, &obs_rel)?;
    let obs_config = default_observatory_config();
    let validated = parse_and_validate_constellation(
        ctx.repo_root,
        &obs_rel,
        &updated_note,
        &known_paths,
        &obs_config,
    )
    .map_err(|_| {
        git_error(
            BranchSwitchErrorCode::DuplicateStarId,
            DUPLICATE_STAR_ID_MESSAGE,
        )
    })?;

    let updated_spans = scan_star_callout_spans(&updated_note, &validated.id).map_err(|_| {
        git_error(
            BranchSwitchErrorCode::DuplicateStarId,
            DUPLICATE_STAR_ID_MESSAGE,
        )
    })?;
    let new_span = updated_spans
        .iter()
        .find(|span| &span.star_id == approved_new_id)
        .ok_or_else(|| {
            git_error(
                BranchSwitchErrorCode::DuplicateStarId,
                DUPLICATE_STAR_ID_MESSAGE,
            )
        })?;
    let meta_record = StarMetadataRecord::Live {
        star_id: approved_new_id.clone(),
        constellation_id: validated.id,
        base: new_span.base.clone(),
        author,
        origin_pulse: None,
        last_pulse: None,
    };
    let meta_content = render_star_metadata_file(&meta_record);

    write_file_atomically(&note_disk, updated_note.as_bytes()).map_err(|_| {
        git_error(
            BranchSwitchErrorCode::DuplicateStarId,
            DUPLICATE_STAR_ID_MESSAGE,
        )
    })?;
    write_file_atomically(&ctx.repo_root.join(&new_meta_rel), meta_content.as_bytes()).map_err(
        |_| {
            git_error(
                BranchSwitchErrorCode::DuplicateStarId,
                DUPLICATE_STAR_ID_MESSAGE,
            )
        },
    )?;

    let branch =
        read_current_branch_name(ctx.git, ctx.repo_root).unwrap_or_else(|_| "HEAD".to_owned());
    let head_oid = read_head_oid(ctx.git, ctx.repo_root).unwrap_or_default();
    let unmerged = read_unmerged_paths(ctx.git, ctx.repo_root).unwrap_or_default();
    let cause = SkyEventCause {
        kind: SkyEventCauseKind::HumanEdit,
        paths: vec![repo_rel, new_meta_rel],
    };
    let rebuilt = rebuild_index_isolating_invalid_stars(
        ctx.index,
        ctx.repo_root,
        &branch,
        &head_oid,
        &cause,
        &unmerged,
        &HashMap::new(),
        &[],
    )
    .map_err(map_index_error)?;
    Ok(rebuilt.generation)
}

struct ExtractedCallout {
    raw_callout: String,
    enclosing_h2: Option<String>,
}

struct LocatedDiskCallout {
    repo_rel: String,
    constellation_id: ConstellationId,
    note_text: String,
    span: crate::observatory::StarCalloutSpan,
    raw_callout: String,
}

fn normalize_observatory_repo_path(path: &str) -> String {
    let norm = normalize_repo_path(path);
    if norm.starts_with("observatory/") {
        norm
    } else {
        format!("observatory/{norm}")
    }
}

fn star_metadata_repo_path(star_id: &StarId) -> String {
    format!("observatory/.sky/stars/{}.md", star_id.0)
}

fn load_conflict_markdown_sides(
    git: &dyn GitRunner,
    repo_root: &Path,
    repo_rel: &str,
) -> Result<(Option<String>, Option<String>), BranchSwitchError> {
    if let Some(stages) = read_conflict_stages(git, repo_root, repo_rel)? {
        let ours = stages
            .ours
            .map(|bytes| {
                String::from_utf8(bytes).map_err(|_| {
                    git_error(BranchSwitchErrorCode::MergeConflict, MERGE_CONFLICT_MESSAGE)
                })
            })
            .transpose()?;
        let theirs = stages
            .theirs
            .map(|bytes| {
                String::from_utf8(bytes).map_err(|_| {
                    git_error(BranchSwitchErrorCode::MergeConflict, MERGE_CONFLICT_MESSAGE)
                })
            })
            .transpose()?;
        return Ok((ours, theirs));
    }

    let disk_path = repo_root.join(repo_rel);
    let Ok(disk_text) = fs::read_to_string(&disk_path) else {
        return Ok((None, None));
    };
    if contains_git_conflict_markers(&disk_text) {
        let (ours, theirs) = split_conflict_markers_to_sides(&disk_text);
        Ok((Some(ours), Some(theirs)))
    } else {
        Ok((Some(disk_text.clone()), Some(disk_text)))
    }
}

fn split_conflict_markers_to_sides(text: &str) -> (String, String) {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Common,
        Ours,
        Base,
        Theirs,
    }
    let mut mode = Mode::Common;
    let mut ours = String::with_capacity(text.len());
    let mut theirs = String::with_capacity(text.len());
    for raw_line in text.split_inclusive('\n') {
        let trimmed = raw_line.trim_end_matches(['\r', '\n']);
        if trimmed.starts_with("<<<<<<<") {
            mode = Mode::Ours;
            continue;
        }
        if trimmed.starts_with("|||||||") && mode == Mode::Ours {
            mode = Mode::Base;
            continue;
        }
        if trimmed.starts_with("=======") && matches!(mode, Mode::Ours | Mode::Base) {
            mode = Mode::Theirs;
            continue;
        }
        if trimmed.starts_with(">>>>>>>") && mode == Mode::Theirs {
            mode = Mode::Common;
            continue;
        }
        match mode {
            Mode::Common => {
                ours.push_str(raw_line);
                theirs.push_str(raw_line);
            }
            Mode::Ours => ours.push_str(raw_line),
            Mode::Base => {}
            Mode::Theirs => theirs.push_str(raw_line),
        }
    }
    (ours, theirs)
}

fn extract_star_callouts(markdown: Option<&str>) -> HashMap<StarId, ExtractedCallout> {
    let mut map = HashMap::new();
    let Some(md) = markdown else {
        return map;
    };
    let Ok((frontmatter, _)) = parse_constellation_frontmatter(md) else {
        return map;
    };
    let Ok(spans) = scan_star_callout_spans(md, &frontmatter.id) else {
        return map;
    };
    for span in spans {
        let raw_callout = md[span.start_byte..span.end_byte].to_owned();
        map.insert(
            span.star_id,
            ExtractedCallout {
                raw_callout,
                enclosing_h2: span.enclosing_h2,
            },
        );
    }
    map
}

fn strip_all_star_callouts(markdown: &str) -> String {
    let Ok((frontmatter, _)) = parse_constellation_frontmatter(markdown) else {
        return markdown.to_owned();
    };
    let mut doc = markdown.to_owned();
    while let Ok(spans) = scan_star_callout_spans(&doc, &frontmatter.id) {
        let Some(last) = spans.last() else {
            break;
        };
        doc = remove_callout_span(&doc, last);
    }
    doc.replace("\r\n", "\n").trim().to_owned()
}

fn insert_callout_under_h2(
    doc: &str,
    enclosing_h2: Option<&str>,
    callout: &str,
    eol: &str,
) -> String {
    let heading_needle = enclosing_h2.map(|h| format!("## {h}"));
    if let Some(needle) = heading_needle {
        let mut cursor = 0usize;
        let mut found_section_start = None;
        let mut insert_pos = doc.len();
        for raw_line in doc.split_inclusive('\n') {
            let trimmed = raw_line.trim_end_matches(['\r', '\n']);
            if let Some(_start) = found_section_start {
                if trimmed.starts_with("## ") {
                    insert_pos = cursor;
                    break;
                }
            } else if trimmed == needle {
                found_section_start = Some(cursor + raw_line.len());
            }
            cursor += raw_line.len();
        }
        if found_section_start.is_some() {
            let before = doc[..insert_pos].trim_end_matches(['\r', '\n']);
            let after = &doc[insert_pos..];
            let mut out = String::with_capacity(doc.len() + callout.len() + 8);
            out.push_str(before);
            out.push_str(eol);
            out.push_str(eol);
            out.push_str(callout);
            out.push_str(eol);
            if !after.is_empty() {
                out.push_str(eol);
                out.push_str(after);
            }
            return out;
        }
    }
    let trimmed = doc.trim_end_matches(['\r', '\n']);
    format!("{trimmed}{eol}{eol}{callout}{eol}")
}

fn read_star_metadata_for_side(
    git: &dyn GitRunner,
    repo_root: &Path,
    star_id: &StarId,
    side: ConflictSide,
) -> Option<StarMetadataRecord> {
    let meta_rel = star_metadata_repo_path(star_id);
    if let Ok(Some(stages)) = read_conflict_stages(git, repo_root, &meta_rel) {
        let bytes = match side {
            ConflictSide::Ours => stages.ours,
            ConflictSide::Theirs => stages.theirs,
        }?;
        let text = String::from_utf8(bytes).ok()?;
        return parse_star_metadata_file(star_id, &text).ok();
    }
    let rev = match side {
        ConflictSide::Ours => "HEAD",
        ConflictSide::Theirs => "MERGE_HEAD",
    };
    if let Ok(Some(bytes)) = read_revision_file(git, repo_root, rev, &meta_rel)
        && let Ok(text) = String::from_utf8(bytes)
        && let Ok(record) = parse_star_metadata_file(star_id, &text)
    {
        return Some(record);
    }
    let disk_text = fs::read_to_string(repo_root.join(&meta_rel)).ok()?;
    parse_star_metadata_file(star_id, &disk_text).ok()
}

fn collect_known_constellation_paths(
    repo_root: &Path,
    ensured_obs_rel: &str,
) -> Result<Vec<String>, BranchSwitchError> {
    let observatory_dir = repo_root.join("observatory");
    let mut paths = Vec::new();
    if observatory_dir.is_dir() {
        collect_constellation_markdown_paths(&observatory_dir, "", &mut paths)
            .map_err(|_| git_error(BranchSwitchErrorCode::MergeConflict, MERGE_CONFLICT_MESSAGE))?;
    }
    if !paths.iter().any(|p| p == ensured_obs_rel) {
        paths.push(ensured_obs_rel.to_owned());
    }
    paths.sort();
    Ok(paths)
}

fn locate_star_callout_on_disk(
    repo_root: &Path,
    star_id: &StarId,
) -> Result<Option<LocatedDiskCallout>, BranchSwitchError> {
    let observatory_dir = repo_root.join("observatory");
    if !observatory_dir.is_dir() {
        return Ok(None);
    }
    let mut rel_paths = Vec::new();
    collect_constellation_markdown_paths(&observatory_dir, "", &mut rel_paths).map_err(|_| {
        git_error(
            BranchSwitchErrorCode::StarMetadataConflict,
            STAR_METADATA_CONFLICT_MESSAGE,
        )
    })?;
    rel_paths.sort();
    for rel in rel_paths {
        let repo_rel = format!("observatory/{rel}");
        let Ok(note_text) = fs::read_to_string(observatory_dir.join(&rel)) else {
            continue;
        };
        if !note_text.contains(&star_id.0) {
            continue;
        }
        let Ok((frontmatter, _)) = parse_constellation_frontmatter(&note_text) else {
            return Ok(Some(LocatedDiskCallout {
                repo_rel,
                constellation_id: ConstellationId(String::new()),
                note_text,
                span: crate::observatory::StarCalloutSpan {
                    star_id: star_id.clone(),
                    heading_path: String::new(),
                    enclosing_h2: None,
                    start_byte: 0,
                    end_byte: 0,
                    base: crate::observatory::StarRevisionBase(String::new()),
                },
                raw_callout: String::new(),
            }));
        };
        let Ok(spans) = scan_star_callout_spans(&note_text, &frontmatter.id) else {
            continue;
        };
        if let Some(span) = spans.into_iter().find(|s| &s.star_id == star_id) {
            let raw_callout = note_text[span.start_byte..span.end_byte].to_owned();
            return Ok(Some(LocatedDiskCallout {
                repo_rel,
                constellation_id: frontmatter.id,
                note_text,
                span,
                raw_callout,
            }));
        }
    }
    Ok(None)
}

/// Stages ONLY `paths` via `git add -- <paths>`, never creating a commit or touching `MERGE_HEAD` (`4-Q84`).
fn stage_resolved_paths_only(
    git: &dyn GitRunner,
    repo_root: &Path,
    paths: &[String],
) -> Result<(), BranchSwitchError> {
    if paths.is_empty() {
        return Ok(());
    }
    // Check if inside a Git checkout before running `git add`.
    let probe = git.run(repo_root, &["rev-parse", "--git-dir"], None, true)?;
    if !probe.success {
        return Ok(());
    }
    let mut args = Vec::with_capacity(paths.len() + 2);
    args.push("add");
    args.push("--");
    for path in paths {
        args.push(path.as_str());
    }
    let out = git.run(repo_root, &args, None, false)?;
    if !out.success {
        return Err(git_error(
            BranchSwitchErrorCode::MergeConflict,
            MERGE_CONFLICT_MESSAGE,
        ));
    }
    Ok(())
}

fn rebuild_conflict_resolution_outcome(
    ctx: &mut SkyGitHostContext<'_>,
    staged_paths: &[String],
    forced_state: Option<(StarId, StarState)>,
) -> Result<(MergeConflictResolutionOutcome, GenerationIdentity), BranchSwitchError> {
    let branch =
        read_current_branch_name(ctx.git, ctx.repo_root).unwrap_or_else(|_| "HEAD".to_owned());
    let head_oid = read_head_oid(ctx.git, ctx.repo_root).unwrap_or_default();
    let unmerged = read_unmerged_paths(ctx.git, ctx.repo_root).unwrap_or_default();
    let cause = SkyEventCause {
        kind: SkyEventCauseKind::GitArrival,
        paths: staged_paths.to_vec(),
    };
    let rebuilt = rebuild_index_isolating_invalid_stars(
        ctx.index,
        ctx.repo_root,
        &branch,
        &head_oid,
        &cause,
        &unmerged,
        &HashMap::new(),
        &[],
    )
    .map_err(map_index_error)?;

    let mut star_states: Vec<(StarId, StarState)> = Vec::new();
    let mut seen = HashSet::new();
    for id in &rebuilt.accepted_stars {
        if seen.insert(id.clone()) {
            let state = read_star_state_in_branch(ctx.index, &branch, id)
                .map_err(map_index_error)?
                .unwrap_or(StarState::Verified);
            star_states.push((id.clone(), state));
        }
    }
    for id in &rebuilt.quarantined_stars {
        if seen.insert(id.clone()) {
            star_states.push((id.clone(), StarState::Quarantined));
        }
    }
    if let Some((forced_id, forced_st)) = forced_state {
        if let Some((_, existing)) = star_states.iter_mut().find(|(id, _)| id == &forced_id) {
            *existing = forced_st;
        } else {
            star_states.push((forced_id, forced_st));
        }
    }

    Ok((
        MergeConflictResolutionOutcome {
            isolated_stars: rebuilt.quarantined_stars,
            remaining_searchable_stars: rebuilt.accepted_stars,
            star_states,
        },
        rebuilt.generation,
    ))
}

/// Proposes a fresh canonical Star ID absent from `observatory/.sky/stars/` without
/// rebuilding the index or writing to disk (`4-Q112`, `BS-R11`).
pub fn propose_unused_star_id(repo_root: &Path, duplicate_id: &StarId) -> StarId {
    generate_unused_star_id(repo_root, duplicate_id)
}

fn generate_unused_star_id(repo_root: &Path, duplicate_id: &StarId) -> StarId {
    loop {
        let candidate = issue_star_id();
        if &candidate != duplicate_id
            && !repo_root.join(star_metadata_repo_path(&candidate)).exists()
        {
            return candidate;
        }
    }
}
