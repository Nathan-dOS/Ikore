//! Observatory format contract (`OF-R01`–`OF-R17`).

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ikore_text_policy::agent_output_language::validate_english_prose;
use ikore_text_policy::secret_redactor::detect_secret_spans;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::coordinates::CoordinateSpec;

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
    todo!("sky:4a")
}

/// Checks whether a checkout-relative path must be excluded from CLI workspace snapshots (`OF-R01`, `C25`).
pub fn is_excluded_from_cli_snapshot(_relative_path: &str) -> bool {
    todo!("sky:4e")
}

/// Checks whether a project-local source belongs to the Observatory versus personal Companion notes (`OF-R01`, `C30`).
pub fn is_observatory_member(_galaxy_root: &Path, _candidate_path: &Path) -> bool {
    todo!("sky:4a")
}

/// Initializes `observatory/sky.toml` idempotently under the checkout guard (`OF-R14`).
pub fn init_manifest(galaxy_root: &Path) -> Result<ObservatoryManifest, ObservatoryError> {
    let lock = checkout_guard(galaxy_root);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    init_manifest_unlocked(galaxy_root)
}

/// Loads all Constellations and `.sky/stars/` metadata from a checkout (`OF-R01`, `OF-R11`, `OF-R13`).
pub fn load_observatory_snapshot(
    _galaxy_root: &Path,
) -> Result<ObservatorySnapshot, ObservatoryError> {
    todo!("sky:4a")
}

/// Parses and validates a single Constellation Markdown document (`OF-R02`–`OF-R09`).
pub fn parse_and_validate_constellation(
    _galaxy_root: &Path,
    _relative_path: &str,
    _markdown: &str,
    _known_constellations: &[String],
    _config: &ObservatoryConfig,
) -> Result<Constellation, Vec<ObservatoryError>> {
    todo!("sky:4a")
}

/// Counts sentences and validates prose length and English rules (`OF-R05`).
pub fn validate_star_prose(
    _prose_lines: &[&str],
    _config: &ObservatoryConfig,
) -> Result<usize, ObservatoryError> {
    todo!("sky:4a")
}

/// Validates a `## Human notes` body for English and secrets without mutating its bytes (`OF-R08`).
pub fn validate_human_notes(_body: &str) -> Result<(), ObservatoryError> {
    todo!("sky:4a")
}

/// Runs fail-closed secret validation over a Star, its Lines, and source lines (`OF-R09`).
pub fn validate_star_secrets(
    _star: &Star,
    _sanitizer_available: bool,
) -> Result<(), ObservatoryError> {
    todo!("sky:4a")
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
    _callout_markdown: &str,
    _constellation_id: &ConstellationId,
    _heading_path: &str,
) -> StarRevisionBase {
    todo!("sky:4a")
}

/// Computes the canonical `sectionBase` SHA-256 token for introductory prose (`OF-R17`).
pub fn compute_section_base(
    _constellation_id: &ConstellationId,
    _heading: &str,
    _intro_prose: &str,
) -> SectionRevisionBase {
    todo!("sky:4a")
}

/// Deletes a Star callout and replaces its `.sky/stars/<star_id>.md` file with a tombstone (`OF-R11`).
pub fn delete_star_to_tombstone(
    _galaxy_root: &Path,
    _constellation_path: &str,
    _star_id: &StarId,
    _expected_base: &StarRevisionBase,
) -> Result<PathBuf, ObservatoryError> {
    todo!("sky:4a")
}

/// Publishes one or more Star mutations with per-Star optimistic concurrency (`OF-R12`, `OF-R13`).
pub fn publish_star_mutations(
    _galaxy_root: &Path,
    _constellation_path: &str,
    _mutations: &[StarPublishMutation],
) -> Result<PublishOutcome, ObservatoryError> {
    todo!("sky:4a")
}

/// Parses a `observatory/.sky/stars/<star_id>.md` file and checks filename/ID parity (`OF-R11`, `OF-R13`).
pub fn parse_star_metadata_file(
    _file_name_star_id: &StarId,
    _content: &str,
) -> Result<StarMetadataRecord, ObservatoryError> {
    todo!("sky:4a")
}

/// Renders a `StarMetadataRecord` to its canonical LF-terminated single-line format (`OF-R11`, `OF-R13`).
pub fn render_star_metadata_file(_record: &StarMetadataRecord) -> String {
    todo!("sky:4a")
}

/// Idempotently creates or reuses a Constellation at the given relative path (`OF-R15`).
pub fn ensure_constellation(
    galaxy_root: &Path,
    input: &EnsureConstellationInput,
) -> Result<EnsureConstellationResult, ObservatoryError> {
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

/// Bootstraps a feature Constellation applying the English fallback title rule (`OF-R16`).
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
    let relative_path = format!("features/{encoded_id}.md");

    let spans = detect_secret_spans(&input.source_title).map_err(|_| {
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

    let trimmed_source = input.source_title.trim();
    let (chosen_title, validate_title_english) = if !trimmed_source.is_empty()
        && !trimmed_source.contains(['\r', '\n'])
        && validate_english_prose("feature title", trimmed_source).is_ok()
    {
        (trimmed_source.to_owned(), true)
    } else {
        (format!("Feature {encoded_id}"), false)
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
    _galaxy_root: &Path,
    _constellation_path: &str,
    _input: &ReplaceSectionProseInput,
) -> Result<SectionRevisionBase, ObservatoryError> {
    todo!("sky:4a")
}

const SUPPORTED_OBSERVATORY_FORMAT_VERSION: u32 = 1;
const CROCKFORD_BASE32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const OBSERVATORY_IO_ERROR_MESSAGE: &str = "The Observatory could not be read or written.";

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

fn generate_canonical_ulid() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    static START: OnceLock<Instant> = OnceLock::new();

    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0_u64, |d| (d.as_millis() as u64) & 0x0000_FFFF_FFFF_FFFF);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let elapsed_nanos = START.get_or_init(Instant::now).elapsed().as_nanos();

    let mut hasher = Sha256::new();
    hasher.update(ms.to_be_bytes());
    hasher.update(seq.to_be_bytes());
    hasher.update(std::process::id().to_be_bytes());
    hasher.update(elapsed_nanos.to_be_bytes());
    hasher.update(format!("{:?}", std::thread::current().id()).as_bytes());
    let stack_marker: usize = &seq as *const u64 as usize;
    hasher.update(stack_marker.to_be_bytes());
    let digest = hasher.finalize();

    let mut out = [0_u8; 26];
    for (idx, slot) in out.iter_mut().take(10).enumerate() {
        let shift = (9 - idx) * 5;
        *slot = CROCKFORD_BASE32[((ms >> shift) & 0x1F) as usize];
    }

    let mut rand_bits: u128 = 0;
    for &byte in &digest[..10] {
        rand_bits = (rand_bits << 8) | u128::from(byte);
    }
    for (idx, slot) in out.iter_mut().skip(10).enumerate() {
        let shift = (15 - idx) * 5;
        *slot = CROCKFORD_BASE32[((rand_bits >> shift) & 0x1F) as usize];
    }

    String::from_utf8(out.to_vec()).unwrap_or_else(|_| "0".repeat(26))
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
    let parent = path.parent().ok_or_else(observatory_io_error)?;
    let tmp_name = format!(".sky-tmp-{}", generate_canonical_ulid());
    let tmp_path = parent.join(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err(observatory_io_error());
    }
    Ok(())
}

fn parse_manifest_strict(content: &str) -> Option<ObservatoryManifest> {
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
    let version = format_version?;
    if version != SUPPORTED_OBSERVATORY_FORMAT_VERSION {
        return None;
    }
    Some(ObservatoryManifest {
        format_version: version,
    })
}

fn dir_contains_any_file_or_link(dir: &Path) -> Result<bool, ObservatoryError> {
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
                return Err(observatory_error(
                    ObservatoryErrorCode::UnsupportedObservatoryFormat,
                    "Unsupported observatory format.",
                ));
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
                return Err(observatory_error(
                    ObservatoryErrorCode::UnsupportedObservatoryFormat,
                    "Unsupported observatory format.",
                ));
            }
            let bytes = fs::read(&manifest_path).map_err(|_| observatory_io_error())?;
            let text = std::str::from_utf8(&bytes).map_err(|_| {
                observatory_error(
                    ObservatoryErrorCode::UnsupportedObservatoryFormat,
                    "Unsupported observatory format.",
                )
            })?;
            parse_manifest_strict(text).ok_or_else(|| {
                observatory_error(
                    ObservatoryErrorCode::UnsupportedObservatoryFormat,
                    "Unsupported observatory format.",
                )
            })
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if dir_contains_any_file_or_link(&observatory_dir)? {
                return Err(observatory_error(
                    ObservatoryErrorCode::UnsupportedObservatoryFormat,
                    "Unsupported observatory format.",
                ));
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

fn ensure_no_symlinks_under_observatory(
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

#[cfg(test)]
mod tests {
    use super::{
        BootstrapFeatureInput, ConstellationType, EnsureConstellationInput, ObservatoryErrorCode,
        StarId, bootstrap_brownfield_component, bootstrap_feature_constellation,
        ensure_constellation, init_manifest, is_valid_constellation_id, is_valid_star_id,
        issue_constellation_id, issue_star_id, validate_star_id_reference, write_file_atomically,
    };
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
}
