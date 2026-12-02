//! Coordinates, language profiles, `F1`–`F8` validation, and resolution contract (`CO-R01`–`CO-R16`, `E6`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::observatory::{ConstellationId, StarId, StarRevisionBase};

/// Static supported language profiles (`CO-R02`, `C17`, `C35`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguageProfile {
    Rust,
    TypeScript,
    JavaScript,
    Python,
    C,
    CSharp,
}

/// Role of a Coordinate on a Star (`OF-R06`, `SS-R01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinateRole {
    Primary,
    Also,
}

/// Coordinate specification persisted in Markdown or submitted in a proposal (never contains line numbers, `C33`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CoordinateSpec {
    Pending,
    Concrete {
        path: String,
        symbol: Option<String>,
        fp: String,
    },
}

/// Lifecycle state of an individual Coordinate (`CO-R15`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinateState {
    Verified,
    Unverified,
    Pending,
    Stale,
}

/// Aggregated lifecycle state of a Star (`CO-R16`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StarState {
    Verified,
    Pending,
    Unverified,
    Stale,
    Quarantined,
    Tombstone,
}

/// Deterministic error codes for `F1`–`F8` and Coordinate extraction (`CO-R01`, `CO-R06`–`CO-R13`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinateErrorCode {
    InvalidCoordinates,
    FpForbiddenFile,
    FpShape,
    FpNotFound,
    FpNotUnique,
    SymbolNotFound,
    FpSecret,
    SanitizationFailed,
    StarConflict,
}

/// Structured Coordinate error with stable code and English message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinateError {
    pub code: CoordinateErrorCode,
    pub message: String,
}

/// A symbol or Stage-1 locator extracted deterministically from source or config bytes (`CO-R02`, `CO-R04`, `CO-R05`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractedSymbol {
    pub locator: String,
    pub start_line: u32,
    pub end_line: u32,
    pub is_public: bool,
}

/// Host collaborator observing user alerts and `stars.quarantined` transitions from Coordinates (`CO-R03`, `CO-R13`).
pub trait CoordinatesEventSink {
    fn emit_user_alert(&mut self, message: &str);
    fn emit_star_quarantined(&mut self, star_id: &StarId, execution_id: &str);
}

/// Maintainer-only parse fallback report per profile and detected project version (`CO-R03`, `C35`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParseFallbackReport {
    pub profile: LanguageProfile,
    pub detected_version: Option<String>,
    pub eligible_files: usize,
    pub fallback_files: usize,
}

/// Result of resolving a Coordinate against current checkout bytes (`CO-R12`, `CO-R14`, `CO-R15`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinateResolution {
    pub declared_symbol: Option<String>,
    pub resolved_symbol: Option<String>,
    pub line: Option<u32>,
    pub state: CoordinateState,
    pub pending_symbol_update: bool,
    pub suggested_fp: Option<String>,
}

/// Outcome of an `F8` validation attempt for a proposal item (`CO-R13`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FpAttemptOutcome {
    pub attempts_used: u32,
    pub state: StarState,
    pub error: Option<CoordinateError>,
}

/// Shared Coordinates cache statistics (`E6`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatesCacheStats {
    pub parse_invocations: usize,
    pub cache_hits: usize,
    pub bytes_resident: usize,
    pub max_bytes: usize,
}

/// Provisional Coordinates configuration parameters (`CO` table, `C37`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoordinatesConfig {
    pub fp_min_chars: usize,
    pub fp_max_chars: usize,
    pub fp_min_identifier_chars: usize,
    pub fp_max_string_chars: usize,
    pub fp_max_digit_run: usize,
    pub fp_attempts: u32,
    pub max_parse_error_fraction: f64,
    pub cache_mb: usize,
}

/// Single Star state transition included in a batch event (`CO-R16`, `E10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarStateTransition {
    pub star_id: StarId,
    pub constellation_id: ConstellationId,
    pub previous_state: StarState,
    pub state: StarState,
}

/// Returns provisional default Coordinates configuration (`C37`).
pub fn default_coordinates_config() -> CoordinatesConfig {
    todo!("sky:4b")
}

/// Maps a checkout-relative path extension to a static language profile (`CO-R02`, `C17`).
pub fn profile_for_path(_relative_path: &str) -> Option<LanguageProfile> {
    todo!("sky:4b")
}

/// Extracts symbols and Stage-1 locators for a source or configuration file (`CO-R02`–`CO-R05`).
pub fn extract_symbols(
    _checkout_root: &Path,
    _relative_path: &str,
    _source: &str,
    _config: &CoordinatesConfig,
    _sink: &mut dyn CoordinatesEventSink,
) -> Result<(Vec<ExtractedSymbol>, ParseFallbackReport), CoordinateError> {
    todo!("sky:4b")
}

/// Validates a Coordinate path and `F1`–`F5` rules in contract precedence order (`CO-R01`, `CO-R06`–`CO-R10`).
pub fn validate_coordinate_f1_f5(
    _checkout_root: &Path,
    _spec: &CoordinateSpec,
    _config: &CoordinatesConfig,
) -> Result<CoordinateResolution, CoordinateError> {
    todo!("sky:4b")
}

/// Validates `F2` shape rules on a raw fingerprint literal (`CO-R07`).
pub fn validate_fp_shape(_fp: &str, _config: &CoordinatesConfig) -> Result<(), CoordinateError> {
    todo!("sky:4b")
}

/// Checks `F5` forbidden file patterns and path escape rules before reading (`CO-R10`).
pub fn check_f5_forbidden_file(
    _checkout_root: &Path,
    _relative_path: &str,
) -> Result<(), CoordinateError> {
    todo!("sky:4b")
}

/// Checks `F4` secret, long string literal, long digit run, and credential URL rules (`CO-R09`).
pub fn check_f4_source_line(
    _fp: &str,
    _source_line: &str,
    _profile: Option<LanguageProfile>,
    _config: &CoordinatesConfig,
) -> Result<(), CoordinateError> {
    todo!("sky:4b")
}

/// Relocates and revalidates an existing Coordinate against current checkout bytes (`CO-R12`, `CO-R14`, `CO-R15`).
pub fn resolve_coordinate(
    _checkout_root: &Path,
    _spec: &CoordinateSpec,
    _config: &CoordinatesConfig,
) -> Result<CoordinateResolution, CoordinateError> {
    todo!("sky:4b")
}

/// Applies the user-confirmed `"Apply symbol update"` action using `OF-R12` concurrency checks (`CO-R12`).
pub fn apply_symbol_update(
    _checkout_root: &Path,
    _constellation_path: &str,
    _star_id: &StarId,
    _expected_base: &StarRevisionBase,
) -> Result<StarRevisionBase, CoordinateError> {
    todo!("sky:4b")
}

/// Tracks `F8` validation attempts for a proposal key and transitions to `quarantined` after the limit (`CO-R13`).
pub fn record_fp_validation_attempt(
    _execution_id: &str,
    _star_id: &StarId,
    _proposal_key: &str,
    _validation_result: Result<(), CoordinateError>,
    _config: &CoordinatesConfig,
    _sink: &mut dyn CoordinatesEventSink,
) -> FpAttemptOutcome {
    todo!("sky:4b")
}

/// Proposes an unambiguous replacement `fp` when the symbol still exists (`CO-R14`).
pub fn suggest_replacement_fp(
    _checkout_root: &Path,
    _relative_path: &str,
    _symbol: &str,
    _old_fp: &str,
    _config: &CoordinatesConfig,
) -> Option<String> {
    todo!("sky:4b")
}

/// Aggregates individual Coordinate states into the Star's effective state (`CO-R16`).
pub fn aggregate_star_state(
    _is_tombstone: bool,
    _is_quarantined: bool,
    _coordinate_states: &[CoordinateState],
) -> StarState {
    todo!("sky:4b")
}

/// Resolves the same file across concurrent callers through the shared single-flight LRU cache (`E6`).
pub fn resolve_with_shared_cache(
    _checkout_root: &Path,
    _relative_path: &str,
    _concurrent_callers: usize,
    _cache_mb: usize,
) -> Result<CoordinatesCacheStats, CoordinateError> {
    todo!("sky:4b")
}
