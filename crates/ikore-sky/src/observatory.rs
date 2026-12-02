//! Observatory format contract (`OF-R01`–`OF-R17`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
pub fn init_manifest(_galaxy_root: &Path) -> Result<ObservatoryManifest, ObservatoryError> {
    todo!("sky:4a")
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
    todo!("sky:4a")
}

/// Issues a new host Star ID (`star_` + canonical uppercase ULID, `OF-R10`).
pub fn issue_star_id() -> StarId {
    todo!("sky:4a")
}

/// Validates a proposed Star ID against active and retired IDs (`OF-R10`, `OF-R11`).
pub fn validate_star_id_reference(
    _candidate: &StarId,
    _active_ids: &[StarId],
    _retired_ids: &[StarId],
) -> Result<(), ObservatoryError> {
    todo!("sky:4a")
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
    _galaxy_root: &Path,
    _input: &EnsureConstellationInput,
) -> Result<EnsureConstellationResult, ObservatoryError> {
    todo!("sky:4a")
}

/// Bootstraps a brownfield component skeleton Constellation (`OF-R16`).
pub fn bootstrap_brownfield_component(
    _galaxy_root: &Path,
    _canonical_region: Option<&str>,
    _title: &str,
) -> Result<EnsureConstellationResult, ObservatoryError> {
    todo!("sky:4a")
}

/// Bootstraps a feature Constellation applying the English fallback title rule (`OF-R16`).
pub fn bootstrap_feature_constellation(
    _galaxy_root: &Path,
    _input: &BootstrapFeatureInput,
) -> Result<EnsureConstellationResult, ObservatoryError> {
    todo!("sky:4a")
}

/// Replaces only the introductory plain-text prose of a required H2 section (`OF-R17`).
pub fn replace_section_prose(
    _galaxy_root: &Path,
    _constellation_path: &str,
    _input: &ReplaceSectionProseInput,
) -> Result<SectionRevisionBase, ObservatoryError> {
    todo!("sky:4a")
}
