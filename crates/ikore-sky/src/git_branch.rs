//! Branch switching, Git arrival classification, merge conflicts, and publication trailers (`BS-R01`–`BS-R15`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::coordinates::StarState;
use crate::observatory::StarId;

/// Grouped branch listing for the active project header dropdown (`BS-R01`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchInventory {
    pub current_branch: String,
    pub local_branches: Vec<String>,
    pub remote_branches: Vec<String>,
    pub offers_new_branch: bool,
}

/// Dirty worktree choice presented during branch switching (`BS-R03`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirtyWorktreeAction {
    Commit,
    StashAndSwitch,
    Cancel,
}

/// Impact preview shown before confirming a branch switch (`BS-R02`, `BS-R03`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchSwitchPreview {
    pub source_branch: String,
    pub source_oid: String,
    pub target_branch: String,
    pub target_oid: String,
    pub dirty_worktree: bool,
    pub distinct_changed_files: usize,
    pub distinct_affected_stars: usize,
    pub summary_message: String,
}

/// Host collaborator controlling workspace file watchers during branch switches (`BS-R04`, `BS-R06`).
pub trait WatcherControl {
    fn pause_watchers(&mut self);
    fn resume_watchers(&mut self);
}

/// Host collaborator pausing an active pulsation on external Git HEAD changes (`BS-R06`).
pub trait PulsationControl {
    fn pause_active_pulsation(&mut self);
}

/// Host collaborator emitting user-visible branch notifications (`BS-R06`).
pub trait BranchNotifier {
    fn notify(&mut self, message: &str);
}

/// Result of executing a controlled branch switch (`BS-R04`, `BS-R05`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchSwitchOutcome {
    pub target_branch: String,
    pub head_oid: String,
    pub invalidated_paths: Vec<String>,
    pub preserved_paths: Vec<String>,
    pub renamed_paths: Vec<(String, String)>,
    pub reanchored_stars: usize,
    pub needs_repair_stars: usize,
    pub stash_ref: Option<String>,
    pub notice_message: String,
}

/// Result of detecting and reconciling an external HEAD or branch switch (`BS-R06`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalHeadChangeOutcome {
    pub new_branch: String,
    pub new_oid: String,
    pub diff_paths: Vec<String>,
}

/// Origin classification priority (`BS-R08`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeOriginClass {
    MergeConflict,
    LocalHostPublication,
    GitCommitArrival,
    LocalHumanEdit,
}

/// Imported Git commit report with author, declared trailers, and quarantined Stars (`BS-R09`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitImportReport {
    pub git_author: String,
    pub declared_publication_ids: Vec<String>,
    pub accepted_stars: Vec<StarId>,
    pub quarantined_stars: Vec<StarId>,
    pub notice_message: Option<String>,
}

/// Conflict resolution side chosen by the user (`BS-R10`, `BS-R15`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictSide {
    Ours,
    Theirs,
}

/// Runtime state of a Star read from Sky's state store (`BS-R09`, `BS-R11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarRuntimeStatus {
    pub star_id: StarId,
    pub state: StarState,
    pub human_attempt_count: u32,
}

/// Isolation status of a Constellation note (`BS-R10`, `BS-R15`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConstellationIsolationStatus {
    Searchable,
    IsolatedConflict,
}

/// Runtime status of a Constellation note read from Sky's state store (`BS-R10`, `BS-R15`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstellationRuntimeStatus {
    pub constellation_path: String,
    pub status: ConstellationIsolationStatus,
}

/// View of a Constellation or per-Star metadata merge conflict (`BS-R10`, `BS-R15`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeConflictResolutionOutcome {
    pub isolated_stars: Vec<StarId>,
    pub remaining_searchable_stars: Vec<StarId>,
    pub star_states: Vec<(StarId, StarState)>,
}

/// Resolution plan for duplicate Star IDs (`BS-R11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateIdOutcome {
    pub kept_path: String,
    pub quarantined_path: String,
    pub proposed_new_id: Option<StarId>,
    pub error_code: BranchSwitchErrorCode,
}

/// Local receipt recorded on agent Star publication (`BS-R14`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicationReceipt {
    pub publication_id: String,
    pub project_id: String,
    pub branch_ref: String,
    pub base_oid: String,
    pub path_blobs: Vec<(String, Option<String>)>,
}

/// Error codes for branch switching and Git arrival (`BS-R01`–`BS-R15`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchSwitchErrorCode {
    InvalidBranch,
    PulsationRunning,
    SwitchContextChanged,
    SwitchFailed,
    MergeConflict,
    DuplicateStarId,
    UnsupportedObservatoryFormat,
    IndexUnavailable,
    StarMetadataConflict,
}

/// Structured branch switching / Git error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchSwitchError {
    pub code: BranchSwitchErrorCode,
    pub message: String,
}

/// Lists local and remote branches in separate groups for the project header (`BS-R01`).
pub fn list_branches_grouped(_repo_root: &Path) -> Result<BranchInventory, BranchSwitchError> {
    todo!("sky:4g")
}

/// Validates a new branch name against Git ref rules and target collision (`BS-R01`).
pub fn validate_new_branch_name(
    _repo_root: &Path,
    _name: &str,
    _existing_branches: &[String],
) -> Result<(), BranchSwitchError> {
    todo!("sky:4g")
}

/// Checks switch preconditions and counts distinct affected files and Stars (`BS-R02`).
pub fn prepare_branch_switch(
    _repo_root: &Path,
    _target_branch: &str,
    _pulsation_active: bool,
) -> Result<BranchSwitchPreview, BranchSwitchError> {
    todo!("sky:4g")
}

/// Executes a confirmed branch switch, handling dirty worktree action, watchers, and selective invalidation (`BS-R03`–`BS-R05`).
pub fn execute_branch_switch(
    _repo_root: &Path,
    _preview: &BranchSwitchPreview,
    _dirty_action: Option<DirtyWorktreeAction>,
    _checkout_changed_since_preview: bool,
    _watchers: &mut dyn WatcherControl,
) -> Result<BranchSwitchOutcome, BranchSwitchError> {
    todo!("sky:4g")
}

/// Input parameters describing an observed external Git HEAD or branch change (`BS-R06`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalHeadChangeInput {
    pub old_branch: String,
    pub old_oid: String,
    pub new_branch: String,
    pub new_oid: String,
    pub pulsation_active: bool,
}

/// Reconciles an external HEAD or symbolic ref change (including same-OID branch switch, `BS-R06`).
pub fn handle_external_head_change(
    _repo_root: &Path,
    _input: &ExternalHeadChangeInput,
    _watchers: &mut dyn WatcherControl,
    _pulsation: &mut dyn PulsationControl,
    _notifier: &mut dyn BranchNotifier,
) -> Result<ExternalHeadChangeOutcome, BranchSwitchError> {
    todo!("sky:4g")
}

/// Reads the persisted runtime quarantine state and human-attempt counter for a Star (`BS-R09`, `BS-R11`).
pub fn read_star_runtime_state(
    _repo_root: &Path,
    _star_id: &StarId,
) -> Result<StarRuntimeStatus, BranchSwitchError> {
    todo!("sky:4g")
}

/// Reads the persisted isolation status (`Searchable` vs `IsolatedConflict`) of a Constellation (`BS-R10`, `BS-R15`).
pub fn read_constellation_runtime_state(
    _repo_root: &Path,
    _constellation_path: &str,
) -> Result<ConstellationRuntimeStatus, BranchSwitchError> {
    todo!("sky:4g")
}

/// Checks whether a pending `stale`/`quarantined` repair is eligible on the active branch (`BS-R07`).
pub fn is_pending_repair_eligible(
    _pending_project_id: &str,
    _pending_branch: &str,
    _active_project_id: &str,
    _active_branch: &str,
) -> bool {
    todo!("sky:4g")
}

/// Classifies a change origin before counting human attempts (`BS-R08`).
pub fn classify_change_origin(
    _has_merge_conflict: bool,
    _matches_local_publication_receipt: bool,
    _explained_by_head_diff: bool,
) -> ChangeOriginClass {
    todo!("sky:4g")
}

/// Imports a Git commit, parsing author and `Ikore-Publication` trailers without bypassing validation (`BS-R09`).
pub fn import_git_commit(
    _repo_root: &Path,
    _commit_author: &str,
    _commit_message: &str,
    _changed_paths: &[String],
) -> Result<GitImportReport, BranchSwitchError> {
    todo!("sky:4g")
}

/// Resolves a textual merge conflict in a Constellation note (`BS-R10`).
pub fn resolve_constellation_merge_conflict(
    _repo_root: &Path,
    _constellation_path: &str,
    _choices: &[(StarId, ConflictSide)],
) -> Result<MergeConflictResolutionOutcome, BranchSwitchError> {
    todo!("sky:4g")
}

/// Detects and isolates a duplicate Star ID in `repo_root` while honoring tombstones on disk (`BS-R11`).
pub fn resolve_duplicate_star_id(
    _repo_root: &Path,
    _star_id: &StarId,
    _occurrences: &[(String, usize)],
    _previously_accepted_path: Option<&str>,
) -> Result<DuplicateIdOutcome, BranchSwitchError> {
    todo!("sky:4g")
}

/// Validates `observatory/sky.toml` `format_version` before interpreting Stars (`BS-R12`).
pub fn check_manifest_format_version(
    _repo_root: &Path,
    _supported_version: u32,
) -> Result<Option<u32>, BranchSwitchError> {
    todo!("sky:4g")
}

/// Reconciles persisted index generation against observed branch/HEAD after an interruption (`BS-R13`).
pub fn recover_index_after_interruption(
    _persisted_branch: &str,
    _persisted_head: &str,
    _observed_branch: &str,
    _observed_head: &str,
    _diff_base_readable: bool,
    _rebuild_complete: bool,
) -> Result<(), BranchSwitchError> {
    todo!("sky:4g")
}

/// Formats the exact single-line `"Copy publication trailer"` value for external Git clients (`BS-R14`).
pub fn format_publication_trailer(_publication_id: &str) -> String {
    todo!("sky:4g")
}

/// Appends qualified `Ikore-Publication: <id>` trailers to a commit group's message (`BS-R14`).
pub fn append_publication_trailers(
    _commit_message: &str,
    _group_tree_blobs: &[(String, Option<String>)],
    _group_changed_paths: &[String],
    _candidate_receipts: &[PublicationReceipt],
    _already_in_history_ids: &[String],
) -> String {
    todo!("sky:4g")
}

/// Resolves a conflict isolated to `observatory/.sky/stars/<id>.md` preserving callout + metadata coherence (`BS-R15`).
pub fn resolve_star_metadata_conflict(
    _repo_root: &Path,
    _star_id: &StarId,
    _chosen_side: ConflictSide,
    _callout_matches_chosen_metadata: bool,
) -> Result<MergeConflictResolutionOutcome, BranchSwitchError> {
    todo!("sky:4g")
}
