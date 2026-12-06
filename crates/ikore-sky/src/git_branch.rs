//! Branch switching, Git arrival classification, merge conflicts, and publication trailers (`BS-R01`–`BS-R15`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::coordinates::StarState;
use crate::observatory::StarId;

mod arrival;
mod conflicts;
mod context;
mod git_runner;
mod pure;
#[cfg(test)]
mod pure_tests;
mod switch;

pub use arrival::{
    BASE_CHANGED_PAUSE_MESSAGE, BASE_CHANGED_PAUSE_REASON, ExternalHeadChangeExecutionResult,
    GIT_ARRIVAL_QUARANTINE_NOTICE, GitArrivalCommitMeta, HEAD_WATCHER_FIRST_BATCH_MS,
    HEAD_WATCHER_NEXT_BATCH_MS, HEAD_WATCHER_OVERFLOW_LIMIT, HeadEventBatch, HeadEventBatcher,
    HeadWatchTargets, collect_git_arrival_commits, compute_head_watch_targets,
    handle_external_head_change_with, import_git_commit_with, read_star_runtime_state_with,
};
pub use conflicts::{
    ConflictResolutionExecutionResult, DUPLICATE_STAR_ID_MESSAGE, MERGE_CONFLICT_MESSAGE,
    MetadataConflictSide, STAR_METADATA_CONFLICT_MESSAGE, StarConflictSides,
    StarMetadataConflictView, apply_approved_duplicate_star_id_with, propose_unused_star_id,
    read_constellation_conflict_sides_with, read_constellation_runtime_state_with,
    read_star_metadata_conflict_sides_with, resolve_constellation_merge_conflict_with,
    resolve_duplicate_star_id_with, resolve_star_metadata_conflict_with,
};

pub use context::{
    CheckoutExecutionActivity, DEFAULT_KEEP_GENERATIONS_PER_BRANCH, SkyGitHostContext,
};
pub use git_runner::{
    ConflictStages, GitCommandOutput, GitDirectories, GitRevisionObject, GitRunner,
    NameStatusEntry, SystemGit, diff_name_status, hash_object_with_filters, is_commit_ancestor,
    is_object_readable, list_publication_trailers_in_history, list_tree_blobs,
    read_conflict_stages, read_git_objects_batch, read_revision_file, read_unmerged_paths,
    resolve_git_binary_in_path, resolve_git_directories,
};
pub use pure::{
    InterruptionRecoveryPlan, PUBLICATION_TRAILER_KEY, check_observatory_manifest_format_version,
    is_valid_publication_id, issue_publication_id, parse_publication_trailers,
    plan_interruption_recovery, qualifying_publication_ids, validate_new_branch_name_with,
};
pub use switch::{
    BranchSwitchExecutionResult, CheckoutStatusSnapshot, EXECUTION_HOLDS_FILES_MESSAGE,
    PULSATION_RUNNING_MESSAGE, SWITCH_CONTEXT_CHANGED_MESSAGE, SWITCH_FAILED_MESSAGE,
    compute_checkout_status_snapshot, execute_branch_switch_with, list_branches_grouped_with,
    prepare_branch_switch_with, read_current_branch_name, read_head_oid,
};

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

/// Impact preview shown before confirming a branch switch (`BS-R02`, `BS-R03`, `4-Q74`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchSwitchPreview {
    pub source_branch: String,
    pub source_oid: String,
    pub target_branch: String,
    pub target_oid: String,
    pub dirty_worktree: bool,
    pub checkout_fingerprint: String,
    pub stash_allowed: bool,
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
    ExecutionHoldsFiles,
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
pub fn list_branches_grouped(repo_root: &Path) -> Result<BranchInventory, BranchSwitchError> {
    list_branches_grouped_with(&SystemGit, repo_root)
}

/// Validates a new branch name against Git ref rules and target collision (`BS-R01`).
pub fn validate_new_branch_name(
    repo_root: &Path,
    name: &str,
    existing_branches: &[String],
) -> Result<(), BranchSwitchError> {
    validate_new_branch_name_with(&SystemGit, repo_root, name, existing_branches)
}

/// Checks switch preconditions and counts distinct affected files and Stars (`BS-R02`).
pub fn prepare_branch_switch(
    repo_root: &Path,
    target_branch: &str,
    pulsation_active: bool,
) -> Result<BranchSwitchPreview, BranchSwitchError> {
    context::with_wrapper_context(repo_root, |ctx| {
        prepare_branch_switch_with(
            ctx,
            target_branch,
            CheckoutExecutionActivity::from_pulsation_active(pulsation_active),
        )
    })
}

/// Executes a confirmed branch switch, handling dirty worktree action, watchers, and selective invalidation (`BS-R03`–`BS-R05`).
pub fn execute_branch_switch(
    repo_root: &Path,
    preview: &BranchSwitchPreview,
    dirty_action: Option<DirtyWorktreeAction>,
    watchers: &mut dyn WatcherControl,
) -> Result<BranchSwitchOutcome, BranchSwitchError> {
    context::with_wrapper_context(repo_root, |ctx| {
        let result = execute_branch_switch_with(
            ctx,
            preview,
            dirty_action,
            CheckoutExecutionActivity::default(),
            watchers,
            Vec::new,
        )?;
        let _ = crate::index::prune_retired_generations(
            ctx.index,
            &result.outcome.target_branch,
            ctx.keep_generations_per_branch,
            ctx.pinned_generations,
        );
        Ok(result.outcome)
    })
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
    repo_root: &Path,
    input: &ExternalHeadChangeInput,
    watchers: &mut dyn WatcherControl,
    pulsation: &mut dyn PulsationControl,
    notifier: &mut dyn BranchNotifier,
) -> Result<ExternalHeadChangeOutcome, BranchSwitchError> {
    context::with_wrapper_context(repo_root, |ctx| {
        let result = handle_external_head_change_with(
            ctx,
            input,
            CheckoutExecutionActivity::from_pulsation_active(input.pulsation_active),
            watchers,
            pulsation,
            notifier,
        )?;
        let _ = crate::index::prune_retired_generations(
            ctx.index,
            &result.outcome.new_branch,
            ctx.keep_generations_per_branch,
            ctx.pinned_generations,
        );
        Ok(result.outcome)
    })
}

/// Reads the persisted runtime quarantine state and human-attempt counter for a Star (`BS-R09`, `BS-R11`).
pub fn read_star_runtime_state(
    repo_root: &Path,
    star_id: &StarId,
) -> Result<StarRuntimeStatus, BranchSwitchError> {
    context::with_wrapper_context(repo_root, |ctx| read_star_runtime_state_with(ctx, star_id))
}

/// Reads the persisted isolation status (`Searchable` vs `IsolatedConflict`) of a Constellation (`BS-R10`, `BS-R15`).
pub fn read_constellation_runtime_state(
    repo_root: &Path,
    constellation_path: &str,
) -> Result<ConstellationRuntimeStatus, BranchSwitchError> {
    context::with_wrapper_context(repo_root, |ctx| {
        read_constellation_runtime_state_with(ctx, constellation_path)
    })
}

/// Checks whether a pending `stale`/`quarantined` repair is eligible on the active branch (`BS-R07`).
pub fn is_pending_repair_eligible(
    pending_project_id: &str,
    pending_branch: &str,
    active_project_id: &str,
    active_branch: &str,
) -> bool {
    pure::is_pending_repair_eligible_impl(
        pending_project_id,
        pending_branch,
        active_project_id,
        active_branch,
    )
}

/// Classifies a change origin before counting human attempts (`BS-R08`).
pub fn classify_change_origin(
    has_merge_conflict: bool,
    matches_local_publication_receipt: bool,
    explained_by_head_diff: bool,
) -> ChangeOriginClass {
    pure::classify_change_origin_impl(
        has_merge_conflict,
        matches_local_publication_receipt,
        explained_by_head_diff,
    )
}

/// Imports a Git commit, parsing author and `Ikore-Publication` trailers without bypassing validation (`BS-R09`).
pub fn import_git_commit(
    repo_root: &Path,
    commit_author: &str,
    commit_message: &str,
    changed_paths: &[String],
) -> Result<GitImportReport, BranchSwitchError> {
    context::with_wrapper_context(repo_root, |ctx| {
        let (report, _) =
            import_git_commit_with(ctx, commit_author, commit_message, changed_paths)?;
        Ok(report)
    })
}

/// Resolves a textual merge conflict in a Constellation note (`BS-R10`).
pub fn resolve_constellation_merge_conflict(
    repo_root: &Path,
    constellation_path: &str,
    choices: &[(StarId, ConflictSide)],
) -> Result<MergeConflictResolutionOutcome, BranchSwitchError> {
    context::with_wrapper_context(repo_root, |ctx| {
        let result = resolve_constellation_merge_conflict_with(ctx, constellation_path, choices)?;
        Ok(result.outcome)
    })
}

/// Detects and isolates a duplicate Star ID in `repo_root` while honoring tombstones on disk (`BS-R11`).
pub fn resolve_duplicate_star_id(
    repo_root: &Path,
    star_id: &StarId,
    occurrences: &[(String, usize)],
    previously_accepted_path: Option<&str>,
) -> Result<DuplicateIdOutcome, BranchSwitchError> {
    context::with_wrapper_context(repo_root, |ctx| {
        let (outcome, _) =
            resolve_duplicate_star_id_with(ctx, star_id, occurrences, previously_accepted_path)?;
        Ok(outcome)
    })
}

/// Validates `observatory/sky.toml` `format_version` before interpreting Stars (`BS-R12`).
pub fn check_manifest_format_version(
    repo_root: &Path,
    supported_version: u32,
) -> Result<Option<u32>, BranchSwitchError> {
    pure::check_manifest_format_version_impl(repo_root, supported_version)
}

/// Reconciles persisted index generation against observed branch/HEAD after an interruption (`BS-R13`).
pub fn recover_index_after_interruption(
    persisted_branch: &str,
    persisted_head: &str,
    observed_branch: &str,
    observed_head: &str,
    diff_base_readable: bool,
    rebuild_complete: bool,
) -> Result<(), BranchSwitchError> {
    pure::recover_index_after_interruption_impl(
        persisted_branch,
        persisted_head,
        observed_branch,
        observed_head,
        diff_base_readable,
        rebuild_complete,
    )
}

/// Formats the exact single-line `"Copy publication trailer"` value for external Git clients (`BS-R14`).
pub fn format_publication_trailer(publication_id: &str) -> String {
    pure::format_publication_trailer_impl(publication_id)
}

/// Appends qualified `Ikore-Publication: <id>` trailers to a commit group's message (`BS-R14`).
pub fn append_publication_trailers(
    commit_message: &str,
    group_tree_blobs: &[(String, Option<String>)],
    group_changed_paths: &[String],
    candidate_receipts: &[PublicationReceipt],
    already_in_history_ids: &[String],
) -> String {
    pure::append_publication_trailers_impl(
        commit_message,
        group_tree_blobs,
        group_changed_paths,
        candidate_receipts,
        already_in_history_ids,
    )
}

/// Resolves a conflict isolated to `observatory/.sky/stars/<id>.md` preserving callout + metadata coherence (`BS-R15`).
pub fn resolve_star_metadata_conflict(
    repo_root: &Path,
    star_id: &StarId,
    chosen_side: ConflictSide,
) -> Result<MergeConflictResolutionOutcome, BranchSwitchError> {
    context::with_wrapper_context(repo_root, |ctx| {
        let result = resolve_star_metadata_conflict_with(ctx, star_id, chosen_side)?;
        Ok(result.outcome)
    })
}
