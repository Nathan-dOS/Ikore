//! Publication of prepared proposals under the short checkout guard (`ST-R08`, `ST-R14`–`ST-R16`,
//! `E11`, `1b-Q3`).
//!
//! Everything slow happens outside the guard: reading the notes, applying the prepared items in
//! memory, `F1`–`F5` and the `OF` rules, and the embedding inputs. Inside the guard the
//! publisher only checks that every note still holds the bytes it read and writes through an
//! atomic rename (one note) or the recovery journal (a stage). A changed note releases the guard
//! and the whole plan is computed again, at most twice.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::host::SkyToolHost;
use super::proposals::{
    TargetNote, find_target, observatory_tool_error, prepared_notes, target_text, upsert_mutation,
};
use super::{
    AtomicFileRenamer, ExecutionId, PreparedProposal, ProposeConstellationRequest, ProposeStarItem,
    PublicationPhaseEvent, PublicationProbe, ToolErrorCode, ToolErrorEnvelope,
};
use crate::coordinates::{
    CoordinateSpec, CoordinatesEventSink, default_coordinates_config, validate_coordinate_f1_f5,
};
use crate::index::{build_constellation_embedding_input_from_markdown, pinned_embedding_model};
use crate::observatory::agent_stage::{
    NoteWrite, ObservatoryView, commit_staged_or_bootstrap_writes, notes_unchanged,
    plan_new_constellation, plan_section_prose, plan_star_deletion, plan_star_mutations,
    stage_stage_writes_outside_guard,
};
use crate::observatory::{
    EnsureConstellationInput, OBSERVATORY_DIR, ReplaceSectionProseInput, StarId, checkout_guard,
    default_observatory_config, is_root_observatory_path, parse_and_validate_constellation,
};

/// Retries after the first attempt when a note changed or a rename failed (`E11`).
pub const PUBLICATION_RETRIES: usize = 2;

/// Collects the `stars.quarantined` events `F8` raises; slice `4f` turns them into envelopes.
#[derive(Debug, Default)]
pub(crate) struct QuarantineEvents {
    pub(crate) quarantined: Vec<(StarId, String)>,
}

impl CoordinatesEventSink for QuarantineEvents {
    fn emit_user_alert(&mut self, _message: &str) {}

    fn emit_star_quarantined(&mut self, star_id: &StarId, execution_id: &str) {
        self.quarantined
            .push((star_id.clone(), execution_id.to_owned()));
    }
}

fn error(code: ToolErrorCode) -> ToolErrorEnvelope {
    ToolErrorEnvelope::of(code)
}

/// The note path inside `observatory/` of a checkout-relative path, or `invalid_proposal`.
fn note_path(checkout_relative: &str) -> Result<String, ToolErrorEnvelope> {
    let normalized = checkout_relative.replace('\\', "/");
    let inside = normalized
        .strip_prefix(&format!("{OBSERVATORY_DIR}/"))
        .filter(|_| is_root_observatory_path(&normalized))
        .ok_or_else(|| error(ToolErrorCode::InvalidProposal))?;
    Ok(inside.to_owned())
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, ToolErrorEnvelope> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(error(ToolErrorCode::IndexUnavailable)),
    }
}

/// `OF` rules on the whole note plus `F1`–`F5` on every concrete Coordinate that is new or
/// changed against the current note; unchanged Coordinates keep their state (`E11`, `CO-R15`).
fn validate_note(
    checkout_root: &Path,
    relative_path: &str,
    markdown: &str,
    current: Option<&[u8]>,
) -> Result<(), ToolErrorEnvelope> {
    let view =
        ObservatoryView::read(checkout_root).map_err(|failure| observatory_tool_error(&failure))?;
    let mut known: Vec<String> = view
        .notes()
        .iter()
        .map(|note| note.relative_path.clone())
        .collect();
    if !known.iter().any(|path| path == relative_path) {
        known.push(relative_path.to_owned());
    }
    known.sort();
    let config = default_observatory_config();
    let note =
        parse_and_validate_constellation(checkout_root, relative_path, markdown, &known, &config)
            .map_err(|_| error(ToolErrorCode::InvalidProposal))?;
    let unchanged: Vec<(StarId, CoordinateSpec)> = current
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .and_then(|text| {
            parse_and_validate_constellation(checkout_root, relative_path, text, &known, &config)
                .ok()
        })
        .map(|before| {
            before
                .stars
                .into_iter()
                .flat_map(|star| {
                    let id = star.id;
                    star.primary_coordinate
                        .into_iter()
                        .chain(star.also)
                        .map(move |spec| (id.clone(), spec))
                })
                .collect()
        })
        .unwrap_or_default();
    let coordinates = default_coordinates_config();
    for star in &note.stars {
        for spec in star.primary_coordinate.iter().chain(star.also.iter()) {
            if matches!(spec, CoordinateSpec::Concrete { .. })
                && !unchanged.contains(&(star.id.clone(), spec.clone()))
                && validate_coordinate_f1_f5(checkout_root, spec, &coordinates).is_err()
            {
                return Err(error(ToolErrorCode::InvalidProposal));
            }
        }
    }
    Ok(())
}

/// Embedding inputs of the note, computed outside the guard (`E7`, `E11`). With no provider the
/// vectors are left to the index reconciliation; the inputs are still projected and checked.
fn embedding_inputs(markdown: &str, project_id: &str) -> Result<(), ToolErrorEnvelope> {
    build_constellation_embedding_input_from_markdown(
        markdown,
        project_id,
        &pinned_embedding_model(),
        ikore_text_policy::secret_redactor::SANITIZATION_POLICY_VERSION,
    )
    .map(|_| ())
    .map_err(|_| error(ToolErrorCode::InvalidProposal))
}

fn temporary_sibling(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_default();
    name.push(format!(
        ".sky-{}.tmp",
        crate::observatory::issue_star_id().0
    ));
    target.with_file_name(name)
}

/// Publishes one prepared note through the short guard with the injected renamer (`E11`).
pub(crate) fn publish_note(
    checkout_root: &Path,
    execution_id: &ExecutionId,
    checkout_relative_path: &str,
    prepared_markdown: &str,
    probe: &mut dyn PublicationProbe,
    renamer: &mut dyn AtomicFileRenamer,
) -> Result<(), ToolErrorEnvelope> {
    let relative = note_path(checkout_relative_path)?;
    let target = checkout_root.join(OBSERVATORY_DIR).join(&relative);
    for _attempt in 0..=PUBLICATION_RETRIES {
        probe.record(PublicationPhaseEvent::Validate);
        let read = read_optional(&target)?;
        validate_note(checkout_root, &relative, prepared_markdown, read.as_deref())?;
        probe.record(PublicationPhaseEvent::Embed);
        embedding_inputs(prepared_markdown, &execution_id.0)?;

        let guard = checkout_guard(checkout_root);
        let locked = guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        probe.record(PublicationPhaseEvent::GuardAcquire);
        let unchanged = read_optional(&target)? == read;
        let published = unchanged && {
            let temporary = temporary_sibling(&target);
            fs::write(&temporary, prepared_markdown.as_bytes())
                .map_err(|_| error(ToolErrorCode::IndexUnavailable))?;
            probe.record(PublicationPhaseEvent::Rename);
            let renamed = renamer.atomic_rename(&temporary, &target).is_ok();
            if !renamed {
                let _ = fs::remove_file(&temporary);
            }
            renamed
        };
        probe.record(PublicationPhaseEvent::GuardRelease);
        drop(locked);
        if published {
            return Ok(());
        }
    }
    Err(error(ToolErrorCode::StarConflict))
}

/// What happened to each prepared key when the stage published (`ST-R08`, `ST-R14`–`ST-R16`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StagePublicationReport {
    pub published: Vec<String>,
    pub rejected: Vec<(String, ToolErrorCode)>,
    /// Notes written, as paths inside `observatory/`.
    pub notes: Vec<String>,
    /// All repository-relative paths written by this publication (`observatory/sky.toml` if
    /// initialized, `observatory/<note>`, and `observatory/.sky/stars/<id>.md`, `4-Q80`).
    pub published_paths: Vec<String>,
}

/// The planned writes of one attempt and the keys they carry.
#[derive(Default)]
struct StagePlan {
    writes: Vec<NoteWrite>,
    metadata: Vec<(StarId, Vec<u8>)>,
    report: StagePublicationReport,
}

fn plan_stage(
    host: &SkyToolHost,
    execution: &ExecutionId,
    checkout_root: &Path,
) -> Result<StagePlan, ToolErrorEnvelope> {
    let states = host.states();
    let view =
        ObservatoryView::read(checkout_root).map_err(|failure| observatory_tool_error(&failure))?;
    let pulse = states.pulse_of(execution)?;
    let prepared = states.prepared(execution)?;
    let prepared_targets = prepared_notes(host, execution)?;
    let mut plan = StagePlan::default();

    // 1. Structure: notes created by `ensure`, unless an equal note was published meanwhile.
    let mut texts: BTreeMap<String, (Option<Vec<u8>>, String)> = BTreeMap::new();
    let mut failed_notes: BTreeSet<String> = BTreeSet::new();
    for proposal in &prepared {
        let PreparedProposal::ProposeConstellation {
            key,
            request:
                ProposeConstellationRequest::Ensure {
                    path,
                    constellation_type,
                    title,
                    region,
                    ..
                },
            constellation,
            ..
        } = proposal
        else {
            continue;
        };
        match view.note_by_path(path) {
            Some(note)
                if note.id == *constellation
                    || (note.constellation_type == *constellation_type
                        && &note.region == region) =>
            {
                plan.report.published.push(key.clone());
            }
            Some(_) => {
                failed_notes.insert(path.clone());
                plan.report
                    .rejected
                    .push((key.clone(), ToolErrorCode::ConstellationConflict));
            }
            None => {
                let input = EnsureConstellationInput {
                    relative_path: path.clone(),
                    constellation_type: *constellation_type,
                    title: title.clone(),
                    region: region.clone(),
                };
                match plan_new_constellation(&input, constellation) {
                    Ok(text) => {
                        texts.insert(path.clone(), (None, text));
                        plan.report.published.push(key.clone());
                    }
                    Err(_) => {
                        failed_notes.insert(path.clone());
                        plan.report
                            .rejected
                            .push((key.clone(), ToolErrorCode::ConstellationConflict));
                    }
                }
            }
        }
    }

    let current = |target: &TargetNote,
                   texts: &mut BTreeMap<String, (Option<Vec<u8>>, String)>|
     -> Result<String, ToolErrorEnvelope> {
        if let Some((_, text)) = texts.get(&target.relative_path) {
            return Ok(text.clone());
        }
        let text =
            target_text(&view, target).map_err(|failure| observatory_tool_error(&failure))?;
        let original = view
            .read_note(&target.relative_path)
            .ok()
            .map(|(bytes, _)| bytes);
        texts.insert(target.relative_path.clone(), (original, text.clone()));
        Ok(text)
    };

    // 2. Dependent prose, then Stars, then deletions, note by note.
    for proposal in &prepared {
        let PreparedProposal::ProposeConstellation {
            key,
            request:
                ProposeConstellationRequest::SetProse {
                    constellation,
                    heading,
                    section_base,
                    text,
                    ..
                },
            ..
        } = proposal
        else {
            continue;
        };
        let Some(target) = find_target(&view, &prepared_targets, constellation) else {
            plan.report
                .rejected
                .push((key.clone(), ToolErrorCode::ConstellationConflict));
            continue;
        };
        if failed_notes.contains(&target.relative_path) {
            plan.report
                .rejected
                .push((key.clone(), ToolErrorCode::ConstellationConflict));
            continue;
        }
        let before = current(&target, &mut texts)?;
        match plan_section_prose(
            &before,
            &ReplaceSectionProseInput {
                constellation_id: constellation.clone(),
                heading: heading.clone(),
                section_base: section_base.clone(),
                new_text: text.clone(),
            },
        ) {
            Ok((after, _)) => {
                if let Some(entry) = texts.get_mut(&target.relative_path) {
                    entry.1 = after;
                }
                plan.report.published.push(key.clone());
            }
            Err(failure) => plan
                .report
                .rejected
                .push((key.clone(), observatory_tool_error(&failure).error.code)),
        }
    }

    let config = default_coordinates_config();
    for proposal in &prepared {
        let PreparedProposal::ProposeStars {
            key, item, star_id, ..
        } = proposal
        else {
            continue;
        };
        let constellation = match item {
            ProposeStarItem::Upsert { constellation, .. }
            | ProposeStarItem::Delete { constellation, .. } => constellation,
        };
        let Some(target) = find_target(&view, &prepared_targets, constellation) else {
            plan.report
                .rejected
                .push((key.clone(), ToolErrorCode::ConstellationConflict));
            continue;
        };
        if failed_notes.contains(&target.relative_path) {
            plan.report
                .rejected
                .push((key.clone(), ToolErrorCode::ConstellationConflict));
            continue;
        }
        let before = current(&target, &mut texts)?;
        let outcome = match item {
            ProposeStarItem::Upsert {
                coordinates,
                also,
                id,
                ..
            } => {
                let coordinates_ok = coordinates.iter().chain(also.iter()).all(|spec| {
                    !matches!(spec, CoordinateSpec::Concrete { .. })
                        || validate_coordinate_f1_f5(checkout_root, spec, &config).is_ok()
                });
                let mutation = upsert_mutation(&view, &prepared_targets, item, pulse.clone());
                match (coordinates_ok, mutation) {
                    (true, Some(mutation)) => {
                        let reserved = if id.is_some() {
                            Vec::new()
                        } else {
                            vec![Some(star_id.clone())]
                        };
                        let extra: Vec<String> = prepared_targets
                            .iter()
                            .map(|note| note.relative_path.clone())
                            .collect();
                        plan_star_mutations(
                            &view,
                            &target.relative_path,
                            &before,
                            std::slice::from_ref(&mutation),
                            &reserved,
                            &extra,
                        )
                        .map_err(|failure| observatory_tool_error(&failure).error.code)
                        .and_then(|planned| {
                            match planned.conflicts.first() {
                                Some(_) => Err(ToolErrorCode::StarConflict),
                                None => Ok((planned.text, planned.metadata)),
                            }
                        })
                    }
                    _ => Err(ToolErrorCode::InvalidProposal),
                }
            }
            ProposeStarItem::Delete { id, base, .. } => plan_star_deletion(&before, id, base)
                .map_err(|failure| observatory_tool_error(&failure).error.code),
        };
        match outcome {
            Ok((after, metadata)) => {
                if let Some(entry) = texts.get_mut(&target.relative_path) {
                    entry.1 = after;
                }
                plan.metadata.extend(metadata);
                plan.report.published.push(key.clone());
            }
            Err(code) => plan.report.rejected.push((key.clone(), code)),
        }
    }

    for (relative_path, (expected, text)) in texts {
        let changed = expected.as_deref() != Some(text.as_bytes());
        if changed {
            plan.report.notes.push(relative_path.clone());
            plan.writes.push(NoteWrite {
                relative_path,
                expected,
                bytes: text.into_bytes(),
            });
        }
    }
    Ok(plan)
}

/// Publishes the prepared proposals of a stage that ended (`ST-R08`, `ST-R14`–`ST-R16`, `E11`).
///
/// Structure goes before dependents; a failed structure rejects its dependents with
/// `constellation_conflict`; independent items still publish. The prepared state and the path
/// reservations of the step are released afterwards. The caller then publishes the index
/// delta of the written notes.
pub fn publish_prepared_stage(
    host: &SkyToolHost,
    execution: &ExecutionId,
    probe: &mut dyn PublicationProbe,
) -> Result<StagePublicationReport, ToolErrorEnvelope> {
    let project = host.states().project_of(execution)?;
    let binding = host.binding(&project)?;
    let checkout_root = binding.checkout_root().to_path_buf();
    for _attempt in 0..=PUBLICATION_RETRIES {
        probe.record(PublicationPhaseEvent::Validate);
        let plan = plan_stage(host, execution, &checkout_root)?;
        probe.record(PublicationPhaseEvent::Embed);
        for write in &plan.writes {
            let text = String::from_utf8_lossy(&write.bytes);
            embedding_inputs(&text, &project)?;
        }
        let mut paths = BTreeSet::new();
        for write in &plan.writes {
            paths.insert(format!("{OBSERVATORY_DIR}/{}", write.relative_path));
        }
        for (star_id, _) in &plan.metadata {
            paths.insert(format!("{OBSERVATORY_DIR}/.sky/stars/{}.md", star_id.0));
        }
        if !paths.is_empty()
            && !checkout_root
                .join(OBSERVATORY_DIR)
                .join("sky.toml")
                .exists()
        {
            paths.insert(format!("{OBSERVATORY_DIR}/sky.toml"));
        }
        probe.before_batch(&paths.into_iter().collect::<Vec<_>>())?;
        // E11: pre-stage fsynced temp files and Preparing journal OUTSIDE checkout_guard so the
        // guarded section only verifies unchanged bytes and performs atomic renames (p95 <= 50 ms).
        let staged = stage_stage_writes_outside_guard(&checkout_root, &plan.writes, &plan.metadata)
            .map_err(|failure| {
                probe.write_failure(&failure.message);
                observatory_tool_error(&failure)
            })?;
        let guard = checkout_guard(&checkout_root);
        let locked = guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        probe.record(PublicationPhaseEvent::GuardAcquire);
        let unchanged = notes_unchanged(&checkout_root, &plan.writes)
            .map_err(|failure| observatory_tool_error(&failure))?;
        if unchanged {
            let mut report = plan.report;
            if !plan.writes.is_empty() || !plan.metadata.is_empty() {
                let manifest_existed = checkout_root
                    .join(OBSERVATORY_DIR)
                    .join("sky.toml")
                    .exists();
                probe.record(PublicationPhaseEvent::Rename);
                let committed = commit_staged_or_bootstrap_writes(
                    &checkout_root,
                    &plan.writes,
                    &plan.metadata,
                    staged,
                );
                probe.record(PublicationPhaseEvent::GuardRelease);
                drop(locked);
                committed.map_err(|failure| {
                    probe.write_failure(&failure.message);
                    observatory_tool_error(&failure)
                })?;
                let mut repo_paths = BTreeSet::new();
                if !manifest_existed
                    && checkout_root
                        .join(OBSERVATORY_DIR)
                        .join("sky.toml")
                        .is_file()
                {
                    repo_paths.insert(format!("{OBSERVATORY_DIR}/sky.toml"));
                }
                for write in &plan.writes {
                    repo_paths.insert(format!("{OBSERVATORY_DIR}/{}", write.relative_path));
                }
                for (star_id, _) in &plan.metadata {
                    repo_paths.insert(format!("{OBSERVATORY_DIR}/.sky/stars/{}.md", star_id.0));
                }
                report.published_paths = repo_paths.into_iter().collect();
            } else {
                probe.record(PublicationPhaseEvent::GuardRelease);
                drop(locked);
            }
            finish_stage(host, execution, &project, &report);
            return Ok(report);
        }
        probe.record(PublicationPhaseEvent::GuardRelease);
        drop(locked);
    }
    Err(error(ToolErrorCode::StarConflict))
}

fn finish_stage(
    host: &SkyToolHost,
    execution: &ExecutionId,
    project: &str,
    report: &StagePublicationReport,
) {
    if let Ok(prepared) = host.states().prepared(execution) {
        for proposal in prepared {
            if let PreparedProposal::ProposeConstellation {
                request: ProposeConstellationRequest::Ensure { path, .. },
                ..
            } = &proposal
            {
                host.release_path(project, path);
            }
            let _ = host
                .states()
                .remove_prepared(execution, proposal.tool(), proposal.key());
        }
    }
    let _ = report;
    host.release_reservations(execution);
}

/// Drops the prepared proposals of a cancelled stage and frees its path reservations; nothing
/// becomes visible (`ST-R14`, `ST-R16`).
pub fn cancel_prepared_stage(host: &SkyToolHost, execution: &ExecutionId) {
    if let Ok(prepared) = host.states().prepared(execution) {
        for proposal in prepared {
            let _ = host
                .states()
                .remove_prepared(execution, proposal.tool(), proposal.key());
        }
    }
    host.release_reservations(execution);
}
