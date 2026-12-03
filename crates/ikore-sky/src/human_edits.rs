//! Observatory human edits contract (`HE-R01`–`HE-R13`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use ikore_text_policy::agent_output_language::validate_english_prose;
use ikore_text_policy::secret_redactor::detect_secret_spans;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::coordinates::{CoordinateSpec, StarState};
use crate::index::EmbeddingProvider;
use crate::observatory::{
    ConstellationId, ObservatoryError, ObservatoryErrorCode, SectionRevisionBase, StarAuthor,
    StarId, StarMetadataRecord, StarRevisionBase, checkout_guard,
    collect_constellation_markdown_paths, compute_star_base_internal, default_observatory_config,
    ensure_no_symlinks_under_observatory, ensure_sky_stars_dir_safe, format_markdown_code_span,
    is_lower_sha256_hex, load_star_metadata_records, parse_and_validate_constellation,
    parse_constellation_frontmatter, read_valid_manifest_only, render_star_metadata_file,
    scan_constellation_for_human_edit, scan_star_callout_spans,
    write_constellation_and_metadata_with_rollback, write_file_atomically,
};

/// Classification of an observed local change (`HE-R01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalRevisionClassification {
    HostPublicationEcho,
    DuplicateHashIgnored,
    HumanLocalEdit,
    GitHeadChangeOrConflict,
}

/// Grace timer decision for human edit validation (`HE-R02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GracePeriodDecision {
    pub should_validate_now: bool,
    pub next_validate_at_seconds: Option<u64>,
}

/// Actions presented on a human edit notification (`HE-R05`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanEditActionButton {
    OpenFile,
    FixWithCompanion,
    Revert,
    Open,
}

/// Human-readable notification emitted for invalid edits in a Constellation (`HE-R04`, `HE-R05`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEditNotification {
    pub constellation_path: String,
    pub affected_stars: Vec<StarId>,
    pub plain_english_summary: String,
    pub include_first_time_orientation_card: bool,
    pub actions: Vec<HumanEditActionButton>,
    pub editor_error_lines: Vec<u32>,
    pub persistent_red_banner: bool,
    pub auto_opened_file: bool,
}

/// Sanitized payload passed to `"Fix with Companion"` (`HE-R06`, `HE-R10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionFixContext {
    pub star_id: StarId,
    pub last_valid_markdown: String,
    pub sanitized_edit: Option<String>,
    pub diagnostic: String,
    pub rule_reminder_only: bool,
    pub send_blocked_for_secret: bool,
}

/// Observable UI lifecycle event recorded before and during Observatory editing (`HE-R12`, `4h`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditorLifecycleEvent {
    NoticeShown(String),
    EditStarted(String),
}

/// Collaborator trait observing editor session notice ordering (`HE-R12`, `4h`).
pub trait EditorLifecycleObserver {
    fn on_event(&mut self, event: EditorLifecycleEvent);
}

/// Outcome of reverting an invalid human edit (`HE-R07`, `HE-R08`, `HE-R10`, `HE-R11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevertOutcome {
    pub local_preservation_path: Option<PathBuf>,
    pub star_state: StarState,
    pub banner_message: Option<String>,
}

/// Result of processing a local human edit after the grace period (`HE-R03`, `HE-R04`, `HE-R08`, `HE-R09`, `HE-R13`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEditOutcome {
    pub accepted_stars: Vec<StarId>,
    pub quarantined_stars: Vec<StarId>,
    pub searchable_sibling_stars: Vec<StarId>,
    pub retired_stars: Vec<StarId>,
    pub reembedded_stars: Vec<StarId>,
    pub updated_section_base: Option<SectionRevisionBase>,
    pub distinct_failure_count: u32,
    pub notification: Option<HumanEditNotification>,
}

/// Error codes specific to human edit actions (`HE-R03`, `HE-R06`, `HE-R10`, `HE-R11`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanEditErrorCode {
    EnglishRequired,
    UnknownStar,
    HumanEditChanged,
    PreservationBlocked,
    ValidBaseUnavailable,
    StarSecret,
    ObservatoryIoError,
}

/// Structured human edit error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEditError {
    pub code: HumanEditErrorCode,
    pub message: String,
}

/// Provisional human edit parameters (`HE` table, `C37`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEditsConfig {
    pub quiet_seconds: u64,
    pub revert_after_failures: u32,
}

/// Returns provisional default human edit parameters (`C37`).
pub fn default_human_edits_config() -> HumanEditsConfig {
    HumanEditsConfig {
        quiet_seconds: 30,
        revert_after_failures: 2,
    }
}

/// Returns the fixed upfront English instruction shown before the first edit (`HE-R12`, `4h`).
pub fn initial_english_notice() -> String {
    todo!("sky:4h")
}

/// Opens an Observatory editor session, showing [`initial_english_notice`] before the first edit (`HE-R12`, `4h`).
pub fn open_observatory_editor_session(
    _constellation_path: &str,
    _first_edit_for_user: bool,
    _observer: &mut dyn EditorLifecycleObserver,
) {
    todo!("sky:4h")
}

/// Classifies a local file change event by HEAD, content hash, and publication receipt (`HE-R01`).
pub fn classify_local_revision(
    same_head: bool,
    matches_host_receipt: bool,
    already_seen_hash: bool,
    has_conflict_markers: bool,
) -> LocalRevisionClassification {
    if !same_head || has_conflict_markers {
        LocalRevisionClassification::GitHeadChangeOrConflict
    } else if matches_host_receipt {
        LocalRevisionClassification::HostPublicationEcho
    } else if already_seen_hash {
        LocalRevisionClassification::DuplicateHashIgnored
    } else {
        LocalRevisionClassification::HumanLocalEdit
    }
}

/// Evaluates the quiet grace period or immediate flush on switching to another file (`HE-R02`).
pub fn evaluate_grace_period(
    last_edit_at_seconds: u64,
    now_seconds: u64,
    switched_to_other_file: bool,
    config: &HumanEditsConfig,
) -> GracePeriodDecision {
    let deadline = last_edit_at_seconds.saturating_add(config.quiet_seconds);
    if switched_to_other_file || now_seconds >= deadline {
        GracePeriodDecision {
            should_validate_now: true,
            next_validate_at_seconds: None,
        }
    } else {
        GracePeriodDecision {
            should_validate_now: false,
            next_validate_at_seconds: Some(deadline),
        }
    }
}

/// Validates and processes a human edit to a Constellation, isolating only invalid Stars and invoking `embedder` only for modified Stars (`HE-R03`, `HE-R04`, `HE-R08`, `HE-R09`, `HE-R13`).
pub fn process_human_edit(
    checkout_root: &Path,
    constellation_path: &str,
    previous_distinct_failures: u32,
    config: &HumanEditsConfig,
    embedder: &mut dyn EmbeddingProvider,
) -> Result<HumanEditOutcome, HumanEditError> {
    let lock = checkout_guard(checkout_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    read_valid_manifest_only(checkout_root).map_err(map_observatory_error_for_he)?;
    let observatory_dir = checkout_root.join("observatory");
    ensure_no_symlinks_under_observatory(&observatory_dir, constellation_path)
        .map_err(map_observatory_error_for_he)?;
    ensure_sky_stars_dir_safe(&observatory_dir).map_err(map_observatory_error_for_he)?;

    let note_path = observatory_dir.join(constellation_path);
    let original_note_bytes = read_note_bytes(&note_path)?;
    let raw_text = std::str::from_utf8(&original_note_bytes).map_err(|_| {
        human_edit_error(
            HumanEditErrorCode::ValidBaseUnavailable,
            "The last valid revision is unavailable.",
        )
    })?;

    // HE-R10: protect secrets before preparing any output or updating any projection.
    if text_contains_or_fails_secret_check(raw_text) {
        return Err(human_edit_error(
            HumanEditErrorCode::StarSecret,
            "Star contains protected content.",
        ));
    }

    let existing_metadata =
        load_star_metadata_records(&observatory_dir).map_err(map_observatory_error_for_he)?;
    let mut retired_ids: HashSet<StarId> = HashSet::new();
    let mut live_meta_by_id: HashMap<StarId, StarMetadataRecord> = HashMap::new();
    for record in existing_metadata {
        match &record {
            StarMetadataRecord::Tombstone { star_id, .. } => {
                retired_ids.insert(star_id.clone());
            }
            StarMetadataRecord::Live { star_id, .. } => {
                live_meta_by_id.insert(star_id.clone(), record);
            }
        }
    }

    let mut known_constellations = Vec::new();
    collect_constellation_markdown_paths(&observatory_dir, "", &mut known_constellations)
        .map_err(map_observatory_error_for_he)?;
    known_constellations.sort();

    let obs_config = default_observatory_config();
    let scan = scan_constellation_for_human_edit(
        checkout_root,
        raw_text,
        &known_constellations,
        &obs_config,
    )
    .map_err(map_observatory_error_for_he)?;

    if let Some(ref hn_err) = scan.human_notes_error {
        match hn_err.code {
            ObservatoryErrorCode::StarSecret | ObservatoryErrorCode::SanitizationFailed => {
                return Err(human_edit_error(
                    HumanEditErrorCode::StarSecret,
                    "Star contains protected content.",
                ));
            }
            ObservatoryErrorCode::EnglishRequired => {
                return Err(human_edit_error(
                    HumanEditErrorCode::EnglishRequired,
                    "Observatory content must be in English.",
                ));
            }
            _ => {}
        }
    }
    for err in &scan.section_errors {
        match err.code {
            ObservatoryErrorCode::StarSecret | ObservatoryErrorCode::SanitizationFailed => {
                return Err(human_edit_error(
                    HumanEditErrorCode::StarSecret,
                    "Star contains protected content.",
                ));
            }
            ObservatoryErrorCode::EnglishRequired => {
                return Err(human_edit_error(
                    HumanEditErrorCode::EnglishRequired,
                    "Observatory content must be in English.",
                ));
            }
            _ => {}
        }
    }

    for star_val in &scan.stars {
        for err in &star_val.errors {
            if matches!(
                err.code,
                ObservatoryErrorCode::StarSecret | ObservatoryErrorCode::SanitizationFailed
            ) {
                return Err(human_edit_error(
                    HumanEditErrorCode::StarSecret,
                    "Star contains protected content.",
                ));
            }
        }
        for err in &star_val.errors {
            if err.code == ObservatoryErrorCode::EnglishRequired {
                return Err(human_edit_error(
                    HumanEditErrorCode::EnglishRequired,
                    "Observatory content must be in English.",
                ));
            }
        }
    }

    let state_key = constellation_state_key(checkout_root, constellation_path);
    let registry = human_edit_registry();
    let mut locked_registry = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let had_state = locked_registry.contains_key(&state_key);
    let state = locked_registry
        .entry(state_key)
        .or_insert_with(|| ConstellationEditState::new(scan.frontmatter.id.clone()));

    // Verify all present Star IDs are known published Stars (HE-R03).
    let mut present_star_ids: HashSet<StarId> = HashSet::new();
    for star_val in &scan.stars {
        let Some(ref id) = star_val.star_id else {
            return Err(human_edit_error(
                HumanEditErrorCode::UnknownStar,
                "Unknown star reference.",
            ));
        };
        if retired_ids.contains(id) {
            return Err(human_edit_error(
                HumanEditErrorCode::UnknownStar,
                "Unknown star reference.",
            ));
        }
        let known_published =
            state.last_valid_stars.contains_key(id) || live_meta_by_id.contains_key(id);
        if !known_published {
            return Err(human_edit_error(
                HumanEditErrorCode::UnknownStar,
                "Unknown star reference.",
            ));
        }
        present_star_ids.insert(id.clone());
    }

    if !scan.structural_errors.is_empty() {
        let searchable_sibling_stars: Vec<StarId> =
            state.last_valid_stars.keys().cloned().collect();
        return Ok(HumanEditOutcome {
            accepted_stars: Vec::new(),
            quarantined_stars: Vec::new(),
            searchable_sibling_stars,
            retired_stars: Vec::new(),
            reembedded_stars: Vec::new(),
            updated_section_base: None,
            distinct_failure_count: previous_distinct_failures,
            notification: None,
        });
    }

    let stars_dir = observatory_dir.join(".sky").join("stars");

    // HE-R09: detect human Star deletions against last valid observed state and write tombstones.
    let mut retired_stars: Vec<StarId> = Vec::new();
    let mut tombstone_writes: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    if had_state {
        let deleted_ids: Vec<StarId> = state
            .last_valid_stars
            .keys()
            .filter(|id| !present_star_ids.contains(*id))
            .cloned()
            .collect();
        for del_id in deleted_ids {
            let meta_path = stars_dir.join(format!("{}.md", del_id.0));
            let content = render_star_metadata_file(&StarMetadataRecord::Tombstone {
                star_id: del_id.clone(),
                constellation_id: scan.frontmatter.id.clone(),
            });
            tombstone_writes.push((meta_path, content.into_bytes()));
            retired_stars.push(del_id);
        }
    }

    // Evaluate each present Star independently (HE-R03, HE-R04, HE-R08).
    let mut accepted_stars: Vec<StarId> = Vec::new();
    let mut quarantined_stars: Vec<StarId> = Vec::new();
    let mut searchable_sibling_stars: Vec<StarId> = Vec::new();
    let mut reembedded_stars: Vec<StarId> = Vec::new();
    let mut embed_inputs: Vec<String> = Vec::new();
    let mut meta_updates: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let mut valid_snapshot_updates: Vec<(StarId, ValidStarSnapshot)> = Vec::new();
    let mut auto_revert_targets: Vec<(StarId, usize, usize, u32, String)> = Vec::new();
    let mut max_distinct_failures: u32 = 0;

    for star_val in &scan.stars {
        let Some(ref star_id) = star_val.star_id else {
            continue;
        };

        if star_val.errors.is_empty()
            && let Some(ref star) = star_val.parsed_star
        {
            let star_state = match star.primary_coordinate {
                Some(CoordinateSpec::Pending) => StarState::Pending,
                _ => StarState::Verified,
            };
            let prev_base = state
                .last_valid_stars
                .get(star_id)
                .map(|snap| &snap.base)
                .or_else(|| {
                    live_meta_by_id.get(star_id).and_then(|rec| match rec {
                        StarMetadataRecord::Live { base, .. } => Some(base),
                        StarMetadataRecord::Tombstone { .. } => None,
                    })
                });

            if prev_base != Some(&star.base) {
                embed_inputs.push(format!(
                    "{}\n{}\n{}",
                    scan.frontmatter.title, star.heading, star.text
                ));
                let origin_pulse = live_meta_by_id.get(star_id).and_then(|rec| match rec {
                    StarMetadataRecord::Live { origin_pulse, .. } => origin_pulse.clone(),
                    StarMetadataRecord::Tombstone { .. } => None,
                });
                let meta_path = stars_dir.join(format!("{}.md", star_id.0));
                let rendered_meta = render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: star_id.clone(),
                    constellation_id: scan.frontmatter.id.clone(),
                    base: star.base.clone(),
                    author: StarAuthor::Human,
                    origin_pulse,
                    last_pulse: None,
                });
                meta_updates.push((meta_path, rendered_meta.into_bytes()));
                accepted_stars.push(star_id.clone());
                reembedded_stars.push(star_id.clone());
            } else {
                searchable_sibling_stars.push(star_id.clone());
                if !had_state {
                    accepted_stars.push(star_id.clone());
                }
            }

            valid_snapshot_updates.push((
                star_id.clone(),
                ValidStarSnapshot {
                    raw_callout: star_val.raw_callout.clone(),
                    base: star.base.clone(),
                    star_state,
                },
            ));
        } else {
            let callout_hash = sha256_hex(star_val.raw_callout.as_bytes());
            let tracker = state.star_incidents.entry(star_id.clone()).or_default();
            while tracker.distinct_callout_hashes.len() < previous_distinct_failures as usize {
                let slot = tracker.distinct_callout_hashes.len();
                tracker
                    .distinct_callout_hashes
                    .push(format!("prior-incident-slot-{slot}"));
            }
            if !tracker.distinct_callout_hashes.contains(&callout_hash) {
                tracker.distinct_callout_hashes.push(callout_hash);
            }
            let failures = tracker.distinct_callout_hashes.len() as u32;
            max_distinct_failures = max_distinct_failures.max(failures);

            if failures >= config.revert_after_failures
                && state.last_valid_stars.contains_key(star_id)
                && is_admissible_for_human_notes(&star_val.raw_callout)
            {
                auto_revert_targets.push((
                    star_id.clone(),
                    star_val.start_byte,
                    star_val.end_byte,
                    star_val.start_line,
                    star_val.raw_callout.clone(),
                ));
            } else {
                quarantined_stars.push(star_id.clone());
            }
        }
    }

    if !embed_inputs.is_empty() {
        embedder.embed_batch(&embed_inputs, "0").map_err(|_| {
            human_edit_error(
                HumanEditErrorCode::ObservatoryIoError,
                OBSERVATORY_IO_ERROR_MESSAGE,
            )
        })?;
    }

    // Write tombstones and live metadata updates atomically with rollback on I/O failure (4-Q15).
    let mut all_meta_writes = tombstone_writes;
    all_meta_writes.extend(meta_updates);
    if !all_meta_writes.is_empty() {
        fs::create_dir_all(&stars_dir).map_err(|_| observatory_io_he_error())?;
        write_metadata_batch_with_rollback(&all_meta_writes)?;
    }

    // Apply auto-revert for any Star that hit `config.revert_after_failures` (HE-R08 / HE-R07).
    let mut notification: Option<HumanEditNotification> = None;
    if !auto_revert_targets.is_empty() {
        let mut working_doc = raw_text.replace("\r\n", "\n");
        // Apply callout replacements from highest byte offset to lowest so earlier offsets stay valid.
        auto_revert_targets.sort_by_key(|a| std::cmp::Reverse(a.1));
        let mut affected_ids: Vec<StarId> = Vec::with_capacity(auto_revert_targets.len());
        let mut error_lines: Vec<u32> = Vec::with_capacity(auto_revert_targets.len());
        let mut entries_to_append: Vec<String> = Vec::with_capacity(auto_revert_targets.len());

        for (star_id, start_byte, end_byte, start_line, edited_callout) in &auto_revert_targets {
            if let Some(valid_snap) = state.last_valid_stars.get(star_id) {
                let mut replaced = String::with_capacity(working_doc.len());
                replaced.push_str(&working_doc[..*start_byte]);
                replaced.push_str(&valid_snap.raw_callout);
                replaced.push_str(&working_doc[*end_byte..]);
                working_doc = replaced;
                entries_to_append.push(build_human_notes_preservation_entry(
                    star_id,
                    edited_callout,
                ));
                affected_ids.push(star_id.clone());
                error_lines.push(*start_line);
            }
        }
        entries_to_append.reverse();
        affected_ids.reverse();
        error_lines.reverse();

        for entry in &entries_to_append {
            working_doc = append_entry_to_human_notes(&working_doc, entry);
        }

        write_file_atomically(&note_path, working_doc.as_bytes())
            .map_err(map_observatory_error_for_he)?;

        for id in &affected_ids {
            state.star_incidents.remove(id);
        }

        notification = Some(HumanEditNotification {
            constellation_path: constellation_path.to_owned(),
            affected_stars: affected_ids,
            plain_english_summary: "Your edit was preserved in Human notes.".to_owned(),
            include_first_time_orientation_card: false,
            actions: vec![HumanEditActionButton::Open],
            editor_error_lines: error_lines,
            persistent_red_banner: true,
            auto_opened_file: false,
        });
    }

    // Commit in-memory state updates only after disk writes succeed.
    for del_id in &retired_stars {
        state.last_valid_stars.remove(del_id);
        state.star_incidents.remove(del_id);
    }
    for (star_id, snap) in valid_snapshot_updates {
        state.star_incidents.remove(&star_id);
        state.last_valid_stars.insert(star_id, snap);
    }

    // HE-R13: detect required section intro prose updates without mutating unchanged Stars.
    let mut updated_section_base: Option<SectionRevisionBase> = None;
    if !had_state {
        state.last_valid_section_bases = scan.section_bases;
    } else if quarantined_stars.is_empty() && scan.section_errors.is_empty() {
        for (heading, new_base) in &scan.section_bases {
            if state.last_valid_section_bases.get(heading) != Some(new_base) {
                if updated_section_base.is_none() {
                    updated_section_base = Some(new_base.clone());
                }
                state
                    .last_valid_section_bases
                    .insert(heading.clone(), new_base.clone());
            }
        }
    }

    Ok(HumanEditOutcome {
        accepted_stars,
        quarantined_stars,
        searchable_sibling_stars,
        retired_stars,
        reembedded_stars,
        updated_section_base,
        distinct_failure_count: max_distinct_failures,
        notification,
    })
}

/// Builds the plain-English UI notification and first-time orientation card (`HE-R05`, `4h`).
pub fn build_human_edit_notification(
    _constellation_path: &str,
    _affected_stars: &[StarId],
    _error_codes: &[&str],
    _first_incident_for_project_and_user: bool,
    _second_failure_auto_reverted: bool,
) -> HumanEditNotification {
    todo!("sky:4h")
}

/// Prepares the sanitized `"Fix with Companion"` context, applying `HE-R10` secret protection first (`HE-R06`, `HE-R10`).
pub fn prepare_companion_fix_context(
    star_id: &StarId,
    last_valid_markdown: &str,
    edited_markdown: &str,
    error_code: HumanEditErrorCode,
) -> Result<CompanionFixContext, HumanEditError> {
    let edited_has_secret = error_code == HumanEditErrorCode::StarSecret
        || text_contains_or_fails_secret_check(edited_markdown);
    let last_valid_has_secret = text_contains_or_fails_secret_check(last_valid_markdown);

    if edited_has_secret || last_valid_has_secret {
        return Ok(CompanionFixContext {
            star_id: star_id.clone(),
            last_valid_markdown: if last_valid_has_secret {
                String::new()
            } else {
                last_valid_markdown.to_owned()
            },
            sanitized_edit: None,
            diagnostic: "Star contains protected content. Remove the credential in the local file."
                .to_owned(),
            rule_reminder_only: false,
            send_blocked_for_secret: true,
        });
    }

    if error_code == HumanEditErrorCode::EnglishRequired
        || validate_english_prose("edited star", edited_markdown).is_err()
    {
        return Ok(CompanionFixContext {
            star_id: star_id.clone(),
            last_valid_markdown: last_valid_markdown.to_owned(),
            sanitized_edit: None,
            diagnostic: "Write all Observatory documentation in English, including Human notes."
                .to_owned(),
            rule_reminder_only: true,
            send_blocked_for_secret: false,
        });
    }

    Ok(CompanionFixContext {
        star_id: star_id.clone(),
        last_valid_markdown: last_valid_markdown.to_owned(),
        sanitized_edit: Some(edited_markdown.to_owned()),
        diagnostic: "Review the Star format and apply the suggested fix when ready.".to_owned(),
        rule_reminder_only: false,
        send_blocked_for_secret: false,
    })
}

/// Applies a Companion suggestion only on explicit human `Apply`, checking current revision (`HE-R06`, `HE-R11`).
pub fn apply_companion_fix(
    checkout_root: &Path,
    constellation_path: &str,
    star_id: &StarId,
    expected_edit_hash: &str,
    current_edit_hash: &str,
    proposed_markdown: &str,
) -> Result<StarRevisionBase, HumanEditError> {
    if expected_edit_hash != current_edit_hash {
        return Err(human_edit_error(
            HumanEditErrorCode::HumanEditChanged,
            "The file changed. Review the latest edit.",
        ));
    }

    if text_contains_or_fails_secret_check(proposed_markdown) {
        return Err(human_edit_error(
            HumanEditErrorCode::StarSecret,
            "Star contains protected content.",
        ));
    }
    if validate_english_prose("proposed star", proposed_markdown).is_err() {
        return Err(human_edit_error(
            HumanEditErrorCode::EnglishRequired,
            "Observatory content must be in English.",
        ));
    }

    let lock = checkout_guard(checkout_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    read_valid_manifest_only(checkout_root).map_err(map_observatory_error_for_he)?;
    let observatory_dir = checkout_root.join("observatory");
    ensure_no_symlinks_under_observatory(&observatory_dir, constellation_path)
        .map_err(map_observatory_error_for_he)?;
    ensure_sky_stars_dir_safe(&observatory_dir).map_err(map_observatory_error_for_he)?;

    let note_path = observatory_dir.join(constellation_path);
    let original_note_bytes = read_note_bytes(&note_path)?;
    if is_lower_sha256_hex(expected_edit_hash)
        && sha256_hex(&original_note_bytes) != expected_edit_hash
    {
        return Err(human_edit_error(
            HumanEditErrorCode::HumanEditChanged,
            "The file changed. Review the latest edit.",
        ));
    }

    let raw_text = std::str::from_utf8(&original_note_bytes).map_err(|_| {
        human_edit_error(
            HumanEditErrorCode::ValidBaseUnavailable,
            "The last valid revision is unavailable.",
        )
    })?;
    let (frontmatter, _body) =
        parse_constellation_frontmatter(raw_text).map_err(map_observatory_error_for_he)?;
    let normalized_doc = raw_text.replace("\r\n", "\n");
    let spans = scan_star_callout_spans(&normalized_doc, &frontmatter.id)
        .map_err(map_observatory_error_for_he)?;
    let Some(target_span) = spans.iter().find(|s| &s.star_id == star_id) else {
        return Err(human_edit_error(
            HumanEditErrorCode::UnknownStar,
            "Unknown star reference.",
        ));
    };

    let normalized_proposed = proposed_markdown.replace("\r\n", "\n");
    let trimmed_proposed = normalized_proposed.trim_end_matches('\n');
    let mut updated_doc = String::with_capacity(normalized_doc.len() + trimmed_proposed.len());
    updated_doc.push_str(&normalized_doc[..target_span.start_byte]);
    updated_doc.push_str(trimmed_proposed);
    updated_doc.push_str(&normalized_doc[target_span.end_byte..]);

    let mut known_constellations = Vec::new();
    collect_constellation_markdown_paths(&observatory_dir, "", &mut known_constellations)
        .map_err(map_observatory_error_for_he)?;
    known_constellations.sort();
    let validated = parse_and_validate_constellation(
        checkout_root,
        constellation_path,
        &updated_doc,
        &known_constellations,
        &default_observatory_config(),
    )
    .map_err(|errs| {
        errs.into_iter()
            .next()
            .map(map_observatory_error_for_he)
            .unwrap_or_else(|| {
                human_edit_error(
                    HumanEditErrorCode::ValidBaseUnavailable,
                    "The last valid revision is unavailable.",
                )
            })
    })?;

    let Some(updated_star) = validated.stars.iter().find(|s| &s.id == star_id) else {
        return Err(human_edit_error(
            HumanEditErrorCode::UnknownStar,
            "Unknown star reference.",
        ));
    };

    let existing_metadata =
        load_star_metadata_records(&observatory_dir).map_err(map_observatory_error_for_he)?;
    let origin_pulse = existing_metadata.iter().find_map(|rec| match rec {
        StarMetadataRecord::Live {
            star_id: id,
            origin_pulse,
            ..
        } if id == star_id => origin_pulse.clone(),
        _ => None,
    });

    let new_base =
        compute_star_base_internal(trimmed_proposed, &frontmatter.id, &target_span.heading_path);
    let stars_dir = observatory_dir.join(".sky").join("stars");
    fs::create_dir_all(&stars_dir).map_err(|_| observatory_io_he_error())?;
    let meta_path = stars_dir.join(format!("{}.md", star_id.0));
    let rendered_meta = render_star_metadata_file(&StarMetadataRecord::Live {
        star_id: star_id.clone(),
        constellation_id: frontmatter.id.clone(),
        base: new_base.clone(),
        author: StarAuthor::Human,
        origin_pulse,
        last_pulse: None,
    });

    write_constellation_and_metadata_with_rollback(
        &note_path,
        &original_note_bytes,
        updated_doc.as_bytes(),
        &[(meta_path, rendered_meta.into_bytes())],
    )
    .map_err(map_observatory_error_for_he)?;

    let star_state = match updated_star.primary_coordinate {
        Some(CoordinateSpec::Pending) => StarState::Pending,
        _ => StarState::Verified,
    };
    let state_key = constellation_state_key(checkout_root, constellation_path);
    let registry = human_edit_registry();
    let mut locked_registry = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let state = locked_registry
        .entry(state_key)
        .or_insert_with(|| ConstellationEditState::new(frontmatter.id));
    state.star_incidents.remove(star_id);
    state.last_valid_stars.insert(
        star_id.clone(),
        ValidStarSnapshot {
            raw_callout: trimmed_proposed.to_owned(),
            base: new_base.clone(),
            star_state,
        },
    );

    Ok(new_base)
}

/// Reverts an invalid Star preserving safe English edits in `## Human notes` and writing the
/// out-of-Git local copy under `local_preservation_dir`, or blocks preservation (`HE-R07`, `HE-R10`, `HE-R11`).
pub fn revert_human_edit(
    checkout_root: &Path,
    local_preservation_dir: &Path,
    constellation_path: &str,
    star_id: &StarId,
    incident_revision_hash: &str,
    valid_base_available: bool,
) -> Result<RevertOutcome, HumanEditError> {
    if !valid_base_available {
        return Err(human_edit_error(
            HumanEditErrorCode::ValidBaseUnavailable,
            "The last valid revision is unavailable.",
        ));
    }

    let lock = checkout_guard(checkout_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let state_key = constellation_state_key(checkout_root, constellation_path);
    let replay_key = (star_id.clone(), incident_revision_hash.to_owned());

    let valid_snap = {
        let registry = human_edit_registry();
        let locked_registry = registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(state) = locked_registry.get(&state_key) else {
            return Err(human_edit_error(
                HumanEditErrorCode::ValidBaseUnavailable,
                "The last valid revision is unavailable.",
            ));
        };
        if let Some(cached) = state.reverted_incidents.get(&replay_key) {
            return Ok(cached.clone());
        }
        state
            .last_valid_stars
            .get(star_id)
            .cloned()
            .ok_or_else(|| {
                human_edit_error(
                    HumanEditErrorCode::ValidBaseUnavailable,
                    "The last valid revision is unavailable.",
                )
            })?
    };

    read_valid_manifest_only(checkout_root).map_err(map_observatory_error_for_he)?;
    let observatory_dir = checkout_root.join("observatory");
    ensure_no_symlinks_under_observatory(&observatory_dir, constellation_path)
        .map_err(map_observatory_error_for_he)?;

    let note_path = observatory_dir.join(constellation_path);
    let current_note_bytes = read_note_bytes(&note_path)?;
    if is_lower_sha256_hex(incident_revision_hash)
        && sha256_hex(&current_note_bytes) != incident_revision_hash
    {
        return Err(human_edit_error(
            HumanEditErrorCode::HumanEditChanged,
            "The file changed. Review the latest edit.",
        ));
    }

    let raw_text = std::str::from_utf8(&current_note_bytes).map_err(|_| {
        human_edit_error(
            HumanEditErrorCode::ValidBaseUnavailable,
            "The last valid revision is unavailable.",
        )
    })?;
    let (frontmatter, _body) =
        parse_constellation_frontmatter(raw_text).map_err(map_observatory_error_for_he)?;
    let normalized_doc = raw_text.replace("\r\n", "\n");
    let spans = scan_star_callout_spans(&normalized_doc, &frontmatter.id)
        .map_err(map_observatory_error_for_he)?;
    let Some(current_span) = spans.iter().find(|s| &s.star_id == star_id) else {
        return Err(human_edit_error(
            HumanEditErrorCode::UnknownStar,
            "Unknown star reference.",
        ));
    };

    let edited_callout = &normalized_doc[current_span.start_byte..current_span.end_byte];
    if !is_admissible_for_human_notes(edited_callout) {
        return Err(human_edit_error(
            HumanEditErrorCode::PreservationBlocked,
            "The original edit cannot be preserved in Human notes.",
        ));
    }

    let preservation_entry = build_human_notes_preservation_entry(star_id, edited_callout);
    let mut restored_doc =
        String::with_capacity(normalized_doc.len() + preservation_entry.len() + 32);
    restored_doc.push_str(&normalized_doc[..current_span.start_byte]);
    restored_doc.push_str(&valid_snap.raw_callout);
    restored_doc.push_str(&normalized_doc[current_span.end_byte..]);
    let final_doc = append_entry_to_human_notes(&restored_doc, &preservation_entry);

    fs::create_dir_all(local_preservation_dir).map_err(|_| observatory_io_he_error())?;
    let preserve_name = format!(
        "{}-{}.md",
        star_id.0,
        sanitize_token_for_filename(incident_revision_hash)
    );
    let preserve_path = local_preservation_dir.join(preserve_name);
    let preserve_existed = preserve_path.exists();

    write_file_atomically(&preserve_path, format!("{preservation_entry}\n").as_bytes())
        .map_err(map_observatory_error_for_he)?;

    if let Err(err) = write_file_atomically(&note_path, final_doc.as_bytes()) {
        if !preserve_existed {
            let _ = fs::remove_file(&preserve_path);
        }
        return Err(map_observatory_error_for_he(err));
    }

    let outcome = RevertOutcome {
        local_preservation_path: Some(preserve_path),
        star_state: valid_snap.star_state,
        banner_message: Some("Your edit was preserved in Human notes.".to_owned()),
    };

    let registry = human_edit_registry();
    let mut locked_registry = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(state) = locked_registry.get_mut(&state_key) {
        state.star_incidents.remove(star_id);
        state.reverted_incidents.insert(replay_key, outcome.clone());
    }

    Ok(outcome)
}

/// Reconciles pending unresolved human edits before a pulsation touches the same Constellation (`HE-R08`, `HE-R10`).
pub fn reconcile_before_pulsation(
    checkout_root: &Path,
    constellation_path: &str,
    pulsation_uses_constellation: bool,
) -> Result<Option<RevertOutcome>, HumanEditError> {
    if !pulsation_uses_constellation {
        return Ok(None);
    }

    let lock = checkout_guard(checkout_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let state_key = constellation_state_key(checkout_root, constellation_path);
    let last_valid_stars = {
        let registry = human_edit_registry();
        let locked_registry = registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(state) = locked_registry.get(&state_key) else {
            return Ok(None);
        };
        state.last_valid_stars.clone()
    };

    read_valid_manifest_only(checkout_root).map_err(map_observatory_error_for_he)?;
    let observatory_dir = checkout_root.join("observatory");
    ensure_no_symlinks_under_observatory(&observatory_dir, constellation_path)
        .map_err(map_observatory_error_for_he)?;

    let note_path = observatory_dir.join(constellation_path);
    let current_note_bytes = read_note_bytes(&note_path)?;
    let raw_text = std::str::from_utf8(&current_note_bytes).map_err(|_| {
        human_edit_error(
            HumanEditErrorCode::ValidBaseUnavailable,
            "The last valid revision is unavailable.",
        )
    })?;

    if text_contains_or_fails_secret_check(raw_text) {
        return Err(human_edit_error(
            HumanEditErrorCode::PreservationBlocked,
            "The original edit cannot be preserved in Human notes.",
        ));
    }

    let mut known_constellations = Vec::new();
    collect_constellation_markdown_paths(&observatory_dir, "", &mut known_constellations)
        .map_err(map_observatory_error_for_he)?;
    known_constellations.sort();

    let scan = scan_constellation_for_human_edit(
        checkout_root,
        raw_text,
        &known_constellations,
        &default_observatory_config(),
    )
    .map_err(map_observatory_error_for_he)?;

    let mut invalid_targets: Vec<(StarId, usize, usize, String, ValidStarSnapshot)> = Vec::new();
    for star_val in &scan.stars {
        if !star_val.errors.is_empty()
            && let Some(ref star_id) = star_val.star_id
            && let Some(valid_snap) = last_valid_stars.get(star_id)
        {
            if !is_admissible_for_human_notes(&star_val.raw_callout) {
                return Err(human_edit_error(
                    HumanEditErrorCode::PreservationBlocked,
                    "The original edit cannot be preserved in Human notes.",
                ));
            }
            invalid_targets.push((
                star_id.clone(),
                star_val.start_byte,
                star_val.end_byte,
                star_val.raw_callout.clone(),
                valid_snap.clone(),
            ));
        }
    }

    if invalid_targets.is_empty() {
        return Ok(None);
    }

    let mut working_doc = raw_text.replace("\r\n", "\n");
    invalid_targets.sort_by_key(|a| std::cmp::Reverse(a.1));
    let mut entries = Vec::with_capacity(invalid_targets.len());
    let mut primary_state = StarState::Verified;

    for (star_id, start_byte, end_byte, edited_callout, valid_snap) in &invalid_targets {
        let mut next = String::with_capacity(working_doc.len());
        next.push_str(&working_doc[..*start_byte]);
        next.push_str(&valid_snap.raw_callout);
        next.push_str(&working_doc[*end_byte..]);
        working_doc = next;
        entries.push(build_human_notes_preservation_entry(
            star_id,
            edited_callout,
        ));
        primary_state = valid_snap.star_state;
    }
    entries.reverse();
    for entry in &entries {
        working_doc = append_entry_to_human_notes(&working_doc, entry);
    }

    write_file_atomically(&note_path, working_doc.as_bytes())
        .map_err(map_observatory_error_for_he)?;

    let registry = human_edit_registry();
    let mut locked_registry = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(state) = locked_registry.get_mut(&state_key) {
        for (star_id, _, _, _, _) in &invalid_targets {
            state.star_incidents.remove(star_id);
        }
    }

    Ok(Some(RevertOutcome {
        local_preservation_path: None,
        star_state: primary_state,
        banner_message: Some("Your edit was preserved in Human notes.".to_owned()),
    }))
}

const OBSERVATORY_IO_ERROR_MESSAGE: &str = "The Observatory could not be read or written.";

#[derive(Debug, Clone)]
struct ValidStarSnapshot {
    raw_callout: String,
    base: StarRevisionBase,
    star_state: StarState,
}

#[derive(Debug, Default)]
struct StarIncidentState {
    distinct_callout_hashes: Vec<String>,
}

struct ConstellationEditState {
    _constellation_id: ConstellationId,
    last_valid_stars: BTreeMap<StarId, ValidStarSnapshot>,
    last_valid_section_bases: BTreeMap<String, SectionRevisionBase>,
    star_incidents: HashMap<StarId, StarIncidentState>,
    reverted_incidents: HashMap<(StarId, String), RevertOutcome>,
}

impl ConstellationEditState {
    fn new(constellation_id: ConstellationId) -> Self {
        Self {
            _constellation_id: constellation_id,
            last_valid_stars: BTreeMap::new(),
            last_valid_section_bases: BTreeMap::new(),
            star_incidents: HashMap::new(),
            reverted_incidents: HashMap::new(),
        }
    }
}

fn human_edit_registry() -> &'static Mutex<HashMap<(PathBuf, String), ConstellationEditState>> {
    static REGISTRY: OnceLock<Mutex<HashMap<(PathBuf, String), ConstellationEditState>>> =
        OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn constellation_state_key(checkout_root: &Path, constellation_path: &str) -> (PathBuf, String) {
    let root_key = fs::canonicalize(checkout_root).unwrap_or_else(|_| checkout_root.to_path_buf());
    (root_key, constellation_path.replace('\\', "/"))
}

fn human_edit_error(code: HumanEditErrorCode, message: &str) -> HumanEditError {
    HumanEditError {
        code,
        message: message.to_owned(),
    }
}

fn observatory_io_he_error() -> HumanEditError {
    human_edit_error(
        HumanEditErrorCode::ObservatoryIoError,
        OBSERVATORY_IO_ERROR_MESSAGE,
    )
}

fn map_observatory_error_for_he(err: ObservatoryError) -> HumanEditError {
    match err.code {
        ObservatoryErrorCode::ObservatoryIoError => observatory_io_he_error(),
        ObservatoryErrorCode::EnglishRequired => human_edit_error(
            HumanEditErrorCode::EnglishRequired,
            "Observatory content must be in English.",
        ),
        ObservatoryErrorCode::StarSecret | ObservatoryErrorCode::SanitizationFailed => {
            human_edit_error(
                HumanEditErrorCode::StarSecret,
                "Star contains protected content.",
            )
        }
        ObservatoryErrorCode::UnknownStar | ObservatoryErrorCode::RetiredStar => {
            human_edit_error(HumanEditErrorCode::UnknownStar, "Unknown star reference.")
        }
        _ => human_edit_error(
            HumanEditErrorCode::ValidBaseUnavailable,
            "The last valid revision is unavailable.",
        ),
    }
}

fn read_note_bytes(note_path: &Path) -> Result<Vec<u8>, HumanEditError> {
    match fs::read(note_path) {
        Ok(bytes) => Ok(bytes),
        Err(err) if err.kind() == ErrorKind::NotFound => Err(human_edit_error(
            HumanEditErrorCode::ValidBaseUnavailable,
            "The last valid revision is unavailable.",
        )),
        Err(_) => Err(observatory_io_he_error()),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    ikore_text_policy::lower_hex(&digest)
}

fn text_contains_or_fails_secret_check(text: &str) -> bool {
    match detect_secret_spans(text) {
        Ok(spans) => !spans.is_empty(),
        Err(_) => true,
    }
}

fn is_admissible_for_human_notes(edited_callout: &str) -> bool {
    if text_contains_or_fails_secret_check(edited_callout) {
        return false;
    }
    validate_english_prose("human edit preservation", edited_callout).is_ok()
}

fn odd_backtick_fence_longer_than(content: &str) -> String {
    let mut max_run = 0_usize;
    let mut cur = 0_usize;
    for &b in content.as_bytes() {
        if b == b'`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let mut fence_len = (max_run + 1).max(3);
    if fence_len.is_multiple_of(2) {
        fence_len += 1;
    }
    "`".repeat(fence_len)
}

fn build_human_notes_preservation_entry(star_id: &StarId, edited_callout: &str) -> String {
    let fence = odd_backtick_fence_longer_than(edited_callout);
    let star_span = format_markdown_code_span(&star_id.0);
    let clean_callout = edited_callout.trim_end_matches('\n');
    format!("Preserved edit for {star_span}:\n\n{fence}markdown\n{clean_callout}\n{fence}")
}

fn append_entry_to_human_notes(normalized_doc: &str, entry: &str) -> String {
    let trimmed = normalized_doc.trim_end_matches('\n');
    if trimmed.contains("\n## Human notes") {
        format!("{trimmed}\n\n{entry}\n")
    } else {
        format!("{trimmed}\n\n## Human notes\n\n{entry}\n")
    }
}

fn sanitize_token_for_filename(token: &str) -> String {
    let cleaned: String = token
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(32)
        .collect();
    if cleaned.is_empty() {
        "rev".to_owned()
    } else {
        cleaned
    }
}

fn write_metadata_batch_with_rollback(writes: &[(PathBuf, Vec<u8>)]) -> Result<(), HumanEditError> {
    let mut backups: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::with_capacity(writes.len());
    for (path, _) in writes {
        let prev = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(_) => return Err(observatory_io_he_error()),
        };
        backups.push((path.clone(), prev));
    }

    for (written_count, (path, bytes)) in writes.iter().enumerate() {
        if write_file_atomically(path, bytes).is_err() {
            for (rb_path, prev_opt) in backups.iter().take(written_count) {
                match prev_opt {
                    Some(prev_bytes) => {
                        let _ = write_file_atomically(rb_path, prev_bytes);
                    }
                    None => {
                        let _ = fs::remove_file(rb_path);
                    }
                }
            }
            return Err(observatory_io_he_error());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        HumanEditErrorCode, apply_companion_fix, default_human_edits_config, process_human_edit,
        reconcile_before_pulsation, revert_human_edit, sha256_hex,
    };
    use crate::index::{EmbeddingProvider, IndexError};
    use crate::observatory::{
        ConstellationId, StarAuthor, StarId, StarMetadataRecord, compute_star_base,
        render_star_metadata_file,
    };
    use std::fs;
    use std::path::Path;

    struct DummyEmbedder {
        calls: usize,
    }

    impl EmbeddingProvider for DummyEmbedder {
        fn embed_batch(
            &mut self,
            inputs: &[String],
            _keep_alive: &str,
        ) -> Result<Vec<Vec<f32>>, IndexError> {
            self.calls += 1;
            Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
        }

        fn check_model_digest(&mut self) -> Result<String, IndexError> {
            Ok("dummy-digest".to_owned())
        }
    }

    fn seed_single_star_checkout(root: &Path) -> (ConstellationId, StarId, String) {
        let obs = root.join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let callout = "\
> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior
> Shipping is added to the subtotal.
> coordinates: pending";
        let note = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nCalculates totals.\n\n## Stars\n\n{}\n\n## Human notes\n\nReview surcharges.\n",
            con_id.0, callout
        );
        fs::write(obs.join("billing/order.md"), &note).unwrap();

        let base = compute_star_base(callout, &con_id, "Stars");
        fs::write(
            obs.join(format!(".sky/stars/{}.md", star_id.0)),
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: star_id.clone(),
                constellation_id: con_id.clone(),
                base,
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_01".to_owned()),
                last_pulse: Some("pulse_01".to_owned()),
            }),
        )
        .unwrap();

        let mut embedder = DummyEmbedder { calls: 0 };
        process_human_edit(
            root,
            "billing/order.md",
            0,
            &default_human_edits_config(),
            &mut embedder,
        )
        .unwrap();

        (con_id, star_id, note)
    }

    #[test]
    fn human_edit_io_error_preserves_disk_bytes_on_revert_apply_and_process() {
        let checkout = tempfile::tempdir().unwrap();
        let preserve_dir = tempfile::tempdir().unwrap();
        let (_con_id, star_id, valid_note) = seed_single_star_checkout(checkout.path());
        let note_path = checkout.path().join("observatory/billing/order.md");
        let meta_path = checkout
            .path()
            .join(format!("observatory/.sky/stars/{}.md", star_id.0));

        // 1. Write an invalid English edit, lock `order.md` read-only, and verify
        // both `revert_human_edit` and `apply_companion_fix` return `observatory_io_error`
        // leaving disk bytes intact and leaving zero orphan files in `preserve_dir`.
        let broken_note = valid_note.replace(
            "Shipping is added to the subtotal.",
            "Broken edit lacking punctuation",
        );
        fs::write(&note_path, &broken_note).unwrap();
        let broken_bytes = fs::read(&note_path).unwrap();
        let broken_hash = sha256_hex(&broken_bytes);

        let orig_note_perms = fs::metadata(&note_path).unwrap().permissions();
        let mut ro_note_perms = orig_note_perms.clone();
        ro_note_perms.set_readonly(true);
        fs::set_permissions(&note_path, ro_note_perms).unwrap();

        let revert_err = revert_human_edit(
            checkout.path(),
            preserve_dir.path(),
            "billing/order.md",
            &star_id,
            &broken_hash,
            true,
        )
        .unwrap_err();
        assert_eq!(revert_err.code, HumanEditErrorCode::ObservatoryIoError);
        assert_eq!(
            revert_err.message,
            "The Observatory could not be read or written."
        );
        assert_eq!(fs::read(&note_path).unwrap(), broken_bytes);
        assert_eq!(fs::read_dir(preserve_dir.path()).unwrap().count(), 0);

        let meta_before_apply = fs::read(&meta_path).unwrap();
        let apply_err = apply_companion_fix(
            checkout.path(),
            "billing/order.md",
            &star_id,
            &broken_hash,
            &broken_hash,
            "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior\n> Fixed shipping rule.\n> coordinates: pending",
        )
        .unwrap_err();
        assert_eq!(apply_err.code, HumanEditErrorCode::ObservatoryIoError);
        assert_eq!(fs::read(&note_path).unwrap(), broken_bytes);
        assert_eq!(fs::read(&meta_path).unwrap(), meta_before_apply);

        fs::set_permissions(&note_path, orig_note_perms).unwrap();

        // 2. Write a valid English edit to `order.md`, set `.sky/stars/<id>.md` read-only,
        // and verify `process_human_edit` returns `observatory_io_error` leaving metadata untouched.
        let edited_valid = valid_note.replace(
            "Shipping is added to the subtotal.",
            "Shipping and handling are added to the subtotal.",
        );
        fs::write(&note_path, &edited_valid).unwrap();

        let orig_meta_perms = fs::metadata(&meta_path).unwrap().permissions();
        let mut ro_meta_perms = orig_meta_perms.clone();
        ro_meta_perms.set_readonly(true);
        fs::set_permissions(&meta_path, ro_meta_perms).unwrap();

        let mut embedder = DummyEmbedder { calls: 0 };
        let proc_err = process_human_edit(
            checkout.path(),
            "billing/order.md",
            0,
            &default_human_edits_config(),
            &mut embedder,
        )
        .unwrap_err();
        assert_eq!(proc_err.code, HumanEditErrorCode::ObservatoryIoError);
        assert_eq!(
            proc_err.message,
            "The Observatory could not be read or written."
        );
        assert_eq!(fs::read(&meta_path).unwrap(), meta_before_apply);

        fs::set_permissions(&meta_path, orig_meta_perms).unwrap();
    }

    #[test]
    fn human_edit_rejects_invented_id_deduplicates_identical_autosaves_and_reconciles_pulsation() {
        let checkout = tempfile::tempdir().unwrap();
        let (_con_id, star_id, valid_note) = seed_single_star_checkout(checkout.path());
        let note_path = checkout.path().join("observatory/billing/order.md");
        let cfg = default_human_edits_config();
        let mut embedder = DummyEmbedder { calls: 0 };

        // Invented Star ID inserted manually must fail with UnknownStar.
        let invented_note = valid_note.replace(
            "## Human notes",
            "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R99 · behavior\n> Invented star.\n> coordinates: pending\n\n## Human notes",
        );
        fs::write(&note_path, &invented_note).unwrap();
        let inv_err =
            process_human_edit(checkout.path(), "billing/order.md", 0, &cfg, &mut embedder)
                .unwrap_err();
        assert_eq!(inv_err.code, HumanEditErrorCode::UnknownStar);

        // Two identical invalid autosaves count as a single distinct failure.
        let broken_note = valid_note.replace(
            "Shipping is added to the subtotal.",
            "Unfinished edit without dot",
        );
        fs::write(&note_path, &broken_note).unwrap();
        let first = process_human_edit(checkout.path(), "billing/order.md", 0, &cfg, &mut embedder)
            .unwrap();
        assert_eq!(first.distinct_failure_count, 1);
        assert_eq!(first.quarantined_stars, vec![star_id]);

        let duplicate =
            process_human_edit(checkout.path(), "billing/order.md", 0, &cfg, &mut embedder)
                .unwrap();
        assert_eq!(duplicate.distinct_failure_count, 1);
        assert!(duplicate.notification.is_none());

        // Relevant pulsation reconciles the admissible edit into ## Human notes.
        let reconciled = reconcile_before_pulsation(checkout.path(), "billing/order.md", true)
            .unwrap()
            .expect("relevant pulsation reverts open invalid edit");
        assert!(reconciled.banner_message.is_some());
        let disk_after = fs::read_to_string(&note_path).unwrap();
        assert!(disk_after.contains("Shipping is added to the subtotal."));
        assert!(disk_after.contains("Unfinished edit without dot"));

        // Secret edit blocks reconciliation before pulsation and keeps file bytes unchanged.
        let secret = format!("{}_{}_{}", "sk", "live", "0".repeat(24));
        let secret_note = valid_note.replace(
            "Shipping is added to the subtotal.",
            &format!("Leaked {secret}."),
        );
        fs::write(&note_path, &secret_note).unwrap();
        let blocked =
            reconcile_before_pulsation(checkout.path(), "billing/order.md", true).unwrap_err();
        assert_eq!(blocked.code, HumanEditErrorCode::PreservationBlocked);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), secret_note);
    }
}
