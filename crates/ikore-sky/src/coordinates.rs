//! Coordinates, language profiles, `F1`–`F8` validation, and resolution contract (`CO-R01`–`CO-R16`, `E6`).

use std::{fs, path::Path, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::observatory::{
    ConstellationId, ObservatoryError, ObservatoryErrorCode, StarId, StarRevisionBase,
};

mod attempts;

pub use attempts::{FpAttemptRecord, discard_fp_attempts, export_fp_attempts, import_fp_attempts};
mod cache;
mod configuration;
mod fingerprints;
mod profiles;
mod publication;
mod resolution;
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

/// The primary Coordinate or a zero-based index in the Star's `also` list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoordinateSlot {
    Primary,
    Also(usize),
}

/// The exact Coordinate and resolved symbol confirmed by the person (`CO-R12`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolUpdateSelection {
    pub slot: CoordinateSlot,
    pub expected_resolved_symbol: Option<String>,
}

pub(crate) struct CoordinateSymbolMutation<'a> {
    pub(crate) slot: CoordinateSlot,
    pub(crate) before: &'a CoordinateSpec,
    pub(crate) symbol: Option<&'a str>,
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
    UnknownStar,
    ObservatoryIoError,
}

/// Structured Coordinate error with stable code and English message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinateError {
    pub code: CoordinateErrorCode,
    pub message: String,
}

pub(crate) fn error(code: CoordinateErrorCode) -> CoordinateError {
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
        Code::UnknownStar => "Unknown star reference.",
        Code::ObservatoryIoError => "The Observatory could not be read or written.",
    };
    CoordinateError {
        code,
        message: message.to_owned(),
    }
}

impl From<ObservatoryError> for CoordinateError {
    fn from(source: ObservatoryError) -> Self {
        let code = match source.code {
            ObservatoryErrorCode::UnknownStar | ObservatoryErrorCode::RetiredStar => {
                CoordinateErrorCode::UnknownStar
            }
            ObservatoryErrorCode::StarConflict => CoordinateErrorCode::StarConflict,
            ObservatoryErrorCode::StarSecret => CoordinateErrorCode::FpSecret,
            ObservatoryErrorCode::SanitizationFailed => CoordinateErrorCode::SanitizationFailed,
            ObservatoryErrorCode::ObservatoryIoError => CoordinateErrorCode::ObservatoryIoError,
            _ => CoordinateErrorCode::InvalidCoordinates,
        };
        error(code)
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
    let file = cache::SHARED.source(checkout_root, relative_path, Arc::from(source), config);
    let Analysis {
        symbols, report, ..
    } = &file.analysis;
    Ok((
        symbols
            .iter()
            .filter(|symbol| symbol.has_valid_range())
            .map(|symbol| symbol.public.clone())
            .collect(),
        report.clone(),
    ))
}

struct Analysis {
    symbols: Vec<profiles::Symbol>,
    report: ParseFallbackReport,
    tree: Option<tree_sitter::Tree>,
}

fn analyze(
    path: &str,
    source: &str,
    max_error_fraction: f64,
    version: &versions::Version,
) -> Analysis {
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
    let fallback = fraction > max_error_fraction;
    let symbols = if fallback {
        Vec::new()
    } else {
        profiles::language_symbols(path, profile, grammar, source, root)
    };
    let report = ParseFallbackReport {
        profile: Some(profile),
        detected_version: version.detected.clone(),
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
    cache_key: cache::SourceKey,
    source: Arc<str>,
    lines: Vec<std::ops::Range<usize>>,
    analysis: Analysis,
}

impl SourceFile {
    fn load(
        root: &Path,
        path: &str,
        config: &CoordinatesConfig,
    ) -> Result<Arc<Self>, CoordinateError> {
        let source = fingerprints::read_source(root, path)?;
        Ok(cache::SHARED.source(root, path, Arc::from(source), config))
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

/// The exact source revision used to validate a human edit. Rechecking it does
/// not parse the source or resolve a fingerprint.
pub(crate) struct EditCoordinateSource {
    path_error: Option<CoordinateError>,
    file: Result<Arc<SourceFile>, CoordinateError>,
    source_digest: Option<sha2::digest::Output<sha2::Sha256>>,
}

impl EditCoordinateSource {
    pub(crate) fn capture(root: &Path, path: &str, config: &CoordinatesConfig) -> Self {
        use sha2::Digest;
        let path_error = check_f5_forbidden_file(root, path).err();
        let file = match &path_error {
            Some(error) => Err(error.clone()),
            None => SourceFile::load(root, path, config),
        };
        let source_digest = file
            .as_ref()
            .ok()
            .map(|file| sha2::Sha256::digest(file.source.as_bytes()));
        Self {
            path_error,
            file,
            source_digest,
        }
    }

    pub(crate) fn matches(&self, root: &Path, path: &str) -> bool {
        use sha2::Digest;
        match (fingerprints::read_source(root, path), &self.file) {
            (Ok(current), Ok(_)) => {
                self.source_digest == Some(sha2::Sha256::digest(current.as_bytes()))
            }
            (Err(current), Err(before)) => current.code == before.code,
            _ => false,
        }
    }

    pub(crate) fn check_safety(
        &self,
        fp: &str,
        config: &CoordinatesConfig,
    ) -> Result<(), CoordinateError> {
        check_fingerprint_safety(fp)?;
        if let Ok(file) = &self.file {
            check_loaded_coordinate_safety(file, fp, config)?;
        }
        Ok(())
    }

    pub(crate) fn coordinate_state(
        &self,
        symbol: Option<&str>,
        fp: &str,
        config: &CoordinatesConfig,
        relocate: bool,
        allow_stale: bool,
    ) -> Result<CoordinateState, CoordinateError> {
        let evaluated = self.evaluate(symbol, fp, config, relocate, allow_stale);
        match evaluated {
            Err(error)
                if allow_stale
                    && !matches!(
                        error.code,
                        CoordinateErrorCode::FpSecret | CoordinateErrorCode::SanitizationFailed
                    ) =>
            {
                Ok(CoordinateState::Stale)
            }
            other => other,
        }
    }

    fn evaluate(
        &self,
        symbol: Option<&str>,
        fp: &str,
        config: &CoordinatesConfig,
        relocate: bool,
        allow_stale: bool,
    ) -> Result<CoordinateState, CoordinateError> {
        if let Some(error) = &self.path_error {
            return Err(error.clone());
        }
        validate_fp_shape(fp, config)?;
        let file = self.file.as_ref().map_err(Clone::clone)?;
        if !relocate {
            return resolution::validate(file, symbol, fp, config).map(|result| result.state);
        }
        let result = cache::SHARED.resolution(file, symbol, fp, config, || {
            resolution::resolve(file, symbol, fp, config)
        })?;
        if result.state == CoordinateState::Verified || allow_stale {
            return Ok(result.state);
        }
        Err(file
            .checked_occurrence(fp, 0..file.source.len(), config)
            .err()
            .unwrap_or_else(|| error(CoordinateErrorCode::FpNotFound)))
    }
}

pub(crate) fn is_windows_device(component: &str) -> bool {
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
        return Ok(resolution::pending());
    };
    check_f5_forbidden_file(checkout_root, path)?;
    validate_fp_shape(fp, config)?;
    let file = SourceFile::load(checkout_root, path, config)?;
    resolution::validate(&file, symbol.as_deref(), fp, config)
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
    checkout_root: &Path,
    spec: &CoordinateSpec,
    config: &CoordinatesConfig,
) -> Result<CoordinateResolution, CoordinateError> {
    let CoordinateSpec::Concrete { path, symbol, fp } = spec else {
        return Ok(resolution::pending());
    };
    validate_relative_path(path)?;
    let declared = symbol.as_deref();
    if check_f5_forbidden_file(checkout_root, path).is_err()
        || validate_fp_shape(fp, config).is_err()
    {
        return Ok(resolution::stale(declared));
    }
    match SourceFile::load(checkout_root, path, config) {
        Ok(file) => cache::SHARED.resolution(&file, declared, fp, config, || {
            resolution::resolve(&file, declared, fp, config)
        }),
        Err(err)
            if matches!(
                err.code,
                CoordinateErrorCode::FpNotFound | CoordinateErrorCode::FpForbiddenFile
            ) =>
        {
            Ok(resolution::stale(declared))
        }
        Err(err) => Err(err),
    }
}

pub(crate) fn validate_coordinate_source_safety(
    root: &Path,
    spec: &CoordinateSpec,
    config: &CoordinatesConfig,
) -> Result<(), CoordinateError> {
    let CoordinateSpec::Concrete { path, fp, .. } = spec else {
        return Ok(());
    };
    check_fingerprint_safety(fp)?;
    match SourceFile::load(root, path, config) {
        Ok(file) => check_loaded_coordinate_safety(&file, fp, config),
        Err(err)
            if matches!(
                err.code,
                CoordinateErrorCode::FpNotFound | CoordinateErrorCode::FpForbiddenFile
            ) =>
        {
            Ok(())
        }
        Err(err) => Err(err),
    }
}

fn check_fingerprint_safety(fp: &str) -> Result<(), CoordinateError> {
    let spans = ikore_text_policy::secret_redactor::detect_secret_spans(fp)
        .map_err(|_| error(CoordinateErrorCode::SanitizationFailed))?;
    if spans.is_empty() {
        Ok(())
    } else {
        Err(error(CoordinateErrorCode::FpSecret))
    }
}

fn check_loaded_coordinate_safety(
    file: &SourceFile,
    fp: &str,
    config: &CoordinatesConfig,
) -> Result<(), CoordinateError> {
    if fp.is_empty() {
        return Ok(());
    }
    for found in fingerprints::occurrences(&file.source, &file.lines, fp, 0..file.source.len()) {
        if let Err(err) = fingerprints::check_source_line(
            fp,
            file.lines[found.row].clone(),
            &file.source,
            file.analysis.tree.as_ref(),
            config,
        ) && matches!(
            err.code,
            CoordinateErrorCode::FpSecret | CoordinateErrorCode::SanitizationFailed
        ) {
            return Err(err);
        }
    }
    Ok(())
}

/// Applies the user-confirmed `"Apply symbol update"` action using `OF-R12` concurrency checks (`CO-R12`).
pub fn apply_symbol_update(
    checkout_root: &Path,
    constellation_path: &str,
    star_id: &StarId,
    expected_base: &StarRevisionBase,
) -> Result<StarRevisionBase, CoordinateError> {
    publication::apply(
        checkout_root,
        constellation_path,
        star_id,
        expected_base,
        None,
    )
}

/// Publishes only the selected Coordinate, and only if its confirmed resolved symbol still matches.
pub fn apply_selected_symbol_update(
    checkout_root: &Path,
    constellation_path: &str,
    star_id: &StarId,
    expected_base: &StarRevisionBase,
    selected: &SymbolUpdateSelection,
) -> Result<StarRevisionBase, CoordinateError> {
    publication::apply(
        checkout_root,
        constellation_path,
        star_id,
        expected_base,
        Some(selected),
    )
}

/// Tracks `F8` validation attempts for a proposal key and transitions to `quarantined` after the limit (`CO-R13`).
pub fn record_fp_validation_attempt(
    execution_id: &str,
    star_id: &StarId,
    proposal_key: &str,
    validation_result: Result<(), CoordinateError>,
    config: &CoordinatesConfig,
    sink: &mut dyn CoordinatesEventSink,
) -> FpAttemptOutcome {
    attempts::record(
        execution_id,
        star_id,
        proposal_key,
        validation_result,
        config,
        sink,
    )
}

/// Proposes an unambiguous replacement `fp` when the symbol still exists (`CO-R14`).
pub fn suggest_replacement_fp(
    checkout_root: &Path,
    relative_path: &str,
    symbol: &str,
    old_fp: &str,
    config: &CoordinatesConfig,
) -> Option<String> {
    let file = SourceFile::load(checkout_root, relative_path, config).ok()?;
    if old_fp.is_empty()
        || fingerprints::occurrences(&file.source, &file.lines, old_fp, 0..file.source.len())
            .next()
            .is_some()
    {
        return None;
    }
    resolution::suggest(&file, symbol, old_fp, config)
        .ok()
        .flatten()
}

/// Aggregates individual Coordinate states into the Star's effective state (`CO-R16`).
pub fn aggregate_star_state(
    is_tombstone: bool,
    is_quarantined: bool,
    coordinate_states: &[CoordinateState],
) -> StarState {
    if is_tombstone {
        return StarState::Tombstone;
    }
    if is_quarantined {
        return StarState::Quarantined;
    }
    for (coordinate, star) in [
        (CoordinateState::Stale, StarState::Stale),
        (CoordinateState::Unverified, StarState::Unverified),
        (CoordinateState::Pending, StarState::Pending),
    ] {
        if coordinate_states.contains(&coordinate) {
            return star;
        }
    }
    StarState::Verified
}

/// Resolves the same file across concurrent callers through the shared single-flight LRU cache (`E6`).
pub fn resolve_with_shared_cache(
    checkout_root: &Path,
    relative_path: &str,
    concurrent_callers: usize,
    cache_mb: usize,
) -> Result<CoordinatesCacheStats, CoordinateError> {
    cache::simulate_callers(checkout_root, relative_path, concurrent_callers, cache_mb)
}
