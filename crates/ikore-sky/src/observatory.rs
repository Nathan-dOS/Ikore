//! Observatory format contract (`OF-R01`–`OF-R17`).

pub mod agent_stage;
mod embedding_text;
mod recovery_review;

pub(crate) use embedding_text::{clean_embedding_text, embedding_markdown_text};
pub use recovery_review::{
    BlockedJournalTarget, BlockedRecoveryJournal, JournalReviewAction, JournalReviewOutcome,
    ObservatoryScope, RecoveryTargetDiskState, list_blocked_recovery_journals,
    resolve_blocked_recovery_journal,
};

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use ikore_text_policy::agent_output_language::validate_english_prose;
use ikore_text_policy::secret_redactor::detect_secret_spans;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::coordinates::{
    CoordinateError, CoordinateErrorCode, CoordinateSlot, CoordinateSpec, CoordinateSymbolMutation,
};

/// Unique host-issued Constellation identifier (`con_` + canonical uppercase ULID).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ConstellationId(pub String);

/// Unique host-issued Star identifier (`star_` + canonical uppercase ULID).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct StarId(pub String);

/// Opaque SHA-256 revision token of a Star (`OF-R12`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StarRevisionBase(pub String);

/// Opaque SHA-256 revision token of a section's introductory prose (`OF-R17`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SectionRevisionBase(pub String);

/// Closed union of Constellation types (`OF-R02`, `OF-R03`, `D7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConstellationType {
    Feature,
    Component,
    Contract,
    TestSuite,
    Decision,
    Hub,
    Glossary,
}

/// Closed union of Star kinds (`OF-R03`, `OF-R04`, `D3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StarKind {
    Behavior,
    Test,
    Contract,
    Invariant,
    Config,
    DataModel,
    Flow,
    Decision,
    Glossary,
    Gotcha,
}

impl StarKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Behavior => "behavior",
            Self::Test => "test",
            Self::Contract => "contract",
            Self::Invariant => "invariant",
            Self::Config => "config",
            Self::DataModel => "data-model",
            Self::Flow => "flow",
            Self::Decision => "decision",
            Self::Glossary => "glossary",
            Self::Gotcha => "gotcha",
        }
    }
}

/// Base Line relation types (`OF-R07`, `C39`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LineType {
    Contracts,
    TestedBy,
    Affects,
    Link,
}

/// Authorship marker for a Star revision (`OF-R13`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StarAuthor {
    Agent,
    Human,
}

/// Observatory manifest stored in `observatory/sky.toml` (`OF-R14`, `BS-R12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservatoryManifest {
    pub format_version: u32,
}

/// A parsed typed Line (`OF-R07`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StarLine {
    pub line_type: LineType,
    pub target_raw: String,
    pub target_constellation: Option<ConstellationId>,
}

/// A parsed Star inside a Constellation (`OF-R04`–`OF-R06`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Star {
    pub id: StarId,
    pub constellation_id: ConstellationId,
    pub heading: String,
    pub kind: StarKind,
    pub text: String,
    pub primary_coordinate: Option<CoordinateSpec>,
    pub also: Vec<CoordinateSpec>,
    pub lines: Vec<StarLine>,
    pub base: StarRevisionBase,
}

/// A parsed Constellation note (`OF-R02`, `OF-R03`, `OF-R08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Constellation {
    pub id: ConstellationId,
    pub relative_path: String,
    pub constellation_type: ConstellationType,
    pub title: String,
    pub region: Option<String>,
    pub headings: Vec<String>,
    pub stars: Vec<Star>,
    pub lines: Vec<StarLine>,
    pub human_notes: Option<String>,
}

/// Per-Star metadata file representation in `observatory/.sky/stars/<star_id>.md` (`OF-R11`, `OF-R13`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StarMetadataRecord {
    Live {
        star_id: StarId,
        constellation_id: ConstellationId,
        base: StarRevisionBase,
        author: StarAuthor,
        origin_pulse: Option<String>,
        last_pulse: Option<String>,
    },
    Tombstone {
        star_id: StarId,
        constellation_id: ConstellationId,
    },
}

/// Parameters for creating or reusing a Constellation (`OF-R15`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnsureConstellationInput {
    pub relative_path: String,
    pub constellation_type: ConstellationType,
    pub title: String,
    pub region: Option<String>,
}

/// Result of creating or reusing a Constellation (`OF-R15`, `OF-R16`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnsureConstellationResult {
    pub id: ConstellationId,
    pub relative_path: String,
    pub title: String,
    pub created: bool,
}

/// Feature bootstrap input (`OF-R16`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootstrapFeatureInput {
    pub feature_id: String,
    pub source_title: String,
}

/// Request to replace introductory prose of a required H2 section (`OF-R17`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplaceSectionProseInput {
    pub constellation_id: ConstellationId,
    pub heading: String,
    pub section_base: SectionRevisionBase,
    pub new_text: String,
}

/// Single Star mutation in a concurrent publication batch (`OF-R12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarPublishMutation {
    pub star_id: Option<StarId>,
    pub expected_base: Option<StarRevisionBase>,
    pub heading: String,
    pub kind: StarKind,
    pub text: String,
    pub primary_coordinate: Option<CoordinateSpec>,
    pub also: Vec<CoordinateSpec>,
    pub lines: Vec<StarLine>,
    pub author: StarAuthor,
    pub pulse_id: Option<String>,
}

/// Outcome of publishing one or more Star mutations (`OF-R12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishOutcome {
    pub published_stars: Vec<(StarId, StarRevisionBase)>,
    pub conflicts: Vec<(StarId, ObservatoryError)>,
}

/// Provisional Observatory configuration parameters (`OF` table, `C37`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservatoryConfig {
    pub star_min_sentences: usize,
    pub star_max_sentences: usize,
    pub star_max_chars: usize,
    pub max_primary_coordinates: usize,
    pub max_secondary_coordinates: usize,
    pub format_version: u32,
}

/// Deterministic error codes for Observatory validation and publication (`OF-R02`–`OF-R17`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservatoryErrorCode {
    InvalidConstellation,
    MissingSection,
    KindNotAllowed,
    InvalidStar,
    InvalidStarText,
    EnglishRequired,
    InvalidCoordinates,
    InvalidLineTarget,
    InvalidLineType,
    StarSecret,
    SanitizationFailed,
    UnknownStar,
    RetiredStar,
    StarConflict,
    UnsupportedObservatoryFormat,
    ConstellationConflict,
    InvalidSectionText,
    SectionConflict,
    ObservatoryIoError,
}

/// Structured Observatory error with stable code and English message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservatoryError {
    pub code: ObservatoryErrorCode,
    pub message: String,
}

/// Outcome of scanning a checkout's Observatory directory (`OF-R01`, `OF-R11`, `OF-R13`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservatorySnapshot {
    pub manifest: Option<ObservatoryManifest>,
    pub constellations: Vec<Constellation>,
    pub metadata: Vec<StarMetadataRecord>,
}

/// Returns the provisional default Observatory configuration (`C37`).
pub fn default_observatory_config() -> ObservatoryConfig {
    ObservatoryConfig {
        star_min_sentences: 1,
        star_max_sentences: 3,
        star_max_chars: 400,
        max_primary_coordinates: 1,
        max_secondary_coordinates: 2,
        format_version: SUPPORTED_OBSERVATORY_FORMAT_VERSION,
    }
}

/// Checks whether a checkout-relative path must be excluded from CLI workspace snapshots (`OF-R01`, `C25`).
pub fn is_excluded_from_cli_snapshot(relative_path: &str) -> bool {
    is_root_observatory_path(relative_path)
}

/// Whether a checkout-relative path lies under the root `observatory/` directory, compared by
/// path component after lexical normalization (`C25`, `FD3`, `OF-R01`, `1b-Q3`).
///
/// Separators may be `/` or `\`, `.` components are ignored, and `..` is resolved lexically.
/// The comparison ignores ASCII case and trailing dots or spaces, because Windows opens
/// `Observatory.` and `OBSERVATORY` as the same directory. A nested `src/observatory/` is not
/// the root Observatory, and an absolute path or one that climbs above the root is not either.
pub fn is_root_observatory_path(relative_path: &str) -> bool {
    let normalized = relative_path.replace('\\', "/");
    if normalized.starts_with('/') || normalized.as_bytes().get(1) == Some(&b':') {
        return false;
    }
    let mut components: Vec<&str> = Vec::new();
    for component in normalized.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if components.pop().is_none() {
                    return false;
                }
            }
            other => components.push(other),
        }
    }
    components.first().is_some_and(|first| {
        first
            .trim_end_matches(['.', ' '])
            .eq_ignore_ascii_case(OBSERVATORY_DIR)
    })
}

/// Checks whether a project-local source belongs to the Observatory versus personal Companion notes (`OF-R01`, `C30`).
pub fn is_observatory_member(galaxy_root: &Path, candidate_path: &Path) -> bool {
    let rel_to_galaxy = if candidate_path.is_relative() {
        candidate_path.to_path_buf()
    } else if let Ok(stripped) = candidate_path.strip_prefix(galaxy_root) {
        stripped.to_path_buf()
    } else if let (Ok(canon_root), Some(stripped)) = (
        fs::canonicalize(galaxy_root),
        strip_prefix_verbatim_tolerant(galaxy_root, candidate_path),
    ) {
        let _ = canon_root;
        stripped
    } else {
        return false;
    };

    let mut segments: Vec<String> = Vec::new();
    for component in rel_to_galaxy.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                let Some(as_str) = part.to_str() else {
                    return false;
                };
                segments.push(as_str.to_owned());
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }

    let Some((first, rest)) = segments.split_first() else {
        return false;
    };
    if first != "observatory" || rest.is_empty() {
        return false;
    }

    let observatory_rel = rest.join("/");
    if validate_constellation_relative_path(&observatory_rel).is_err() {
        return false;
    }

    let observatory_dir = galaxy_root.join("observatory");
    match fs::symlink_metadata(&observatory_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return false;
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return true,
        Err(_) => return false,
    }

    let mut current = observatory_dir;
    for (idx, segment) in rest.iter().enumerate() {
        current.push(segment);
        let is_last = idx + 1 == rest.len();
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if is_symlink_or_reparse_point(&meta) {
                    return false;
                }
                if is_last {
                    if !meta.is_file() {
                        return false;
                    }
                } else if !meta.is_dir() {
                    return false;
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => return true,
            Err(_) => return false,
        }
    }

    true
}

/// Initializes `observatory/sky.toml` idempotently under the checkout guard (`OF-R14`).
pub fn init_manifest(galaxy_root: &Path) -> Result<ObservatoryManifest, ObservatoryError> {
    let lock = checkout_guard(galaxy_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    init_manifest_unlocked(galaxy_root)
}

/// Returns `true` when `name` is an exact pre-staged target temp file `.sky-tmp-<canonical ULID>` (`5-Q24`).
pub fn is_sky_tmp_file_name(name: &str) -> bool {
    name.strip_prefix(".sky-tmp-")
        .is_some_and(is_canonical_ulid)
}

/// Returns `true` when `name` is an exact pre-staged journal temp file `.sky-stage-<canonical ULID>` (`5-Q24`).
pub fn is_sky_stage_file_name(name: &str) -> bool {
    name.strip_prefix(".sky-stage-")
        .is_some_and(is_canonical_ulid)
}

/// Returns `true` when `name` is any Sky staging temporary file (`.sky-tmp-<ULID>` or `.sky-stage-<ULID>`, `5-Q24`).
pub fn is_sky_staging_temp_file_name(name: &str) -> bool {
    is_sky_tmp_file_name(name) || is_sky_stage_file_name(name)
}

/// Deletes orphaned regular staging files on startup/open recovery without following symlinks or
/// reparse points (`5-Q24`):
/// - anywhere under `observatory_dir`: `.sky-tmp-<canonical ULID>`;
/// - strictly inside `observatory_dir/.sky/recovery/`: `.sky-stage-<canonical ULID>`.
///
/// Only regular files are removed; non-matching names, directories, symlinks, and reparse points
/// are never modified or traversed.
fn cleanup_orphaned_staging_files(observatory_dir: &Path) -> Result<(), ObservatoryError> {
    match fs::symlink_metadata(observatory_dir) {
        Ok(meta) if !is_symlink_or_reparse_point(&meta) && meta.is_dir() => {}
        Ok(_) | Err(_) => return Ok(()),
    }
    let recovery_dir = observatory_dir.join(".sky").join("recovery");
    let mut stack = vec![observatory_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err(observatory_io_error()),
        };
        let in_recovery = dir == recovery_dir;
        for entry in entries {
            let entry = entry.map_err(|_| observatory_io_error())?;
            let path = entry.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(_) => return Err(observatory_io_error()),
            };
            if is_symlink_or_reparse_point(&meta) {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let is_orphan =
                is_sky_tmp_file_name(&name) || (in_recovery && is_sky_stage_file_name(&name));
            if is_orphan {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(err) if err.kind() == ErrorKind::NotFound => {}
                    Err(_) => return Err(observatory_io_error()),
                }
            }
        }
    }
    Ok(())
}

/// Recovers any pending journaled publication in `observatory/.sky/recovery/`, authorizing
/// out-of-Git `Revert` local preservation targets strictly inside the host-trusted
/// `local_preservation_dir` (`OF-R11`, `HE-R11`, `4-Q18`, `4-Q22`, `4-Q23`, `5-Q24`).
pub fn recover_observatory_with_preservation_root(
    galaxy_root: &Path,
    local_preservation_dir: &Path,
) -> Result<(), ObservatoryError> {
    let lock = checkout_guard(galaxy_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    read_valid_manifest_only(galaxy_root)?;
    let observatory_dir = galaxy_root.join("observatory");
    recover_pending_publications(&observatory_dir, Some(local_preservation_dir))?;
    cleanup_orphaned_staging_files(&observatory_dir)
}

/// Recovers any pending journaled publication under an explicit `observatory_root` directory
/// (such as `<checkout>/observatory` for a code project or `<data>/nebulas/<id>/observatory`
/// for a Nebula, `4-Q83`, `5-Q24`).
///
/// A missing or empty Observatory directory succeeds cleanly. When a manifest exists with an
/// unsupported version, pending journals are not replayed so the caller's format check (`BS-R12`)
/// reports `unsupported_observatory_format` without altering files.
pub fn recover_observatory_root_with_preservation_root(
    observatory_root: &Path,
    local_preservation_dir: &Path,
) -> Result<(), ObservatoryError> {
    let guard_root = observatory_root.parent().unwrap_or(observatory_root);
    let lock = checkout_guard(guard_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match fs::symlink_metadata(observatory_root) {
        Ok(meta) if !is_symlink_or_reparse_point(&meta) && meta.is_dir() => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        _ => return Err(unsupported_observatory_format_error()),
    }
    let manifest_path = observatory_root.join("sky.toml");
    let manifest_state = match fs::symlink_metadata(&manifest_path) {
        Ok(meta) if !is_symlink_or_reparse_point(&meta) && meta.is_file() => {
            let bytes = fs::read(&manifest_path).map_err(|_| observatory_io_error())?;
            let text =
                std::str::from_utf8(&bytes).map_err(|_| unsupported_observatory_format_error())?;
            if parse_manifest_version_strict(text) == Some(SUPPORTED_OBSERVATORY_FORMAT_VERSION) {
                Some(true)
            } else {
                Some(false)
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        _ => Some(false),
    };
    match manifest_state {
        Some(false) => return Ok(()),
        None => return cleanup_orphaned_staging_files(observatory_root),
        Some(true) => {}
    }
    recover_pending_publications(observatory_root, Some(local_preservation_dir))?;
    cleanup_orphaned_staging_files(observatory_root)
}

/// Loads all Constellations and `.sky/stars/` metadata from a checkout (`OF-R01`, `OF-R11`, `OF-R13`).
pub fn load_observatory_snapshot(
    galaxy_root: &Path,
) -> Result<ObservatorySnapshot, ObservatoryError> {
    load_observatory_snapshot_with_markdown(galaxy_root).map(|(snapshot, _)| snapshot)
}

type SnapshotAndMarkdown = (ObservatorySnapshot, Vec<(String, String)>);

pub(crate) fn load_observatory_snapshot_with_markdown(
    galaxy_root: &Path,
) -> Result<SnapshotAndMarkdown, ObservatoryError> {
    let lock = checkout_guard(galaxy_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    let observatory_dir = galaxy_root.join("observatory");
    match fs::symlink_metadata(&observatory_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(unsupported_observatory_format_error());
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok((
                ObservatorySnapshot {
                    manifest: None,
                    constellations: Vec::new(),
                    metadata: Vec::new(),
                },
                Vec::new(),
            ));
        }
        Err(_) => return Err(observatory_io_error()),
    }

    let manifest_path = observatory_dir.join("sky.toml");
    let manifest = match fs::symlink_metadata(&manifest_path) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
                return Err(unsupported_observatory_format_error());
            }
            let bytes = fs::read(&manifest_path).map_err(|_| observatory_io_error())?;
            let text =
                std::str::from_utf8(&bytes).map_err(|_| unsupported_observatory_format_error())?;
            parse_manifest_strict(text).ok_or_else(unsupported_observatory_format_error)?
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if dir_contains_any_file_or_link(&observatory_dir)? {
                return Err(unsupported_observatory_format_error());
            }
            return Ok((
                ObservatorySnapshot {
                    manifest: None,
                    constellations: Vec::new(),
                    metadata: Vec::new(),
                },
                Vec::new(),
            ));
        }
        Err(_) => return Err(observatory_io_error()),
    };

    // 4-Q18 / 4-Q22 / 4-Q23 / OF-R11: finish or roll back any interrupted journaled publication before reading.
    // Non-journaled orphan live metadata is intentionally allowed so manual deletions flow to HE-R09/BS-R15.
    recover_pending_publications(&observatory_dir, None)?;

    // OF-R11: read tombstones and per-Star metadata before live Constellation occurrences.
    let metadata = load_star_metadata_records(&observatory_dir)?;
    let retired_ids: HashSet<StarId> = metadata
        .iter()
        .filter_map(|record| match record {
            StarMetadataRecord::Tombstone { star_id, .. } => Some(star_id.clone()),
            StarMetadataRecord::Live { .. } => None,
        })
        .collect();

    let mut discovered_rel_paths = Vec::new();
    collect_constellation_markdown_paths(&observatory_dir, "", &mut discovered_rel_paths)?;
    discovered_rel_paths.sort();

    let config = default_observatory_config();
    let mut raw_constellations: Vec<(String, String)> =
        Vec::with_capacity(discovered_rel_paths.len());
    for rel_path in &discovered_rel_paths {
        let abs_path = observatory_dir.join(rel_path);
        let bytes = fs::read(&abs_path).map_err(|_| observatory_io_error())?;
        let text = std::str::from_utf8(&bytes).map_err(|_| {
            observatory_error(
                ObservatoryErrorCode::InvalidConstellation,
                "Invalid constellation metadata.",
            )
        })?;
        raw_constellations.push((rel_path.clone(), text.to_owned()));
    }

    let known_index = KnownConstellationIndex::from_loaded(
        raw_constellations
            .iter()
            .map(|(rel, md)| (rel.as_str(), Some(md.as_str()))),
    );
    let mut constellations = Vec::with_capacity(raw_constellations.len());
    let mut seen_constellation_ids: HashSet<ConstellationId> = HashSet::new();
    let mut seen_star_ids: HashSet<StarId> = HashSet::new();

    for (rel_path, markdown) in &raw_constellations {
        let parsed = parse_and_validate_constellation_with_index(
            galaxy_root,
            rel_path,
            markdown,
            &known_index,
            &config,
        )
        .map_err(|errs| {
            errs.into_iter().next().unwrap_or_else(|| {
                observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                )
            })
        })?;

        if !seen_constellation_ids.insert(parsed.id.clone()) {
            return Err(observatory_error(
                ObservatoryErrorCode::ConstellationConflict,
                "Constellation path is already in use.",
            ));
        }

        for star in &parsed.stars {
            if retired_ids.contains(&star.id) {
                return Err(observatory_error(
                    ObservatoryErrorCode::RetiredStar,
                    "Star identifier is retired.",
                ));
            }
            if !seen_star_ids.insert(star.id.clone()) {
                return Err(observatory_error(
                    ObservatoryErrorCode::InvalidStar,
                    "Invalid star format.",
                ));
            }
        }

        constellations.push(parsed);
    }

    Ok((
        ObservatorySnapshot {
            manifest: Some(manifest),
            constellations,
            metadata,
        },
        raw_constellations,
    ))
}

/// Parses and validates a single Constellation Markdown document (`OF-R02`–`OF-R09`).
pub fn parse_and_validate_constellation(
    galaxy_root: &Path,
    relative_path: &str,
    markdown: &str,
    known_constellations: &[String],
    config: &ObservatoryConfig,
) -> Result<Constellation, Vec<ObservatoryError>> {
    let known_index = KnownConstellationIndex::new(galaxy_root, known_constellations);
    parse_and_validate_constellation_with_index(
        galaxy_root,
        relative_path,
        markdown,
        &known_index,
        config,
    )
}

fn parse_and_validate_constellation_with_index(
    galaxy_root: &Path,
    relative_path: &str,
    markdown: &str,
    known_index: &KnownConstellationIndex,
    config: &ObservatoryConfig,
) -> Result<Constellation, Vec<ObservatoryError>> {
    if let Err(err) = validate_constellation_relative_path(relative_path) {
        return Err(vec![err]);
    }
    let (frontmatter, body) = match parse_constellation_frontmatter(markdown) {
        Ok(parts) => parts,
        Err(err) => return Err(vec![err]),
    };

    validate_constellation_body(
        galaxy_root,
        relative_path,
        frontmatter,
        body,
        known_index,
        config,
    )
}

pub(crate) fn parse_constellation_against_index_paths(
    galaxy_root: &Path,
    relative_path: &str,
    markdown: &str,
    paths: &HashMap<String, ConstellationId>,
    config: &ObservatoryConfig,
) -> Result<Constellation, Vec<ObservatoryError>> {
    validate_constellation_relative_path(relative_path).map_err(|error| vec![error])?;
    let (frontmatter, body) =
        parse_constellation_frontmatter(markdown).map_err(|error| vec![error])?;
    let index = KnownConstellationIndex::from_ids(paths);
    validate_constellation_body(
        galaxy_root,
        relative_path,
        frontmatter,
        body,
        &index,
        config,
    )
}

fn validate_constellation_body(
    galaxy_root: &Path,
    relative_path: &str,
    frontmatter: ParsedFrontmatter,
    body: String,
    known_index: &KnownConstellationIndex,
    config: &ObservatoryConfig,
) -> Result<Constellation, Vec<ObservatoryError>> {
    let mut errors: Vec<ObservatoryError> = Vec::new();
    if let Err(err) = check_no_secrets(&frontmatter.title) {
        errors.push(err);
    } else if validate_english_prose("constellation title", &frontmatter.title).is_err() {
        errors.push(observatory_error(
            ObservatoryErrorCode::EnglishRequired,
            "Observatory content must be in English.",
        ));
    }

    let (main_body, human_notes) = match split_body_and_human_notes(&body) {
        Ok(parts) => parts,
        Err(err) => {
            errors.push(err);
            return Err(errors);
        }
    };

    if let Some(ref notes_body) = human_notes
        && let Err(err) = validate_human_notes(notes_body)
    {
        errors.push(err);
    }

    let mut parsed_body = parse_main_body_sections_and_stars(
        galaxy_root,
        &frontmatter,
        &main_body,
        known_index,
        config,
    );
    errors.append(&mut parsed_body.errors);

    validate_required_sections_order(
        frontmatter.constellation_type,
        &parsed_body.h2_headings,
        &mut errors,
    );

    if !errors.is_empty() {
        return Err(errors);
    }

    Ok(Constellation {
        id: frontmatter.id,
        relative_path: relative_path.to_owned(),
        constellation_type: frontmatter.constellation_type,
        title: frontmatter.title,
        region: frontmatter.region,
        headings: parsed_body.h2_headings,
        stars: parsed_body.stars,
        lines: parsed_body.lines,
        human_notes,
    })
}

/// Counts sentences and validates prose length and English rules (`OF-R05`).
pub fn validate_star_prose(
    prose_lines: &[&str],
    config: &ObservatoryConfig,
) -> Result<usize, ObservatoryError> {
    let joined = prose_lines.join(" ");
    let text = joined.trim();
    if text.is_empty() {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidStarText,
            "Invalid star text.",
        ));
    }
    if validate_english_prose("star prose", text).is_err() {
        return Err(observatory_error(
            ObservatoryErrorCode::EnglishRequired,
            "Observatory content must be in English.",
        ));
    }

    let sentences = count_prose_sentences(text);
    let scalar_count = text.chars().count();
    if scalar_count > config.star_max_chars
        || sentences < config.star_min_sentences
        || sentences > config.star_max_sentences
    {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidStarText,
            "Invalid star text.",
        ));
    }

    Ok(sentences)
}

/// Validates a `## Human notes` body for English and secrets without mutating its bytes (`OF-R08`).
pub fn validate_human_notes(body: &str) -> Result<(), ObservatoryError> {
    check_no_secrets(body)?;
    if !body.trim().is_empty() && validate_english_prose("human notes", body).is_err() {
        return Err(observatory_error(
            ObservatoryErrorCode::EnglishRequired,
            "Observatory content must be in English.",
        ));
    }
    Ok(())
}

/// Runs fail-closed secret validation over a Star, its Lines, and source lines (`OF-R09`).
pub fn validate_star_secrets(
    star: &Star,
    sanitizer_available: bool,
) -> Result<(), ObservatoryError> {
    if !sanitizer_available {
        return Err(observatory_error(
            ObservatoryErrorCode::SanitizationFailed,
            "Content could not be checked safely.",
        ));
    }

    check_no_secrets(&star.id.0)?;
    check_no_secrets(&star.constellation_id.0)?;
    check_no_secrets(&star.heading)?;
    check_no_secrets(&star.text)?;

    if let Some(ref primary) = star.primary_coordinate {
        check_coordinate_spec_secrets(primary)?;
    }
    for secondary in &star.also {
        check_coordinate_spec_secrets(secondary)?;
    }
    for line in &star.lines {
        check_no_secrets(&line.target_raw)?;
        if let Some(ref target_id) = line.target_constellation {
            check_no_secrets(&target_id.0)?;
        }
    }

    Ok(())
}

/// Issues a new host Constellation ID (`con_` + canonical uppercase ULID, `OF-R10`).
pub fn issue_constellation_id() -> ConstellationId {
    ConstellationId(format!("con_{}", generate_canonical_ulid()))
}

/// Issues a new host Star ID (`star_` + canonical uppercase ULID, `OF-R10`).
pub fn issue_star_id() -> StarId {
    StarId(format!("star_{}", generate_canonical_ulid()))
}

/// Validates a proposed Star ID against active and retired IDs (`OF-R10`, `OF-R11`).
pub fn validate_star_id_reference(
    candidate: &StarId,
    active_ids: &[StarId],
    retired_ids: &[StarId],
) -> Result<(), ObservatoryError> {
    if retired_ids.contains(candidate) {
        return Err(observatory_error(
            ObservatoryErrorCode::RetiredStar,
            "Star identifier is retired.",
        ));
    }
    if !is_valid_star_id(&candidate.0) {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidStar,
            "Invalid star format.",
        ));
    }
    if active_ids.contains(candidate) {
        return Ok(());
    }
    Err(observatory_error(
        ObservatoryErrorCode::UnknownStar,
        "Unknown star reference.",
    ))
}

/// Computes the canonical `base` SHA-256 token for a Star (`OF-R12`).
pub fn compute_star_base(
    callout_markdown: &str,
    constellation_id: &ConstellationId,
    heading_path: &str,
) -> StarRevisionBase {
    compute_star_base_internal(callout_markdown, constellation_id, heading_path)
}

/// Computes the canonical `sectionBase` SHA-256 token for introductory prose (`OF-R17`).
pub fn compute_section_base(
    constellation_id: &ConstellationId,
    heading: &str,
    intro_prose: &str,
) -> SectionRevisionBase {
    let trimmed_intro = normalize_section_intro_prose(intro_prose);
    let mut hasher = Sha256::new();
    hasher.update(constellation_id.0.as_bytes());
    hasher.update(b"\0");
    hasher.update(heading.trim().as_bytes());
    hasher.update(b"\0");
    hasher.update(trimmed_intro.as_bytes());
    let digest = hasher.finalize();
    SectionRevisionBase(ikore_text_policy::lower_hex(&digest))
}

/// Deletes a Star callout and replaces its `.sky/stars/<star_id>.md` file with a tombstone (`OF-R11`).
pub fn delete_star_to_tombstone(
    galaxy_root: &Path,
    constellation_path: &str,
    star_id: &StarId,
    expected_base: &StarRevisionBase,
) -> Result<PathBuf, ObservatoryError> {
    validate_constellation_relative_path(constellation_path)?;
    if !is_valid_star_id(&star_id.0) {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidStar,
            "Invalid star format.",
        ));
    }

    let lock = checkout_guard(galaxy_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    read_valid_manifest_only(galaxy_root)?;

    let observatory_dir = galaxy_root.join("observatory");
    ensure_no_symlinks_under_observatory(&observatory_dir, constellation_path)?;
    ensure_sky_stars_dir_safe(&observatory_dir)?;
    recover_pending_publications(&observatory_dir, None)?;

    let existing_metadata = load_star_metadata_records(&observatory_dir)?;
    if existing_metadata.iter().any(|rec| {
        matches!(
            rec,
            StarMetadataRecord::Tombstone {
                star_id: retired_id,
                ..
            } if retired_id == star_id
        )
    }) {
        return Err(observatory_error(
            ObservatoryErrorCode::RetiredStar,
            "Star identifier is retired.",
        ));
    }

    let note_path = observatory_dir.join(constellation_path);
    let original_note_bytes = match fs::read(&note_path) {
        Ok(b) => b,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidConstellation,
                "Invalid constellation metadata.",
            ));
        }
        Err(_) => return Err(observatory_io_error()),
    };
    let raw_text = std::str::from_utf8(&original_note_bytes).map_err(|_| {
        observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        )
    })?;
    let (updated_note, tombstone) = plan_star_tombstone_text(raw_text, star_id, expected_base)?;
    let stars_dir = observatory_dir.join(".sky").join("stars");
    fs::create_dir_all(&stars_dir).map_err(|_| observatory_io_error())?;

    let meta_path = stars_dir.join(format!("{}.md", star_id.0));
    write_constellation_and_metadata_with_rollback(
        &observatory_dir,
        RecoveryOperationKind::ObservatoryDelete,
        constellation_path,
        &original_note_bytes,
        updated_note.as_bytes(),
        &[(star_id.clone(), tombstone.into_bytes())],
    )?;

    Ok(meta_path)
}

/// Publishes one or more Star mutations with per-Star optimistic concurrency (`OF-R12`, `OF-R13`).
pub fn publish_star_mutations(
    galaxy_root: &Path,
    constellation_path: &str,
    mutations: &[StarPublishMutation],
) -> Result<PublishOutcome, ObservatoryError> {
    validate_constellation_relative_path(constellation_path)?;

    let lock = checkout_guard(galaxy_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    read_valid_manifest_only(galaxy_root)?;

    let observatory_dir = galaxy_root.join("observatory");
    ensure_no_symlinks_under_observatory(&observatory_dir, constellation_path)?;
    ensure_sky_stars_dir_safe(&observatory_dir)?;
    recover_pending_publications(&observatory_dir, None)?;

    let existing_metadata = load_star_metadata_records(&observatory_dir)?;
    let mut retired_ids: HashSet<StarId> = HashSet::new();
    let mut existing_meta_by_id: HashMap<StarId, StarMetadataRecord> = HashMap::new();
    for record in existing_metadata {
        match &record {
            StarMetadataRecord::Tombstone { star_id, .. } => {
                retired_ids.insert(star_id.clone());
                existing_meta_by_id.insert(star_id.clone(), record);
            }
            StarMetadataRecord::Live { star_id, .. } => {
                existing_meta_by_id.insert(star_id.clone(), record);
            }
        }
    }

    let mut known_constellations = Vec::new();
    collect_constellation_markdown_paths(&observatory_dir, "", &mut known_constellations)?;
    known_constellations.sort();
    let other_active_ids = collect_other_constellation_star_ids(
        &observatory_dir,
        constellation_path,
        &known_constellations,
    )?;

    let note_path = observatory_dir.join(constellation_path);
    let original_note_bytes = match fs::read(&note_path) {
        Ok(b) => b,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidConstellation,
                "Invalid constellation metadata.",
            ));
        }
        Err(_) => return Err(observatory_io_error()),
    };
    let raw_text = std::str::from_utf8(&original_note_bytes).map_err(|_| {
        observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        )
    })?;
    check_no_secrets(raw_text)?;
    let (frontmatter, _body) = parse_constellation_frontmatter(raw_text)?;
    let config = default_observatory_config();

    if mutations.is_empty() {
        return Ok(PublishOutcome {
            published_stars: Vec::new(),
            conflicts: Vec::new(),
        });
    }

    let StarMutationPlan {
        text: working_doc,
        published_stars,
        conflicts,
        meta_records: pending_meta_records,
    } = plan_star_mutation_batch(
        galaxy_root,
        constellation_path,
        raw_text,
        &frontmatter,
        mutations,
        &[],
        &StarMutationIdentities {
            retired: &retired_ids,
            other_active: &other_active_ids,
            existing_metadata: &existing_meta_by_id,
        },
        &known_constellations,
        &config,
    )?;

    if published_stars.is_empty() {
        return Ok(PublishOutcome {
            published_stars,
            conflicts,
        });
    }

    let stars_dir = observatory_dir.join(".sky").join("stars");
    fs::create_dir_all(&stars_dir).map_err(|_| observatory_io_error())?;

    let meta_writes: Vec<(StarId, Vec<u8>)> = pending_meta_records
        .into_iter()
        .map(|(id_str, record)| {
            let rendered = render_star_metadata_file(&record);
            (StarId(id_str), rendered.into_bytes())
        })
        .collect();

    write_constellation_and_metadata_with_rollback(
        &observatory_dir,
        RecoveryOperationKind::ObservatoryPublish,
        constellation_path,
        &original_note_bytes,
        working_doc.as_bytes(),
        &meta_writes,
    )?;

    Ok(PublishOutcome {
        published_stars,
        conflicts,
    })
}

/// The IDs a batch of Star mutations must respect (`OF-R11`, `OF-R13`).
pub(crate) struct StarMutationIdentities<'a> {
    pub(crate) retired: &'a HashSet<StarId>,
    pub(crate) other_active: &'a HashSet<StarId>,
    pub(crate) existing_metadata: &'a HashMap<StarId, StarMetadataRecord>,
}

/// A note after a batch of Star mutations, computed in memory (`OF-R12`, `E11`).
pub(crate) struct StarMutationPlan {
    pub(crate) text: String,
    pub(crate) published_stars: Vec<(StarId, StarRevisionBase)>,
    pub(crate) conflicts: Vec<(StarId, ObservatoryError)>,
    pub(crate) meta_records: BTreeMap<String, StarMetadataRecord>,
}

/// Applies Star mutations to a note's current text without writing anything (`OF-R12`, `E11`).
///
/// A new Star takes the ID reserved for its position in `reserved`, when there is one, or a
/// fresh ID otherwise; a reserved ID already in use is refused. The result is validated as a
/// whole note when any Star changed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_star_mutation_batch(
    galaxy_root: &Path,
    constellation_path: &str,
    raw_text: &str,
    frontmatter: &ParsedFrontmatter,
    mutations: &[StarPublishMutation],
    reserved: &[Option<StarId>],
    identities: &StarMutationIdentities<'_>,
    known_constellations: &[String],
    config: &ObservatoryConfig,
) -> Result<StarMutationPlan, ObservatoryError> {
    let known_index = KnownConstellationIndex::new(galaxy_root, known_constellations);
    plan_star_mutation_batch_with_index(
        galaxy_root,
        constellation_path,
        raw_text,
        frontmatter,
        mutations,
        reserved,
        identities,
        &known_index,
        config,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_star_mutation_batch_with_index(
    galaxy_root: &Path,
    constellation_path: &str,
    raw_text: &str,
    frontmatter: &ParsedFrontmatter,
    mutations: &[StarPublishMutation],
    reserved: &[Option<StarId>],
    identities: &StarMutationIdentities<'_>,
    known_index: &KnownConstellationIndex,
    config: &ObservatoryConfig,
) -> Result<StarMutationPlan, ObservatoryError> {
    let mut working_doc = raw_text.to_owned();
    let doc_eol = detect_line_ending(raw_text);
    let mut published_stars: Vec<(StarId, StarRevisionBase)> = Vec::new();
    let mut conflicts: Vec<(StarId, ObservatoryError)> = Vec::new();
    let mut pending_meta_records: BTreeMap<String, StarMetadataRecord> = BTreeMap::new();
    let mut issued_in_batch: HashSet<StarId> = HashSet::new();

    for (position, mutation) in mutations.iter().enumerate() {
        let current_spans = scan_star_callout_spans(&working_doc, &frontmatter.id)?;
        match &mutation.star_id {
            None => {
                if mutation.expected_base.is_some() {
                    return Err(observatory_error(
                        ObservatoryErrorCode::InvalidStar,
                        "Invalid star format.",
                    ));
                }
                let taken = |id: &StarId| {
                    identities.retired.contains(id)
                        || identities.other_active.contains(id)
                        || issued_in_batch.contains(id)
                        || current_spans.iter().any(|s| &s.star_id == id)
                };
                let new_id = match reserved.get(position).cloned().flatten() {
                    Some(id) if is_valid_star_id(&id.0) && !taken(&id) => id,
                    Some(_) => {
                        return Err(observatory_error(
                            ObservatoryErrorCode::InvalidStar,
                            "Invalid star format.",
                        ));
                    }
                    None => {
                        let mut new_id = issue_star_id();
                        while taken(&new_id) {
                            new_id = issue_star_id();
                        }
                        new_id
                    }
                };

                let (insert_offset, heading_path) = find_section_insert_offset(
                    &working_doc,
                    frontmatter.constellation_type,
                    &mutation.heading,
                )?;
                let rendered_callout = validate_and_render_star_mutation(
                    galaxy_root,
                    frontmatter,
                    &new_id,
                    &heading_path,
                    mutation,
                    known_index,
                    config,
                )?;
                working_doc =
                    insert_callout_at_section(&working_doc, insert_offset, &rendered_callout);
                let new_base =
                    compute_star_base_internal(&rendered_callout, &frontmatter.id, &heading_path);
                let origin_pulse = mutation.pulse_id.clone();
                let last_pulse = match mutation.author {
                    StarAuthor::Agent => mutation.pulse_id.clone(),
                    StarAuthor::Human => None,
                };
                pending_meta_records.insert(
                    new_id.0.clone(),
                    StarMetadataRecord::Live {
                        star_id: new_id.clone(),
                        constellation_id: frontmatter.id.clone(),
                        base: new_base.clone(),
                        author: mutation.author,
                        origin_pulse,
                        last_pulse,
                    },
                );
                issued_in_batch.insert(new_id.clone());
                published_stars.push((new_id, new_base));
            }
            Some(target_id) => {
                if identities.retired.contains(target_id) {
                    return Err(observatory_error(
                        ObservatoryErrorCode::RetiredStar,
                        "Star identifier is retired.",
                    ));
                }
                if !is_valid_star_id(&target_id.0) {
                    return Err(observatory_error(
                        ObservatoryErrorCode::InvalidStar,
                        "Invalid star format.",
                    ));
                }
                let Some(existing_span) = current_spans.iter().find(|s| &s.star_id == target_id)
                else {
                    return Err(observatory_error(
                        ObservatoryErrorCode::UnknownStar,
                        "Unknown star reference.",
                    ));
                };
                let Some(ref expected_base) = mutation.expected_base else {
                    return Err(observatory_error(
                        ObservatoryErrorCode::InvalidStar,
                        "Invalid star format.",
                    ));
                };
                if existing_span.base != *expected_base {
                    conflicts.push((
                        target_id.clone(),
                        observatory_error(
                            ObservatoryErrorCode::StarConflict,
                            "Star changed since it was read.",
                        ),
                    ));
                    continue;
                }

                let target_heading_trimmed = mutation.heading.trim();
                let same_location = target_heading_trimmed == existing_span.heading_path
                    || existing_span
                        .enclosing_h2
                        .as_deref()
                        .is_some_and(|h2| h2 == target_heading_trimmed);

                let (next_doc, resolved_heading_path, rendered_callout) = if same_location {
                    let heading_path = existing_span.heading_path.clone();
                    let rendered = validate_and_render_star_mutation(
                        galaxy_root,
                        frontmatter,
                        target_id,
                        &heading_path,
                        mutation,
                        known_index,
                        config,
                    )?;
                    let rendered_for_doc = apply_line_ending(&rendered, doc_eol);
                    let mut next =
                        String::with_capacity(working_doc.len() + rendered_for_doc.len());
                    next.push_str(&working_doc[..existing_span.start_byte]);
                    next.push_str(&rendered_for_doc);
                    next.push_str(&working_doc[existing_span.end_byte..]);
                    (next, heading_path, rendered)
                } else {
                    let without_old = remove_callout_span(&working_doc, existing_span);
                    let (insert_offset, heading_path) = find_section_insert_offset(
                        &without_old,
                        frontmatter.constellation_type,
                        &mutation.heading,
                    )?;
                    let rendered = validate_and_render_star_mutation(
                        galaxy_root,
                        frontmatter,
                        target_id,
                        &heading_path,
                        mutation,
                        known_index,
                        config,
                    )?;
                    let next = insert_callout_at_section(&without_old, insert_offset, &rendered);
                    (next, heading_path, rendered)
                };

                working_doc = next_doc;
                let new_base = compute_star_base_internal(
                    &rendered_callout,
                    &frontmatter.id,
                    &resolved_heading_path,
                );
                let origin_pulse = match pending_meta_records
                    .get(&target_id.0)
                    .or_else(|| identities.existing_metadata.get(target_id))
                {
                    Some(StarMetadataRecord::Live { origin_pulse, .. }) => origin_pulse.clone(),
                    _ => match mutation.author {
                        StarAuthor::Agent => mutation.pulse_id.clone(),
                        StarAuthor::Human => None,
                    },
                };
                let last_pulse = match mutation.author {
                    StarAuthor::Agent => mutation.pulse_id.clone(),
                    StarAuthor::Human => None,
                };
                pending_meta_records.insert(
                    target_id.0.clone(),
                    StarMetadataRecord::Live {
                        star_id: target_id.clone(),
                        constellation_id: frontmatter.id.clone(),
                        base: new_base.clone(),
                        author: mutation.author,
                        origin_pulse,
                        last_pulse,
                    },
                );
                published_stars.push((target_id.clone(), new_base));
            }
        }
    }

    if !published_stars.is_empty() {
        parse_and_validate_constellation_with_index(
            galaxy_root,
            constellation_path,
            &working_doc,
            known_index,
            config,
        )
        .map_err(|errs| {
            errs.into_iter().next().unwrap_or_else(|| {
                observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                )
            })
        })?;
    }
    Ok(StarMutationPlan {
        text: working_doc,
        published_stars,
        conflicts,
        meta_records: pending_meta_records,
    })
}

/// The intro prose of an eligible section replaced in memory, with its new `sectionBase` (`OF-R17`).
pub(crate) fn plan_section_prose_text(
    raw_text: &str,
    input: &ReplaceSectionProseInput,
) -> Result<(String, SectionRevisionBase), ObservatoryError> {
    check_no_secrets(&input.new_text)?;
    let trimmed_new = normalize_section_intro_prose(&input.new_text);
    validate_plain_section_text(&trimmed_new)?;
    check_no_secrets(raw_text)?;
    let (frontmatter, _body) = parse_constellation_frontmatter(raw_text)?;
    if frontmatter.id != input.constellation_id {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        ));
    }

    let heading = input.heading.trim();
    if heading == "Human notes"
        || !required_sections_for_type(frontmatter.constellation_type).contains(&heading)
    {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidSectionText,
            "Expected plain English section text.",
        ));
    }

    let span = locate_section_intro_span(raw_text, heading)?;
    let current_base = compute_section_base(&frontmatter.id, heading, &span.current_trimmed_prose);
    if current_base != input.section_base {
        return Err(observatory_error(
            ObservatoryErrorCode::SectionConflict,
            "Section text changed since it was read.",
        ));
    }

    let prefix = &raw_text[..span.replace_start];
    let suffix = &raw_text[span.replace_end..];
    let eol = if prefix.ends_with("\r\n") {
        "\r\n"
    } else if prefix.ends_with('\n') {
        "\n"
    } else {
        detect_line_ending(raw_text)
    };
    let rendered_new = apply_line_ending(&trimmed_new, eol);
    let mut updated =
        String::with_capacity(prefix.len() + rendered_new.len() + suffix.len() + eol.len() * 4);
    updated.push_str(prefix);
    if !prefix.ends_with('\n') {
        updated.push_str(eol);
    }
    updated.push_str(eol);
    updated.push_str(&rendered_new);
    if suffix.is_empty() {
        updated.push_str(eol);
    } else {
        updated.push_str(eol);
        updated.push_str(eol);
        updated.push_str(suffix);
    }

    let new_base = compute_section_base(&frontmatter.id, heading, &trimmed_new);
    Ok((updated, new_base))
}

/// A note without one Star and the tombstone of that Star, computed in memory (`OF-R11`).
pub(crate) fn plan_star_tombstone_text(
    raw_text: &str,
    star_id: &StarId,
    expected_base: &StarRevisionBase,
) -> Result<(String, String), ObservatoryError> {
    check_no_secrets(raw_text)?;
    let (frontmatter, _body) = parse_constellation_frontmatter(raw_text)?;
    let spans = scan_star_callout_spans(raw_text, &frontmatter.id)?;
    let Some(target_span) = spans.iter().find(|s| &s.star_id == star_id) else {
        return Err(observatory_error(
            ObservatoryErrorCode::UnknownStar,
            "Unknown star reference.",
        ));
    };

    if target_span.base != *expected_base {
        return Err(observatory_error(
            ObservatoryErrorCode::StarConflict,
            "Star changed since it was read.",
        ));
    }

    let updated_note = remove_callout_span(raw_text, target_span);
    let tombstone = render_star_metadata_file(&StarMetadataRecord::Tombstone {
        star_id: star_id.clone(),
        constellation_id: frontmatter.id,
    });
    Ok((updated_note, tombstone))
}

/// Publishes a confirmed change to one Coordinate's symbol using the existing OF-R12 writer.
pub(crate) fn publish_coordinate_symbol_update(
    root: &Path,
    constellation_path: &str,
    star_id: &StarId,
    expected_base: &StarRevisionBase,
    mutation: CoordinateSymbolMutation<'_>,
    check_source: impl FnOnce() -> Result<(), CoordinateError>,
) -> Result<StarRevisionBase, CoordinateError> {
    use crate::coordinates::error as coordinate_error;

    let unknown = || coordinate_error(CoordinateErrorCode::UnknownStar);
    let conflict = || coordinate_error(CoordinateErrorCode::StarConflict);
    if !is_valid_star_id(&star_id.0) {
        return Err(unknown());
    }
    validate_constellation_relative_path(constellation_path)?;
    let guard = checkout_guard(root);
    let _locked = guard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    read_valid_manifest_only(root)?;
    let dir = root.join("observatory");
    ensure_no_symlinks_under_observatory(&dir, constellation_path)?;
    ensure_sky_stars_dir_safe(&dir)?;
    recover_pending_publications(&dir, None)?;

    let read = |path: &Path| {
        fs::read(path).map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                unknown()
            } else {
                observatory_io_error().into()
            }
        })
    };
    let note_bytes = read(&dir.join(constellation_path))?;
    let note = std::str::from_utf8(&note_bytes).map_err(|_| observatory_io_error())?;
    check_no_secrets(note)?;
    let (frontmatter, _) = parse_constellation_frontmatter(note)?;
    let spans = scan_star_callout_spans(note, &frontmatter.id)?;
    let span = spans
        .iter()
        .find(|span| &span.star_id == star_id)
        .ok_or_else(unknown)?;
    if &span.base != expected_base {
        return Err(conflict());
    }

    let meta_path = dir
        .join(".sky")
        .join("stars")
        .join(format!("{}.md", star_id.0));
    let meta_bytes = read(&meta_path)?;
    let mut metadata = parse_star_metadata_file(
        star_id,
        std::str::from_utf8(&meta_bytes).map_err(|_| observatory_io_error())?,
    )?;
    let StarMetadataRecord::Live {
        base,
        constellation_id,
        ..
    } = &mut metadata
    else {
        return Err(unknown());
    };
    if constellation_id != &frontmatter.id || base != expected_base {
        return Err(conflict());
    }

    let callout = &note[span.start_byte..span.end_byte];
    let (range, replacement) = coordinate_symbol_replacement(callout, mutation)?;
    let mut next_callout = callout.to_owned();
    next_callout.replace_range(range, &replacement);
    let next_base = compute_star_base(&next_callout, &frontmatter.id, &span.heading_path);
    *base = next_base.clone();
    let mut updated_note = note.to_owned();
    updated_note.replace_range(span.start_byte..span.end_byte, &next_callout);

    check_source()?;
    execute_recoverable_writes(
        &dir,
        RecoveryOperationKind::ObservatoryPublish,
        None,
        &[
            RecoverableWrite {
                target: RecoveryTarget::ConstellationNote {
                    relative_path: constellation_path.to_owned(),
                },
                expected_bytes: Some(note_bytes),
                target_bytes: updated_note.into_bytes(),
            },
            RecoverableWrite {
                target: RecoveryTarget::StarMetadata {
                    star_id: star_id.clone(),
                },
                expected_bytes: Some(meta_bytes),
                target_bytes: render_star_metadata_file(&metadata).into_bytes(),
            },
        ],
    )?;
    Ok(next_base)
}

fn coordinate_symbol_replacement(
    callout: &str,
    mutation: CoordinateSymbolMutation<'_>,
) -> Result<(std::ops::Range<usize>, String), CoordinateError> {
    use crate::coordinates::error as coordinate_error;

    let invalid = || coordinate_error(CoordinateErrorCode::InvalidCoordinates);
    let mut cursor = 0;
    let mut also_index = 0;
    while cursor < callout.len() {
        let (line, _, after) = next_raw_line(callout, cursor);
        let start = cursor;
        cursor = after;
        let Some(raw) = line.strip_prefix('>') else {
            continue;
        };
        let raw = raw.trim_start();
        let (slot, prefix) = if raw.starts_with("coordinates:") {
            (CoordinateSlot::Primary, "coordinates:")
        } else if raw.starts_with("also:") {
            let slot = CoordinateSlot::Also(also_index);
            also_index += 1;
            (slot, "also:")
        } else {
            continue;
        };
        if slot != mutation.slot {
            continue;
        }
        let rhs = &raw[prefix.len()..];
        let rhs_start = start + line.len() - rhs.len();
        let before = parse_coordinate_rhs(rhs, slot == CoordinateSlot::Primary)?;
        if &before != mutation.before {
            return Err(coordinate_error(CoordinateErrorCode::StarConflict));
        }
        let new_symbol = mutation.symbol.map(format_markdown_code_span);
        let parts = coordinate_segment_ranges(rhs);
        let (range, replacement) = match (parts.as_slice(), new_symbol) {
            ([path, _], Some(symbol)) => (path.end..path.end, format!("· symbol: {symbol} ")),
            ([path, previous, _], None) => (path.end..previous.end, String::new()),
            ([_, previous, _], Some(symbol)) => {
                let field = &rhs[previous.clone()];
                let literal = field
                    .trim_start()
                    .strip_prefix("symbol:")
                    .ok_or_else(invalid)?;
                let start = previous.end - literal.trim_start().len();
                let end = start + literal.trim().len();
                (start..end, symbol)
            }
            _ => return Err(invalid()),
        };
        return Ok((rhs_start + range.start..rhs_start + range.end, replacement));
    }
    Err(invalid())
}

/// Parses a `observatory/.sky/stars/<star_id>.md` file and checks filename/ID parity (`OF-R11`, `OF-R13`).
pub fn parse_star_metadata_file(
    file_name_star_id: &StarId,
    content: &str,
) -> Result<StarMetadataRecord, ObservatoryError> {
    parse_star_metadata_record_internal(file_name_star_id, content)
}

/// Renders a `StarMetadataRecord` to its canonical LF-terminated single-line format (`OF-R11`, `OF-R13`).
pub fn render_star_metadata_file(record: &StarMetadataRecord) -> String {
    match record {
        StarMetadataRecord::Tombstone {
            star_id,
            constellation_id,
        } => format!("tombstone {} {}\n", star_id.0, constellation_id.0),
        StarMetadataRecord::Live {
            star_id,
            constellation_id,
            base,
            author,
            origin_pulse,
            last_pulse,
        } => {
            let author_str = match author {
                StarAuthor::Agent => "agent",
                StarAuthor::Human => "human",
            };
            let origin_str = origin_pulse.as_deref().unwrap_or("-");
            let last_str = last_pulse.as_deref().unwrap_or("-");
            format!(
                "live {} {} {} {} {} {}\n",
                star_id.0, constellation_id.0, base.0, author_str, origin_str, last_str
            )
        }
    }
}

/// Idempotently creates or reuses a Constellation at the given relative path (`OF-R15`).
pub fn ensure_constellation(
    galaxy_root: &Path,
    input: &EnsureConstellationInput,
) -> Result<EnsureConstellationResult, ObservatoryError> {
    check_no_secrets(&input.title)?;
    ensure_constellation_inner(galaxy_root, input, true)
}

/// Bootstraps a brownfield component skeleton Constellation (`OF-R16`).
pub fn bootstrap_brownfield_component(
    galaxy_root: &Path,
    canonical_region: Option<&str>,
    title: &str,
) -> Result<EnsureConstellationResult, ObservatoryError> {
    let (relative_path, region) = match canonical_region {
        None => ("components/index.md".to_owned(), None),
        Some(region_raw) => {
            validate_region_path(region_raw)?;
            (
                format!("components/{region_raw}/index.md"),
                Some(region_raw.to_owned()),
            )
        }
    };
    ensure_constellation(
        galaxy_root,
        &EnsureConstellationInput {
            relative_path,
            constellation_type: ConstellationType::Component,
            title: title.to_owned(),
            region,
        },
    )
}

/// Bootstraps a feature Constellation applying the English and secret fallback title rule (`OF-R16`, `4-Q17`).
/// Relative Observatory path for a Forge feature Constellation (`OF-R14`, `4-Q120`).
pub fn feature_constellation_relative_path(feature_id: &str) -> String {
    format!("features/{}.md", percent_encode_feature_segment(feature_id))
}

pub fn bootstrap_feature_constellation(
    galaxy_root: &Path,
    input: &BootstrapFeatureInput,
) -> Result<EnsureConstellationResult, ObservatoryError> {
    if input.feature_id.is_empty() {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        ));
    }
    let encoded_id = percent_encode_feature_segment(&input.feature_id);
    let relative_path = feature_constellation_relative_path(&input.feature_id);
    let fallback_title = format!("Feature {encoded_id}");

    let spans = detect_secret_spans(&input.source_title).map_err(|_| {
        observatory_error(
            ObservatoryErrorCode::SanitizationFailed,
            "Content could not be checked safely.",
        )
    })?;
    check_no_secrets(&fallback_title)?;

    let source_has_secret = !spans.is_empty();
    let trimmed_source = input.source_title.trim();
    let (chosen_title, validate_title_english) = if !source_has_secret
        && !trimmed_source.is_empty()
        && !trimmed_source.contains(['\r', '\n'])
        && validate_english_prose("feature title", trimmed_source).is_ok()
    {
        (trimmed_source.to_owned(), true)
    } else {
        (fallback_title, false)
    };

    ensure_constellation_inner(
        galaxy_root,
        &EnsureConstellationInput {
            relative_path,
            constellation_type: ConstellationType::Feature,
            title: chosen_title,
            region: None,
        },
        validate_title_english,
    )
}

/// Replaces only the introductory plain-text prose of a required H2 section (`OF-R17`).
pub fn replace_section_prose(
    galaxy_root: &Path,
    constellation_path: &str,
    input: &ReplaceSectionProseInput,
) -> Result<SectionRevisionBase, ObservatoryError> {
    validate_constellation_relative_path(constellation_path)?;
    check_no_secrets(&input.new_text)?;
    validate_plain_section_text(&normalize_section_intro_prose(&input.new_text))?;

    let lock = checkout_guard(galaxy_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    read_valid_manifest_only(galaxy_root)?;

    let observatory_dir = galaxy_root.join("observatory");
    ensure_no_symlinks_under_observatory(&observatory_dir, constellation_path)?;
    recover_pending_publications(&observatory_dir, None)?;

    let target_path = observatory_dir.join(constellation_path);
    let bytes = match fs::read(&target_path) {
        Ok(b) => b,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidConstellation,
                "Invalid constellation metadata.",
            ));
        }
        Err(_) => return Err(observatory_io_error()),
    };
    let raw_text = std::str::from_utf8(&bytes).map_err(|_| {
        observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        )
    })?;
    let (updated, new_base) = plan_section_prose_text(raw_text, input)?;

    write_file_atomically_checked(&target_path, updated.as_bytes(), || {
        if read_optional_file_bytes(&target_path)?.as_deref() != Some(bytes.as_slice()) {
            return Err(observatory_error(
                ObservatoryErrorCode::SectionConflict,
                "Section text changed since it was read.",
            ));
        }
        Ok(())
    })?;
    Ok(new_base)
}

const SUPPORTED_OBSERVATORY_FORMAT_VERSION: u32 = 1;
/// Name of the Observatory directory at the root of a checkout (`OF-R01`).
pub const OBSERVATORY_DIR: &str = "observatory";
const CROCKFORD_BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const OBSERVATORY_IO_ERROR_MESSAGE: &str = "The Observatory could not be read or written.";
const UNSUPPORTED_OBSERVATORY_FORMAT_MESSAGE: &str = "This Observatory format is not supported.";

pub(crate) fn observatory_error(code: ObservatoryErrorCode, message: &str) -> ObservatoryError {
    ObservatoryError {
        code,
        message: message.to_owned(),
    }
}

pub(crate) fn observatory_io_error() -> ObservatoryError {
    observatory_error(
        ObservatoryErrorCode::ObservatoryIoError,
        OBSERVATORY_IO_ERROR_MESSAGE,
    )
}

pub(crate) fn unsupported_observatory_format_error() -> ObservatoryError {
    observatory_error(
        ObservatoryErrorCode::UnsupportedObservatoryFormat,
        UNSUPPORTED_OBSERVATORY_FORMAT_MESSAGE,
    )
}

pub(crate) fn checkout_guard(galaxy_root: &Path) -> Arc<Mutex<()>> {
    static GUARDS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let key = fs::canonicalize(galaxy_root).unwrap_or_else(|_| galaxy_root.to_path_buf());
    let map = GUARDS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut locked = map
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Arc::clone(
        locked
            .entry(key)
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    )
}

fn encode_canonical_ulid(timestamp_ms: u64, random_bytes: [u8; 10]) -> String {
    let ms = timestamp_ms & 0x0000_FFFF_FFFF_FFFF;
    let mut out = [0_u8; 26];
    for (idx, slot) in out.iter_mut().take(10).enumerate() {
        let shift = (9 - idx) * 5;
        *slot = CROCKFORD_BASE32[((ms >> shift) & 0x1F) as usize];
    }

    let mut rand_bits: u128 = 0;
    for byte in random_bytes {
        rand_bits = (rand_bits << 8) | u128::from(byte);
    }
    for (idx, slot) in out.iter_mut().skip(10).enumerate() {
        let shift = (15 - idx) * 5;
        *slot = CROCKFORD_BASE32[((rand_bits >> shift) & 0x1F) as usize];
    }

    String::from_utf8(out.to_vec()).unwrap_or_else(|_| "0".repeat(26))
}

pub(crate) fn generate_canonical_ulid() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u64, |d| (d.as_millis() as u64) & 0x0000_FFFF_FFFF_FFFF);
    let mut random_bytes = [0_u8; 10];
    getrandom::fill(&mut random_bytes).expect("OS CSPRNG unavailable for ULID generation");
    encode_canonical_ulid(ms, random_bytes)
}

pub(crate) fn is_canonical_ulid(body: &str) -> bool {
    let bytes = body.as_bytes();
    bytes.len() == 26
        && (b'0'..=b'7').contains(&bytes[0])
        && bytes[1..].iter().all(|b| CROCKFORD_BASE32.contains(b))
}

pub(crate) fn is_valid_constellation_id(id: &str) -> bool {
    id.strip_prefix("con_").is_some_and(is_canonical_ulid)
}

pub(crate) fn is_valid_star_id(id: &str) -> bool {
    id.strip_prefix("star_").is_some_and(is_canonical_ulid)
}

pub(crate) fn required_sections_for_type(
    constellation_type: ConstellationType,
) -> &'static [&'static str] {
    match constellation_type {
        ConstellationType::Feature => &["Purpose", "Behavior", "Stars"],
        ConstellationType::Component => &["Purpose", "Stars"],
        ConstellationType::Contract => &["Scope", "Contract", "Stars"],
        ConstellationType::TestSuite => &["Scope", "Tests"],
        ConstellationType::Decision => &["Context", "Decision", "Consequences"],
        ConstellationType::Hub => &["Purpose", "Map"],
        ConstellationType::Glossary => &["Terms"],
    }
}

fn constellation_type_as_str(constellation_type: ConstellationType) -> &'static str {
    match constellation_type {
        ConstellationType::Feature => "feature",
        ConstellationType::Component => "component",
        ConstellationType::Contract => "contract",
        ConstellationType::TestSuite => "test-suite",
        ConstellationType::Decision => "decision",
        ConstellationType::Hub => "hub",
        ConstellationType::Glossary => "glossary",
    }
}

fn parse_constellation_type(raw: &str) -> Option<ConstellationType> {
    match raw {
        "feature" => Some(ConstellationType::Feature),
        "component" => Some(ConstellationType::Component),
        "contract" => Some(ConstellationType::Contract),
        "test-suite" => Some(ConstellationType::TestSuite),
        "decision" => Some(ConstellationType::Decision),
        "hub" => Some(ConstellationType::Hub),
        "glossary" => Some(ConstellationType::Glossary),
        _ => None,
    }
}

pub(crate) fn is_symlink_or_reparse_point(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(crate) fn write_file_atomically(path: &Path, bytes: &[u8]) -> Result<(), ObservatoryError> {
    write_file_atomically_checked(path, bytes, || Ok(()))
}

fn write_file_atomically_checked(
    path: &Path,
    bytes: &[u8],
    before_rename: impl FnOnce() -> Result<(), ObservatoryError>,
) -> Result<(), ObservatoryError> {
    let parent = path.parent().ok_or_else(observatory_io_error)?;
    let tmp_name = format!(".sky-tmp-{}", generate_canonical_ulid());
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|_| observatory_io_error())?;
        file.write_all(bytes).map_err(|_| observatory_io_error())?;
        file.sync_all().map_err(|_| observatory_io_error())?;
        drop(file);
        before_rename()?;
        fs::rename(&tmp_path, path).map_err(|_| observatory_io_error())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

pub(crate) fn parse_manifest_version_strict(content: &str) -> Option<u32> {
    let normalized = content.replace("\r\n", "\n");
    let mut format_version: Option<u32> = None;
    for raw_line in normalized.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (key, rest) = trimmed.split_once('=')?;
        if key.trim() != "format_version" {
            return None;
        }
        if format_version.is_some() {
            return None;
        }
        let value_part = rest.split('#').next().map(str::trim)?;
        if value_part.is_empty() || !value_part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let version = value_part.parse::<u32>().ok()?;
        format_version = Some(version);
    }
    format_version
}

fn parse_manifest_strict(content: &str) -> Option<ObservatoryManifest> {
    let version = parse_manifest_version_strict(content)?;
    if version != SUPPORTED_OBSERVATORY_FORMAT_VERSION {
        return None;
    }
    Some(ObservatoryManifest {
        format_version: version,
    })
}

pub(crate) fn dir_contains_any_file_or_link(dir: &Path) -> Result<bool, ObservatoryError> {
    let entries = fs::read_dir(dir).map_err(|_| observatory_io_error())?;
    for entry in entries {
        let entry = entry.map_err(|_| observatory_io_error())?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| observatory_io_error())?;
        if is_symlink_or_reparse_point(&meta) || meta.is_file() {
            return Ok(true);
        }
        if meta.is_dir() && dir_contains_any_file_or_link(&path)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn init_manifest_unlocked(
    galaxy_root: &Path,
) -> Result<ObservatoryManifest, ObservatoryError> {
    let observatory_dir = galaxy_root.join("observatory");
    match fs::symlink_metadata(&observatory_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(unsupported_observatory_format_error());
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            fs::create_dir_all(&observatory_dir).map_err(|_| observatory_io_error())?;
            let manifest_path = observatory_dir.join("sky.toml");
            write_file_atomically(&manifest_path, b"format_version = 1\n")?;
            return Ok(ObservatoryManifest {
                format_version: SUPPORTED_OBSERVATORY_FORMAT_VERSION,
            });
        }
        Err(_) => return Err(observatory_io_error()),
    }

    let manifest_path = observatory_dir.join("sky.toml");
    match fs::symlink_metadata(&manifest_path) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
                return Err(unsupported_observatory_format_error());
            }
            let bytes = fs::read(&manifest_path).map_err(|_| observatory_io_error())?;
            let text =
                std::str::from_utf8(&bytes).map_err(|_| unsupported_observatory_format_error())?;
            let manifest =
                parse_manifest_strict(text).ok_or_else(unsupported_observatory_format_error)?;
            recover_pending_publications(&observatory_dir, None)?;
            Ok(manifest)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if dir_contains_any_file_or_link(&observatory_dir)? {
                return Err(unsupported_observatory_format_error());
            }
            write_file_atomically(&manifest_path, b"format_version = 1\n")?;
            Ok(ObservatoryManifest {
                format_version: SUPPORTED_OBSERVATORY_FORMAT_VERSION,
            })
        }
        Err(_) => Err(observatory_io_error()),
    }
}

pub(crate) fn validate_region_path(region: &str) -> Result<(), ObservatoryError> {
    if region.is_empty()
        || region.starts_with('/')
        || region.ends_with('/')
        || region.contains('\\')
        || region.contains(':')
        || region.chars().any(char::is_control)
    {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        ));
    }
    for segment in region.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidConstellation,
                "Invalid constellation metadata.",
            ));
        }
    }
    Ok(())
}

pub(crate) fn validate_constellation_relative_path(
    relative_path: &str,
) -> Result<(), ObservatoryError> {
    if relative_path.is_empty()
        || relative_path.starts_with('/')
        || relative_path.ends_with('/')
        || relative_path.contains('\\')
        || relative_path.contains(':')
        || relative_path.chars().any(char::is_control)
        || !relative_path.ends_with(".md")
    {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        ));
    }
    let segments: Vec<&str> = relative_path.split('/').collect();
    for segment in &segments {
        if segment.is_empty() || *segment == "." || *segment == ".." || *segment == ".sky" {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidConstellation,
                "Invalid constellation metadata.",
            ));
        }
    }
    let Some(file_name) = segments.last() else {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        ));
    };
    let stem = file_name.strip_suffix(".md").unwrap_or("");
    if stem.is_empty() {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        ));
    }
    Ok(())
}

pub(crate) struct ParsedFrontmatter {
    pub(crate) id: ConstellationId,
    pub(crate) constellation_type: ConstellationType,
    pub(crate) title: String,
    pub(crate) region: Option<String>,
}

fn unquote_yaml_scalar(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(String::new());
    }
    if trimmed.starts_with('"') {
        if trimmed.len() < 2 || !trimmed.ends_with('"') {
            return None;
        }
        return serde_json::from_str::<String>(trimmed).ok();
    }
    if trimmed.starts_with('\'') {
        if trimmed.len() < 2 || !trimmed.ends_with('\'') {
            return None;
        }
        return Some(trimmed[1..trimmed.len() - 1].replace("''", "'"));
    }
    Some(trimmed.to_owned())
}

fn format_yaml_scalar(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value != value.trim()
        || value.starts_with([
            '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%',
            '@', '`',
        ])
        || value.contains(": ")
        || value.contains(" #")
        || value.ends_with(':');
    if needs_quotes {
        serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""))
    } else {
        value.to_owned()
    }
}

pub(crate) fn parse_constellation_frontmatter(
    markdown: &str,
) -> Result<(ParsedFrontmatter, String), ObservatoryError> {
    let normalized = markdown.replace("\r\n", "\n");
    let invalid = || {
        observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        )
    };
    let rest = normalized.strip_prefix("---\n").ok_or_else(invalid)?;
    let (frontmatter_raw, body) = if let Some(idx) = rest.find("\n---\n") {
        (&rest[..idx], &rest[idx + 5..])
    } else if let Some(fm) = rest.strip_suffix("\n---") {
        (fm, "")
    } else {
        return Err(invalid());
    };

    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut id_val: Option<String> = None;
    let mut type_val: Option<String> = None;
    let mut title_val: Option<String> = None;
    let mut region_val: Option<String> = None;

    for raw_line in frontmatter_raw.lines() {
        if raw_line.trim().is_empty() {
            continue;
        }
        let (key_raw, val_raw) = raw_line.split_once(':').ok_or_else(invalid)?;
        let key = key_raw.trim();
        if key.is_empty() || !seen_keys.insert(key.to_owned()) {
            return Err(invalid());
        }
        let value = unquote_yaml_scalar(val_raw).ok_or_else(invalid)?;
        match key {
            "id" => id_val = Some(value),
            "type" => type_val = Some(value),
            "title" => title_val = Some(value),
            "region" => region_val = Some(value),
            _ => return Err(invalid()),
        }
    }

    let id_str = id_val.ok_or_else(invalid)?;
    if !is_valid_constellation_id(&id_str) {
        return Err(invalid());
    }
    let type_str = type_val.ok_or_else(invalid)?;
    let constellation_type = parse_constellation_type(&type_str).ok_or_else(invalid)?;
    let title = title_val.ok_or_else(invalid)?;
    if title.trim().is_empty() || title.contains(['\r', '\n']) {
        return Err(invalid());
    }
    if let Some(ref region) = region_val {
        validate_region_path(region)?;
    }

    Ok((
        ParsedFrontmatter {
            id: ConstellationId(id_str),
            constellation_type,
            title,
            region: region_val,
        },
        body.to_owned(),
    ))
}

pub(crate) fn ensure_no_symlinks_under_observatory(
    observatory_dir: &Path,
    relative_path: &str,
) -> Result<(), ObservatoryError> {
    let mut current = observatory_dir.to_path_buf();
    for segment in relative_path.split('/') {
        current.push(segment);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if is_symlink_or_reparse_point(&meta) {
                    return Err(observatory_error(
                        ObservatoryErrorCode::InvalidConstellation,
                        "Invalid constellation metadata.",
                    ));
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => break,
            Err(_) => return Err(observatory_io_error()),
        }
    }
    Ok(())
}

fn render_constellation_skeleton(
    id: &ConstellationId,
    constellation_type: ConstellationType,
    title: &str,
    region: Option<&str>,
) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    let _ = writeln!(
        out,
        "type: {}",
        constellation_type_as_str(constellation_type)
    );
    let _ = writeln!(out, "id: {}", id.0);
    let _ = writeln!(out, "title: {}", format_yaml_scalar(title));
    if let Some(region_val) = region {
        let _ = writeln!(out, "region: {}", format_yaml_scalar(region_val));
    }
    out.push_str("---\n");
    for (idx, heading) in required_sections_for_type(constellation_type)
        .iter()
        .enumerate()
    {
        if idx > 0 {
            out.push('\n');
        }
        let _ = writeln!(out, "## {heading}");
    }
    out
}

fn ensure_constellation_inner(
    galaxy_root: &Path,
    input: &EnsureConstellationInput,
    validate_title_english: bool,
) -> Result<EnsureConstellationResult, ObservatoryError> {
    validate_constellation_relative_path(&input.relative_path)?;
    if let Some(ref region) = input.region {
        validate_region_path(region)?;
    }
    if input.title.trim().is_empty() || input.title.contains(['\r', '\n']) {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        ));
    }

    let lock = checkout_guard(galaxy_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    init_manifest_unlocked(galaxy_root)?;

    let observatory_dir = galaxy_root.join("observatory");
    ensure_no_symlinks_under_observatory(&observatory_dir, &input.relative_path)?;

    let target_path = observatory_dir.join(&input.relative_path);
    match fs::symlink_metadata(&target_path) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
                return Err(observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                ));
            }
            let bytes = fs::read(&target_path).map_err(|_| observatory_io_error())?;
            let content = std::str::from_utf8(&bytes).map_err(|_| {
                observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                )
            })?;
            let (existing, _body) = parse_constellation_frontmatter(content)?;
            if existing.constellation_type != input.constellation_type
                || existing.region != input.region
            {
                return Err(observatory_error(
                    ObservatoryErrorCode::ConstellationConflict,
                    "Constellation path is already in use.",
                ));
            }
            return Ok(EnsureConstellationResult {
                id: existing.id,
                relative_path: input.relative_path.clone(),
                title: existing.title,
                created: false,
            });
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(observatory_io_error()),
    }

    let spans = detect_secret_spans(&input.title).map_err(|_| {
        observatory_error(
            ObservatoryErrorCode::SanitizationFailed,
            "Content could not be checked safely.",
        )
    })?;
    if !spans.is_empty() {
        return Err(observatory_error(
            ObservatoryErrorCode::StarSecret,
            "Star contains protected content.",
        ));
    }
    if validate_title_english
        && validate_english_prose("constellation title", &input.title).is_err()
    {
        return Err(observatory_error(
            ObservatoryErrorCode::EnglishRequired,
            "Observatory content must be in English.",
        ));
    }

    if let Some(parent) = target_path.parent() {
        fs::create_dir_all(parent).map_err(|_| observatory_io_error())?;
    }

    let id = issue_constellation_id();
    let rendered = render_constellation_skeleton(
        &id,
        input.constellation_type,
        &input.title,
        input.region.as_deref(),
    );
    write_file_atomically(&target_path, rendered.as_bytes())?;

    Ok(EnsureConstellationResult {
        id,
        relative_path: input.relative_path.clone(),
        title: input.title.clone(),
        created: true,
    })
}

fn percent_encode_feature_segment(feature_id: &str) -> String {
    let mut encoded = String::with_capacity(feature_id.len());
    for &byte in feature_id.as_bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn strip_prefix_verbatim_tolerant(root: &Path, candidate: &Path) -> Option<PathBuf> {
    let root_str = root.to_string_lossy();
    let cand_str = candidate.to_string_lossy();
    let root_norm = root_str
        .strip_prefix(r"\\?\")
        .unwrap_or(&root_str)
        .replace('\\', "/");
    let cand_norm = cand_str
        .strip_prefix(r"\\?\")
        .unwrap_or(&cand_str)
        .replace('\\', "/");
    let root_trimmed = root_norm.trim_end_matches('/');
    let rest = cand_norm.strip_prefix(root_trimmed)?;
    let rest = rest.strip_prefix('/')?;
    Some(PathBuf::from(rest))
}

pub(crate) fn check_no_secrets(text: &str) -> Result<(), ObservatoryError> {
    let spans = detect_secret_spans(text).map_err(|_| {
        observatory_error(
            ObservatoryErrorCode::SanitizationFailed,
            "Content could not be checked safely.",
        )
    })?;
    if !spans.is_empty() {
        return Err(observatory_error(
            ObservatoryErrorCode::StarSecret,
            "Star contains protected content.",
        ));
    }
    Ok(())
}

fn check_coordinate_spec_secrets(spec: &CoordinateSpec) -> Result<(), ObservatoryError> {
    match spec {
        CoordinateSpec::Pending => Ok(()),
        CoordinateSpec::Concrete { path, symbol, fp } => {
            check_no_secrets(path)?;
            if let Some(sym) = symbol {
                check_no_secrets(sym)?;
            }
            check_no_secrets(fp)?;
            Ok(())
        }
    }
}

fn check_source_lines_for_fp_secrets(
    galaxy_root: &Path,
    spec: &CoordinateSpec,
) -> Result<(), ObservatoryError> {
    let CoordinateSpec::Concrete { path, fp, .. } = spec else {
        return Ok(());
    };
    if validate_region_path(path).is_err() || fp.is_empty() {
        return Ok(());
    }
    let mut current = galaxy_root.to_path_buf();
    for segment in path.split('/') {
        current.push(segment);
        match fs::symlink_metadata(&current) {
            Ok(meta) => {
                if is_symlink_or_reparse_point(&meta) {
                    return Ok(());
                }
            }
            Err(_) => return Ok(()),
        }
    }
    let Ok(meta) = fs::symlink_metadata(&current) else {
        return Ok(());
    };
    if !meta.is_file() {
        return Ok(());
    }
    let Ok(bytes) = fs::read(&current) else {
        return Ok(());
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Ok(());
    };
    for physical_line in text.lines() {
        let stripped = physical_line.strip_suffix('\r').unwrap_or(physical_line);
        if stripped.contains(fp.as_str()) {
            check_no_secrets(stripped)?;
        }
    }
    Ok(())
}

fn collect_ignored_abbreviation_dots(text: &str) -> HashSet<usize> {
    let mut ignored = HashSet::new();
    let bytes = text.as_bytes();
    if bytes.len() < 4 {
        return ignored;
    }
    for p in 0..=(bytes.len() - 4) {
        if !text.is_char_boundary(p) || !text.is_char_boundary(p + 4) {
            continue;
        }
        let b0 = bytes[p].to_ascii_lowercase();
        let b1 = bytes[p + 1];
        let b2 = bytes[p + 2].to_ascii_lowercase();
        let b3 = bytes[p + 3];
        let is_abbrev = (b0 == b'e' && b1 == b'.' && b2 == b'g' && b3 == b'.')
            || (b0 == b'i' && b1 == b'.' && b2 == b'e' && b3 == b'.');
        if !is_abbrev {
            continue;
        }
        let prev_ok = text[..p]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        let next_ok = text[p + 4..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric() && c != '_');
        if !prev_ok || !next_ok {
            continue;
        }
        ignored.insert(p + 1);
        let reaches_end = text[p + 4..].chars().all(|c| matches!(c, '.' | '?' | '!'));
        if !reaches_end {
            ignored.insert(p + 3);
        }
    }
    ignored
}

fn count_prose_sentences(text: &str) -> usize {
    let ignored = collect_ignored_abbreviation_dots(text);
    let mut sentences = 0_usize;
    let mut iter = text.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if matches!(ch, '.' | '?' | '!') && !ignored.contains(&idx) {
            let mut end = idx + ch.len_utf8();
            while let Some(&(next_idx, next_ch)) = iter.peek() {
                if matches!(next_ch, '.' | '?' | '!') && !ignored.contains(&next_idx) {
                    end = next_idx + next_ch.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
            let followed_by_boundary = end == text.len()
                || iter
                    .peek()
                    .is_some_and(|&(_, next_ch)| next_ch.is_whitespace());
            if followed_by_boundary {
                sentences += 1;
            }
        }
    }
    sentences
}

pub(crate) fn compute_star_base_internal(
    callout_markdown: &str,
    constellation_id: &ConstellationId,
    heading_path: &str,
) -> StarRevisionBase {
    let normalized = callout_markdown.replace("\r\n", "\n");
    let callout_trimmed = normalized.trim_end_matches('\n');
    let mut hasher = Sha256::new();
    hasher.update(callout_trimmed.as_bytes());
    hasher.update(b"\0");
    hasher.update(constellation_id.0.as_bytes());
    hasher.update(b"\0");
    hasher.update(heading_path.as_bytes());
    let digest = hasher.finalize();
    StarRevisionBase(ikore_text_policy::lower_hex(&digest))
}

pub(crate) fn is_lower_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn parse_star_metadata_record_internal(
    file_name_star_id: &StarId,
    content: &str,
) -> Result<StarMetadataRecord, ObservatoryError> {
    let invalid_star =
        || observatory_error(ObservatoryErrorCode::InvalidStar, "Invalid star format.");
    if !is_valid_star_id(&file_name_star_id.0) {
        return Err(invalid_star());
    }

    let normalized = content.replace("\r\n", "\n");
    let line = normalized.strip_suffix('\n').unwrap_or(&normalized);
    if line.is_empty() || line.contains('\n') || line.contains('=') {
        return Err(invalid_star());
    }

    let parts: Vec<&str> = line.split(' ').collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || p.chars().any(char::is_whitespace))
    {
        return Err(invalid_star());
    }

    match parts.as_slice() {
        ["tombstone", star_id_raw, con_id_raw] => {
            if *star_id_raw != file_name_star_id.0 || !is_valid_star_id(star_id_raw) {
                return Err(invalid_star());
            }
            if !is_valid_constellation_id(con_id_raw) {
                return Err(observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                ));
            }
            Ok(StarMetadataRecord::Tombstone {
                star_id: StarId((*star_id_raw).to_owned()),
                constellation_id: ConstellationId((*con_id_raw).to_owned()),
            })
        }
        [
            "live",
            star_id_raw,
            con_id_raw,
            base_raw,
            author_raw,
            origin_raw,
            last_raw,
        ] => {
            if *star_id_raw != file_name_star_id.0 || !is_valid_star_id(star_id_raw) {
                return Err(invalid_star());
            }
            if !is_valid_constellation_id(con_id_raw) {
                return Err(observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                ));
            }
            if !is_lower_sha256_hex(base_raw) {
                return Err(invalid_star());
            }
            let author = match *author_raw {
                "agent" => StarAuthor::Agent,
                "human" => StarAuthor::Human,
                _ => return Err(invalid_star()),
            };
            let origin_pulse = if *origin_raw == "-" {
                None
            } else {
                Some((*origin_raw).to_owned())
            };
            let last_pulse = if *last_raw == "-" {
                None
            } else {
                Some((*last_raw).to_owned())
            };
            Ok(StarMetadataRecord::Live {
                star_id: StarId((*star_id_raw).to_owned()),
                constellation_id: ConstellationId((*con_id_raw).to_owned()),
                base: StarRevisionBase((*base_raw).to_owned()),
                author,
                origin_pulse,
                last_pulse,
            })
        }
        _ => Err(invalid_star()),
    }
}

pub(crate) fn load_star_metadata_records(
    observatory_dir: &Path,
) -> Result<Vec<StarMetadataRecord>, ObservatoryError> {
    let sky_dir = observatory_dir.join(".sky");
    match fs::symlink_metadata(&sky_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(observatory_io_error()),
    }

    let stars_dir = sky_dir.join("stars");
    match fs::symlink_metadata(&stars_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(observatory_io_error()),
    }

    let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();
    let entries = fs::read_dir(&stars_dir).map_err(|_| observatory_io_error())?;
    for entry in entries {
        let entry = entry.map_err(|_| observatory_io_error())?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| observatory_io_error())?;
        if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidStar,
                "Invalid star format.",
            ));
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidStar,
                "Invalid star format.",
            ));
        };
        if name.starts_with(".sky-tmp-") {
            continue;
        }
        files.insert(name, path);
    }

    let mut records = Vec::with_capacity(files.len());
    for (name, path) in files {
        let Some(stem) = name.strip_suffix(".md") else {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidStar,
                "Invalid star format.",
            ));
        };
        let bytes = fs::read(&path).map_err(|_| observatory_io_error())?;
        let text = std::str::from_utf8(&bytes).map_err(|_| {
            observatory_error(ObservatoryErrorCode::InvalidStar, "Invalid star format.")
        })?;
        let record = parse_star_metadata_record_internal(&StarId(stem.to_owned()), text)?;
        records.push(record);
    }
    Ok(records)
}

pub(crate) fn collect_constellation_markdown_paths(
    dir: &Path,
    rel_prefix: &str,
    out: &mut Vec<String>,
) -> Result<(), ObservatoryError> {
    let entries = fs::read_dir(dir).map_err(|_| observatory_io_error())?;
    for entry in entries {
        let entry = entry.map_err(|_| observatory_io_error())?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| observatory_io_error())?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidConstellation,
                "Invalid constellation metadata.",
            ));
        };
        if rel_prefix.is_empty() && name == ".sky" {
            continue;
        }
        if is_symlink_or_reparse_point(&meta) {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidConstellation,
                "Invalid constellation metadata.",
            ));
        }
        let rel = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };
        if meta.is_dir() {
            collect_constellation_markdown_paths(&path, &rel, out)?;
        } else if meta.is_file() {
            if rel == "sky.toml" || name.starts_with(".sky-tmp-") {
                continue;
            }
            if rel.ends_with(".md") {
                out.push(rel);
            }
        }
    }
    Ok(())
}

pub(crate) fn read_valid_manifest_only(
    galaxy_root: &Path,
) -> Result<ObservatoryManifest, ObservatoryError> {
    let observatory_dir = galaxy_root.join("observatory");
    let manifest_path = observatory_dir.join("sky.toml");
    let obs_meta = match fs::symlink_metadata(&observatory_dir) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(unsupported_observatory_format_error());
        }
        Err(_) => return Err(observatory_io_error()),
    };
    if is_symlink_or_reparse_point(&obs_meta) || !obs_meta.is_dir() {
        return Err(unsupported_observatory_format_error());
    }
    let meta = match fs::symlink_metadata(&manifest_path) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(unsupported_observatory_format_error());
        }
        Err(_) => return Err(observatory_io_error()),
    };
    if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
        return Err(unsupported_observatory_format_error());
    }
    let bytes = fs::read(&manifest_path).map_err(|_| observatory_io_error())?;
    let text = std::str::from_utf8(&bytes).map_err(|_| unsupported_observatory_format_error())?;
    parse_manifest_strict(text).ok_or_else(unsupported_observatory_format_error)
}

pub(crate) struct KnownConstellationIndex {
    ids_by_path: HashMap<String, ConstellationId>,
    /// Normalized path (with and without `.md`) -> `Some(unique_path)` or `None` if ambiguous.
    by_path_key: HashMap<String, Option<String>>,
    /// File name and stem -> `Some(unique_path)` or `None` if ambiguous.
    by_name_key: HashMap<String, Option<String>>,
}

impl KnownConstellationIndex {
    fn from_parts(unique: Vec<String>, ids_by_path: HashMap<String, ConstellationId>) -> Self {
        let mut by_path_key: HashMap<String, Option<String>> =
            HashMap::with_capacity(unique.len() * 2);
        let mut by_name_key: HashMap<String, Option<String>> =
            HashMap::with_capacity(unique.len() * 2);
        let insert_unique =
            |map: &mut HashMap<String, Option<String>>, key: String, path: &str| match map
                .entry(key)
            {
                Entry::Vacant(slot) => {
                    slot.insert(Some(path.to_owned()));
                }
                Entry::Occupied(mut slot) => {
                    if slot.get().as_deref() != Some(path) {
                        *slot.get_mut() = None;
                    }
                }
            };
        for path in &unique {
            insert_unique(&mut by_path_key, path.clone(), path);
            if let Some(without_ext) = path.strip_suffix(".md") {
                insert_unique(&mut by_path_key, without_ext.to_owned(), path);
            }
            let file_name = path.rsplit('/').next().unwrap_or(path.as_str());
            insert_unique(&mut by_name_key, file_name.to_owned(), path);
            if let Some(stem) = file_name.strip_suffix(".md") {
                insert_unique(&mut by_name_key, stem.to_owned(), path);
            }
        }
        Self {
            ids_by_path,
            by_path_key,
            by_name_key,
        }
    }

    pub(crate) fn from_known_and_ids(
        known_paths: &[String],
        ids: &HashMap<String, ConstellationId>,
    ) -> Self {
        let mut unique: Vec<String> = Vec::with_capacity(known_paths.len());
        let mut seen: HashSet<String> = HashSet::with_capacity(known_paths.len());
        for raw in known_paths {
            let norm = raw.replace('\\', "/");
            if seen.insert(norm.clone()) {
                unique.push(norm);
            }
        }
        let mut ids_by_path: HashMap<String, ConstellationId> = HashMap::with_capacity(ids.len());
        for (raw, id) in ids {
            let norm = raw.replace('\\', "/");
            if seen.insert(norm.clone()) {
                unique.push(norm.clone());
            }
            ids_by_path.insert(norm, id.clone());
        }
        Self::from_parts(unique, ids_by_path)
    }

    fn from_ids(paths: &HashMap<String, ConstellationId>) -> Self {
        let mut unique: Vec<String> = Vec::with_capacity(paths.len());
        let mut seen: HashSet<String> = HashSet::with_capacity(paths.len());
        let mut ids_by_path: HashMap<String, ConstellationId> = HashMap::with_capacity(paths.len());
        for (raw, id) in paths {
            let norm = raw.replace('\\', "/");
            if seen.insert(norm.clone()) {
                unique.push(norm.clone());
            }
            ids_by_path.insert(norm, id.clone());
        }
        Self::from_parts(unique, ids_by_path)
    }

    pub(crate) fn from_loaded<'a, I>(loaded: I) -> Self
    where
        I: IntoIterator<Item = (&'a str, Option<&'a str>)>,
    {
        let mut unique: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut ids_by_path: HashMap<String, ConstellationId> = HashMap::new();
        for (raw, markdown) in loaded {
            let norm = raw.replace('\\', "/");
            if seen.insert(norm.clone()) {
                unique.push(norm.clone());
            }
            if let Some(text) = markdown
                && validate_constellation_relative_path(&norm).is_ok()
                && let Ok((fm, _)) = parse_constellation_frontmatter(text)
            {
                ids_by_path.insert(norm, fm.id);
            }
        }
        Self::from_parts(unique, ids_by_path)
    }

    fn new(galaxy_root: &Path, known_constellations: &[String]) -> Self {
        let mut unique: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for raw in known_constellations {
            let norm = raw.replace('\\', "/");
            if seen.insert(norm.clone()) {
                unique.push(norm);
            }
        }

        let mut ids_by_path = HashMap::new();
        let observatory_dir = galaxy_root.join("observatory");
        for rel in &unique {
            if validate_constellation_relative_path(rel).is_err() {
                continue;
            }
            if ensure_no_symlinks_under_observatory(&observatory_dir, rel).is_err() {
                continue;
            }
            let path = observatory_dir.join(rel);
            if let Ok(bytes) = fs::read(&path)
                && let Ok(text) = std::str::from_utf8(&bytes)
                && let Ok((fm, _)) = parse_constellation_frontmatter(text)
            {
                ids_by_path.insert(rel.clone(), fm.id);
            }
        }

        Self::from_parts(unique, ids_by_path)
    }

    fn resolve(&self, target_raw: &str) -> Option<(String, Option<ConstellationId>)> {
        let target = target_raw.trim().replace('\\', "/");
        if target.is_empty() {
            return None;
        }
        let resolved = if target.contains('/') {
            self.by_path_key.get(&target)?.as_ref()?
        } else {
            self.by_name_key.get(&target)?.as_ref()?
        };
        let id = self.ids_by_path.get(resolved).cloned();
        Some((resolved.clone(), id))
    }
}

#[derive(Clone, Copy)]
struct FenceState {
    marker: u8,
    len: usize,
}

fn detect_fence_open(line: &str) -> Option<FenceState> {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|&&b| b == b' ').count();
    if indent > 3 || indent >= bytes.len() {
        return None;
    }
    let marker = bytes[indent];
    if marker != b'`' && marker != b'~' {
        return None;
    }
    let run_len = bytes[indent..].iter().take_while(|&&b| b == marker).count();
    if run_len < 3 {
        return None;
    }
    let rest = &line[indent + run_len..];
    if marker == b'`' && rest.contains('`') {
        return None;
    }
    Some(FenceState {
        marker,
        len: run_len,
    })
}

fn is_fence_close(line: &str, state: FenceState) -> bool {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|&&b| b == b' ').count();
    if indent > 3 || indent >= bytes.len() {
        return false;
    }
    if bytes[indent] != state.marker {
        return false;
    }
    let run_len = bytes[indent..]
        .iter()
        .take_while(|&&b| b == state.marker)
        .count();
    run_len >= state.len && line[indent + run_len..].trim().is_empty()
}

fn parse_atx_heading(line: &str) -> Option<(usize, &str)> {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|&&b| b == b' ').count();
    if indent > 3 || indent >= bytes.len() {
        return None;
    }
    let level = bytes[indent..].iter().take_while(|&&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let after = &line[indent + level..];
    if !after.is_empty() && !after.starts_with([' ', '\t']) {
        return None;
    }
    let title = after.trim().trim_end_matches('#').trim();
    Some((level, title))
}

fn split_body_and_human_notes(body: &str) -> Result<(String, Option<String>), ObservatoryError> {
    let mut fence: Option<FenceState> = None;
    let mut human_notes_line_idx: Option<usize> = None;
    let lines: Vec<&str> = body.split('\n').collect();

    for (idx, &line) in lines.iter().enumerate() {
        if let Some(active) = fence {
            if is_fence_close(line, active) {
                fence = None;
            }
            continue;
        }
        if let Some(opened) = detect_fence_open(line) {
            fence = Some(opened);
            continue;
        }
        if let Some((level, title)) = parse_atx_heading(line) {
            if level == 2 && title == "Human notes" {
                if human_notes_line_idx.is_some() {
                    return Err(observatory_error(
                        ObservatoryErrorCode::InvalidConstellation,
                        "Invalid constellation metadata.",
                    ));
                }
                human_notes_line_idx = Some(idx);
            } else if human_notes_line_idx.is_some() && level <= 2 {
                return Err(observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                ));
            }
        }
    }

    match human_notes_line_idx {
        None => Ok((body.to_owned(), None)),
        Some(idx) => {
            let main = lines[..idx].join("\n");
            let notes = if idx + 1 < lines.len() {
                lines[idx + 1..].join("\n")
            } else {
                String::new()
            };
            Ok((main, Some(notes)))
        }
    }
}

fn parse_star_kind(raw: &str) -> Option<StarKind> {
    match raw {
        "behavior" => Some(StarKind::Behavior),
        "test" => Some(StarKind::Test),
        "contract" => Some(StarKind::Contract),
        "invariant" => Some(StarKind::Invariant),
        "config" => Some(StarKind::Config),
        "data-model" => Some(StarKind::DataModel),
        "flow" => Some(StarKind::Flow),
        "decision" => Some(StarKind::Decision),
        "glossary" => Some(StarKind::Glossary),
        "gotcha" => Some(StarKind::Gotcha),
        _ => None,
    }
}

fn is_star_kind_allowed(constellation_type: ConstellationType, kind: StarKind) -> bool {
    match constellation_type {
        ConstellationType::Feature | ConstellationType::Component => {
            !matches!(kind, StarKind::Glossary)
        }
        ConstellationType::Contract => matches!(
            kind,
            StarKind::Contract
                | StarKind::Invariant
                | StarKind::DataModel
                | StarKind::Test
                | StarKind::Decision
                | StarKind::Gotcha
        ),
        ConstellationType::TestSuite => matches!(
            kind,
            StarKind::Test | StarKind::Behavior | StarKind::Invariant | StarKind::Gotcha
        ),
        ConstellationType::Decision => matches!(kind, StarKind::Decision | StarKind::Gotcha),
        ConstellationType::Hub => matches!(
            kind,
            StarKind::Glossary | StarKind::Decision | StarKind::Flow | StarKind::Gotcha
        ),
        ConstellationType::Glossary => matches!(kind, StarKind::Glossary | StarKind::Decision),
    }
}

fn parse_line_type(raw: &str) -> Option<LineType> {
    match raw {
        "contracts" => Some(LineType::Contracts),
        "tested-by" => Some(LineType::TestedBy),
        "affects" => Some(LineType::Affects),
        "link" => Some(LineType::Link),
        _ => None,
    }
}

struct ExtractedLineMatch {
    span_start: usize,
    span_end: usize,
    typed_name: Option<String>,
    target_raw: String,
}

fn find_closing_backticks(s: &str, from: usize, run_len: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            if i - start == run_len {
                return Some(i);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn extract_lines_from_text(line: &str) -> Vec<ExtractedLineMatch> {
    let mut matches = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let run_len = i - start;
            if let Some(close_end) = find_closing_backticks(line, i, run_len) {
                i = close_end;
                continue;
            }
            continue;
        }

        if i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let content_start = i + 2;
            let mut j = content_start;
            let mut found_end = None;
            while j + 1 < bytes.len() {
                if bytes[j] == b'[' {
                    break;
                }
                if bytes[j] == b']' && bytes[j + 1] == b']' {
                    found_end = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(close_idx) = found_end {
                let target_raw = line[content_start..close_idx].trim().to_owned();
                let mut span_start = i;
                let mut typed_name = None;

                let before = &line[..i];
                let before_trimmed = before.trim_end_matches([' ', '\t']);
                if let Some(before_colons) = before_trimmed.strip_suffix("::") {
                    let ident_start = before_colons
                        .bytes()
                        .rposition(|b| !(b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
                        .map_or(0, |pos| pos + 1);
                    let ident = &before_colons[ident_start..];
                    if !ident.is_empty() {
                        typed_name = Some(ident.to_owned());
                        span_start = ident_start;
                    }
                }

                matches.push(ExtractedLineMatch {
                    span_start,
                    span_end: close_idx + 2,
                    typed_name,
                    target_raw,
                });
                i = close_idx + 2;
                continue;
            }
        }
        i += 1;
    }

    matches
}

fn resolve_extracted_lines(
    matches: &[ExtractedLineMatch],
    known_index: &KnownConstellationIndex,
    dedup_set: &mut HashSet<(String, LineType)>,
    out_lines: &mut Vec<StarLine>,
    errors: &mut Vec<ObservatoryError>,
) {
    for item in matches {
        let parsed_type = match item.typed_name.as_deref() {
            None => Some(LineType::Link),
            Some(name) => {
                if let Some(lt) = parse_line_type(name) {
                    Some(lt)
                } else {
                    errors.push(observatory_error(
                        ObservatoryErrorCode::InvalidLineType,
                        "Unknown line type.",
                    ));
                    None
                }
            }
        };

        let resolved_target = known_index.resolve(&item.target_raw);
        if resolved_target.is_none() {
            errors.push(observatory_error(
                ObservatoryErrorCode::InvalidLineTarget,
                "Line target is missing or ambiguous.",
            ));
        }

        if let (Some(line_type), Some((resolved_path, target_constellation))) =
            (parsed_type, resolved_target)
            && dedup_set.insert((resolved_path, line_type))
        {
            out_lines.push(StarLine {
                line_type,
                target_raw: item.target_raw.clone(),
                target_constellation,
            });
        }
    }
}

fn strip_spans_with_spaces(line: &str, matches: &[ExtractedLineMatch]) -> String {
    if matches.is_empty() {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0;
    for m in matches {
        if m.span_start > cursor {
            out.push_str(&line[cursor..m.span_start]);
        }
        out.push(' ');
        cursor = m.span_end;
    }
    if cursor < line.len() {
        out.push_str(&line[cursor..]);
    }
    out
}

fn is_standalone_line_syntax(trimmed: &str, matches: &[ExtractedLineMatch]) -> bool {
    matches.len() == 1
        && trimmed[..matches[0].span_start].trim().is_empty()
        && trimmed[matches[0].span_end..].trim().is_empty()
}

fn looks_like_unknown_callout_field(trimmed: &str) -> Option<&str> {
    let (key, _rest) = trimmed.split_once(':')?;
    if key.is_empty() || key == "http" || key == "https" {
        return None;
    }
    let bytes = key.as_bytes();
    if bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        Some(key)
    } else {
        None
    }
}

fn parse_markdown_code_span(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    let open_len = bytes.iter().take_while(|&&b| b == b'`').count();
    if open_len == 0 {
        return None;
    }
    let close_len = bytes.iter().rev().take_while(|&&b| b == b'`').count();
    if close_len != open_len || trimmed.len() <= open_len * 2 {
        return None;
    }
    let inner = &trimmed[open_len..trimmed.len() - open_len];
    let mut max_internal = 0_usize;
    let mut cur = 0_usize;
    for &b in inner.as_bytes() {
        if b == b'`' {
            cur += 1;
            max_internal = max_internal.max(cur);
        } else {
            cur = 0;
        }
    }
    if max_internal >= open_len {
        return None;
    }
    let unwrapped = if inner.len() >= 2
        && inner.starts_with(' ')
        && inner.ends_with(' ')
        && inner.bytes().any(|b| b != b' ')
    {
        &inner[1..inner.len() - 1]
    } else {
        inner
    };
    if unwrapped.is_empty() || unwrapped.contains(['\r', '\n']) {
        return None;
    }
    Some(unwrapped.to_owned())
}

fn split_middle_dot_outside_code_spans(rhs: &str) -> Vec<&str> {
    coordinate_segment_ranges(rhs)
        .into_iter()
        .map(|range| rhs[range].trim())
        .collect()
}

fn coordinate_segment_ranges(rhs: &str) -> Vec<std::ops::Range<usize>> {
    let mut parts = Vec::new();
    let bytes = rhs.as_bytes();
    let mut start = 0;
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let open = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let run_len = i - open;
            if let Some(close_end) = find_closing_backticks(rhs, i, run_len) {
                i = close_end;
                continue;
            }
            continue;
        }
        if let Some(ch) = rhs[i..].chars().next() {
            if ch == '·' {
                parts.push(start..i);
                i += ch.len_utf8();
                start = i;
                continue;
            }
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    parts.push(start..rhs.len());
    parts
}

fn parse_coordinate_rhs(
    rhs: &str,
    allow_pending: bool,
) -> Result<CoordinateSpec, ObservatoryError> {
    let invalid_coords = || {
        observatory_error(
            ObservatoryErrorCode::InvalidCoordinates,
            "Invalid coordinates for this star.",
        )
    };
    let trimmed = rhs.trim();
    if trimmed == "pending" {
        return if allow_pending {
            Ok(CoordinateSpec::Pending)
        } else {
            Err(invalid_coords())
        };
    }

    let segments = split_middle_dot_outside_code_spans(trimmed);
    for seg in &segments {
        if seg.starts_with("line:") || *seg == "pending" {
            return Err(invalid_coords());
        }
    }

    match segments.as_slice() {
        [path_raw, fp_seg] => {
            let path = parse_markdown_code_span(path_raw).ok_or_else(invalid_coords)?;
            validate_region_path(&path).map_err(|_| invalid_coords())?;
            let fp_raw = fp_seg.strip_prefix("fp:").ok_or_else(invalid_coords)?;
            let fp = parse_markdown_code_span(fp_raw).ok_or_else(invalid_coords)?;
            Ok(CoordinateSpec::Concrete {
                path,
                symbol: None,
                fp,
            })
        }
        [path_raw, sym_seg, fp_seg] => {
            let path = parse_markdown_code_span(path_raw).ok_or_else(invalid_coords)?;
            validate_region_path(&path).map_err(|_| invalid_coords())?;
            let sym_raw = sym_seg.strip_prefix("symbol:").ok_or_else(invalid_coords)?;
            let symbol = parse_markdown_code_span(sym_raw).ok_or_else(invalid_coords)?;
            let fp_raw = fp_seg.strip_prefix("fp:").ok_or_else(invalid_coords)?;
            let fp = parse_markdown_code_span(fp_raw).ok_or_else(invalid_coords)?;
            Ok(CoordinateSpec::Concrete {
                path,
                symbol: Some(symbol),
                fp,
            })
        }
        _ => Err(invalid_coords()),
    }
}

fn validate_coordinate_cardinality(
    kind: StarKind,
    primary: &Option<CoordinateSpec>,
    also: &[CoordinateSpec],
    config: &ObservatoryConfig,
) -> Result<(), ObservatoryError> {
    let invalid_coords = || {
        observatory_error(
            ObservatoryErrorCode::InvalidCoordinates,
            "Invalid coordinates for this star.",
        )
    };

    if also.len() > config.max_secondary_coordinates {
        return Err(invalid_coords());
    }
    if !also.is_empty() && !matches!(primary, Some(CoordinateSpec::Concrete { .. })) {
        return Err(invalid_coords());
    }

    match kind {
        StarKind::Decision | StarKind::Glossary => {
            if primary.is_some() || !also.is_empty() {
                return Err(invalid_coords());
            }
        }
        StarKind::Gotcha => {
            if primary.is_some() && config.max_primary_coordinates == 0 {
                return Err(invalid_coords());
            }
        }
        StarKind::Behavior
        | StarKind::Test
        | StarKind::Contract
        | StarKind::Invariant
        | StarKind::Config
        | StarKind::DataModel
        | StarKind::Flow => {
            if primary.is_none() || config.max_primary_coordinates == 0 {
                return Err(invalid_coords());
            }
        }
    }

    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CalloutPhase {
    Prose,
    PrimaryCoord,
    SecondaryCoord,
    Lines,
}

struct ParsedMainBody {
    h2_headings: Vec<String>,
    stars: Vec<Star>,
    lines: Vec<StarLine>,
    errors: Vec<ObservatoryError>,
}

struct ConstellationParseContext<'a> {
    check_coordinate_sources: bool,
    galaxy_root: &'a Path,
    frontmatter: &'a ParsedFrontmatter,
    known_index: &'a KnownConstellationIndex,
    config: &'a ObservatoryConfig,
}

fn parse_star_callout(
    ctx: &ConstellationParseContext<'_>,
    heading_path: &str,
    enclosing_h2: Option<&str>,
    raw_lines: &[&str],
    seen_star_ids: &mut HashSet<StarId>,
    errors: &mut Vec<ObservatoryError>,
) -> Option<Star> {
    let invalid_star =
        || observatory_error(ObservatoryErrorCode::InvalidStar, "Invalid star format.");

    let required_h2s = required_sections_for_type(ctx.frontmatter.constellation_type);
    if !enclosing_h2.is_some_and(|h| required_h2s.contains(&h)) {
        errors.push(invalid_star());
        return None;
    }

    let first_line = raw_lines.first()?;
    let header_body = first_line
        .strip_prefix('>')
        .map(|s| s.strip_prefix(' ').unwrap_or(s))
        .unwrap_or("");
    let Some(after_tag) = header_body.strip_prefix("[!star]") else {
        errors.push(invalid_star());
        return None;
    };
    let header_parts: Vec<&str> = after_tag.split('·').map(str::trim).collect();
    if header_parts.len() != 2 {
        errors.push(invalid_star());
        return None;
    }
    let id_str = header_parts[0];
    let kind_str = header_parts[1];
    if !is_valid_star_id(id_str) {
        errors.push(invalid_star());
        return None;
    }
    let star_id = StarId(id_str.to_owned());
    if !seen_star_ids.insert(star_id.clone()) {
        errors.push(invalid_star());
        return None;
    }
    let Some(kind) = parse_star_kind(kind_str) else {
        errors.push(invalid_star());
        return None;
    };
    if !is_star_kind_allowed(ctx.frontmatter.constellation_type, kind) {
        errors.push(observatory_error(
            ObservatoryErrorCode::KindNotAllowed,
            "Star kind is not allowed in this constellation.",
        ));
    }

    let mut phase = CalloutPhase::Prose;
    let mut prose_lines: Vec<String> = Vec::new();
    let mut primary_coordinate: Option<CoordinateSpec> = None;
    let mut also: Vec<CoordinateSpec> = Vec::new();
    let mut star_lines: Vec<StarLine> = Vec::new();
    let mut star_line_dedup: HashSet<(String, LineType)> = HashSet::new();
    let mut coord_parse_errored = false;

    for &raw_line in &raw_lines[1..] {
        let stripped = raw_line
            .strip_prefix('>')
            .map(|s| s.strip_prefix(' ').unwrap_or(s))
            .unwrap_or("");
        let trimmed = stripped.trim();
        if trimmed.is_empty() {
            continue;
        }

        if let Some(rhs) = trimmed.strip_prefix("coordinates:") {
            if phase != CalloutPhase::Prose {
                errors.push(invalid_star());
                continue;
            }
            phase = CalloutPhase::PrimaryCoord;
            match parse_coordinate_rhs(rhs, true) {
                Ok(spec) => primary_coordinate = Some(spec),
                Err(err) => {
                    coord_parse_errored = true;
                    errors.push(err);
                }
            }
            continue;
        }

        if let Some(rhs) = trimmed.strip_prefix("also:") {
            if !matches!(
                phase,
                CalloutPhase::PrimaryCoord | CalloutPhase::SecondaryCoord
            ) {
                errors.push(invalid_star());
                continue;
            }
            phase = CalloutPhase::SecondaryCoord;
            match parse_coordinate_rhs(rhs, false) {
                Ok(spec) => also.push(spec),
                Err(err) => {
                    coord_parse_errored = true;
                    errors.push(err);
                }
            }
            continue;
        }

        let line_matches = extract_lines_from_text(trimmed);
        if is_standalone_line_syntax(trimmed, &line_matches) {
            phase = CalloutPhase::Lines;
            resolve_extracted_lines(
                &line_matches,
                ctx.known_index,
                &mut star_line_dedup,
                &mut star_lines,
                errors,
            );
            continue;
        }

        if phase == CalloutPhase::Prose {
            if let Some(unknown_key) = looks_like_unknown_callout_field(trimmed) {
                if unknown_key == "line" {
                    errors.push(observatory_error(
                        ObservatoryErrorCode::InvalidCoordinates,
                        "Invalid coordinates for this star.",
                    ));
                } else {
                    errors.push(invalid_star());
                }
                continue;
            }
            if !line_matches.is_empty() {
                resolve_extracted_lines(
                    &line_matches,
                    ctx.known_index,
                    &mut star_line_dedup,
                    &mut star_lines,
                    errors,
                );
            }
            prose_lines.push(stripped.to_owned());
        } else {
            errors.push(invalid_star());
        }
    }

    let prose_refs: Vec<&str> = prose_lines.iter().map(String::as_str).collect();
    if let Err(err) = validate_star_prose(&prose_refs, ctx.config) {
        errors.push(err);
    }

    if !coord_parse_errored
        && let Err(err) =
            validate_coordinate_cardinality(kind, &primary_coordinate, &also, ctx.config)
    {
        errors.push(err);
    }

    let raw_callout = raw_lines.join("\n");
    let base = compute_star_base_internal(&raw_callout, &ctx.frontmatter.id, heading_path);
    let star = Star {
        id: star_id,
        constellation_id: ctx.frontmatter.id.clone(),
        heading: heading_path.to_owned(),
        kind,
        text: prose_lines.join(" ").trim().to_owned(),
        primary_coordinate,
        also,
        lines: star_lines,
        base,
    };

    if let Err(err) = validate_star_secrets(&star, true) {
        errors.push(err);
    } else if ctx.check_coordinate_sources {
        if let Some(ref primary) = star.primary_coordinate
            && let Err(err) = check_source_lines_for_fp_secrets(ctx.galaxy_root, primary)
        {
            errors.push(err);
        }
        for secondary in &star.also {
            if let Err(err) = check_source_lines_for_fp_secrets(ctx.galaxy_root, secondary) {
                errors.push(err);
            }
        }
    }

    Some(star)
}

fn parse_main_body_sections_and_stars(
    galaxy_root: &Path,
    frontmatter: &ParsedFrontmatter,
    main_body: &str,
    known_index: &KnownConstellationIndex,
    config: &ObservatoryConfig,
) -> ParsedMainBody {
    let mut h2_headings: Vec<String> = Vec::new();
    let mut heading_stack: Vec<(usize, String)> = Vec::new();
    let mut enclosing_h2: Option<String> = None;
    let mut stars: Vec<Star> = Vec::new();
    let mut lines_out: Vec<StarLine> = Vec::new();
    let mut line_dedup: HashSet<(String, LineType)> = HashSet::new();
    let mut seen_star_ids: HashSet<StarId> = HashSet::new();
    let mut errors: Vec<ObservatoryError> = Vec::new();

    let raw_lines: Vec<&str> = main_body.split('\n').collect();
    let mut fence: Option<FenceState> = None;
    let mut idx = 0;

    while idx < raw_lines.len() {
        let line = raw_lines[idx];
        if let Some(active) = fence {
            if is_fence_close(line, active) {
                fence = None;
            }
            idx += 1;
            continue;
        }
        if let Some(opened) = detect_fence_open(line) {
            fence = Some(opened);
            idx += 1;
            continue;
        }

        if let Some((level, title)) = parse_atx_heading(line) {
            if let Err(err) = check_no_secrets(title) {
                errors.push(err);
            } else if !title.is_empty() && validate_english_prose("heading", title).is_err() {
                errors.push(observatory_error(
                    ObservatoryErrorCode::EnglishRequired,
                    "Observatory content must be in English.",
                ));
            }
            while heading_stack
                .last()
                .is_some_and(|(top_level, _)| *top_level >= level)
            {
                heading_stack.pop();
            }
            heading_stack.push((level, title.to_owned()));
            if level == 2 {
                h2_headings.push(title.to_owned());
                enclosing_h2 = Some(title.to_owned());
            } else if level < 2 {
                enclosing_h2 = None;
            }
            idx += 1;
            continue;
        }

        if line.starts_with('>') {
            let stripped = line
                .strip_prefix('>')
                .map(|s| s.strip_prefix(' ').unwrap_or(s))
                .unwrap_or("");
            if stripped.starts_with("[!star]") || stripped.starts_with("[!") {
                let start_idx = idx;
                idx += 1;
                while idx < raw_lines.len() && raw_lines[idx].starts_with('>') {
                    let next_stripped = raw_lines[idx]
                        .strip_prefix('>')
                        .map(|s| s.strip_prefix(' ').unwrap_or(s))
                        .unwrap_or("");
                    if next_stripped.starts_with("[!star]") {
                        break;
                    }
                    idx += 1;
                }
                let heading_path = heading_stack
                    .iter()
                    .map(|(_, t)| t.as_str())
                    .collect::<Vec<_>>()
                    .join("\0");
                let ctx = ConstellationParseContext {
                    check_coordinate_sources: true,
                    galaxy_root,
                    frontmatter,
                    known_index,
                    config,
                };
                if let Some(star) = parse_star_callout(
                    &ctx,
                    &heading_path,
                    enclosing_h2.as_deref(),
                    &raw_lines[start_idx..idx],
                    &mut seen_star_ids,
                    &mut errors,
                ) {
                    stars.push(star);
                }
                continue;
            }
        }

        if !line.trim().is_empty() {
            if let Err(err) = check_no_secrets(line) {
                errors.push(err);
            }
            let extracted = extract_lines_from_text(line);
            if !extracted.is_empty() {
                resolve_extracted_lines(
                    &extracted,
                    known_index,
                    &mut line_dedup,
                    &mut lines_out,
                    &mut errors,
                );
            }
            let prose_part = strip_spans_with_spaces(line, &extracted);
            if !prose_part.trim().is_empty()
                && validate_english_prose("section prose", &prose_part).is_err()
            {
                errors.push(observatory_error(
                    ObservatoryErrorCode::EnglishRequired,
                    "Observatory content must be in English.",
                ));
            }
        }

        idx += 1;
    }

    ParsedMainBody {
        h2_headings,
        stars,
        lines: lines_out,
        errors,
    }
}

fn validate_required_sections_order(
    constellation_type: ConstellationType,
    h2_headings: &[String],
    errors: &mut Vec<ObservatoryError>,
) {
    let required = required_sections_for_type(constellation_type);
    let mut positions: Vec<usize> = Vec::with_capacity(required.len());
    let mut missing = false;
    let mut duplicate = false;

    for &req in required {
        let found: Vec<usize> = h2_headings
            .iter()
            .enumerate()
            .filter_map(|(i, h)| (h == req).then_some(i))
            .collect();
        match found.as_slice() {
            [] => missing = true,
            [pos] => positions.push(*pos),
            _ => duplicate = true,
        }
    }

    if missing {
        errors.push(observatory_error(
            ObservatoryErrorCode::MissingSection,
            "A required section is missing.",
        ));
    }
    if duplicate || positions.windows(2).any(|w| w[0] >= w[1]) {
        errors.push(observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        ));
    }
}

pub(crate) fn normalize_section_intro_prose(prose: &str) -> String {
    let normalized = prose.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let first = lines.iter().position(|l| !l.trim().is_empty());
    let last = lines.iter().rposition(|l| !l.trim().is_empty());
    match (first, last) {
        (Some(s), Some(e)) => lines[s..=e].join("\n"),
        _ => String::new(),
    }
}

fn is_thematic_break(trimmed: &str) -> bool {
    let non_space: Vec<u8> = trimmed
        .bytes()
        .filter(|&b| b != b' ' && b != b'\t')
        .collect();
    non_space.len() >= 3
        && matches!(non_space[0], b'-' | b'*' | b'_')
        && non_space.iter().all(|&b| b == non_space[0])
}

fn is_list_item_line(trimmed: &str) -> bool {
    if trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("+ ")
        || trimmed == "-"
        || trimmed == "*"
        || trimmed == "+"
    {
        return true;
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && digits <= 9 {
        let rest = &trimmed[digits..];
        return rest.starts_with(". ") || rest.starts_with(") ");
    }
    false
}

pub(crate) fn is_structural_section_line(line: &str) -> bool {
    if line.starts_with("    ") || line.starts_with('\t') {
        return true;
    }
    if detect_fence_open(line).is_some() || parse_atx_heading(line).is_some() {
        return true;
    }
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('>')
        || trimmed.starts_with('|')
        || is_thematic_break(trimmed)
        || is_list_item_line(trimmed)
    {
        return true;
    }
    if trimmed.starts_with('<')
        && trimmed[1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
    {
        return true;
    }
    !extract_lines_from_text(line).is_empty()
}

fn validate_plain_section_text(trimmed_new: &str) -> Result<(), ObservatoryError> {
    if trimmed_new.is_empty() {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidSectionText,
            "Expected plain English section text.",
        ));
    }
    for line in trimmed_new.lines() {
        if is_structural_section_line(line) {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidSectionText,
                "Expected plain English section text.",
            ));
        }
    }
    if validate_english_prose("section prose", trimmed_new).is_err() {
        return Err(observatory_error(
            ObservatoryErrorCode::EnglishRequired,
            "Observatory content must be in English.",
        ));
    }
    Ok(())
}

pub(crate) fn detect_line_ending(doc: &str) -> &'static str {
    if doc.contains("\r\n") { "\r\n" } else { "\n" }
}

pub(crate) fn apply_line_ending(text: &str, eol: &str) -> String {
    if eol == "\r\n" {
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        text.replace("\r\n", "\n")
    }
}

pub(crate) fn next_raw_line(doc: &str, cursor: usize) -> (&str, usize, usize) {
    let next_nl = doc[cursor..]
        .find('\n')
        .map_or(doc.len(), |off| cursor + off);
    let content_end = if next_nl > cursor && doc.as_bytes()[next_nl - 1] == b'\r' {
        next_nl - 1
    } else {
        next_nl
    };
    let line_after = if next_nl < doc.len() {
        next_nl + 1
    } else {
        next_nl
    };
    (&doc[cursor..content_end], content_end, line_after)
}

pub(crate) struct SectionIntroSpan {
    pub(crate) replace_start: usize,
    pub(crate) replace_end: usize,
    pub(crate) current_trimmed_prose: String,
}

pub(crate) fn locate_section_intro_span(
    raw_doc: &str,
    heading: &str,
) -> Result<SectionIntroSpan, ObservatoryError> {
    let body_offset = body_start_offset(raw_doc)?;

    let mut fence: Option<FenceState> = None;
    let mut cursor = body_offset;
    let mut heading_end: Option<usize> = None;

    while cursor < raw_doc.len() {
        let (line, _content_end, line_after) = next_raw_line(raw_doc, cursor);

        if let Some(active) = fence {
            if is_fence_close(line, active) {
                fence = None;
            }
            cursor = line_after;
            continue;
        }
        if let Some(opened) = detect_fence_open(line) {
            fence = Some(opened);
            cursor = line_after;
            continue;
        }
        if let Some((level, title)) = parse_atx_heading(line)
            && level == 2
        {
            if title == "Human notes" {
                break;
            }
            if title == heading {
                heading_end = Some(line_after);
                break;
            }
        }
        cursor = line_after;
    }

    let Some(replace_start) = heading_end else {
        return Err(observatory_error(
            ObservatoryErrorCode::MissingSection,
            "A required section is missing.",
        ));
    };

    let mut scan = replace_start;
    let mut replace_end = raw_doc.len();
    while scan < raw_doc.len() {
        let (line, _content_end, line_after) = next_raw_line(raw_doc, scan);
        if is_structural_section_line(line) {
            replace_end = scan;
            break;
        }
        scan = line_after;
    }

    let current_trimmed_prose = normalize_section_intro_prose(&raw_doc[replace_start..replace_end]);
    Ok(SectionIntroSpan {
        replace_start,
        replace_end,
        current_trimmed_prose,
    })
}

pub(crate) fn ensure_sky_stars_dir_safe(observatory_dir: &Path) -> Result<(), ObservatoryError> {
    let sky_dir = observatory_dir.join(".sky");
    match fs::symlink_metadata(&sky_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(observatory_io_error()),
    }
    let stars_dir = sky_dir.join("stars");
    match fs::symlink_metadata(&stars_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(observatory_error(
                    ObservatoryErrorCode::InvalidConstellation,
                    "Invalid constellation metadata.",
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(observatory_io_error()),
    }
    Ok(())
}

fn collect_other_constellation_star_ids(
    observatory_dir: &Path,
    current_rel_path: &str,
    known_constellations: &[String],
) -> Result<HashSet<StarId>, ObservatoryError> {
    let mut ids = HashSet::new();
    for rel in known_constellations {
        if rel == current_rel_path {
            continue;
        }
        let path = observatory_dir.join(rel);
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            continue;
        };
        let Ok((fm, _)) = parse_constellation_frontmatter(text) else {
            continue;
        };
        if let Ok(spans) = scan_star_callout_spans(text, &fm.id) {
            for span in spans {
                ids.insert(span.star_id);
            }
        }
    }
    Ok(ids)
}

#[derive(Debug, Clone)]
pub(crate) struct StarCalloutSpan {
    pub(crate) star_id: StarId,
    pub(crate) heading_path: String,
    pub(crate) enclosing_h2: Option<String>,
    pub(crate) start_byte: usize,
    pub(crate) end_byte: usize,
    pub(crate) base: StarRevisionBase,
}

pub(crate) fn body_start_offset(raw_doc: &str) -> Result<usize, ObservatoryError> {
    let invalid = || {
        observatory_error(
            ObservatoryErrorCode::InvalidConstellation,
            "Invalid constellation metadata.",
        )
    };
    if raw_doc.is_empty() {
        return Err(invalid());
    }
    let (first_line, first_content_end, first_after) = next_raw_line(raw_doc, 0);
    if first_line != "---" || first_after == first_content_end {
        return Err(invalid());
    }
    let mut cursor = first_after;
    while cursor < raw_doc.len() {
        let (line, _content_end, line_after) = next_raw_line(raw_doc, cursor);
        if line == "---" {
            return Ok(line_after);
        }
        cursor = line_after;
    }
    Err(invalid())
}

pub(crate) fn scan_star_callout_spans(
    raw_doc: &str,
    constellation_id: &ConstellationId,
) -> Result<Vec<StarCalloutSpan>, ObservatoryError> {
    let body_offset = body_start_offset(raw_doc)?;
    let mut spans = Vec::new();
    let mut fence: Option<FenceState> = None;
    let mut heading_stack: Vec<(usize, String)> = Vec::new();
    let mut enclosing_h2: Option<String> = None;
    let mut cursor = body_offset;

    while cursor < raw_doc.len() {
        let (line, content_end, line_after) = next_raw_line(raw_doc, cursor);

        if let Some(active) = fence {
            if is_fence_close(line, active) {
                fence = None;
            }
            cursor = line_after;
            continue;
        }
        if let Some(opened) = detect_fence_open(line) {
            fence = Some(opened);
            cursor = line_after;
            continue;
        }
        if let Some((level, title)) = parse_atx_heading(line) {
            if level == 2 && title == "Human notes" {
                break;
            }
            while heading_stack
                .last()
                .is_some_and(|(top_level, _)| *top_level >= level)
            {
                heading_stack.pop();
            }
            heading_stack.push((level, title.to_owned()));
            if level == 2 {
                enclosing_h2 = Some(title.to_owned());
            } else if level < 2 {
                enclosing_h2 = None;
            }
            cursor = line_after;
            continue;
        }

        if line.starts_with('>') {
            let stripped = line
                .strip_prefix('>')
                .map(|s| s.strip_prefix(' ').unwrap_or(s))
                .unwrap_or("");
            if let Some(after_tag) = stripped.strip_prefix("[!star]") {
                let start_byte = cursor;
                let mut end_byte = content_end;
                let mut scan = line_after;
                while scan < raw_doc.len() {
                    let (scan_line, scan_content_end, scan_after) = next_raw_line(raw_doc, scan);
                    if !scan_line.starts_with('>') {
                        break;
                    }
                    let scan_stripped = scan_line
                        .strip_prefix('>')
                        .map(|s| s.strip_prefix(' ').unwrap_or(s))
                        .unwrap_or("");
                    if scan_stripped.starts_with("[!star]") {
                        break;
                    }
                    end_byte = scan_content_end;
                    scan = scan_after;
                }

                let id_candidate = after_tag.split('·').next().map(str::trim).unwrap_or("");
                if is_valid_star_id(id_candidate) {
                    let heading_path = heading_stack
                        .iter()
                        .map(|(_, t)| t.as_str())
                        .collect::<Vec<_>>()
                        .join("\0");
                    let raw_callout = &raw_doc[start_byte..end_byte];
                    let base =
                        compute_star_base_internal(raw_callout, constellation_id, &heading_path);
                    spans.push(StarCalloutSpan {
                        star_id: StarId(id_candidate.to_owned()),
                        heading_path,
                        enclosing_h2: enclosing_h2.clone(),
                        start_byte,
                        end_byte,
                        base,
                    });
                }

                cursor = scan;
                continue;
            }
        }

        cursor = line_after;
    }

    Ok(spans)
}

/// Lists valid Star callout IDs declared in a Constellation note using the Observatory parser
/// (skipping YAML frontmatter, fenced code blocks, and everything under `## Human notes`, `4-Q112`).
pub fn list_constellation_star_callout_ids(raw_doc: &str) -> Vec<StarId> {
    let placeholder = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
    scan_star_callout_spans(raw_doc, &placeholder)
        .map(|spans| spans.into_iter().map(|span| span.star_id).collect())
        .unwrap_or_default()
}

pub(crate) fn remove_callout_span(raw_doc: &str, span: &StarCalloutSpan) -> String {
    let before = &raw_doc[..span.start_byte];
    let after = &raw_doc[span.end_byte..];
    let after_no_nl = after
        .strip_prefix("\r\n")
        .or_else(|| after.strip_prefix('\n'))
        .unwrap_or(after);

    if after_no_nl.is_empty() {
        let eol = detect_line_ending(raw_doc);
        let trimmed_before = before.trim_end_matches(['\r', '\n']);
        return format!("{trimmed_before}{eol}");
    }

    let before_has_blank = before.ends_with("\r\n\r\n") || before.ends_with("\n\n");
    if before_has_blank
        && let Some(after_trimmed) = after_no_nl
            .strip_prefix("\r\n")
            .or_else(|| after_no_nl.strip_prefix('\n'))
    {
        let mut out = String::with_capacity(before.len() + after_trimmed.len());
        out.push_str(before);
        out.push_str(after_trimmed);
        return out;
    }

    let mut out = String::with_capacity(before.len() + after_no_nl.len());
    out.push_str(before);
    out.push_str(after_no_nl);
    out
}

pub(crate) fn find_section_insert_offset(
    raw_doc: &str,
    constellation_type: ConstellationType,
    target_heading: &str,
) -> Result<(usize, String), ObservatoryError> {
    let body_offset = body_start_offset(raw_doc)?;
    let required_h2s = required_sections_for_type(constellation_type);
    let target = target_heading.trim();
    if target.is_empty() || target == "Human notes" {
        return Err(observatory_error(
            ObservatoryErrorCode::MissingSection,
            "A required section is missing.",
        ));
    }

    let mut fence: Option<FenceState> = None;
    let mut heading_stack: Vec<(usize, String)> = Vec::new();
    let mut enclosing_h2: Option<String> = None;
    let mut matched: Option<(usize, String)> = None;
    let mut cursor = body_offset;

    while cursor < raw_doc.len() {
        let (line, _content_end, line_after) = next_raw_line(raw_doc, cursor);

        if let Some(active) = fence {
            if is_fence_close(line, active) {
                fence = None;
            }
            cursor = line_after;
            continue;
        }
        if let Some(opened) = detect_fence_open(line) {
            fence = Some(opened);
            cursor = line_after;
            continue;
        }
        if let Some((level, title)) = parse_atx_heading(line) {
            if let Some((matched_level, ref matched_path)) = matched {
                if (level == 2 && title == "Human notes") || level <= matched_level {
                    return Ok((cursor, matched_path.clone()));
                }
            } else if level == 2 && title == "Human notes" {
                break;
            }

            while heading_stack
                .last()
                .is_some_and(|(top_level, _)| *top_level >= level)
            {
                heading_stack.pop();
            }
            heading_stack.push((level, title.to_owned()));
            if level == 2 {
                enclosing_h2 = Some(title.to_owned());
            } else if level < 2 {
                enclosing_h2 = None;
            }

            if matched.is_none()
                && enclosing_h2
                    .as_deref()
                    .is_some_and(|h2| required_h2s.contains(&h2))
            {
                let heading_path = heading_stack
                    .iter()
                    .map(|(_, t)| t.as_str())
                    .collect::<Vec<_>>()
                    .join("\0");
                if heading_path == target || (level == 2 && title == target) {
                    matched = Some((level, heading_path));
                }
            }
        }

        cursor = line_after;
    }

    if let Some((_, matched_path)) = matched {
        Ok((raw_doc.len(), matched_path))
    } else {
        Err(observatory_error(
            ObservatoryErrorCode::MissingSection,
            "A required section is missing.",
        ))
    }
}

pub(crate) fn insert_callout_at_section(
    raw_doc: &str,
    insert_offset: usize,
    rendered_callout: &str,
) -> String {
    let eol = detect_line_ending(raw_doc);
    let prefix = raw_doc[..insert_offset].trim_end_matches(['\r', '\n']);
    let suffix = &raw_doc[insert_offset..];
    let suffix_trimmed = suffix.trim_start_matches(['\r', '\n']);
    let rendered = apply_line_ending(rendered_callout, eol);
    let mut out =
        String::with_capacity(prefix.len() + rendered.len() + suffix_trimmed.len() + eol.len() * 4);
    out.push_str(prefix);
    out.push_str(eol);
    out.push_str(eol);
    out.push_str(&rendered);
    if suffix_trimmed.is_empty() {
        out.push_str(eol);
    } else {
        out.push_str(eol);
        out.push_str(eol);
        out.push_str(suffix_trimmed);
    }
    out
}

fn star_kind_as_str(kind: StarKind) -> &'static str {
    match kind {
        StarKind::Behavior => "behavior",
        StarKind::Test => "test",
        StarKind::Contract => "contract",
        StarKind::Invariant => "invariant",
        StarKind::Config => "config",
        StarKind::DataModel => "data-model",
        StarKind::Flow => "flow",
        StarKind::Decision => "decision",
        StarKind::Glossary => "glossary",
        StarKind::Gotcha => "gotcha",
    }
}

fn line_type_as_str(line_type: LineType) -> &'static str {
    match line_type {
        LineType::Contracts => "contracts",
        LineType::TestedBy => "tested-by",
        LineType::Affects => "affects",
        LineType::Link => "link",
    }
}

pub(crate) fn format_markdown_code_span(value: &str) -> String {
    let mut max_run = 0_usize;
    let mut cur = 0_usize;
    for &b in value.as_bytes() {
        if b == b'`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let fence = "`".repeat(max_run + 1);
    let needs_pad = value.starts_with('`')
        || value.ends_with('`')
        || (value.starts_with(' ') && value.ends_with(' '));
    if needs_pad {
        format!("{fence} {value} {fence}")
    } else {
        format!("{fence}{value}{fence}")
    }
}

fn format_coordinate_spec_rhs(spec: &CoordinateSpec) -> String {
    match spec {
        CoordinateSpec::Pending => "pending".to_owned(),
        CoordinateSpec::Concrete { path, symbol, fp } => {
            let path_span = format_markdown_code_span(path);
            let fp_span = format_markdown_code_span(fp);
            match symbol {
                Some(sym) => {
                    let sym_span = format_markdown_code_span(sym);
                    format!("{path_span} · symbol: {sym_span} · fp: {fp_span}")
                }
                None => format!("{path_span} · fp: {fp_span}"),
            }
        }
    }
}

fn validate_coordinate_spec_fields(
    spec: &CoordinateSpec,
    allow_pending: bool,
) -> Result<(), ObservatoryError> {
    let invalid = || {
        observatory_error(
            ObservatoryErrorCode::InvalidCoordinates,
            "Invalid coordinates for this star.",
        )
    };
    match spec {
        CoordinateSpec::Pending => {
            if allow_pending {
                Ok(())
            } else {
                Err(invalid())
            }
        }
        CoordinateSpec::Concrete { path, symbol, fp } => {
            validate_region_path(path).map_err(|_| invalid())?;
            if fp.is_empty() || fp.contains(['\r', '\n']) {
                return Err(invalid());
            }
            if let Some(sym) = symbol
                && (sym.is_empty() || sym.contains(['\r', '\n']))
            {
                return Err(invalid());
            }
            Ok(())
        }
    }
}

fn validate_pulse_token(pulse: Option<&str>) -> Result<(), ObservatoryError> {
    let Some(token) = pulse else {
        return Ok(());
    };
    if token.is_empty() || token == "-" || token.chars().any(char::is_whitespace) {
        return Err(observatory_error(
            ObservatoryErrorCode::InvalidStar,
            "Invalid star format.",
        ));
    }
    check_no_secrets(token)
}

fn render_star_callout(
    star_id: &StarId,
    kind: StarKind,
    prose: &str,
    primary_coordinate: Option<&CoordinateSpec>,
    also: &[CoordinateSpec],
    lines: &[StarLine],
) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "> [!star] {} · {}\n> {}",
        star_id.0,
        star_kind_as_str(kind),
        prose
    );
    if let Some(primary) = primary_coordinate {
        let _ = write!(
            out,
            "\n> coordinates: {}",
            format_coordinate_spec_rhs(primary)
        );
    }
    for secondary in also {
        let _ = write!(out, "\n> also: {}", format_coordinate_spec_rhs(secondary));
    }
    for line in lines {
        let _ = write!(
            out,
            "\n> {}:: [[{}]]",
            line_type_as_str(line.line_type),
            line.target_raw.trim()
        );
    }
    out
}

fn validate_and_render_star_mutation(
    galaxy_root: &Path,
    frontmatter: &ParsedFrontmatter,
    star_id: &StarId,
    heading_path: &str,
    mutation: &StarPublishMutation,
    known_index: &KnownConstellationIndex,
    config: &ObservatoryConfig,
) -> Result<String, ObservatoryError> {
    if !is_star_kind_allowed(frontmatter.constellation_type, mutation.kind) {
        return Err(observatory_error(
            ObservatoryErrorCode::KindNotAllowed,
            "Star kind is not allowed in this constellation.",
        ));
    }

    validate_pulse_token(mutation.pulse_id.as_deref())?;

    let prose_lines: Vec<&str> = mutation
        .text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    validate_star_prose(&prose_lines, config)?;
    let joined_prose = prose_lines.join(" ");

    if let Some(ref primary) = mutation.primary_coordinate {
        validate_coordinate_spec_fields(primary, true)?;
    }
    for secondary in &mutation.also {
        validate_coordinate_spec_fields(secondary, false)?;
    }
    validate_coordinate_cardinality(
        mutation.kind,
        &mutation.primary_coordinate,
        &mutation.also,
        config,
    )?;

    let mut dedup_lines: Vec<StarLine> = Vec::new();
    let mut line_dedup: HashSet<(String, LineType)> = HashSet::new();
    for line in &mutation.lines {
        let Some((resolved_path, target_constellation)) = known_index.resolve(&line.target_raw)
        else {
            return Err(observatory_error(
                ObservatoryErrorCode::InvalidLineTarget,
                "Line target is missing or ambiguous.",
            ));
        };
        if line_dedup.insert((resolved_path, line.line_type)) {
            dedup_lines.push(StarLine {
                line_type: line.line_type,
                target_raw: line.target_raw.trim().to_owned(),
                target_constellation,
            });
        }
    }

    let rendered = render_star_callout(
        star_id,
        mutation.kind,
        &joined_prose,
        mutation.primary_coordinate.as_ref(),
        &mutation.also,
        &dedup_lines,
    );
    let candidate = Star {
        id: star_id.clone(),
        constellation_id: frontmatter.id.clone(),
        heading: heading_path.to_owned(),
        kind: mutation.kind,
        text: joined_prose,
        primary_coordinate: mutation.primary_coordinate.clone(),
        also: mutation.also.clone(),
        lines: dedup_lines,
        base: compute_star_base_internal(&rendered, &frontmatter.id, heading_path),
    };
    validate_star_secrets(&candidate, true)?;
    if let Some(ref primary) = candidate.primary_coordinate {
        check_source_lines_for_fp_secrets(galaxy_root, primary)?;
    }
    for secondary in &candidate.also {
        check_source_lines_for_fp_secrets(galaxy_root, secondary)?;
    }

    Ok(rendered)
}

const RECOVERY_JOURNAL_FORMAT_VERSION: u32 = 2;
const RECOVERY_GITIGNORE_CONTENT: &[u8] = b"*\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RecoveryPhase {
    Preparing,
    Committing,
    RollingBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RecoveryOperationKind {
    ObservatoryPublish,
    ObservatoryDelete,
    HumanEditProcess,
    HumanEditApply,
    HumanEditRevert,
    HumanEditReconcile,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum RecoveryTarget {
    ConstellationNote {
        relative_path: String,
    },
    StarMetadata {
        star_id: StarId,
    },
    LocalPreservation {
        file_name: String,
        preservation_root_sha256: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecoverableWrite {
    pub(crate) target: RecoveryTarget,
    pub(crate) expected_bytes: Option<Vec<u8>>,
    pub(crate) target_bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecoveryFileOp {
    pub(crate) target: RecoveryTarget,
    pub(crate) original_bytes_hex: Option<String>,
    pub(crate) target_bytes_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RecoveryJournal {
    pub(crate) format_version: u32,
    pub(crate) tx_id: String,
    pub(crate) observatory_root_sha256: String,
    pub(crate) operation_kind: RecoveryOperationKind,
    pub(crate) phase: RecoveryPhase,
    pub(crate) operations: Vec<RecoveryFileOp>,
}

#[cfg(test)]
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecoveryHookEvent {
    BeforeWrite(usize),
    BeforeTransitionToRollingBack,
    BeforeRollback(usize),
    BeforeJournalRemove,
}

pub(crate) fn check_bytes_no_secrets(bytes: &[u8]) -> Result<(), ObservatoryError> {
    let text = std::str::from_utf8(bytes).map_err(|_| {
        observatory_error(
            ObservatoryErrorCode::SanitizationFailed,
            "Content could not be checked safely.",
        )
    })?;
    check_no_secrets(text)
}

pub(crate) fn canonical_path_sha256(path: &Path) -> Result<String, ObservatoryError> {
    let canonical = fs::canonicalize(path).map_err(|_| observatory_io_error())?;
    let mut rendered = canonical.to_string_lossy().into_owned();
    if let Some(stripped) = rendered.strip_prefix(r"\\?\UNC\") {
        rendered = format!("//{stripped}");
    } else if let Some(stripped) = rendered.strip_prefix(r"\\?\") {
        rendered = stripped.to_owned();
    }
    rendered = rendered.replace('\\', "/");
    while rendered.len() > 1 && rendered.ends_with('/') {
        if rendered.len() == 3 && rendered.as_bytes()[1] == b':' {
            break;
        }
        rendered.pop();
    }
    #[cfg(windows)]
    {
        rendered = rendered.to_ascii_lowercase();
    }
    let digest = Sha256::digest(rendered.as_bytes());
    Ok(ikore_text_policy::lower_hex(&digest))
}

fn is_valid_preservation_file_name(file_name: &str) -> bool {
    if file_name.is_empty()
        || file_name.contains(['/', '\\', ':', '\0'])
        || file_name.contains("..")
    {
        return false;
    }
    let Some(stem) = file_name.strip_suffix(".md") else {
        return false;
    };
    let Some((star_part, hash_part)) = stem.split_once('-') else {
        return false;
    };
    !hash_part.contains('-')
        && is_valid_star_id(star_part)
        && hash_part.len() == 32
        && hash_part
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn verify_path_not_symlink(path: &Path) -> Result<(), ObservatoryError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) {
                return Err(observatory_io_error());
            }
            if !meta.is_file() {
                return Err(observatory_io_error());
            }
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err(observatory_io_error()),
    }
}

fn read_optional_file_bytes(path: &Path) -> Result<Option<Vec<u8>>, ObservatoryError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
                return Err(observatory_io_error());
            }
            fs::read(path).map(Some).map_err(|_| observatory_io_error())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(observatory_io_error()),
    }
}

fn matches_known_tx_state(current: Option<&[u8]>, original: Option<&[u8]>, target: &[u8]) -> bool {
    current == original || current == Some(target)
}

fn decode_lower_hex(hex: &str) -> Result<Vec<u8>, ObservatoryError> {
    if !hex.len().is_multiple_of(2) {
        return Err(observatory_io_error());
    }
    let bytes = hex.as_bytes();
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(observatory_io_error());
    }
    let mut out = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let hi = match pair[0] {
            b'0'..=b'9' => pair[0] - b'0',
            b'a'..=b'f' => pair[0] - b'a' + 10,
            _ => return Err(observatory_io_error()),
        };
        let lo = match pair[1] {
            b'0'..=b'9' => pair[1] - b'0',
            b'a'..=b'f' => pair[1] - b'a' + 10,
            _ => return Err(observatory_io_error()),
        };
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn ensure_sky_recovery_dir_safe(observatory_dir: &Path) -> Result<(), ObservatoryError> {
    let sky_dir = observatory_dir.join(".sky");
    match fs::symlink_metadata(&sky_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(observatory_io_error());
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(observatory_io_error()),
    }
    let recovery_dir = sky_dir.join("recovery");
    match fs::symlink_metadata(&recovery_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(observatory_io_error());
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(observatory_io_error()),
    }
    Ok(())
}

fn ensure_recovery_dir_and_gitignore(observatory_dir: &Path) -> Result<PathBuf, ObservatoryError> {
    ensure_sky_recovery_dir_safe(observatory_dir)?;
    let recovery_dir = observatory_dir.join(".sky").join("recovery");
    fs::create_dir_all(&recovery_dir).map_err(|_| observatory_io_error())?;

    let gitignore_path = recovery_dir.join(".gitignore");
    match fs::symlink_metadata(&gitignore_path) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
                return Err(observatory_io_error());
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(observatory_io_error()),
    }
    if fs::read(&gitignore_path).ok().as_deref() != Some(RECOVERY_GITIGNORE_CONTENT) {
        write_file_atomically(&gitignore_path, RECOVERY_GITIGNORE_CONTENT)?;
    }

    Ok(recovery_dir)
}

fn resolve_recovery_target(
    observatory_dir: &Path,
    operation_kind: RecoveryOperationKind,
    target: &RecoveryTarget,
    authorized_preservation_dir: Option<&Path>,
) -> Result<PathBuf, ObservatoryError> {
    match target {
        RecoveryTarget::ConstellationNote { relative_path } => {
            validate_constellation_relative_path(relative_path)
                .map_err(|_| observatory_io_error())?;
            ensure_no_symlinks_under_observatory(observatory_dir, relative_path)
                .map_err(|_| observatory_io_error())?;
            let path = observatory_dir.join(relative_path);
            verify_path_not_symlink(&path)?;
            Ok(path)
        }
        RecoveryTarget::StarMetadata { star_id } => {
            if !is_valid_star_id(&star_id.0) {
                return Err(observatory_io_error());
            }
            ensure_sky_stars_dir_safe(observatory_dir).map_err(|_| observatory_io_error())?;
            let path = observatory_dir
                .join(".sky")
                .join("stars")
                .join(format!("{}.md", star_id.0));
            verify_path_not_symlink(&path)?;
            Ok(path)
        }
        RecoveryTarget::LocalPreservation {
            file_name,
            preservation_root_sha256,
        } => {
            if operation_kind != RecoveryOperationKind::HumanEditRevert
                || !is_valid_preservation_file_name(file_name)
                || !is_lower_sha256_hex(preservation_root_sha256)
            {
                return Err(observatory_io_error());
            }
            let Some(dir) = authorized_preservation_dir else {
                return Err(observatory_io_error());
            };
            match fs::symlink_metadata(dir) {
                Ok(meta) => {
                    if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                        return Err(observatory_io_error());
                    }
                }
                Err(_) => return Err(observatory_io_error()),
            }
            let actual_root_hash = canonical_path_sha256(dir)?;
            if actual_root_hash != *preservation_root_sha256 {
                return Err(observatory_io_error());
            }
            let obs_canon =
                fs::canonicalize(observatory_dir).map_err(|_| observatory_io_error())?;
            let dir_canon = fs::canonicalize(dir).map_err(|_| observatory_io_error())?;
            if dir_canon.starts_with(&obs_canon) {
                return Err(observatory_io_error());
            }
            let path = dir.join(file_name);
            verify_path_not_symlink(&path)?;
            Ok(path)
        }
    }
}

/// Recovers any pending journaled publication in `observatory/.sky/recovery/`
/// (`OF-R11`, `4-Q15`, `4-Q18`, `4-Q22`, `4-Q23`, `HE-R11`).
///
/// Only the presence of a pending journal file characterizes an interrupted publication.
/// Recovery is strictly fail-closed: checkout binding, typed targets, host preservation root
/// authority, and whole-batch plus pre-write third-revision checks all run before any mutation.
pub(crate) fn recover_pending_publications(
    observatory_dir: &Path,
    authorized_preservation_dir: Option<&Path>,
) -> Result<(), ObservatoryError> {
    recover_pending_publications_inner(observatory_dir, authorized_preservation_dir, None)
}

#[cfg(test)]
pub(crate) fn recover_pending_publications_with_hook(
    observatory_dir: &Path,
    authorized_preservation_dir: Option<&Path>,
    hook: &mut dyn FnMut(RecoveryHookEvent) -> Result<(), ObservatoryError>,
) -> Result<(), ObservatoryError> {
    recover_pending_publications_inner(observatory_dir, authorized_preservation_dir, Some(hook))
}

fn recover_pending_publications_inner(
    observatory_dir: &Path,
    authorized_preservation_dir: Option<&Path>,
    #[allow(unused_mut)] mut hook: RecoveryHook<'_>,
) -> Result<(), ObservatoryError> {
    let recovery_dir = observatory_dir.join(".sky").join("recovery");
    match fs::symlink_metadata(&recovery_dir) {
        Ok(meta) => {
            if is_symlink_or_reparse_point(&meta) || !meta.is_dir() {
                return Err(observatory_io_error());
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(observatory_io_error()),
    }
    ensure_sky_recovery_dir_safe(observatory_dir)?;

    let entries = fs::read_dir(&recovery_dir).map_err(|_| observatory_io_error())?;
    let mut journal_paths: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| observatory_io_error())?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| observatory_io_error())?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            return Err(observatory_io_error());
        };
        if name == ".gitignore" {
            if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
                return Err(observatory_io_error());
            }
            continue;
        }
        if is_symlink_or_reparse_point(&meta) || !meta.is_file() {
            return Err(observatory_io_error());
        }
        if is_sky_tmp_file_name(&name) {
            let _ = fs::remove_file(&path);
            continue;
        }
        if is_sky_stage_file_name(&name) {
            // In-flight pre-staged journals are cleaned by startup/open recovery (`5-Q24`),
            // never during a live `commit_staged_recoverable_writes` call.
            continue;
        }
        if name.ends_with(".json") {
            journal_paths.push(path);
        }
    }
    journal_paths.sort();

    if journal_paths.is_empty() {
        return Ok(());
    }

    let expected_obs_hash = canonical_path_sha256(observatory_dir)?;

    for journal_path in journal_paths {
        let bytes = fs::read(&journal_path).map_err(|_| observatory_io_error())?;
        let journal: RecoveryJournal =
            serde_json::from_slice(&bytes).map_err(|_| observatory_io_error())?;
        if journal.format_version != RECOVERY_JOURNAL_FORMAT_VERSION
            || journal.operations.is_empty()
            || !is_lower_sha256_hex(&journal.observatory_root_sha256)
            || journal.observatory_root_sha256 != expected_obs_hash
        {
            return Err(observatory_io_error());
        }

        let mut decoded_ops: Vec<(PathBuf, Option<Vec<u8>>, Vec<u8>)> =
            Vec::with_capacity(journal.operations.len());
        let mut seen_paths: HashSet<PathBuf> = HashSet::with_capacity(journal.operations.len());
        for op in &journal.operations {
            let resolved_path = resolve_recovery_target(
                observatory_dir,
                journal.operation_kind,
                &op.target,
                authorized_preservation_dir,
            )?;
            if !seen_paths.insert(resolved_path.clone()) {
                return Err(observatory_io_error());
            }
            let original = match &op.original_bytes_hex {
                Some(hex) => Some(decode_lower_hex(hex)?),
                None => None,
            };
            let target = decode_lower_hex(&op.target_bytes_hex)?;
            if let Some(original_bytes) = &original {
                check_bytes_no_secrets(original_bytes).map_err(|_| observatory_io_error())?;
            }
            check_bytes_no_secrets(&target).map_err(|_| observatory_io_error())?;
            decoded_ops.push((resolved_path, original, target));
        }

        // 4-Q22 Pass 1: inspect the ENTIRE batch before mutating any file.
        for (path, orig_opt, target_bytes) in &decoded_ops {
            let current = read_optional_file_bytes(path)?;
            if !matches_known_tx_state(
                current.as_deref(),
                orig_opt.as_deref(),
                target_bytes.as_slice(),
            ) {
                return Err(observatory_io_error());
            }
        }

        match journal.phase {
            RecoveryPhase::Committing => {
                for (idx, (path, orig_opt, target_bytes)) in decoded_ops.iter().enumerate() {
                    #[cfg(test)]
                    if let Some(ref mut cb) = hook {
                        cb(RecoveryHookEvent::BeforeWrite(idx))?;
                    }
                    #[cfg(not(test))]
                    {
                        let _ = (idx, &hook);
                    }

                    // 4-Q22 Pass 2: recheck immediately before writing.
                    let current = read_optional_file_bytes(path)?;
                    if !matches_known_tx_state(
                        current.as_deref(),
                        orig_opt.as_deref(),
                        target_bytes.as_slice(),
                    ) {
                        return Err(observatory_io_error());
                    }
                    if current.as_deref() != Some(target_bytes.as_slice()) {
                        if let Some(parent) = path.parent() {
                            fs::create_dir_all(parent).map_err(|_| observatory_io_error())?;
                        }
                        write_file_atomically_checked(path, target_bytes, || {
                            if read_optional_file_bytes(path)? != current {
                                return Err(observatory_io_error());
                            }
                            Ok(())
                        })?;
                    }
                }
            }
            RecoveryPhase::Preparing | RecoveryPhase::RollingBack => {
                for (idx, (path, orig_opt, target_bytes)) in decoded_ops.iter().enumerate().rev() {
                    #[cfg(test)]
                    if let Some(ref mut cb) = hook {
                        cb(RecoveryHookEvent::BeforeRollback(idx))?;
                    }
                    #[cfg(not(test))]
                    {
                        let _ = (idx, &hook);
                    }

                    // 4-Q22 Pass 2: recheck immediately before restoring or removing.
                    let current = read_optional_file_bytes(path)?;
                    if !matches_known_tx_state(
                        current.as_deref(),
                        orig_opt.as_deref(),
                        target_bytes.as_slice(),
                    ) {
                        return Err(observatory_io_error());
                    }
                    if current.as_deref() != orig_opt.as_deref() {
                        match orig_opt {
                            Some(orig_bytes) => {
                                if let Some(parent) = path.parent() {
                                    fs::create_dir_all(parent)
                                        .map_err(|_| observatory_io_error())?;
                                }
                                write_file_atomically_checked(path, orig_bytes, || {
                                    if read_optional_file_bytes(path)? != current {
                                        return Err(observatory_io_error());
                                    }
                                    Ok(())
                                })?;
                            }
                            None => match fs::remove_file(path) {
                                Ok(()) => {}
                                Err(err) if err.kind() == ErrorKind::NotFound => {}
                                Err(_) => return Err(observatory_io_error()),
                            },
                        }
                    }
                }
            }
        }

        fs::remove_file(&journal_path).map_err(|_| observatory_io_error())?;
    }

    Ok(())
}

/// Executes a multi-file publication unit backed by a durable undo-safe recovery journal in
/// `observatory/.sky/recovery/` (`OF-R11`, `4-Q15`, `4-Q18`, `4-Q22`, `4-Q23`, `HE-R10`, `HE-R11`).
fn write_synced_temp_file(
    parent: &Path,
    prefix: &str,
    bytes: &[u8],
) -> Result<PathBuf, ObservatoryError> {
    fs::create_dir_all(parent).map_err(|_| observatory_io_error())?;
    let tmp_name = format!("{prefix}{}", generate_canonical_ulid());
    let tmp_path = parent.join(tmp_name);
    let write_res = (|| -> Result<(), ObservatoryError> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|_| observatory_io_error())?;
        file.write_all(bytes).map_err(|_| observatory_io_error())?;
        file.sync_all().map_err(|_| observatory_io_error())?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(tmp_path)
}

type StagedRecoverableOp = (PathBuf, Option<PathBuf>, Option<Vec<u8>>, Vec<u8>);

/// Pre-staged, fsynced temp files and `Preparing` recovery journal built OUTSIDE `checkout_guard`
/// so the guarded critical section only validates unchanged bytes and executes atomic renames
/// (`E11`, `p95 <= 50 ms`). Uncommitted temp files are deleted on drop.
pub(crate) struct StagedRecoverableBatch {
    observatory_dir: PathBuf,
    journal: RecoveryJournal,
    journal_tmp: Option<PathBuf>,
    journal_path: PathBuf,
    ops: Vec<StagedRecoverableOp>,
}

impl Drop for StagedRecoverableBatch {
    fn drop(&mut self) {
        if let Some(path) = self.journal_tmp.take() {
            let _ = fs::remove_file(path);
        }
        for (_, tmp_opt, _, _) in &mut self.ops {
            if let Some(path) = tmp_opt.take() {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// Writes and fsyncs all temp target files and the staged `Preparing` journal OUTSIDE
/// `checkout_guard` (`E11`). Never modifies any live Observatory file.
pub(crate) fn stage_recoverable_writes_outside_guard(
    observatory_dir: &Path,
    operation_kind: RecoveryOperationKind,
    writes: &[RecoverableWrite],
) -> Result<StagedRecoverableBatch, ObservatoryError> {
    let recovery_dir = ensure_recovery_dir_and_gitignore(observatory_dir)?;
    let observatory_root_sha256 = canonical_path_sha256(observatory_dir)?;

    let mut ops: Vec<StagedRecoverableOp> = Vec::with_capacity(writes.len());
    let mut operations: Vec<RecoveryFileOp> = Vec::with_capacity(writes.len());
    let mut seen_paths: HashSet<PathBuf> = HashSet::with_capacity(writes.len());

    let stage_result = (|| -> Result<(RecoveryJournal, PathBuf, PathBuf), ObservatoryError> {
        for write in writes {
            let path =
                resolve_recovery_target(observatory_dir, operation_kind, &write.target, None)?;
            if !seen_paths.insert(path.clone()) {
                return Err(observatory_io_error());
            }
            let prev = match &write.expected_bytes {
                Some(expected) => Some(expected.clone()),
                None => read_optional_file_bytes(&path)?,
            };
            if let Some(ref prev_bytes) = prev {
                check_bytes_no_secrets(prev_bytes)?;
            }
            check_bytes_no_secrets(&write.target_bytes)?;

            let parent = path.parent().ok_or_else(observatory_io_error)?;
            let tmp_path = write_synced_temp_file(parent, ".sky-tmp-", &write.target_bytes)?;
            operations.push(RecoveryFileOp {
                target: write.target.clone(),
                original_bytes_hex: prev.as_deref().map(ikore_text_policy::lower_hex),
                target_bytes_hex: ikore_text_policy::lower_hex(&write.target_bytes),
            });
            ops.push((path, Some(tmp_path), prev, write.target_bytes.clone()));
        }

        let tx_id = format!("tx_{}", generate_canonical_ulid());
        let journal = RecoveryJournal {
            format_version: RECOVERY_JOURNAL_FORMAT_VERSION,
            tx_id: tx_id.clone(),
            observatory_root_sha256,
            operation_kind,
            phase: RecoveryPhase::Preparing,
            operations,
        };
        let journal_path = recovery_dir.join(format!("{tx_id}.json"));
        let preparing_bytes = serde_json::to_vec(&journal).map_err(|_| observatory_io_error())?;
        let journal_tmp = write_synced_temp_file(&recovery_dir, ".sky-stage-", &preparing_bytes)?;

        Ok((journal, journal_tmp, journal_path))
    })();

    match stage_result {
        Ok((journal, journal_tmp, journal_path)) => Ok(StagedRecoverableBatch {
            observatory_dir: observatory_dir.to_path_buf(),
            journal,
            journal_tmp: Some(journal_tmp),
            journal_path,
            ops,
        }),
        Err(err) => {
            for (_, tmp_opt, _, _) in &mut ops {
                if let Some(path) = tmp_opt.take() {
                    let _ = fs::remove_file(path);
                }
            }
            Err(err)
        }
    }
}

/// Commits a pre-staged batch inside `checkout_guard` (`E11`): checks unchanged target bytes,
/// atomically publishes the already-fsynced `Preparing` journal, renames every already-fsynced
/// target temp file into place, and deletes the journal as the atomic commit point.
pub(crate) fn commit_staged_recoverable_writes(
    mut batch: StagedRecoverableBatch,
) -> Result<(), ObservatoryError> {
    if batch.ops.is_empty() {
        return Ok(());
    }

    recover_pending_publications(&batch.observatory_dir, None)?;

    // Verify every target still holds the exact bytes recorded in the journal before publishing it.
    for (path, _, prev_opt, _) in &batch.ops {
        let current = read_optional_file_bytes(path)?;
        if current.as_deref() != prev_opt.as_deref() {
            return Err(observatory_io_error());
        }
    }

    let journal_tmp = batch.journal_tmp.take().ok_or_else(observatory_io_error)?;
    if fs::rename(&journal_tmp, &batch.journal_path).is_err() {
        let _ = fs::remove_file(&journal_tmp);
        return Err(observatory_io_error());
    }

    let resolved_ops: Vec<(PathBuf, Option<Vec<u8>>, Vec<u8>)> = batch
        .ops
        .iter()
        .map(|(p, _, prev, target)| (p.clone(), prev.clone(), target.clone()))
        .collect();

    for idx in 0..batch.ops.len() {
        let target_path = batch.ops[idx].0.clone();
        let tmp_path = batch.ops[idx].1.take().ok_or_else(observatory_io_error)?;
        let rename_res = fs::rename(&tmp_path, &target_path).map_err(|_| {
            let _ = fs::remove_file(&tmp_path);
            observatory_io_error()
        });
        if let Err(err) = rename_res {
            abort_and_rollback_transaction(
                &batch.journal_path,
                &mut batch.journal,
                &resolved_ops,
                idx,
                None,
            );
            return Err(err);
        }
    }

    if let Err(err) = fs::remove_file(&batch.journal_path).map_err(|_| observatory_io_error()) {
        abort_and_rollback_transaction(
            &batch.journal_path,
            &mut batch.journal,
            &resolved_ops,
            resolved_ops.len(),
            None,
        );
        return Err(err);
    }

    Ok(())
}

pub(crate) fn execute_recoverable_writes(
    observatory_dir: &Path,
    operation_kind: RecoveryOperationKind,
    authorized_preservation_dir: Option<&Path>,
    writes: &[RecoverableWrite],
) -> Result<(), ObservatoryError> {
    execute_recoverable_writes_inner(
        observatory_dir,
        operation_kind,
        authorized_preservation_dir,
        writes,
        None,
    )
}

#[cfg(test)]
pub(crate) fn execute_recoverable_writes_with_hook(
    observatory_dir: &Path,
    operation_kind: RecoveryOperationKind,
    authorized_preservation_dir: Option<&Path>,
    writes: &[RecoverableWrite],
    hook: &mut dyn FnMut(RecoveryHookEvent) -> Result<(), ObservatoryError>,
) -> Result<(), ObservatoryError> {
    execute_recoverable_writes_inner(
        observatory_dir,
        operation_kind,
        authorized_preservation_dir,
        writes,
        Some(hook),
    )
}

#[cfg(test)]
pub(crate) fn write_interrupted_journal_for_test(
    observatory_dir: &Path,
    operation_kind: RecoveryOperationKind,
    authorized_preservation_dir: Option<&Path>,
    phase: RecoveryPhase,
    writes: &[RecoverableWrite],
    completed_prefix: usize,
) -> Result<PathBuf, ObservatoryError> {
    let recovery_dir = ensure_recovery_dir_and_gitignore(observatory_dir)?;
    let observatory_root_sha256 = canonical_path_sha256(observatory_dir)?;
    let mut resolved: Vec<(PathBuf, Vec<u8>)> = Vec::with_capacity(writes.len());
    let mut operations = Vec::with_capacity(writes.len());
    for write in writes {
        let path = resolve_recovery_target(
            observatory_dir,
            operation_kind,
            &write.target,
            authorized_preservation_dir,
        )?;
        let prev = read_optional_file_bytes(&path)?;
        operations.push(RecoveryFileOp {
            target: write.target.clone(),
            original_bytes_hex: prev.as_deref().map(ikore_text_policy::lower_hex),
            target_bytes_hex: ikore_text_policy::lower_hex(&write.target_bytes),
        });
        resolved.push((path, write.target_bytes.clone()));
    }

    let tx_id = format!("tx_{}", generate_canonical_ulid());
    let journal = RecoveryJournal {
        format_version: RECOVERY_JOURNAL_FORMAT_VERSION,
        tx_id: tx_id.clone(),
        observatory_root_sha256,
        operation_kind,
        phase,
        operations,
    };
    let journal_path = recovery_dir.join(format!("{tx_id}.json"));
    let journal_bytes = serde_json::to_vec(&journal).map_err(|_| observatory_io_error())?;
    write_file_atomically(&journal_path, &journal_bytes)?;

    for (path, target_bytes) in resolved.iter().take(completed_prefix) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|_| observatory_io_error())?;
        }
        write_file_atomically(path, target_bytes)?;
    }

    Ok(journal_path)
}

#[cfg(test)]
type RecoveryHook<'a> =
    Option<&'a mut dyn FnMut(RecoveryHookEvent) -> Result<(), ObservatoryError>>;

#[cfg(not(test))]
type RecoveryHook<'a> = Option<&'a mut ()>;

type ResolvedRecoveryOp = (PathBuf, Option<Vec<u8>>, Vec<u8>);

fn abort_and_rollback_transaction(
    journal_path: &Path,
    journal: &mut RecoveryJournal,
    resolved_ops: &[ResolvedRecoveryOp],
    written_count: usize,
    #[allow(unused_mut)] mut hook: RecoveryHook<'_>,
) {
    // If Write 0 itself failed before mutating any target file on disk, zero target files were
    // modified by this transaction; remove the unused `Preparing` journal directly so a pre-write
    // rejection (such as a concurrent external save) does not leave a stale journal wedging loads.
    if written_count == 0 {
        let _ = fs::remove_file(journal_path);
        return;
    }

    // Transition `Preparing -> RollingBack` on a best-effort basis. Even if this write fails,
    // the on-disk journal remains `Preparing`, whose recovery semantics are also rollback-only,
    // so a communicated error can never turn into a published commit on reopen.
    #[cfg(test)]
    let transition_hook_ok = if let Some(ref mut cb) = hook {
        cb(RecoveryHookEvent::BeforeTransitionToRollingBack).is_ok()
    } else {
        true
    };
    #[cfg(not(test))]
    let transition_hook_ok = {
        let _ = &hook;
        true
    };

    if transition_hook_ok {
        journal.phase = RecoveryPhase::RollingBack;
        if let Ok(rb_bytes) = serde_json::to_vec(journal) {
            let _ = write_file_atomically(journal_path, &rb_bytes);
        }
    }

    let mut rollback_all_ok = true;
    for rb_idx in (0..resolved_ops.len()).rev() {
        let (rb_path, prev_opt, target_bytes) = &resolved_ops[rb_idx];
        let Ok(current) = read_optional_file_bytes(rb_path) else {
            rollback_all_ok = false;
            continue;
        };
        if current.as_deref() == prev_opt.as_deref() {
            continue;
        }
        // 4-Q22: never overwrite or delete a third revision during rollback; preserve it and keep journal.
        if rb_idx >= written_count || current.as_deref() != Some(target_bytes.as_slice()) {
            rollback_all_ok = false;
            continue;
        }

        #[cfg(test)]
        let rb_hook_res = if let Some(ref mut cb) = hook {
            cb(RecoveryHookEvent::BeforeRollback(rb_idx))
        } else {
            Ok(())
        };
        #[cfg(not(test))]
        let rb_hook_res: Result<(), ObservatoryError> = Ok(());

        let rb_res = rb_hook_res.and_then(|()| {
            // 4-Q22: recheck immediately after hook and before mutating disk.
            let latest = read_optional_file_bytes(rb_path)?;
            if latest.as_deref() == prev_opt.as_deref() {
                return Ok(());
            }
            if latest.as_deref() != Some(target_bytes.as_slice()) {
                return Err(observatory_io_error());
            }
            match prev_opt {
                Some(prev_bytes) => write_file_atomically(rb_path, prev_bytes),
                None => match fs::remove_file(rb_path) {
                    Ok(()) => Ok(()),
                    Err(remove_err) if remove_err.kind() == ErrorKind::NotFound => Ok(()),
                    Err(_) => Err(observatory_io_error()),
                },
            }
        });
        if rb_res.is_err() {
            rollback_all_ok = false;
        }
    }

    // Never remove the journal when rollback did not finish cleanly or a third revision was seen.
    if rollback_all_ok {
        let _ = fs::remove_file(journal_path);
    }
}

fn execute_recoverable_writes_inner(
    observatory_dir: &Path,
    operation_kind: RecoveryOperationKind,
    authorized_preservation_dir: Option<&Path>,
    writes: &[RecoverableWrite],
    #[allow(unused_mut)] mut hook: RecoveryHook<'_>,
) -> Result<(), ObservatoryError> {
    if writes.is_empty() {
        return Ok(());
    }

    recover_pending_publications(observatory_dir, authorized_preservation_dir)?;
    let recovery_dir = ensure_recovery_dir_and_gitignore(observatory_dir)?;
    let observatory_root_sha256 = canonical_path_sha256(observatory_dir)?;

    let mut resolved_ops: Vec<(PathBuf, Option<Vec<u8>>, Vec<u8>)> =
        Vec::with_capacity(writes.len());
    let mut operations: Vec<RecoveryFileOp> = Vec::with_capacity(writes.len());
    let mut seen_paths: HashSet<PathBuf> = HashSet::with_capacity(writes.len());

    for write in writes {
        let path = resolve_recovery_target(
            observatory_dir,
            operation_kind,
            &write.target,
            authorized_preservation_dir,
        )?;
        if !seen_paths.insert(path.clone()) {
            return Err(observatory_io_error());
        }
        let prev = read_optional_file_bytes(&path)?;
        if let Some(expected) = &write.expected_bytes
            && prev.as_deref() != Some(expected.as_slice())
        {
            return Err(observatory_io_error());
        }

        // HE-R10 defense-in-depth: never copy blocked content into a recovery journal (even hex-encoded).
        if let Some(ref prev_bytes) = prev {
            check_bytes_no_secrets(prev_bytes)?;
        }
        check_bytes_no_secrets(&write.target_bytes)?;

        operations.push(RecoveryFileOp {
            target: write.target.clone(),
            original_bytes_hex: prev.as_deref().map(ikore_text_policy::lower_hex),
            target_bytes_hex: ikore_text_policy::lower_hex(&write.target_bytes),
        });
        resolved_ops.push((path, prev, write.target_bytes.clone()));
    }

    let tx_id = format!("tx_{}", generate_canonical_ulid());
    let mut journal = RecoveryJournal {
        format_version: RECOVERY_JOURNAL_FORMAT_VERSION,
        tx_id: tx_id.clone(),
        observatory_root_sha256,
        operation_kind,
        phase: RecoveryPhase::Preparing,
        operations,
    };
    let journal_path = recovery_dir.join(format!("{tx_id}.json"));
    let preparing_bytes = serde_json::to_vec(&journal).map_err(|_| observatory_io_error())?;
    write_file_atomically(&journal_path, &preparing_bytes)?;

    for (idx, (path, prev_opt, target_bytes)) in resolved_ops.iter().enumerate() {
        #[cfg(test)]
        let hook_res = if let Some(ref mut cb) = hook {
            cb(RecoveryHookEvent::BeforeWrite(idx))
        } else {
            Ok(())
        };
        #[cfg(not(test))]
        let hook_res: Result<(), ObservatoryError> = {
            let _ = &hook;
            Ok(())
        };

        let write_res = hook_res.and_then(|()| {
            // 4-Q22: recheck immediately before writing to detect concurrent external revisions.
            let current = read_optional_file_bytes(path)?;
            if current.as_deref() != prev_opt.as_deref() {
                return Err(observatory_io_error());
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|_| observatory_io_error())?;
            }
            write_file_atomically_checked(path, target_bytes, || {
                if read_optional_file_bytes(path)?.as_deref() != prev_opt.as_deref() {
                    return Err(observatory_io_error());
                }
                Ok(())
            })
        });

        if let Err(err) = write_res {
            abort_and_rollback_transaction(&journal_path, &mut journal, &resolved_ops, idx, hook);
            return Err(err);
        }
    }

    // Removing the `Preparing` journal is the atomic commit point. If removal fails, roll back
    // so the communicated error can never become a published commit on reopen.
    #[cfg(test)]
    let remove_hook_res = if let Some(ref mut cb) = hook {
        cb(RecoveryHookEvent::BeforeJournalRemove)
    } else {
        Ok(())
    };
    #[cfg(not(test))]
    let remove_hook_res: Result<(), ObservatoryError> = Ok(());

    let remove_res = remove_hook_res
        .and_then(|()| fs::remove_file(&journal_path).map_err(|_| observatory_io_error()));
    if let Err(err) = remove_res {
        abort_and_rollback_transaction(
            &journal_path,
            &mut journal,
            &resolved_ops,
            resolved_ops.len(),
            hook,
        );
        return Err(err);
    }

    Ok(())
}

pub(crate) fn write_constellation_and_metadata_with_rollback(
    observatory_dir: &Path,
    operation_kind: RecoveryOperationKind,
    constellation_path: &str,
    original_note_bytes: &[u8],
    updated_note_bytes: &[u8],
    meta_writes: &[(StarId, Vec<u8>)],
) -> Result<(), ObservatoryError> {
    let mut writes = Vec::with_capacity(1 + meta_writes.len());
    writes.push(RecoverableWrite {
        target: RecoveryTarget::ConstellationNote {
            relative_path: constellation_path.to_owned(),
        },
        expected_bytes: Some(original_note_bytes.to_vec()),
        target_bytes: updated_note_bytes.to_vec(),
    });
    for (star_id, bytes) in meta_writes {
        writes.push(RecoverableWrite {
            target: RecoveryTarget::StarMetadata {
                star_id: star_id.clone(),
            },
            expected_bytes: None,
            target_bytes: bytes.clone(),
        });
    }
    execute_recoverable_writes(observatory_dir, operation_kind, None, &writes)
}

pub(crate) struct OtherConstellationsGuard {
    pub(crate) constellation_ids: HashSet<ConstellationId>,
    pub(crate) star_ids: HashSet<StarId>,
    pub(crate) has_unparseable_or_conflicted_other: bool,
}

pub(crate) fn scan_other_constellations_for_deletion_guard(
    observatory_dir: &Path,
    current_norm_path: &str,
    known_constellations: &[String],
) -> Result<OtherConstellationsGuard, ObservatoryError> {
    let mut guard = OtherConstellationsGuard {
        constellation_ids: HashSet::new(),
        star_ids: HashSet::new(),
        has_unparseable_or_conflicted_other: false,
    };

    for rel_path in known_constellations {
        if rel_path == current_norm_path {
            continue;
        }
        ensure_no_symlinks_under_observatory(observatory_dir, rel_path)?;
        let abs_path = observatory_dir.join(rel_path);
        let bytes = fs::read(&abs_path).map_err(|_| observatory_io_error())?;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            guard.has_unparseable_or_conflicted_other = true;
            continue;
        };
        if text.lines().any(|line| {
            line.starts_with("<<<<<<<")
                || line.starts_with("|||||||")
                || line.starts_with(">>>>>>>")
        }) {
            guard.has_unparseable_or_conflicted_other = true;
            continue;
        }
        let Ok((frontmatter, _body)) = parse_constellation_frontmatter(text) else {
            guard.has_unparseable_or_conflicted_other = true;
            continue;
        };
        guard.constellation_ids.insert(frontmatter.id.clone());
        match scan_star_callout_spans(text, &frontmatter.id) {
            Ok(spans) => {
                for span in spans {
                    guard.star_ids.insert(span.star_id);
                }
            }
            Err(_) => {
                guard.has_unparseable_or_conflicted_other = true;
            }
        }
    }

    Ok(guard)
}

pub(crate) struct PerStarValidation {
    pub(crate) star_id: Option<StarId>,
    pub(crate) start_byte: usize,
    pub(crate) end_byte: usize,
    pub(crate) start_line: u32,
    pub(crate) raw_callout: String,
    pub(crate) parsed_star: Option<Star>,
    pub(crate) errors: Vec<ObservatoryError>,
}

pub(crate) struct ConstellationHumanEditScan {
    pub(crate) frontmatter: ParsedFrontmatter,
    pub(crate) structural_errors: Vec<ObservatoryError>,
    pub(crate) section_errors: Vec<ObservatoryError>,
    pub(crate) human_notes_error: Option<ObservatoryError>,
    pub(crate) stars: Vec<PerStarValidation>,
    pub(crate) section_bases: BTreeMap<String, SectionRevisionBase>,
}

/// Reads syntactically valid Coordinate slots, even when the surrounding
/// callout is malformed. Human edits use this to protect source lines before
/// accepting, rejecting, or preserving the prose.
pub(crate) fn callout_coordinate_specs(
    raw_callout: &str,
) -> Vec<(crate::coordinates::CoordinateSlot, CoordinateSpec)> {
    use crate::coordinates::CoordinateSlot;

    let mut coordinates = Vec::new();
    let mut secondary = 0;
    for line in raw_callout.lines() {
        let Some(content) = line.strip_prefix('>').map(str::trim) else {
            continue;
        };
        if let Some(rhs) = content.strip_prefix("coordinates:") {
            if let Ok(spec) = parse_coordinate_rhs(rhs, true) {
                coordinates.push((CoordinateSlot::Primary, spec));
            }
        } else if let Some(rhs) = content.strip_prefix("also:") {
            if let Ok(spec) = parse_coordinate_rhs(rhs, false) {
                coordinates.push((CoordinateSlot::Also(secondary), spec));
            }
            secondary += 1;
        }
    }
    coordinates
}

pub(crate) fn scan_constellation_for_human_edit(
    galaxy_root: &Path,
    markdown: &str,
    known_constellations: &[String],
    config: &ObservatoryConfig,
) -> Result<ConstellationHumanEditScan, ObservatoryError> {
    let known_index = KnownConstellationIndex::new(galaxy_root, known_constellations);
    scan_constellation_for_human_edit_with_index(galaxy_root, markdown, &known_index, config)
}

pub(crate) fn scan_constellation_for_human_edit_with_index(
    galaxy_root: &Path,
    markdown: &str,
    known_index: &KnownConstellationIndex,
    config: &ObservatoryConfig,
) -> Result<ConstellationHumanEditScan, ObservatoryError> {
    let (frontmatter, body) = parse_constellation_frontmatter(markdown)?;
    let body_offset = body_start_offset(markdown)?;

    let mut structural_errors: Vec<ObservatoryError> = Vec::new();
    let mut section_errors: Vec<ObservatoryError> = Vec::new();
    if let Err(err) = check_no_secrets(&frontmatter.title) {
        section_errors.push(err);
    } else if validate_english_prose("constellation title", &frontmatter.title).is_err() {
        section_errors.push(observatory_error(
            ObservatoryErrorCode::EnglishRequired,
            "Observatory content must be in English.",
        ));
    }

    let human_notes_opt = match split_body_and_human_notes(&body) {
        Ok((_main, notes)) => notes,
        Err(err) => {
            structural_errors.push(err);
            None
        }
    };
    let human_notes_error = human_notes_opt
        .as_deref()
        .and_then(|notes| validate_human_notes(notes).err());

    let mut h2_headings: Vec<String> = Vec::new();
    let mut heading_stack: Vec<(usize, String)> = Vec::new();
    let mut enclosing_h2: Option<String> = None;
    let mut seen_star_ids: HashSet<StarId> = HashSet::new();
    let mut line_dedup: HashSet<(String, LineType)> = HashSet::new();
    let mut dummy_lines: Vec<StarLine> = Vec::new();
    let mut stars: Vec<PerStarValidation> = Vec::new();

    let mut fence: Option<FenceState> = None;
    let mut cursor = body_offset;
    let mut line_number = (markdown[..body_offset]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1) as u32;

    let ctx = ConstellationParseContext {
        check_coordinate_sources: false,
        galaxy_root,
        frontmatter: &frontmatter,
        known_index,
        config,
    };

    while cursor < markdown.len() {
        let (line, content_end, line_after) = next_raw_line(markdown, cursor);

        if let Some(active) = fence {
            if is_fence_close(line, active) {
                fence = None;
            }
            cursor = line_after;
            line_number = line_number.saturating_add(1);
            continue;
        }
        if let Some(opened) = detect_fence_open(line) {
            fence = Some(opened);
            cursor = line_after;
            line_number = line_number.saturating_add(1);
            continue;
        }

        if let Some((level, title)) = parse_atx_heading(line) {
            if level == 2 && title == "Human notes" {
                break;
            }
            if let Err(err) = check_no_secrets(title) {
                section_errors.push(err);
            } else if !title.is_empty() && validate_english_prose("heading", title).is_err() {
                section_errors.push(observatory_error(
                    ObservatoryErrorCode::EnglishRequired,
                    "Observatory content must be in English.",
                ));
            }
            while heading_stack
                .last()
                .is_some_and(|(top_level, _)| *top_level >= level)
            {
                heading_stack.pop();
            }
            heading_stack.push((level, title.to_owned()));
            if level == 2 {
                h2_headings.push(title.to_owned());
                enclosing_h2 = Some(title.to_owned());
            } else if level < 2 {
                enclosing_h2 = None;
            }
            cursor = line_after;
            line_number = line_number.saturating_add(1);
            continue;
        }

        if line.starts_with('>') {
            let stripped = line
                .strip_prefix('>')
                .map(|s| s.strip_prefix(' ').unwrap_or(s))
                .unwrap_or("");
            if stripped.starts_with("[!star]") || stripped.starts_with("[!") {
                let start_byte = cursor;
                let start_line = line_number;
                let mut end_byte = content_end;
                let mut scan = line_after;
                let mut consumed_lines = 1_u32;

                while scan < markdown.len() {
                    let (scan_line, scan_content_end, scan_after) = next_raw_line(markdown, scan);
                    if !scan_line.starts_with('>') {
                        break;
                    }
                    let scan_stripped = scan_line
                        .strip_prefix('>')
                        .map(|s| s.strip_prefix(' ').unwrap_or(s))
                        .unwrap_or("");
                    if scan_stripped.starts_with("[!star]") {
                        break;
                    }
                    end_byte = scan_content_end;
                    consumed_lines = consumed_lines.saturating_add(1);
                    scan = scan_after;
                }

                let raw_callout = markdown[start_byte..end_byte].to_owned();
                let raw_lines: Vec<&str> = raw_callout
                    .split('\n')
                    .map(|l| l.strip_suffix('\r').unwrap_or(l))
                    .collect();
                let header_id = stripped
                    .strip_prefix("[!star]")
                    .and_then(|rest| rest.split('·').next())
                    .map(str::trim)
                    .filter(|cand| is_valid_star_id(cand))
                    .map(|cand| StarId(cand.to_owned()));
                let heading_path = heading_stack
                    .iter()
                    .map(|(_, t)| t.as_str())
                    .collect::<Vec<_>>()
                    .join("\0");

                let mut per_star_errors = Vec::new();
                let parsed_star = parse_star_callout(
                    &ctx,
                    &heading_path,
                    enclosing_h2.as_deref(),
                    &raw_lines,
                    &mut seen_star_ids,
                    &mut per_star_errors,
                );
                stars.push(PerStarValidation {
                    star_id: parsed_star.as_ref().map(|s| s.id.clone()).or(header_id),
                    start_byte,
                    end_byte,
                    start_line,
                    raw_callout,
                    parsed_star,
                    errors: per_star_errors,
                });

                cursor = scan;
                line_number = line_number.saturating_add(consumed_lines);
                continue;
            }
        }

        if !line.trim().is_empty() {
            if let Err(err) = check_no_secrets(line) {
                section_errors.push(err);
            }
            let extracted = extract_lines_from_text(line);
            if !extracted.is_empty() {
                resolve_extracted_lines(
                    &extracted,
                    known_index,
                    &mut line_dedup,
                    &mut dummy_lines,
                    &mut section_errors,
                );
            }
            let prose_part = strip_spans_with_spaces(line, &extracted);
            if !prose_part.trim().is_empty()
                && validate_english_prose("section prose", &prose_part).is_err()
            {
                section_errors.push(observatory_error(
                    ObservatoryErrorCode::EnglishRequired,
                    "Observatory content must be in English.",
                ));
            }
        }

        cursor = line_after;
        line_number = line_number.saturating_add(1);
    }

    validate_required_sections_order(
        frontmatter.constellation_type,
        &h2_headings,
        &mut structural_errors,
    );

    let mut section_bases = BTreeMap::new();
    for &req in required_sections_for_type(frontmatter.constellation_type) {
        if let Ok(span) = locate_section_intro_span(markdown, req) {
            let base = compute_section_base(&frontmatter.id, req, &span.current_trimmed_prose);
            section_bases.insert(req.to_owned(), base);
        }
    }

    Ok(ConstellationHumanEditScan {
        frontmatter,
        structural_errors,
        section_errors,
        human_notes_error,
        stars,
        section_bases,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        BootstrapFeatureInput, ConstellationId, ConstellationType, EnsureConstellationInput,
        LineType, ObservatoryErrorCode, ReplaceSectionProseInput, StarAuthor, StarId, StarKind,
        StarLine, StarMetadataRecord, StarPublishMutation, StarRevisionBase,
        bootstrap_brownfield_component, bootstrap_feature_constellation, compute_section_base,
        compute_star_base, default_observatory_config, delete_star_to_tombstone,
        ensure_constellation, init_manifest, is_observatory_member, is_valid_constellation_id,
        is_valid_star_id, issue_constellation_id, issue_star_id, load_observatory_snapshot,
        parse_and_validate_constellation, parse_star_metadata_file, publish_star_mutations,
        recover_observatory_with_preservation_root, render_star_metadata_file,
        replace_section_prose, validate_star_id_reference, write_file_atomically,
    };
    use crate::coordinates::CoordinateSpec;
    use std::collections::HashSet;
    use std::fs;

    #[test]
    fn ulid_ids_follow_canonical_crockford_grammar_and_are_unique() {
        let mut seen = HashSet::new();
        for _ in 0..64 {
            let con = issue_constellation_id();
            assert!(is_valid_constellation_id(&con.0), "invalid {con:?}");
            assert!(seen.insert(con.0));

            let star = issue_star_id();
            assert!(is_valid_star_id(&star.0), "invalid {star:?}");
            assert!(seen.insert(star.0));
        }

        let active = issue_star_id();
        assert!(validate_star_id_reference(&active, std::slice::from_ref(&active), &[]).is_ok());

        let retired_wins = validate_star_id_reference(
            &active,
            std::slice::from_ref(&active),
            std::slice::from_ref(&active),
        )
        .unwrap_err();
        assert_eq!(retired_wins.code, ObservatoryErrorCode::RetiredStar);

        let malformed = StarId("star_not_a_ulid".to_owned());
        let bad = validate_star_id_reference(&malformed, &[], &[]).unwrap_err();
        assert_eq!(bad.code, ObservatoryErrorCode::InvalidStar);
    }

    #[test]
    fn init_manifest_reuses_bytes_and_rejects_incompatible_version() {
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(&obs).unwrap();
        let custom_manifest = b"# custom comment\nformat_version = 1\n";
        fs::write(obs.join("sky.toml"), custom_manifest).unwrap();

        let manifest = init_manifest(dir.path()).unwrap();
        assert_eq!(manifest.format_version, 1);
        assert_eq!(fs::read(obs.join("sky.toml")).unwrap(), custom_manifest);

        let bad_dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(bad_dir.path().join("observatory")).unwrap();
        fs::write(
            bad_dir.path().join("observatory/sky.toml"),
            b"format_version = 2\n",
        )
        .unwrap();
        let err = init_manifest(bad_dir.path()).unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::UnsupportedObservatoryFormat);
        assert_eq!(
            fs::read(bad_dir.path().join("observatory/sky.toml")).unwrap(),
            b"format_version = 2\n"
        );
    }

    #[test]
    fn ensure_constellation_rejects_traversal_reserved_dir_and_non_english_title() {
        let dir = tempfile::tempdir().unwrap();
        for bad_path in [
            "../outside.md",
            ".sky/stars/foo.md",
            "components/no_extension.txt",
            "/leading/slash.md",
        ] {
            let err = ensure_constellation(
                dir.path(),
                &EnsureConstellationInput {
                    relative_path: bad_path.to_owned(),
                    constellation_type: ConstellationType::Component,
                    title: "Valid English".to_owned(),
                    region: None,
                },
            )
            .unwrap_err();
            assert_eq!(
                err.code,
                ObservatoryErrorCode::InvalidConstellation,
                "{bad_path}"
            );
        }

        let non_english = ensure_constellation(
            dir.path(),
            &EnsureConstellationInput {
                relative_path: "components/billing.md".to_owned(),
                constellation_type: ConstellationType::Component,
                title: "Cobrança de frete".to_owned(),
                region: Some("src/billing".to_owned()),
            },
        )
        .unwrap_err();
        assert_eq!(non_english.code, ObservatoryErrorCode::EnglishRequired);
    }

    #[test]
    fn bootstrap_handles_root_component_and_percent_encoded_feature_ids() {
        let dir = tempfile::tempdir().unwrap();
        let root_comp = bootstrap_brownfield_component(dir.path(), None, "Project root").unwrap();
        assert_eq!(root_comp.relative_path, "components/index.md");
        assert!(root_comp.created);

        let feature = bootstrap_feature_constellation(
            dir.path(),
            &BootstrapFeatureInput {
                feature_id: "ship/42 alpha".to_owned(),
                source_title: "Shipping charges".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(feature.relative_path, "features/ship%2F42%20alpha.md");
        assert_eq!(feature.title, "Shipping charges");
        assert!(feature.created);
    }

    #[test]
    fn observatory_io_error_preserves_disk_bytes_on_real_write_and_read_failures() {
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(&obs).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        // 1. Provoke a real write failure against a read-only note on disk and verify
        // both the error code/message and byte-for-byte preservation with zero temp debris.
        let note_dir = obs.join("billing");
        fs::create_dir_all(&note_dir).unwrap();
        let note_path = note_dir.join("order.md");
        let original_bytes = b"original immutable constellation bytes\n";
        fs::write(&note_path, original_bytes).unwrap();
        let original_perms = fs::metadata(&note_path).unwrap().permissions();
        let mut perms = original_perms.clone();
        perms.set_readonly(true);
        fs::set_permissions(&note_path, perms).unwrap();

        let write_err = write_file_atomically(&note_path, b"partial replacement").unwrap_err();
        assert_eq!(write_err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(
            write_err.message,
            "The Observatory could not be read or written."
        );
        assert_eq!(fs::read(&note_path).unwrap(), original_bytes);
        let leftovers: Vec<_> = fs::read_dir(&note_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".sky-tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "temp files must be cleaned up");

        fs::set_permissions(&note_path, original_perms).unwrap();

        // 2. Provoke a real write failure inside `ensure_constellation` when creating
        // parent directories hits an existing read-only file blocking `observatory/components`.
        let blocker_path = obs.join("components");
        let blocker_bytes = b"existing file blocking components directory\n";
        fs::write(&blocker_path, blocker_bytes).unwrap();
        let original_blocker_perms = fs::metadata(&blocker_path).unwrap().permissions();
        let mut blocker_perms = original_blocker_perms.clone();
        blocker_perms.set_readonly(true);
        fs::set_permissions(&blocker_path, blocker_perms).unwrap();

        let ensure_err = ensure_constellation(
            dir.path(),
            &EnsureConstellationInput {
                relative_path: "components/billing.md".to_owned(),
                constellation_type: ConstellationType::Component,
                title: "Billing".to_owned(),
                region: Some("src/billing".to_owned()),
            },
        )
        .unwrap_err();
        assert_eq!(ensure_err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(
            ensure_err.message,
            "The Observatory could not be read or written."
        );
        assert_eq!(fs::read(&blocker_path).unwrap(), blocker_bytes);

        fs::set_permissions(&blocker_path, original_blocker_perms).unwrap();

        // 3. On Windows, verify an exclusive file lock (`share_mode(0)`) on `sky.toml`
        // causes `init_manifest` to return `observatory_io_error` rather than
        // `unsupported_observatory_format`, keeping its bytes untouched.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let manifest_path = obs.join("sky.toml");
            let lock_handle = fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&manifest_path)
                .unwrap();
            let lock_err = init_manifest(dir.path()).unwrap_err();
            assert_eq!(lock_err.code, ObservatoryErrorCode::ObservatoryIoError);
            assert_eq!(
                lock_err.message,
                "The Observatory could not be read or written."
            );
            drop(lock_handle);
            assert_eq!(fs::read(&manifest_path).unwrap(), b"format_version = 1\n");
        }
    }

    #[test]
    fn parse_constellation_handles_variable_backtick_spans_lines_and_human_notes_isolation() {
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let decisions_md = "\
---
type: decision
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0D
title: Billing decisions
region: src/billing
---
## Context

Background.

## Decision

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0E · decision
> Amounts use integer cents.

## Consequences

Rounded only on display.
";
        fs::write(obs.join("billing/decisions.md"), decisions_md).unwrap();

        let order_md = "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Order billing
region: src/billing
---
## Purpose

Order billing sums items and shipping. See [[decisions]] and ignore `[[MissingInCodeSpan]]`.

```markdown
implements:: [[MissingInFence]]
```

## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior
> Uses a carrier, e.g. Atlas, to price parcels.
> coordinates: `src/billing/order.rs` · fp: ``let s = `a · b`;``
> affects:: [[billing/decisions]]
> affects:: [[decisions]]

## Human notes

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R99 · summary
> Cited callout and [[MissingInHumanNotes]] stay plain human notes.
";

        let known = vec![
            "billing/order.md".to_owned(),
            "billing/decisions.md".to_owned(),
        ];
        let cfg = default_observatory_config();
        let parsed = parse_and_validate_constellation(
            dir.path(),
            "billing/order.md",
            order_md,
            &known,
            &cfg,
        )
        .unwrap();

        assert_eq!(parsed.stars.len(), 1);
        assert_eq!(parsed.stars[0].kind, StarKind::Behavior);
        assert_eq!(
            parsed.stars[0].primary_coordinate,
            Some(CoordinateSpec::Concrete {
                path: "src/billing/order.rs".to_owned(),
                symbol: None,
                fp: "let s = `a · b`;".to_owned(),
            })
        );
        // Duplicate affects:: edges to the same target deduplicate to 1.
        assert_eq!(parsed.stars[0].lines.len(), 1);
        assert_eq!(parsed.stars[0].lines[0].line_type, LineType::Affects);
        assert_eq!(
            parsed.stars[0].lines[0].target_constellation,
            Some(ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0D".to_owned()))
        );
        // Bare wikilink in Purpose becomes LineType::Link; code span, fence, and Human notes ignored.
        assert_eq!(parsed.lines.len(), 1);
        assert_eq!(parsed.lines[0].line_type, LineType::Link);
        assert!(parsed.human_notes.is_some());

        // Human notes placed before a required section must fail with InvalidConstellation.
        let misplaced_human_notes = "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Order billing
---
## Purpose

Summary.

## Human notes

Not at the end.

## Stars
";
        let misplaced_errs = parse_and_validate_constellation(
            dir.path(),
            "billing/order.md",
            misplaced_human_notes,
            &known,
            &cfg,
        )
        .unwrap_err();
        assert!(
            misplaced_errs
                .iter()
                .any(|e| e.code == ObservatoryErrorCode::InvalidConstellation)
        );
    }

    #[test]
    fn load_observatory_snapshot_returns_empty_for_uninitialized_and_detects_retired_star_collision()
     {
        let empty_dir = tempfile::tempdir().unwrap();
        let snap = load_observatory_snapshot(empty_dir.path()).unwrap();
        assert!(snap.manifest.is_none());
        assert!(snap.constellations.is_empty());
        assert!(snap.metadata.is_empty());
        assert!(!empty_dir.path().join("observatory").exists());

        assert!(is_observatory_member(
            empty_dir.path(),
            &empty_dir.path().join("observatory/billing/order.md")
        ));
        assert!(!is_observatory_member(
            empty_dir.path(),
            &empty_dir.path().join("observatory/.sky/stars/foo.md")
        ));
        assert!(!is_observatory_member(
            empty_dir.path(),
            &empty_dir.path().join("observatory/sky.toml")
        ));

        // Tombstone read before live Stars detects historical retired ID collision (OF-R11).
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();
        fs::write(
            obs.join(".sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0E.md"),
            b"tombstone star_01JDXK3M9Q7Z4V8B2N6C5T1R0E con_01JDXK3M9Q7Z4V8B2N6C5T1R0D\n",
        )
        .unwrap();
        fs::write(
            obs.join("billing/decisions.md"),
            "\
---
type: decision
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0D
title: Billing decisions
---
## Context

Context.

## Decision

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0E · decision
> Collides with a tombstone on disk.

## Consequences

Consequences.
",
        )
        .unwrap();

        let err = load_observatory_snapshot(dir.path()).unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::RetiredStar);
    }

    #[test]
    fn replace_section_prose_updates_intro_preserving_lines_stars_and_handles_io_error() {
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let initial_note = "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Order billing
region: src/billing
---
## Purpose

Calculates order totals.

contracts:: [[billing/decisions]]

## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior
> Shipping is added to the order subtotal.
> coordinates: pending

## Human notes

Keep carrier surcharges reviewed.
";
        let note_path = obs.join("billing/order.md");
        fs::write(&note_path, initial_note).unwrap();

        let base = compute_section_base(&con_id, "Purpose", "Calculates order totals.");

        // Structural injection in new_text must fail with InvalidSectionText without writing.
        let struct_err = replace_section_prose(
            dir.path(),
            "billing/order.md",
            &ReplaceSectionProseInput {
                constellation_id: con_id.clone(),
                heading: "Purpose".to_owned(),
                section_base: base.clone(),
                new_text: "Calculates totals.\n\n> [!star] injected".to_owned(),
            },
        )
        .unwrap_err();
        assert_eq!(struct_err.code, ObservatoryErrorCode::InvalidSectionText);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), initial_note);

        // Valid replacement updates only intro prose, keeping Lines, Stars, and Human notes intact.
        let new_base = replace_section_prose(
            dir.path(),
            "billing/order.md",
            &ReplaceSectionProseInput {
                constellation_id: con_id.clone(),
                heading: "Purpose".to_owned(),
                section_base: base,
                new_text: "Calculates order totals including shipping.".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(
            new_base,
            compute_section_base(
                &con_id,
                "Purpose",
                "Calculates order totals including shipping."
            )
        );
        let updated = fs::read_to_string(&note_path).unwrap();
        assert!(updated.contains("Calculates order totals including shipping."));
        assert!(updated.contains("contracts:: [[billing/decisions]]"));
        assert!(updated.contains("Shipping is added to the order subtotal."));
        assert!(updated.contains("Keep carrier surcharges reviewed."));

        // 4-Q15: read-only target file causes ObservatoryIoError and leaves bytes unchanged.
        let bytes_before_io = fs::read(&note_path).unwrap();
        let original_perms = fs::metadata(&note_path).unwrap().permissions();
        let mut ro_perms = original_perms.clone();
        ro_perms.set_readonly(true);
        fs::set_permissions(&note_path, ro_perms).unwrap();

        let io_err = replace_section_prose(
            dir.path(),
            "billing/order.md",
            &ReplaceSectionProseInput {
                constellation_id: con_id,
                heading: "Purpose".to_owned(),
                section_base: new_base,
                new_text: "Updated prose that cannot be written.".to_owned(),
            },
        )
        .unwrap_err();
        assert_eq!(io_err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(
            io_err.message,
            "The Observatory could not be read or written."
        );
        assert_eq!(fs::read(&note_path).unwrap(), bytes_before_io);
        fs::set_permissions(&note_path, original_perms).unwrap();
    }

    #[test]
    fn publish_star_mutations_creates_merges_distinct_stars_and_preserves_origin_pulse() {
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let decisions_md = "\
---
type: decision
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0D
title: Billing decisions
---
## Context

Context.

## Decision

## Consequences

Consequences.
";
        fs::write(obs.join("billing/decisions.md"), decisions_md).unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_b = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let star_c = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned());
        let callout_b = "\
> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior
> Shipping is added to subtotal.
> coordinates: pending";
        let callout_c = "\
> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0C · test
> Checks subtotal plus shipping.
> coordinates: pending";
        let order_md = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nOrder billing.\n\n## Stars\n\n{}\n\n{}\n\n## Human notes\n\nKeep intact.\n",
            con_id.0, callout_b, callout_c
        );
        fs::write(obs.join("billing/order.md"), &order_md).unwrap();

        let base_b = compute_star_base(callout_b, &con_id, "Stars");
        let base_c = compute_star_base(callout_c, &con_id, "Stars");
        fs::write(
            obs.join(format!(".sky/stars/{}.md", star_b.0)),
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: star_b.clone(),
                constellation_id: con_id.clone(),
                base: base_b.clone(),
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_origin_b".to_owned()),
                last_pulse: Some("pulse_origin_b".to_owned()),
            }),
        )
        .unwrap();

        // Batch: update B (Agent), update C (Human), stale second update on B (conflict), create new D.
        let outcome = publish_star_mutations(
            dir.path(),
            "billing/order.md",
            &[
                StarPublishMutation {
                    star_id: Some(star_b.clone()),
                    expected_base: Some(base_b.clone()),
                    heading: "Stars".to_owned(),
                    kind: StarKind::Behavior,
                    text: "Shipping and handling are added to subtotal.".to_owned(),
                    primary_coordinate: Some(CoordinateSpec::Pending),
                    also: Vec::new(),
                    lines: vec![StarLine {
                        line_type: LineType::Affects,
                        target_raw: "billing/decisions".to_owned(),
                        target_constellation: None,
                    }],
                    author: StarAuthor::Agent,
                    pulse_id: Some("pulse_02".to_owned()),
                },
                StarPublishMutation {
                    star_id: Some(star_b.clone()),
                    expected_base: Some(base_b),
                    heading: "Stars".to_owned(),
                    kind: StarKind::Behavior,
                    text: "Conflicting stale update to B.".to_owned(),
                    primary_coordinate: Some(CoordinateSpec::Pending),
                    also: Vec::new(),
                    lines: Vec::new(),
                    author: StarAuthor::Agent,
                    pulse_id: Some("pulse_stale".to_owned()),
                },
                StarPublishMutation {
                    star_id: Some(star_c.clone()),
                    expected_base: Some(base_c),
                    heading: "Stars".to_owned(),
                    kind: StarKind::Test,
                    text: "Verifies subtotal plus handling.".to_owned(),
                    primary_coordinate: Some(CoordinateSpec::Pending),
                    also: Vec::new(),
                    lines: Vec::new(),
                    author: StarAuthor::Human,
                    pulse_id: Some("ignored_for_human".to_owned()),
                },
                StarPublishMutation {
                    star_id: None,
                    expected_base: None,
                    heading: "Stars".to_owned(),
                    kind: StarKind::Gotcha,
                    text: "Negative discounts are rejected.".to_owned(),
                    primary_coordinate: None,
                    also: Vec::new(),
                    lines: Vec::new(),
                    author: StarAuthor::Agent,
                    pulse_id: Some("pulse_02".to_owned()),
                },
            ],
        )
        .unwrap();

        assert_eq!(outcome.published_stars.len(), 3);
        assert_eq!(outcome.conflicts.len(), 1);
        assert_eq!(outcome.conflicts[0].0, star_b);
        assert_eq!(
            outcome.conflicts[0].1.code,
            ObservatoryErrorCode::StarConflict
        );

        // Verify origin_pulse preserved on B, last_pulse updated to pulse_02.
        let meta_b_raw =
            fs::read_to_string(obs.join(format!(".sky/stars/{}.md", star_b.0))).unwrap();
        let meta_b = parse_star_metadata_file(&star_b, &meta_b_raw).unwrap();
        assert_eq!(
            meta_b,
            StarMetadataRecord::Live {
                star_id: star_b,
                constellation_id: con_id.clone(),
                base: outcome.published_stars[0].1.clone(),
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_origin_b".to_owned()),
                last_pulse: Some("pulse_02".to_owned()),
            }
        );

        // Verify Human edit writes `human` and `-` for last_pulse.
        let meta_c_raw =
            fs::read_to_string(obs.join(format!(".sky/stars/{}.md", star_c.0))).unwrap();
        let meta_c = parse_star_metadata_file(&star_c, &meta_c_raw).unwrap();
        assert_eq!(
            meta_c,
            StarMetadataRecord::Live {
                star_id: star_c,
                constellation_id: con_id,
                base: outcome.published_stars[1].1.clone(),
                author: StarAuthor::Human,
                origin_pulse: None,
                last_pulse: None,
            }
        );

        // Verify snapshot loads cleanly with all 3 Stars and Human notes preserved.
        let snap = load_observatory_snapshot(dir.path()).unwrap();
        let order_con = snap
            .constellations
            .iter()
            .find(|c| c.relative_path == "billing/order.md")
            .unwrap();
        assert_eq!(order_con.stars.len(), 3);
        assert!(
            order_con
                .human_notes
                .as_deref()
                .unwrap()
                .contains("Keep intact.")
        );
    }

    #[test]
    fn metadata_rejects_key_value_and_rollback_preserves_bytes_on_star_meta_io_error() {
        let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let other_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned());

        // Section 2.3: key=value metadata format must be rejected.
        let kv_err = parse_star_metadata_file(
            &star_id,
            "id=star_01JDXK3M9Q7Z4V8B2N6C5T1R0B constellation=con_01JDXK3M9Q7Z4V8B2N6C5T1R0A status=live author=agent\n",
        )
        .unwrap_err();
        assert_eq!(kv_err.code, ObservatoryErrorCode::InvalidStar);

        // Filename / content ID mismatch must be rejected.
        let mismatch_err = parse_star_metadata_file(
            &other_id,
            "tombstone star_01JDXK3M9Q7Z4V8B2N6C5T1R0B con_01JDXK3M9Q7Z4V8B2N6C5T1R0A\n",
        )
        .unwrap_err();
        assert_eq!(mismatch_err.code, ObservatoryErrorCode::InvalidStar);

        // 4-Q15: read-only `.sky/stars/<star_id>.md` triggers rollback of `order.md` during both
        // `publish_star_mutations` and `delete_star_to_tombstone`.
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let callout = "\
> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior
> Original published star text.
> coordinates: pending";
        let note_path = obs.join("billing/order.md");
        let note_bytes = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\n---\n## Purpose\n\nSummary.\n\n## Stars\n\n{}\n",
            con_id.0, callout
        );
        fs::write(&note_path, &note_bytes).unwrap();

        let base = compute_star_base(callout, &con_id, "Stars");
        let meta_path = obs.join(format!(".sky/stars/{}.md", star_id.0));
        let meta_bytes = render_star_metadata_file(&StarMetadataRecord::Live {
            star_id: star_id.clone(),
            constellation_id: con_id,
            base: base.clone(),
            author: StarAuthor::Agent,
            origin_pulse: Some("pulse_01".to_owned()),
            last_pulse: Some("pulse_01".to_owned()),
        });
        fs::write(&meta_path, &meta_bytes).unwrap();

        let orig_perms = fs::metadata(&meta_path).unwrap().permissions();
        let mut ro_perms = orig_perms.clone();
        ro_perms.set_readonly(true);
        fs::set_permissions(&meta_path, ro_perms).unwrap();

        let pub_err = publish_star_mutations(
            dir.path(),
            "billing/order.md",
            &[StarPublishMutation {
                star_id: Some(star_id.clone()),
                expected_base: Some(base.clone()),
                heading: "Stars".to_owned(),
                kind: StarKind::Behavior,
                text: "Updated star text that must roll back.".to_owned(),
                primary_coordinate: Some(CoordinateSpec::Pending),
                also: Vec::new(),
                lines: Vec::new(),
                author: StarAuthor::Agent,
                pulse_id: Some("pulse_02".to_owned()),
            }],
        )
        .unwrap_err();
        assert_eq!(pub_err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(
            pub_err.message,
            "The Observatory could not be read or written."
        );
        assert_eq!(fs::read_to_string(&note_path).unwrap(), note_bytes);
        assert_eq!(fs::read_to_string(&meta_path).unwrap(), meta_bytes);

        let del_err =
            delete_star_to_tombstone(dir.path(), "billing/order.md", &star_id, &base).unwrap_err();
        assert_eq!(del_err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), note_bytes);
        assert_eq!(fs::read_to_string(&meta_path).unwrap(), meta_bytes);

        fs::set_permissions(&meta_path, orig_perms).unwrap();

        // Also verify `StarRevisionBase` length invariant.
        assert_eq!(StarRevisionBase(base.0).0.len(), 64);
    }

    #[test]
    fn unsupported_observatory_format_uses_bs_r12_message_and_preserves_bytes() {
        let expected_msg = "This Observatory format is not supported.";

        // 1. Incompatible format_version on both init_manifest and load_observatory_snapshot.
        let bad_ver = tempfile::tempdir().expect("tempdir");
        let obs = bad_ver.path().join("observatory");
        fs::create_dir_all(&obs).expect("create obs");
        let raw_manifest = b"format_version = 99\r\n";
        fs::write(obs.join("sky.toml"), raw_manifest).expect("write manifest");

        let init_err = init_manifest(bad_ver.path()).expect_err("incompatible version");
        assert_eq!(
            init_err.code,
            ObservatoryErrorCode::UnsupportedObservatoryFormat
        );
        assert_eq!(init_err.message, expected_msg);
        assert_eq!(fs::read(obs.join("sky.toml")).expect("read"), raw_manifest);

        let load_err = load_observatory_snapshot(bad_ver.path()).expect_err("load must fail");
        assert_eq!(
            load_err.code,
            ObservatoryErrorCode::UnsupportedObservatoryFormat
        );
        assert_eq!(load_err.message, expected_msg);
        assert_eq!(fs::read(obs.join("sky.toml")).expect("read"), raw_manifest);

        // 2. Unreadable TOML manifest.
        let corrupt = tempfile::tempdir().expect("tempdir");
        let corrupt_obs = corrupt.path().join("observatory");
        fs::create_dir_all(&corrupt_obs).expect("create obs");
        let corrupt_bytes = b"not_a_valid_key = abc\n";
        fs::write(corrupt_obs.join("sky.toml"), corrupt_bytes).expect("write");
        let corrupt_err = load_observatory_snapshot(corrupt.path()).expect_err("corrupt manifest");
        assert_eq!(
            corrupt_err.code,
            ObservatoryErrorCode::UnsupportedObservatoryFormat
        );
        assert_eq!(corrupt_err.message, expected_msg);
        assert_eq!(
            fs::read(corrupt_obs.join("sky.toml")).expect("read"),
            corrupt_bytes
        );

        // 3. Populated observatory/ without sky.toml.
        let stray = tempfile::tempdir().expect("tempdir");
        let stray_obs = stray.path().join("observatory");
        fs::create_dir_all(&stray_obs).expect("create obs");
        let stray_bytes = b"# Existing user note\r\n";
        fs::write(stray_obs.join("orders.md"), stray_bytes).expect("write");
        for err in [
            init_manifest(stray.path()).expect_err("init must reject"),
            load_observatory_snapshot(stray.path()).expect_err("load must reject"),
        ] {
            assert_eq!(err.code, ObservatoryErrorCode::UnsupportedObservatoryFormat);
            assert_eq!(err.message, expected_msg);
        }
        assert_eq!(
            fs::read(stray_obs.join("orders.md")).expect("read"),
            stray_bytes
        );
        assert!(!stray_obs.join("sky.toml").exists());
    }

    #[test]
    fn ulid_encoding_uses_canonical_timestamp_and_os_entropy_bits() {
        let zero = super::encode_canonical_ulid(0, [0_u8; 10]);
        assert_eq!(zero, "00000000000000000000000000");
        assert!(super::is_canonical_ulid(&zero));

        let max_ts_max_rand = super::encode_canonical_ulid((1_u64 << 48) - 1, [0xFF_u8; 10]);
        assert_eq!(max_ts_max_rand, "7ZZZZZZZZZZZZZZZZZZZZZZZZZ");
        assert!(super::is_canonical_ulid(&max_ts_max_rand));

        // 48-bit overflow masks cleanly so first char always remains within 0..=7.
        let masked = super::encode_canonical_ulid(u64::MAX, [0x12_u8; 10]);
        assert!(masked.starts_with("7ZZZZZZZZZ"));
        assert!(super::is_canonical_ulid(&masked));

        // Distinct OS entropy across rapid consecutive calls.
        let mut random_suffixes = HashSet::new();
        for _ in 0..64 {
            let star = issue_star_id();
            assert!(is_valid_star_id(&star.0));
            let ulid = star.0.strip_prefix("star_").expect("star prefix");
            random_suffixes.insert(ulid[10..].to_owned());

            let con = issue_constellation_id();
            assert!(is_valid_constellation_id(&con.0));
        }
        assert_eq!(random_suffixes.len(), 64);
    }

    #[test]
    fn bootstrap_feature_falls_back_on_secret_reopens_intact_and_direct_ensure_still_rejects() {
        let dir = tempfile::tempdir().expect("tempdir");
        let secret_one = format!("{}_{}_{}", "sk", "live", "a".repeat(24));
        let secret_two = format!("{}_{}_{}", "sk", "live", "b".repeat(24));

        // 1. First creation with credential in source_title falls back to `Feature <encoded_id>`.
        let created = bootstrap_feature_constellation(
            dir.path(),
            &BootstrapFeatureInput {
                feature_id: "ship/42 beta".to_owned(),
                source_title: format!("Billing key {secret_one}"),
            },
        )
        .expect("bootstrap must fall back safely on secret in source title");
        assert!(created.created);
        assert_eq!(created.relative_path, "features/ship%2F42%20beta.md");
        assert_eq!(created.title, "Feature ship%2F42%20beta");

        let note_path = dir.path().join("observatory").join(&created.relative_path);
        let initial_bytes = fs::read(&note_path).expect("read created note");
        let initial_text = String::from_utf8_lossy(&initial_bytes);
        assert!(initial_text.contains("title: Feature ship%2F42%20beta"));
        assert!(!initial_text.contains(&secret_one));

        // 2. Reopening with another credential preserves ID, title, and exact bytes on disk.
        let reopened = bootstrap_feature_constellation(
            dir.path(),
            &BootstrapFeatureInput {
                feature_id: "ship/42 beta".to_owned(),
                source_title: format!("Rotated token {secret_two}"),
            },
        )
        .expect("reopen must preserve existing note even with secret in source title");
        assert!(!reopened.created);
        assert_eq!(reopened.id, created.id);
        assert_eq!(reopened.title, "Feature ship%2F42%20beta");
        assert_eq!(fs::read(&note_path).expect("read reopened"), initial_bytes);

        // 3. Direct ensure_constellation still rejects credentials (both on new and existing paths).
        for path in ["components/direct-new.md", "features/ship%2F42%20beta.md"] {
            let err = ensure_constellation(
                dir.path(),
                &EnsureConstellationInput {
                    relative_path: path.to_owned(),
                    constellation_type: ConstellationType::Feature,
                    title: format!("Direct title {secret_one}"),
                    region: None,
                },
            )
            .expect_err("direct ensure_constellation must reject credentials");
            assert_eq!(err.code, ObservatoryErrorCode::StarSecret);
            assert!(!err.message.contains(&secret_one));
        }
        assert_eq!(fs::read(&note_path).expect("still intact"), initial_bytes);

        // 4. Fail-closed when sanitizer returns an error (oversized input > MAX_SANITIZATION_BYTES).
        let oversized = "x".repeat(ikore_text_policy::secret_redactor::MAX_SANITIZATION_BYTES + 1);
        let fail_closed = bootstrap_feature_constellation(
            dir.path(),
            &BootstrapFeatureInput {
                feature_id: "oversized-feature".to_owned(),
                source_title: oversized,
            },
        )
        .expect_err("sanitizer failure must fail closed");
        assert_eq!(fail_closed.code, ObservatoryErrorCode::SanitizationFailed);
        assert!(
            !dir.path()
                .join("observatory/features/oversized-feature.md")
                .exists()
        );
    }

    #[test]
    fn observatory_edits_preserve_crlf_utf8_and_untouched_human_notes_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).expect("create billing");
        fs::create_dir_all(obs.join(".sky/stars")).expect("create stars");
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").expect("write manifest");

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let star_b = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned());
        let human_notes_tail = "## Human notes\r\n\r\nOrder note — preserve CRLF & UTF-8 (€ · →).\r\nKeep second line exact.\r\n";
        let star_a_callout_crlf = "\
> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior\r\n\
> Shipping is added to the subtotal.\r\n\
> coordinates: pending";
        let star_b_callout_crlf = "\
> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0C · behavior\r\n\
> Discounts apply before shipping — tier €50 → zero fee.\r\n\
> coordinates: pending";
        let initial_note = format!(
            "---\r\ntype: component\r\nid: {}\r\ntitle: Order billing\r\nregion: src/billing\r\n---\r\n## Purpose\r\n\r\nCalculates totals.\r\n\r\n```text\r\nkeep-fence\r\n```\r\n\r\n## Stars\r\n\r\n{}\r\n\r\n{}\r\n\r\n{}",
            con_id.0, star_a_callout_crlf, star_b_callout_crlf, human_notes_tail
        );
        let note_path = obs.join("billing/order.md");
        fs::write(&note_path, initial_note.as_bytes()).expect("write crlf note");

        let base_a = compute_star_base(star_a_callout_crlf, &con_id, "Stars");
        let base_b = compute_star_base(star_b_callout_crlf, &con_id, "Stars");
        assert_eq!(
            base_a,
            compute_star_base(&star_a_callout_crlf.replace("\r\n", "\n"), &con_id, "Stars")
        );
        for (id, base) in [(&star_a, &base_a), (&star_b, &base_b)] {
            fs::write(
                obs.join(format!(".sky/stars/{}.md", id.0)),
                render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: id.clone(),
                    constellation_id: con_id.clone(),
                    base: base.clone(),
                    author: StarAuthor::Agent,
                    origin_pulse: Some("pulse_01".to_owned()),
                    last_pulse: Some("pulse_01".to_owned()),
                }),
            )
            .expect("seed meta");
        }

        // 1. replace_section_prose edits ONLY Purpose intro; CRLF, fence, Stars, and Human notes remain byte-identical.
        let purpose_base = compute_section_base(&con_id, "Purpose", "Calculates totals.");
        let next_purpose_base = replace_section_prose(
            dir.path(),
            "billing/order.md",
            &ReplaceSectionProseInput {
                constellation_id: con_id.clone(),
                heading: "Purpose".to_owned(),
                section_base: purpose_base,
                new_text: "Calculates totals with regional shipping.".to_owned(),
            },
        )
        .expect("replace Purpose");
        assert_eq!(
            next_purpose_base,
            compute_section_base(
                &con_id,
                "Purpose",
                "Calculates totals with regional shipping."
            )
        );
        let after_purpose = fs::read_to_string(&note_path).expect("read after purpose");
        assert!(after_purpose.starts_with("---\r\ntype: component\r\n"));
        assert!(after_purpose.contains("```text\r\nkeep-fence\r\n```\r\n\r\n## Stars\r\n"));
        assert!(after_purpose.contains(star_a_callout_crlf));
        assert!(after_purpose.contains(star_b_callout_crlf));
        assert!(after_purpose.ends_with(human_notes_tail));

        // 2. publish_star_mutations updates Star A and creates Star C without altering Star B or Human notes bytes.
        let pub_outcome = publish_star_mutations(
            dir.path(),
            "billing/order.md",
            &[
                StarPublishMutation {
                    star_id: Some(star_a.clone()),
                    expected_base: Some(base_a),
                    heading: "Stars".to_owned(),
                    kind: StarKind::Behavior,
                    text: "Shipping and handling are added to the subtotal.".to_owned(),
                    primary_coordinate: Some(CoordinateSpec::Pending),
                    also: Vec::new(),
                    lines: Vec::new(),
                    author: StarAuthor::Agent,
                    pulse_id: Some("pulse_02".to_owned()),
                },
                StarPublishMutation {
                    star_id: None,
                    expected_base: None,
                    heading: "Stars".to_owned(),
                    kind: StarKind::Invariant,
                    text: "Order totals never drop below zero.".to_owned(),
                    primary_coordinate: Some(CoordinateSpec::Pending),
                    also: Vec::new(),
                    lines: Vec::new(),
                    author: StarAuthor::Agent,
                    pulse_id: Some("pulse_02".to_owned()),
                },
            ],
        )
        .expect("publish mutations");
        assert_eq!(pub_outcome.published_stars.len(), 2);
        let updated_base_a = pub_outcome.published_stars[0].1.clone();
        let after_publish = fs::read_to_string(&note_path).expect("read after publish");
        assert!(after_publish.starts_with("---\r\ntype: component\r\n"));
        assert!(after_publish.contains(star_b_callout_crlf));
        assert!(after_publish.ends_with(human_notes_tail));

        // 3. delete_star_to_tombstone deletes Star A while keeping Star B, CRLF, and Human notes byte-identical.
        delete_star_to_tombstone(dir.path(), "billing/order.md", &star_a, &updated_base_a)
            .expect("delete star A");
        let after_delete = fs::read_to_string(&note_path).expect("read after delete");
        assert!(!after_delete.contains(&star_a.0));
        assert!(after_delete.starts_with("---\r\ntype: component\r\n"));
        assert!(after_delete.contains(star_b_callout_crlf));
        assert!(after_delete.ends_with(human_notes_tail));
    }

    fn list_recovery_journals(observatory_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let recovery_dir = observatory_dir.join(".sky").join("recovery");
        if !recovery_dir.exists() {
            return Vec::new();
        }
        fs::read_dir(&recovery_dir)
            .unwrap()
            .filter_map(|e| {
                let path = e.ok()?.path();
                if path.extension().and_then(|s| s.to_str()) == Some("json") {
                    Some(path)
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn recoverable_publication_handles_all_write_failure_points_and_rollback_failure_across_restart()
     {
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let star_b = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned());
        let callout_a = format!(
            "> [!star] {} · behavior\n> Original shipping rule.\n> coordinates: pending",
            star_a.0
        );
        let original_note = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nCalculates totals.\n\n## Stars\n\n{callout_a}\n",
            con_id.0
        );
        let note_path = obs.join("billing/order.md");
        fs::write(&note_path, &original_note).unwrap();

        let meta_a_path = obs.join(format!(".sky/stars/{}.md", star_a.0));
        let orig_meta_a = render_star_metadata_file(&StarMetadataRecord::Live {
            star_id: star_a.clone(),
            constellation_id: con_id.clone(),
            base: compute_star_base(&callout_a, &con_id, "Stars"),
            author: StarAuthor::Agent,
            origin_pulse: Some("pulse_01".to_owned()),
            last_pulse: Some("pulse_01".to_owned()),
        });
        fs::write(&meta_a_path, &orig_meta_a).unwrap();
        let meta_b_path = obs.join(format!(".sky/stars/{}.md", star_b.0));

        let updated_note =
            original_note.replace("Original shipping rule.", "Updated shipping rule.");
        let updated_meta_a = render_star_metadata_file(&StarMetadataRecord::Live {
            star_id: star_a.clone(),
            constellation_id: con_id.clone(),
            base: compute_star_base(
                &callout_a.replace("Original shipping rule.", "Updated shipping rule."),
                &con_id,
                "Stars",
            ),
            author: StarAuthor::Agent,
            origin_pulse: Some("pulse_01".to_owned()),
            last_pulse: Some("pulse_02".to_owned()),
        });
        let new_meta_b = render_star_metadata_file(&StarMetadataRecord::Tombstone {
            star_id: star_b.clone(),
            constellation_id: con_id.clone(),
        });

        let writes = vec![
            super::RecoverableWrite {
                target: super::RecoveryTarget::ConstellationNote {
                    relative_path: "billing/order.md".to_owned(),
                },
                expected_bytes: None,
                target_bytes: updated_note.as_bytes().to_vec(),
            },
            super::RecoverableWrite {
                target: super::RecoveryTarget::StarMetadata {
                    star_id: star_a.clone(),
                },
                expected_bytes: None,
                target_bytes: updated_meta_a.as_bytes().to_vec(),
            },
            super::RecoverableWrite {
                target: super::RecoveryTarget::StarMetadata {
                    star_id: star_b.clone(),
                },
                expected_bytes: None,
                target_bytes: new_meta_b.as_bytes().to_vec(),
            },
        ];

        // 1. Failing at every write point (0, 1, 2) restores exact original bytes, removes new files,
        //    cleans up the journal, and maintains observatory/.sky/recovery/.gitignore == "*\n".
        for fail_idx in 0..writes.len() {
            let err = super::execute_recoverable_writes_with_hook(
                &obs,
                super::RecoveryOperationKind::ObservatoryPublish,
                None,
                &writes,
                &mut |event| {
                    if event == super::RecoveryHookEvent::BeforeWrite(fail_idx) {
                        return Err(super::observatory_io_error());
                    }
                    Ok(())
                },
            )
            .unwrap_err();
            assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
            assert_eq!(fs::read_to_string(&note_path).unwrap(), original_note);
            assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), orig_meta_a);
            assert!(!meta_b_path.exists());
            assert!(list_recovery_journals(&obs).is_empty());
            assert_eq!(
                fs::read(obs.join(".sky/recovery/.gitignore")).unwrap(),
                b"*\n"
            );
        }

        // 2. Failure DURING rollback keeps the RollingBack journal on disk, blocks incoherent loads
        //    while the file remains read-only, and recovers cleanly back to original bytes once writable.
        let orig_note_perms = fs::metadata(&note_path).unwrap().permissions();
        let err = super::execute_recoverable_writes_with_hook(
            &obs,
            super::RecoveryOperationKind::ObservatoryPublish,
            None,
            &writes,
            &mut |event| match event {
                super::RecoveryHookEvent::BeforeWrite(1) => {
                    // Lock note_path read-only right before write 1 fails so rollback of write 0 fails on disk.
                    let mut ro = fs::metadata(&note_path).unwrap().permissions();
                    ro.set_readonly(true);
                    fs::set_permissions(&note_path, ro).unwrap();
                    Err(super::observatory_io_error())
                }
                _ => Ok(()),
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(
            list_recovery_journals(&obs).len(),
            1,
            "failed rollback must leave RollingBack journal on disk"
        );
        // While note_path is still read-only, load_observatory_snapshot must refuse to expose incoherent state.
        let blocked_load = load_observatory_snapshot(dir.path()).unwrap_err();
        assert_eq!(blocked_load.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(list_recovery_journals(&obs).len(), 1);

        // Once writable again, a fresh load_observatory_snapshot finishes rollback and loads coherent state.
        fs::set_permissions(&note_path, orig_note_perms).unwrap();
        let recovered = load_observatory_snapshot(dir.path()).expect("recover after unlock");
        assert!(list_recovery_journals(&obs).is_empty());
        assert_eq!(fs::read_to_string(&note_path).unwrap(), original_note);
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), orig_meta_a);
        assert_eq!(recovered.constellations.len(), 1);
        assert_eq!(
            recovered.constellations[0].stars[0].text,
            "Original shipping rule."
        );
    }

    #[test]
    fn interrupted_delete_recovers_note_and_tombstone_in_fresh_instance_while_orphan_live_and_4q3_load()
     {
        // Part 1: Interrupted deletion between note write and tombstone write (with Committing journal).
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let star_b = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned());
        let callout_a = format!(
            "> [!star] {} · behavior\n> Shipping is added to subtotal.\n> coordinates: pending",
            star_a.0
        );
        let callout_b = format!(
            "> [!star] {} · behavior\n> Discounts apply before shipping.\n> coordinates: pending",
            star_b.0
        );
        let full_note = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nCalculates totals.\n\n## Stars\n\n{callout_a}\n\n{callout_b}\n",
            con_id.0
        );
        let note_path = obs.join("billing/order.md");
        fs::write(&note_path, &full_note).unwrap();

        let meta_a_path = obs.join(format!(".sky/stars/{}.md", star_a.0));
        let meta_b_path = obs.join(format!(".sky/stars/{}.md", star_b.0));
        fs::write(
            &meta_a_path,
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: star_a.clone(),
                constellation_id: con_id.clone(),
                base: compute_star_base(&callout_a, &con_id, "Stars"),
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_01".to_owned()),
                last_pulse: Some("pulse_01".to_owned()),
            }),
        )
        .unwrap();
        fs::write(
            &meta_b_path,
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: star_b.clone(),
                constellation_id: con_id.clone(),
                base: compute_star_base(&callout_b, &con_id, "Stars"),
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_01".to_owned()),
                last_pulse: Some("pulse_01".to_owned()),
            }),
        )
        .unwrap();

        let spans = super::scan_star_callout_spans(&full_note, &con_id).unwrap();
        let note_without_a = super::remove_callout_span(&full_note, &spans[0]);
        let tombstone_a = render_star_metadata_file(&StarMetadataRecord::Tombstone {
            star_id: star_a.clone(),
            constellation_id: con_id.clone(),
        });

        // Simulate crash right after writing note_without_a, BEFORE writing tombstone_a.
        let journal_path = super::write_interrupted_journal_for_test(
            &obs,
            super::RecoveryOperationKind::ObservatoryDelete,
            None,
            super::RecoveryPhase::Committing,
            &[
                super::RecoverableWrite {
                    target: super::RecoveryTarget::ConstellationNote {
                        relative_path: "billing/order.md".to_owned(),
                    },
                    expected_bytes: None,
                    target_bytes: note_without_a.as_bytes().to_vec(),
                },
                super::RecoverableWrite {
                    target: super::RecoveryTarget::StarMetadata {
                        star_id: star_a.clone(),
                    },
                    expected_bytes: None,
                    target_bytes: tombstone_a.as_bytes().to_vec(),
                },
            ],
            1,
        )
        .unwrap();
        assert!(journal_path.exists());
        assert!(
            fs::read_to_string(&meta_a_path)
                .unwrap()
                .starts_with("live ")
        );

        // If tombstone_a is read-only during crash recovery, load fails closed without exposing half-published state.
        let orig_meta_perms = fs::metadata(&meta_a_path).unwrap().permissions();
        let mut ro_meta = orig_meta_perms.clone();
        ro_meta.set_readonly(true);
        fs::set_permissions(&meta_a_path, ro_meta).unwrap();
        let locked_err = load_observatory_snapshot(dir.path()).unwrap_err();
        assert_eq!(locked_err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert!(journal_path.exists());
        fs::set_permissions(&meta_a_path, orig_meta_perms).unwrap();

        // Fresh instance recovers interrupted deletion coherently: Star A removed AND Tombstone written.
        let snapshot = load_observatory_snapshot(dir.path()).expect("recover interrupted delete");
        assert!(list_recovery_journals(&obs).is_empty());
        assert_eq!(snapshot.constellations[0].stars.len(), 1);
        assert_eq!(snapshot.constellations[0].stars[0].id, star_b);
        assert!(snapshot.metadata.iter().any(|rec| matches!(
            rec,
            StarMetadataRecord::Tombstone { star_id, .. } if star_id == &star_a
        )));
        assert!(
            fs::read_to_string(&meta_a_path)
                .unwrap()
                .starts_with("tombstone ")
        );

        // Part 2 (4-Q18): Non-journaled orphan live record (manual deletion in Obsidian without journal)
        // MUST NOT be rejected by load_observatory_snapshot.
        let spans_after =
            super::scan_star_callout_spans(&fs::read_to_string(&note_path).unwrap(), &con_id)
                .unwrap();
        let note_without_b =
            super::remove_callout_span(&fs::read_to_string(&note_path).unwrap(), &spans_after[0]);
        fs::write(&note_path, &note_without_b).unwrap();
        assert!(list_recovery_journals(&obs).is_empty());
        let orphan_snapshot = load_observatory_snapshot(dir.path())
            .expect("manual deletion without journal must load cleanly for HE-R09/BS-R15");
        assert!(orphan_snapshot.constellations[0].stars.is_empty());
        assert!(orphan_snapshot.metadata.iter().any(|rec| matches!(
            rec,
            StarMetadataRecord::Live { star_id, .. } if star_id == &star_b
        )));

        // Part 3 (4-Q3): Fixture with dummy non-matching 64-hex base continues to load cleanly.
        let dummy_base = StarRevisionBase("a".repeat(64));
        fs::write(&note_path, &full_note).unwrap();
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
        let q3_snapshot = load_observatory_snapshot(dir.path())
            .expect("4-Q3 dummy base fixture must keep loading cleanly");
        assert_eq!(q3_snapshot.constellations[0].stars.len(), 2);
    }

    #[test]
    fn recovery_preserves_third_revision_and_blocks_in_committing_rolling_back_and_live_precheck() {
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let star_b = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned());
        let callout_a = format!(
            "> [!star] {} · behavior\n> Original shipping rule.\n> coordinates: pending",
            star_a.0
        );
        let original_note = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nCalculates totals.\n\n## Stars\n\n{callout_a}\n",
            con_id.0
        );
        let note_path = obs.join("billing/order.md");
        fs::write(&note_path, &original_note).unwrap();

        let meta_a_path = obs.join(format!(".sky/stars/{}.md", star_a.0));
        let orig_meta_a = render_star_metadata_file(&StarMetadataRecord::Live {
            star_id: star_a.clone(),
            constellation_id: con_id.clone(),
            base: compute_star_base(&callout_a, &con_id, "Stars"),
            author: StarAuthor::Agent,
            origin_pulse: Some("pulse_01".to_owned()),
            last_pulse: Some("pulse_01".to_owned()),
        });
        fs::write(&meta_a_path, &orig_meta_a).unwrap();

        let target_note = original_note.replace("Original shipping rule.", "Target shipping rule.");
        let target_meta_a = render_star_metadata_file(&StarMetadataRecord::Tombstone {
            star_id: star_a.clone(),
            constellation_id: con_id.clone(),
        });
        let third_note =
            original_note.replace("Original shipping rule.", "Later human autosave rule.");

        let writes = vec![
            super::RecoverableWrite {
                target: super::RecoveryTarget::ConstellationNote {
                    relative_path: "billing/order.md".to_owned(),
                },
                expected_bytes: None,
                target_bytes: target_note.as_bytes().to_vec(),
            },
            super::RecoverableWrite {
                target: super::RecoveryTarget::StarMetadata {
                    star_id: star_a.clone(),
                },
                expected_bytes: None,
                target_bytes: target_meta_a.as_bytes().to_vec(),
            },
        ];

        // 1. Committing journal + third revision on note: blocks fail-closed without mutating note OR metadata.
        let j1 = super::write_interrupted_journal_for_test(
            &obs,
            super::RecoveryOperationKind::ObservatoryDelete,
            None,
            super::RecoveryPhase::Committing,
            &writes,
            1,
        )
        .unwrap();
        fs::write(&note_path, &third_note).unwrap();
        let err = load_observatory_snapshot(dir.path()).unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), third_note);
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), orig_meta_a);
        assert!(j1.exists());
        fs::remove_file(&j1).unwrap();

        // 2. RollingBack journal + third revision on note: blocks fail-closed without mutating note OR metadata.
        fs::write(&note_path, &original_note).unwrap();
        fs::write(&meta_a_path, &orig_meta_a).unwrap();
        let j2 = super::write_interrupted_journal_for_test(
            &obs,
            super::RecoveryOperationKind::ObservatoryDelete,
            None,
            super::RecoveryPhase::RollingBack,
            &writes,
            2,
        )
        .unwrap();
        fs::write(&note_path, &third_note).unwrap();
        let err = load_observatory_snapshot(dir.path()).unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), third_note);
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), target_meta_a);
        assert!(j2.exists());
        fs::remove_file(&j2).unwrap();

        // 3. Presence/absence mismatch as a third revision:
        //    (a) original == Some(orig), target == target, current == None (externally deleted).
        fs::write(&note_path, &original_note).unwrap();
        fs::write(&meta_a_path, &orig_meta_a).unwrap();
        let j3a = super::write_interrupted_journal_for_test(
            &obs,
            super::RecoveryOperationKind::ObservatoryDelete,
            None,
            super::RecoveryPhase::Preparing,
            &writes,
            1,
        )
        .unwrap();
        fs::remove_file(&note_path).unwrap();
        let err = load_observatory_snapshot(dir.path()).unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert!(!note_path.exists());
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), orig_meta_a);
        assert!(j3a.exists());
        fs::remove_file(&j3a).unwrap();

        //    (b) original == None, target == new_meta_b, current == Some(external_bytes).
        fs::write(&note_path, &original_note).unwrap();
        let meta_b_path = obs.join(format!(".sky/stars/{}.md", star_b.0));
        let new_meta_b = render_star_metadata_file(&StarMetadataRecord::Tombstone {
            star_id: star_b.clone(),
            constellation_id: con_id.clone(),
        });
        let external_meta_b = render_star_metadata_file(&StarMetadataRecord::Live {
            star_id: star_b.clone(),
            constellation_id: con_id.clone(),
            base: compute_star_base(&callout_a, &con_id, "Stars"),
            author: StarAuthor::Human,
            origin_pulse: None,
            last_pulse: None,
        });
        let writes_new_file = vec![
            super::RecoverableWrite {
                target: super::RecoveryTarget::ConstellationNote {
                    relative_path: "billing/order.md".to_owned(),
                },
                expected_bytes: None,
                target_bytes: target_note.as_bytes().to_vec(),
            },
            super::RecoverableWrite {
                target: super::RecoveryTarget::StarMetadata {
                    star_id: star_b.clone(),
                },
                expected_bytes: None,
                target_bytes: new_meta_b.as_bytes().to_vec(),
            },
        ];
        let j3b = super::write_interrupted_journal_for_test(
            &obs,
            super::RecoveryOperationKind::ObservatoryPublish,
            None,
            super::RecoveryPhase::Preparing,
            &writes_new_file,
            1,
        )
        .unwrap();
        fs::write(&meta_b_path, &external_meta_b).unwrap();
        let err = load_observatory_snapshot(dir.path()).unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(fs::read_to_string(&meta_b_path).unwrap(), external_meta_b);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), target_note);
        assert!(j3b.exists());
        fs::remove_file(&j3b).unwrap();
        fs::remove_file(&meta_b_path).unwrap();

        // 4. Pass 2 concurrent save arriving AFTER batch pre-check, immediately before write/restore.
        fs::write(&note_path, &original_note).unwrap();
        fs::write(&meta_a_path, &orig_meta_a).unwrap();
        let j4 = super::write_interrupted_journal_for_test(
            &obs,
            super::RecoveryOperationKind::ObservatoryDelete,
            None,
            super::RecoveryPhase::Committing,
            &writes,
            0,
        )
        .unwrap();
        let err = super::recover_pending_publications_with_hook(&obs, None, &mut |event| {
            if event == super::RecoveryHookEvent::BeforeWrite(0) {
                fs::write(&note_path, &third_note).unwrap();
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), third_note);
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), orig_meta_a);
        assert!(j4.exists());
        fs::remove_file(&j4).unwrap();

        // 5a. Concurrent external save arriving right before Write 0 fails with ObservatoryIoError,
        //     preserves third_note, removes the unused Preparing journal, and keeps future loads unblocked.
        fs::write(&note_path, &original_note).unwrap();
        fs::write(&meta_a_path, &orig_meta_a).unwrap();
        let err = super::execute_recoverable_writes_with_hook(
            &obs,
            super::RecoveryOperationKind::ObservatoryDelete,
            None,
            &writes,
            &mut |event| {
                if event == super::RecoveryHookEvent::BeforeWrite(0) {
                    fs::write(&note_path, &third_note).unwrap();
                }
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), third_note);
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), orig_meta_a);
        assert!(
            list_recovery_journals(&obs).is_empty(),
            "unused Preparing journal must be removed when zero target files were modified"
        );
        let unblocked = load_observatory_snapshot(dir.path())
            .expect("loads must remain unblocked when Write 0 aborted before modifying any file");
        assert_eq!(
            unblocked.constellations[0].stars[0].text,
            "Later human autosave rule."
        );

        // 5b. Concurrent external save arriving right before Write 1 (after Write 0 ran) when Write 1
        //     fails preserves third_note and retains the journal on disk.
        fs::write(&note_path, &original_note).unwrap();
        fs::write(&meta_a_path, &orig_meta_a).unwrap();
        let err = super::execute_recoverable_writes_with_hook(
            &obs,
            super::RecoveryOperationKind::ObservatoryDelete,
            None,
            &writes,
            &mut |event| {
                if event == super::RecoveryHookEvent::BeforeWrite(1) {
                    fs::write(&note_path, &third_note).unwrap();
                    return Err(super::observatory_io_error());
                }
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(
            fs::read_to_string(&note_path).unwrap(),
            third_note,
            "live rollback must never overwrite a concurrent third revision"
        );
        assert_eq!(
            list_recovery_journals(&obs).len(),
            1,
            "journal must remain on disk when a third revision was preserved during rollback"
        );
    }

    #[test]
    fn publication_rejects_a_note_changed_after_its_revision_was_validated() {
        let checkout = tempfile::tempdir().unwrap();
        init_manifest(checkout.path()).unwrap();
        let observatory = checkout.path().join("observatory");
        let path = observatory.join("review.md");
        let validated = b"The original revision.";
        let newer = b"The human saved a newer revision.";
        fs::write(&path, newer).unwrap();

        let err = super::execute_recoverable_writes(
            &observatory,
            super::RecoveryOperationKind::ObservatoryPublish,
            None,
            &[super::RecoverableWrite {
                target: super::RecoveryTarget::ConstellationNote {
                    relative_path: "review.md".to_owned(),
                },
                expected_bytes: Some(validated.to_vec()),
                target_bytes: b"The stale proposed revision.".to_vec(),
            }],
        )
        .unwrap_err();

        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(fs::read(&path).unwrap(), newer);
        assert!(list_recovery_journals(&observatory).is_empty());
    }

    #[test]
    fn recovery_transition_rollback_and_journal_removal_failures_never_publish_on_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let callout_a = format!(
            "> [!star] {} · behavior\n> Original shipping rule.\n> coordinates: pending",
            star_a.0
        );
        let original_note = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nCalculates totals.\n\n## Stars\n\n{callout_a}\n",
            con_id.0
        );
        let note_path = obs.join("billing/order.md");
        let meta_a_path = obs.join(format!(".sky/stars/{}.md", star_a.0));
        let orig_meta_a = render_star_metadata_file(&StarMetadataRecord::Live {
            star_id: star_a.clone(),
            constellation_id: con_id.clone(),
            base: compute_star_base(&callout_a, &con_id, "Stars"),
            author: StarAuthor::Agent,
            origin_pulse: Some("pulse_01".to_owned()),
            last_pulse: Some("pulse_01".to_owned()),
        });
        let target_note =
            original_note.replace("Original shipping rule.", "Published shipping rule.");
        let target_meta_a = render_star_metadata_file(&StarMetadataRecord::Live {
            star_id: star_a.clone(),
            constellation_id: con_id.clone(),
            base: compute_star_base(
                &callout_a.replace("Original shipping rule.", "Published shipping rule."),
                &con_id,
                "Stars",
            ),
            author: StarAuthor::Agent,
            origin_pulse: Some("pulse_01".to_owned()),
            last_pulse: Some("pulse_02".to_owned()),
        });

        let writes = vec![
            super::RecoverableWrite {
                target: super::RecoveryTarget::ConstellationNote {
                    relative_path: "billing/order.md".to_owned(),
                },
                expected_bytes: None,
                target_bytes: target_note.as_bytes().to_vec(),
            },
            super::RecoverableWrite {
                target: super::RecoveryTarget::StarMetadata {
                    star_id: star_a.clone(),
                },
                expected_bytes: None,
                target_bytes: target_meta_a.as_bytes().to_vec(),
            },
        ];

        // 1. Failure persisting Preparing -> RollingBack AND failure during rollback:
        //    on-disk journal stays `Preparing`, so reopen MUST roll back to original (never publish).
        fs::write(&note_path, &original_note).unwrap();
        fs::write(&meta_a_path, &orig_meta_a).unwrap();
        let err = super::execute_recoverable_writes_with_hook(
            &obs,
            super::RecoveryOperationKind::ObservatoryPublish,
            None,
            &writes,
            &mut |event| match event {
                super::RecoveryHookEvent::BeforeWrite(1)
                | super::RecoveryHookEvent::BeforeTransitionToRollingBack
                | super::RecoveryHookEvent::BeforeRollback(0) => Err(super::observatory_io_error()),
                _ => Ok(()),
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(list_recovery_journals(&obs).len(), 1);
        let j_bytes = fs::read(&list_recovery_journals(&obs)[0]).unwrap();
        let j_parsed: super::RecoveryJournal = serde_json::from_slice(&j_bytes).unwrap();
        assert_eq!(j_parsed.phase, super::RecoveryPhase::Preparing);

        let snap = load_observatory_snapshot(dir.path()).expect("reopen rolls back Preparing");
        assert!(list_recovery_journals(&obs).is_empty());
        assert_eq!(fs::read_to_string(&note_path).unwrap(), original_note);
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), orig_meta_a);
        assert_eq!(
            snap.constellations[0].stars[0].text,
            "Original shipping rule."
        );

        // 2. Failure removing the journal AFTER all writes succeeded + failed immediate rollback:
        //    caller receives error; reopen MUST roll back to original and NEVER publish.
        let err = super::execute_recoverable_writes_with_hook(
            &obs,
            super::RecoveryOperationKind::ObservatoryPublish,
            None,
            &writes,
            &mut |event| match event {
                super::RecoveryHookEvent::BeforeJournalRemove
                | super::RecoveryHookEvent::BeforeRollback(_) => Err(super::observatory_io_error()),
                _ => Ok(()),
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(list_recovery_journals(&obs).len(), 1);
        // Both files had been written before journal removal failed, yet reopen rolls BOTH back.
        assert_eq!(fs::read_to_string(&note_path).unwrap(), target_note);
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), target_meta_a);

        let snap2 =
            load_observatory_snapshot(dir.path()).expect("reopen rolls back failed journal remove");
        assert!(list_recovery_journals(&obs).is_empty());
        assert_eq!(fs::read_to_string(&note_path).unwrap(), original_note);
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), orig_meta_a);
        assert_eq!(
            snap2.constellations[0].stars[0].text,
            "Original shipping rule."
        );

        // 3. Failure removing journal when immediate rollback CAN run: restores original immediately.
        let err = super::execute_recoverable_writes_with_hook(
            &obs,
            super::RecoveryOperationKind::ObservatoryPublish,
            None,
            &writes,
            &mut |event| match event {
                super::RecoveryHookEvent::BeforeJournalRemove => Err(super::observatory_io_error()),
                _ => Ok(()),
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ObservatoryErrorCode::ObservatoryIoError);
        assert_eq!(fs::read_to_string(&note_path).unwrap(), original_note);
        assert_eq!(fs::read_to_string(&meta_a_path).unwrap(), orig_meta_a);
        let snap3 = load_observatory_snapshot(dir.path()).expect("reopen exposes original");
        assert_eq!(
            snap3.constellations[0].stars[0].text,
            "Original shipping rule."
        );
    }

    #[test]
    fn recovery_blocks_invalid_cross_checkout_and_unauthorized_external_journals_and_gates_all_entries()
     {
        let checkout_a = tempfile::tempdir().unwrap();
        let checkout_b = tempfile::tempdir().unwrap();
        let preserve_dir = tempfile::tempdir().unwrap();
        let wrong_preserve_dir = tempfile::tempdir().unwrap();
        let outside_victim_dir = tempfile::tempdir().unwrap();
        let outside_victim = outside_victim_dir.path().join("victim.txt");
        fs::write(&outside_victim, b"untouched outside file\n").unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let callout_a = format!(
            "> [!star] {} · behavior\n> Original shipping rule.\n> coordinates: pending",
            star_a.0
        );
        let original_note = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nCalculates totals.\n\n## Stars\n\n{callout_a}\n",
            con_id.0
        );
        let target_note =
            original_note.replace("Original shipping rule.", "Recovered shipping rule.");

        for root in [checkout_a.path(), checkout_b.path()] {
            let obs = root.join("observatory");
            fs::create_dir_all(obs.join("billing")).unwrap();
            fs::create_dir_all(obs.join(".sky/stars")).unwrap();
            fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();
            fs::write(obs.join("billing/order.md"), &original_note).unwrap();
            fs::write(
                obs.join(format!(".sky/stars/{}.md", star_a.0)),
                render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: star_a.clone(),
                    constellation_id: con_id.clone(),
                    base: compute_star_base(&callout_a, &con_id, "Stars"),
                    author: StarAuthor::Agent,
                    origin_pulse: Some("pulse_01".to_owned()),
                    last_pulse: Some("pulse_01".to_owned()),
                }),
            )
            .unwrap();
        }

        let obs_a = checkout_a.path().join("observatory");
        let obs_b = checkout_b.path().join("observatory");
        let rec_a = super::ensure_recovery_dir_and_gitignore(&obs_a).unwrap();
        let rec_b = super::ensure_recovery_dir_and_gitignore(&obs_b).unwrap();

        // 1. Legacy v1 raw-path journal pointing outside checkout is rejected without touching victim.
        let v1_json = serde_json::json!({
            "format_version": 1,
            "tx_id": "tx_legacy",
            "phase": "committing",
            "operations": [{
                "path": outside_victim,
                "original_bytes_hex": null,
                "target_bytes_hex": ikore_text_policy::lower_hex(b"pwned")
            }]
        });
        let legacy_path = rec_a.join("tx_legacy.json");
        fs::write(&legacy_path, serde_json::to_vec(&v1_json).unwrap()).unwrap();
        assert_eq!(
            load_observatory_snapshot(checkout_a.path())
                .unwrap_err()
                .code,
            ObservatoryErrorCode::ObservatoryIoError
        );
        assert_eq!(
            fs::read(&outside_victim).unwrap(),
            b"untouched outside file\n"
        );
        fs::remove_file(&legacy_path).unwrap();

        // 2. Valid v2 journal generated for checkout A copied to checkout B is rejected by root binding.
        let j_a = super::write_interrupted_journal_for_test(
            &obs_a,
            super::RecoveryOperationKind::ObservatoryPublish,
            None,
            super::RecoveryPhase::Committing,
            &[super::RecoverableWrite {
                target: super::RecoveryTarget::ConstellationNote {
                    relative_path: "billing/order.md".to_owned(),
                },
                expected_bytes: None,
                target_bytes: target_note.as_bytes().to_vec(),
            }],
            0,
        )
        .unwrap();
        let copied_to_b = rec_b.join("tx_copied.json");
        fs::copy(&j_a, &copied_to_b).unwrap();
        assert_eq!(
            load_observatory_snapshot(checkout_b.path())
                .unwrap_err()
                .code,
            ObservatoryErrorCode::ObservatoryIoError
        );
        assert_eq!(
            fs::read_to_string(obs_b.join("billing/order.md")).unwrap(),
            original_note
        );
        fs::remove_file(&copied_to_b).unwrap();
        fs::remove_file(&j_a).unwrap();

        // 3. LocalPreservation target with non-HumanEditRevert op or traversal filename is rejected.
        let preserve_hash = super::canonical_path_sha256(preserve_dir.path()).unwrap();
        let valid_preserve_name = format!("{}-{}.md", star_a.0, "a".repeat(32));
        for (bad_op, bad_name) in [
            (
                super::RecoveryOperationKind::ObservatoryPublish,
                valid_preserve_name.as_str(),
            ),
            (
                super::RecoveryOperationKind::HumanEditRevert,
                "../escape.md",
            ),
            (
                super::RecoveryOperationKind::HumanEditRevert,
                "not-a-valid-star-name.md",
            ),
        ] {
            let bad_journal = super::RecoveryJournal {
                format_version: super::RECOVERY_JOURNAL_FORMAT_VERSION,
                tx_id: "tx_bad_ext".to_owned(),
                observatory_root_sha256: super::canonical_path_sha256(&obs_a).unwrap(),
                operation_kind: bad_op,
                phase: super::RecoveryPhase::Committing,
                operations: vec![super::RecoveryFileOp {
                    target: super::RecoveryTarget::LocalPreservation {
                        file_name: bad_name.to_owned(),
                        preservation_root_sha256: preserve_hash.clone(),
                    },
                    original_bytes_hex: None,
                    target_bytes_hex: ikore_text_policy::lower_hex(b"Preserved edit\n"),
                }],
            };
            let bad_path = rec_a.join("tx_bad_ext.json");
            fs::write(&bad_path, serde_json::to_vec(&bad_journal).unwrap()).unwrap();
            assert_eq!(
                recover_observatory_with_preservation_root(checkout_a.path(), preserve_dir.path())
                    .unwrap_err()
                    .code,
                ObservatoryErrorCode::ObservatoryIoError
            );
            fs::remove_file(&bad_path).unwrap();
        }

        // 4. Valid HumanEditRevert journal with LocalPreservation target:
        //    - blocked without preservation root (load_observatory_snapshot and all 4a entry points)
        //    - blocked with wrong preservation root
        //    - manifest format_version check still runs BEFORE reading recovery
        //    - recovered cleanly ONLY by recover_observatory_with_preservation_root with real root.
        let preserve_target = b"Preserved edit for star.\n".to_vec();
        let preserve_file = preserve_dir.path().join(&valid_preserve_name);
        let j_rev = super::write_interrupted_journal_for_test(
            &obs_a,
            super::RecoveryOperationKind::HumanEditRevert,
            Some(preserve_dir.path()),
            super::RecoveryPhase::Committing,
            &[
                super::RecoverableWrite {
                    target: super::RecoveryTarget::LocalPreservation {
                        file_name: valid_preserve_name.clone(),
                        preservation_root_sha256: preserve_hash,
                    },
                    expected_bytes: None,
                    target_bytes: preserve_target.clone(),
                },
                super::RecoverableWrite {
                    target: super::RecoveryTarget::ConstellationNote {
                        relative_path: "billing/order.md".to_owned(),
                    },
                    expected_bytes: None,
                    target_bytes: target_note.as_bytes().to_vec(),
                },
            ],
            0,
        )
        .unwrap();

        // Manifest format_version check takes precedence over recovery.
        fs::write(obs_a.join("sky.toml"), b"format_version = 99\n").unwrap();
        assert_eq!(
            init_manifest(checkout_a.path()).unwrap_err().code,
            ObservatoryErrorCode::UnsupportedObservatoryFormat
        );
        assert_eq!(
            recover_observatory_with_preservation_root(checkout_a.path(), preserve_dir.path())
                .unwrap_err()
                .code,
            ObservatoryErrorCode::UnsupportedObservatoryFormat
        );
        fs::write(obs_a.join("sky.toml"), b"format_version = 1\n").unwrap();

        // Wrong or missing preservation root blocks all 4a entry points without mutating files.
        assert_eq!(
            load_observatory_snapshot(checkout_a.path())
                .unwrap_err()
                .code,
            ObservatoryErrorCode::ObservatoryIoError
        );
        assert_eq!(
            recover_observatory_with_preservation_root(
                checkout_a.path(),
                wrong_preserve_dir.path()
            )
            .unwrap_err()
            .code,
            ObservatoryErrorCode::ObservatoryIoError
        );
        assert_eq!(
            init_manifest(checkout_a.path()).unwrap_err().code,
            ObservatoryErrorCode::ObservatoryIoError
        );
        assert_eq!(
            ensure_constellation(
                checkout_a.path(),
                &EnsureConstellationInput {
                    relative_path: "components/new-comp.md".to_owned(),
                    constellation_type: ConstellationType::Component,
                    title: "New component".to_owned(),
                    region: None,
                },
            )
            .unwrap_err()
            .code,
            ObservatoryErrorCode::ObservatoryIoError
        );
        assert_eq!(
            bootstrap_brownfield_component(checkout_a.path(), Some("src/api"), "API")
                .unwrap_err()
                .code,
            ObservatoryErrorCode::ObservatoryIoError
        );
        assert_eq!(
            bootstrap_feature_constellation(
                checkout_a.path(),
                &BootstrapFeatureInput {
                    feature_id: "feat-blocked".to_owned(),
                    source_title: "Blocked feature".to_owned(),
                },
            )
            .unwrap_err()
            .code,
            ObservatoryErrorCode::ObservatoryIoError
        );
        assert_eq!(
            replace_section_prose(
                checkout_a.path(),
                "billing/order.md",
                &ReplaceSectionProseInput {
                    constellation_id: con_id.clone(),
                    heading: "Purpose".to_owned(),
                    section_base: compute_section_base(&con_id, "Purpose", "Calculates totals."),
                    new_text: "Updated purpose.".to_owned(),
                },
            )
            .unwrap_err()
            .code,
            ObservatoryErrorCode::ObservatoryIoError
        );
        assert!(!preserve_file.exists());
        assert_eq!(
            fs::read_to_string(obs_a.join("billing/order.md")).unwrap(),
            original_note
        );
        assert!(!obs_a.join("components/new-comp.md").exists());
        assert!(j_rev.exists());

        // Host supplies the matching trusted preservation root -> recovers BOTH files coherently.
        recover_observatory_with_preservation_root(checkout_a.path(), preserve_dir.path())
            .expect("trusted preservation root recovers interrupted revert");
        assert!(list_recovery_journals(&obs_a).is_empty());
        assert_eq!(fs::read(&preserve_file).unwrap(), preserve_target);
        assert_eq!(
            fs::read_to_string(obs_a.join("billing/order.md")).unwrap(),
            target_note
        );
        let snap = load_observatory_snapshot(checkout_a.path()).expect("load after recovery");
        assert_eq!(
            snap.constellations[0].stars[0].text,
            "Recovered shipping rule."
        );
    }

    #[test]
    fn known_constellation_index_resolves_unique_and_rejects_ambiguous_targets_in_o1() {
        let id_a = ConstellationId("con_01J0000000000000000000000A".into());
        let id_b = ConstellationId("con_01J0000000000000000000000B".into());
        let id_c = ConstellationId("con_01J0000000000000000000000C".into());
        let mut ids = std::collections::HashMap::new();
        ids.insert("features/shared.md".to_owned(), id_a.clone());
        ids.insert("domain/shared.md".to_owned(), id_b.clone());
        ids.insert("features/unique.md".to_owned(), id_c.clone());
        let index = super::KnownConstellationIndex::from_ids(&ids);

        assert_eq!(
            index.resolve("unique"),
            Some(("features/unique.md".to_owned(), Some(id_c.clone())))
        );
        assert_eq!(
            index.resolve("unique.md"),
            Some(("features/unique.md".to_owned(), Some(id_c.clone())))
        );
        assert_eq!(
            index.resolve("features/unique"),
            Some(("features/unique.md".to_owned(), Some(id_c)))
        );
        // Ambiguous stem/file across directories resolves only with path qualification.
        assert_eq!(index.resolve("shared"), None);
        assert_eq!(index.resolve("shared.md"), None);
        assert_eq!(
            index.resolve("features/shared"),
            Some(("features/shared.md".to_owned(), Some(id_a)))
        );
        assert_eq!(
            index.resolve("domain/shared.md"),
            Some(("domain/shared.md".to_owned(), Some(id_b)))
        );
        assert_eq!(index.resolve("missing"), None);
    }

    #[test]
    fn staged_recoverable_writes_commit_cleanly_and_clean_up_temp_files_on_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let obs = dir.path().join("observatory");
        fs::create_dir_all(obs.join("features")).unwrap();
        fs::write(obs.join("sky.toml"), "format_version = 1\n").unwrap();
        let note_rel = "features/alpha.md";
        let initial = b"---\ntype: feature\nid: con_01J0000000000000000000000A\ntitle: Alpha\n---\n\n## Purpose\n\nInitial.\n";
        let updated = b"---\ntype: feature\nid: con_01J0000000000000000000000A\ntitle: Alpha\n---\n\n## Purpose\n\nUpdated.\n";
        fs::write(obs.join(note_rel), initial).unwrap();

        let write = super::RecoverableWrite {
            target: super::RecoveryTarget::ConstellationNote {
                relative_path: note_rel.to_owned(),
            },
            expected_bytes: Some(initial.to_vec()),
            target_bytes: updated.to_vec(),
        };

        // 1. Conflict path: external edit happens between staging and commit -> refuses and
        // deletes all staged `.sky-tmp-*` files on drop without touching the live file.
        let staged_conflict = super::stage_recoverable_writes_outside_guard(
            &obs,
            super::RecoveryOperationKind::ObservatoryPublish,
            std::slice::from_ref(&write),
        )
        .unwrap();
        let concurrent = b"---\ntype: feature\nid: con_01J0000000000000000000000A\ntitle: Alpha\n---\n\n## Purpose\n\nConcurrent.\n";
        fs::write(obs.join(note_rel), concurrent).unwrap();
        assert!(super::commit_staged_recoverable_writes(staged_conflict).is_err());
        assert_eq!(fs::read(obs.join(note_rel)).unwrap(), concurrent);
        let leaked_tmps: Vec<_> = fs::read_dir(obs.join("features"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".sky-tmp-"))
            .collect();
        assert!(
            leaked_tmps.is_empty(),
            "staged temp files must be cleaned on conflict"
        );

        // 2. Clean commit path: succeeds and leaves zero temp files or pending journals.
        let write_ok = super::RecoverableWrite {
            target: super::RecoveryTarget::ConstellationNote {
                relative_path: note_rel.to_owned(),
            },
            expected_bytes: Some(concurrent.to_vec()),
            target_bytes: updated.to_vec(),
        };
        let staged_ok = super::stage_recoverable_writes_outside_guard(
            &obs,
            super::RecoveryOperationKind::ObservatoryPublish,
            &[write_ok],
        )
        .unwrap();
        super::commit_staged_recoverable_writes(staged_ok).unwrap();
        assert_eq!(fs::read(obs.join(note_rel)).unwrap(), updated);
        assert!(list_recovery_journals(&obs).is_empty());
    }

    #[test]
    fn open_recovery_removes_orphaned_staging_temp_files_without_touching_decoys_or_gitignore() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let obs = root.join("observatory");
        let features = obs.join("features");
        let stars_dir = obs.join(".sky").join("stars");
        let recovery_dir = obs.join(".sky").join("recovery");
        fs::create_dir_all(&features).unwrap();
        fs::create_dir_all(&stars_dir).unwrap();
        fs::write(obs.join("sky.toml"), "format_version = 1\n").unwrap();
        let note_rel = "features/orders.md";
        let initial = b"---\nid: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A\ntype: feature\ntitle: Orders\n---\n\n## Purpose\n\nInitial.\n";
        fs::write(obs.join(note_rel), initial).unwrap();
        let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        fs::write(
            stars_dir.join(format!("{}.md", star_id.0)),
            b"state: live\n",
        )
        .unwrap();

        let git_run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(args)
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        git_run(&["init", "-b", "main"]);
        git_run(&["config", "user.email", "test@example.com"]);
        git_run(&["config", "user.name", "Test"]);
        git_run(&["add", "observatory"]);
        git_run(&["commit", "-m", "seed observatory"]);
        assert!(
            git_run(&["status", "--porcelain", "observatory/"])
                .trim()
                .is_empty()
        );

        // Pre-stage a real multi-file batch (Constellation note + `.sky/stars/` metadata +
        // `.sky/recovery/.sky-stage-<ULID>`) and simulate a hard crash via `mem::forget` so `Drop`
        // NEVER runs (`5-Q24`).
        let staged = super::stage_recoverable_writes_outside_guard(
            &obs,
            super::RecoveryOperationKind::ObservatoryPublish,
            &[
                super::RecoverableWrite {
                    target: super::RecoveryTarget::ConstellationNote {
                        relative_path: note_rel.to_owned(),
                    },
                    expected_bytes: Some(initial.to_vec()),
                    target_bytes: b"updated note".to_vec(),
                },
                super::RecoverableWrite {
                    target: super::RecoveryTarget::StarMetadata {
                        star_id: star_id.clone(),
                    },
                    expected_bytes: Some(b"state: live\n".to_vec()),
                    target_bytes: b"state: tombstone\n".to_vec(),
                },
            ],
        )
        .unwrap();
        std::mem::forget(staged);

        // Confirm orphaned `.sky-tmp-<ULID>` files are visibly untracked before recovery.
        let dirty = git_run(&["status", "--porcelain", "observatory/"]);
        assert!(
            dirty.contains(".sky-tmp-"),
            "crashed pre-stage must leave untracked .sky-tmp-<ULID> before recovery: {dirty}"
        );
        let stage_before: Vec<_> = fs::read_dir(&recovery_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| super::is_sky_stage_file_name(&e.file_name().to_string_lossy()))
            .collect();
        assert_eq!(stage_before.len(), 1, "expected 1 staged journal file");

        // Plant non-matching decoys outside Git tracking first to verify strict name/scope matching.
        let decoy_bad_ulid = features.join(".sky-tmp-not-a-ulid");
        let decoy_stage_outside = features.join(".sky-stage-01JDXK3M9Q7Z4V8B2N6C5T1R0Z");
        let decoy_dir = features.join(".sky-tmp-01JDXK3M9Q7Z4V8B2N6C5T1R0Y");
        fs::write(&decoy_bad_ulid, b"keep").unwrap();
        fs::write(&decoy_stage_outside, b"keep").unwrap();
        fs::create_dir(&decoy_dir).unwrap();

        let preservation = tempfile::tempdir().unwrap();
        super::recover_observatory_root_with_preservation_root(&obs, preservation.path()).unwrap();

        // Decoys stay untouched; remove them before checking Git cleanliness.
        assert!(
            decoy_bad_ulid.is_file(),
            "non-ULID .sky-tmp-* must not be deleted"
        );
        assert!(
            decoy_stage_outside.is_file(),
            ".sky-stage-<ULID> outside recovery/ must not be deleted"
        );
        assert!(
            decoy_dir.is_dir(),
            "directory named .sky-tmp-<ULID> must not be deleted"
        );
        fs::remove_file(&decoy_bad_ulid).unwrap();
        fs::remove_file(&decoy_stage_outside).unwrap();
        fs::remove_dir(&decoy_dir).unwrap();

        // No `.sky-tmp-<ULID>` anywhere under observatory/, no `.sky-stage-<ULID>` in recovery/,
        // no user `.gitignore` created at repo root or `observatory/.gitignore`, and Git status clean.
        assert!(!root.join(".gitignore").exists());
        assert!(!obs.join(".gitignore").exists());
        let stage_after: Vec<_> = fs::read_dir(&recovery_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| super::is_sky_stage_file_name(&e.file_name().to_string_lossy()))
            .collect();
        assert!(
            stage_after.is_empty(),
            "orphaned .sky-stage-<ULID> must be removed"
        );
        assert_eq!(
            git_run(&["status", "--porcelain", "observatory/"]).trim(),
            "",
            "git status --porcelain observatory/ must be empty after recovery"
        );
        assert_eq!(fs::read(obs.join(note_rel)).unwrap(), initial);
    }
}
