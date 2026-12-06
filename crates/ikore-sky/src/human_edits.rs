//! Observatory human edits contract (`HE-R01`–`HE-R13`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use ikore_text_policy::agent_output_language::validate_english_prose;
use ikore_text_policy::secret_redactor::{SANITIZATION_POLICY_VERSION, detect_secret_spans};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::coordinates::StarState;
use crate::index::{
    EmbeddingProvider, IndexErrorCode, build_star_embedding_input, pinned_embedding_model,
};
use crate::observatory::{
    ConstellationHumanEditScan, ConstellationId, ObservatoryError, ObservatoryErrorCode,
    RecoverableWrite, RecoveryOperationKind, RecoveryTarget, SectionRevisionBase, StarAuthor,
    StarId, StarMetadataRecord, StarRevisionBase, apply_line_ending, body_start_offset,
    canonical_path_sha256, check_bytes_no_secrets, checkout_guard,
    collect_constellation_markdown_paths, compute_star_base_internal, default_observatory_config,
    detect_line_ending, ensure_no_symlinks_under_observatory, ensure_sky_stars_dir_safe,
    execute_recoverable_writes, format_markdown_code_span, generate_canonical_ulid,
    is_lower_sha256_hex, load_star_metadata_records, next_raw_line,
    parse_constellation_frontmatter, read_valid_manifest_only, recover_pending_publications,
    render_star_metadata_file, scan_constellation_for_human_edit,
    scan_other_constellations_for_deletion_guard, scan_star_callout_spans,
    write_constellation_and_metadata_with_rollback,
};

mod coordinate_sources;

use coordinate_sources::HumanCoordinateSources;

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

/// Fixed upfront English instruction shown before the first Observatory edit (`HE-R12`, `4-Q96`).
pub const INITIAL_ENGLISH_NOTICE: &str =
    "Write all Observatory documentation in English, including Human notes.";

/// Short orientation card text shown on the first human-edit incident per project and user (`HE-R05`, `4-Q96`).
pub const FIRST_TIME_STAR_ORIENTATION_CARD: &str = "A Star is a short 1-3 sentence English note linked to a distinctive line of code. Keep its identifier intact, write in plain English, and let Ikore verify its coordinates.";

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
    InvalidCoordinates,
    FpForbiddenFile,
    FpShape,
    FpNotFound,
    FpNotUnique,
    SymbolNotFound,
    FpSecret,
    SanitizationFailed,
}

impl HumanEditErrorCode {
    /// Complete ordered list of every [`HumanEditErrorCode`] variant (`4-Q96`).
    pub const ALL: &'static [Self] = &[
        Self::EnglishRequired,
        Self::UnknownStar,
        Self::HumanEditChanged,
        Self::PreservationBlocked,
        Self::ValidBaseUnavailable,
        Self::StarSecret,
        Self::ObservatoryIoError,
        Self::InvalidCoordinates,
        Self::FpForbiddenFile,
        Self::FpShape,
        Self::FpNotFound,
        Self::FpNotUnique,
        Self::SymbolNotFound,
        Self::FpSecret,
        Self::SanitizationFailed,
    ];

    /// Stable `snake_case` wire representation of this error code.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EnglishRequired => "english_required",
            Self::UnknownStar => "unknown_star",
            Self::HumanEditChanged => "human_edit_changed",
            Self::PreservationBlocked => "preservation_blocked",
            Self::ValidBaseUnavailable => "valid_base_unavailable",
            Self::StarSecret => "star_secret",
            Self::ObservatoryIoError => "observatory_io_error",
            Self::InvalidCoordinates => "invalid_coordinates",
            Self::FpForbiddenFile => "fp_forbidden_file",
            Self::FpShape => "fp_shape",
            Self::FpNotFound => "fp_not_found",
            Self::FpNotUnique => "fp_not_unique",
            Self::SymbolNotFound => "symbol_not_found",
            Self::FpSecret => "fp_secret",
            Self::SanitizationFailed => "sanitization_failed",
        }
    }

    /// Single-catalog plain-English explanation for this error code (never shows the raw code, `4-Q96`).
    pub const fn plain_english_message(self) -> &'static str {
        match self {
            Self::EnglishRequired => INITIAL_ENGLISH_NOTICE,
            Self::UnknownStar => {
                "This Star uses an unrecognized or retired identifier. Only existing published Stars can be edited here."
            }
            Self::HumanEditChanged => {
                "The file changed before your action was applied. Review the latest edit and try again."
            }
            Self::PreservationBlocked => {
                "Your edit cannot be copied to Human notes because it violates language or secret rules. Edit the local file directly."
            }
            Self::ValidBaseUnavailable => {
                "The previous valid version of this Star is unavailable, so Ikore left your local file unchanged."
            }
            Self::StarSecret => {
                "This Star contains a credential or sensitive content. Remove the credential in the local file."
            }
            Self::ObservatoryIoError => {
                "Ikore could not read or write the Observatory file on disk."
            }
            Self::InvalidCoordinates => {
                "This Star's code link is incomplete or malformed. Check the file path, symbol, and anchor line."
            }
            Self::FpForbiddenFile => {
                "This Star points to a file outside the allowed repository source tree. Link it to a tracked source file instead."
            }
            Self::FpShape => {
                "The code line linking this Star does not meet the anchor rules. Choose a more distinctive single line of code."
            }
            Self::FpNotFound => {
                "The code line linking this Star could not be found in the target file. Update it to a current line from the code."
            }
            Self::FpNotUnique => {
                "The line that links this Star to the code appears more than once in the target file, so Ikore can't tell which one."
            }
            Self::SymbolNotFound => {
                "The code symbol referenced by this Star could not be found in the target file."
            }
            Self::FpSecret => {
                "The code line linking this Star looks like a credential or secret. Choose a non-sensitive line instead."
            }
            Self::SanitizationFailed => {
                "Ikore could not confirm that this edit is free of sensitive data. Edit the local file directly."
            }
        }
    }
}

/// Maps any Sky validation or human-edit error code into a plain-English sentence from the single catalog (`HE-R05`, `4-Q96`).
///
/// The returned sentence never contains the raw error code.
pub fn plain_english_for_error_code(code: &str) -> &'static str {
    match code.trim() {
        "english_required" => HumanEditErrorCode::EnglishRequired.plain_english_message(),
        "unknown_star" => HumanEditErrorCode::UnknownStar.plain_english_message(),
        "human_edit_changed" => HumanEditErrorCode::HumanEditChanged.plain_english_message(),
        "preservation_blocked" => HumanEditErrorCode::PreservationBlocked.plain_english_message(),
        "valid_base_unavailable" => {
            HumanEditErrorCode::ValidBaseUnavailable.plain_english_message()
        }
        "star_secret" => HumanEditErrorCode::StarSecret.plain_english_message(),
        "observatory_io_error" => HumanEditErrorCode::ObservatoryIoError.plain_english_message(),
        "invalid_coordinates" => HumanEditErrorCode::InvalidCoordinates.plain_english_message(),
        "fp_forbidden_file" => HumanEditErrorCode::FpForbiddenFile.plain_english_message(),
        "fp_shape" => HumanEditErrorCode::FpShape.plain_english_message(),
        "fp_not_found" => HumanEditErrorCode::FpNotFound.plain_english_message(),
        "fp_not_unique" => HumanEditErrorCode::FpNotUnique.plain_english_message(),
        "symbol_not_found" => HumanEditErrorCode::SymbolNotFound.plain_english_message(),
        "fp_secret" => HumanEditErrorCode::FpSecret.plain_english_message(),
        "sanitization_failed" => HumanEditErrorCode::SanitizationFailed.plain_english_message(),
        "invalid_constellation" => {
            "The Constellation header or layout is invalid. Check the frontmatter and section structure."
        }
        "missing_section" => "This Constellation is missing a required section heading.",
        "kind_not_allowed" => "A Star uses a kind that is not allowed in this Constellation type.",
        "invalid_star" => "A Star callout has an invalid header or structure.",
        "invalid_star_text" => {
            "A Star must contain one to three complete sentences within the allowed length."
        }
        "invalid_line_target" => {
            "A link from this Constellation points to a target note that does not exist."
        }
        "invalid_line_type" => "A link uses an unsupported relationship type.",
        "retired_star" => "This Star identifier was retired and cannot be reused.",
        "star_conflict" => "This Star changed before the update could be saved.",
        "unsupported_observatory_format" => {
            "This Observatory uses a format version that this version of Ikore does not support."
        }
        "constellation_conflict" => {
            "This Constellation changed on disk before the update could be saved."
        }
        "invalid_section_text" => {
            "The introductory text of a section violates the Observatory format rules."
        }
        "section_conflict" => "A section changed on disk before the update could be saved.",
        _ => "Part of this Constellation does not match the Observatory format rules.",
    }
}

/// Returns the short orientation card text explaining how a Star works (`HE-R05`, `4-Q96`).
pub fn first_time_orientation_card_text() -> &'static str {
    FIRST_TIME_STAR_ORIENTATION_CARD
}

/// Computes the canonical lowercase SHA-256 hex digest for a Constellation note's raw bytes.
pub fn note_content_sha256(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}

/// Diagnostic details for one invalid Star discovered while evaluating a local human edit (`4-Q97`, `4-Q100`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEditStarDiagnostic {
    pub star_id: StarId,
    pub start_line: u32,
    pub raw_callout: String,
    pub error_codes: Vec<String>,
    pub primary_error_code: HumanEditErrorCode,
    pub last_valid_markdown: Option<String>,
}

/// Structured host diagnostic summary for an edited Constellation (`4-Q97`, `4-Q100`).
///
/// Captures error codes (for [`build_human_edit_notification`]), 1-based linter highlight lines
/// (`editor_error_lines`), current note SHA-256 revision hash, and per-Star context for
/// `"Fix with Companion"` and `"Revert"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEditDiagnosticSummary {
    pub constellation_path: String,
    pub note_sha256: String,
    pub affected_stars: Vec<StarId>,
    pub error_codes: Vec<String>,
    pub editor_error_lines: Vec<u32>,
    pub star_diagnostics: Vec<HumanEditStarDiagnostic>,
}

fn observatory_error_code_str(code: ObservatoryErrorCode) -> &'static str {
    match code {
        ObservatoryErrorCode::InvalidConstellation => "invalid_constellation",
        ObservatoryErrorCode::MissingSection => "missing_section",
        ObservatoryErrorCode::KindNotAllowed => "kind_not_allowed",
        ObservatoryErrorCode::InvalidStar => "invalid_star",
        ObservatoryErrorCode::InvalidStarText => "invalid_star_text",
        ObservatoryErrorCode::EnglishRequired => "english_required",
        ObservatoryErrorCode::InvalidCoordinates => "invalid_coordinates",
        ObservatoryErrorCode::InvalidLineTarget => "invalid_line_target",
        ObservatoryErrorCode::InvalidLineType => "invalid_line_type",
        ObservatoryErrorCode::StarSecret => "star_secret",
        ObservatoryErrorCode::SanitizationFailed => "sanitization_failed",
        ObservatoryErrorCode::UnknownStar => "unknown_star",
        ObservatoryErrorCode::RetiredStar => "retired_star",
        ObservatoryErrorCode::StarConflict => "star_conflict",
        ObservatoryErrorCode::UnsupportedObservatoryFormat => "unsupported_observatory_format",
        ObservatoryErrorCode::ConstellationConflict => "constellation_conflict",
        ObservatoryErrorCode::InvalidSectionText => "invalid_section_text",
        ObservatoryErrorCode::SectionConflict => "section_conflict",
        ObservatoryErrorCode::ObservatoryIoError => "observatory_io_error",
    }
}

fn human_notes_heading_line(raw_doc: &str) -> u32 {
    for (idx, line) in raw_doc.lines().enumerate() {
        if let Some(rest) = line.strip_prefix("## ")
            && rest.trim_end_matches('#').trim() == "Human notes"
        {
            return (idx + 1) as u32;
        }
    }
    1
}

/// Computes non-mutating diagnostic details (error codes, 1-based editor error lines, and per-Star
/// callout context) for a Constellation after a human edit fails validation (`4-Q97`, `4-Q100`).
pub fn diagnose_constellation_human_edit(
    store: &HumanEditStore,
    project_id: &str,
    checkout_root: &Path,
    constellation_path: &str,
) -> Result<HumanEditDiagnosticSummary, HumanEditError> {
    let observatory_dir = prepare_human_edit_checkout(checkout_root, constellation_path, None)?;
    let note_path = observatory_dir.join(constellation_path);
    let bytes = read_note_bytes(&note_path)?;
    let note_sha256 = sha256_hex(&bytes);
    let raw_text = std::str::from_utf8(&bytes).map_err(|_| {
        human_edit_error(
            HumanEditErrorCode::ValidBaseUnavailable,
            "The last valid revision is unavailable.",
        )
    })?;

    let norm_path = normalize_constellation_path(constellation_path);
    let state_key = (project_id.to_owned(), norm_path.clone());
    let existing_state = store.constellations.get(&state_key);

    let mut affected_stars: Vec<StarId> = Vec::new();
    let mut error_codes: Vec<String> = Vec::new();
    let mut editor_error_lines: BTreeSet<u32> = BTreeSet::new();
    let mut star_diagnostics: Vec<HumanEditStarDiagnostic> = Vec::new();

    let push_code = |codes: &mut Vec<String>, code: &str| {
        if !codes.iter().any(|existing| existing == code) {
            codes.push(code.to_owned());
        }
    };

    if let Err(secret_err) = check_human_edit_text_safety(raw_text) {
        push_code(&mut error_codes, secret_err.code.as_str());
        // Locate secret lines without exposing any secret text.
        if let Ok(spans) = detect_secret_spans(raw_text) {
            for span in spans {
                let line = raw_text[..span.start_byte.min(raw_text.len())]
                    .bytes()
                    .filter(|&b| b == b'\n')
                    .count() as u32
                    + 1;
                editor_error_lines.insert(line);
            }
        }
        if editor_error_lines.is_empty() {
            editor_error_lines.insert(1);
        }
        if let Ok((fm, _)) = parse_constellation_frontmatter(raw_text)
            && let Ok(spans) = scan_star_callout_spans(raw_text, &fm.id)
        {
            for span in spans {
                let raw_callout = raw_text[span.start_byte..span.end_byte].to_owned();
                if text_contains_or_fails_secret_check(&raw_callout) {
                    if !affected_stars.contains(&span.star_id) {
                        affected_stars.push(span.star_id.clone());
                    }
                    let start_line = raw_text[..span.start_byte]
                        .bytes()
                        .filter(|&b| b == b'\n')
                        .count() as u32
                        + 1;
                    editor_error_lines.insert(start_line);
                    star_diagnostics.push(HumanEditStarDiagnostic {
                        star_id: span.star_id.clone(),
                        start_line,
                        raw_callout,
                        error_codes: vec![secret_err.code.as_str().to_owned()],
                        primary_error_code: secret_err.code,
                        last_valid_markdown: existing_state
                            .and_then(|s| s.last_valid_stars.get(&span.star_id))
                            .map(|snap| snap.raw_callout.clone()),
                    });
                }
            }
        }
        return Ok(HumanEditDiagnosticSummary {
            constellation_path: norm_path,
            note_sha256,
            affected_stars,
            error_codes,
            editor_error_lines: editor_error_lines.into_iter().collect(),
            star_diagnostics,
        });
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
    let scan = match scan_constellation_for_human_edit(
        checkout_root,
        raw_text,
        &known_constellations,
        &obs_config,
    ) {
        Ok(scan) => scan,
        Err(obs_err) => {
            push_code(&mut error_codes, observatory_error_code_str(obs_err.code));
            editor_error_lines.insert(1);
            return Ok(HumanEditDiagnosticSummary {
                constellation_path: norm_path,
                note_sha256,
                affected_stars,
                error_codes,
                editor_error_lines: editor_error_lines.into_iter().collect(),
                star_diagnostics,
            });
        }
    };

    if let Some(ref hn_err) = scan.human_notes_error {
        push_code(&mut error_codes, observatory_error_code_str(hn_err.code));
        editor_error_lines.insert(human_notes_heading_line(raw_text));
    }
    for err in &scan.section_errors {
        push_code(&mut error_codes, observatory_error_code_str(err.code));
        editor_error_lines.insert(1);
    }
    for err in &scan.structural_errors {
        push_code(&mut error_codes, observatory_error_code_str(err.code));
        editor_error_lines.insert(1);
    }

    let mut code = HumanCoordinateSources::new(checkout_root);

    for star_val in &scan.stars {
        let mut star_codes: Vec<String> = Vec::new();
        let mut primary_code: Option<HumanEditErrorCode> = None;

        match &star_val.star_id {
            None => {
                star_codes.push(HumanEditErrorCode::UnknownStar.as_str().to_owned());
                primary_code = Some(HumanEditErrorCode::UnknownStar);
            }
            Some(id) => {
                let known_published = existing_state
                    .is_some_and(|s| s.last_valid_stars.contains_key(id))
                    || live_meta_by_id.contains_key(id);
                if retired_ids.contains(id) || !known_published {
                    star_codes.push(HumanEditErrorCode::UnknownStar.as_str().to_owned());
                    primary_code = Some(HumanEditErrorCode::UnknownStar);
                }
            }
        }

        for err in &star_val.errors {
            let code_str = observatory_error_code_str(err.code);
            if !star_codes.iter().any(|c| c == code_str) {
                star_codes.push(code_str.to_owned());
            }
            if primary_code.is_none() {
                primary_code = Some(map_observatory_error_for_he(err.clone()).code);
            }
        }

        if star_val.errors.is_empty()
            && let Some(star) = &star_val.parsed_star
        {
            let prior = existing_state.and_then(|s| s.last_valid_stars.get(&star.id));
            let base = published_base(live_meta_by_id.get(&star.id), &scan.frontmatter.id);
            if let Err(coord_err) = code.star_state(star, prior, base) {
                let code_str = coord_err.code.as_str();
                if !star_codes.iter().any(|c| c == code_str) {
                    star_codes.push(code_str.to_owned());
                }
                primary_code.get_or_insert(coord_err.code);
            }
        }

        if !star_codes.is_empty() {
            for c in &star_codes {
                push_code(&mut error_codes, c);
            }
            editor_error_lines.insert(star_val.start_line.max(1));
            if let Some(ref star_id) = star_val.star_id {
                if !affected_stars.contains(star_id) {
                    affected_stars.push(star_id.clone());
                }
                star_diagnostics.push(HumanEditStarDiagnostic {
                    star_id: star_id.clone(),
                    start_line: star_val.start_line.max(1),
                    raw_callout: star_val.raw_callout.clone(),
                    error_codes: star_codes,
                    primary_error_code: primary_code
                        .unwrap_or(HumanEditErrorCode::InvalidCoordinates),
                    last_valid_markdown: existing_state
                        .and_then(|s| s.last_valid_stars.get(star_id))
                        .map(|snap| snap.raw_callout.clone()),
                });
            }
        }
    }

    Ok(HumanEditDiagnosticSummary {
        constellation_path: norm_path,
        note_sha256,
        affected_stars,
        error_codes,
        editor_error_lines: editor_error_lines.into_iter().collect(),
        star_diagnostics,
    })
}

/// Seeds `store` with the currently valid Stars and section bases parsed from `bytes` using
/// the same validation as [`sync_published_constellation_into_store`], without writing anything
/// to disk or changing Star authorship (`4-Q108`).
///
/// Invalid Stars in `bytes` are skipped while valid sibling Stars are stored in `last_valid_stars`.
/// Returns the number of valid Stars seeded.
pub fn seed_constellation_from_bytes(
    store: &mut HumanEditStore,
    project_id: &str,
    checkout_root: &Path,
    constellation_path: &str,
    bytes: &[u8],
) -> Result<usize, HumanEditError> {
    let observatory_dir = prepare_human_edit_checkout(checkout_root, constellation_path, None)?;
    let raw_text = std::str::from_utf8(bytes).map_err(|_| {
        human_edit_error(
            HumanEditErrorCode::ValidBaseUnavailable,
            "The last valid revision is unavailable.",
        )
    })?;
    check_human_edit_text_safety(raw_text)?;
    let existing_metadata =
        load_star_metadata_records(&observatory_dir).map_err(map_observatory_error_for_he)?;
    let mut live_meta_by_id: HashMap<StarId, StarMetadataRecord> = HashMap::new();
    for record in existing_metadata {
        if let StarMetadataRecord::Live { ref star_id, .. } = record {
            live_meta_by_id.insert(star_id.clone(), record);
        }
    }
    let norm_path = normalize_constellation_path(constellation_path);
    let mut known_constellations = Vec::new();
    collect_constellation_markdown_paths(&observatory_dir, "", &mut known_constellations)
        .map_err(map_observatory_error_for_he)?;
    if !known_constellations.contains(&norm_path) {
        known_constellations.push(norm_path.clone());
    }
    known_constellations.sort();

    let scan = scan_constellation_for_human_edit(
        checkout_root,
        raw_text,
        &known_constellations,
        &default_observatory_config(),
    )
    .map_err(map_observatory_error_for_he)?;
    if !scan.structural_errors.is_empty() {
        return Ok(0);
    }

    let mut code = HumanCoordinateSources::new(checkout_root);
    let state_key = (project_id.to_owned(), norm_path);
    let state = store
        .constellations
        .entry(state_key)
        .or_insert_with(|| ConstellationEditState::new(scan.frontmatter.id.clone()));
    state.constellation_id = scan.frontmatter.id.clone();

    let mut seeded = 0usize;
    for star_val in &scan.stars {
        if star_val.errors.is_empty()
            && let Some(star) = &star_val.parsed_star
            && live_meta_by_id.contains_key(&star.id)
        {
            let prior = state.last_valid_stars.get(&star.id);
            let base = published_base(live_meta_by_id.get(&star.id), &scan.frontmatter.id);
            if let Ok(star_state) = code.star_state(star, prior, base)
                && star_state != StarState::Quarantined
            {
                state.clear_active_incident(&star.id);
                state.last_valid_stars.insert(
                    star.id.clone(),
                    ValidStarSnapshot {
                        raw_callout: star_val.raw_callout.clone(),
                        base: star.base.clone(),
                        star_state,
                    },
                );
                seeded += 1;
            }
        }
    }
    if scan.section_errors.is_empty() {
        state.last_valid_section_bases = scan.section_bases;
    }
    Ok(seeded)
}

/// Seeds `store` with the currently valid Stars and section bases of a host-published Constellation
/// without writing anything to disk or changing Star authorship (`4-Q97`).
pub fn sync_published_constellation_into_store(
    store: &mut HumanEditStore,
    project_id: &str,
    checkout_root: &Path,
    constellation_path: &str,
) -> Result<(), HumanEditError> {
    let observatory_dir = prepare_human_edit_checkout(checkout_root, constellation_path, None)?;
    let note_path = observatory_dir.join(constellation_path);
    let bytes = read_note_bytes(&note_path)?;
    let _ = seed_constellation_from_bytes(
        store,
        project_id,
        checkout_root,
        constellation_path,
        &bytes,
    )?;
    Ok(())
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

/// Snapshot of the last valid observed revision of a Star (`HE-R03`, `HE-R07`, `4-Q19`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidStarSnapshot {
    pub raw_callout: String,
    pub base: StarRevisionBase,
    pub star_state: StarState,
}

/// Active incident tracking real distinct invalid revisions observed for one Star (`HE-R01`, `HE-R04`, `HE-R08`, `4-Q19`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarIncidentRecord {
    pub project_id: String,
    pub constellation_path: String,
    pub star_id: StarId,
    pub incident_id: String,
    pub observed_invalid_hashes: Vec<String>,
}

/// Proof of a completed human-edit revert used to validate idempotent replay (`HE-R07`, `HE-R11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevertReceipt {
    pub incident_revision_hash: String,
    pub post_revert_note_hash: String,
    pub outcome: RevertOutcome,
}

/// Serializable state of one Constellation inside a project's human-edit store (`4-Q19`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstellationEditSnapshot {
    pub project_id: String,
    pub constellation_path: String,
    pub constellation_id: ConstellationId,
    pub last_valid_stars: BTreeMap<StarId, ValidStarSnapshot>,
    pub last_valid_section_bases: BTreeMap<String, SectionRevisionBase>,
    pub active_incidents: Vec<StarIncidentRecord>,
    pub reverted_incidents: Vec<(StarId, RevertReceipt)>,
}

/// Serializable snapshot of all tracked human-edit state across projects (`4-Q19`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HumanEditStateSnapshot {
    pub constellations: Vec<ConstellationEditSnapshot>,
}

/// Host-owned state store tracking last valid Star snapshots, real invalid-revision incidents,
/// and completed revert receipts keyed by `(project_id, constellation_path, star_id, incident_id)` (`4-Q19`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HumanEditStore {
    constellations: BTreeMap<(String, String), ConstellationEditState>,
}

impl HumanEditStore {
    /// Creates an empty human-edit store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Exports a serializable snapshot of all tracked projects and Constellations.
    pub fn snapshot(&self) -> HumanEditStateSnapshot {
        let constellations = self
            .constellations
            .iter()
            .map(|((project_id, constellation_path), state)| {
                let mut active_incidents: Vec<StarIncidentRecord> =
                    state.incidents.values().cloned().collect();
                active_incidents.sort_by(|a, b| {
                    a.star_id
                        .cmp(&b.star_id)
                        .then_with(|| a.incident_id.cmp(&b.incident_id))
                });
                let reverted_incidents: Vec<(StarId, RevertReceipt)> = state
                    .reverted_incidents
                    .iter()
                    .map(|((star_id, _), receipt)| (star_id.clone(), receipt.clone()))
                    .collect();
                ConstellationEditSnapshot {
                    project_id: project_id.clone(),
                    constellation_path: constellation_path.clone(),
                    constellation_id: state.constellation_id.clone(),
                    last_valid_stars: state.last_valid_stars.clone(),
                    last_valid_section_bases: state.last_valid_section_bases.clone(),
                    active_incidents,
                    reverted_incidents,
                }
            })
            .collect();
        HumanEditStateSnapshot { constellations }
    }

    /// Restores a store from a previously serialized snapshot.
    pub fn from_snapshot(snapshot: HumanEditStateSnapshot) -> Self {
        let mut constellations = BTreeMap::new();
        for entry in snapshot.constellations {
            let norm_path = normalize_constellation_path(&entry.constellation_path);
            let mut active_incident_by_star = BTreeMap::new();
            let mut incidents = BTreeMap::new();
            for mut record in entry.active_incidents {
                record.project_id = entry.project_id.clone();
                record.constellation_path = norm_path.clone();
                active_incident_by_star.insert(record.star_id.clone(), record.incident_id.clone());
                incidents.insert((record.star_id.clone(), record.incident_id.clone()), record);
            }
            let mut reverted_incidents = BTreeMap::new();
            for (star_id, receipt) in entry.reverted_incidents {
                reverted_incidents
                    .insert((star_id, receipt.incident_revision_hash.clone()), receipt);
            }
            constellations.insert(
                (entry.project_id, norm_path),
                ConstellationEditState {
                    constellation_id: entry.constellation_id,
                    last_valid_stars: entry.last_valid_stars,
                    last_valid_section_bases: entry.last_valid_section_bases,
                    active_incident_by_star,
                    incidents,
                    reverted_incidents,
                },
            );
        }
        Self { constellations }
    }

    /// Returns the active incident for `(project_id, constellation_path, star_id)`, if any.
    pub fn active_incident(
        &self,
        project_id: &str,
        constellation_path: &str,
        star_id: &StarId,
    ) -> Option<&StarIncidentRecord> {
        let key = store_constellation_key(project_id, constellation_path);
        let state = self.constellations.get(&key)?;
        let incident_id = state.active_incident_by_star.get(star_id)?;
        state.incidents.get(&(star_id.clone(), incident_id.clone()))
    }

    /// Returns the completed revert receipt for `(project_id, constellation_path, star_id, incident_revision_hash)`, if any.
    pub fn revert_receipt(
        &self,
        project_id: &str,
        constellation_path: &str,
        star_id: &StarId,
        incident_revision_hash: &str,
    ) -> Option<&RevertReceipt> {
        let key = store_constellation_key(project_id, constellation_path);
        let state = self.constellations.get(&key)?;
        state
            .reverted_incidents
            .get(&(star_id.clone(), incident_revision_hash.to_owned()))
    }

    /// Returns the last valid Star snapshot for `(project_id, constellation_path, star_id)`, if any.
    pub fn last_valid_star(
        &self,
        project_id: &str,
        constellation_path: &str,
        star_id: &StarId,
    ) -> Option<&ValidStarSnapshot> {
        let key = store_constellation_key(project_id, constellation_path);
        self.constellations.get(&key)?.last_valid_stars.get(star_id)
    }

    /// Returns `true` when the store already holds state for `(project_id, constellation_path)` (`4-Q108`).
    pub fn has_constellation_state(&self, project_id: &str, constellation_path: &str) -> bool {
        let key = store_constellation_key(project_id, constellation_path);
        self.constellations.contains_key(&key)
    }

    /// Returns sorted Observatory-relative Constellation paths in `project_id` with at least one
    /// active human-edit incident waiting for response or pre-pulsation reconciliation (`4-Q107`).
    pub fn active_incident_constellations(&self, project_id: &str) -> Vec<String> {
        let mut paths: Vec<String> = self
            .constellations
            .iter()
            .filter(|((pid, _), state)| pid == project_id && !state.incidents.is_empty())
            .map(|((_, path), _)| path.clone())
            .collect();
        paths.sort();
        paths
    }

    /// Carries over active human-edit incidents (and their supporting Constellation snapshots)
    /// from `previous` into `self` for Constellations in `project_id` whose Observatory-relative
    /// path is NOT in `changed_constellation_paths` (`5-Q12` (4)).
    ///
    /// Constellations whose file changed across the `HEAD` transition are omitted so their failure
    /// counter resets to `0`. Constellations without active incidents are not copied, preserving
    /// isolation for clean notes across branches and commits. Returns `true` if any Constellation
    /// state was carried over.
    pub fn carry_over_unchanged_constellations(
        &mut self,
        previous: &HumanEditStore,
        project_id: &str,
        changed_constellation_paths: &HashSet<String>,
    ) -> bool {
        let changed_norm: HashSet<String> = changed_constellation_paths
            .iter()
            .map(|raw| {
                let slash = raw.replace('\\', "/");
                let trimmed = slash
                    .trim_start_matches("./")
                    .trim_start_matches("observatory/");
                normalize_constellation_path(trimmed)
            })
            .collect();
        let mut carried = false;
        for ((pid, path), prev_state) in &previous.constellations {
            if pid != project_id || prev_state.incidents.is_empty() || changed_norm.contains(path) {
                continue;
            }
            let key = (pid.clone(), path.clone());
            let should_insert = self
                .constellations
                .get(&key)
                .is_none_or(|existing| existing.incidents.is_empty());
            if should_insert {
                self.constellations.insert(key, prev_state.clone());
                carried = true;
            }
        }
        carried
    }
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
    INITIAL_ENGLISH_NOTICE.to_owned()
}

/// Opens an Observatory editor session, showing [`initial_english_notice`] before the first edit (`HE-R12`, `4h`).
pub fn open_observatory_editor_session(
    constellation_path: &str,
    first_edit_for_user: bool,
    observer: &mut dyn EditorLifecycleObserver,
) {
    if first_edit_for_user {
        observer.on_event(EditorLifecycleEvent::NoticeShown(initial_english_notice()));
    }
    observer.on_event(EditorLifecycleEvent::EditStarted(
        constellation_path.to_owned(),
    ));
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

/// Validates and processes a human edit to a Constellation, isolating only invalid Stars and invoking `embedder` only for modified Stars outside checkout and store locks (`HE-R03`, `HE-R04`, `HE-R08`, `HE-R09`, `HE-R13`, `4-Q24`).
pub fn process_human_edit(
    checkout_root: &Path,
    constellation_path: &str,
    _previous_distinct_failures: u32,
    config: &HumanEditsConfig,
    embedder: &mut dyn EmbeddingProvider,
) -> Result<HumanEditOutcome, HumanEditError> {
    let project_id = default_project_id(checkout_root);
    let (mut outcome, embed_inputs) = {
        let registry = human_edit_registry();
        let mut store = registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        process_human_edit_with_retries(
            &mut store,
            &project_id,
            checkout_root,
            constellation_path,
            config,
        )?
    };
    dispatch_embedding_updates(&mut outcome, &embed_inputs, embedder);
    Ok(outcome)
}

/// Processes an already classified local human edit after the quiet period, using an explicit host-owned [`HumanEditStore`], releasing the checkout guard before invoking `embedder` (`HE-R03`, `HE-R04`, `HE-R08`, `HE-R09`, `HE-R13`, `4-Q19`, `4-Q20`, `4-Q21`, `4-Q24`).
pub fn process_human_edit_with_store(
    store: &mut HumanEditStore,
    project_id: &str,
    checkout_root: &Path,
    constellation_path: &str,
    config: &HumanEditsConfig,
    embedder: &mut dyn EmbeddingProvider,
) -> Result<HumanEditOutcome, HumanEditError> {
    let (mut outcome, embed_inputs) = process_human_edit_with_retries(
        store,
        project_id,
        checkout_root,
        constellation_path,
        config,
    )?;
    dispatch_embedding_updates(&mut outcome, &embed_inputs, embedder);
    Ok(outcome)
}

fn dispatch_embedding_updates(
    outcome: &mut HumanEditOutcome,
    embed_inputs: &[String],
    embedder: &mut dyn EmbeddingProvider,
) {
    // 4-Q21 (1a + 2a) & 4-Q24 A: invoke the provider outside both checkout and store guards,
    // delegating residency policy to the provider and degrading gracefully on error (`SS-R13`).
    if !embed_inputs.is_empty() && embedder.embed_document_updates(embed_inputs).is_err() {
        outcome.reembedded_stars.clear();
    }
}

fn process_human_edit_with_retries(
    store: &mut HumanEditStore,
    project_id: &str,
    checkout_root: &Path,
    constellation_path: &str,
    config: &HumanEditsConfig,
) -> Result<(HumanEditOutcome, Vec<String>), HumanEditError> {
    let mut retries = 2;
    loop {
        let result = process_human_edit_attempt(
            store,
            project_id,
            checkout_root,
            constellation_path,
            config,
        );
        if retries == 0
            || !matches!(&result, Err(error) if error.code == HumanEditErrorCode::HumanEditChanged)
        {
            return result;
        }
        retries -= 1;
    }
}

fn process_human_edit_attempt(
    store: &mut HumanEditStore,
    project_id: &str,
    checkout_root: &Path,
    constellation_path: &str,
    config: &HumanEditsConfig,
) -> Result<(HumanEditOutcome, Vec<String>), HumanEditError> {
    let observatory_dir = prepare_human_edit_checkout(checkout_root, constellation_path, None)?;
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
    check_human_edit_text_safety(raw_text)?;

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
    #[cfg(test)]
    invoke_prepared_edit_hook(HumanEditCheckpoint::Scan);
    let scan = scan_constellation_for_human_edit(
        checkout_root,
        raw_text,
        &known_constellations,
        &obs_config,
    )
    .map_err(map_observatory_error_for_he)?;

    let mut code = HumanCoordinateSources::new(checkout_root);
    check_scan_source_safety(&mut code, &scan)?;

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

    let norm_path = normalize_constellation_path(constellation_path);
    let state_key = (project_id.to_owned(), norm_path.clone());
    let existing_state = store.constellations.get(&state_key);
    let had_state = existing_state.is_some();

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
        let known_published = existing_state.is_some_and(|s| s.last_valid_stars.contains_key(id))
            || live_meta_by_id.contains_key(id);
        if !known_published {
            return Err(human_edit_error(
                HumanEditErrorCode::UnknownStar,
                "Unknown star reference.",
            ));
        }
        present_star_ids.insert(id.clone());
    }

    if !scan.structural_errors.is_empty() {
        let searchable_sibling_stars: Vec<StarId> = existing_state
            .map(|s| s.last_valid_stars.keys().cloned().collect())
            .unwrap_or_default();
        return Ok((
            HumanEditOutcome {
                accepted_stars: Vec::new(),
                quarantined_stars: Vec::new(),
                searchable_sibling_stars,
                retired_stars: Vec::new(),
                reembedded_stars: Vec::new(),
                updated_section_base: None,
                distinct_failure_count: existing_state
                    .map_or(0, ConstellationEditState::max_active_failure_count),
                notification: None,
            },
            Vec::new(),
        ));
    }

    let coordinate_states: HashMap<_, _> = scan
        .stars
        .iter()
        .filter(|star| star.errors.is_empty())
        .filter_map(|validation| validation.parsed_star.as_ref())
        .map(|star| {
            let prior = existing_state.and_then(|state| state.last_valid_stars.get(&star.id));
            let base = published_base(live_meta_by_id.get(&star.id), &scan.frontmatter.id);
            let state = code.star_state(star, prior, base);
            if state
                .as_ref()
                .is_err_and(|error| protected_edit_error(error.code))
            {
                return state.map(|state| (star.id.clone(), state));
            }
            Ok((star.id.clone(), state.unwrap_or(StarState::Quarantined)))
        })
        .collect::<Result<_, _>>()?;
    let stars_dir = observatory_dir.join(".sky").join("stars");

    // HE-R09: only a previous accepted revision proves an ID disappeared in this
    // local edit. The host can restore it from a snapshot after restarting. An
    // orphaned live record by itself could predate this edit (HE-R01, BS-R15).
    let mut retired_stars: Vec<StarId> = Vec::new();
    let mut tombstone_writes: Vec<RecoverableWrite> = Vec::new();
    let mut deleted_ids: BTreeSet<StarId> = BTreeSet::new();
    if let Some(state) = existing_state
        && state.constellation_id == scan.frontmatter.id
    {
        deleted_ids.extend(
            state
                .last_valid_stars
                .keys()
                .filter(|id| {
                    if present_star_ids.contains(*id) || retired_ids.contains(*id) {
                        return false;
                    }
                    match live_meta_by_id.get(*id) {
                        Some(StarMetadataRecord::Live {
                            constellation_id, ..
                        }) => *constellation_id == state.constellation_id,
                        _ => true,
                    }
                })
                .cloned(),
        );
    }
    if !deleted_ids.is_empty()
        && !has_git_conflict_markers(raw_text)
        && scan.section_errors.is_empty()
        && scan.human_notes_error.is_none()
        && scan.stars.iter().all(|s| s.errors.is_empty())
        && coordinate_states
            .values()
            .all(|&state| state != StarState::Quarantined)
    {
        let other_guard = scan_other_constellations_for_deletion_guard(
            &observatory_dir,
            &norm_path,
            &known_constellations,
        )
        .map_err(map_observatory_error_for_he)?;
        if other_guard.has_unparseable_or_conflicted_other
            || other_guard.constellation_ids.contains(&scan.frontmatter.id)
        {
            deleted_ids.clear();
        } else {
            deleted_ids.retain(|id| !other_guard.star_ids.contains(id));
        }

        for del_id in deleted_ids {
            let content = render_star_metadata_file(&StarMetadataRecord::Tombstone {
                star_id: del_id.clone(),
                constellation_id: scan.frontmatter.id.clone(),
            });
            tombstone_writes.push(RecoverableWrite {
                target: RecoveryTarget::StarMetadata {
                    star_id: del_id.clone(),
                },
                expected_bytes: None,
                target_bytes: content.into_bytes(),
            });
            retired_stars.push(del_id);
        }
    }

    // Evaluate each present Star independently (HE-R03, HE-R04, HE-R08, 4-Q19, 4-Q20).
    let mut accepted_stars: Vec<StarId> = Vec::new();
    let mut quarantined_stars: Vec<StarId> = Vec::new();
    let mut searchable_sibling_stars: Vec<StarId> = Vec::new();
    let mut reembedded_stars: Vec<StarId> = Vec::new();
    let mut embed_inputs: Vec<String> = Vec::new();
    let mut meta_updates: Vec<RecoverableWrite> = Vec::new();
    let mut valid_snapshot_updates: Vec<(StarId, ValidStarSnapshot)> = Vec::new();
    let mut pending_incident_updates: Vec<StarIncidentRecord> = Vec::new();
    let mut auto_revert_targets: Vec<(StarId, usize, usize, u32, String, ValidStarSnapshot)> =
        Vec::new();
    let mut max_distinct_failures: u32 = 0;

    for star_val in &scan.stars {
        let Some(ref star_id) = star_val.star_id else {
            continue;
        };

        if let Some(star) = &star_val.parsed_star
            && let Some(&star_state) = coordinate_states.get(star_id)
            && star_state != StarState::Quarantined
        {
            let prev_base = existing_state
                .and_then(|state| state.last_valid_stars.get(star_id))
                .map(|snapshot| &snapshot.base)
                .or_else(|| published_base(live_meta_by_id.get(star_id), &scan.frontmatter.id));

            if prev_base != Some(&star.base) {
                let projection = build_star_embedding_input(
                    &scan.frontmatter.title,
                    star,
                    project_id,
                    &pinned_embedding_model(),
                    SANITIZATION_POLICY_VERSION,
                )
                .map_err(|err| match err.code {
                    IndexErrorCode::StarSecret => {
                        human_edit_error(HumanEditErrorCode::StarSecret, &err.message)
                    }
                    _ => human_edit_error(HumanEditErrorCode::SanitizationFailed, &err.message),
                })?;
                if !projection.normalized_text.is_empty() {
                    embed_inputs.push(projection.prefixed_text);
                    reembedded_stars.push(star_id.clone());
                }
                let origin_pulse = live_meta_by_id.get(star_id).and_then(|rec| match rec {
                    StarMetadataRecord::Live { origin_pulse, .. } => origin_pulse.clone(),
                    StarMetadataRecord::Tombstone { .. } => None,
                });
                let rendered_meta = render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: star_id.clone(),
                    constellation_id: scan.frontmatter.id.clone(),
                    base: star.base.clone(),
                    author: StarAuthor::Human,
                    origin_pulse,
                    last_pulse: None,
                });
                meta_updates.push(RecoverableWrite {
                    target: RecoveryTarget::StarMetadata {
                        star_id: star_id.clone(),
                    },
                    expected_bytes: None,
                    target_bytes: rendered_meta.into_bytes(),
                });
                accepted_stars.push(star_id.clone());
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
            let mut record = existing_state
                .and_then(|s| s.active_incident(star_id))
                .cloned()
                .unwrap_or_else(|| StarIncidentRecord {
                    project_id: project_id.to_owned(),
                    constellation_path: norm_path.clone(),
                    star_id: star_id.clone(),
                    incident_id: format!("inc_{}", generate_canonical_ulid()),
                    observed_invalid_hashes: Vec::new(),
                });
            if !record.observed_invalid_hashes.contains(&callout_hash) {
                record.observed_invalid_hashes.push(callout_hash);
            }
            let failures = record.observed_invalid_hashes.len() as u32;
            max_distinct_failures = max_distinct_failures.max(failures);

            let valid_snap = existing_state.and_then(|s| s.last_valid_stars.get(star_id));
            if failures >= config.revert_after_failures
                && let Some(valid_snap) = valid_snap
                && !text_contains_or_fails_secret_check(&valid_snap.raw_callout)
                && is_admissible_for_human_notes(&star_val.raw_callout)
            {
                code.check_safety(&valid_snap.raw_callout)
                    .map_err(|_| preservation_blocked())?;
                auto_revert_targets.push((
                    star_id.clone(),
                    star_val.start_byte,
                    star_val.end_byte,
                    star_val.start_line,
                    star_val.raw_callout.clone(),
                    valid_snap.clone(),
                ));
            } else {
                quarantined_stars.push(star_id.clone());
                pending_incident_updates.push(record);
            }
        }
    }

    // Prepare auto-revert note bytes before mutating anything on disk so metadata updates,
    // tombstones, and note reversion share one indivisible recoverable unit (`4-Q15`, `4-Q18`, `4-Q22`, `HE-R11`).
    let mut notification: Option<HumanEditNotification> = None;
    let mut auto_reverted_ids: Vec<StarId> = Vec::new();
    let mut auto_revert_note_bytes: Option<Vec<u8>> = None;
    if !auto_revert_targets.is_empty() {
        let eol = detect_line_ending(raw_text);
        let mut working_doc = raw_text.to_owned();
        // Apply callout replacements from highest byte offset to lowest so earlier offsets stay valid.
        auto_revert_targets.sort_by_key(|a| std::cmp::Reverse(a.1));
        let mut affected_ids: Vec<StarId> = Vec::with_capacity(auto_revert_targets.len());
        let mut error_lines: Vec<u32> = Vec::with_capacity(auto_revert_targets.len());
        let mut entries_to_append: Vec<String> = Vec::with_capacity(auto_revert_targets.len());

        for (star_id, start_byte, end_byte, start_line, edited_callout, valid_snap) in
            &auto_revert_targets
        {
            let mut replaced = String::with_capacity(working_doc.len());
            replaced.push_str(&working_doc[..*start_byte]);
            replaced.push_str(&valid_snap.raw_callout);
            replaced.push_str(&working_doc[*end_byte..]);
            working_doc = replaced;
            entries_to_append.push(build_human_notes_preservation_entry(
                star_id,
                edited_callout,
                eol,
            ));
            affected_ids.push(star_id.clone());
            error_lines.push(*start_line);
        }
        entries_to_append.reverse();
        affected_ids.reverse();
        error_lines.reverse();

        for entry in &entries_to_append {
            working_doc = append_entry_to_human_notes(&working_doc, entry, eol);
        }

        auto_revert_note_bytes = Some(working_doc.into_bytes());
        auto_reverted_ids = affected_ids.clone();
        let mut built =
            build_human_edit_notification(constellation_path, &affected_ids, &[], false, true);
        built.editor_error_lines = error_lines;
        notification = Some(built);
    }

    #[cfg(test)]
    invoke_prepared_edit_hook(HumanEditCheckpoint::Commit);
    let lock = checkout_guard(checkout_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    recheck_prepared_edit(
        &observatory_dir,
        constellation_path,
        &sha256_hex(&original_note_bytes),
        &code,
    )?;

    let mut writes = tombstone_writes;
    writes.extend(meta_updates);
    if !writes.is_empty() {
        fs::create_dir_all(&stars_dir).map_err(|_| observatory_io_he_error())?;
    }
    if let Some(reverted_bytes) = auto_revert_note_bytes {
        writes.push(RecoverableWrite {
            target: RecoveryTarget::ConstellationNote {
                relative_path: norm_path.clone(),
            },
            expected_bytes: Some(original_note_bytes),
            target_bytes: reverted_bytes,
        });
    }
    if !writes.is_empty() {
        execute_recoverable_writes(
            &observatory_dir,
            RecoveryOperationKind::HumanEditProcess,
            None,
            &writes,
        )
        .map_err(map_observatory_error_for_he)?;
    }

    // Commit in-memory store updates only after disk writes succeed.
    let state = store
        .constellations
        .entry(state_key)
        .or_insert_with(|| ConstellationEditState::new(scan.frontmatter.id.clone()));
    state.constellation_id = scan.frontmatter.id.clone();

    for del_id in &retired_stars {
        state.last_valid_stars.remove(del_id);
        state.clear_active_incident(del_id);
    }
    for id in &auto_reverted_ids {
        state.clear_active_incident(id);
    }
    for (star_id, snap) in valid_snapshot_updates {
        state.clear_active_incident(&star_id);
        state.last_valid_stars.insert(star_id, snap);
    }
    for record in pending_incident_updates {
        state.upsert_active_incident(record);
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

    Ok((
        HumanEditOutcome {
            accepted_stars,
            quarantined_stars,
            searchable_sibling_stars,
            retired_stars,
            reembedded_stars,
            updated_section_base,
            distinct_failure_count: max_distinct_failures,
            notification,
        },
        embed_inputs,
    ))
}

/// Builds the plain-English UI notification and first-time orientation card (`HE-R05`, `4h`, `4-Q96`).
pub fn build_human_edit_notification(
    constellation_path: &str,
    affected_stars: &[StarId],
    error_codes: &[&str],
    first_incident_for_project_and_user: bool,
    second_failure_auto_reverted: bool,
) -> HumanEditNotification {
    let mut unique_stars = Vec::with_capacity(affected_stars.len());
    for star_id in affected_stars {
        if !unique_stars.contains(star_id) {
            unique_stars.push(star_id.clone());
        }
    }

    if second_failure_auto_reverted {
        return HumanEditNotification {
            constellation_path: constellation_path.to_owned(),
            affected_stars: unique_stars,
            plain_english_summary: "Your edit was preserved in Human notes.".to_owned(),
            include_first_time_orientation_card: false,
            actions: vec![HumanEditActionButton::Open],
            editor_error_lines: Vec::new(),
            persistent_red_banner: true,
            auto_opened_file: false,
        };
    }

    let mut phrases: Vec<&'static str> = Vec::new();
    for code in error_codes {
        let phrase = plain_english_for_error_code(code);
        if !phrases.contains(&phrase) {
            phrases.push(phrase);
        }
    }
    if phrases.is_empty() {
        phrases.push("Part of this Constellation does not match the Observatory format rules.");
    }

    HumanEditNotification {
        constellation_path: constellation_path.to_owned(),
        affected_stars: unique_stars,
        plain_english_summary: phrases.join(" "),
        include_first_time_orientation_card: first_incident_for_project_and_user,
        actions: vec![
            HumanEditActionButton::OpenFile,
            HumanEditActionButton::FixWithCompanion,
            HumanEditActionButton::Revert,
        ],
        editor_error_lines: Vec::new(),
        persistent_red_banner: false,
        auto_opened_file: false,
    }
}

/// Prepares the sanitized `"Fix with Companion"` context, applying `HE-R10` secret protection first (`HE-R06`, `HE-R10`).
pub fn prepare_companion_fix_context(
    star_id: &StarId,
    last_valid_markdown: &str,
    edited_markdown: &str,
    error_code: HumanEditErrorCode,
) -> Result<CompanionFixContext, HumanEditError> {
    let edited_has_secret =
        protected_edit_error(error_code) || text_contains_or_fails_secret_check(edited_markdown);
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
    let project_id = default_project_id(checkout_root);
    let registry = human_edit_registry();
    let mut store = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    apply_companion_fix_with_store(
        &mut store,
        &project_id,
        checkout_root,
        constellation_path,
        star_id,
        expected_edit_hash,
        current_edit_hash,
        proposed_markdown,
    )
}

/// Applies a Companion suggestion using an explicit host-owned [`HumanEditStore`] (`HE-R06`, `HE-R11`, `4-Q19`, `4-Q20`).
#[allow(clippy::too_many_arguments)]
pub fn apply_companion_fix_with_store(
    store: &mut HumanEditStore,
    project_id: &str,
    checkout_root: &Path,
    constellation_path: &str,
    star_id: &StarId,
    expected_edit_hash: &str,
    current_edit_hash: &str,
    proposed_markdown: &str,
) -> Result<StarRevisionBase, HumanEditError> {
    if expected_edit_hash != current_edit_hash
        || !is_lower_sha256_hex(expected_edit_hash)
        || !is_lower_sha256_hex(current_edit_hash)
    {
        return Err(human_edit_error(
            HumanEditErrorCode::HumanEditChanged,
            "The file changed. Review the latest edit.",
        ));
    }

    check_human_edit_text_safety(proposed_markdown)?;
    if validate_english_prose("proposed star", proposed_markdown).is_err() {
        return Err(human_edit_error(
            HumanEditErrorCode::EnglishRequired,
            "Observatory content must be in English.",
        ));
    }

    let observatory_dir = prepare_human_edit_checkout(checkout_root, constellation_path, None)?;
    ensure_sky_stars_dir_safe(&observatory_dir).map_err(map_observatory_error_for_he)?;

    let note_path = observatory_dir.join(constellation_path);
    let original_note_bytes = read_note_bytes(&note_path)?;
    if sha256_hex(&original_note_bytes) != expected_edit_hash {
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
    // HE-R10: never copy protected content from any part of the note into a recovery journal.
    check_human_edit_text_safety(raw_text)?;
    let (frontmatter, _body) =
        parse_constellation_frontmatter(raw_text).map_err(map_observatory_error_for_he)?;
    let spans =
        scan_star_callout_spans(raw_text, &frontmatter.id).map_err(map_observatory_error_for_he)?;
    let Some(target_span) = spans.iter().find(|s| &s.star_id == star_id) else {
        return Err(human_edit_error(
            HumanEditErrorCode::UnknownStar,
            "Unknown star reference.",
        ));
    };

    let existing_metadata =
        load_star_metadata_records(&observatory_dir).map_err(map_observatory_error_for_he)?;
    if existing_metadata.iter().any(|rec| {
        matches!(
            rec,
            StarMetadataRecord::Tombstone { star_id: id, .. } if id == star_id
        )
    }) {
        return Err(human_edit_error(
            HumanEditErrorCode::UnknownStar,
            "Unknown star reference.",
        ));
    }

    let eol = detect_line_ending(raw_text);
    let trimmed_proposed = proposed_markdown.trim_end_matches(['\r', '\n']);
    let applied_callout = apply_line_ending(trimmed_proposed, eol);
    let mut updated_doc = String::with_capacity(raw_text.len() + applied_callout.len());
    updated_doc.push_str(&raw_text[..target_span.start_byte]);
    updated_doc.push_str(&applied_callout);
    updated_doc.push_str(&raw_text[target_span.end_byte..]);

    let mut known_constellations = Vec::new();
    collect_constellation_markdown_paths(&observatory_dir, "", &mut known_constellations)
        .map_err(map_observatory_error_for_he)?;
    known_constellations.sort();
    #[cfg(test)]
    invoke_prepared_edit_hook(HumanEditCheckpoint::Scan);
    let validated = scan_constellation_for_human_edit(
        checkout_root,
        &updated_doc,
        &known_constellations,
        &default_observatory_config(),
    )
    .map_err(map_observatory_error_for_he)?;
    let mut code = HumanCoordinateSources::new(checkout_root);
    for span in &spans {
        code.check_safety(&raw_text[span.start_byte..span.end_byte])?;
    }
    check_scan_source_safety(&mut code, &validated)?;
    let mut errors = validated
        .structural_errors
        .iter()
        .chain(&validated.section_errors)
        .chain(&validated.human_notes_error)
        .chain(validated.stars.iter().flat_map(|item| &item.errors));
    if let Some(error) = errors
        .clone()
        .find(|error| {
            matches!(
                error.code,
                ObservatoryErrorCode::StarSecret | ObservatoryErrorCode::SanitizationFailed
            )
        })
        .or_else(|| errors.next())
    {
        return Err(map_observatory_error_for_he(error.clone()));
    }
    let Some(updated_star) = validated
        .stars
        .iter()
        .filter_map(|item| item.parsed_star.as_ref())
        .find(|star| &star.id == star_id)
    else {
        return Err(human_edit_error(
            HumanEditErrorCode::UnknownStar,
            "Unknown star reference.",
        ));
    };
    if validated.stars.len() != spans.len() {
        return Err(human_edit_error(
            HumanEditErrorCode::UnknownStar,
            "Unknown star reference.",
        ));
    }
    let state_key = store_constellation_key(project_id, constellation_path);
    let previous = store
        .constellations
        .get(&state_key)
        .and_then(|state| state.last_valid_stars.get(star_id));
    let base = published_base(
        existing_metadata.iter().find(|record| {
            matches!(
                record, StarMetadataRecord::Live { star_id: id, .. } if id == star_id
            )
        }),
        &frontmatter.id,
    );
    let star_state = code.star_state(updated_star, previous, base)?;

    let origin_pulse = existing_metadata.iter().find_map(|rec| match rec {
        StarMetadataRecord::Live {
            star_id: id,
            origin_pulse,
            ..
        } if id == star_id => origin_pulse.clone(),
        _ => None,
    });

    let new_base =
        compute_star_base_internal(&applied_callout, &frontmatter.id, &target_span.heading_path);
    #[cfg(test)]
    invoke_prepared_edit_hook(HumanEditCheckpoint::Commit);
    let lock = checkout_guard(checkout_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    recheck_prepared_edit(
        &observatory_dir,
        constellation_path,
        expected_edit_hash,
        &code,
    )?;
    let stars_dir = observatory_dir.join(".sky").join("stars");
    fs::create_dir_all(&stars_dir).map_err(|_| observatory_io_he_error())?;
    let rendered_meta = render_star_metadata_file(&StarMetadataRecord::Live {
        star_id: star_id.clone(),
        constellation_id: frontmatter.id.clone(),
        base: new_base.clone(),
        author: StarAuthor::Human,
        origin_pulse,
        last_pulse: None,
    });

    write_constellation_and_metadata_with_rollback(
        &observatory_dir,
        RecoveryOperationKind::HumanEditApply,
        &normalize_constellation_path(constellation_path),
        &original_note_bytes,
        updated_doc.as_bytes(),
        &[(star_id.clone(), rendered_meta.into_bytes())],
    )
    .map_err(map_observatory_error_for_he)?;

    let state = store
        .constellations
        .entry(state_key)
        .or_insert_with(|| ConstellationEditState::new(frontmatter.id.clone()));
    state.constellation_id = frontmatter.id;
    state.clear_active_incident(star_id);
    state.last_valid_stars.insert(
        star_id.clone(),
        ValidStarSnapshot {
            raw_callout: applied_callout,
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
    let project_id = default_project_id(checkout_root);
    let registry = human_edit_registry();
    let mut store = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    revert_human_edit_with_store(
        &mut store,
        &project_id,
        checkout_root,
        local_preservation_dir,
        constellation_path,
        star_id,
        incident_revision_hash,
        valid_base_available,
    )
}

/// Reverts an invalid Star using an explicit host-owned [`HumanEditStore`] (`HE-R07`, `HE-R10`, `HE-R11`, `4-Q19`).
#[allow(clippy::too_many_arguments)]
pub fn revert_human_edit_with_store(
    store: &mut HumanEditStore,
    project_id: &str,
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

    if !is_lower_sha256_hex(incident_revision_hash) {
        return Err(human_edit_error(
            HumanEditErrorCode::HumanEditChanged,
            "The file changed. Review the latest edit.",
        ));
    }

    let observatory_dir = prepare_human_edit_checkout(
        checkout_root,
        constellation_path,
        Some(local_preservation_dir),
    )?;

    let note_path = observatory_dir.join(constellation_path);
    let current_note_bytes = read_note_bytes(&note_path)?;
    let current_note_hash = sha256_hex(&current_note_bytes);

    let state_key = store_constellation_key(project_id, constellation_path);
    let replay_key = (star_id.clone(), incident_revision_hash.to_owned());
    let preserve_name = format!(
        "{}-{}.md",
        star_id.0,
        sanitize_token_for_filename(incident_revision_hash)
    );
    let preserve_path = local_preservation_dir.join(&preserve_name);

    let valid_snap = {
        let Some(state) = store.constellations.get(&state_key) else {
            return Err(human_edit_error(
                HumanEditErrorCode::ValidBaseUnavailable,
                "The last valid revision is unavailable.",
            ));
        };
        if let Some(receipt) = state.reverted_incidents.get(&replay_key) {
            let preserve_ok = receipt
                .outcome
                .local_preservation_path
                .as_ref()
                .is_none_or(|path| path.is_file());
            if current_note_hash == receipt.post_revert_note_hash && preserve_ok {
                return Ok(receipt.outcome.clone());
            }
            return Err(human_edit_error(
                HumanEditErrorCode::HumanEditChanged,
                "The file changed. Review the latest edit.",
            ));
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

    let raw_text = std::str::from_utf8(&current_note_bytes).map_err(|_| {
        human_edit_error(
            HumanEditErrorCode::ValidBaseUnavailable,
            "The last valid revision is unavailable.",
        )
    })?;

    if current_note_hash != incident_revision_hash {
        if verify_replayed_revert_from_disk(
            raw_text,
            &preserve_path,
            star_id,
            &valid_snap,
            incident_revision_hash,
        ) {
            let outcome = RevertOutcome {
                local_preservation_path: Some(preserve_path),
                star_state: valid_snap.star_state,
                banner_message: Some("Your edit was preserved in Human notes.".to_owned()),
            };
            if let Some(state) = store.constellations.get_mut(&state_key) {
                state.clear_active_incident(star_id);
                state.reverted_incidents.insert(
                    replay_key,
                    RevertReceipt {
                        incident_revision_hash: incident_revision_hash.to_owned(),
                        post_revert_note_hash: current_note_hash,
                        outcome: outcome.clone(),
                    },
                );
            }
            return Ok(outcome);
        }
        return Err(human_edit_error(
            HumanEditErrorCode::HumanEditChanged,
            "The file changed. Review the latest edit.",
        ));
    }

    // HE-R10: never copy protected content from any part of the note, stored snapshot,
    // or any pre-existing local preservation file into the journal or preservation output.
    if text_contains_or_fails_secret_check(raw_text)
        || text_contains_or_fails_secret_check(&valid_snap.raw_callout)
    {
        return Err(human_edit_error(
            HumanEditErrorCode::PreservationBlocked,
            "The original edit cannot be preserved in Human notes.",
        ));
    }
    match fs::symlink_metadata(&preserve_path) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err(observatory_io_he_error());
            }
            let existing_preserve =
                fs::read(&preserve_path).map_err(|_| observatory_io_he_error())?;
            if check_bytes_no_secrets(&existing_preserve).is_err() {
                return Err(human_edit_error(
                    HumanEditErrorCode::PreservationBlocked,
                    "The original edit cannot be preserved in Human notes.",
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(observatory_io_he_error()),
    }

    let (frontmatter, _body) =
        parse_constellation_frontmatter(raw_text).map_err(map_observatory_error_for_he)?;
    let spans =
        scan_star_callout_spans(raw_text, &frontmatter.id).map_err(map_observatory_error_for_he)?;
    let Some(current_span) = spans.iter().find(|s| &s.star_id == star_id) else {
        return Err(human_edit_error(
            HumanEditErrorCode::UnknownStar,
            "Unknown star reference.",
        ));
    };

    let mut code = HumanCoordinateSources::new(checkout_root);
    for span in &spans {
        code.check_safety(&raw_text[span.start_byte..span.end_byte])
            .map_err(|_| preservation_blocked())?;
    }
    code.check_safety(&valid_snap.raw_callout)
        .map_err(|_| preservation_blocked())?;
    let edited_callout = &raw_text[current_span.start_byte..current_span.end_byte];
    if !is_admissible_for_human_notes(edited_callout) {
        return Err(human_edit_error(
            HumanEditErrorCode::PreservationBlocked,
            "The original edit cannot be preserved in Human notes.",
        ));
    }

    let eol = detect_line_ending(raw_text);
    let preservation_entry = build_human_notes_preservation_entry(star_id, edited_callout, eol);
    let mut restored_doc = String::with_capacity(raw_text.len() + preservation_entry.len() + 32);
    restored_doc.push_str(&raw_text[..current_span.start_byte]);
    restored_doc.push_str(&valid_snap.raw_callout);
    restored_doc.push_str(&raw_text[current_span.end_byte..]);
    let final_doc = append_entry_to_human_notes(&restored_doc, &preservation_entry, eol);

    let lock = checkout_guard(checkout_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    recheck_prepared_edit(
        &observatory_dir,
        constellation_path,
        &current_note_hash,
        &code,
    )?;
    fs::create_dir_all(local_preservation_dir).map_err(|_| observatory_io_he_error())?;
    let preservation_root_sha256 =
        canonical_path_sha256(local_preservation_dir).map_err(map_observatory_error_for_he)?;
    let writes = vec![
        RecoverableWrite {
            target: RecoveryTarget::LocalPreservation {
                file_name: preserve_name,
                preservation_root_sha256,
            },
            expected_bytes: None,
            target_bytes: format!("{preservation_entry}{eol}").into_bytes(),
        },
        RecoverableWrite {
            target: RecoveryTarget::ConstellationNote {
                relative_path: normalize_constellation_path(constellation_path),
            },
            expected_bytes: Some(current_note_bytes),
            target_bytes: final_doc.as_bytes().to_vec(),
        },
    ];
    execute_recoverable_writes(
        &observatory_dir,
        RecoveryOperationKind::HumanEditRevert,
        Some(local_preservation_dir),
        &writes,
    )
    .map_err(map_observatory_error_for_he)?;

    let post_revert_note_hash = sha256_hex(final_doc.as_bytes());
    let outcome = RevertOutcome {
        local_preservation_path: Some(preserve_path),
        star_state: valid_snap.star_state,
        banner_message: Some("Your edit was preserved in Human notes.".to_owned()),
    };

    if let Some(state) = store.constellations.get_mut(&state_key) {
        state.clear_active_incident(star_id);
        state.reverted_incidents.insert(
            replay_key,
            RevertReceipt {
                incident_revision_hash: incident_revision_hash.to_owned(),
                post_revert_note_hash,
                outcome: outcome.clone(),
            },
        );
    }

    Ok(outcome)
}

/// Reconciles pending unresolved human edits before a pulsation touches the same Constellation (`HE-R08`, `HE-R10`).
pub fn reconcile_before_pulsation(
    checkout_root: &Path,
    constellation_path: &str,
    pulsation_uses_constellation: bool,
) -> Result<Option<RevertOutcome>, HumanEditError> {
    let project_id = default_project_id(checkout_root);
    let registry = human_edit_registry();
    let mut store = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    reconcile_before_pulsation_with_store(
        &mut store,
        &project_id,
        checkout_root,
        constellation_path,
        pulsation_uses_constellation,
    )
}

/// Reconciles pending unresolved human edits using an explicit host-owned [`HumanEditStore`] (`HE-R08`, `HE-R10`, `4-Q19`).
pub fn reconcile_before_pulsation_with_store(
    store: &mut HumanEditStore,
    project_id: &str,
    checkout_root: &Path,
    constellation_path: &str,
    pulsation_uses_constellation: bool,
) -> Result<Option<RevertOutcome>, HumanEditError> {
    if !pulsation_uses_constellation {
        return Ok(None);
    }

    let observatory_dir = prepare_human_edit_checkout(checkout_root, constellation_path, None)?;

    let state_key = store_constellation_key(project_id, constellation_path);
    let Some(last_valid_stars) = store
        .constellations
        .get(&state_key)
        .map(|s| s.last_valid_stars.clone())
    else {
        return Ok(None);
    };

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

    #[cfg(test)]
    invoke_prepared_edit_hook(HumanEditCheckpoint::Scan);
    let scan = scan_constellation_for_human_edit(
        checkout_root,
        raw_text,
        &known_constellations,
        &default_observatory_config(),
    )
    .map_err(map_observatory_error_for_he)?;

    let mut code = HumanCoordinateSources::new(checkout_root);
    check_scan_source_safety(&mut code, &scan).map_err(|_| preservation_blocked())?;
    let mut invalid_targets: Vec<(StarId, usize, usize, String, ValidStarSnapshot)> = Vec::new();
    for star_val in &scan.stars {
        if let Some(ref star_id) = star_val.star_id
            && let Some(valid_snap) = last_valid_stars.get(star_id)
            && (!star_val.errors.is_empty()
                || star_val
                    .parsed_star
                    .as_ref()
                    .is_some_and(|star| code.star_state(star, Some(valid_snap), None).is_err()))
        {
            code.check_safety(&valid_snap.raw_callout)
                .map_err(|_| preservation_blocked())?;
            if !is_admissible_for_human_notes(&star_val.raw_callout)
                || text_contains_or_fails_secret_check(&valid_snap.raw_callout)
            {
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

    let eol = detect_line_ending(raw_text);
    let mut working_doc = raw_text.to_owned();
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
            eol,
        ));
        primary_state = valid_snap.star_state;
    }
    entries.reverse();
    for entry in &entries {
        working_doc = append_entry_to_human_notes(&working_doc, entry, eol);
    }

    let lock = checkout_guard(checkout_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    recheck_prepared_edit(
        &observatory_dir,
        constellation_path,
        &sha256_hex(&current_note_bytes),
        &code,
    )?;
    execute_recoverable_writes(
        &observatory_dir,
        RecoveryOperationKind::HumanEditReconcile,
        None,
        &[RecoverableWrite {
            target: RecoveryTarget::ConstellationNote {
                relative_path: normalize_constellation_path(constellation_path),
            },
            expected_bytes: Some(current_note_bytes),
            target_bytes: working_doc.into_bytes(),
        }],
    )
    .map_err(map_observatory_error_for_he)?;

    if let Some(state) = store.constellations.get_mut(&state_key) {
        for (star_id, _, _, _, _) in &invalid_targets {
            state.clear_active_incident(star_id);
        }
    }

    Ok(Some(RevertOutcome {
        local_preservation_path: None,
        star_state: primary_state,
        banner_message: Some("Your edit was preserved in Human notes.".to_owned()),
    }))
}

const OBSERVATORY_IO_ERROR_MESSAGE: &str = "The Observatory could not be read or written.";

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConstellationEditState {
    constellation_id: ConstellationId,
    last_valid_stars: BTreeMap<StarId, ValidStarSnapshot>,
    last_valid_section_bases: BTreeMap<String, SectionRevisionBase>,
    active_incident_by_star: BTreeMap<StarId, String>,
    incidents: BTreeMap<(StarId, String), StarIncidentRecord>,
    reverted_incidents: BTreeMap<(StarId, String), RevertReceipt>,
}

impl ConstellationEditState {
    fn new(constellation_id: ConstellationId) -> Self {
        Self {
            constellation_id,
            last_valid_stars: BTreeMap::new(),
            last_valid_section_bases: BTreeMap::new(),
            active_incident_by_star: BTreeMap::new(),
            incidents: BTreeMap::new(),
            reverted_incidents: BTreeMap::new(),
        }
    }

    fn active_incident(&self, star_id: &StarId) -> Option<&StarIncidentRecord> {
        let incident_id = self.active_incident_by_star.get(star_id)?;
        self.incidents.get(&(star_id.clone(), incident_id.clone()))
    }

    fn upsert_active_incident(&mut self, record: StarIncidentRecord) {
        let star_id = record.star_id.clone();
        let incident_id = record.incident_id.clone();
        if let Some(old_id) = self
            .active_incident_by_star
            .insert(star_id.clone(), incident_id.clone())
            && old_id != incident_id
        {
            self.incidents.remove(&(star_id.clone(), old_id));
        }
        self.incidents.insert((star_id, incident_id), record);
    }

    fn clear_active_incident(&mut self, star_id: &StarId) {
        if let Some(incident_id) = self.active_incident_by_star.remove(star_id) {
            self.incidents.remove(&(star_id.clone(), incident_id));
        }
    }

    fn max_active_failure_count(&self) -> u32 {
        self.incidents
            .values()
            .map(|r| r.observed_invalid_hashes.len() as u32)
            .max()
            .unwrap_or(0)
    }
}

fn human_edit_registry() -> &'static Mutex<HumanEditStore> {
    static REGISTRY: OnceLock<Mutex<HumanEditStore>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HumanEditStore::new()))
}

fn default_project_id(checkout_root: &Path) -> String {
    fs::canonicalize(checkout_root)
        .unwrap_or_else(|_| checkout_root.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn normalize_constellation_path(constellation_path: &str) -> String {
    constellation_path.replace('\\', "/")
}

fn store_constellation_key(project_id: &str, constellation_path: &str) -> (String, String) {
    (
        project_id.to_owned(),
        normalize_constellation_path(constellation_path),
    )
}

fn published_base<'a>(
    record: Option<&'a StarMetadataRecord>,
    expected_constellation: &ConstellationId,
) -> Option<&'a StarRevisionBase> {
    match record {
        Some(StarMetadataRecord::Live {
            constellation_id,
            base,
            ..
        }) if constellation_id == expected_constellation => Some(base),
        _ => None,
    }
}

fn protected_edit_error(code: HumanEditErrorCode) -> bool {
    matches!(
        code,
        HumanEditErrorCode::StarSecret
            | HumanEditErrorCode::FpSecret
            | HumanEditErrorCode::SanitizationFailed
    )
}

fn check_human_edit_text_safety(text: &str) -> Result<(), HumanEditError> {
    match detect_secret_spans(text) {
        Ok(spans) if spans.is_empty() => Ok(()),
        Ok(_) => Err(human_edit_error(
            HumanEditErrorCode::StarSecret,
            "Star contains protected content.",
        )),
        Err(_) => Err(human_edit_error(
            HumanEditErrorCode::SanitizationFailed,
            "Content could not be checked safely.",
        )),
    }
}

fn preservation_blocked() -> HumanEditError {
    human_edit_error(
        HumanEditErrorCode::PreservationBlocked,
        "The original edit cannot be preserved in Human notes.",
    )
}

fn check_scan_source_safety(
    sources: &mut HumanCoordinateSources<'_>,
    scan: &ConstellationHumanEditScan,
) -> Result<(), HumanEditError> {
    for star in &scan.stars {
        sources.check_safety(&star.raw_callout)?;
    }
    Ok(())
}

fn prepare_human_edit_checkout(
    root: &Path,
    relative_note: &str,
    preservation_root: Option<&Path>,
) -> Result<PathBuf, HumanEditError> {
    read_valid_manifest_only(root).map_err(map_observatory_error_for_he)?;
    let observatory_dir = root.join("observatory");
    ensure_no_symlinks_under_observatory(&observatory_dir, relative_note)
        .map_err(map_observatory_error_for_he)?;
    let lock = checkout_guard(root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    recover_pending_publications(&observatory_dir, preservation_root)
        .map_err(map_observatory_error_for_he)?;
    Ok(observatory_dir)
}

fn recheck_prepared_edit(
    observatory_dir: &Path,
    relative_note: &str,
    expected_note_hash: &str,
    sources: &HumanCoordinateSources<'_>,
) -> Result<(), HumanEditError> {
    ensure_no_symlinks_under_observatory(observatory_dir, relative_note)
        .map_err(map_observatory_error_for_he)?;
    if !read_note_bytes(&observatory_dir.join(relative_note))
        .is_ok_and(|bytes| sha256_hex(&bytes) == expected_note_hash)
        || !sources.matches_checkout()
    {
        return Err(human_edit_error(
            HumanEditErrorCode::HumanEditChanged,
            "The file changed. Review the latest edit.",
        ));
    }
    Ok(())
}

/// Points in a human edit where tests may run a hook: right before the note scan,
/// the code capture and the commit.
#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum HumanEditCheckpoint {
    Scan,
    Code,
    Commit,
}

#[cfg(test)]
type HumanEditHook = Box<dyn FnMut(HumanEditCheckpoint)>;

#[cfg(test)]
thread_local! {
    static PREPARED_EDIT_HOOK: std::cell::RefCell<Option<HumanEditHook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn invoke_prepared_edit_hook(checkpoint: HumanEditCheckpoint) {
    PREPARED_EDIT_HOOK.with(|hook| {
        if let Some(callback) = hook.borrow_mut().as_mut() {
            callback(checkpoint);
        }
    });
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
        ObservatoryErrorCode::StarSecret => {
            human_edit_error(HumanEditErrorCode::StarSecret, &err.message)
        }
        ObservatoryErrorCode::SanitizationFailed => {
            human_edit_error(HumanEditErrorCode::SanitizationFailed, &err.message)
        }
        ObservatoryErrorCode::InvalidCoordinates => {
            human_edit_error(HumanEditErrorCode::InvalidCoordinates, &err.message)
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

fn has_git_conflict_markers(text: &str) -> bool {
    text.lines().any(|line| {
        line.starts_with("<<<<<<<") || line.starts_with("|||||||") || line.starts_with(">>>>>>>")
    })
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

fn build_human_notes_preservation_entry(
    star_id: &StarId,
    edited_callout: &str,
    eol: &str,
) -> String {
    let fence = odd_backtick_fence_longer_than(edited_callout);
    let star_span = format_markdown_code_span(&star_id.0);
    let clean_callout = edited_callout.trim_end_matches(['\r', '\n']);
    format!(
        "Preserved edit for {star_span}:{eol}{eol}{fence}markdown{eol}{clean_callout}{eol}{fence}"
    )
}

fn has_human_notes_heading(raw_doc: &str) -> bool {
    let mut cursor = body_start_offset(raw_doc).unwrap_or(0);
    let mut fence: Option<(u8, usize)> = None;
    while cursor < raw_doc.len() {
        let (line, _content_end, line_after) = next_raw_line(raw_doc, cursor);
        let trimmed_start = line.trim_start();
        if let Some((fence_ch, fence_len)) = fence {
            let run = trimmed_start.bytes().take_while(|&b| b == fence_ch).count();
            if run >= fence_len && trimmed_start[run..].trim().is_empty() {
                fence = None;
            }
            cursor = line_after;
            continue;
        }
        if let Some(first) = trimmed_start.as_bytes().first().copied()
            && matches!(first, b'`' | b'~')
        {
            let run = trimmed_start.bytes().take_while(|&b| b == first).count();
            if run >= 3 && (first == b'~' || !trimmed_start[run..].contains('`')) {
                fence = Some((first, run));
                cursor = line_after;
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix("## ") {
            let title = rest.trim_end_matches('#').trim();
            if title == "Human notes" {
                return true;
            }
        }
        cursor = line_after;
    }
    false
}

fn append_entry_to_human_notes(raw_doc: &str, entry: &str, eol: &str) -> String {
    let has_human_notes = has_human_notes_heading(raw_doc);
    let separator = if raw_doc.ends_with("\r\n\r\n") || raw_doc.ends_with("\n\n") {
        ""
    } else if raw_doc.ends_with('\n') {
        eol
    } else {
        return if has_human_notes {
            format!("{raw_doc}{eol}{eol}{entry}{eol}")
        } else {
            format!("{raw_doc}{eol}{eol}## Human notes{eol}{eol}{entry}{eol}")
        };
    };

    let mut out = String::with_capacity(raw_doc.len() + entry.len() + 32);
    out.push_str(raw_doc);
    out.push_str(separator);
    if !has_human_notes {
        out.push_str("## Human notes");
        out.push_str(eol);
        out.push_str(eol);
    }
    out.push_str(entry);
    out.push_str(eol);
    out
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

fn extract_preserved_callout_from_entry<'a>(
    star_id: &StarId,
    entry: &'a str,
    eol: &str,
) -> Option<&'a str> {
    let expected_prefix = format!(
        "Preserved edit for {}:{eol}{eol}",
        format_markdown_code_span(&star_id.0)
    );
    let after_header = entry.strip_prefix(&expected_prefix)?;
    let fence_end = after_header.find("markdown")?;
    let fence = &after_header[..fence_end];
    if fence.len() < 3 || !fence.bytes().all(|b| b == b'`') {
        return None;
    }
    let after_open = after_header.strip_prefix(&format!("{fence}markdown{eol}"))?;
    after_open.strip_suffix(&format!("{eol}{fence}"))
}

fn verify_replayed_revert_from_disk(
    current_note: &str,
    preserve_path: &Path,
    star_id: &StarId,
    valid_snap: &ValidStarSnapshot,
    incident_revision_hash: &str,
) -> bool {
    let Ok(preserve_bytes) = fs::read(preserve_path) else {
        return false;
    };
    let Ok(preserve_text) = std::str::from_utf8(&preserve_bytes) else {
        return false;
    };
    let eol = detect_line_ending(current_note);
    let preservation_entry = preserve_text
        .strip_suffix(eol)
        .or_else(|| preserve_text.strip_suffix("\r\n"))
        .or_else(|| preserve_text.strip_suffix('\n'))
        .unwrap_or(preserve_text);
    let Some(edited_callout) =
        extract_preserved_callout_from_entry(star_id, preservation_entry, eol)
    else {
        return false;
    };

    let candidate_suffixes = [
        format!("{preservation_entry}{eol}"),
        format!("{eol}{preservation_entry}{eol}"),
        format!("{eol}{eol}{preservation_entry}{eol}"),
        format!("## Human notes{eol}{eol}{preservation_entry}{eol}"),
        format!("{eol}## Human notes{eol}{eol}{preservation_entry}{eol}"),
        format!("{eol}{eol}## Human notes{eol}{eol}{preservation_entry}{eol}"),
    ];

    for suffix in &candidate_suffixes {
        let Some(restored_doc) = current_note.strip_suffix(suffix) else {
            continue;
        };
        let Ok((frontmatter, _)) = parse_constellation_frontmatter(restored_doc) else {
            continue;
        };
        let Ok(spans) = scan_star_callout_spans(restored_doc, &frontmatter.id) else {
            continue;
        };
        let Some(span) = spans.iter().find(|s| &s.star_id == star_id) else {
            continue;
        };
        if restored_doc[span.start_byte..span.end_byte] != valid_snap.raw_callout {
            continue;
        }
        let mut pre_revert = String::with_capacity(restored_doc.len() + edited_callout.len());
        pre_revert.push_str(&restored_doc[..span.start_byte]);
        pre_revert.push_str(edited_callout);
        pre_revert.push_str(&restored_doc[span.end_byte..]);
        if sha256_hex(pre_revert.as_bytes()) == incident_revision_hash {
            return true;
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::{
        HumanEditErrorCode, HumanEditStateSnapshot, HumanEditStore, apply_companion_fix,
        apply_companion_fix_with_store, default_human_edits_config, process_human_edit,
        process_human_edit_with_store, reconcile_before_pulsation,
        reconcile_before_pulsation_with_store, revert_human_edit, revert_human_edit_with_store,
        sha256_hex,
    };
    mod coordinate_tests;
    use crate::coordinates::StarState;
    use crate::index::{EmbeddingProvider, IndexError, IndexErrorCode};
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

    fn seed_two_star_decisions_checkout(
        root: &Path,
        eol: &str,
    ) -> (ConstellationId, StarId, StarId, String) {
        let obs = root.join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0D".to_owned());
        let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0E".to_owned());
        let star_b = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0F".to_owned());
        let callout_a = format!(
            "> [!star] {} · decision{eol}> Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            star_a.0
        );
        let callout_b = format!(
            "> [!star] {} · decision{eol}> Tax rounding applies once per invoice — mode €0.01 → half-even.",
            star_b.0
        );
        let note = format!(
            "---{eol}type: decision{eol}id: {}{eol}title: Billing decisions — € policy{eol}---{eol}## Context{eol}{eol}Context note — preserve CRLF & UTF-8 (€ · →).{eol}{eol}## Decision{eol}{eol}{callout_a}{eol}{eol}{callout_b}{eol}{eol}## Consequences{eol}{eol}Consequences stay intact.{eol}{eol}## Human notes{eol}{eol}Existing UTF-8 reminder — tier €50 → audited.{eol}",
            con_id.0
        );
        fs::write(obs.join("billing/decisions.md"), note.as_bytes()).unwrap();

        for (sid, callout) in [(&star_a, &callout_a), (&star_b, &callout_b)] {
            let base = compute_star_base(callout, &con_id, "Decision");
            fs::write(
                obs.join(format!(".sky/stars/{}.md", sid.0)),
                render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: sid.clone(),
                    constellation_id: con_id.clone(),
                    base,
                    author: StarAuthor::Agent,
                    origin_pulse: Some("pulse_01".to_owned()),
                    last_pulse: Some("pulse_01".to_owned()),
                }),
            )
            .unwrap();
        }

        (con_id, star_a, star_b, note)
    }

    #[test]
    fn apply_and_revert_reject_malformed_or_stale_tokens_preserve_autosave_and_prove_replay() {
        let checkout = tempfile::tempdir().unwrap();
        let preserve_dir = tempfile::tempdir().unwrap();
        let (_con_id, star_a, _star_b, valid_note) =
            seed_two_star_decisions_checkout(checkout.path(), "\n");
        let note_path = checkout.path().join("observatory/billing/decisions.md");
        let cfg = default_human_edits_config();
        let mut store = HumanEditStore::new();
        let mut embedder = DummyEmbedder { calls: 0 };

        process_human_edit_with_store(
            &mut store,
            "proj-token",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();

        let autosave_v1 = valid_note.replace(
            "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            "First unfinished autosave without punctuation",
        );
        let v1_hash = sha256_hex(autosave_v1.as_bytes());
        let autosave_v2 = valid_note.replace(
            "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            "Newer autosave on disk without punctuation",
        );
        fs::write(&note_path, &autosave_v2).unwrap();
        let v2_bytes = fs::read(&note_path).unwrap();
        let v2_hash = sha256_hex(&v2_bytes);

        let proposed = format!(
            "> [!star] {} · decision\n> Companion proposed fix.",
            star_a.0
        );

        // Matching non-SHA-256 tokens must be rejected without touching the newer autosave.
        let malformed_apply = apply_companion_fix_with_store(
            &mut store,
            "proj-token",
            checkout.path(),
            "billing/decisions.md",
            &star_a,
            "old-revision",
            "old-revision",
            &proposed,
        )
        .unwrap_err();
        assert_eq!(malformed_apply.code, HumanEditErrorCode::HumanEditChanged);
        assert_eq!(fs::read(&note_path).unwrap(), v2_bytes);

        // Matching stale SHA-256 tokens must also be rejected against disk.
        let stale_apply = apply_companion_fix_with_store(
            &mut store,
            "proj-token",
            checkout.path(),
            "billing/decisions.md",
            &star_a,
            &v1_hash,
            &v1_hash,
            &proposed,
        )
        .unwrap_err();
        assert_eq!(stale_apply.code, HumanEditErrorCode::HumanEditChanged);
        assert_eq!(fs::read(&note_path).unwrap(), v2_bytes);

        // Revert rejects non-SHA-256 and stale tokens while keeping HE-R11 priority for unavailable base.
        let malformed_revert = revert_human_edit_with_store(
            &mut store,
            "proj-token",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            "old-revision",
            true,
        )
        .unwrap_err();
        assert_eq!(malformed_revert.code, HumanEditErrorCode::HumanEditChanged);
        assert_eq!(fs::read(&note_path).unwrap(), v2_bytes);
        assert_eq!(fs::read_dir(preserve_dir.path()).unwrap().count(), 0);

        let stale_revert = revert_human_edit_with_store(
            &mut store,
            "proj-token",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            &v1_hash,
            true,
        )
        .unwrap_err();
        assert_eq!(stale_revert.code, HumanEditErrorCode::HumanEditChanged);
        assert_eq!(fs::read(&note_path).unwrap(), v2_bytes);
        assert_eq!(fs::read_dir(preserve_dir.path()).unwrap().count(), 0);

        let unavailable = revert_human_edit_with_store(
            &mut store,
            "proj-token",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            "old-revision",
            false,
        )
        .unwrap_err();
        assert_eq!(unavailable.code, HumanEditErrorCode::ValidBaseUnavailable);

        // Revert with the real disk SHA-256 succeeds and records a verifiable receipt.
        let first = revert_human_edit_with_store(
            &mut store,
            "proj-token",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            &v2_hash,
            true,
        )
        .unwrap();
        assert_eq!(first.star_state, StarState::Verified);
        let reverted_bytes = fs::read(&note_path).unwrap();
        let receipt = store
            .revert_receipt("proj-token", "billing/decisions.md", &star_a, &v2_hash)
            .expect("revert receipt recorded");
        assert_eq!(receipt.post_revert_note_hash, sha256_hex(&reverted_bytes));

        // Replaying from a deserialized snapshot proves disk hash and avoids duplicate append.
        let serialized = serde_json::to_string(&store.snapshot()).unwrap();
        let decoded: HumanEditStateSnapshot = serde_json::from_str(&serialized).unwrap();
        let mut resumed_store = HumanEditStore::from_snapshot(decoded);
        let replayed = revert_human_edit_with_store(
            &mut resumed_store,
            "proj-token",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            &v2_hash,
            true,
        )
        .unwrap();
        assert_eq!(replayed, first);
        assert_eq!(fs::read(&note_path).unwrap(), reverted_bytes);

        // Once the file changes after the revert, replaying the old token must fail with HumanEditChanged.
        let edited_after_revert = format!(
            "{}Follow-up human edit.\n",
            String::from_utf8(reverted_bytes).unwrap()
        );
        fs::write(&note_path, &edited_after_revert).unwrap();
        let stale_replay = revert_human_edit_with_store(
            &mut resumed_store,
            "proj-token",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            &v2_hash,
            true,
        )
        .unwrap_err();
        assert_eq!(stale_replay.code, HumanEditErrorCode::HumanEditChanged);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), edited_after_revert);
    }

    #[test]
    fn human_edits_preserve_crlf_utf8_and_untouched_bytes_on_apply_and_revert() {
        let checkout = tempfile::tempdir().unwrap();
        let preserve_dir = tempfile::tempdir().unwrap();
        let (con_id, star_a, _star_b, valid_note) =
            seed_two_star_decisions_checkout(checkout.path(), "\r\n");
        let note_path = checkout.path().join("observatory/billing/decisions.md");
        let cfg = default_human_edits_config();
        let mut store = HumanEditStore::new();
        let mut embedder = DummyEmbedder { calls: 0 };

        process_human_edit_with_store(
            &mut store,
            "proj-crlf",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();

        // 1. Companion Apply preserves CRLF, UTF-8, untouched sibling Star, and ## Human notes bytes.
        let disk_hash = sha256_hex(&fs::read(&note_path).unwrap());
        let lf_proposed = format!(
            "> [!star] {} · decision\n> Monetary amounts use integer cents — tier €50 → exact.",
            star_a.0
        );
        let new_base = apply_companion_fix_with_store(
            &mut store,
            "proj-crlf",
            checkout.path(),
            "billing/decisions.md",
            &star_a,
            &disk_hash,
            &disk_hash,
            &lf_proposed,
        )
        .unwrap();
        assert_eq!(
            new_base,
            compute_star_base(&lf_proposed, &con_id, "Decision")
        );

        let after_apply = fs::read_to_string(&note_path).unwrap();
        assert!(
            !after_apply.replace("\r\n", "").contains('\n'),
            "apply must not introduce bare LF into a CRLF file"
        );
        let expected_after_apply = valid_note.replace(
            "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            "Monetary amounts use integer cents — tier €50 → exact.",
        );
        assert_eq!(after_apply, expected_after_apply);

        // 2. Manual Revert preserves CRLF bytes outside the Star and inside the preserved edit.
        let broken_multiline = format!(
            "> [!star] {} · decision\r\n> Broken line one — tier €50\r\n> broken continuation without period",
            star_a.0
        );
        let valid_star_a_crlf = format!(
            "> [!star] {} · decision\r\n> Monetary amounts use integer cents — tier €50 → exact.",
            star_a.0
        );
        let broken_note = after_apply.replace(&valid_star_a_crlf, &broken_multiline);
        fs::write(&note_path, broken_note.as_bytes()).unwrap();
        let broken_hash = sha256_hex(broken_note.as_bytes());

        let outcome = revert_human_edit_with_store(
            &mut store,
            "proj-crlf",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            &broken_hash,
            true,
        )
        .unwrap();
        let after_revert = fs::read_to_string(&note_path).unwrap();
        assert!(
            after_revert.starts_with(&after_apply),
            "every byte before the appended Human notes entry must be preserved verbatim"
        );
        assert!(
            !after_revert.replace("\r\n", "").contains('\n'),
            "revert must preserve CRLF throughout the file"
        );
        assert!(
            after_revert.contains(&broken_multiline),
            "preserved edit in Human notes must keep its original CRLF line breaks"
        );
        let preserved_file = fs::read_to_string(outcome.local_preservation_path.unwrap()).unwrap();
        assert!(preserved_file.contains(&broken_multiline));
        assert!(!preserved_file.replace("\r\n", "").contains('\n'));

        // 3. Reconcile before pulsation also preserves CRLF and untouched bytes verbatim.
        let second_broken = after_revert.replace(
            "Monetary amounts use integer cents — tier €50 → exact.",
            "Pending edit before pulsation without punctuation",
        );
        fs::write(&note_path, second_broken.as_bytes()).unwrap();
        let reconciled = reconcile_before_pulsation_with_store(
            &mut store,
            "proj-crlf",
            checkout.path(),
            "billing/decisions.md",
            true,
        )
        .unwrap()
        .expect("reconcile reverts pending invalid edit");
        assert_eq!(reconciled.star_state, StarState::Verified);
        let after_reconcile = fs::read_to_string(&note_path).unwrap();
        assert!(after_reconcile.starts_with(&after_revert));
        assert!(!after_reconcile.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn invalid_revision_counting_never_fabricates_slots_isolates_stars_projects_and_resumes() {
        let cfg = default_human_edits_config();

        // 1. Frozen entry point with no proven prior state must count 1 failure and NOT auto-revert
        //    even when caller passes `previous_distinct_failures >= 1` (`4-Q19`).
        let isolated = tempfile::tempdir().unwrap();
        let (_con_id, star_id, valid_single) = seed_single_star_checkout(isolated.path());
        let single_path = isolated.path().join("observatory/billing/order.md");
        let single_broken = valid_single.replace(
            "Shipping is added to the subtotal.",
            "Single real invalid edit without punctuation",
        );
        fs::write(&single_path, &single_broken).unwrap();
        let mut embedder = DummyEmbedder { calls: 0 };
        let first_no_prior =
            process_human_edit(isolated.path(), "billing/order.md", 1, &cfg, &mut embedder)
                .unwrap();
        assert_eq!(first_no_prior.distinct_failure_count, 1);
        assert_eq!(first_no_prior.quarantined_stars, vec![star_id]);
        assert!(first_no_prior.notification.is_none());
        assert_eq!(fs::read_to_string(&single_path).unwrap(), single_broken);

        // 2. Shared HumanEditStore across two projects with identical relative path & Star IDs.
        let proj_a_dir = tempfile::tempdir().unwrap();
        let proj_b_dir = tempfile::tempdir().unwrap();
        let (_con_a, star_a, star_b, valid_a) =
            seed_two_star_decisions_checkout(proj_a_dir.path(), "\n");
        let (_con_b, _, _, valid_b) = seed_two_star_decisions_checkout(proj_b_dir.path(), "\n");
        let note_a = proj_a_dir.path().join("observatory/billing/decisions.md");
        let note_b = proj_b_dir.path().join("observatory/billing/decisions.md");

        let mut store = HumanEditStore::new();
        process_human_edit_with_store(
            &mut store,
            "project-alpha",
            proj_a_dir.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        process_human_edit_with_store(
            &mut store,
            "project-beta",
            proj_b_dir.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();

        // Project alpha: 1st invalid edit on Star A.
        let alpha_a1 = valid_a.replace(
            "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            "Alpha star A first invalid revision",
        );
        fs::write(&note_a, &alpha_a1).unwrap();
        let out_a1 = process_human_edit_with_store(
            &mut store,
            "project-alpha",
            proj_a_dir.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert_eq!(out_a1.distinct_failure_count, 1);
        assert!(out_a1.notification.is_none());
        let inc_a = store
            .active_incident("project-alpha", "billing/decisions.md", &star_a)
            .expect("incident recorded for alpha star A");
        assert!(inc_a.incident_id.starts_with("inc_"));
        assert_eq!(inc_a.observed_invalid_hashes.len(), 1);
        assert!(
            inc_a
                .observed_invalid_hashes
                .iter()
                .all(|h| !h.starts_with("prior-incident-slot-"))
        );

        // Duplicate autosave of the exact same invalid edit stays at 1.
        let out_dup = process_human_edit_with_store(
            &mut store,
            "project-alpha",
            proj_a_dir.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert_eq!(out_dup.distinct_failure_count, 1);
        assert!(out_dup.notification.is_none());

        // 1st invalid edit on Star B in project alpha does NOT push Star A or Star B to 2.
        let alpha_a1_b1 = alpha_a1.replace(
            "Tax rounding applies once per invoice — mode €0.01 → half-even.",
            "Alpha star B first invalid revision",
        );
        fs::write(&note_a, &alpha_a1_b1).unwrap();
        let out_ab = process_human_edit_with_store(
            &mut store,
            "project-alpha",
            proj_a_dir.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert_eq!(out_ab.distinct_failure_count, 1);
        assert_eq!(out_ab.quarantined_stars.len(), 2);
        assert!(out_ab.notification.is_none());

        // Project beta: 1st invalid edit on Star A is isolated from project alpha.
        let beta_a1 = valid_b.replace(
            "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            "Beta star A first invalid revision",
        );
        fs::write(&note_b, &beta_a1).unwrap();
        let out_beta = process_human_edit_with_store(
            &mut store,
            "project-beta",
            proj_b_dir.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert_eq!(out_beta.distinct_failure_count, 1);
        assert!(out_beta.notification.is_none());

        // Resume with serialized snapshot: 2nd distinct invalid edit on alpha Star A auto-reverts Star A only.
        let json = serde_json::to_string(&store.snapshot()).unwrap();
        let decoded: HumanEditStateSnapshot = serde_json::from_str(&json).unwrap();
        let mut resumed = HumanEditStore::from_snapshot(decoded);

        let alpha_a2_b1 = alpha_a1_b1.replace(
            "Alpha star A first invalid revision",
            "Alpha star A second distinct invalid revision",
        );
        fs::write(&note_a, &alpha_a2_b1).unwrap();
        let out_a2 = process_human_edit_with_store(
            &mut resumed,
            "project-alpha",
            proj_a_dir.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert_eq!(out_a2.distinct_failure_count, 2);
        let notif = out_a2.notification.expect("star A auto-reverted");
        assert_eq!(notif.affected_stars, vec![star_a.clone()]);
        assert_eq!(out_a2.quarantined_stars, vec![star_b.clone()]);
        assert!(
            resumed
                .active_incident("project-alpha", "billing/decisions.md", &star_a)
                .is_none()
        );
        assert!(
            resumed
                .active_incident("project-alpha", "billing/decisions.md", &star_b)
                .is_some()
        );

        // Resume WITHOUT sufficient state (fresh empty store): 1 real failure counts as 1, no revert.
        let mut cold_store = HumanEditStore::new();
        let beta_a2 = valid_b.replace(
            "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            "Beta star A after cold restart without state",
        );
        fs::write(&note_b, &beta_a2).unwrap();
        let out_cold = process_human_edit_with_store(
            &mut cold_store,
            "project-beta",
            proj_b_dir.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert_eq!(out_cold.distinct_failure_count, 1);
        assert!(out_cold.notification.is_none());
    }

    #[test]
    fn human_edits_follow_co_r15_states_and_delegate_embedding_residency_with_degradation() {
        struct ResidencyTrackingEmbedder {
            doc_update_calls: Vec<Vec<String>>,
            legacy_keep_alive_calls: Vec<String>,
            fail_updates: bool,
        }

        impl EmbeddingProvider for ResidencyTrackingEmbedder {
            fn embed_batch(
                &mut self,
                inputs: &[String],
                keep_alive: &str,
            ) -> Result<Vec<Vec<f32>>, IndexError> {
                self.legacy_keep_alive_calls.push(keep_alive.to_owned());
                Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
            }

            fn check_model_digest(&mut self) -> Result<String, IndexError> {
                Ok("0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f".to_owned())
            }

            fn embed_document_updates(
                &mut self,
                inputs: &[String],
            ) -> Result<Vec<Vec<f32>>, IndexError> {
                self.doc_update_calls.push(inputs.to_vec());
                if self.fail_updates {
                    return Err(IndexError {
                        code: IndexErrorCode::EmbeddingsUnavailable,
                        message: "Local embedding service unavailable.".to_owned(),
                    });
                }
                Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
            }
        }

        let checkout = tempfile::tempdir().unwrap();
        let preserve_dir = tempfile::tempdir().unwrap();
        let obs = checkout.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        fs::create_dir_all(checkout.path().join("src/billing")).unwrap();
        fs::write(checkout.path().join("src/billing/order.rs"),
            "pub fn calculate_total(subtotal: i32, shipping: i32) -> i32 {\n    subtotal + shipping\n}\n").unwrap();
        fs::write(
            checkout.path().join("src/billing/tax.rs"),
            "pub fn compute_tax(amount: i32, tax_bps: i32) -> i32 {\n    amount * tax_bps\n}\n",
        )
        .unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_none = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R01".to_owned());
        let star_pending = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R02".to_owned());
        let star_concrete = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R03".to_owned());
        let star_also = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R04".to_owned());

        let c_none = format!(
            "> [!star] {} · decision\n> Billing amounts use integer minor units.",
            star_none.0
        );
        let c_pending = format!(
            "> [!star] {} · behavior\n> Pending shipping calculation.\n> coordinates: pending",
            star_pending.0
        );
        let c_concrete = format!(
            "> [!star] {} · behavior\n> Concrete shipping calculation.\n> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::calculate_total` · fp: `subtotal + shipping`",
            star_concrete.0
        );
        let c_also = format!(
            "> [!star] {} · behavior\n> Secondary coordinate rule.\n> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::calculate_total` · fp: `subtotal + shipping`\n> also: `src/billing/tax.rs` · symbol: `crate::billing::tax::compute_tax` · fp: `amount * tax_bps`",
            star_also.0
        );

        let note = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nCalculates order totals.\n\n## Stars\n\n{c_none}\n\n{c_pending}\n\n{c_concrete}\n\n{c_also}\n\n## Human notes\n\nInitial note.\n",
            con_id.0
        );
        let note_path = obs.join("billing/order.md");
        fs::write(&note_path, &note).unwrap();

        for (sid, callout) in [
            (&star_none, &c_none),
            (&star_pending, &c_pending),
            (&star_concrete, &c_concrete),
            (&star_also, &c_also),
        ] {
            let base = compute_star_base(callout, &con_id, "Stars");
            fs::write(
                obs.join(format!(".sky/stars/{}.md", sid.0)),
                render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: sid.clone(),
                    constellation_id: con_id.clone(),
                    base,
                    author: StarAuthor::Agent,
                    origin_pulse: Some("pulse_01".to_owned()),
                    last_pulse: Some("pulse_01".to_owned()),
                }),
            )
            .unwrap();
        }

        let cfg = default_human_edits_config();
        let mut store = HumanEditStore::new();
        let mut embedder = ResidencyTrackingEmbedder {
            doc_update_calls: Vec::new(),
            legacy_keep_alive_calls: Vec::new(),
            fail_updates: false,
        };

        // Observe publication and resolve each concrete Coordinate.
        process_human_edit_with_store(
            &mut store,
            "proj-co",
            checkout.path(),
            "billing/order.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert_eq!(
            store
                .last_valid_star("proj-co", "billing/order.md", &star_none)
                .unwrap()
                .star_state,
            StarState::Verified
        );
        assert_eq!(
            store
                .last_valid_star("proj-co", "billing/order.md", &star_pending)
                .unwrap()
                .star_state,
            StarState::Pending
        );
        assert_eq!(
            store
                .last_valid_star("proj-co", "billing/order.md", &star_concrete)
                .unwrap()
                .star_state,
            StarState::Verified
        );
        assert_eq!(
            store
                .last_valid_star("proj-co", "billing/order.md", &star_also)
                .unwrap()
                .star_state,
            StarState::Verified
        );
        assert!(embedder.doc_update_calls.is_empty());

        // Revert restores the last verified Star.
        let broken_concrete = note.replace(
            "Concrete shipping calculation.",
            "Broken concrete edit without period",
        );
        fs::write(&note_path, &broken_concrete).unwrap();
        let rev_hash = sha256_hex(broken_concrete.as_bytes());
        let reverted = revert_human_edit_with_store(
            &mut store,
            "proj-co",
            checkout.path(),
            preserve_dir.path(),
            "billing/order.md",
            &star_concrete,
            &rev_hash,
            true,
        )
        .unwrap();
        assert_eq!(reverted.star_state, StarState::Verified);

        // Apply with a proven unchanged Coordinate keeps the Star verified.
        let disk_hash = sha256_hex(&fs::read(&note_path).unwrap());
        let applied_concrete = format!(
            "> [!star] {} · behavior\n> Updated concrete shipping calculation.\n> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::calculate_total` · fp: `subtotal + shipping`",
            star_concrete.0
        );
        apply_companion_fix_with_store(
            &mut store,
            "proj-co",
            checkout.path(),
            "billing/order.md",
            &star_concrete,
            &disk_hash,
            &disk_hash,
            &applied_concrete,
        )
        .unwrap();
        assert_eq!(
            store
                .last_valid_star("proj-co", "billing/order.md", &star_concrete)
                .unwrap()
                .star_state,
            StarState::Verified
        );

        // Valid human edit delegates to embed_document_updates (never embed_batch with "0").
        let current_note = fs::read_to_string(&note_path).unwrap();
        let valid_edit = current_note.replace(
            "Pending shipping calculation.",
            "Pending shipping calculation with weight tiers.",
        );
        fs::write(&note_path, &valid_edit).unwrap();
        let ok_outcome = process_human_edit_with_store(
            &mut store,
            "proj-co",
            checkout.path(),
            "billing/order.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert_eq!(ok_outcome.accepted_stars, vec![star_pending.clone()]);
        assert_eq!(ok_outcome.reembedded_stars, vec![star_pending.clone()]);
        assert_eq!(embedder.doc_update_calls.len(), 1);
        assert!(embedder.legacy_keep_alive_calls.is_empty());

        // Human notes-only edit makes zero embedding calls.
        let notes_only = valid_edit.replace("Initial note.", "Updated reminder in English.");
        fs::write(&note_path, &notes_only).unwrap();
        let notes_outcome = process_human_edit_with_store(
            &mut store,
            "proj-co",
            checkout.path(),
            "billing/order.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert!(notes_outcome.reembedded_stars.is_empty());
        assert_eq!(embedder.doc_update_calls.len(), 1);

        // Provider failure degrades gracefully: valid edit accepted on disk, reembedded_stars empty, no ObservatoryIoError.
        embedder.fail_updates = true;
        let degraded_edit = notes_only.replace(
            "Billing amounts use integer minor units.",
            "Billing amounts are stored as integer cents.",
        );
        fs::write(&note_path, &degraded_edit).unwrap();
        let degraded = process_human_edit_with_store(
            &mut store,
            "proj-co",
            checkout.path(),
            "billing/order.md",
            &cfg,
            &mut embedder,
        )
        .expect("provider failure must degrade gracefully without rejecting valid edit");
        assert_eq!(degraded.accepted_stars, vec![star_none.clone()]);
        assert!(degraded.reembedded_stars.is_empty());
        assert_eq!(embedder.doc_update_calls.len(), 2);
        let meta_disk =
            fs::read_to_string(obs.join(format!(".sky/stars/{}.md", star_none.0))).unwrap();
        assert!(meta_disk.contains("human"));
        assert!(
            store
                .last_valid_star("proj-co", "billing/order.md", &star_none)
                .unwrap()
                .raw_callout
                .contains("integer cents")
        );
    }

    #[test]
    fn mixed_a_b_readonly_note_failure_preserves_note_and_sibling_live_metadata() {
        let checkout = tempfile::tempdir().unwrap();
        let (_con_id, _star_a, star_b, valid_note) =
            seed_two_star_decisions_checkout(checkout.path(), "\n");
        let obs = checkout.path().join("observatory");
        let note_path = obs.join("billing/decisions.md");
        let meta_b_path = obs.join(format!(".sky/stars/{}.md", star_b.0));
        let cfg = default_human_edits_config();
        let mut store = HumanEditStore::new();
        let mut embedder = DummyEmbedder { calls: 0 };

        // Observe initial publication of Stars A and B.
        process_human_edit_with_store(
            &mut store,
            "proj-mixed",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();

        // 1st invalid edit on Star A.
        let invalid_a1 = valid_note.replace(
            "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            "First invalid edit on star A without punctuation",
        );
        fs::write(&note_path, &invalid_a1).unwrap();
        let first = process_human_edit_with_store(
            &mut store,
            "proj-mixed",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert_eq!(first.distinct_failure_count, 1);

        // Write 2nd distinct invalid edit on Star A TOGETHER WITH a valid edit on Star B,
        // then mark the Constellation note read-only on Windows.
        let mixed_note = valid_note
            .replace(
                "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
                "Second distinct invalid edit on star A without punctuation",
            )
            .replace(
                "Tax rounding applies once per invoice — mode €0.01 → half-even.",
                "Tax rounding applies once per invoice in integer minor units.",
            );
        fs::write(&note_path, &mixed_note).unwrap();
        let note_before = fs::read(&note_path).unwrap();
        let meta_b_before = fs::read(&meta_b_path).unwrap();
        let store_before = store.snapshot();
        embedder.calls = 0;

        let orig_perms = fs::metadata(&note_path).unwrap().permissions();
        let mut ro_perms = orig_perms.clone();
        ro_perms.set_readonly(true);
        fs::set_permissions(&note_path, ro_perms).unwrap();

        let err = process_human_edit_with_store(
            &mut store,
            "proj-mixed",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap_err();

        fs::set_permissions(&note_path, orig_perms).unwrap();

        assert_eq!(err.code, HumanEditErrorCode::ObservatoryIoError);
        assert_eq!(
            fs::read(&note_path).unwrap(),
            note_before,
            "mixed A/B read-only failure must preserve the note bytes"
        );
        assert_eq!(
            fs::read(&meta_b_path).unwrap(),
            meta_b_before,
            "mixed A/B read-only failure must roll back Star B's live metadata file"
        );
        assert_eq!(
            store.snapshot(),
            store_before,
            "store must remain unchanged after failed publication"
        );
        assert_eq!(embedder.calls, 0);
        assert_eq!(
            fs::read(obs.join(".sky/recovery/.gitignore")).unwrap(),
            b"*\n"
        );
        let remaining_journals = fs::read_dir(obs.join(".sky/recovery"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
            .count();
        assert_eq!(remaining_journals, 0);
    }

    #[test]
    fn revert_preserves_existing_backup_on_io_error_and_crash_replay_never_duplicates_append() {
        let checkout = tempfile::tempdir().unwrap();
        let preserve_dir = tempfile::tempdir().unwrap();
        let (_con_id, star_a, _star_b, valid_note) =
            seed_two_star_decisions_checkout(checkout.path(), "\n");
        let obs = checkout.path().join("observatory");
        let note_path = obs.join("billing/decisions.md");
        let cfg = default_human_edits_config();
        let mut store = HumanEditStore::new();
        let mut embedder = DummyEmbedder { calls: 0 };

        process_human_edit_with_store(
            &mut store,
            "proj-revert-recovery",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();

        let broken_callout_text = "Broken edit on star A without punctuation";
        let broken_note = valid_note.replace(
            "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            broken_callout_text,
        );
        fs::write(&note_path, &broken_note).unwrap();
        let broken_bytes = fs::read(&note_path).unwrap();
        let broken_hash = sha256_hex(&broken_bytes);

        // 1. Pre-populate preserve_path with prior bytes and lock note_path read-only.
        let preserve_path = preserve_dir.path().join(format!(
            "{}-{}.md",
            star_a.0,
            super::sanitize_token_for_filename(&broken_hash)
        ));
        let prior_backup_bytes = b"Prior local preservation bytes that must survive I/O error.\n";
        fs::write(&preserve_path, prior_backup_bytes).unwrap();

        let orig_perms = fs::metadata(&note_path).unwrap().permissions();
        let mut ro_perms = orig_perms.clone();
        ro_perms.set_readonly(true);
        fs::set_permissions(&note_path, ro_perms).unwrap();

        let err = revert_human_edit_with_store(
            &mut store,
            "proj-revert-recovery",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            &broken_hash,
            true,
        )
        .unwrap_err();
        fs::set_permissions(&note_path, orig_perms).unwrap();

        assert_eq!(err.code, HumanEditErrorCode::ObservatoryIoError);
        assert_eq!(fs::read(&note_path).unwrap(), broken_bytes);
        assert_eq!(
            fs::read(&preserve_path).unwrap(),
            prior_backup_bytes,
            "failed Revert must restore pre-existing preservation file bytes verbatim"
        );

        // 2. Simulate crash mid-Revert: Committing journal + preserve_path written, note_path not yet written.
        let edited_callout = format!("> [!star] {} · decision\n> {broken_callout_text}", star_a.0);
        let preservation_entry =
            super::build_human_notes_preservation_entry(&star_a, &edited_callout, "\n");
        let final_doc = super::append_entry_to_human_notes(&valid_note, &preservation_entry, "\n");
        let preserve_target = format!("{preservation_entry}\n");
        let preserve_name = format!(
            "{}-{}.md",
            star_a.0,
            super::sanitize_token_for_filename(&broken_hash)
        );
        let preserve_root_hash =
            crate::observatory::canonical_path_sha256(preserve_dir.path()).unwrap();
        let _journal = crate::observatory::write_interrupted_journal_for_test(
            &obs,
            crate::observatory::RecoveryOperationKind::HumanEditRevert,
            Some(preserve_dir.path()),
            crate::observatory::RecoveryPhase::Committing,
            &[
                crate::observatory::RecoverableWrite {
                    target: crate::observatory::RecoveryTarget::LocalPreservation {
                        file_name: preserve_name,
                        preservation_root_sha256: preserve_root_hash,
                    },
                    expected_bytes: None,
                    target_bytes: preserve_target.into_bytes(),
                },
                crate::observatory::RecoverableWrite {
                    target: crate::observatory::RecoveryTarget::ConstellationNote {
                        relative_path: "billing/decisions.md".to_owned(),
                    },
                    expected_bytes: None,
                    target_bytes: final_doc.as_bytes().to_vec(),
                },
            ],
            1,
        )
        .unwrap();
        // Before recovery: preserve_path updated, note_path still has broken_note.
        assert_eq!(fs::read(&note_path).unwrap(), broken_bytes);

        // 4-Q23: load_observatory_snapshot has no host-trusted preservation root and MUST block fail-closed.
        let blocked = crate::observatory::load_observatory_snapshot(checkout.path()).unwrap_err();
        assert_eq!(
            blocked.code,
            crate::observatory::ObservatoryErrorCode::ObservatoryIoError
        );
        assert_eq!(fs::read(&note_path).unwrap(), broken_bytes);

        // Host recovers interrupted Revert coherently using recover_observatory_with_preservation_root.
        crate::observatory::recover_observatory_with_preservation_root(
            checkout.path(),
            preserve_dir.path(),
        )
        .expect("trusted preservation root recovers interrupted revert");
        let snapshot = crate::observatory::load_observatory_snapshot(checkout.path())
            .expect("load succeeds after authorized revert recovery");
        assert_eq!(snapshot.constellations.len(), 1);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), final_doc);

        // Cold HumanEditStore (having last_valid_stars from pre-crash snapshot, WITHOUT RevertReceipt)
        // replays Revert with the same incident_revision_hash -> succeeds with ZERO duplicate append!
        let mut cold_store = HumanEditStore::from_snapshot(store.snapshot());
        assert!(
            cold_store
                .revert_receipt(
                    "proj-revert-recovery",
                    "billing/decisions.md",
                    &star_a,
                    &broken_hash
                )
                .is_none()
        );
        let replayed = revert_human_edit_with_store(
            &mut cold_store,
            "proj-revert-recovery",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            &broken_hash,
            true,
        )
        .expect("crash-recovered replay must succeed without duplicating append");
        assert_eq!(replayed.star_state, StarState::Verified);
        let disk_after_replay = fs::read_to_string(&note_path).unwrap();
        assert_eq!(disk_after_replay, final_doc);
        assert_eq!(disk_after_replay.matches(broken_callout_text).count(), 1);

        // Any subsequent modification to the note invalidates replaying the old incident token.
        let edited_after = format!("{disk_after_replay}Extra follow-up note.\n");
        fs::write(&note_path, &edited_after).unwrap();
        let stale = revert_human_edit_with_store(
            &mut cold_store,
            "proj-revert-recovery",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            &broken_hash,
            true,
        )
        .unwrap_err();
        assert_eq!(stale.code, HumanEditErrorCode::HumanEditChanged);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), edited_after);
    }

    #[test]
    fn secret_outside_selected_star_or_in_existing_preservation_never_enters_journal_or_preservation()
     {
        let checkout = tempfile::tempdir().unwrap();
        let preserve_dir = tempfile::tempdir().unwrap();
        let (_con_id, star_a, _star_b, valid_note) =
            seed_two_star_decisions_checkout(checkout.path(), "\n");
        let obs = checkout.path().join("observatory");
        let note_path = obs.join("billing/decisions.md");
        let meta_a_path = obs.join(format!(".sky/stars/{}.md", star_a.0));
        let cfg = default_human_edits_config();
        let mut store = HumanEditStore::new();
        let mut embedder = DummyEmbedder { calls: 0 };

        process_human_edit_with_store(
            &mut store,
            "proj-secret-guard",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();

        let secret = format!("{}_{}_{}", "sk", "live", "9".repeat(24));
        let secret_hex = ikore_text_policy::lower_hex(secret.as_bytes());
        let assert_no_recovery_artifacts = |obs_dir: &Path| {
            let rec_dir = obs_dir.join(".sky/recovery");
            if !rec_dir.exists() {
                return;
            }
            for entry in fs::read_dir(&rec_dir).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == ".gitignore" {
                    continue;
                }
                let raw = fs::read_to_string(entry.path()).unwrap_or_default();
                assert!(!raw.contains(&secret), "secret leaked in {name}");
                assert!(!raw.contains(&secret_hex), "hex secret leaked in {name}");
                panic!("unexpected recovery journal created when secret was present: {name}");
            }
        };

        // 1. Star A has a clean broken English edit, while Star B in the same note contains a secret.
        let note_with_sibling_secret = valid_note
            .replace(
                "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
                "Broken star A edit without punctuation",
            )
            .replace(
                "Tax rounding applies once per invoice — mode €0.01 → half-even.",
                &format!("Tax key leaked {secret}."),
            );
        fs::write(&note_path, &note_with_sibling_secret).unwrap();
        let note_bytes = fs::read(&note_path).unwrap();
        let note_hash = sha256_hex(&note_bytes);
        let meta_a_before = fs::read(&meta_a_path).unwrap();

        // Revert targeting Star A MUST block with PreservationBlocked, zero journal, zero preservation file.
        let rev_err = revert_human_edit_with_store(
            &mut store,
            "proj-secret-guard",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            &note_hash,
            true,
        )
        .unwrap_err();
        assert_eq!(rev_err.code, HumanEditErrorCode::PreservationBlocked);
        assert_eq!(fs::read(&note_path).unwrap(), note_bytes);
        assert_eq!(fs::read_dir(preserve_dir.path()).unwrap().count(), 0);
        assert_no_recovery_artifacts(&obs);

        // Apply targeting Star A with clean proposed markdown MUST block with StarSecret and zero journal.
        let clean_proposed = format!(
            "> [!star] {} · decision\n> Clean companion fix for star A.",
            star_a.0
        );
        let apply_err = apply_companion_fix_with_store(
            &mut store,
            "proj-secret-guard",
            checkout.path(),
            "billing/decisions.md",
            &star_a,
            &note_hash,
            &note_hash,
            &clean_proposed,
        )
        .unwrap_err();
        assert_eq!(apply_err.code, HumanEditErrorCode::StarSecret);
        assert_eq!(fs::read(&note_path).unwrap(), note_bytes);
        assert_eq!(fs::read(&meta_a_path).unwrap(), meta_a_before);
        assert_no_recovery_artifacts(&obs);

        // Reconcile before pulsation MUST block with PreservationBlocked and zero journal.
        let rec_err = reconcile_before_pulsation_with_store(
            &mut store,
            "proj-secret-guard",
            checkout.path(),
            "billing/decisions.md",
            true,
        )
        .unwrap_err();
        assert_eq!(rec_err.code, HumanEditErrorCode::PreservationBlocked);
        assert_eq!(fs::read(&note_path).unwrap(), note_bytes);
        assert_no_recovery_artifacts(&obs);

        // 2. Clean note with broken Star A, PLUS a pre-existing preservation file containing a secret:
        //    Revert MUST block with PreservationBlocked without copying pre-existing secret into journal.
        let clean_broken_note = valid_note.replace(
            "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            "Clean broken star A edit without punctuation",
        );
        fs::write(&note_path, &clean_broken_note).unwrap();
        let clean_broken_bytes = fs::read(&note_path).unwrap();
        let clean_broken_hash = sha256_hex(&clean_broken_bytes);
        let preserve_path = preserve_dir.path().join(format!(
            "{}-{}.md",
            star_a.0,
            super::sanitize_token_for_filename(&clean_broken_hash)
        ));
        let pre_existing_secret_backup = format!("Pre-existing backup containing {secret}.\n");
        fs::write(&preserve_path, &pre_existing_secret_backup).unwrap();

        let pre_err = revert_human_edit_with_store(
            &mut store,
            "proj-secret-guard",
            checkout.path(),
            preserve_dir.path(),
            "billing/decisions.md",
            &star_a,
            &clean_broken_hash,
            true,
        )
        .unwrap_err();
        assert_eq!(pre_err.code, HumanEditErrorCode::PreservationBlocked);
        assert_eq!(fs::read(&note_path).unwrap(), clean_broken_bytes);
        assert_eq!(
            fs::read_to_string(&preserve_path).unwrap(),
            pre_existing_secret_backup
        );
        assert_no_recovery_artifacts(&obs);
        fs::remove_file(&preserve_path).unwrap();

        // 3. Item 3 gate: reconcile_before_pulsation on a cold/empty HumanEditStore still enforces
        //    pending recovery when pulsation_uses_constellation == true.
        let wrong_root_journal = crate::observatory::RecoveryJournal {
            format_version: 2,
            tx_id: "tx_cold_gate".to_owned(),
            observatory_root_sha256: "f".repeat(64),
            operation_kind: crate::observatory::RecoveryOperationKind::ObservatoryPublish,
            phase: crate::observatory::RecoveryPhase::Preparing,
            operations: vec![crate::observatory::RecoveryFileOp {
                target: crate::observatory::RecoveryTarget::ConstellationNote {
                    relative_path: "billing/decisions.md".to_owned(),
                },
                original_bytes_hex: None,
                target_bytes_hex: ikore_text_policy::lower_hex(b"ignored"),
            }],
        };
        let rec_dir = obs.join(".sky/recovery");
        fs::create_dir_all(&rec_dir).unwrap();
        fs::write(rec_dir.join(".gitignore"), b"*\n").unwrap();
        let gate_journal_path = rec_dir.join("tx_cold_gate.json");
        fs::write(
            &gate_journal_path,
            serde_json::to_vec(&wrong_root_journal).unwrap(),
        )
        .unwrap();

        let mut cold_store = HumanEditStore::new();
        let cold_err = reconcile_before_pulsation_with_store(
            &mut cold_store,
            "proj-secret-guard",
            checkout.path(),
            "billing/decisions.md",
            true,
        )
        .unwrap_err();
        assert_eq!(cold_err.code, HumanEditErrorCode::ObservatoryIoError);
        fs::remove_file(&gate_journal_path).unwrap();
    }

    #[test]
    fn local_human_deletion_retires_proven_star_after_restart_without_retiring_unproven_orphans_moves_or_conflicts()
     {
        let checkout = tempfile::tempdir().unwrap();
        let (con_id, star_a, star_b, valid_note) =
            seed_two_star_decisions_checkout(checkout.path(), "\n");
        let obs = checkout.path().join("observatory");
        let note_path = obs.join("billing/decisions.md");
        let meta_b_path = obs.join(format!(".sky/stars/{}.md", star_b.0));
        let cfg = default_human_edits_config();

        // A valid published ID can have unknown pulses; the live record still binds it
        // to this Constellation. A record for another Constellation is not evidence of local deletion.
        let StarMetadataRecord::Live { base, .. } = crate::observatory::parse_star_metadata_file(
            &star_b,
            &fs::read_to_string(&meta_b_path).unwrap(),
        )
        .unwrap() else {
            panic!("expected live metadata");
        };
        fs::write(
            &meta_b_path,
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: star_b.clone(),
                constellation_id: con_id.clone(),
                base,
                author: StarAuthor::Human,
                origin_pulse: None,
                last_pulse: None,
            }),
        )
        .unwrap();
        let foreign_orphan = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R92".to_owned());
        let foreign_con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R9Z".to_owned());
        let dummy_base = crate::observatory::StarRevisionBase("b".repeat(64));

        let foreign_meta_path = obs.join(format!(".sky/stars/{}.md", foreign_orphan.0));
        let foreign_meta = render_star_metadata_file(&StarMetadataRecord::Live {
            star_id: foreign_orphan.clone(),
            constellation_id: foreign_con_id.clone(),
            base: dummy_base.clone(),
            author: StarAuthor::Agent,
            origin_pulse: Some("pulse_01".to_owned()),
            last_pulse: Some("pulse_01".to_owned()),
        });
        fs::write(&foreign_meta_path, &foreign_meta).unwrap();

        struct CountingPolicyEmbedder {
            calls: usize,
        }
        impl EmbeddingProvider for CountingPolicyEmbedder {
            fn embed_batch(
                &mut self,
                inputs: &[String],
                _keep_alive: &str,
            ) -> Result<Vec<Vec<f32>>, IndexError> {
                self.calls += 1;
                Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
            }
            fn check_model_digest(&mut self) -> Result<String, IndexError> {
                Ok("digest".to_owned())
            }
            fn document_update_keep_alive(&self) -> Option<&str> {
                Some("15m")
            }
        }

        let mut embedder = CountingPolicyEmbedder { calls: 0 };
        let project = "proj-restart-del";
        let path = "billing/decisions.md";
        let mut original_store = HumanEditStore::new();
        process_human_edit_with_store(
            &mut original_store,
            project,
            checkout.path(),
            path,
            &cfg,
            &mut embedder,
        )
        .unwrap();
        let saved_snapshot = serde_json::to_vec(&original_store.snapshot()).unwrap();

        // A live record alone does not establish that the absence came from this edit.
        let callout_b = format!(
            "\n\n> [!star] {} · decision\n> Tax rounding applies once per invoice — mode €0.01 → half-even.",
            star_b.0
        );
        let note_without_b = valid_note.replace(&callout_b, "");
        assert!(!note_without_b.contains(&star_b.0));

        fs::write(&note_path, &note_without_b).unwrap();
        let orphan_outcome = process_human_edit_with_store(
            &mut HumanEditStore::new(),
            project,
            checkout.path(),
            path,
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert!(orphan_outcome.retired_stars.is_empty());
        assert!(
            fs::read_to_string(&meta_b_path)
                .unwrap()
                .starts_with("live ")
        );

        // A fresh store with the host's previous accepted revision proves the deletion,
        // including when no publication pulse was recorded.
        let mut cold_store =
            HumanEditStore::from_snapshot(serde_json::from_slice(&saved_snapshot).unwrap());
        let first = process_human_edit_with_store(
            &mut cold_store,
            "proj-restart-del",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .expect("cold restart deletion must succeed");
        assert_eq!(first.retired_stars, vec![star_b.clone()]);
        assert_eq!(embedder.calls, 0);
        assert!(
            fs::read_to_string(&meta_b_path)
                .unwrap()
                .starts_with(&format!("tombstone {} {}", star_b.0, con_id.0))
        );
        assert_eq!(
            fs::read_to_string(&foreign_meta_path).unwrap(),
            foreign_meta,
            "foreign-constellation orphan must NOT be retired"
        );

        // Second call is idempotent (no duplicate retirements, zero embeddings).
        let second = process_human_edit_with_store(
            &mut cold_store,
            "proj-restart-del",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert!(second.retired_stars.is_empty());
        assert_eq!(embedder.calls, 0);

        // 2. Ambiguous move: Star A removed from decisions.md and moved into another Constellation
        //    must NOT be retired into a tombstone.
        let other_note_path = obs.join("billing/moved.md");
        let moved_note = format!(
            "---\ntype: decision\nid: {}\ntitle: Moved billing decisions\n---\n## Context\n\nContext.\n\n## Decision\n\n> [!star] {} · decision\n> Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.\n\n## Consequences\n\nConsequences.\n",
            foreign_con_id.0, star_a.0
        );
        fs::write(&other_note_path, &moved_note).unwrap();
        let note_without_a_and_b = format!(
            "---\ntype: decision\nid: {}\ntitle: Billing decisions — € policy\n---\n## Context\n\nContext.\n\n## Decision\n\n## Consequences\n\nConsequences.\n",
            con_id.0
        );
        fs::write(&note_path, &note_without_a_and_b).unwrap();
        let meta_a_path = obs.join(format!(".sky/stars/{}.md", star_a.0));
        let meta_a_before = fs::read_to_string(&meta_a_path).unwrap();

        let mut move_store =
            HumanEditStore::from_snapshot(serde_json::from_slice(&saved_snapshot).unwrap());
        let move_outcome = process_human_edit_with_store(
            &mut move_store,
            "proj-restart-del",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert!(move_outcome.retired_stars.is_empty());
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), meta_a_before);

        // 3. Duplicate ConstellationId across two notes prevents restart-only retirement.
        let dup_con_note = format!(
            "---\ntype: decision\nid: {}\ntitle: Duplicate billing decisions\n---\n## Context\n\nContext.\n\n## Decision\n\n## Consequences\n\nConsequences.\n",
            con_id.0
        );
        fs::write(&other_note_path, &dup_con_note).unwrap();
        let mut dup_store =
            HumanEditStore::from_snapshot(serde_json::from_slice(&saved_snapshot).unwrap());
        let dup_outcome = process_human_edit_with_store(
            &mut dup_store,
            "proj-restart-del",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert!(dup_outcome.retired_stars.is_empty());
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), meta_a_before);
        fs::remove_file(&other_note_path).unwrap();

        // 4. Git conflict markers in the note prevent retirement even when Star A is absent.
        let conflicted_note = format!(
            "---\ntype: decision\nid: {}\ntitle: Billing decisions — € policy\n---\n## Context\n\nContext.\n\n## Decision\n\n## Consequences\n\nConsequences.\n\n## Human notes\n\n<<<<<<< HEAD\nKeep rule.\n=======\nDrop rule.\n>>>>>>> branch\n",
            con_id.0
        );
        fs::write(&note_path, &conflicted_note).unwrap();
        let mut conflict_store =
            HumanEditStore::from_snapshot(serde_json::from_slice(&saved_snapshot).unwrap());
        let conflict_outcome = process_human_edit_with_store(
            &mut conflict_store,
            "proj-restart-del",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert!(conflict_outcome.retired_stars.is_empty());
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), meta_a_before);

        // 5. Invalid Star error in the same note prevents restart-only retirement of another missing Star.
        let star_c = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R93".to_owned());
        let meta_c_path = obs.join(format!(".sky/stars/{}.md", star_c.0));
        fs::write(
            &meta_c_path,
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: star_c.clone(),
                constellation_id: con_id.clone(),
                base: dummy_base.clone(),
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_01".to_owned()),
                last_pulse: Some("pulse_01".to_owned()),
            }),
        )
        .unwrap();
        let broken_note_missing_a = format!(
            "---\ntype: decision\nid: {}\ntitle: Billing decisions — € policy\n---\n## Context\n\nContext.\n\n## Decision\n\n> [!star] {} · decision\n> Broken star C missing terminal punctuation\n\n## Consequences\n\nConsequences.\n",
            con_id.0, star_c.0
        );
        fs::write(&note_path, &broken_note_missing_a).unwrap();
        let mut invalid_store =
            HumanEditStore::from_snapshot(serde_json::from_slice(&saved_snapshot).unwrap());
        let invalid_outcome = process_human_edit_with_store(
            &mut invalid_store,
            "proj-restart-del",
            checkout.path(),
            "billing/decisions.md",
            &cfg,
            &mut embedder,
        )
        .unwrap();
        assert!(invalid_outcome.retired_stars.is_empty());
        assert_eq!(invalid_outcome.quarantined_stars, vec![star_c]);
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), meta_a_before);

        // 6. 4-Q3 fixture (present Star with dummy 64-hex base) loads and processes cleanly without retiring.
        let q3_note = format!(
            "---\ntype: decision\nid: {}\ntitle: Billing decisions — € policy\n---\n## Context\n\nContext.\n\n## Decision\n\n> [!star] {} · decision\n> Billing stores all monetary amounts as integer minor units.\n\n## Consequences\n\nConsequences.\n",
            con_id.0, star_a.0
        );
        fs::write(&note_path, &q3_note).unwrap();
        fs::write(
            &meta_a_path,
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: star_a.clone(),
                constellation_id: con_id.clone(),
                base: dummy_base,
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_01".to_owned()),
                last_pulse: Some("pulse_01".to_owned()),
            }),
        )
        .unwrap();
        fs::remove_file(&meta_c_path).unwrap();
        let q3_snap = crate::observatory::load_observatory_snapshot(checkout.path())
            .expect("4-Q3 fixture loads cleanly");
        assert_eq!(q3_snap.constellations[0].stars.len(), 1);
    }

    #[test]
    fn embedding_provider_runs_outside_locks_uses_declared_policy_or_degrades_without_implicit_keep_alive()
     {
        struct PolicyEmbedder {
            policy: Option<&'static str>,
            calls: Vec<(Vec<String>, String)>,
        }

        impl EmbeddingProvider for PolicyEmbedder {
            fn embed_batch(
                &mut self,
                inputs: &[String],
                keep_alive: &str,
            ) -> Result<Vec<Vec<f32>>, IndexError> {
                self.calls.push((inputs.to_vec(), keep_alive.to_owned()));
                Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
            }

            fn check_model_digest(&mut self) -> Result<String, IndexError> {
                Ok("policy-digest".to_owned())
            }

            fn document_update_keep_alive(&self) -> Option<&str> {
                self.policy
            }
        }

        let cfg = default_human_edits_config();

        // 1. Default provider (document_update_keep_alive() -> None): returns EmbeddingsUnavailable
        //    WITHOUT calling embed_batch (never passes "" or "0"); valid edit stays accepted on disk.
        let checkout_none = tempfile::tempdir().unwrap();
        let (_con_id, star_a, _star_b, valid_note) =
            seed_two_star_decisions_checkout(checkout_none.path(), "\n");
        let note_none = checkout_none
            .path()
            .join("observatory/billing/decisions.md");
        let mut store = HumanEditStore::new();
        let mut no_policy = PolicyEmbedder {
            policy: None,
            calls: Vec::new(),
        };
        process_human_edit_with_store(
            &mut store,
            "proj-policy-none",
            checkout_none.path(),
            "billing/decisions.md",
            &cfg,
            &mut no_policy,
        )
        .unwrap();
        let edit_1 = valid_note.replace(
            "Billing stores all monetary amounts as integer minor units — tier €50 → zero fee.",
            "Billing stores all monetary amounts in integer cents.",
        );
        fs::write(&note_none, &edit_1).unwrap();
        let out_none = process_human_edit_with_store(
            &mut store,
            "proj-policy-none",
            checkout_none.path(),
            "billing/decisions.md",
            &cfg,
            &mut no_policy,
        )
        .expect("missing residency policy degrades gracefully");
        assert_eq!(out_none.accepted_stars, vec![star_a.clone()]);
        assert!(out_none.reembedded_stars.is_empty());
        assert!(
            no_policy.calls.is_empty(),
            "default embed_document_updates without policy must never call embed_batch"
        );

        // 2. Whitespace-only policy also degrades without calling embed_batch.
        let mut blank_policy = PolicyEmbedder {
            policy: Some("   "),
            calls: Vec::new(),
        };
        let edit_2 = edit_1.replace(
            "Billing stores all monetary amounts in integer cents.",
            "Billing stores all monetary amounts in minor currency units.",
        );
        fs::write(&note_none, &edit_2).unwrap();
        let out_blank = process_human_edit_with_store(
            &mut store,
            "proj-policy-none",
            checkout_none.path(),
            "billing/decisions.md",
            &cfg,
            &mut blank_policy,
        )
        .unwrap();
        assert_eq!(out_blank.accepted_stars, vec![star_a.clone()]);
        assert!(out_blank.reembedded_stars.is_empty());
        assert!(blank_policy.calls.is_empty());

        // 3. Declared policy Some("15m") forwards "15m" and the prefixed Star projection (SS-R02, SS-R03) to embed_batch.
        let mut declared = PolicyEmbedder {
            policy: Some("15m"),
            calls: Vec::new(),
        };
        let edit_3 = edit_2.replace(
            "Billing stores all monetary amounts in minor currency units.",
            "Billing stores all monetary amounts as integer minor units with audits.",
        );
        fs::write(&note_none, &edit_3).unwrap();
        let out_declared = process_human_edit_with_store(
            &mut store,
            "proj-policy-none",
            checkout_none.path(),
            "billing/decisions.md",
            &cfg,
            &mut declared,
        )
        .unwrap();
        assert_eq!(out_declared.accepted_stars, vec![star_a.clone()]);
        assert_eq!(out_declared.reembedded_stars, vec![star_a.clone()]);
        assert_eq!(declared.calls.len(), 1);
        assert_eq!(declared.calls[0].1, "15m");
        assert_eq!(
            declared.calls[0].0,
            vec![
                "search_document: Billing decisions — € policy\nDecision\nBilling stores all monetary amounts as integer minor units with audits."
                    .to_owned()
            ]
        );

        // 4. Multi-threaded proof that BOTH checkout_guard AND global human_edit_registry() mutex
        //    are released BEFORE embedder.embed_document_updates is invoked.
        let checkout_a = tempfile::tempdir().unwrap();
        let checkout_b = tempfile::tempdir().unwrap();
        let (_con_a, star_lock_a, valid_a) = seed_single_star_checkout(checkout_a.path());
        let (_con_b, _star_lock_b, valid_b) = seed_single_star_checkout(checkout_b.path());
        let note_a_path = checkout_a.path().join("observatory/billing/order.md");
        let note_b_path = checkout_b.path().join("observatory/billing/order.md");

        let edited_a = valid_a.replace(
            "Shipping is added to the subtotal.",
            "Shipping is added to the subtotal after discount calculation.",
        );
        fs::write(&note_a_path, &edited_a).unwrap();
        let edited_b = valid_b.replace(
            "Review surcharges.",
            "Concurrent human note edit in checkout B.",
        );
        fs::write(&note_b_path, &edited_b).unwrap();

        let (entered_tx, entered_rx) = std::sync::mpsc::channel::<Vec<String>>();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();

        struct BlockingEmbedder {
            entered_tx: std::sync::mpsc::Sender<Vec<String>>,
            release_rx: std::sync::mpsc::Receiver<()>,
        }
        impl EmbeddingProvider for BlockingEmbedder {
            fn embed_batch(
                &mut self,
                inputs: &[String],
                keep_alive: &str,
            ) -> Result<Vec<Vec<f32>>, IndexError> {
                assert_eq!(keep_alive, "10m");
                self.entered_tx.send(inputs.to_vec()).unwrap();
                self.release_rx
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .expect("release signal must arrive promptly");
                Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
            }
            fn check_model_digest(&mut self) -> Result<String, IndexError> {
                Ok("blocking-digest".to_owned())
            }
            fn document_update_keep_alive(&self) -> Option<&str> {
                Some("10m")
            }
        }

        let checkout_a_path = checkout_a.path().to_path_buf();
        let cfg_clone = cfg.clone();
        let handle = std::thread::spawn(move || {
            let mut blocking = BlockingEmbedder {
                entered_tx,
                release_rx,
            };
            process_human_edit(
                &checkout_a_path,
                "billing/order.md",
                0,
                &cfg_clone,
                &mut blocking,
            )
        });

        let observed_inputs = entered_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("worker must enter embed_document_updates");
        assert_eq!(
            observed_inputs,
            vec![
                "search_document: Order billing\nStars\nShipping is added to the subtotal after discount calculation."
                    .to_owned()
            ]
        );

        // While worker is blocked inside embed_document_updates:
        // (a) Same checkout load_observatory_snapshot acquires checkout_guard immediately!
        let snap_a = crate::observatory::load_observatory_snapshot(checkout_a.path())
            .expect("same checkout snapshot must not stall on blocked embedder");
        assert_eq!(
            snap_a.constellations[0].stars[0].text,
            "Shipping is added to the subtotal after discount calculation."
        );

        // (b) Another checkout process_human_edit acquires global human_edit_registry() immediately!
        let mut other_embedder = PolicyEmbedder {
            policy: None,
            calls: Vec::new(),
        };
        let out_b = process_human_edit(
            checkout_b.path(),
            "billing/order.md",
            0,
            &cfg,
            &mut other_embedder,
        )
        .expect("other checkout process_human_edit must not stall on blocked embedder");
        assert!(out_b.reembedded_stars.is_empty());

        release_tx.send(()).unwrap();
        let worker_outcome = handle
            .join()
            .expect("worker thread joined")
            .expect("worker edit succeeded");
        assert_eq!(worker_outcome.accepted_stars, vec![star_lock_a.clone()]);
        assert_eq!(worker_outcome.reembedded_stars, vec![star_lock_a]);
    }

    #[test]
    fn plain_english_catalog_covers_every_human_edit_error_code_without_leaking_codes() {
        // Exhaustive check so adding a new HumanEditErrorCode requires updating ALL and the catalog.
        for &code in HumanEditErrorCode::ALL {
            let wire = code.as_str();
            let direct = code.plain_english_message();
            let mapped = super::plain_english_for_error_code(wire);
            assert_eq!(direct, mapped, "catalog mismatch for {wire}");
            assert!(!direct.trim().is_empty(), "empty phrase for {wire}");
            assert!(
                !direct.contains(wire),
                "plain-English phrase must never expose raw code {wire}: {direct}"
            );
            assert!(
                !direct.contains('_'),
                "plain-English phrase for {wire} should not contain snake_case tokens: {direct}"
            );

            let serialized = serde_json::to_string(&code).expect("serialize error code");
            assert_eq!(
                serialized,
                format!("\"{wire}\""),
                "as_str() must match serde wire code for {code:?}"
            );
        }

        // Verify ALL covers every variant via exhaustive match.
        let check_exhaustive = |code: HumanEditErrorCode| match code {
            HumanEditErrorCode::EnglishRequired
            | HumanEditErrorCode::UnknownStar
            | HumanEditErrorCode::HumanEditChanged
            | HumanEditErrorCode::PreservationBlocked
            | HumanEditErrorCode::ValidBaseUnavailable
            | HumanEditErrorCode::StarSecret
            | HumanEditErrorCode::ObservatoryIoError
            | HumanEditErrorCode::InvalidCoordinates
            | HumanEditErrorCode::FpForbiddenFile
            | HumanEditErrorCode::FpShape
            | HumanEditErrorCode::FpNotFound
            | HumanEditErrorCode::FpNotUnique
            | HumanEditErrorCode::SymbolNotFound
            | HumanEditErrorCode::FpSecret
            | HumanEditErrorCode::SanitizationFailed => true,
        };
        assert_eq!(HumanEditErrorCode::ALL.len(), 15);
        for &code in HumanEditErrorCode::ALL {
            assert!(check_exhaustive(code));
        }

        // Unknown codes fall back to plain English and never echo the raw code.
        let fallback = super::plain_english_for_error_code("completely_unknown_code");
        assert!(!fallback.contains("completely_unknown_code"));
        assert!(!fallback.trim().is_empty());
    }

    #[test]
    fn build_human_edit_notification_aggregates_constellation_errors_and_handles_banners() {
        let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_b = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());

        let first = super::build_human_edit_notification(
            "billing/order.md",
            &[star_a.clone(), star_b.clone(), star_a.clone()],
            &["fp_not_unique", "invalid_star_text", "fp_not_unique"],
            true,
            false,
        );
        assert_eq!(first.constellation_path, "billing/order.md");
        assert_eq!(first.affected_stars, vec![star_a.clone(), star_b.clone()]);
        assert!(first.include_first_time_orientation_card);
        assert!(!first.persistent_red_banner);
        assert!(!first.auto_opened_file);
        assert_eq!(
            first.actions,
            vec![
                super::HumanEditActionButton::OpenFile,
                super::HumanEditActionButton::FixWithCompanion,
                super::HumanEditActionButton::Revert,
            ]
        );
        assert!(!first.plain_english_summary.contains("fp_not_unique"));
        assert!(!first.plain_english_summary.contains("invalid_star_text"));
        assert!(
            first
                .plain_english_summary
                .contains(HumanEditErrorCode::FpNotUnique.plain_english_message())
        );
        assert!(
            first
                .plain_english_summary
                .contains(super::plain_english_for_error_code("invalid_star_text"))
        );
        // Duplicate error code must only appear once.
        assert_eq!(
            first
                .plain_english_summary
                .matches(HumanEditErrorCode::FpNotUnique.plain_english_message())
                .count(),
            1
        );

        let repeat = super::build_human_edit_notification(
            "billing/order.md",
            std::slice::from_ref(&star_a),
            &["english_required"],
            false,
            false,
        );
        assert!(!repeat.include_first_time_orientation_card);
        assert!(!repeat.persistent_red_banner);
        assert_eq!(
            repeat.plain_english_summary,
            super::initial_english_notice()
        );

        let red = super::build_human_edit_notification(
            "billing/order.md",
            &[star_a, star_b],
            &["fp_not_found"],
            true,
            true,
        );
        assert!(red.persistent_red_banner);
        assert!(!red.auto_opened_file);
        assert!(!red.include_first_time_orientation_card);
        assert_eq!(red.actions, vec![super::HumanEditActionButton::Open]);
        assert_eq!(
            red.plain_english_summary,
            "Your edit was preserved in Human notes."
        );
    }

    #[test]
    fn open_observatory_editor_session_emits_notice_only_on_first_edit() {
        struct Recorder(Vec<super::EditorLifecycleEvent>);
        impl super::EditorLifecycleObserver for Recorder {
            fn on_event(&mut self, event: super::EditorLifecycleEvent) {
                self.0.push(event);
            }
        }

        assert_eq!(
            super::initial_english_notice(),
            "Write all Observatory documentation in English, including Human notes."
        );

        let mut first = Recorder(Vec::new());
        super::open_observatory_editor_session("billing/order.md", true, &mut first);
        assert_eq!(
            first.0,
            vec![
                super::EditorLifecycleEvent::NoticeShown(super::initial_english_notice()),
                super::EditorLifecycleEvent::EditStarted("billing/order.md".to_owned()),
            ]
        );

        let mut subsequent = Recorder(Vec::new());
        super::open_observatory_editor_session("billing/order.md", false, &mut subsequent);
        assert_eq!(
            subsequent.0,
            vec![super::EditorLifecycleEvent::EditStarted(
                "billing/order.md".to_owned()
            )]
        );
    }

    #[test]
    fn carry_over_unchanged_constellations_migrates_only_active_incidents_on_unchanged_files() {
        use std::collections::{BTreeMap, HashSet};

        let star_unchanged = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R01".to_owned());
        let star_changed = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R02".to_owned());
        let star_clean = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R03".to_owned());
        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R00".to_owned());
        let base = super::StarRevisionBase("a".repeat(64));

        let mut unchanged_valid = BTreeMap::new();
        unchanged_valid.insert(
            star_unchanged.clone(),
            super::ValidStarSnapshot {
                raw_callout: "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R01 · rule\n> Valid."
                    .to_owned(),
                base: base.clone(),
                star_state: StarState::Verified,
            },
        );
        let mut changed_valid = BTreeMap::new();
        changed_valid.insert(
            star_changed.clone(),
            super::ValidStarSnapshot {
                raw_callout: "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R02 · rule\n> Valid."
                    .to_owned(),
                base: base.clone(),
                star_state: StarState::Verified,
            },
        );
        let mut clean_valid = BTreeMap::new();
        clean_valid.insert(
            star_clean.clone(),
            super::ValidStarSnapshot {
                raw_callout: "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R03 · rule\n> Valid."
                    .to_owned(),
                base,
                star_state: StarState::Verified,
            },
        );

        let previous = HumanEditStore::from_snapshot(super::HumanEditStateSnapshot {
            constellations: vec![
                super::ConstellationEditSnapshot {
                    project_id: "proj-1".to_owned(),
                    constellation_path: "billing/unchanged.md".to_owned(),
                    constellation_id: con_id.clone(),
                    last_valid_stars: unchanged_valid,
                    last_valid_section_bases: BTreeMap::new(),
                    active_incidents: vec![super::StarIncidentRecord {
                        project_id: "proj-1".to_owned(),
                        constellation_path: "billing/unchanged.md".to_owned(),
                        star_id: star_unchanged.clone(),
                        incident_id: "inc-1".to_owned(),
                        observed_invalid_hashes: vec!["h1".to_owned()],
                    }],
                    reverted_incidents: Vec::new(),
                },
                super::ConstellationEditSnapshot {
                    project_id: "proj-1".to_owned(),
                    constellation_path: "billing/changed.md".to_owned(),
                    constellation_id: con_id.clone(),
                    last_valid_stars: changed_valid,
                    last_valid_section_bases: BTreeMap::new(),
                    active_incidents: vec![super::StarIncidentRecord {
                        project_id: "proj-1".to_owned(),
                        constellation_path: "billing/changed.md".to_owned(),
                        star_id: star_changed.clone(),
                        incident_id: "inc-2".to_owned(),
                        observed_invalid_hashes: vec!["h2".to_owned()],
                    }],
                    reverted_incidents: Vec::new(),
                },
                super::ConstellationEditSnapshot {
                    project_id: "proj-1".to_owned(),
                    constellation_path: "billing/clean.md".to_owned(),
                    constellation_id: con_id,
                    last_valid_stars: clean_valid,
                    last_valid_section_bases: BTreeMap::new(),
                    active_incidents: Vec::new(),
                    reverted_incidents: Vec::new(),
                },
            ],
        });

        let mut changed_paths = HashSet::new();
        changed_paths.insert("observatory/billing/changed.md".to_owned());

        let mut next = HumanEditStore::new();
        assert!(next.carry_over_unchanged_constellations(&previous, "proj-1", &changed_paths));
        assert_eq!(
            next.active_incident("proj-1", "billing/unchanged.md", &star_unchanged)
                .map(|i| i.observed_invalid_hashes.len()),
            Some(1)
        );
        assert!(
            next.last_valid_star("proj-1", "billing/unchanged.md", &star_unchanged)
                .is_some()
        );
        assert!(
            next.active_incident("proj-1", "billing/changed.md", &star_changed)
                .is_none(),
            "changed Constellation must reset its failure counter"
        );
        assert!(
            next.last_valid_star("proj-1", "billing/clean.md", &star_clean)
                .is_none(),
            "clean Constellations without active incidents must not leak across HEADs"
        );
    }
}
