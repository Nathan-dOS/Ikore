//! Observatory human edits contract (`HE-R01`–`HE-R13`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::coordinates::StarState;
use crate::index::EmbeddingProvider;
use crate::observatory::{SectionRevisionBase, StarId, StarRevisionBase};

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
    todo!("sky:4a")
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
    _same_head: bool,
    _matches_host_receipt: bool,
    _already_seen_hash: bool,
    _has_conflict_markers: bool,
) -> LocalRevisionClassification {
    todo!("sky:4a")
}

/// Evaluates the quiet grace period or immediate flush on switching to another file (`HE-R02`).
pub fn evaluate_grace_period(
    _last_edit_at_seconds: u64,
    _now_seconds: u64,
    _switched_to_other_file: bool,
    _config: &HumanEditsConfig,
) -> GracePeriodDecision {
    todo!("sky:4a")
}

/// Validates and processes a human edit to a Constellation, isolating only invalid Stars and invoking `embedder` only for modified Stars (`HE-R03`, `HE-R04`, `HE-R08`, `HE-R09`, `HE-R13`).
pub fn process_human_edit(
    _checkout_root: &Path,
    _constellation_path: &str,
    _previous_distinct_failures: u32,
    _config: &HumanEditsConfig,
    _embedder: &mut dyn EmbeddingProvider,
) -> Result<HumanEditOutcome, HumanEditError> {
    todo!("sky:4a")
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
    _star_id: &StarId,
    _last_valid_markdown: &str,
    _edited_markdown: &str,
    _error_code: HumanEditErrorCode,
) -> Result<CompanionFixContext, HumanEditError> {
    todo!("sky:4a")
}

/// Applies a Companion suggestion only on explicit human `Apply`, checking current revision (`HE-R06`, `HE-R11`).
pub fn apply_companion_fix(
    _checkout_root: &Path,
    _constellation_path: &str,
    _star_id: &StarId,
    _expected_edit_hash: &str,
    _current_edit_hash: &str,
    _proposed_markdown: &str,
) -> Result<StarRevisionBase, HumanEditError> {
    todo!("sky:4a")
}

/// Reverts an invalid Star preserving safe English edits in `## Human notes` and writing the
/// out-of-Git local copy under `local_preservation_dir`, or blocks preservation (`HE-R07`, `HE-R10`, `HE-R11`).
pub fn revert_human_edit(
    _checkout_root: &Path,
    _local_preservation_dir: &Path,
    _constellation_path: &str,
    _star_id: &StarId,
    _incident_revision_hash: &str,
    _valid_base_available: bool,
) -> Result<RevertOutcome, HumanEditError> {
    todo!("sky:4a")
}

/// Reconciles pending unresolved human edits before a pulsation touches the same Constellation (`HE-R08`, `HE-R10`).
pub fn reconcile_before_pulsation(
    _checkout_root: &Path,
    _constellation_path: &str,
    _pulsation_uses_constellation: bool,
) -> Result<Option<RevertOutcome>, HumanEditError> {
    todo!("sky:4a")
}
