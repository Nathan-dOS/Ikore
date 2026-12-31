//! UI-facing Sky facade exposed through [`AppCore`] (`4-Q98`–`4-Q103`).
//!
//! This module keeps `ikore-ui` strictly decoupled from `rusqlite` and internal `sky_host`
//! types (`4-Q103`): every surface renders DTOs from here and invokes [`AppCore`] actions without
//! embedding Sky business logic in the UI.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use ikore_sky::coordinates::{
    CoordinateSlot, StarState, SymbolUpdateSelection, apply_selected_symbol_update,
};
use ikore_sky::git_branch::{
    BranchSwitchError, BranchSwitchErrorCode, BranchSwitchPreview, ConflictSide,
    DirtyWorktreeAction, EXECUTION_HOLDS_FILES_MESSAGE, GitRunner, MetadataConflictSide,
    WatcherControl, propose_unused_star_id, read_current_branch_name, read_head_oid,
    read_unmerged_paths,
};
use ikore_sky::human_edits::{
    EditorLifecycleEvent, EditorLifecycleObserver, FIRST_TIME_STAR_ORIENTATION_CARD,
    HumanEditActionButton, HumanEditError, INITIAL_ENGLISH_NOTICE, open_observatory_editor_session,
};
use ikore_sky::index::{
    active_branch_generations, active_generation_for_branch, contains_git_conflict_markers,
    list_git_import_reports, open_sky_index, read_generation_rows, read_quarantined_stars,
    sky_index_artifact_paths,
};
use ikore_sky::observatory::{
    ConstellationType, JournalReviewAction, ObservatoryError, ObservatoryErrorCode,
    RecoveryTargetDiskState, StarAuthor, StarId, StarKind, StarMetadataRecord, StarRevisionBase,
    list_blocked_recovery_journals, list_constellation_star_callout_ids,
    resolve_blocked_recovery_journal,
};
use ikore_sky::search::coverage_report_for_generation;
use ikore_sky::tools::PATH_C_WARNING;
#[cfg(test)]
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::app_core::AppCore;
use crate::sky_host::app::sky_app;
use crate::sky_host::git_state::{
    SKY_FLAG_OBSERVATORY_ENGLISH_NOTICE_SEEN, claim_sky_ui_flag_once, dismiss_sky_git_import,
    has_sky_ui_flag, load_dismissed_sky_git_imports, load_unbound_publication_receipts,
};
use crate::sky_host::human_edit_watcher::current_checkout_identity;
use crate::terminals::CliBackend;

/// Discrete fixed guidance text shown once in the Sky section of Vault (`4-Q98`).
pub const SKY_COVERAGE_GUIDANCE: &str = "The more charted, the better Ikore works.";

/// Fixed status label shown while an asynchronous project-open rebuild runs (`5-Q12` (5)).
pub const SKY_INDEXING_LABEL: &str = "Sky: indexing";

/// Exact fixed upfront English instruction (`HE-R12`, `4-Q96`, `4-Q100`).
pub const SKY_INITIAL_ENGLISH_NOTICE: &str = INITIAL_ENGLISH_NOTICE;

/// First-time orientation card explaining how a Star works (`HE-R05`, `4-Q96`).
pub const SKY_FIRST_TIME_ORIENTATION_CARD: &str = FIRST_TIME_STAR_ORIENTATION_CARD;

/// Fixed Path C warning shown in pipeline editor and execution console (`4-Q102`).
pub const SKY_PATH_C_WARNING: &str = PATH_C_WARNING;

/// Fixed message shown when `[Stash and switch]` is disabled (`4-Q101`, `BS-R03`).
pub const SKY_EXECUTION_HOLDS_FILES_MESSAGE: &str = EXECUTION_HOLDS_FILES_MESSAGE;

/// Fixed message shown when a Companion fix reply contains no fenced Star callout (`4-Q110`).
pub const SKY_COMPANION_NO_STAR_MESSAGE: &str = "The Companion reply has no Star to apply.";

fn markdown_backtick_fence(content: &str) -> String {
    let mut max_run = 0usize;
    let mut current = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            current += 1;
            max_run = max_run.max(current);
        } else {
            current = 0;
        }
    }
    "`".repeat(max_run.max(2) + 1)
}

fn push_fenced_markdown(out: &mut String, label: &str, body: &str) {
    let fence = markdown_backtick_fence(body);
    let trimmed = body.trim_end_matches(['\r', '\n']);
    out.push_str(&format!(
        "\n{label}:\n{fence}markdown\n{trimmed}\n{fence}\n"
    ));
}

/// Builds the sanitized user message sent to Companion for `[Fix with Companion]` (`HE-R06`, `4-Q110`).
///
/// - Returns `None` when `ctx.send_blocked_for_secret` is `true` so nothing is ever sent.
/// - When `ctx.rule_reminder_only` is `true` (e.g. non-English draft), includes ONLY the English
///   rule and the last valid Star version — never the edited draft.
/// - Otherwise includes the English rule, sanitized diagnostic, last valid Star version, and
///   sanitized edit, requesting a single fenced Markdown block containing ONLY the fixed Star callout.
pub fn build_companion_fix_message(ctx: &SkyCompanionFixView) -> Option<String> {
    if ctx.send_blocked_for_secret {
        return None;
    }
    let mut message = format!(
        "Fix Sky Star `{}` in `{}`.\nRule: {}\n",
        ctx.star_id, ctx.constellation_path, SKY_INITIAL_ENGLISH_NOTICE
    );
    if !ctx.rule_reminder_only {
        let diag = ctx.diagnostic.trim();
        if !diag.is_empty() {
            message.push_str(&format!("Diagnostic: {diag}\n"));
        }
    }
    if !ctx.last_valid_markdown.trim().is_empty() {
        push_fenced_markdown(
            &mut message,
            "Last valid Star version",
            &ctx.last_valid_markdown,
        );
    }
    if !ctx.rule_reminder_only
        && let Some(ref sanitized) = ctx.sanitized_edit
        && !sanitized.trim().is_empty()
    {
        push_fenced_markdown(&mut message, "Sanitized human edit", sanitized);
    }
    message.push_str(&format!(
        "\nReply with a single fenced Markdown block containing ONLY the fixed Star callout (`> [!star] {} ...`), preserving the human's information. Do not edit files directly.",
        ctx.star_id
    ));
    Some(message)
}

fn strip_up_to_three_spaces(line: &str) -> &str {
    let mut rest = line;
    for _ in 0..3 {
        if let Some(next) = rest.strip_prefix(' ') {
            rest = next;
        } else {
            break;
        }
    }
    rest
}

fn parse_fence_open(line: &str) -> Option<(char, usize)> {
    let trimmed = strip_up_to_three_spaces(line);
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let info = &trimmed[count..];
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_fence_close(line: &str, fence_char: char, open_len: usize) -> bool {
    let trimmed = strip_up_to_three_spaces(line);
    let count = trimmed.chars().take_while(|&c| c == fence_char).count();
    count >= open_len && trimmed[count..].chars().all(|c| c == ' ' || c == '\t')
}

fn line_declares_star_id(line: &str, star_id: &str) -> bool {
    let trimmed = line.trim_start();
    let Some(after_gt) = trimmed.strip_prefix('>') else {
        return false;
    };
    let after_space = after_gt.strip_prefix(' ').unwrap_or(after_gt);
    let Some(after_tag) = after_space.strip_prefix("[!star]") else {
        return false;
    };
    let rest = after_tag.trim_start();
    if rest.len() == after_tag.len() {
        return false;
    }
    let Some(after_id) = rest.strip_prefix(star_id) else {
        return false;
    };
    matches!(after_id.chars().next(), None | Some('·'))
        || after_id.chars().next().is_some_and(char::is_whitespace)
}

/// Extracts the proposed Star callout from a Companion reply (`HE-R06`, `4-Q110`).
///
/// Scans all closed Markdown fenced code blocks (`` ``` `` or `~~~`, any length >= 3) and returns
/// the trimmed body of the **last** block containing a `> [!star] <star_id>` header line.
pub fn extract_companion_star_proposal(reply: &str, star_id: &str) -> Option<String> {
    let target_id = star_id.trim();
    if target_id.is_empty() {
        return None;
    }
    let mut open: Option<(char, usize, Vec<&str>)> = None;
    let mut last_match: Option<String> = None;

    for raw_line in reply.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some((fence_char, open_len, ref mut body_lines)) = open {
            if is_fence_close(line, fence_char, open_len) {
                if body_lines
                    .iter()
                    .any(|candidate| line_declares_star_id(candidate, target_id))
                {
                    let body = body_lines.join("\n").trim().to_owned();
                    if !body.is_empty() {
                        last_match = Some(body);
                    }
                }
                open = None;
            } else {
                body_lines.push(line);
            }
        } else if let Some((fence_char, open_len)) = parse_fence_open(line) {
            open = Some((fence_char, open_len, Vec::new()));
        }
    }

    last_match
}

/// Returns whether a CLI backend at `version` supports Sky MCP (`4-Q102`, `4-Q105`).
pub fn sky_cli_supports_mcp(backend: CliBackend, version: Option<&str>) -> bool {
    ikore_terminal::terminals::sky_mcp::sky_mcp_support(backend, version)
}

/// UI-facing editor lifecycle events produced by [`sky_open_observatory_editor_session`] (`HE-R12`, `4-Q100`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkyEditorLifecycleEvent {
    NoticeShown(String),
    EditStarted(String),
}

/// Invokes the frozen `open_observatory_editor_session` lifecycle function (`HE-R12`, `4-Q100`)
/// and returns the emitted events in exact order.
pub fn sky_open_observatory_editor_session(
    constellation_path: &str,
    first_edit_for_user: bool,
) -> Vec<SkyEditorLifecycleEvent> {
    struct Collector(Vec<SkyEditorLifecycleEvent>);
    impl EditorLifecycleObserver for Collector {
        fn on_event(&mut self, event: EditorLifecycleEvent) {
            match event {
                EditorLifecycleEvent::NoticeShown(text) => {
                    self.0.push(SkyEditorLifecycleEvent::NoticeShown(text));
                }
                EditorLifecycleEvent::EditStarted(path) => {
                    self.0.push(SkyEditorLifecycleEvent::EditStarted(path));
                }
            }
        }
    }
    let mut collector = Collector(Vec::new());
    open_observatory_editor_session(constellation_path, first_edit_for_user, &mut collector);
    collector.0
}

/// Typed UI command error returned by [`AppCore`] Sky operations (`4-Q103`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkyUiError {
    pub code: String,
    pub message: String,
}

impl SkyUiError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn is_code(&self, expected: &str) -> bool {
        self.code == expected
    }
}

impl std::fmt::Display for SkyUiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SkyUiError {}

fn map_branch_error(err: BranchSwitchError) -> SkyUiError {
    let code = match err.code {
        BranchSwitchErrorCode::InvalidBranch => "invalid_branch",
        BranchSwitchErrorCode::PulsationRunning => "pulsation_running",
        BranchSwitchErrorCode::ExecutionHoldsFiles => "execution_holds_files",
        BranchSwitchErrorCode::SwitchContextChanged => "switch_context_changed",
        BranchSwitchErrorCode::MergeConflict => "merge_conflict",
        BranchSwitchErrorCode::StarMetadataConflict => "star_metadata_conflict",
        BranchSwitchErrorCode::DuplicateStarId => "duplicate_star_id",
        BranchSwitchErrorCode::UnsupportedObservatoryFormat => "unsupported_observatory_format",
        BranchSwitchErrorCode::SwitchFailed => "switch_failed",
        BranchSwitchErrorCode::IndexUnavailable => "index_unavailable",
    };
    SkyUiError::new(code, err.message)
}

fn map_human_edit_error(err: HumanEditError) -> SkyUiError {
    SkyUiError::new(err.code.as_str(), err.message)
}

fn map_observatory_error(err: ObservatoryError) -> SkyUiError {
    let code = match err.code {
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
    };
    SkyUiError::new(code, err.message)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyStarState {
    Verified,
    Pending,
    Unverified,
    Stale,
    Quarantined,
}

impl SkyStarState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Pending => "pending",
            Self::Unverified => "unverified",
            Self::Stale => "stale",
            Self::Quarantined => "quarantined",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkyCoverageView {
    /// `None` when there is no denominator: UI must omit the coverage line completely (`4-Q98`, `4d`).
    pub overall_fraction: Option<f64>,
    /// `"Sky: N% charted"` when a denominator exists; empty string otherwise (`4d`, `4-Q98`).
    pub ui_label: String,
    /// Sorted `(region, whole_percent)` entries; empty when no denominator exists.
    pub by_region: Vec<(String, u8)>,
    /// Fixed discrete guidance text (`4-Q98`).
    pub guidance_message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyCoordinateView {
    pub is_primary: bool,
    pub also_index: Option<usize>,
    pub path: Option<String>,
    pub declared_symbol: Option<String>,
    pub resolved_symbol: Option<String>,
    pub state: String,
    pub line: Option<u32>,
    pub has_symbol_update: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyStarView {
    pub id: String,
    pub constellation_id: String,
    pub constellation_path: String,
    pub workspace_relative_path: String,
    pub heading: String,
    pub kind: String,
    pub text: String,
    pub state: SkyStarState,
    pub base: Option<String>,
    pub coordinates: Vec<SkyCoordinateView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyConstellationView {
    pub id: String,
    pub relative_path: String,
    pub workspace_relative_path: String,
    pub constellation_type: String,
    pub title: String,
    pub region: Option<String>,
    pub stars: Vec<SkyStarView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyBlockedJournalTargetView {
    pub display_path: String,
    pub disk_state_label: String,
    pub is_third_revision: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyBlockedJournalView {
    /// `"Project"` or `"Nebula: <id>"` (`4-Q22`).
    pub scope_label: String,
    pub is_nebula: bool,
    pub observatory_root: PathBuf,
    pub tx_id: String,
    pub operation_kind: Option<String>,
    pub phase: Option<String>,
    pub blocked_reason: String,
    pub can_restore_previous: bool,
    pub targets: Vec<SkyBlockedJournalTargetView>,
}

/// Only two allowed actions for blocked recovery journal review (`4-Q22`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyJournalAction {
    KeepCurrentFiles,
    RestorePreviousVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyResolveJournalRequest {
    pub observatory_root: PathBuf,
    pub tx_id: String,
    pub action: SkyJournalAction,
    pub is_nebula: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyResolveJournalOutcome {
    pub tx_id: String,
    pub action: SkyJournalAction,
    pub validated_constellations: Vec<String>,
    pub preserved_files: Vec<PathBuf>,
    pub restored_targets: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyPublicationReceiptView {
    pub publication_id: String,
    pub branch_ref: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyHumanEditAction {
    OpenFile,
    FixWithCompanion,
    Revert,
    Open,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyHumanEditNoticeView {
    pub notice_id: u64,
    pub constellation_path: String,
    pub workspace_relative_path: String,
    pub affected_stars: Vec<String>,
    pub plain_english_summary: String,
    pub include_first_time_orientation_card: bool,
    pub orientation_card_text: Option<String>,
    pub actions: Vec<SkyHumanEditAction>,
    pub editor_error_lines: Vec<u32>,
    pub persistent_red_banner: bool,
    pub auto_opened_file: bool,
    pub incident_revision_hash: String,
    pub primary_star_id: Option<String>,
    pub primary_error_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyHeadWatcherNoticeView {
    pub branch_ref: String,
    pub head_oid: String,
    pub message: String,
    pub recorded_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyGitImportReportView {
    pub generation_seq: u64,
    pub commit_oid: Option<String>,
    pub git_author: String,
    pub declared_publication_ids: Vec<String>,
    pub accepted_stars: Vec<String>,
    pub quarantined_stars: Vec<String>,
    pub quarantined_star_paths: Vec<(String, String)>,
    pub notice_message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyConflictSide {
    Ours,
    Theirs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyStarConflictSideView {
    pub star_id: String,
    pub ours_callout: Option<String>,
    pub theirs_callout: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyConstellationConflictView {
    pub constellation_path: String,
    pub workspace_relative_path: String,
    pub stars: Vec<SkyStarConflictSideView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyStarMetadataConflictView {
    pub star_id: String,
    pub ours_summary: String,
    pub theirs_summary: String,
    pub disk_callout: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyDuplicateStarIdView {
    pub duplicate_star_id: String,
    pub constellation_path: String,
    pub workspace_relative_path: String,
    pub occurrence_index: usize,
    pub proposed_new_star_id: String,
}

/// Lightweight polling payload returned by [`AppCore::sky_notices`] (`4-Q112`).
///
/// Spawns zero `git` subprocesses, reads zero Observatory Markdown notes, performs zero Nebula
/// scans, and writes nothing to disk or SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkyNoticesSnapshot {
    pub project_id: String,
    pub revision: u64,
    #[serde(default)]
    pub is_indexing: bool,
    pub is_git_repo: bool,
    pub current_branch: Option<String>,
    pub human_edit_notices: Vec<SkyHumanEditNoticeView>,
    pub head_watcher_notices: Vec<SkyHeadWatcherNoticeView>,
    pub git_import_reports: Vec<SkyGitImportReportView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkyProjectOverview {
    pub project_id: String,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub is_indexing: bool,
    pub is_git_repo: bool,
    pub current_branch: Option<String>,
    pub coverage: SkyCoverageView,
    pub constellations: Vec<SkyConstellationView>,
    pub blocked_journals: Vec<SkyBlockedJournalView>,
    pub unbound_receipts: Vec<SkyPublicationReceiptView>,
    pub human_edit_notices: Vec<SkyHumanEditNoticeView>,
    pub head_watcher_notices: Vec<SkyHeadWatcherNoticeView>,
    pub git_import_reports: Vec<SkyGitImportReportView>,
    pub constellation_conflicts: Vec<SkyConstellationConflictView>,
    pub star_metadata_conflicts: Vec<SkyStarMetadataConflictView>,
    pub duplicate_star_ids: Vec<SkyDuplicateStarIdView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyApplySymbolUpdateRequest {
    pub constellation_path: String,
    pub star_id: String,
    pub expected_base: String,
    pub is_primary: bool,
    pub also_index: Option<usize>,
    pub expected_resolved_symbol: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyApplySymbolUpdateOutcome {
    pub star_id: String,
    pub new_base: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyCompanionFixView {
    pub constellation_path: String,
    pub workspace_relative_path: String,
    pub star_id: String,
    pub expected_edit_hash: String,
    pub last_valid_markdown: String,
    pub sanitized_edit: Option<String>,
    pub diagnostic: String,
    pub rule_reminder_only: bool,
    pub send_blocked_for_secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyApplyCompanionFixRequest {
    pub constellation_path: String,
    pub star_id: String,
    pub expected_edit_hash: String,
    pub proposed_markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyApplyCompanionFixOutcome {
    pub star_id: String,
    pub new_base: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyRevertHumanEditRequest {
    pub constellation_path: String,
    pub star_id: String,
    pub incident_revision_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyRevertHumanEditOutcome {
    pub star_id: String,
    pub star_state: SkyStarState,
    pub banner_message: Option<String>,
    pub local_preservation_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyBranchInventoryView {
    pub current_branch: String,
    pub local_branches: Vec<String>,
    pub remote_branches: Vec<String>,
    pub offers_new_branch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyBranchSwitchPreviewView {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyDirtyWorktreeAction {
    Commit,
    StashAndSwitch,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyExecuteBranchSwitchRequest {
    pub preview: SkyBranchSwitchPreviewView,
    pub dirty_action: Option<SkyDirtyWorktreeAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyBranchSwitchOutcomeView {
    pub target_branch: String,
    pub head_oid: String,
    pub reanchored_stars: usize,
    pub need_repair_stars: usize,
    pub notice_message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyResolveConstellationConflictRequest {
    pub constellation_path: String,
    pub choices: Vec<(String, SkyConflictSide)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyResolveStarMetadataConflictRequest {
    pub star_id: String,
    pub side: SkyConflictSide,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyConflictResolutionOutcome {
    pub staged_paths: Vec<String>,
    pub remaining_quarantined: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyApproveDuplicateStarIdRequest {
    pub constellation_path: String,
    pub duplicate_star_id: String,
    pub occurrence_index: usize,
    pub approved_new_star_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyApproveDuplicateStarIdOutcome {
    pub old_star_id: String,
    pub new_star_id: String,
    pub constellation_path: String,
}

type DuplicateProposalKey = (String, String, String, usize);
type DuplicateProposalCache = Mutex<HashMap<DuplicateProposalKey, String>>;

fn cached_duplicate_proposals() -> &'static DuplicateProposalCache {
    static CACHE: OnceLock<DuplicateProposalCache> = OnceLock::new();
    CACHE.get_or_init(Mutex::default)
}

pub(crate) fn constellation_type_label(kind: ConstellationType) -> &'static str {
    match kind {
        ConstellationType::Feature => "feature",
        ConstellationType::Component => "component",
        ConstellationType::Contract => "contract",
        ConstellationType::TestSuite => "test-suite",
        ConstellationType::Decision => "decision",
        ConstellationType::Hub => "hub",
        ConstellationType::Glossary => "glossary",
    }
}

pub(crate) fn star_kind_label(kind: StarKind) -> &'static str {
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

pub(crate) fn map_star_state(state: StarState) -> SkyStarState {
    match state {
        StarState::Verified => SkyStarState::Verified,
        StarState::Pending => SkyStarState::Pending,
        StarState::Unverified => SkyStarState::Unverified,
        StarState::Stale => SkyStarState::Stale,
        StarState::Quarantined | StarState::Tombstone => SkyStarState::Quarantined,
    }
}

fn format_metadata_side(side: &MetadataConflictSide) -> String {
    match side {
        MetadataConflictSide::Absent => "Absent (deleted or not created)".to_owned(),
        MetadataConflictSide::Malformed => "Malformed metadata file".to_owned(),
        MetadataConflictSide::Record(StarMetadataRecord::Tombstone {
            star_id,
            constellation_id,
        }) => format!("Tombstone ({} in {})", star_id.0, constellation_id.0),
        MetadataConflictSide::Record(StarMetadataRecord::Live {
            constellation_id,
            author,
            origin_pulse,
            last_pulse,
            ..
        }) => {
            let author_label = match author {
                StarAuthor::Agent => "agent",
                StarAuthor::Human => "human",
            };
            let origin = origin_pulse.as_deref().unwrap_or("-");
            let last = last_pulse.as_deref().unwrap_or("-");
            format!(
                "Live in {} (author: {author_label}, origin: {origin}, last: {last})",
                constellation_id.0
            )
        }
    }
}

fn collect_markdown_rel_paths(root: &Path, prefix: &str, out: &mut Vec<String>) {
    let dir = if prefix.is_empty() {
        root.to_path_buf()
    } else {
        root.join(prefix)
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name == ".sky" {
            continue;
        }
        let rel = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        if path.is_dir() {
            collect_markdown_rel_paths(root, &rel, out);
        } else if path.is_file() && name.ends_with(".md") {
            out.push(rel);
        }
    }
}

fn sky_index_exists(sky_dir: &Path, project_id: &str) -> bool {
    sky_index_artifact_paths(sky_dir, project_id).is_ok_and(|paths| paths[0].is_file())
}

/// The Git directory of the repository holding `workspace_root`, following a worktree's
/// `gitdir:` pointer, read from the files alone.
pub(crate) fn git_dir_of(workspace_root: &Path) -> Option<PathBuf> {
    let repo_root = workspace_root
        .ancestors()
        .find(|dir| dir.join(".git").exists())?;
    let dot_git = repo_root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let pointer = fs::read_to_string(&dot_git).ok()?;
    let raw = pointer.trim().strip_prefix("gitdir:")?.trim();
    let path = PathBuf::from(raw);
    Some(if path.is_absolute() {
        path
    } else {
        repo_root.join(path)
    })
}

pub(crate) fn read_git_head_branch_fast(workspace_root: &Path) -> Option<String> {
    let git_dir = git_dir_of(workspace_root)?;
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let trimmed = head.trim();
    if let Some(branch) = trimmed.strip_prefix("ref: refs/heads/") {
        Some(branch.to_owned())
    } else if !trimmed.is_empty() {
        Some("HEAD".to_owned())
    } else {
        None
    }
}

fn map_human_edit_notices(
    sky: &crate::sky_host::app::SkyApp,
    project_id: &str,
) -> Vec<SkyHumanEditNoticeView> {
    sky.human_edit_notices(project_id)
        .into_iter()
        .map(|item| {
            let orientation_card_text = item
                .notification
                .include_first_time_orientation_card
                .then(|| SKY_FIRST_TIME_ORIENTATION_CARD.to_owned());
            SkyHumanEditNoticeView {
                notice_id: item.notice_id,
                workspace_relative_path: format!(
                    "observatory/{}",
                    item.notification.constellation_path
                ),
                constellation_path: item.notification.constellation_path,
                affected_stars: item
                    .notification
                    .affected_stars
                    .into_iter()
                    .map(|s| s.0)
                    .collect(),
                plain_english_summary: item.notification.plain_english_summary,
                include_first_time_orientation_card: item
                    .notification
                    .include_first_time_orientation_card,
                orientation_card_text,
                actions: item
                    .notification
                    .actions
                    .into_iter()
                    .map(|a| match a {
                        HumanEditActionButton::OpenFile => SkyHumanEditAction::OpenFile,
                        HumanEditActionButton::FixWithCompanion => {
                            SkyHumanEditAction::FixWithCompanion
                        }
                        HumanEditActionButton::Revert => SkyHumanEditAction::Revert,
                        HumanEditActionButton::Open => SkyHumanEditAction::Open,
                    })
                    .collect(),
                editor_error_lines: item.notification.editor_error_lines,
                persistent_red_banner: item.notification.persistent_red_banner,
                auto_opened_file: item.notification.auto_opened_file,
                incident_revision_hash: item.incident_revision_hash,
                primary_star_id: item.primary_star_id.map(|s| s.0),
                primary_error_code: item.primary_error_code.map(|c| c.as_str().to_owned()),
            }
        })
        .collect()
}

fn map_head_watcher_notices(
    sky: &crate::sky_host::app::SkyApp,
    project_id: &str,
) -> Vec<SkyHeadWatcherNoticeView> {
    sky.head_watcher_notices(project_id)
        .into_iter()
        .map(|n| SkyHeadWatcherNoticeView {
            branch_ref: n.branch_ref,
            head_oid: n.head_oid,
            message: n.message,
            recorded_at_ms: n.recorded_at_ms,
        })
        .collect()
}

fn read_observatory_notes_once(obs_dir: &Path) -> Vec<(String, String)> {
    if !obs_dir.is_dir() {
        return Vec::new();
    }
    let mut notes = Vec::new();
    collect_markdown_rel_paths(obs_dir, "", &mut notes);
    notes.sort();
    notes
        .into_iter()
        .filter_map(|rel| {
            fs::read_to_string(obs_dir.join(&rel))
                .ok()
                .map(|t| (rel, t))
        })
        .collect()
}

fn scan_duplicate_star_ids_from_notes(
    disk_notes: &[(String, String)],
) -> Vec<(StarId, Vec<(String, usize)>)> {
    let mut occurrences: BTreeMap<String, Vec<(String, usize)>> = BTreeMap::new();
    for (rel, text) in disk_notes {
        if contains_git_conflict_markers(text) {
            continue;
        }
        let mut idx_in_file: HashMap<String, usize> = HashMap::new();
        // 4-Q112: reuse `ikore-sky`'s real Observatory callout parser (ignores frontmatter,
        // fenced code blocks, and `## Human notes`).
        for star_id in list_constellation_star_callout_ids(text) {
            let count = idx_in_file.entry(star_id.0.clone()).or_insert(0);
            let occurrence_idx = *count;
            *count += 1;
            occurrences
                .entry(star_id.0)
                .or_default()
                .push((rel.clone(), occurrence_idx));
        }
    }
    occurrences
        .into_iter()
        .filter(|(_, locs)| locs.len() > 1)
        .map(|(id, locs)| (StarId(id), locs))
        .collect()
}

struct NoopWatcherControl;
impl WatcherControl for NoopWatcherControl {
    fn pause_watchers(&mut self) {}
    fn resume_watchers(&mut self) {}
}

impl AppCore {
    pub(crate) fn resolve_sky_project_root(&self, project_id: &str) -> Result<PathBuf, SkyUiError> {
        let db = ikore_terminal::history::open(self.persistence().database_path())
            .map_err(|error| SkyUiError::new("index_unavailable", error.to_string()))?;
        let workspace_path: String = db
            .query_row(
                "SELECT workspace_path FROM projects WHERE id = ?1",
                [project_id],
                |row| row.get(0),
            )
            .map_err(|error| SkyUiError::new("project_not_found", error.to_string()))?;
        Ok(PathBuf::from(workspace_path))
    }

    /// Returns the lightweight polling snapshot for `project_id` (`4-Q112`).
    ///
    /// Reads only in-memory notice queues, the monotonic per-project revision counter, the cached
    /// or `.git/HEAD` branch label (without spawning `git`), and non-dismissed Git import reports
    /// when a Sky index already exists. Never scans Markdown notes, never scans Nebulas, and never
    /// writes to disk or SQLite.
    pub fn sky_notices(&self, project_id: &str) -> Result<SkyNoticesSnapshot, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        let revision = sky.project_revision(project_id);
        let is_git_repo = workspace_root
            .ancestors()
            .any(|dir| dir.join(".git").exists());
        let current_branch = if is_git_repo {
            sky.cached_watcher_branch(project_id)
                .or_else(|| read_git_head_branch_fast(&workspace_root))
                .or_else(|| Some("HEAD".to_owned()))
        } else {
            None
        };
        let branch_ref = current_branch.as_deref().unwrap_or("HEAD");

        let mut git_import_reports = Vec::new();
        let sky_dir = self.paths().data_dir().join("sky");
        if sky_index_exists(&sky_dir, project_id)
            && let Ok(handle) = open_sky_index(&sky_dir, project_id)
        {
            let generation = active_generation_for_branch(&handle, branch_ref)
                .ok()
                .flatten()
                .or_else(|| handle.active_generation.clone())
                .or_else(|| {
                    active_branch_generations(&handle)
                        .ok()
                        .and_then(|gens| gens.into_iter().last())
                });
            if let Some(generation) = generation
                && let Ok(reports) = list_git_import_reports(&handle, generation.seq)
            {
                let dismissed_seqs =
                    ikore_terminal::history::open(self.persistence().database_path())
                        .ok()
                        .and_then(|db| {
                            load_dismissed_sky_git_imports(&db, project_id, &generation.branch_ref)
                                .ok()
                        })
                        .unwrap_or_default();
                let pending: Vec<_> = reports
                    .into_iter()
                    .filter(|r| {
                        !r.quarantined_stars.is_empty()
                            && !dismissed_seqs.contains(&r.generation_seq)
                    })
                    .collect();
                if !pending.is_empty() {
                    let mut star_path_lookup: HashMap<String, String> = HashMap::new();
                    if let Ok(rows) = read_generation_rows(&handle, &generation) {
                        let path_by_con: HashMap<String, String> = rows
                            .constellations
                            .into_iter()
                            .map(|c| (c.id.0, c.path))
                            .collect();
                        for s in rows.stars {
                            if let Some(p) = path_by_con.get(&s.constellation_id.0) {
                                star_path_lookup.insert(s.id.0, format!("observatory/{p}"));
                            }
                        }
                        for q in read_quarantined_stars(&handle, &generation).unwrap_or_default() {
                            if let Some(p) = path_by_con.get(&q.constellation_id.0) {
                                star_path_lookup.insert(q.id.0, format!("observatory/{p}"));
                            }
                        }
                    }
                    for report in pending {
                        let quarantined_star_paths = report
                            .quarantined_stars
                            .iter()
                            .filter_map(|id| {
                                star_path_lookup
                                    .get(&id.0)
                                    .map(|p| (id.0.clone(), p.clone()))
                            })
                            .collect();
                        git_import_reports.push(SkyGitImportReportView {
                            generation_seq: report.generation_seq,
                            commit_oid: report.commit_oid,
                            git_author: report.git_author,
                            declared_publication_ids: report.declared_publication_ids,
                            accepted_stars: report
                                .accepted_stars
                                .into_iter()
                                .map(|id| id.0)
                                .collect(),
                            quarantined_stars: report
                                .quarantined_stars
                                .into_iter()
                                .map(|id| id.0)
                                .collect(),
                            quarantined_star_paths,
                            notice_message: report
                                .notice_message
                                .unwrap_or_else(|| "This change came from git.".to_owned()),
                        });
                    }
                }
            }
        }

        Ok(SkyNoticesSnapshot {
            project_id: project_id.to_owned(),
            revision,
            is_indexing: sky.is_project_indexing(project_id),
            is_git_repo,
            current_branch,
            human_edit_notices: map_human_edit_notices(&sky, project_id),
            head_watcher_notices: map_head_watcher_notices(&sky, project_id),
            git_import_reports,
        })
    }

    /// Loads the complete strictly read-only Sky UI snapshot for `project_id` (`4-Q98`–`4-Q103`, `4-Q112`).
    ///
    /// Never calls `ensure_project`, never rebuilds the index, and never publishes a generation
    /// (project-open attachment runs in `PersistenceService::activate_project_sky` off the UI thread).
    pub fn get_sky_overview(&self, project_id: &str) -> Result<SkyProjectOverview, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());
        let revision = sky.project_revision(project_id);

        let is_git_repo = workspace_root
            .ancestors()
            .any(|dir| dir.join(".git").exists())
            && sky
                .shared_git_runner()
                .ok()
                .and_then(|git| {
                    git.run(&workspace_root, &["rev-parse", "--git-dir"], None, true)
                        .ok()
                })
                .is_some_and(|out| out.success);

        let (branch_ref, head_oid, current_branch) = if is_git_repo {
            let git = sky.shared_git_runner().map_err(map_branch_error)?;
            let branch = read_current_branch_name(git, &workspace_root)
                .unwrap_or_else(|_| "HEAD".to_owned());
            let head = read_head_oid(git, &workspace_root).unwrap_or_else(|_| "-".to_owned());
            (branch.clone(), head, Some(branch))
        } else {
            ("HEAD".to_owned(), "unknown".to_owned(), None)
        };

        // Load Constellations, Stars (including quarantined), and Coverage from the existing active
        // index generation without creating, rebuilding, or publishing anything (`4-Q112`).
        let mut coverage = SkyCoverageView {
            overall_fraction: None,
            ui_label: String::new(),
            by_region: Vec::new(),
            guidance_message: SKY_COVERAGE_GUIDANCE.to_owned(),
        };
        let mut constellations: Vec<SkyConstellationView> = Vec::new();
        let mut git_import_reports: Vec<SkyGitImportReportView> = Vec::new();
        let mut star_path_lookup: HashMap<String, String> = HashMap::new();

        let sky_dir = self.paths().data_dir().join("sky");
        if sky_index_exists(&sky_dir, project_id)
            && let Ok(handle) = open_sky_index(&sky_dir, project_id)
        {
            let generation = active_generation_for_branch(&handle, &branch_ref)
                .ok()
                .flatten()
                .or_else(|| handle.active_generation.clone())
                .or_else(|| {
                    active_branch_generations(&handle)
                        .ok()
                        .and_then(|gens| gens.into_iter().last())
                });
            if let Some(generation) = generation {
                if let Ok(rows) = read_generation_rows(&handle, &generation) {
                    let report = coverage_report_for_generation(&rows);
                    coverage = SkyCoverageView {
                        overall_fraction: report.overall,
                        ui_label: report.ui_label,
                        by_region: report
                            .by_region
                            .into_iter()
                            .map(|(region, fraction)| {
                                (region, (fraction * 100.0).floor().clamp(0.0, 100.0) as u8)
                            })
                            .collect(),
                        guidance_message: SKY_COVERAGE_GUIDANCE.to_owned(),
                    };

                    let quarantined =
                        read_quarantined_stars(&handle, &generation).unwrap_or_default();

                    let mut path_by_con_id: HashMap<String, String> = HashMap::new();
                    let mut stars_by_con: HashMap<String, Vec<SkyStarView>> = HashMap::new();

                    for con in &rows.constellations {
                        path_by_con_id.insert(con.id.0.clone(), con.path.clone());
                    }

                    for star in &rows.stars {
                        let con_path = path_by_con_id
                            .get(&star.constellation_id.0)
                            .cloned()
                            .unwrap_or_default();
                        let ws_path = format!("observatory/{con_path}");
                        star_path_lookup.insert(star.id.0.clone(), ws_path.clone());

                        let mut also_idx = 0usize;
                        let coordinates: Vec<SkyCoordinateView> = star
                            .coordinates
                            .iter()
                            .map(|coord| {
                                let idx = if coord.is_primary {
                                    None
                                } else {
                                    let current = also_idx;
                                    also_idx += 1;
                                    Some(current)
                                };
                                let has_symbol_update = coord.resolved_symbol.is_some()
                                    && coord.symbol.as_deref() != coord.resolved_symbol.as_deref();
                                let state_str = serde_json::to_value(coord.state)
                                    .ok()
                                    .and_then(|v| v.as_str().map(str::to_owned))
                                    .unwrap_or_else(|| "unverified".to_owned());
                                SkyCoordinateView {
                                    is_primary: coord.is_primary,
                                    also_index: idx,
                                    path: coord.path.clone(),
                                    declared_symbol: coord.symbol.clone(),
                                    resolved_symbol: coord.resolved_symbol.clone(),
                                    state: state_str,
                                    line: coord.line,
                                    has_symbol_update,
                                }
                            })
                            .collect();

                        stars_by_con
                            .entry(star.constellation_id.0.clone())
                            .or_default()
                            .push(SkyStarView {
                                id: star.id.0.clone(),
                                constellation_id: star.constellation_id.0.clone(),
                                constellation_path: con_path,
                                workspace_relative_path: ws_path,
                                heading: star.heading.clone(),
                                kind: star_kind_label(star.kind).to_owned(),
                                text: star.text.clone(),
                                state: map_star_state(star.state),
                                base: star.base.as_ref().map(|b| b.0.clone()),
                                coordinates,
                            });
                    }

                    for q in quarantined {
                        let con_path = path_by_con_id
                            .get(&q.constellation_id.0)
                            .cloned()
                            .unwrap_or_default();
                        let ws_path = format!("observatory/{con_path}");
                        star_path_lookup.insert(q.id.0.clone(), ws_path.clone());
                        stars_by_con
                            .entry(q.constellation_id.0.clone())
                            .or_default()
                            .push(SkyStarView {
                                id: q.id.0,
                                constellation_id: q.constellation_id.0,
                                constellation_path: con_path,
                                workspace_relative_path: ws_path,
                                heading: q.heading,
                                kind: q
                                    .kind
                                    .map(|k| star_kind_label(k).to_owned())
                                    .unwrap_or_else(|| "unknown".to_owned()),
                                text: q.text,
                                state: SkyStarState::Quarantined,
                                base: None,
                                coordinates: Vec::new(),
                            });
                    }

                    for con in rows.constellations {
                        let mut stars = stars_by_con.remove(&con.id.0).unwrap_or_default();
                        stars.sort_by(|a, b| a.id.cmp(&b.id));
                        constellations.push(SkyConstellationView {
                            id: con.id.0,
                            workspace_relative_path: format!("observatory/{}", con.path),
                            relative_path: con.path,
                            constellation_type: constellation_type_label(con.constellation_type)
                                .to_owned(),
                            title: con.title,
                            region: con.region,
                            stars,
                        });
                    }
                    constellations.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
                }

                let dismissed_seqs =
                    ikore_terminal::history::open(self.persistence().database_path())
                        .ok()
                        .and_then(|db| {
                            load_dismissed_sky_git_imports(&db, project_id, &generation.branch_ref)
                                .ok()
                        })
                        .unwrap_or_default();
                if let Ok(reports) = list_git_import_reports(&handle, generation.seq) {
                    for report in reports {
                        if report.quarantined_stars.is_empty()
                            || dismissed_seqs.contains(&report.generation_seq)
                        {
                            continue;
                        }
                        let quarantined_star_paths = report
                            .quarantined_stars
                            .iter()
                            .filter_map(|id| {
                                star_path_lookup
                                    .get(&id.0)
                                    .map(|p| (id.0.clone(), p.clone()))
                            })
                            .collect();
                        git_import_reports.push(SkyGitImportReportView {
                            generation_seq: report.generation_seq,
                            commit_oid: report.commit_oid,
                            git_author: report.git_author,
                            declared_publication_ids: report.declared_publication_ids,
                            accepted_stars: report
                                .accepted_stars
                                .into_iter()
                                .map(|id| id.0)
                                .collect(),
                            quarantined_stars: report
                                .quarantined_stars
                                .into_iter()
                                .map(|id| id.0)
                                .collect(),
                            quarantined_star_paths,
                            notice_message: report
                                .notice_message
                                .unwrap_or_else(|| "This change came from git.".to_owned()),
                        });
                    }
                }
            }
        }

        // Blocked recovery journals: project Observatory AND any local Nebulas (`4-Q22`).
        let mut blocked_journals = Vec::new();
        let preservation_dir = sky.preservation_dir(project_id);
        let project_obs = workspace_root.join("observatory");
        if let Ok(journals) = list_blocked_recovery_journals(&project_obs, Some(&preservation_dir))
        {
            for journal in journals {
                blocked_journals.push(SkyBlockedJournalView {
                    scope_label: "Project".to_owned(),
                    is_nebula: false,
                    observatory_root: project_obs.clone(),
                    tx_id: journal.tx_id,
                    operation_kind: journal.operation_kind,
                    phase: journal.phase,
                    blocked_reason: journal.blocked_reason,
                    can_restore_previous: journal.can_restore_previous,
                    targets: journal
                        .targets
                        .into_iter()
                        .map(|t| SkyBlockedJournalTargetView {
                            display_path: t.display_path,
                            disk_state_label: t.disk_state.label().to_owned(),
                            is_third_revision: t.disk_state
                                == RecoveryTargetDiskState::ThirdRevision,
                        })
                        .collect(),
                });
            }
        }
        let nebulas_dir = self.paths().data_dir().join("nebulas");
        if let Ok(entries) = fs::read_dir(&nebulas_dir) {
            let mut nebula_entries: Vec<(String, PathBuf)> = entries
                .flatten()
                .filter_map(|entry| {
                    let id = entry.file_name().to_str()?.to_owned();
                    let obs = entry.path().join("observatory");
                    obs.is_dir().then_some((id, obs))
                })
                .collect();
            nebula_entries.sort_by(|a, b| a.0.cmp(&b.0));
            for (nebula_id, nebula_obs) in nebula_entries {
                let nebula_preserve = self
                    .paths()
                    .data_dir()
                    .join("sky")
                    .join("preservation")
                    .join(format!("nebula-{nebula_id}"));
                if let Ok(journals) =
                    list_blocked_recovery_journals(&nebula_obs, Some(&nebula_preserve))
                {
                    for journal in journals {
                        blocked_journals.push(SkyBlockedJournalView {
                            scope_label: format!("Nebula: {nebula_id}"),
                            is_nebula: true,
                            observatory_root: nebula_obs.clone(),
                            tx_id: journal.tx_id,
                            operation_kind: journal.operation_kind,
                            phase: journal.phase,
                            blocked_reason: journal.blocked_reason,
                            can_restore_previous: journal.can_restore_previous,
                            targets: journal
                                .targets
                                .into_iter()
                                .map(|t| SkyBlockedJournalTargetView {
                                    display_path: t.display_path,
                                    disk_state_label: t.disk_state.label().to_owned(),
                                    is_third_revision: t.disk_state
                                        == RecoveryTargetDiskState::ThirdRevision,
                                })
                                .collect(),
                        });
                    }
                }
            }
        }

        // Unbound publication receipts (`4-Q98`).
        let unbound_receipts = ikore_terminal::history::open(self.persistence().database_path())
            .ok()
            .and_then(|db| load_unbound_publication_receipts(&db, project_id, &branch_ref).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|receipt| SkyPublicationReceiptView {
                publication_id: receipt.publication_id,
                branch_ref: receipt.branch_ref,
                paths: receipt
                    .path_blobs
                    .into_iter()
                    .map(|(path, _)| path)
                    .collect(),
            })
            .collect();

        // Queued human-edit & HEAD watcher notifications (`4-Q96`, `4-Q97`, `4-Q99`).
        let human_edit_notices = map_human_edit_notices(&sky, project_id);
        let head_watcher_notices = map_head_watcher_notices(&sky, project_id);

        // Read every Observatory Markdown note at most once (`4-Q112`).
        let disk_notes = read_observatory_notes_once(&project_obs);

        // Active Constellation & Star metadata merge conflicts (`4-Q101`, `BS-R10`, `BS-R15`).
        let mut constellation_conflicts = Vec::new();
        let mut star_metadata_conflicts = Vec::new();
        if is_git_repo && let Ok(git) = sky.shared_git_runner() {
            let mut conflicted_constellation_rels: Vec<String> = Vec::new();
            let mut conflicted_meta_ids: Vec<String> = Vec::new();
            let unmerged = read_unmerged_paths(git, &workspace_root).unwrap_or_default();
            for path in unmerged {
                if let Some(meta_file) = path.strip_prefix("observatory/.sky/stars/")
                    && let Some(star_id) = meta_file.strip_suffix(".md")
                {
                    if !conflicted_meta_ids.contains(&star_id.to_owned()) {
                        conflicted_meta_ids.push(star_id.to_owned());
                    }
                } else if let Some(rel) = path.strip_prefix("observatory/")
                    && !rel.starts_with(".sky/")
                    && rel.ends_with(".md")
                    && !conflicted_constellation_rels.contains(&rel.to_owned())
                {
                    conflicted_constellation_rels.push(rel.to_owned());
                }
            }
            // Also detect conflict markers written directly in Observatory notes on disk.
            for (rel, text) in &disk_notes {
                if !conflicted_constellation_rels.contains(rel)
                    && contains_git_conflict_markers(text)
                {
                    conflicted_constellation_rels.push(rel.clone());
                }
            }
            conflicted_constellation_rels.sort();
            conflicted_meta_ids.sort();

            for rel in conflicted_constellation_rels {
                if let Ok(sides) = sky.read_constellation_conflict_sides(&workspace_root, &rel) {
                    constellation_conflicts.push(SkyConstellationConflictView {
                        workspace_relative_path: format!("observatory/{rel}"),
                        constellation_path: rel,
                        stars: sides
                            .into_iter()
                            .map(|s| SkyStarConflictSideView {
                                star_id: s.star_id.0,
                                ours_callout: s.ours_callout,
                                theirs_callout: s.theirs_callout,
                            })
                            .collect(),
                    });
                }
            }
            for star_id in conflicted_meta_ids {
                if let Ok(view) =
                    sky.read_star_metadata_conflict_sides(&workspace_root, &StarId(star_id.clone()))
                {
                    star_metadata_conflicts.push(SkyStarMetadataConflictView {
                        star_id,
                        ours_summary: format_metadata_side(&view.ours),
                        theirs_summary: format_metadata_side(&view.theirs),
                        disk_callout: view.disk_callout,
                    });
                }
            }
        }

        // Duplicate Star IDs parsed strictly via `ikore-sky` without writing or rebuilding (`4-Q101`, `4-Q112`).
        let mut duplicate_star_ids = Vec::new();
        for (star_id, locs) in scan_duplicate_star_ids_from_notes(&disk_notes) {
            // Skip the first occurrence; every subsequent occurrence gets a stable proposed new ID.
            for (dup_path, occ_idx) in locs.iter().skip(1) {
                let cache_key = (
                    project_id.to_owned(),
                    star_id.0.clone(),
                    dup_path.clone(),
                    *occ_idx,
                );
                let proposed_id = {
                    let cache = cached_duplicate_proposals()
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    cache.get(&cache_key).cloned()
                };
                let proposed_new_star_id = match proposed_id {
                    Some(id) => id,
                    None => {
                        let id = propose_unused_star_id(&workspace_root, &star_id).0;
                        cached_duplicate_proposals()
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(cache_key, id.clone());
                        id
                    }
                };
                duplicate_star_ids.push(SkyDuplicateStarIdView {
                    duplicate_star_id: star_id.0.clone(),
                    workspace_relative_path: format!("observatory/{dup_path}"),
                    constellation_path: dup_path.clone(),
                    occurrence_index: *occ_idx,
                    proposed_new_star_id,
                });
            }
        }

        let _ = head_oid;
        Ok(SkyProjectOverview {
            project_id: project_id.to_owned(),
            revision,
            is_indexing: sky.is_project_indexing(project_id),
            is_git_repo,
            current_branch,
            coverage,
            constellations,
            blocked_journals,
            unbound_receipts,
            human_edit_notices,
            head_watcher_notices,
            git_import_reports,
            constellation_conflicts,
            star_metadata_conflicts,
            duplicate_star_ids,
        })
    }

    /// Applies a confirmed symbol rename to a Star coordinate, ALWAYS calling
    /// [`apply_selected_symbol_update`] (`4-Q31`, `4-Q98`).
    pub fn apply_sky_symbol_update(
        &self,
        project_id: &str,
        request: SkyApplySymbolUpdateRequest,
    ) -> Result<SkyApplySymbolUpdateOutcome, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());

        let slot = if request.is_primary {
            CoordinateSlot::Primary
        } else {
            CoordinateSlot::Also(request.also_index.unwrap_or(0))
        };
        let selection = SymbolUpdateSelection {
            slot,
            expected_resolved_symbol: request.expected_resolved_symbol,
        };
        let new_base = apply_selected_symbol_update(
            &workspace_root,
            &request.constellation_path,
            &StarId(request.star_id.clone()),
            &StarRevisionBase(request.expected_base),
            &selection,
        )
        .map_err(|err| SkyUiError::new(format!("{:?}", err.code), err.message))?;

        sky.record_host_note_hash(project_id, &workspace_root, &request.constellation_path);
        let _ = sky.reindex_after_human_edit(
            project_id,
            &workspace_root,
            &format!("observatory/{}", request.constellation_path),
        );
        sky.bump_project_revision(project_id);

        Ok(SkyApplySymbolUpdateOutcome {
            star_id: request.star_id,
            new_base: new_base.0,
        })
    }

    /// Resolves a blocked recovery journal (`4-Q22`):
    /// - `KeepCurrentFiles` discards the journal and sends current disk Constellations through the
    ///   host human-edit validation pipeline (`4-Q97`).
    /// - `RestorePreviousVersion` copies modified files to the out-of-Git local preservation folder
    ///   before restoring originals.
    pub fn resolve_sky_blocked_journal(
        &self,
        project_id: &str,
        request: SkyResolveJournalRequest,
    ) -> Result<SkyResolveJournalOutcome, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());

        let preservation_dir = if request.is_nebula {
            let nebula_name = request
                .observatory_root
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("nebula");
            self.paths()
                .data_dir()
                .join("sky")
                .join("preservation")
                .join(format!("nebula-{nebula_name}"))
        } else {
            sky.preservation_dir(project_id)
        };

        let action = match request.action {
            SkyJournalAction::KeepCurrentFiles => JournalReviewAction::KeepCurrentFiles,
            SkyJournalAction::RestorePreviousVersion => JournalReviewAction::RestorePreviousVersion,
        };

        let outcome = resolve_blocked_recovery_journal(
            &request.observatory_root,
            &preservation_dir,
            &request.tx_id,
            action,
        )
        .map_err(map_observatory_error)?;

        let mut validated_constellations = Vec::new();
        if !request.is_nebula {
            if request.action == SkyJournalAction::KeepCurrentFiles {
                for rel in &outcome.constellations_for_human_validation {
                    let _ = sky.process_observed_human_edit(project_id, &workspace_root, rel);
                    validated_constellations.push(rel.clone());
                }
            } else {
                let _ = sky.ensure_project(project_id, &workspace_root);
            }
        }

        sky.bump_project_revision(project_id);

        Ok(SkyResolveJournalOutcome {
            tx_id: outcome.tx_id,
            action: request.action,
            validated_constellations,
            preserved_files: outcome.preserved_files,
            restored_targets: outcome.restored_targets,
        })
    }

    /// Returns the exact single line `Ikore-Publication: <id>` for external Git clients (`4-Q98`).
    pub fn copy_sky_publication_trailer(&self, publication_id: &str) -> Result<String, SkyUiError> {
        let sky = sky_app(self.persistence().database_path());
        sky.copy_publication_trailer(publication_id)
            .map_err(map_branch_error)
    }

    /// Dismisses a queued human-edit notification for `project_id`.
    pub fn dismiss_sky_human_edit_notice(&self, project_id: &str, notice_id: u64) -> bool {
        let sky = sky_app(self.persistence().database_path());
        sky.dismiss_human_edit_notice(project_id, notice_id)
    }

    /// Returns whether the user-scoped first-edit English notice flag has already been recorded in
    /// `V84` `sky_ui_flags` (`project_id IS NULL`, `4-Q111`, `HE-R12`).
    pub fn has_seen_sky_english_notice(&self) -> bool {
        ikore_terminal::history::open(self.persistence().database_path())
            .ok()
            .and_then(|db| {
                has_sky_ui_flag(&db, None, SKY_FLAG_OBSERVATORY_ENGLISH_NOTICE_SEEN).ok()
            })
            .unwrap_or(false)
    }

    /// Claims the user-scoped `observatory_english_notice_seen` flag in `V84` (`project_id IS NULL`)
    /// and invokes the frozen `open_observatory_editor_session` lifecycle function (`4-Q111`, `HE-R12`).
    pub fn open_sky_observatory_editor_session(
        &self,
        constellation_path: &str,
    ) -> Result<Vec<SkyEditorLifecycleEvent>, SkyUiError> {
        let norm_rel = constellation_path
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches("observatory/")
            .to_owned();
        let db = ikore_terminal::history::open(self.persistence().database_path())
            .map_err(|error| SkyUiError::new("index_unavailable", error.to_string()))?;
        let first_edit_for_user =
            claim_sky_ui_flag_once(&db, None, SKY_FLAG_OBSERVATORY_ENGLISH_NOTICE_SEEN)
                .map_err(|error| SkyUiError::new("index_unavailable", error.to_string()))?;
        Ok(sky_open_observatory_editor_session(
            &norm_rel,
            first_edit_for_user,
        ))
    }

    /// Persists `[Keep quarantined]` dismissal for a Git import report in `V84`
    /// `sky_dismissed_git_imports` so it stays dismissed across restarts (`4-Q99`, `4-Q111`).
    pub fn keep_sky_git_import_quarantined(&self, project_id: &str, generation_seq: u64) {
        let index_branch = open_sky_index(&self.paths().data_dir().join("sky"), project_id)
            .ok()
            .and_then(|handle| {
                active_branch_generations(&handle)
                    .ok()
                    .and_then(|gens| {
                        gens.into_iter()
                            .find(|g| g.seq == generation_seq)
                            .map(|g| g.branch_ref)
                    })
                    .or_else(|| handle.active_generation.map(|g| g.branch_ref))
            });
        let branch_ref = index_branch.unwrap_or_else(|| {
            let sky = sky_app(self.persistence().database_path());
            self.resolve_sky_project_root(project_id)
                .map(|root| current_checkout_identity(&sky, &root).0)
                .unwrap_or_else(|_| "HEAD".to_owned())
        });
        if let Ok(db) = ikore_terminal::history::open(self.persistence().database_path()) {
            let _ = dismiss_sky_git_import(&db, project_id, &branch_ref, generation_seq);
        }
        sky_app(self.persistence().database_path()).bump_project_revision(project_id);
    }

    /// Prepares the sanitized `"Fix with Companion"` context (`HE-R06`, `HE-R10`, `4-Q100`, `4-Q108`, `4-Q109`).
    pub fn prepare_sky_companion_fix(
        &self,
        project_id: &str,
        constellation_path: &str,
        star_id: &str,
        error_code: Option<&str>,
    ) -> Result<SkyCompanionFixView, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        let (norm_rel, ctx, note_sha256) = sky
            .prepare_companion_fix_locked(
                project_id,
                &workspace_root,
                constellation_path,
                star_id,
                error_code,
            )
            .map_err(map_human_edit_error)?;

        Ok(SkyCompanionFixView {
            workspace_relative_path: format!("observatory/{norm_rel}"),
            constellation_path: norm_rel,
            star_id: ctx.star_id.0,
            expected_edit_hash: note_sha256,
            last_valid_markdown: ctx.last_valid_markdown,
            sanitized_edit: ctx.sanitized_edit,
            diagnostic: ctx.diagnostic,
            rule_reminder_only: ctx.rule_reminder_only,
            send_blocked_for_secret: ctx.send_blocked_for_secret,
        })
    }

    /// Applies a Companion-proposed Star fix only on explicit human `[Apply]` (`HE-R06`, `4-Q100`, `4-Q108`, `4-Q109`).
    ///
    /// Returns error code `human_edit_changed` if the note on disk changed since the context was prepared.
    pub fn apply_sky_companion_fix(
        &self,
        project_id: &str,
        request: SkyApplyCompanionFixRequest,
    ) -> Result<SkyApplyCompanionFixOutcome, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());
        let new_base = sky
            .apply_companion_fix_locked(
                project_id,
                &workspace_root,
                &request.constellation_path,
                &request.star_id,
                &request.expected_edit_hash,
                &request.proposed_markdown,
            )
            .map_err(map_human_edit_error)?;

        Ok(SkyApplyCompanionFixOutcome {
            star_id: request.star_id,
            new_base: new_base.0,
        })
    }

    /// Reverts an invalid Star edit, preserving safe English edits in `## Human notes` and writing
    /// the out-of-Git local preservation copy (`HE-R07`, `4-Q100`, `4-Q108`, `4-Q109`).
    pub fn revert_sky_human_edit(
        &self,
        project_id: &str,
        request: SkyRevertHumanEditRequest,
    ) -> Result<SkyRevertHumanEditOutcome, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());
        let outcome = sky
            .revert_human_edit_locked(
                project_id,
                &workspace_root,
                &request.constellation_path,
                &request.star_id,
                &request.incident_revision_hash,
            )
            .map_err(map_human_edit_error)?;

        Ok(SkyRevertHumanEditOutcome {
            star_id: request.star_id,
            star_state: map_star_state(outcome.star_state),
            banner_message: outcome.banner_message,
            local_preservation_path: outcome.local_preservation_path,
        })
    }

    /// Lists local and remote branches grouped for the project header selector (`4-Q101`, `BS-R01`).
    pub fn list_sky_branches(
        &self,
        project_id: &str,
    ) -> Result<SkyBranchInventoryView, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        let inv = sky
            .list_branches(&workspace_root)
            .map_err(map_branch_error)?;
        Ok(SkyBranchInventoryView {
            current_branch: inv.current_branch,
            local_branches: inv.local_branches,
            remote_branches: inv.remote_branches,
            offers_new_branch: inv.offers_new_branch,
        })
    }

    /// Validates a new branch name against Git ref rules and existing branches (`4-Q101`, `BS-R01`).
    pub fn validate_sky_new_branch_name(
        &self,
        project_id: &str,
        name: &str,
    ) -> Result<(), SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        let inv = sky
            .list_branches(&workspace_root)
            .map_err(map_branch_error)?;
        let mut existing = inv.local_branches;
        existing.extend(inv.remote_branches);
        sky.validate_new_branch_name(&workspace_root, name, &existing)
            .map_err(map_branch_error)
    }

    /// Creates a new validated local branch at current HEAD (`4-Q101`).
    pub fn create_sky_branch(&self, project_id: &str, name: &str) -> Result<String, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());
        let created = sky
            .create_branch(project_id, &workspace_root, name)
            .map_err(map_branch_error)?;
        sky.bump_project_revision(project_id);
        Ok(created)
    }

    /// Prepares a branch switch preview (`4-Q101`, `BS-R02`, `BS-R03`).
    pub fn prepare_sky_branch_switch(
        &self,
        project_id: &str,
        target_branch: &str,
    ) -> Result<SkyBranchSwitchPreviewView, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());
        let preview = sky
            .prepare_branch_switch(project_id, &workspace_root, target_branch)
            .map_err(map_branch_error)?;
        Ok(SkyBranchSwitchPreviewView {
            source_branch: preview.source_branch,
            source_oid: preview.source_oid,
            target_branch: preview.target_branch,
            target_oid: preview.target_oid,
            dirty_worktree: preview.dirty_worktree,
            checkout_fingerprint: preview.checkout_fingerprint,
            stash_allowed: preview.stash_allowed,
            distinct_changed_files: preview.distinct_changed_files,
            distinct_affected_stars: preview.distinct_affected_stars,
            summary_message: preview.summary_message,
        })
    }

    /// Executes a confirmed branch switch against the exact preview shown to the user (`4-Q101`).
    pub fn execute_sky_branch_switch(
        &self,
        project_id: &str,
        request: SkyExecuteBranchSwitchRequest,
    ) -> Result<SkyBranchSwitchOutcomeView, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());
        let preview = BranchSwitchPreview {
            source_branch: request.preview.source_branch,
            source_oid: request.preview.source_oid,
            target_branch: request.preview.target_branch,
            target_oid: request.preview.target_oid,
            dirty_worktree: request.preview.dirty_worktree,
            checkout_fingerprint: request.preview.checkout_fingerprint,
            stash_allowed: request.preview.stash_allowed,
            distinct_changed_files: request.preview.distinct_changed_files,
            distinct_affected_stars: request.preview.distinct_affected_stars,
            summary_message: request.preview.summary_message,
        };
        let dirty_action = request.dirty_action.map(|a| match a {
            SkyDirtyWorktreeAction::Commit => DirtyWorktreeAction::Commit,
            SkyDirtyWorktreeAction::StashAndSwitch => DirtyWorktreeAction::StashAndSwitch,
            SkyDirtyWorktreeAction::Cancel => DirtyWorktreeAction::Cancel,
        });
        let mut watchers = NoopWatcherControl;
        let outcome = sky
            .execute_branch_switch(
                project_id,
                &workspace_root,
                &preview,
                dirty_action,
                &mut watchers,
            )
            .map_err(map_branch_error)?;
        sky.bump_project_revision(project_id);
        Ok(SkyBranchSwitchOutcomeView {
            target_branch: outcome.target_branch,
            head_oid: outcome.head_oid,
            reanchored_stars: outcome.reanchored_stars,
            need_repair_stars: outcome.needs_repair_stars,
            notice_message: outcome.notice_message,
        })
    }

    /// Resolves a Constellation merge conflict using per-Star `Ours`/`Theirs` choices (`4-Q101`, `BS-R10`).
    pub fn resolve_sky_constellation_conflict(
        &self,
        project_id: &str,
        request: SkyResolveConstellationConflictRequest,
    ) -> Result<SkyConflictResolutionOutcome, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());
        let choices: Vec<(StarId, ConflictSide)> = request
            .choices
            .into_iter()
            .map(|(id, side)| {
                let mapped = match side {
                    SkyConflictSide::Ours => ConflictSide::Ours,
                    SkyConflictSide::Theirs => ConflictSide::Theirs,
                };
                (StarId(id), mapped)
            })
            .collect();
        let res = sky
            .resolve_constellation_merge_conflict(
                project_id,
                &workspace_root,
                &request.constellation_path,
                &choices,
            )
            .map_err(map_branch_error)?;
        Ok(SkyConflictResolutionOutcome {
            staged_paths: res.staged_paths,
            remaining_quarantined: res
                .outcome
                .isolated_stars
                .into_iter()
                .map(|id| id.0)
                .collect(),
        })
    }

    /// Resolves a Star metadata merge conflict (`4-Q101`, `BS-R15`).
    pub fn resolve_sky_star_metadata_conflict(
        &self,
        project_id: &str,
        request: SkyResolveStarMetadataConflictRequest,
    ) -> Result<SkyConflictResolutionOutcome, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());
        let side = match request.side {
            SkyConflictSide::Ours => ConflictSide::Ours,
            SkyConflictSide::Theirs => ConflictSide::Theirs,
        };
        let res = sky
            .resolve_star_metadata_conflict(
                project_id,
                &workspace_root,
                &StarId(request.star_id),
                side,
            )
            .map_err(map_branch_error)?;
        Ok(SkyConflictResolutionOutcome {
            staged_paths: res.staged_paths,
            remaining_quarantined: res
                .outcome
                .isolated_stars
                .into_iter()
                .map(|id| id.0)
                .collect(),
        })
    }

    /// Applies an explicitly approved fresh ULID to a duplicate Star occurrence (`4-Q101`, `BS-R11`).
    pub fn approve_sky_duplicate_star_id(
        &self,
        project_id: &str,
        request: SkyApproveDuplicateStarIdRequest,
    ) -> Result<SkyApproveDuplicateStarIdOutcome, SkyUiError> {
        let workspace_root = self.resolve_sky_project_root(project_id)?;
        let sky = sky_app(self.persistence().database_path());
        sky.attach_persistence(self.persistence().clone());

        let _gen = sky
            .apply_approved_duplicate_star_id(
                project_id,
                &workspace_root,
                &request.constellation_path,
                &StarId(request.duplicate_star_id.clone()),
                request.occurrence_index,
                &StarId(request.approved_new_star_id.clone()),
                StarAuthor::Human,
            )
            .map_err(map_branch_error)?;

        cached_duplicate_proposals()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(
                project_id.to_owned(),
                request.duplicate_star_id.clone(),
                request.constellation_path.clone(),
                request.occurrence_index,
            ));

        sky.bump_project_revision(project_id);
        Ok(SkyApproveDuplicateStarIdOutcome {
            old_star_id: request.duplicate_star_id,
            new_star_id: request.approved_new_star_id,
            constellation_path: request.constellation_path,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::{AppCore, AppPaths};
    use crate::persistence_service::CreateProjectRequest;
    use ikore_sky::observatory::{ConstellationId, compute_star_base, render_star_metadata_file};

    #[tokio::test]
    async fn sky_overview_omits_coverage_without_denominator_and_handles_non_git_empty_project() {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let core = AppCore::initialize(
            AppPaths::from_data_dir(data.path()),
            tokio::runtime::Handle::current(),
        )
        .unwrap();
        let project = core
            .persistence()
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Empty Non-Git".to_owned()),
            })
            .unwrap()
            .project;

        let overview = core.get_sky_overview(&project.id).unwrap();
        assert!(!overview.is_git_repo);
        assert!(overview.current_branch.is_none());
        assert_eq!(overview.coverage.overall_fraction, None);
        assert_eq!(overview.coverage.ui_label, "");
        assert!(overview.coverage.by_region.is_empty());
        assert_eq!(overview.coverage.guidance_message, SKY_COVERAGE_GUIDANCE);
        assert!(overview.constellations.is_empty());
        assert!(overview.blocked_journals.is_empty());
        assert!(overview.unbound_receipts.is_empty());
    }

    #[tokio::test]
    async fn sky_ui_api_lists_stars_applies_symbol_update_and_copies_publication_trailer() {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();

        fs::create_dir_all(root.join("src/billing")).unwrap();
        fs::write(
            root.join("src/billing/order.rs"),
            "pub fn compute_order_total(subtotal: i64, shipping: i64) -> i64 {\n    subtotal + shipping\n}\n",
        )
        .unwrap();

        let obs = root.join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        // Declared symbol is old name `total_order`, while actual symbol is `compute_order_total`!
        let callout = "\
> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior
> Shipping is added to the subtotal when calculating an order total.
> coordinates: `src/billing/order.rs` · symbol: `crate::billing::total_order` · fp: `subtotal + shipping`";
        let note = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\nregion: src/billing\n---\n## Purpose\n\nCalculates order totals.\n\n## Stars\n\n{}\n",
            con_id.0, callout
        );
        fs::write(obs.join("billing/order.md"), &note).unwrap();

        let base = compute_star_base(callout, &con_id, "Stars");
        fs::write(
            obs.join(format!(".sky/stars/{}.md", star_id.0)),
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: star_id.clone(),
                constellation_id: con_id,
                base: base.clone(),
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_01".to_owned()),
                last_pulse: Some("pulse_01".to_owned()),
            }),
        )
        .unwrap();

        let core = AppCore::initialize(
            AppPaths::from_data_dir(data.path()),
            tokio::runtime::Handle::current(),
        )
        .unwrap();
        let project = core
            .persistence()
            .create_project(CreateProjectRequest {
                workspace_path: root.to_string_lossy().into_owned(),
                name: Some("Billing App".to_owned()),
            })
            .unwrap()
            .project;
        sky_app(core.persistence().database_path())
            .ensure_project(&project.id, root)
            .unwrap();

        let overview = core.get_sky_overview(&project.id).unwrap();
        assert_eq!(overview.coverage.ui_label, "Sky: 100% charted");
        assert_eq!(overview.constellations.len(), 1);
        assert_eq!(overview.constellations[0].stars.len(), 1);
        let star = &overview.constellations[0].stars[0];
        assert_eq!(star.state, SkyStarState::Verified);
        assert_eq!(star.coordinates.len(), 1);
        assert!(star.coordinates[0].has_symbol_update);
        let resolved_sym = star.coordinates[0]
            .resolved_symbol
            .clone()
            .expect("resolved Rust symbol locator");
        assert!(
            resolved_sym.ends_with("compute_order_total"),
            "unexpected resolved symbol: {resolved_sym}"
        );

        let updated = core
            .apply_sky_symbol_update(
                &project.id,
                SkyApplySymbolUpdateRequest {
                    constellation_path: "billing/order.md".to_owned(),
                    star_id: star_id.0.clone(),
                    expected_base: base.0,
                    is_primary: true,
                    also_index: None,
                    expected_resolved_symbol: Some(resolved_sym.clone()),
                },
            )
            .unwrap();
        assert_eq!(updated.star_id, star_id.0);
        assert!(
            fs::read_to_string(obs.join("billing/order.md"))
                .unwrap()
                .contains(&format!("`{resolved_sym}`"))
        );

        let trailer = core
            .copy_sky_publication_trailer("pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A")
            .unwrap();
        assert_eq!(trailer, "Ikore-Publication: pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A");

        assert!(!sky_cli_supports_mcp(CliBackend::Codex, Some("0.155.1")));
        assert!(sky_cli_supports_mcp(CliBackend::Claude, Some("2.1.0")));
        assert_eq!(
            sky_open_observatory_editor_session("billing/order.md", true),
            vec![
                SkyEditorLifecycleEvent::NoticeShown(SKY_INITIAL_ENGLISH_NOTICE.to_owned()),
                SkyEditorLifecycleEvent::EditStarted("billing/order.md".to_owned()),
            ]
        );
    }

    #[test]
    fn path_c_warning_matches_between_sky_and_terminal() {
        assert_eq!(
            ikore_terminal::terminals::sky_mcp::PATH_C_WARNING,
            SKY_PATH_C_WARNING
        );
        assert_eq!(
            SKY_PATH_C_WARNING,
            "Host-mediated search: each search costs an extra turn."
        );
    }

    #[test]
    fn v84_ui_flags_and_dismissed_git_imports_persist_across_restart() {
        use crate::sky_host::app::SkyApp;
        use ikore_sky::index::{PersistedGitImportReport, insert_git_import_report};

        let rt = tokio::runtime::Runtime::new().unwrap();
        let data = tempfile::tempdir().unwrap();
        let ws_a = tempfile::tempdir().unwrap();
        let ws_b = tempfile::tempdir().unwrap();

        let seed_obs = |root: &Path, con_id: &str, star_id: &str, text: &str| {
            let obs = root.join("observatory");
            fs::create_dir_all(obs.join("billing")).unwrap();
            fs::create_dir_all(obs.join(".sky/stars")).unwrap();
            fs::write(obs.join("sky.toml"), "format_version = 1\n").unwrap();
            let callout = format!("> [!star] {star_id} · decision\n> {text}");
            let note = format!(
                "---\ntype: decision\nid: {con_id}\ntitle: Billing rules\n---\n## Context\n\nRules.\n\n## Decision\n\n{callout}\n\n## Consequences\n\nConsistent billing.\n"
            );
            fs::write(obs.join("billing/rules.md"), &note).unwrap();
            let base = compute_star_base(&callout, &ConstellationId(con_id.to_owned()), "Decision");
            fs::write(
                obs.join(format!(".sky/stars/{star_id}.md")),
                render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: StarId(star_id.to_owned()),
                    constellation_id: ConstellationId(con_id.to_owned()),
                    base,
                    author: StarAuthor::Agent,
                    origin_pulse: Some("pulse_1".to_owned()),
                    last_pulse: Some("pulse_1".to_owned()),
                }),
            )
            .unwrap();
        };

        const CON_A: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
        const STAR_A: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";
        const CON_B: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0C";
        const STAR_B: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0D";

        seed_obs(ws_a.path(), CON_A, STAR_A, "Totals round down.");
        seed_obs(ws_b.path(), CON_B, STAR_B, "Discounts apply before tax.");

        let core1 =
            AppCore::initialize(AppPaths::from_data_dir(data.path()), rt.handle().clone()).unwrap();
        let proj_a = core1
            .persistence()
            .create_project(CreateProjectRequest {
                workspace_path: ws_a.path().to_string_lossy().into_owned(),
                name: Some("Project A".to_owned()),
            })
            .unwrap()
            .project
            .id;
        let proj_b = core1
            .persistence()
            .create_project(CreateProjectRequest {
                workspace_path: ws_b.path().to_string_lossy().into_owned(),
                name: Some("Project B".to_owned()),
            })
            .unwrap()
            .project
            .id;

        // 1. User-scoped first-edit English notice fires once, then persists in V84 across restart.
        assert!(!core1.has_seen_sky_english_notice());
        let first_events = core1
            .open_sky_observatory_editor_session("observatory/billing/rules.md")
            .unwrap();
        assert_eq!(
            first_events,
            vec![
                SkyEditorLifecycleEvent::NoticeShown(SKY_INITIAL_ENGLISH_NOTICE.to_owned()),
                SkyEditorLifecycleEvent::EditStarted("billing/rules.md".to_owned()),
            ]
        );
        assert!(core1.has_seen_sky_english_notice());

        // 2. Per-project orientation card fires on Project A's first invalid edit.
        let app1 = SkyApp::new_with(core1.persistence().database_path(), None, false);
        let note_a = ws_a.path().join("observatory/billing/rules.md");
        let broken_a1 = fs::read_to_string(&note_a)
            .unwrap()
            .replace("Totals round down.", "Totals broken first edit");
        fs::write(&note_a, broken_a1).unwrap();
        let res_a1 = app1
            .process_observed_human_edit(&proj_a, ws_a.path(), "billing/rules.md")
            .unwrap();
        assert!(
            res_a1
                .notice
                .expect("first failure notice")
                .notification
                .include_first_time_orientation_card,
            "first incident in Project A must show the orientation card"
        );

        // 3. Attach Project B's index via ensure_project, seed a Git import report, and click [Keep quarantined].
        sky_app(core1.persistence().database_path())
            .ensure_project(&proj_b, ws_b.path())
            .unwrap();
        let _ = core1.get_sky_overview(&proj_b).unwrap();
        let handle = open_sky_index(&data.path().join("sky"), &proj_b).unwrap();
        let active_seq = handle.active_generation.as_ref().expect("gen").seq;
        insert_git_import_report(
            &handle,
            &PersistedGitImportReport {
                generation_seq: active_seq,
                commit_oid: Some("abc1234".to_owned()),
                git_author: "Alice".to_owned(),
                declared_publication_ids: Vec::new(),
                accepted_stars: Vec::new(),
                quarantined_stars: vec![StarId(STAR_B.to_owned())],
                actions: Vec::new(),
                notice_message: Some("This change came from git.".to_owned()),
            },
        )
        .unwrap();
        drop(handle);
        assert_eq!(
            core1
                .get_sky_overview(&proj_b)
                .unwrap()
                .git_import_reports
                .len(),
            1
        );
        core1.keep_sky_git_import_quarantined(&proj_b, active_seq);
        assert!(
            core1
                .get_sky_overview(&proj_b)
                .unwrap()
                .git_import_reports
                .is_empty()
        );

        // Simulate full app restart: brand-new AppCore + brand-new SkyApp over the same ikore.db!
        drop(app1);
        drop(core1);
        let core2 =
            AppCore::initialize(AppPaths::from_data_dir(data.path()), rt.handle().clone()).unwrap();
        let app2 = SkyApp::new_with(core2.persistence().database_path(), None, false);

        // Dismissed Git import report stays hidden after restart (still on the same generation)!
        assert!(
            core2
                .get_sky_overview(&proj_b)
                .unwrap()
                .git_import_reports
                .is_empty(),
            "[Keep quarantined] dismissal must persist across restarts (4-Q111)"
        );

        // User-scoped English notice stays suppressed after restart (`[EditStarted]` only).
        assert!(core2.has_seen_sky_english_notice());
        let after_restart_events = core2
            .open_sky_observatory_editor_session("billing/rules.md")
            .unwrap();
        assert_eq!(
            after_restart_events,
            vec![SkyEditorLifecycleEvent::EditStarted(
                "billing/rules.md".to_owned()
            )]
        );

        // Project A's orientation card does NOT reappear after restart, while Project B DOES see it.
        let broken_a2 = fs::read_to_string(&note_a)
            .unwrap()
            .replace("Totals broken first edit", "Totals broken second edit");
        fs::write(&note_a, broken_a2).unwrap();
        let res_a2 = app2
            .process_observed_human_edit(&proj_a, ws_a.path(), "billing/rules.md")
            .unwrap();
        assert!(
            !res_a2
                .notice
                .expect("project A notice after restart")
                .notification
                .include_first_time_orientation_card,
            "Project A orientation card must NOT reappear after restart (4-Q111)"
        );

        let note_b = ws_b.path().join("observatory/billing/rules.md");
        let broken_b1 = fs::read_to_string(&note_b)
            .unwrap()
            .replace("Discounts apply before tax.", "Discounts broken first edit");
        fs::write(&note_b, broken_b1).unwrap();
        let res_b1 = app2
            .process_observed_human_edit(&proj_b, ws_b.path(), "billing/rules.md")
            .unwrap();
        assert!(
            res_b1
                .notice
                .expect("project B first notice")
                .notification
                .include_first_time_orientation_card,
            "Project B must still receive the orientation card on its own first incident (4-Q111)"
        );
    }

    #[test]
    fn build_companion_fix_message_respects_normal_rule_reminder_and_secret_block() {
        let secret = format!("{}_{}_{}", "sk", "live", "9".repeat(24));
        let blocked_ctx = SkyCompanionFixView {
            constellation_path: "billing/decisions.md".to_owned(),
            workspace_relative_path: "observatory/billing/decisions.md".to_owned(),
            star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
            expected_edit_hash: "h1".to_owned(),
            last_valid_markdown: "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · decision\n> Valid."
                .to_owned(),
            sanitized_edit: Some(secret.clone()),
            diagnostic: "Contains a secret.".to_owned(),
            rule_reminder_only: false,
            send_blocked_for_secret: true,
        };
        assert!(
            build_companion_fix_message(&blocked_ctx).is_none(),
            "secret-blocked context must never produce an outbound message (4-Q110)"
        );

        let reminder_ctx = SkyCompanionFixView {
            constellation_path: "billing/decisions.md".to_owned(),
            workspace_relative_path: "observatory/billing/decisions.md".to_owned(),
            star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
            expected_edit_hash: "h2".to_owned(),
            last_valid_markdown: "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · decision\n> Valid."
                .to_owned(),
            sanitized_edit: Some("Texto em portugues que nao pode ir ao modelo.".to_owned()),
            diagnostic: "Non-English draft diagnostic.".to_owned(),
            rule_reminder_only: true,
            send_blocked_for_secret: false,
        };
        let reminder_msg = build_companion_fix_message(&reminder_ctx).expect("rule reminder msg");
        assert!(reminder_msg.contains(SKY_INITIAL_ENGLISH_NOTICE));
        assert!(reminder_msg.contains("> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · decision"));
        assert!(!reminder_msg.contains("Texto em portugues"));
        assert!(!reminder_msg.contains("Non-English draft diagnostic"));
        assert!(reminder_msg.contains("single fenced Markdown block"));

        let normal_ctx = SkyCompanionFixView {
            constellation_path: "billing/decisions.md".to_owned(),
            workspace_relative_path: "observatory/billing/decisions.md".to_owned(),
            star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
            expected_edit_hash: "h3".to_owned(),
            last_valid_markdown: "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · decision\n> Valid."
                .to_owned(),
            sanitized_edit: Some(
                "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · decision\n> Contains ```inline``` fence"
                    .to_owned(),
            ),
            diagnostic: "Missing terminal punctuation.".to_owned(),
            rule_reminder_only: false,
            send_blocked_for_secret: false,
        };
        let normal_msg = build_companion_fix_message(&normal_ctx).expect("normal msg");
        assert!(normal_msg.contains(SKY_INITIAL_ENGLISH_NOTICE));
        assert!(normal_msg.contains("Missing terminal punctuation."));
        assert!(normal_msg.contains("> Valid."));
        assert!(normal_msg.contains("Contains ```inline``` fence"));
        assert!(normal_msg.contains("````markdown"));
    }

    #[test]
    fn extract_companion_star_proposal_picks_last_matching_closed_fenced_block() {
        let star_id = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";

        // No fenced block -> None.
        assert!(
            extract_companion_star_proposal(
                &format!("> [!star] {star_id} · decision\n> Unfenced."),
                star_id
            )
            .is_none()
        );

        // Unclosed fenced block -> None.
        assert!(
            extract_companion_star_proposal(
                &format!("```markdown\n> [!star] {star_id} · decision\n> Truncated."),
                star_id
            )
            .is_none()
        );

        // Prefix collision (`star_id` + `X`) must NOT match.
        assert!(
            extract_companion_star_proposal(
                &format!("```markdown\n> [!star] {star_id}X · decision\n> Wrong star.\n```"),
                star_id
            )
            .is_none()
        );

        // Multiple blocks: picks the LAST matching block, supports longer fences & `~~~`.
        let reply = format!(
            "First attempt:\n```markdown\n> [!star] {star_id} · decision\n> First version.\n```\n\
             Other star:\n```md\n> [!star] star_OTHER · decision\n> Ignore me.\n```\n\
             Final fix:\n````markdown\n> [!star] {star_id} · decision\n> Final version with ```code```.\n````\n\
             Notes:\n~~~text\nNo star callout here.\n~~~\n"
        );
        let extracted = extract_companion_star_proposal(&reply, star_id).expect("proposal");
        assert_eq!(
            extracted,
            format!("> [!star] {star_id} · decision\n> Final version with ```code```.")
        );

        // Tilde fence also works.
        let tilde_reply = format!("~~~markdown\n> [!star] {star_id} · decision\n> Tilde ok.\n~~~");
        assert_eq!(
            extract_companion_star_proposal(&tilde_reply, star_id).as_deref(),
            Some(format!("> [!star] {star_id} · decision\n> Tilde ok.").as_str())
        );
    }

    #[test]
    fn get_sky_overview_is_strictly_read_only_and_uses_parser_for_duplicate_star_ids() {
        use crate::persistence_service::OpenProjectRequest;

        let rt = tokio::runtime::Runtime::new().unwrap();
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();

        let obs = root.join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), "format_version = 1\n").unwrap();

        const CON_A: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
        const STAR_OK: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";
        const STAR_BAD: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0C";
        const STAR_DUP: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0D";

        let callout_ok =
            format!("> [!star] {STAR_OK} · decision\n> Amounts stay in integer cents.");
        let callout_bad =
            format!("> [!star] {STAR_BAD} · decision\n> Missing punctuation so quarantined");
        let callout_dup = format!("> [!star] {STAR_DUP} · decision\n> Duplicate identifier rule.");

        // Includes:
        // - a fenced example repeating STAR_OK (MUST be ignored by parser)
        // - a preserved copy of STAR_OK inside `## Human notes` (MUST be ignored by parser)
        // - a real duplicate callout for STAR_DUP (MUST be detected without rebuilding index)
        // - a broken STAR_BAD (quarantined during `open_project` / `activate_project_sky`)
        let note = format!(
            "---\ntype: decision\nid: {CON_A}\ntitle: Billing decisions\n---\n\
             ## Context\n\n\
             ```markdown\n> [!star] {STAR_OK} · decision\n> Example inside fenced block.\n```\n\n\
             ## Decision\n\n{callout_ok}\n\n{callout_bad}\n\n{callout_dup}\n\n{callout_dup}\n\n\
             ## Consequences\n\nDeterministic rounding.\n\n\
             ## Human notes\n\n> [!star] {STAR_OK} · decision\n> Archived draft.\n"
        );
        fs::write(obs.join("billing/decisions.md"), &note).unwrap();
        for (sid, callout) in [
            (STAR_OK, &callout_ok),
            (STAR_BAD, &callout_bad),
            (STAR_DUP, &callout_dup),
        ] {
            let base = compute_star_base(callout, &ConstellationId(CON_A.to_owned()), "Decision");
            fs::write(
                obs.join(format!(".sky/stars/{sid}.md")),
                render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: StarId(sid.to_owned()),
                    constellation_id: ConstellationId(CON_A.to_owned()),
                    base,
                    author: StarAuthor::Agent,
                    origin_pulse: Some("pulse_1".to_owned()),
                    last_pulse: Some("pulse_1".to_owned()),
                }),
            )
            .unwrap();
        }

        let core =
            AppCore::initialize(AppPaths::from_data_dir(data.path()), rt.handle().clone()).unwrap();
        let project = core
            .persistence()
            .create_project(CreateProjectRequest {
                workspace_path: root.to_string_lossy().into_owned(),
                name: Some("Read-only overview test".to_owned()),
            })
            .unwrap()
            .project;
        // Calling `get_sky_overview` BEFORE `open_project` must NOT even create the index DB!
        let pre = core.get_sky_overview(&project.id).unwrap();
        assert!(pre.constellations.is_empty());
        assert!(!sky_index_exists(&data.path().join("sky"), &project.id));

        // Opening the project runs `activate_project_sky` asynchronously (`5-Q12` (5)) and builds
        // the quarantined generation once.
        core.persistence()
            .open_project(OpenProjectRequest {
                project_id: project.id.clone(),
            })
            .unwrap();
        let sky = sky_app(core.persistence().database_path());
        assert!(
            sky.wait_for_project_indexing(&project.id, std::time::Duration::from_secs(10)),
            "async project-open rebuild should complete within 10 s"
        );
        sky.stop_human_edit_watcher(&project.id);

        let index_path =
            sky_index_artifact_paths(&data.path().join("sky"), &project.id).unwrap()[0].clone();
        let count_generations = || -> (u64, i64) {
            let handle = open_sky_index(&data.path().join("sky"), &project.id).unwrap();
            let active_seq = handle
                .active_generation
                .as_ref()
                .map(|g| g.seq)
                .unwrap_or(0);
            let idx_db = Connection::open(&index_path).unwrap();
            let total: i64 = idx_db
                .query_row("SELECT count(*) FROM sky_generations", [], |r| r.get(0))
                .unwrap();
            (active_seq, total)
        };
        let count_sky_events = || -> i64 {
            let db = Connection::open(core.persistence().database_path()).unwrap();
            db.query_row(
                "SELECT count(*) FROM sky_events WHERE project_id = ?1",
                [&project.id],
                |r| r.get(0),
            )
            .unwrap()
        };

        let (seq_before, total_gens_before) = count_generations();
        let events_before = count_sky_events();
        assert!(seq_before >= 1);

        // Call `get_sky_overview` twice on a project with a quarantined Star AND duplicate Star ID.
        let ov1 = core.get_sky_overview(&project.id).unwrap();
        let ov2 = core.get_sky_overview(&project.id).unwrap();
        assert_eq!(count_generations(), (seq_before, total_gens_before));
        assert_eq!(count_sky_events(), events_before);

        // Quarantined Star is visible without triggering any rebuild.
        assert!(
            ov1.constellations
                .iter()
                .flat_map(|c| c.stars.iter())
                .any(|s| s.id == STAR_BAD && s.state == SkyStarState::Quarantined)
        );
        // Only the REAL duplicate `STAR_DUP` is reported; fenced block & Human notes `STAR_OK` ignored.
        assert_eq!(ov1.duplicate_star_ids.len(), 1);
        assert_eq!(ov1.duplicate_star_ids[0].duplicate_star_id, STAR_DUP);
        assert_eq!(
            ov1.duplicate_star_ids[0].proposed_new_star_id,
            ov2.duplicate_star_ids[0].proposed_new_star_id
        );

        // `sky_notices` reports the monotonic revision counter without writing anything.
        let n1 = core.sky_notices(&project.id).unwrap();
        assert_eq!(n1.revision, ov1.revision);
        assert_eq!(count_generations(), (seq_before, total_gens_before));
        assert_eq!(count_sky_events(), events_before);
        drop(sky);
        rt.block_on(core.shutdown());
    }

    #[test]
    fn async_open_rebuild_exposes_indexing_flag_and_serves_degraded_companion_search() {
        use crate::persistence_service::{CreateProjectRequest, OpenProjectRequest};
        use crate::sky_host::app::COMPANION_SKY_SEARCH;
        use ikore_sky::observatory::{
            ConstellationId, StarId, compute_star_base, render_star_metadata_file,
        };
        use serde_json::json;

        let rt = tokio::runtime::Runtime::new().unwrap();
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("src/order.rs"),
            "pub fn shipping_fee(weight: u32) -> u32 {\n    weight * 5\n}\n",
        )
        .unwrap();
        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".into());
        let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".into());
        let obs = root.join("observatory");
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::write(obs.join("sky.toml"), "format_version = 1\n").unwrap();
        let callout = format!(
            "> [!star] {} · decision\n> Shipping fee multiplies parcel weight by five.",
            star_id.0
        );
        let note = format!(
            "---\ntype: decision\nid: {}\ntitle: Billing decisions\n---\n\
             ## Context\n\nOrder pricing rules.\n\n## Decision\n\n{callout}\n\n## Consequences\n\nLinear fee.\n",
            con_id.0
        );
        fs::write(obs.join("billing/order.md"), &note).unwrap();
        let base = compute_star_base(&callout, &con_id, "Decision");
        fs::write(
            obs.join(".sky/stars").join(format!("{}.md", star_id.0)),
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: star_id.clone(),
                constellation_id: con_id.clone(),
                base,
                author: StarAuthor::Human,
                origin_pulse: None,
                last_pulse: None,
            }),
        )
        .unwrap();

        let core =
            AppCore::initialize(AppPaths::from_data_dir(data.path()), rt.handle().clone()).unwrap();
        let project = core
            .persistence()
            .create_project(CreateProjectRequest {
                workspace_path: root.to_string_lossy().into_owned(),
                name: Some("Async open rebuild test".to_owned()),
            })
            .unwrap()
            .project;
        let sky = sky_app(core.persistence().database_path());

        // Simulate in-flight indexing before any index exists on disk: overview & notices report
        // `is_indexing = true`, and Companion search immediately returns degraded lexical response.
        sky.set_project_indexing(&project.id, true);
        let ov_indexing = core.get_sky_overview(&project.id).unwrap();
        let notices_indexing = core.sky_notices(&project.id).unwrap();
        assert!(ov_indexing.is_indexing);
        assert!(notices_indexing.is_indexing);

        let degraded_empty = sky
            .run_companion_tool(
                &project.id,
                root,
                "msg-1",
                "call-1",
                COMPANION_SKY_SEARCH,
                &json!({ "queries": [{ "type": "project", "query": "shipping fee" }] }),
            )
            .unwrap();
        assert_eq!(degraded_empty["degraded"], "embeddings_unavailable");
        assert!(degraded_empty["warning"].as_str().is_some());
        sky.set_project_indexing(&project.id, false);

        // Now run real async open_project and wait for completion.
        core.persistence()
            .open_project(OpenProjectRequest {
                project_id: project.id.clone(),
            })
            .unwrap();
        assert!(sky.wait_for_project_indexing(&project.id, std::time::Duration::from_secs(10)));
        sky.stop_human_edit_watcher(&project.id);

        let ov_ready = core.get_sky_overview(&project.id).unwrap();
        assert!(!ov_ready.is_indexing);
        assert_eq!(ov_ready.constellations.len(), 1);
        assert_eq!(ov_ready.constellations[0].stars.len(), 1);

        // Simulate subsequent open rebuild while previous SQLite generation is attached: Companion
        // search immediately serves degraded BM25 hits from the existing generation!
        sky.set_project_indexing(&project.id, true);
        let degraded_cached = sky
            .run_companion_tool(
                &project.id,
                root,
                "msg-2",
                "call-2",
                COMPANION_SKY_SEARCH,
                &json!({ "queries": [{ "type": "project", "query": "shipping fee" }] }),
            )
            .unwrap();
        assert_eq!(degraded_cached["degraded"], "embeddings_unavailable");
        let hits = degraded_cached["results"][0]["stars"].as_array().unwrap();
        assert!(
            !hits.is_empty(),
            "expected BM25 hits from existing generation while indexing"
        );
        assert_eq!(hits[0]["id"], star_id.0);
        sky.set_project_indexing(&project.id, false);
        drop(sky);
        rt.block_on(core.shutdown());
    }
}
