//! Coordinates, language profiles, `F1`–`F8` validation, and resolution contract (`CO-R01`–`CO-R16`, `E6`).

use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use crate::observatory::{ConstellationId, StarId, StarRevisionBase};

mod configuration;
mod fingerprints;
mod profiles;
mod versions;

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

fn error(code: CoordinateErrorCode) -> CoordinateError {
    use CoordinateErrorCode as Code;
    let message = match code {
        Code::InvalidCoordinates => "Invalid coordinates for this star.",
        Code::FpForbiddenFile => "File is not eligible for coordinates.",
        Code::FpShape => "Invalid fingerprint shape.",
        Code::FpNotFound => "Fingerprint not found.",
        Code::FpNotUnique => "Fingerprint is not unique.",
        Code::SymbolNotFound => "Symbol not found.",
        Code::FpSecret => "Fingerprint or source line contains protected content.",
        Code::SanitizationFailed => "Content could not be checked safely.",
        Code::StarConflict => "Star changed since it was read.",
    };
    CoordinateError {
        code,
        message: message.to_owned(),
    }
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
    pub profile: Option<LanguageProfile>,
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
    CoordinatesConfig {
        fp_min_chars: 8,
        fp_max_chars: 120,
        fp_min_identifier_chars: 3,
        fp_max_string_chars: 16,
        fp_max_digit_run: 8,
        fp_attempts: 2,
        max_parse_error_fraction: 0.05,
        cache_mb: 64,
    }
}

/// Maps a checkout-relative path extension to a static language profile (`CO-R02`, `C17`).
pub fn profile_for_path(relative_path: &str) -> Option<LanguageProfile> {
    let extension = relative_path.rsplit_once('.')?.1.to_ascii_lowercase();
    match extension.as_str() {
        "rs" => Some(LanguageProfile::Rust),
        "ts" | "tsx" => Some(LanguageProfile::TypeScript),
        "js" | "jsx" | "mjs" | "cjs" => Some(LanguageProfile::JavaScript),
        "py" => Some(LanguageProfile::Python),
        "c" | "h" => Some(LanguageProfile::C),
        "cs" => Some(LanguageProfile::CSharp),
        _ => None,
    }
}

/// Extracts symbols and Stage-1 locators for a source or configuration file (`CO-R02`–`CO-R05`).
pub fn extract_symbols(
    checkout_root: &Path,
    relative_path: &str,
    source: &str,
    config: &CoordinatesConfig,
    _sink: &mut dyn CoordinatesEventSink,
) -> Result<(Vec<ExtractedSymbol>, ParseFallbackReport), CoordinateError> {
    check_f5_forbidden_file(checkout_root, relative_path)?;
    let Analysis {
        symbols, report, ..
    } = analyze(checkout_root, relative_path, source, config);
    Ok((
        symbols
            .into_iter()
            .filter(profiles::Symbol::has_valid_range)
            .map(|symbol| symbol.public)
            .collect(),
        report,
    ))
}

struct Analysis {
    symbols: Vec<profiles::Symbol>,
    report: ParseFallbackReport,
    tree: Option<tree_sitter::Tree>,
}

fn analyze(checkout_root: &Path, path: &str, source: &str, config: &CoordinatesConfig) -> Analysis {
    let Some(profile) = profile_for_path(path) else {
        return Analysis {
            symbols: configuration::symbols(path, source),
            report: ParseFallbackReport {
                profile: None,
                detected_version: None,
                eligible_files: 0,
                fallback_files: 0,
            },
            tree: None,
        };
    };
    let version = versions::detect(checkout_root, path, profile);
    let grammar = profiles::grammar(path, profile);
    let tree = profiles::parse(grammar, source);
    let root = tree.root_node();
    let fraction = if !version.supported && root.has_error() {
        let lines = source.lines().count();
        if lines == 0 {
            0.0
        } else {
            profiles::error_line_count(root, lines) as f64 / lines as f64
        }
    } else {
        0.0
    };
    let fallback = fraction > config.max_parse_error_fraction;
    let symbols = if fallback {
        Vec::new()
    } else {
        profiles::language_symbols(path, profile, grammar, source, root)
    };
    let report = ParseFallbackReport {
        profile: Some(profile),
        detected_version: version.detected,
        eligible_files: 1,
        fallback_files: usize::from(fallback),
    };
    Analysis {
        symbols,
        report,
        tree: (!fallback).then_some(tree),
    }
}

fn validate_relative_path(path: &str) -> Result<(), CoordinateError> {
    let invalid_component = |component: &str| {
        component.is_empty()
            || matches!(component, "." | "..")
            || component.ends_with(['.', ' '])
            || component.chars().any(|ch| {
                ch.is_control() || matches!(ch, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
            })
            || is_windows_device(component)
    };
    if path.split('/').any(invalid_component) {
        return Err(error(CoordinateErrorCode::InvalidCoordinates));
    }
    Ok(())
}

struct SourceFile {
    source: String,
    lines: Vec<std::ops::Range<usize>>,
    analysis: Analysis,
}

impl SourceFile {
    fn load(root: &Path, path: &str, config: &CoordinatesConfig) -> Result<Self, CoordinateError> {
        let source = fingerprints::read_source(root, path)?;
        let lines = fingerprints::physical_lines(&source);
        let analysis = analyze(root, path, &source, config);
        Ok(Self {
            source,
            lines,
            analysis,
        })
    }

    fn checked_occurrence(
        &self,
        fp: &str,
        scope: std::ops::Range<usize>,
        config: &CoordinatesConfig,
    ) -> Result<fingerprints::Occurrence, CoordinateError> {
        let found = fingerprints::unique_occurrence(&self.source, &self.lines, fp, scope)?;
        fingerprints::check_source_line(
            fp,
            self.lines[found.row].clone(),
            &self.source,
            self.analysis.tree.as_ref(),
            config,
        )?;
        Ok(found)
    }
}

fn is_windows_device(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) || stem
        .strip_prefix("com")
        .or_else(|| stem.strip_prefix("lpt"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Validates a Coordinate path and `F1`–`F5` rules in contract precedence order (`CO-R01`, `CO-R06`–`CO-R10`).
pub fn validate_coordinate_f1_f5(
    checkout_root: &Path,
    spec: &CoordinateSpec,
    config: &CoordinatesConfig,
) -> Result<CoordinateResolution, CoordinateError> {
    let CoordinateSpec::Concrete { path, symbol, fp } = spec else {
        return Ok(CoordinateResolution {
            declared_symbol: None,
            resolved_symbol: None,
            line: None,
            state: CoordinateState::Pending,
            pending_symbol_update: false,
            suggested_fp: None,
        });
    };
    check_f5_forbidden_file(checkout_root, path)?;
    validate_fp_shape(fp, config)?;
    let file = SourceFile::load(checkout_root, path, config)?;
    let scope = if let Some(locator) = symbol {
        match fingerprints::symbol_scope(&file.analysis.symbols, locator) {
            Ok(scope) => scope.bytes.clone(),
            Err(err) => {
                if fingerprints::occurrences(&file.source, &file.lines, fp, 0..file.source.len())
                    .next()
                    .is_some()
                {
                    return Err(err);
                }
                return Err(error(CoordinateErrorCode::FpNotFound));
            }
        }
    } else {
        0..file.source.len()
    };
    let found = file.checked_occurrence(fp, scope, config)?;
    Ok(CoordinateResolution {
        declared_symbol: symbol.clone(),
        resolved_symbol: symbol.clone(),
        line: Some(profiles::line_number(found.row)),
        state: CoordinateState::Verified,
        pending_symbol_update: false,
        suggested_fp: None,
    })
}

/// Validates `F2` shape rules on a raw fingerprint literal (`CO-R07`).
pub fn validate_fp_shape(fp: &str, config: &CoordinatesConfig) -> Result<(), CoordinateError> {
    fingerprints::check_shape(fp, config)
}

/// Checks `F5` forbidden file patterns and path escape rules before reading (`CO-R10`).
pub fn check_f5_forbidden_file(
    checkout_root: &Path,
    relative_path: &str,
) -> Result<(), CoordinateError> {
    fingerprints::checked_file(checkout_root, relative_path).map(|_| ())
}

/// Checks `F4` secret, long string literal, long digit run, and credential URL rules (`CO-R09`).
pub fn check_f4_source_line(
    fp: &str,
    source_line: &str,
    profile: Option<LanguageProfile>,
    config: &CoordinatesConfig,
) -> Result<(), CoordinateError> {
    let tree = profile.map(|profile| profiles::parse(profiles::grammar("", profile), source_line));
    fingerprints::check_source_line(fp, 0..source_line.len(), source_line, tree.as_ref(), config)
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
