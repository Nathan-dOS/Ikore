//! Sky UI model, [`SkyBackend`] trait, and [`CoreSkyBackend`] adapter (`4-Q98`–`4-Q103`).
//!
//! Keeps the GPUI layer strictly presentation-only (`4-Q103`): no `rusqlite`, no `sky_host`
//! internals, and every action delegates through [`SkyBackend`] so tests can inject a fake
//! backend without disk, Git, or Ollama access.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gpui::{AppContext as _, ClipboardItem, Context, Entity, Task};
use ikore_core::AppCore;
use ikore_core::sky_ui::{
    SKY_COVERAGE_GUIDANCE, SkyApplyCompanionFixOutcome, SkyApplyCompanionFixRequest,
    SkyApplySymbolUpdateOutcome, SkyApplySymbolUpdateRequest, SkyApproveDuplicateStarIdOutcome,
    SkyApproveDuplicateStarIdRequest, SkyBranchInventoryView, SkyBranchSwitchOutcomeView,
    SkyBranchSwitchPreviewView, SkyCompanionFixView, SkyConflictResolutionOutcome, SkyConflictSide,
    SkyDirtyWorktreeAction, SkyEditorLifecycleEvent, SkyExecuteBranchSwitchRequest,
    SkyGitImportReportView, SkyHeadWatcherNoticeView, SkyHumanEditNoticeView, SkyNoticesSnapshot,
    SkyProjectOverview, SkyResolveConstellationConflictRequest, SkyResolveJournalOutcome,
    SkyResolveJournalRequest, SkyResolveStarMetadataConflictRequest, SkyRevertHumanEditOutcome,
    SkyRevertHumanEditRequest, SkyStarView, SkyUiError, build_companion_fix_message,
    extract_companion_star_proposal, sky_open_observatory_editor_session,
};
use ikore_editor::TextPosition;

use crate::app_model::{AppModel, AppView};
use crate::session::HeaderNoticeKind;
use crate::text_input::NativeTextInput;

pub(crate) type SkyFuture<T> =
    Pin<Box<dyn Future<Output = Result<T, SkyUiError>> + Send + 'static>>;

/// Backend seam decoupling the Sky UI from [`AppCore`] (`4-Q103`).
pub(crate) trait SkyBackend: Send + Sync {
    fn notices(&self, project_id: String) -> SkyFuture<SkyNoticesSnapshot>;

    fn overview(&self, project_id: String) -> SkyFuture<SkyProjectOverview>;

    fn apply_symbol_update(
        &self,
        project_id: String,
        request: SkyApplySymbolUpdateRequest,
    ) -> SkyFuture<SkyApplySymbolUpdateOutcome>;

    fn resolve_blocked_journal(
        &self,
        project_id: String,
        request: SkyResolveJournalRequest,
    ) -> SkyFuture<SkyResolveJournalOutcome>;

    fn copy_publication_trailer(&self, publication_id: String) -> SkyFuture<String>;

    fn dismiss_human_edit_notice(&self, project_id: String, notice_id: u64) -> SkyFuture<bool>;

    fn keep_git_import_quarantined(&self, project_id: String, generation_seq: u64)
    -> SkyFuture<()>;

    fn open_observatory_editor_session(
        &self,
        constellation_path: String,
    ) -> SkyFuture<Vec<SkyEditorLifecycleEvent>>;

    fn prepare_companion_fix(
        &self,
        project_id: String,
        constellation_path: String,
        star_id: String,
        error_code: Option<String>,
    ) -> SkyFuture<SkyCompanionFixView>;

    fn apply_companion_fix(
        &self,
        project_id: String,
        request: SkyApplyCompanionFixRequest,
    ) -> SkyFuture<SkyApplyCompanionFixOutcome>;

    fn revert_human_edit(
        &self,
        project_id: String,
        request: SkyRevertHumanEditRequest,
    ) -> SkyFuture<SkyRevertHumanEditOutcome>;

    fn list_branches(&self, project_id: String) -> SkyFuture<SkyBranchInventoryView>;

    fn validate_new_branch_name(&self, project_id: String, name: String) -> SkyFuture<()>;

    fn create_branch(&self, project_id: String, name: String) -> SkyFuture<String>;

    fn prepare_branch_switch(
        &self,
        project_id: String,
        target_branch: String,
    ) -> SkyFuture<SkyBranchSwitchPreviewView>;

    fn execute_branch_switch(
        &self,
        project_id: String,
        request: SkyExecuteBranchSwitchRequest,
    ) -> SkyFuture<SkyBranchSwitchOutcomeView>;

    fn resolve_constellation_conflict(
        &self,
        project_id: String,
        request: SkyResolveConstellationConflictRequest,
    ) -> SkyFuture<SkyConflictResolutionOutcome>;

    fn resolve_star_metadata_conflict(
        &self,
        project_id: String,
        request: SkyResolveStarMetadataConflictRequest,
    ) -> SkyFuture<SkyConflictResolutionOutcome>;

    fn approve_duplicate_star_id(
        &self,
        project_id: String,
        request: SkyApproveDuplicateStarIdRequest,
    ) -> SkyFuture<SkyApproveDuplicateStarIdOutcome>;
}

/// Production [`SkyBackend`] delegating directly to [`AppCore`] on the Tokio blocking pool.
pub(crate) struct CoreSkyBackend {
    core: Arc<AppCore>,
}

impl CoreSkyBackend {
    pub(crate) fn new(core: Arc<AppCore>) -> Self {
        Self { core }
    }

    fn worker_error(operation: &str, error: tokio::task::JoinError) -> SkyUiError {
        SkyUiError::new(
            "worker_interrupted",
            format!("Sky {operation} worker interrupted: {error}"),
        )
    }
}

impl SkyBackend for CoreSkyBackend {
    fn notices(&self, project_id: String) -> SkyFuture<SkyNoticesSnapshot> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.sky_notices(&project_id))
                .await
                .map_err(|e| Self::worker_error("notices", e))?
        })
    }

    fn overview(&self, project_id: String) -> SkyFuture<SkyProjectOverview> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.get_sky_overview(&project_id))
                .await
                .map_err(|e| Self::worker_error("overview", e))?
        })
    }

    fn apply_symbol_update(
        &self,
        project_id: String,
        request: SkyApplySymbolUpdateRequest,
    ) -> SkyFuture<SkyApplySymbolUpdateOutcome> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.apply_sky_symbol_update(&project_id, request))
                .await
                .map_err(|e| Self::worker_error("symbol update", e))?
        })
    }

    fn resolve_blocked_journal(
        &self,
        project_id: String,
        request: SkyResolveJournalRequest,
    ) -> SkyFuture<SkyResolveJournalOutcome> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.resolve_sky_blocked_journal(&project_id, request))
                .await
                .map_err(|e| Self::worker_error("journal review", e))?
        })
    }

    fn copy_publication_trailer(&self, publication_id: String) -> SkyFuture<String> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.copy_sky_publication_trailer(&publication_id))
                .await
                .map_err(|e| Self::worker_error("publication trailer", e))?
        })
    }

    fn dismiss_human_edit_notice(&self, project_id: String, notice_id: u64) -> SkyFuture<bool> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    Ok(core.dismiss_sky_human_edit_notice(&project_id, notice_id))
                })
                .await
                .map_err(|e| Self::worker_error("dismiss notice", e))?
        })
    }

    fn keep_git_import_quarantined(
        &self,
        project_id: String,
        generation_seq: u64,
    ) -> SkyFuture<()> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.keep_sky_git_import_quarantined(&project_id, generation_seq);
                    Ok(())
                })
                .await
                .map_err(|e| Self::worker_error("keep quarantined", e))?
        })
    }

    fn open_observatory_editor_session(
        &self,
        constellation_path: String,
    ) -> SkyFuture<Vec<SkyEditorLifecycleEvent>> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.open_sky_observatory_editor_session(&constellation_path)
                })
                .await
                .map_err(|e| Self::worker_error("open observatory editor session", e))?
        })
    }

    fn prepare_companion_fix(
        &self,
        project_id: String,
        constellation_path: String,
        star_id: String,
        error_code: Option<String>,
    ) -> SkyFuture<SkyCompanionFixView> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.prepare_sky_companion_fix(
                        &project_id,
                        &constellation_path,
                        &star_id,
                        error_code.as_deref(),
                    )
                })
                .await
                .map_err(|e| Self::worker_error("companion fix context", e))?
        })
    }

    fn apply_companion_fix(
        &self,
        project_id: String,
        request: SkyApplyCompanionFixRequest,
    ) -> SkyFuture<SkyApplyCompanionFixOutcome> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.apply_sky_companion_fix(&project_id, request))
                .await
                .map_err(|e| Self::worker_error("apply companion fix", e))?
        })
    }

    fn revert_human_edit(
        &self,
        project_id: String,
        request: SkyRevertHumanEditRequest,
    ) -> SkyFuture<SkyRevertHumanEditOutcome> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.revert_sky_human_edit(&project_id, request))
                .await
                .map_err(|e| Self::worker_error("revert human edit", e))?
        })
    }

    fn list_branches(&self, project_id: String) -> SkyFuture<SkyBranchInventoryView> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.list_sky_branches(&project_id))
                .await
                .map_err(|e| Self::worker_error("list branches", e))?
        })
    }

    fn validate_new_branch_name(&self, project_id: String, name: String) -> SkyFuture<()> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.validate_sky_new_branch_name(&project_id, &name))
                .await
                .map_err(|e| Self::worker_error("validate branch", e))?
        })
    }

    fn create_branch(&self, project_id: String, name: String) -> SkyFuture<String> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.create_sky_branch(&project_id, &name))
                .await
                .map_err(|e| Self::worker_error("create branch", e))?
        })
    }

    fn prepare_branch_switch(
        &self,
        project_id: String,
        target_branch: String,
    ) -> SkyFuture<SkyBranchSwitchPreviewView> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.prepare_sky_branch_switch(&project_id, &target_branch))
                .await
                .map_err(|e| Self::worker_error("prepare branch switch", e))?
        })
    }

    fn execute_branch_switch(
        &self,
        project_id: String,
        request: SkyExecuteBranchSwitchRequest,
    ) -> SkyFuture<SkyBranchSwitchOutcomeView> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.execute_sky_branch_switch(&project_id, request))
                .await
                .map_err(|e| Self::worker_error("execute branch switch", e))?
        })
    }

    fn resolve_constellation_conflict(
        &self,
        project_id: String,
        request: SkyResolveConstellationConflictRequest,
    ) -> SkyFuture<SkyConflictResolutionOutcome> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.resolve_sky_constellation_conflict(&project_id, request)
                })
                .await
                .map_err(|e| Self::worker_error("constellation conflict", e))?
        })
    }

    fn resolve_star_metadata_conflict(
        &self,
        project_id: String,
        request: SkyResolveStarMetadataConflictRequest,
    ) -> SkyFuture<SkyConflictResolutionOutcome> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.resolve_sky_star_metadata_conflict(&project_id, request)
                })
                .await
                .map_err(|e| Self::worker_error("star metadata conflict", e))?
        })
    }

    fn approve_duplicate_star_id(
        &self,
        project_id: String,
        request: SkyApproveDuplicateStarIdRequest,
    ) -> SkyFuture<SkyApproveDuplicateStarIdOutcome> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || core.approve_sky_duplicate_star_id(&project_id, request))
                .await
                .map_err(|e| Self::worker_error("approve duplicate star ID", e))?
        })
    }
}

/// Active section inside the existing Vault view (`4-Q98`: no new top-level view).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum VaultSection {
    #[default]
    FilesAndGraph,
    Sky,
}

/// Lifecycle state of an active `[Fix with Companion]` flow (`HE-R06`, `4-Q110`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SkyCompanionFixStatus {
    /// Edit appears to contain a secret (`HE-R10`): nothing is sent, only `[Open file]` is offered.
    SecretBlocked,
    /// Creating a new Companion conversation before sending the sanitized message.
    CreatingConversation { prompt: String },
    /// Conversation could not send immediately (e.g. privacy notice unaccepted, streaming reply,
    /// or no available target); message is left in the composer.
    BlockedInComposer {
        conversation_id: Option<String>,
        reason: String,
        prompt: String,
    },
    /// Message sent to `conversation_id`; waiting for the assistant turn to finish.
    WaitingForReply {
        conversation_id: String,
        baseline_assistant_count: usize,
        prompt: String,
    },
    /// Extracted a fenced `> [!star] <star_id>` block from Companion's reply (editable before `[Apply]`).
    ProposalReady { conversation_id: String },
    /// Companion replied without a valid fenced `> [!star] <star_id>` block.
    NoStarInReply { conversation_id: String },
}

/// Companion fix session staged for explicit human `[Apply]` (`HE-R06`, `4-Q100`, `4-Q110`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingCompanionFix {
    pub(crate) context: SkyCompanionFixView,
    pub(crate) status: SkyCompanionFixStatus,
    pub(crate) proposed_markdown: String,
    pub(crate) applying: bool,
    pub(crate) error: Option<String>,
}

/// Branch selector dropdown + switch preview dialog state (`4-Q101`).
#[derive(Default)]
pub(crate) struct BranchSwitcherState {
    pub(crate) dropdown_open: bool,
    pub(crate) loading: bool,
    pub(crate) inventory: Option<SkyBranchInventoryView>,
    pub(crate) new_branch_input: Option<Entity<NativeTextInput>>,
    pub(crate) new_branch_error: Option<String>,
    pub(crate) preview: Option<SkyBranchSwitchPreviewView>,
    pub(crate) preview_refusal: Option<String>,
    pub(crate) switching: bool,
    /// The choice the keyboard is on, among those the text leaves.
    pub(crate) cursor: usize,
    query: String,
    /// Where the branch is written in the line at the top: the menu opens under it.
    pub(crate) anchor: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    /// The field takes the keyboard when the menu opens, and gives it back when it closes.
    pub(crate) takes_focus: bool,
    pub(crate) return_focus: Option<gpui::FocusHandle>,
}

const NO_REPOSITORY: &str = "There is no Git repository behind this project.";

/// What the branch menu offers for the text in its field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BranchChoice {
    Local(String),
    Remote(String),
    Create(String),
}

impl BranchSwitcherState {
    /// The branches that have the text in their names, the current one first, then the new
    /// branch the text would name.
    pub(crate) fn choices(&self) -> Vec<BranchChoice> {
        let Some(inventory) = &self.inventory else {
            return self
                .new_name()
                .map(BranchChoice::Create)
                .into_iter()
                .collect();
        };
        let query = self.query.trim().to_lowercase();
        let matches = |name: &&String| name.to_lowercase().contains(&query);
        let current = &inventory.current_branch;
        let mut choices: Vec<BranchChoice> = std::iter::once(current)
            .filter(|name| inventory.local_branches.contains(*name))
            .chain(
                inventory
                    .local_branches
                    .iter()
                    .filter(|name| *name != current),
            )
            .filter(matches)
            .cloned()
            .map(BranchChoice::Local)
            .collect();
        choices.extend(
            inventory
                .remote_branches
                .iter()
                .filter(matches)
                .cloned()
                .map(BranchChoice::Remote),
        );
        choices.extend(
            self.new_name()
                .filter(|name| !inventory.local_branches.contains(name))
                .map(BranchChoice::Create),
        );
        choices
    }

    /// The text as the name of a branch: Git takes no spaces.
    fn new_name(&self) -> Option<String> {
        let name = self.query.split_whitespace().collect::<Vec<_>>().join("-");
        (!name.is_empty()).then_some(name)
    }
}

/// UI state for Sky surfaces inside `AppModel`.
#[derive(Default)]
pub(crate) struct SkyUi {
    pub(crate) backend: Option<Arc<dyn SkyBackend>>,
    pub(crate) vault_section: VaultSection,
    pub(crate) project_id: Option<String>,
    pub(crate) overview: Option<SkyProjectOverview>,
    /// Latest lightweight polling snapshot from `sky_notices` (`4-Q112`).
    pub(crate) latest_notices: Option<SkyNoticesSnapshot>,
    /// Revision counter of the last applied `SkyProjectOverview` (`4-Q112`).
    pub(crate) last_overview_revision: Option<u64>,
    pub(crate) loading: bool,
    pub(crate) notices_loading: bool,
    pub(crate) busy: bool,
    pub(crate) selected_constellation_id: Option<String>,
    pub(crate) selected_star_id: Option<String>,
    pub(crate) notice: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) copied_trailer_id: Option<String>,
    pub(crate) seen_head_notices: HashSet<(String, String, String, u64)>,
    pub(crate) seen_human_notice_ids: HashSet<u64>,
    pub(crate) seen_git_import_seqs: HashSet<u64>,
    /// Tracks whether `open_observatory_editor_session` already showed the first-edit English notice
    /// (initialized from `V84` `sky_ui_flags` on startup, `4-Q111`).
    pub(crate) observatory_first_edit_seen: bool,
    /// Notice text shown in the native editor when an Observatory note is open (`HE-R12`, `4-Q100`).
    pub(crate) editor_english_notice: Option<String>,
    /// 1-based linter highlight lines per workspace-relative path (`4-Q100`).
    pub(crate) editor_error_lines: HashMap<String, Vec<u32>>,
    /// Active Companion Star fix proposal waiting for explicit `[Apply]` (`4-Q100`).
    pub(crate) companion_fix: Option<PendingCompanionFix>,
    pub(crate) companion_fix_input: Option<Entity<NativeTextInput>>,
    /// Branch switcher header control and preview modal (`4-Q101`).
    pub(crate) branch_switcher: BranchSwitcherState,
    /// Per-Constellation conflict side choices: `constellation_path -> star_id -> side` (`4-Q101`).
    pub(crate) conflict_choices: HashMap<String, HashMap<String, SkyConflictSide>>,
    /// Last refusal returned by an incoherent conflict resolution (`4-Q101`).
    pub(crate) conflict_error: Option<String>,
    pub(crate) overview_task: Option<Task<()>>,
    pub(crate) notices_task: Option<Task<()>>,
    pub(crate) action_task: Option<Task<()>>,
    pub(crate) branch_task: Option<Task<()>>,
    generation: u64,
    notices_generation: u64,
}

impl SkyUi {
    pub(crate) fn reset_for_project(&mut self, project_id: Option<String>) {
        if self.project_id == project_id {
            return;
        }
        self.project_id = project_id;
        self.overview = None;
        self.latest_notices = None;
        self.last_overview_revision = None;
        self.loading = false;
        self.notices_loading = false;
        self.busy = false;
        self.selected_constellation_id = None;
        self.selected_star_id = None;
        self.notice = None;
        self.error = None;
        self.copied_trailer_id = None;
        self.seen_head_notices.clear();
        self.seen_human_notice_ids.clear();
        self.seen_git_import_seqs.clear();
        self.editor_english_notice = None;
        self.editor_error_lines.clear();
        self.companion_fix = None;
        self.branch_switcher.dropdown_open = false;
        self.branch_switcher.loading = false;
        self.branch_switcher.inventory = None;
        self.branch_switcher.new_branch_error = None;
        self.branch_switcher.preview = None;
        self.branch_switcher.preview_refusal = None;
        self.branch_switcher.switching = false;
        self.conflict_choices.clear();
        self.conflict_error = None;
        self.overview_task = None;
        self.notices_task = None;
        self.action_task = None;
        self.branch_task = None;
        self.generation = self.generation.wrapping_add(1);
        self.notices_generation = self.notices_generation.wrapping_add(1);
    }

    fn sync_error_lines_from_notices(&mut self, notices: &[SkyHumanEditNoticeView]) {
        let mut active_lines: HashMap<String, Vec<u32>> = HashMap::new();
        for notice in notices {
            if !notice.editor_error_lines.is_empty() {
                let entry = active_lines
                    .entry(notice.workspace_relative_path.clone())
                    .or_default();
                for &line in &notice.editor_error_lines {
                    if !entry.contains(&line) {
                        entry.push(line);
                    }
                }
                entry.sort_unstable();
            }
        }
        for (path, lines) in active_lines {
            self.editor_error_lines.insert(path, lines);
        }
    }

    pub(crate) fn apply_notices(&mut self, snapshot: SkyNoticesSnapshot) {
        self.notices_loading = false;
        self.sync_error_lines_from_notices(&snapshot.human_edit_notices);
        if let Some(ov) = self.overview.as_mut()
            && ov.project_id == snapshot.project_id
        {
            ov.is_git_repo = snapshot.is_git_repo;
            ov.current_branch = snapshot.current_branch.clone();
            ov.human_edit_notices = snapshot.human_edit_notices.clone();
            ov.head_watcher_notices = snapshot.head_watcher_notices.clone();
            ov.git_import_reports = snapshot.git_import_reports.clone();
        }
        self.latest_notices = Some(snapshot);
    }

    pub(crate) fn apply_overview(&mut self, overview: SkyProjectOverview) {
        self.loading = false;
        self.error = None;
        // Keep current selection when still present; otherwise pick the first Constellation/Star.
        let con_valid = self
            .selected_constellation_id
            .as_ref()
            .is_some_and(|id| overview.constellations.iter().any(|c| &c.id == id));
        if !con_valid {
            self.selected_constellation_id = overview.constellations.first().map(|c| c.id.clone());
        }
        let star_valid = self.selected_star_id.as_ref().is_some_and(|id| {
            overview
                .constellations
                .iter()
                .flat_map(|c| c.stars.iter())
                .any(|s| &s.id == id)
        });
        if !star_valid {
            self.selected_star_id = self
                .selected_constellation_id
                .as_ref()
                .and_then(|cid| overview.constellations.iter().find(|c| &c.id == cid))
                .and_then(|c| c.stars.first())
                .or_else(|| {
                    overview
                        .constellations
                        .iter()
                        .flat_map(|c| c.stars.iter())
                        .next()
                })
                .map(|s| s.id.clone());
        }
        // Keep per-file linter error highlights in sync with active human-edit notifications.
        self.sync_error_lines_from_notices(&overview.human_edit_notices);
        self.last_overview_revision = Some(overview.revision);
        self.latest_notices = Some(SkyNoticesSnapshot {
            project_id: overview.project_id.clone(),
            revision: overview.revision,
            is_indexing: overview.is_indexing,
            is_git_repo: overview.is_git_repo,
            current_branch: overview.current_branch.clone(),
            human_edit_notices: overview.human_edit_notices.clone(),
            head_watcher_notices: overview.head_watcher_notices.clone(),
            git_import_reports: overview.git_import_reports.clone(),
        });
        self.overview = Some(overview);
    }

    pub(crate) fn is_indexing(&self) -> bool {
        self.latest_notices
            .as_ref()
            .map(|n| n.is_indexing)
            .or_else(|| self.overview.as_ref().map(|o| o.is_indexing))
            .unwrap_or(false)
    }

    pub(crate) fn is_git_repo(&self) -> bool {
        self.latest_notices
            .as_ref()
            .map(|n| n.is_git_repo)
            .or_else(|| self.overview.as_ref().map(|o| o.is_git_repo))
            .unwrap_or(false)
    }

    pub(crate) fn current_branch(&self) -> Option<&str> {
        self.latest_notices
            .as_ref()
            .and_then(|n| n.current_branch.as_deref())
            .or_else(|| {
                self.overview
                    .as_ref()
                    .and_then(|o| o.current_branch.as_deref())
            })
    }

    pub(crate) fn human_edit_notices(&self) -> &[SkyHumanEditNoticeView] {
        if let Some(ref notices) = self.latest_notices {
            &notices.human_edit_notices
        } else if let Some(ref overview) = self.overview {
            &overview.human_edit_notices
        } else {
            &[]
        }
    }

    pub(crate) fn head_watcher_notices(&self) -> &[SkyHeadWatcherNoticeView] {
        if let Some(ref notices) = self.latest_notices {
            &notices.head_watcher_notices
        } else if let Some(ref overview) = self.overview {
            &overview.head_watcher_notices
        } else {
            &[]
        }
    }

    pub(crate) fn git_import_reports(&self) -> &[SkyGitImportReportView] {
        if let Some(ref notices) = self.latest_notices {
            &notices.git_import_reports
        } else if let Some(ref overview) = self.overview {
            &overview.git_import_reports
        } else {
            &[]
        }
    }

    /// Returns `"Sky: indexing"` while an asynchronous project-open rebuild runs (`5-Q12` (5)),
    /// otherwise `"Sky: N% charted"` only when a denominator exists; returns `None` when idle
    /// without a denominator so the UI omits the line completely (`4-Q98`, `4d` obligation).
    pub(crate) fn coverage_line(&self) -> Option<&str> {
        if self.is_indexing() {
            return Some(ikore_core::sky_ui::SKY_INDEXING_LABEL);
        }
        let cov = &self.overview.as_ref()?.coverage;
        if cov.overall_fraction.is_none() || cov.ui_label.trim().is_empty() {
            None
        } else {
            Some(cov.ui_label.as_str())
        }
    }

    /// Discrete fixed guidance line shown once in the Sky section (`4-Q98`).
    pub(crate) fn guidance_text(&self) -> &str {
        self.overview
            .as_ref()
            .map(|o| o.coverage.guidance_message.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(SKY_COVERAGE_GUIDANCE)
    }

    #[cfg(test)]
    pub(crate) fn selected_constellation(
        &self,
    ) -> Option<&ikore_core::sky_ui::SkyConstellationView> {
        let overview = self.overview.as_ref()?;
        let id = self.selected_constellation_id.as_ref()?;
        overview.constellations.iter().find(|c| &c.id == id)
    }

    pub(crate) fn selected_star(&self) -> Option<&SkyStarView> {
        let overview = self.overview.as_ref()?;
        let id = self.selected_star_id.as_ref()?;
        overview
            .constellations
            .iter()
            .flat_map(|c| c.stars.iter())
            .find(|s| &s.id == id)
    }

    pub(crate) fn persistent_red_banners(&self) -> Vec<&SkyHumanEditNoticeView> {
        self.human_edit_notices()
            .iter()
            .filter(|n| n.persistent_red_banner)
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn actionable_human_edit_notices(&self) -> Vec<&SkyHumanEditNoticeView> {
        self.human_edit_notices()
            .iter()
            .filter(|n| !n.persistent_red_banner)
            .collect()
    }

    pub(crate) fn attention_count(&self) -> usize {
        let base = self.human_edit_notices().len() + self.git_import_reports().len();
        let overview_extra = self.overview.as_ref().map_or(0, |overview| {
            overview.blocked_journals.len()
                + overview.constellation_conflicts.len()
                + overview.star_metadata_conflicts.len()
                + overview.duplicate_star_ids.len()
        });
        base + overview_extra
    }

    /// Records opening an Observatory note via the frozen `open_observatory_editor_session`
    /// lifecycle function (`HE-R12`, `4-Q100`).
    pub(crate) fn note_observatory_file_opened(
        &mut self,
        workspace_relative_path: &str,
    ) -> Vec<SkyEditorLifecycleEvent> {
        let norm = workspace_relative_path.replace('\\', "/");
        let Some(constellation_rel) = norm.strip_prefix("observatory/") else {
            self.editor_english_notice = None;
            return Vec::new();
        };
        if constellation_rel.starts_with(".sky/") || !constellation_rel.ends_with(".md") {
            self.editor_english_notice = None;
            return Vec::new();
        }
        let first = !self.observatory_first_edit_seen;
        let events = sky_open_observatory_editor_session(constellation_rel, first);
        if first {
            self.observatory_first_edit_seen = true;
        }
        for event in &events {
            if let SkyEditorLifecycleEvent::NoticeShown(text) = event {
                self.editor_english_notice = Some(text.clone());
            }
        }
        // Keep the instruction visible in the editor header whenever editing an Observatory note (`HE-R12`).
        if self.editor_english_notice.is_none() {
            self.editor_english_notice =
                Some(ikore_core::sky_ui::SKY_INITIAL_ENGLISH_NOTICE.to_owned());
        }
        events
    }
}

impl AppModel {
    #[cfg(test)]
    pub(crate) fn set_sky_backend_for_test(&mut self, backend: Arc<dyn SkyBackend>) {
        self.sky.backend = Some(backend);
    }

    pub(crate) fn select_vault_section(&mut self, section: VaultSection, cx: &mut Context<Self>) {
        self.sky.vault_section = section;
        if section == VaultSection::Sky {
            self.refresh_sky_overview(cx);
        }
        cx.notify();
    }

    pub(crate) fn select_sky_constellation(&mut self, id: String, cx: &mut Context<Self>) {
        self.sky.selected_constellation_id = Some(id.clone());
        if let Some(first_star) = self
            .sky
            .overview
            .as_ref()
            .and_then(|o| o.constellations.iter().find(|c| c.id == id))
            .and_then(|c| c.stars.first())
            .map(|s| s.id.clone())
        {
            self.sky.selected_star_id = Some(first_star);
        }
        cx.notify();
    }

    pub(crate) fn select_sky_star(&mut self, id: String, cx: &mut Context<Self>) {
        self.sky.selected_star_id = Some(id.clone());
        if let Some(con_id) = self
            .sky
            .overview
            .as_ref()
            .and_then(|o| {
                o.constellations
                    .iter()
                    .find(|c| c.stars.iter().any(|s| s.id == id))
            })
            .map(|c| c.id.clone())
        {
            self.sky.selected_constellation_id = Some(con_id);
        }
        cx.notify();
    }

    /// Polls lightweight `sky_notices` on the lifecycle timer (`4-Q112`).
    ///
    /// Never fetches the full `SkyProjectOverview` unless `Vault -> Sky` is currently visible AND
    /// the monotonic project revision changed since the last overview load.
    pub(crate) fn refresh_sky_notices(&mut self, cx: &mut Context<Self>) {
        let project_id = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string);
        self.sky.reset_for_project(project_id.clone());
        let Some(project_id) = project_id else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        if self.sky.notices_loading {
            return;
        }
        self.sky.notices_loading = true;
        self.sky.notices_generation = self.sky.notices_generation.wrapping_add(1);
        let gen_id = self.sky.notices_generation;
        self.sky.notices_task = Some(cx.spawn(async move |this, cx| {
            let result = backend.notices(project_id.clone()).await;
            let _ = this.update(cx, |model, cx| {
                if model.sky.project_id.as_deref() != Some(project_id.as_str())
                    || model.sky.notices_generation != gen_id
                {
                    return;
                }
                model.sky.notices_loading = false;
                if let Ok(snapshot) = result {
                    let revision = snapshot.revision;
                    model.sky.apply_notices(snapshot);
                    model.sync_sky_notifications_into_queue();
                    let sky_visible = model.active_view() == AppView::Vault
                        && model.sky.vault_section == VaultSection::Sky;
                    if sky_visible && model.sky.last_overview_revision != Some(revision) {
                        model.refresh_sky_overview(cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn refresh_sky_overview(&mut self, cx: &mut Context<Self>) {
        let project_id = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string);
        self.sky.reset_for_project(project_id.clone());
        let Some(project_id) = project_id else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        if self.sky.loading {
            return;
        }
        self.sky.loading = true;
        self.sky.generation = self.sky.generation.wrapping_add(1);
        let gen_id = self.sky.generation;
        self.sky.overview_task = Some(cx.spawn(async move |this, cx| {
            let result = backend.overview(project_id.clone()).await;
            let _ = this.update(cx, |model, cx| {
                if model.sky.project_id.as_deref() != Some(project_id.as_str())
                    || model.sky.generation != gen_id
                {
                    return;
                }
                model.sky.loading = false;
                match result {
                    Ok(overview) => {
                        model.sky.apply_overview(overview);
                        model.sync_sky_notifications_into_queue();
                    }
                    Err(err) => {
                        model.sky.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Forwards newly arrived Sky notifications (`HeadWatcherNotice`, `HumanEditNotification`,
    /// `GitImportReport`) into the existing [`crate::session::HeaderNoticeQueue`] (`4-Q99`).
    pub(crate) fn sync_sky_notifications_into_queue(&mut self) {
        let head_notices = self.sky.head_watcher_notices().to_vec();
        let human_notices = self.sky.human_edit_notices().to_vec();
        let git_reports = self.sky.git_import_reports().to_vec();
        for notice in head_notices {
            let key = (
                notice.branch_ref.clone(),
                notice.head_oid.clone(),
                notice.message.clone(),
                notice.recorded_at_ms,
            );
            if self.sky.seen_head_notices.insert(key) {
                self.notifications.queue.push_from(
                    "Sky".into(),
                    HeaderNoticeKind::Notice,
                    notice.message,
                    None,
                );
            }
        }
        for notice in human_notices {
            if self.sky.seen_human_notice_ids.insert(notice.notice_id) {
                let kind = if notice.persistent_red_banner {
                    HeaderNoticeKind::Error
                } else {
                    HeaderNoticeKind::Warning
                };
                self.notifications.queue.push_from(
                    "Sky".into(),
                    kind,
                    format!(
                        "{}: {}",
                        notice.constellation_path, notice.plain_english_summary
                    ),
                    None,
                );
            }
        }
        for report in git_reports {
            if self.sky.seen_git_import_seqs.insert(report.generation_seq) {
                let msg = format!(
                    "{} Author: {}. {} Star(s) quarantined.",
                    report.notice_message,
                    report.git_author,
                    report.quarantined_stars.len()
                );
                self.notifications.queue.push_from(
                    "Sky".into(),
                    HeaderNoticeKind::Warning,
                    msg,
                    None,
                );
            }
        }
    }

    pub(crate) fn apply_sky_symbol_update(
        &mut self,
        request: SkyApplySymbolUpdateRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        self.sky.busy = true;
        self.sky.error = None;
        cx.notify();
        self.sky.action_task = Some(cx.spawn(async move |this, cx| {
            let result = backend
                .apply_symbol_update(project_id.clone(), request)
                .await;
            let _ = this.update(cx, |model, cx| {
                model.sky.busy = false;
                match result {
                    Ok(outcome) => {
                        model.sky.notice = Some(format!("Updated symbol for {}.", outcome.star_id));
                        model.refresh_sky_overview(cx);
                    }
                    Err(err) => {
                        model.sky.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn resolve_sky_blocked_journal(
        &mut self,
        request: SkyResolveJournalRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        self.sky.busy = true;
        self.sky.error = None;
        cx.notify();
        self.sky.action_task = Some(cx.spawn(async move |this, cx| {
            let result = backend
                .resolve_blocked_journal(project_id.clone(), request)
                .await;
            let _ = this.update(cx, |model, cx| {
                model.sky.busy = false;
                match result {
                    Ok(outcome) => {
                        let msg = match outcome.action {
                            ikore_core::sky_ui::SkyJournalAction::KeepCurrentFiles => format!(
                                "Kept current files for journal {} and queued {} note(s) for validation.",
                                outcome.tx_id,
                                outcome.validated_constellations.len()
                            ),
                            ikore_core::sky_ui::SkyJournalAction::RestorePreviousVersion => format!(
                                "Preserved {} file(s) locally and restored {} target(s) for journal {}.",
                                outcome.preserved_files.len(),
                                outcome.restored_targets.len(),
                                outcome.tx_id
                            ),
                        };
                        model.sky.notice = Some(msg);
                        model.refresh_sky_overview(cx);
                    }
                    Err(err) => {
                        model.sky.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn copy_sky_publication_trailer(
        &mut self,
        publication_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        let target_id = publication_id.clone();
        self.sky.action_task = Some(cx.spawn(async move |this, cx| {
            let result = backend.copy_publication_trailer(publication_id).await;
            let _ = this.update(cx, |model, cx| {
                match result {
                    Ok(trailer) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(trailer.clone()));
                        model.sky.copied_trailer_id = Some(target_id);
                        model.sky.notice = Some(format!("Copied: {trailer}"));
                    }
                    Err(err) => {
                        model.sky.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn dismiss_sky_human_edit_notice(&mut self, notice_id: u64, cx: &mut Context<Self>) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        if let Some(overview) = self.sky.overview.as_mut() {
            overview
                .human_edit_notices
                .retain(|n| n.notice_id != notice_id);
        }
        if let Some(notices) = self.sky.latest_notices.as_mut() {
            notices
                .human_edit_notices
                .retain(|n| n.notice_id != notice_id);
        }
        if let Some(backend) = self.sky.backend.clone() {
            self.sky.action_task = Some(cx.spawn(async move |this, cx| {
                let _ = backend
                    .dismiss_human_edit_notice(project_id, notice_id)
                    .await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }));
        }
        cx.notify();
    }

    pub(crate) fn keep_sky_git_import_quarantined(
        &mut self,
        generation_seq: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        if let Some(overview) = self.sky.overview.as_mut() {
            overview
                .git_import_reports
                .retain(|r| r.generation_seq != generation_seq);
        }
        if let Some(notices) = self.sky.latest_notices.as_mut() {
            notices
                .git_import_reports
                .retain(|r| r.generation_seq != generation_seq);
        }
        self.sky.notice = Some("Kept imported Star(s) quarantined.".to_owned());
        if let Some(backend) = self.sky.backend.clone() {
            self.sky.action_task = Some(cx.spawn(async move |this, cx| {
                let _ = backend
                    .keep_git_import_quarantined(project_id, generation_seq)
                    .await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }));
        }
        cx.notify();
    }

    /// Records opening an Observatory file locally for immediate header notice display AND
    /// persists the user-scoped first-edit English notice flag in `V84` (`4-Q111`, `HE-R12`).
    pub(crate) fn record_sky_observatory_file_opened(
        &mut self,
        workspace_relative_path: &str,
        cx: &mut Context<Self>,
    ) {
        let events = self
            .sky
            .note_observatory_file_opened(workspace_relative_path);
        if events.is_empty() {
            return;
        }
        if let Some(backend) = self.sky.backend.clone() {
            let path = workspace_relative_path.to_owned();
            cx.spawn(async move |_, _| {
                let _ = backend.open_observatory_editor_session(path).await;
            })
            .detach();
        }
    }

    /// Opens an Observatory file in Ikore's native editor at the first error line (1-based -> 0-based)
    /// and registers `error_lines` for linter-style underlining (`4-Q99`, `4-Q100`).
    pub(crate) fn open_sky_constellation_file(
        &mut self,
        workspace_relative_path: String,
        error_lines: Vec<u32>,
        cx: &mut Context<Self>,
    ) {
        let norm_path = workspace_relative_path.replace('\\', "/");
        if error_lines.is_empty() {
            self.sky.editor_error_lines.remove(&norm_path);
        } else {
            self.sky
                .editor_error_lines
                .insert(norm_path.clone(), error_lines.clone());
        }
        let cursor = error_lines.first().copied().map(|line| TextPosition {
            line: line.saturating_sub(1) as usize,
            column: 0,
        });
        let tab_open = self
            .workspace
            .read(cx)
            .tab(&workspace_relative_path)
            .is_some();
        let will_restore = tab_open || self.workspace_backend.is_some();
        if !will_restore {
            self.record_sky_observatory_file_opened(&workspace_relative_path, cx);
        }
        self.open_workspace_file_at(workspace_relative_path.clone(), cursor, cx);
        if tab_open {
            let editor = self.workspace.read(cx).editor.clone();
            editor.update(cx, |editor, cx| {
                editor.set_error_lines(error_lines, cx);
            });
        }
        self.select_view(AppView::Workspace, cx);
        cx.notify();
    }

    fn set_companion_fix_input_value(&mut self, value: String, cx: &mut Context<Self>) {
        if let Some(input) = self.sky.companion_fix_input.clone() {
            input.update(cx, |field, cx| {
                field.set_value(value, cx);
            });
        } else {
            let input = cx.new(move |cx| {
                let mut field = NativeTextInput::new(
                    "Proposed Star Markdown (applied only when you click Apply)",
                    cx,
                )
                .multiline()
                .max_rows(8);
                field.set_value(value, cx);
                field
            });
            cx.observe(&input, |model, field, cx| {
                if let Some(pending) = model.sky.companion_fix.as_mut() {
                    pending.proposed_markdown = field.read(cx).value().to_owned();
                }
                cx.notify();
            })
            .detach();
            self.sky.companion_fix_input = Some(input);
        }
    }

    fn place_prompt_in_chat_composer(
        &mut self,
        conversation_id: Option<&str>,
        prompt: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(conv_id) = conversation_id {
            let composer = self.ensure_chat_composer(conv_id, cx);
            composer.update(cx, |field, cx| field.set_value(prompt.to_owned(), cx));
            let is_active = self
                .chat
                .read(cx)
                .active_conversation
                .as_ref()
                .map(AsRef::as_ref)
                == Some(conv_id);
            if is_active {
                self.chat_draft_input
                    .update(cx, |field, cx| field.set_value(prompt.to_owned(), cx));
            }
        } else {
            self.chat_draft_input
                .update(cx, |field, cx| field.set_value(prompt.to_owned(), cx));
        }
    }

    fn attempt_send_sky_companion_prompt(
        &mut self,
        conversation_id: String,
        prompt: String,
        cx: &mut Context<Self>,
    ) {
        let (block_reason, baseline_assistant_count) = {
            let chat = self.chat.read(cx);
            let reason = if self.chat_backend.is_none() {
                Some("Companion chat is unavailable.".to_owned())
            } else if chat.target_deferred_for(&conversation_id) {
                Some("Waiting for the selected model change to finish.".to_owned())
            } else if !chat.disclosure_accepted_for(&conversation_id) {
                Some("Accept the privacy notice in chat before sending.".to_owned())
            } else if chat.is_streaming(&conversation_id) {
                Some("A Companion reply is already in progress.".to_owned())
            } else if chat.is_busy(&conversation_id) {
                Some("Companion is busy with another chat operation.".to_owned())
            } else if !chat.composer_available_for(&conversation_id) {
                Some("Select an available Companion connection or model first.".to_owned())
            } else {
                None
            };
            let count = chat
                .messages_for(&conversation_id)
                .iter()
                .filter(|m| m.role == "assistant")
                .count();
            (reason, count)
        };

        self.place_prompt_in_chat_composer(Some(&conversation_id), &prompt, cx);
        if let Some(reason) = block_reason {
            if let Some(pending) = self.sky.companion_fix.as_mut() {
                pending.status = SkyCompanionFixStatus::BlockedInComposer {
                    conversation_id: Some(conversation_id),
                    reason,
                    prompt,
                };
            }
            return;
        }

        if let Some(pending) = self.sky.companion_fix.as_mut() {
            pending.status = SkyCompanionFixStatus::WaitingForReply {
                conversation_id: conversation_id.clone(),
                baseline_assistant_count,
                prompt: prompt.clone(),
            };
        }
        let started = self.send_chat_message_to(conversation_id.clone(), prompt.clone(), cx);
        if !started {
            self.place_prompt_in_chat_composer(Some(&conversation_id), &prompt, cx);
            if let Some(pending) = self.sky.companion_fix.as_mut() {
                pending.status = SkyCompanionFixStatus::BlockedInComposer {
                    conversation_id: Some(conversation_id),
                    reason: "Could not send automatically right now.".to_owned(),
                    prompt,
                };
            }
        }
    }

    pub(crate) fn sky_companion_chat_creation_finished(
        &mut self,
        created_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let prompt = match self.sky.companion_fix.as_ref().map(|p| &p.status) {
            Some(SkyCompanionFixStatus::CreatingConversation { prompt }) => prompt.clone(),
            _ => return,
        };
        if let Some(conv_id) = created_id {
            self.attempt_send_sky_companion_prompt(conv_id, prompt, cx);
        } else {
            self.place_prompt_in_chat_composer(None, &prompt, cx);
            if let Some(pending) = self.sky.companion_fix.as_mut() {
                pending.status = SkyCompanionFixStatus::BlockedInComposer {
                    conversation_id: None,
                    reason: "Could not start a Companion conversation.".to_owned(),
                    prompt,
                };
            }
        }
    }

    pub(crate) fn note_sky_companion_send_started(
        &mut self,
        conversation_id: &str,
        baseline_assistant_count: usize,
    ) {
        let Some(pending) = self.sky.companion_fix.as_mut() else {
            return;
        };
        if let SkyCompanionFixStatus::BlockedInComposer {
            conversation_id: expected,
            prompt,
            ..
        } = &pending.status
            && expected
                .as_deref()
                .is_none_or(|expected_id| expected_id == conversation_id)
        {
            pending.status = SkyCompanionFixStatus::WaitingForReply {
                conversation_id: conversation_id.to_owned(),
                baseline_assistant_count,
                prompt: prompt.clone(),
            };
        }
    }

    pub(crate) fn sky_companion_send_finished(
        &mut self,
        conversation_id: &str,
        accepted: bool,
        cx: &mut Context<Self>,
    ) {
        let waiting_prompt = match self.sky.companion_fix.as_ref().map(|p| &p.status) {
            Some(SkyCompanionFixStatus::WaitingForReply {
                conversation_id: active_id,
                prompt,
                ..
            }) if active_id == conversation_id => prompt.clone(),
            _ => return,
        };
        if !accepted {
            self.place_prompt_in_chat_composer(Some(conversation_id), &waiting_prompt, cx);
            if let Some(pending) = self.sky.companion_fix.as_mut() {
                pending.status = SkyCompanionFixStatus::BlockedInComposer {
                    conversation_id: Some(conversation_id.to_owned()),
                    reason: "Companion rejected the send request.".to_owned(),
                    prompt: waiting_prompt,
                };
            }
            return;
        }
        self.sync_sky_companion_fix_reply(cx);
    }

    /// Inspects the pending `[Fix with Companion]` conversation once its reply completes and
    /// extracts the last fenced `> [!star] <star_id>` block (`HE-R06`, `4-Q110`).
    pub(crate) fn sync_sky_companion_fix_reply(&mut self, cx: &mut Context<Self>) {
        let (conversation_id, baseline_assistant_count, prompt, star_id) =
            match self.sky.companion_fix.as_ref() {
                Some(pending) => match &pending.status {
                    SkyCompanionFixStatus::WaitingForReply {
                        conversation_id,
                        baseline_assistant_count,
                        prompt,
                    } => (
                        conversation_id.clone(),
                        *baseline_assistant_count,
                        prompt.clone(),
                        pending.context.star_id.clone(),
                    ),
                    _ => return,
                },
                None => return,
            };

        let latest_reply = {
            let chat = self.chat.read(cx);
            if chat.is_streaming(&conversation_id) || chat.is_busy(&conversation_id) {
                return;
            }
            let assistants: Vec<_> = chat
                .messages_for(&conversation_id)
                .iter()
                .filter(|m| m.role == "assistant")
                .collect();
            if assistants.len() <= baseline_assistant_count {
                return;
            }
            let latest = *assistants.last().expect("checked non-empty");
            if matches!(latest.status.as_str(), "pending" | "streaming") {
                return;
            }
            (latest.status.clone(), latest.content.clone())
        };

        let (status_str, reply_text) = latest_reply;
        if status_str != "completed" {
            self.place_prompt_in_chat_composer(Some(&conversation_id), &prompt, cx);
            if let Some(pending) = self.sky.companion_fix.as_mut() {
                pending.status = SkyCompanionFixStatus::BlockedInComposer {
                    conversation_id: Some(conversation_id),
                    reason: format!("Companion reply ended ({status_str})."),
                    prompt,
                };
            }
            cx.notify();
            return;
        }

        if let Some(proposal) = extract_companion_star_proposal(&reply_text, &star_id) {
            self.set_companion_fix_input_value(proposal.clone(), cx);
            if let Some(pending) = self.sky.companion_fix.as_mut() {
                pending.proposed_markdown = proposal;
                pending.error = None;
                pending.status = SkyCompanionFixStatus::ProposalReady { conversation_id };
            }
        } else {
            self.set_companion_fix_input_value(String::new(), cx);
            if let Some(pending) = self.sky.companion_fix.as_mut() {
                pending.proposed_markdown.clear();
                pending.error = None;
                pending.status = SkyCompanionFixStatus::NoStarInReply { conversation_id };
            }
        }
        cx.notify();
    }

    /// Retries sending a `[Fix with Companion]` message currently sitting in the chat composer
    /// (for instance after accepting the privacy notice or when an earlier reply finishes).
    pub(crate) fn retry_send_sky_companion_fix(&mut self, cx: &mut Context<Self>) {
        let (target_conv, prompt) = match self.sky.companion_fix.as_ref().map(|p| &p.status) {
            Some(SkyCompanionFixStatus::BlockedInComposer {
                conversation_id,
                prompt,
                ..
            }) => (conversation_id.clone(), prompt.clone()),
            _ => return,
        };
        let active = target_conv.or_else(|| {
            self.chat
                .read(cx)
                .active_conversation
                .as_ref()
                .map(ToString::to_string)
        });
        if let Some(conv_id) = active {
            self.attempt_send_sky_companion_prompt(conv_id, prompt, cx);
        } else if self.chat_backend.is_some()
            && self.chat.read(cx).project_id.is_some()
            && self.chat.read(cx).panel_target().is_some()
            && self.chat.read(cx).new_conversation_target_available()
        {
            if let Some(pending) = self.sky.companion_fix.as_mut() {
                pending.status = SkyCompanionFixStatus::CreatingConversation { prompt };
            }
            self.create_chat_conversation(cx);
        }
        cx.notify();
    }

    /// Triggers `[Fix with Companion]`, preparing sanitized context via `HE-R10`, opening the
    /// Companion chat, and sending the formatted fix message via `send_chat_message_to` (`HE-R06`, `4-Q110`).
    pub(crate) fn start_sky_companion_fix(
        &mut self,
        constellation_path: String,
        star_id: String,
        error_code: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        self.sky.busy = true;
        self.sky.error = None;
        cx.notify();
        self.sky.action_task = Some(cx.spawn(async move |this, cx| {
            let result = backend
                .prepare_companion_fix(project_id.clone(), constellation_path, star_id, error_code)
                .await;
            let _ = this.update(cx, |model, cx| {
                model.sky.busy = false;
                match result {
                    Ok(ctx) => {
                        model.set_companion_fix_input_value(String::new(), cx);
                        let Some(prompt) = build_companion_fix_message(&ctx) else {
                            // HE-R10 / 4-Q110: secret detected — send nothing and offer only [Open file].
                            model.sky.companion_fix = Some(PendingCompanionFix {
                                context: ctx,
                                status: SkyCompanionFixStatus::SecretBlocked,
                                proposed_markdown: String::new(),
                                applying: false,
                                error: None,
                            });
                            model.select_view(AppView::Chat, cx);
                            cx.notify();
                            return;
                        };

                        model.sky.companion_fix = Some(PendingCompanionFix {
                            context: ctx,
                            status: SkyCompanionFixStatus::CreatingConversation {
                                prompt: prompt.clone(),
                            },
                            proposed_markdown: String::new(),
                            applying: false,
                            error: None,
                        });
                        model.select_view(AppView::Chat, cx);

                        let (active_conv, can_create) = {
                            let chat = model.chat.read(cx);
                            let same_project = chat.project_id.as_ref().map(AsRef::as_ref)
                                == Some(project_id.as_str());
                            let active = if same_project {
                                chat.active_conversation.as_ref().map(ToString::to_string)
                            } else {
                                None
                            };
                            let creatable = model.chat_backend.is_some()
                                && same_project
                                && chat.panel_target().is_some()
                                && chat.new_conversation_target_available()
                                && !chat.busy;
                            (active, creatable)
                        };

                        if let Some(conv_id) = active_conv {
                            model.attempt_send_sky_companion_prompt(conv_id, prompt, cx);
                        } else if can_create {
                            model.create_chat_conversation(cx);
                        } else {
                            model.place_prompt_in_chat_composer(None, &prompt, cx);
                            if let Some(pending) = model.sky.companion_fix.as_mut() {
                                pending.status = SkyCompanionFixStatus::BlockedInComposer {
                                    conversation_id: None,
                                    reason:
                                        "No Companion conversation is ready to send automatically."
                                            .to_owned(),
                                    prompt,
                                };
                            }
                        }
                    }
                    Err(err) => {
                        model.sky.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Explicitly applies the pending Companion Star fix (`4-Q100`, `4-Q110`). Companion never
    /// writes alone; a `human_edit_changed` refusal surfaces as a notification.
    pub(crate) fn apply_pending_sky_companion_fix(&mut self, cx: &mut Context<Self>) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        let Some(pending) = self.sky.companion_fix.as_mut() else {
            return;
        };
        if pending.applying
            || pending.context.send_blocked_for_secret
            || !matches!(pending.status, SkyCompanionFixStatus::ProposalReady { .. })
            || pending.proposed_markdown.trim().is_empty()
        {
            return;
        }
        let request = SkyApplyCompanionFixRequest {
            constellation_path: pending.context.constellation_path.clone(),
            star_id: pending.context.star_id.clone(),
            expected_edit_hash: pending.context.expected_edit_hash.clone(),
            proposed_markdown: pending.proposed_markdown.clone(),
        };
        pending.applying = true;
        pending.error = None;
        cx.notify();
        self.sky.action_task = Some(cx.spawn(async move |this, cx| {
            let result = backend.apply_companion_fix(project_id, request).await;
            let _ = this.update(cx, |model, cx| {
                match result {
                    Ok(outcome) => {
                        model.sky.companion_fix = None;
                        model.sky.notice = Some(format!(
                            "Applied Companion fix to {} as a human edit.",
                            outcome.star_id
                        ));
                        model.refresh_sky_overview(cx);
                    }
                    Err(err) => {
                        let msg = err.message.clone();
                        if err.is_code("human_edit_changed") {
                            model.notifications.queue.push_from(
                                "Sky".into(),
                                HeaderNoticeKind::Warning,
                                msg.clone(),
                                None,
                            );
                        }
                        if let Some(pending) = model.sky.companion_fix.as_mut() {
                            pending.applying = false;
                            pending.error = Some(msg);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn dismiss_pending_sky_companion_fix(&mut self, cx: &mut Context<Self>) {
        self.sky.companion_fix = None;
        cx.notify();
    }

    /// Reverts an invalid Star edit (`HE-R07`, `4-Q100`).
    pub(crate) fn revert_sky_human_edit(
        &mut self,
        request: SkyRevertHumanEditRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        self.sky.busy = true;
        self.sky.error = None;
        cx.notify();
        self.sky.action_task = Some(cx.spawn(async move |this, cx| {
            let result = backend.revert_human_edit(project_id, request).await;
            let _ = this.update(cx, |model, cx| {
                model.sky.busy = false;
                match result {
                    Ok(outcome) => {
                        let msg = outcome.banner_message.unwrap_or_else(|| {
                            format!("Reverted {} to its last valid version.", outcome.star_id)
                        });
                        model.sky.notice = Some(msg);
                        model.refresh_sky_overview(cx);
                    }
                    Err(err) => {
                        model.sky.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    // --- Branch switching & conflicts actions (wired in Step 7, 4-Q101) ---

    pub(crate) fn toggle_sky_branch_dropdown(&mut self, cx: &mut Context<Self>) {
        if self.sky.branch_switcher.dropdown_open {
            self.sky.branch_switcher.dropdown_open = false;
            cx.notify();
            return;
        }
        self.close_dropdown(cx);
        self.sky.branch_switcher.dropdown_open = true;
        self.sky.branch_switcher.takes_focus = true;
        self.sky.branch_switcher.cursor = 0;
        self.sky.branch_switcher.new_branch_error = None;
        if self.sky.branch_switcher.new_branch_input.is_none() {
            let input =
                cx.new(|cx| NativeTextInput::new("Find a branch or name a new one", cx).bare());
            cx.observe(&input, |model, input, cx| {
                let query = input.read(cx).value().to_owned();
                let switcher = &mut model.sky.branch_switcher;
                if switcher.query != query {
                    switcher.query = query;
                    switcher.cursor = 0;
                    switcher.new_branch_error = None;
                }
                cx.notify();
            })
            .detach();
            self.sky.branch_switcher.new_branch_input = Some(input);
        }
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            cx.notify();
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            cx.notify();
            return;
        };
        self.sky.branch_switcher.loading = true;
        cx.notify();
        self.sky.branch_task = Some(cx.spawn(async move |this, cx| {
            let res = backend.list_branches(project_id).await;
            let _ = this.update(cx, |model, cx| {
                model.sky.branch_switcher.loading = false;
                match res {
                    Ok(inv) => model.sky.branch_switcher.inventory = Some(inv),
                    Err(err) => model.sky.error = Some(err.message),
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn close_sky_branch_dropdown(&mut self, cx: &mut Context<Self>) {
        self.sky.branch_switcher.dropdown_open = false;
        cx.notify();
    }

    /// Moves the keyboard along the choices of the branch menu.
    pub(crate) fn step_sky_branch_cursor(&mut self, step: isize, cx: &mut Context<Self>) {
        let last = self.sky.branch_switcher.choices().len().saturating_sub(1);
        let cursor = &mut self.sky.branch_switcher.cursor;
        *cursor = cursor.saturating_add_signed(step).min(last);
        cx.notify();
    }

    /// Goes to a branch, or creates it: either way a preview comes before anything changes.
    pub(crate) fn take_sky_branch(&mut self, choice: BranchChoice, cx: &mut Context<Self>) {
        let switcher = &self.sky.branch_switcher;
        if switcher.loading {
            return;
        }
        let current = switcher
            .inventory
            .as_ref()
            .map(|inventory| inventory.current_branch.clone());
        match choice {
            BranchChoice::Local(name) if Some(&name) == current.as_ref() => {
                self.close_sky_branch_dropdown(cx);
            }
            BranchChoice::Local(name) | BranchChoice::Remote(name) => {
                self.prepare_sky_branch_switch(name, cx);
            }
            BranchChoice::Create(name) => self.create_and_preview_sky_branch(name, cx),
        }
    }

    /// Takes the choice the keyboard is on.
    pub(crate) fn take_sky_branch_at_cursor(&mut self, cx: &mut Context<Self>) {
        let switcher = &self.sky.branch_switcher;
        if let Some(choice) = switcher.choices().get(switcher.cursor).cloned() {
            self.take_sky_branch(choice, cx);
        }
    }

    pub(crate) fn create_and_preview_sky_branch(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            self.sky.branch_switcher.new_branch_error = Some(NO_REPOSITORY.into());
            cx.notify();
            return;
        };
        self.sky.branch_switcher.new_branch_error = None;
        self.sky.branch_switcher.loading = true;
        cx.notify();
        self.sky.branch_task = Some(cx.spawn(async move |this, cx| {
            if let Err(err) = backend
                .validate_new_branch_name(project_id.clone(), name.clone())
                .await
            {
                let _ = this.update(cx, |model, cx| {
                    model.sky.branch_switcher.loading = false;
                    model.sky.branch_switcher.new_branch_error = Some(err.message);
                    cx.notify();
                });
                return;
            }
            let created = backend.create_branch(project_id.clone(), name).await;
            let _ = this.update(cx, |model, cx| {
                model.sky.branch_switcher.loading = false;
                match created {
                    Ok(branch_name) => {
                        if let Some(input) = model.sky.branch_switcher.new_branch_input.clone() {
                            input.update(cx, |field, cx| field.set_value(String::new(), cx));
                        }
                        model.sky.branch_switcher.dropdown_open = false;
                        model.prepare_sky_branch_switch(branch_name, cx);
                    }
                    Err(err) => {
                        if err.is_code("pulsation_running") {
                            model.sky.branch_switcher.dropdown_open = false;
                            model.sky.branch_switcher.preview = None;
                            model.sky.branch_switcher.preview_refusal = Some(err.message);
                        } else {
                            model.sky.branch_switcher.new_branch_error = Some(err.message);
                        }
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn prepare_sky_branch_switch(
        &mut self,
        target_branch: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            self.sky.branch_switcher.new_branch_error = Some(NO_REPOSITORY.into());
            cx.notify();
            return;
        };
        self.sky.branch_switcher.dropdown_open = false;
        self.sky.branch_switcher.loading = true;
        self.sky.branch_switcher.preview = None;
        self.sky.branch_switcher.preview_refusal = None;
        cx.notify();
        self.sky.branch_task = Some(cx.spawn(async move |this, cx| {
            let res = backend
                .prepare_branch_switch(project_id, target_branch)
                .await;
            let _ = this.update(cx, |model, cx| {
                model.sky.branch_switcher.loading = false;
                match res {
                    Ok(preview) => {
                        model.sky.branch_switcher.preview = Some(preview);
                        model.sky.branch_switcher.preview_refusal = None;
                    }
                    Err(err) => {
                        model.sky.branch_switcher.preview = None;
                        model.sky.branch_switcher.preview_refusal = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn cancel_sky_branch_switch(&mut self, cx: &mut Context<Self>) {
        self.sky.branch_switcher.preview = None;
        self.sky.branch_switcher.preview_refusal = None;
        self.sky.branch_switcher.switching = false;
        cx.notify();
    }

    pub(crate) fn confirm_sky_branch_switch(
        &mut self,
        dirty_action: Option<SkyDirtyWorktreeAction>,
        cx: &mut Context<Self>,
    ) {
        if dirty_action == Some(SkyDirtyWorktreeAction::Cancel) {
            self.cancel_sky_branch_switch(cx);
            return;
        }
        if dirty_action == Some(SkyDirtyWorktreeAction::Commit) {
            self.cancel_sky_branch_switch(cx);
            self.open_settings(Some(crate::settings::SettingsPage::Git), cx);
            return;
        }
        let Some(preview) = self.sky.branch_switcher.preview.clone() else {
            return;
        };
        if dirty_action == Some(SkyDirtyWorktreeAction::StashAndSwitch) && !preview.stash_allowed {
            return;
        }
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        let target_branch = preview.target_branch.clone();
        self.sky.branch_switcher.switching = true;
        cx.notify();
        self.sky.branch_task = Some(cx.spawn(async move |this, cx| {
            let res = backend
                .execute_branch_switch(
                    project_id,
                    SkyExecuteBranchSwitchRequest {
                        preview,
                        dirty_action,
                    },
                )
                .await;
            let _ = this.update(cx, |model, cx| {
                model.sky.branch_switcher.switching = false;
                match res {
                    Ok(outcome) => {
                        model.sky.branch_switcher.preview = None;
                        model.sky.branch_switcher.preview_refusal = None;
                        model.sky.notice = Some(outcome.notice_message);
                        model.refresh_sky_overview(cx);
                        model.refresh_vault(true, cx);
                    }
                    Err(err) if err.is_code("switch_context_changed") => {
                        model.notifications.queue.push_from(
                            "Sky".into(),
                            HeaderNoticeKind::Warning,
                            err.message,
                            None,
                        );
                        model.prepare_sky_branch_switch(target_branch, cx);
                    }
                    Err(err) => {
                        model.sky.branch_switcher.preview_refusal = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn set_sky_conflict_choice(
        &mut self,
        constellation_path: String,
        star_id: String,
        side: SkyConflictSide,
        cx: &mut Context<Self>,
    ) {
        self.sky
            .conflict_choices
            .entry(constellation_path)
            .or_default()
            .insert(star_id, side);
        self.sky.conflict_error = None;
        cx.notify();
    }

    pub(crate) fn resolve_sky_constellation_conflict(
        &mut self,
        constellation_path: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        let mut choices: Vec<(String, SkyConflictSide)> = self
            .sky
            .conflict_choices
            .get(&constellation_path)
            .map(|map| map.iter().map(|(k, &v)| (k.clone(), v)).collect())
            .unwrap_or_default();
        choices.sort_by(|a, b| a.0.cmp(&b.0));
        self.sky.busy = true;
        self.sky.conflict_error = None;
        cx.notify();
        let path_copy = constellation_path.clone();
        self.sky.action_task = Some(cx.spawn(async move |this, cx| {
            let res = backend
                .resolve_constellation_conflict(
                    project_id,
                    SkyResolveConstellationConflictRequest {
                        constellation_path,
                        choices,
                    },
                )
                .await;
            let _ = this.update(cx, |model, cx| {
                model.sky.busy = false;
                match res {
                    Ok(outcome) => {
                        model.sky.conflict_choices.remove(&path_copy);
                        model.sky.notice = Some(format!(
                            "Resolved conflict in {path_copy} ({} path(s) staged).",
                            outcome.staged_paths.len()
                        ));
                        model.refresh_sky_overview(cx);
                    }
                    Err(err) => {
                        model.sky.conflict_error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn resolve_sky_star_metadata_conflict(
        &mut self,
        star_id: String,
        side: SkyConflictSide,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        self.sky.busy = true;
        self.sky.conflict_error = None;
        cx.notify();
        let id_copy = star_id.clone();
        self.sky.action_task = Some(cx.spawn(async move |this, cx| {
            let res = backend
                .resolve_star_metadata_conflict(
                    project_id,
                    SkyResolveStarMetadataConflictRequest { star_id, side },
                )
                .await;
            let _ = this.update(cx, |model, cx| {
                model.sky.busy = false;
                match res {
                    Ok(outcome) => {
                        model.sky.notice = Some(format!(
                            "Resolved metadata conflict for {id_copy} ({} path(s) staged).",
                            outcome.staged_paths.len()
                        ));
                        model.refresh_sky_overview(cx);
                    }
                    Err(err) => {
                        model.sky.conflict_error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn approve_sky_duplicate_star_id(
        &mut self,
        request: SkyApproveDuplicateStarIdRequest,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let Some(backend) = self.sky.backend.clone() else {
            return;
        };
        self.sky.busy = true;
        self.sky.error = None;
        cx.notify();
        self.sky.action_task = Some(cx.spawn(async move |this, cx| {
            let res = backend.approve_duplicate_star_id(project_id, request).await;
            let _ = this.update(cx, |model, cx| {
                model.sky.busy = false;
                match res {
                    Ok(outcome) => {
                        model.sky.notice = Some(format!(
                            "Assigned new ID {} (replacing duplicate {}) in {}.",
                            outcome.new_star_id, outcome.old_star_id, outcome.constellation_path
                        ));
                        model.refresh_sky_overview(cx);
                    }
                    Err(err) => {
                        model.sky.error = Some(err.message);
                    }
                }
                cx.notify();
            });
        }));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    use ikore_core::sky_ui::*;

    use super::*;

    #[derive(Default)]
    pub(crate) struct FakeSkyCalls {
        pub(crate) symbol_updates: Vec<SkyApplySymbolUpdateRequest>,
        pub(crate) journal_resolutions: Vec<SkyResolveJournalRequest>,
        pub(crate) copied_trailers: Vec<String>,
        pub(crate) dismissed_notices: Vec<u64>,
        pub(crate) kept_quarantined: Vec<u64>,
        pub(crate) prepared_fixes: Vec<(String, String, Option<String>)>,
        pub(crate) applied_fixes: Vec<SkyApplyCompanionFixRequest>,
        pub(crate) reverts: Vec<SkyRevertHumanEditRequest>,
        pub(crate) validated_branches: Vec<String>,
        pub(crate) created_branches: Vec<String>,
        pub(crate) prepared_switches: Vec<String>,
        pub(crate) executed_switches: Vec<SkyExecuteBranchSwitchRequest>,
        pub(crate) constellation_conflicts: Vec<SkyResolveConstellationConflictRequest>,
        pub(crate) metadata_conflicts: Vec<SkyResolveStarMetadataConflictRequest>,
        pub(crate) approved_duplicates: Vec<SkyApproveDuplicateStarIdRequest>,
        pub(crate) opened_editor_sessions: Vec<String>,
        pub(crate) overview_calls: usize,
        pub(crate) notices_calls: usize,
    }

    pub(crate) struct FakeSkyBackend {
        pub(crate) overview: Mutex<SkyProjectOverview>,
        pub(crate) calls: Mutex<FakeSkyCalls>,
        pub(crate) branches: Mutex<SkyBranchInventoryView>,
        pub(crate) validate_branch_err: Mutex<Option<SkyUiError>>,
        pub(crate) prepare_switch_result:
            Mutex<Option<Result<SkyBranchSwitchPreviewView, SkyUiError>>>,
        pub(crate) execute_switch_results:
            Mutex<Vec<Result<SkyBranchSwitchOutcomeView, SkyUiError>>>,
        pub(crate) companion_fix_ctx: Mutex<Option<SkyCompanionFixView>>,
        pub(crate) apply_fix_err: Mutex<Option<SkyUiError>>,
        pub(crate) conflict_err: Mutex<Option<SkyUiError>>,
    }

    impl FakeSkyBackend {
        pub(crate) fn new(overview: SkyProjectOverview) -> Self {
            Self {
                overview: Mutex::new(overview),
                calls: Mutex::new(FakeSkyCalls::default()),
                branches: Mutex::new(SkyBranchInventoryView {
                    current_branch: "main".to_owned(),
                    local_branches: vec!["main".to_owned(), "feat/billing".to_owned()],
                    remote_branches: vec!["origin/main".to_owned(), "origin/release".to_owned()],
                    offers_new_branch: true,
                }),
                validate_branch_err: Mutex::new(None),
                prepare_switch_result: Mutex::new(None),
                execute_switch_results: Mutex::new(Vec::new()),
                companion_fix_ctx: Mutex::new(None),
                apply_fix_err: Mutex::new(None),
                conflict_err: Mutex::new(None),
            }
        }
    }

    impl SkyBackend for FakeSkyBackend {
        fn notices(&self, _project_id: String) -> SkyFuture<SkyNoticesSnapshot> {
            self.calls.lock().unwrap().notices_calls += 1;
            let ov = self.overview.lock().unwrap().clone();
            let snap = SkyNoticesSnapshot {
                project_id: ov.project_id,
                revision: ov.revision,
                is_indexing: ov.is_indexing,
                is_git_repo: ov.is_git_repo,
                current_branch: ov.current_branch,
                human_edit_notices: ov.human_edit_notices,
                head_watcher_notices: ov.head_watcher_notices,
                git_import_reports: ov.git_import_reports,
            };
            Box::pin(async move { Ok(snap) })
        }

        fn overview(&self, _project_id: String) -> SkyFuture<SkyProjectOverview> {
            self.calls.lock().unwrap().overview_calls += 1;
            let snap = self.overview.lock().unwrap().clone();
            Box::pin(async move { Ok(snap) })
        }

        fn apply_symbol_update(
            &self,
            _project_id: String,
            request: SkyApplySymbolUpdateRequest,
        ) -> SkyFuture<SkyApplySymbolUpdateOutcome> {
            let star_id = request.star_id.clone();
            self.calls.lock().unwrap().symbol_updates.push(request);
            Box::pin(async move {
                Ok(SkyApplySymbolUpdateOutcome {
                    star_id,
                    new_base: "new-base".to_owned(),
                })
            })
        }

        fn resolve_blocked_journal(
            &self,
            _project_id: String,
            request: SkyResolveJournalRequest,
        ) -> SkyFuture<SkyResolveJournalOutcome> {
            let tx_id = request.tx_id.clone();
            let action = request.action;
            self.calls.lock().unwrap().journal_resolutions.push(request);
            Box::pin(async move {
                Ok(SkyResolveJournalOutcome {
                    tx_id,
                    action,
                    validated_constellations: if action == SkyJournalAction::KeepCurrentFiles {
                        vec!["billing/order.md".to_owned()]
                    } else {
                        Vec::new()
                    },
                    preserved_files: if action == SkyJournalAction::RestorePreviousVersion {
                        vec![PathBuf::from("preserve/order.md")]
                    } else {
                        Vec::new()
                    },
                    restored_targets: if action == SkyJournalAction::RestorePreviousVersion {
                        vec!["billing/order.md".to_owned()]
                    } else {
                        Vec::new()
                    },
                })
            })
        }

        fn copy_publication_trailer(&self, publication_id: String) -> SkyFuture<String> {
            self.calls
                .lock()
                .unwrap()
                .copied_trailers
                .push(publication_id.clone());
            Box::pin(async move { Ok(format!("Ikore-Publication: {publication_id}")) })
        }

        fn dismiss_human_edit_notice(
            &self,
            _project_id: String,
            notice_id: u64,
        ) -> SkyFuture<bool> {
            self.calls.lock().unwrap().dismissed_notices.push(notice_id);
            Box::pin(async move { Ok(true) })
        }

        fn keep_git_import_quarantined(
            &self,
            _project_id: String,
            generation_seq: u64,
        ) -> SkyFuture<()> {
            self.calls
                .lock()
                .unwrap()
                .kept_quarantined
                .push(generation_seq);
            Box::pin(async move { Ok(()) })
        }

        fn open_observatory_editor_session(
            &self,
            constellation_path: String,
        ) -> SkyFuture<Vec<SkyEditorLifecycleEvent>> {
            let mut calls = self.calls.lock().unwrap();
            let first = calls.opened_editor_sessions.is_empty();
            calls
                .opened_editor_sessions
                .push(constellation_path.clone());
            let rel = constellation_path
                .replace('\\', "/")
                .trim_start_matches("observatory/")
                .to_owned();
            Box::pin(async move { Ok(sky_open_observatory_editor_session(&rel, first)) })
        }

        fn prepare_companion_fix(
            &self,
            _project_id: String,
            constellation_path: String,
            star_id: String,
            error_code: Option<String>,
        ) -> SkyFuture<SkyCompanionFixView> {
            self.calls.lock().unwrap().prepared_fixes.push((
                constellation_path.clone(),
                star_id.clone(),
                error_code,
            ));
            let ctx =
                self.companion_fix_ctx
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or(SkyCompanionFixView {
                        workspace_relative_path: format!("observatory/{constellation_path}"),
                        constellation_path,
                        star_id,
                        expected_edit_hash: "a".repeat(64),
                        last_valid_markdown: "> [!star] star_A · decision\n> Valid text."
                            .to_owned(),
                        sanitized_edit: Some(
                            "> [!star] star_A · decision\n> Broken text".to_owned(),
                        ),
                        diagnostic:
                            "Review the Star format and apply the suggested fix when ready."
                                .to_owned(),
                        rule_reminder_only: false,
                        send_blocked_for_secret: false,
                    });
            Box::pin(async move { Ok(ctx) })
        }

        fn apply_companion_fix(
            &self,
            _project_id: String,
            request: SkyApplyCompanionFixRequest,
        ) -> SkyFuture<SkyApplyCompanionFixOutcome> {
            let star_id = request.star_id.clone();
            self.calls.lock().unwrap().applied_fixes.push(request);
            let err = self.apply_fix_err.lock().unwrap().clone();
            Box::pin(async move {
                match err {
                    Some(e) => Err(e),
                    None => Ok(SkyApplyCompanionFixOutcome {
                        star_id,
                        new_base: "fixed-base".to_owned(),
                    }),
                }
            })
        }

        fn revert_human_edit(
            &self,
            _project_id: String,
            request: SkyRevertHumanEditRequest,
        ) -> SkyFuture<SkyRevertHumanEditOutcome> {
            let star_id = request.star_id.clone();
            self.calls.lock().unwrap().reverts.push(request);
            Box::pin(async move {
                Ok(SkyRevertHumanEditOutcome {
                    star_id,
                    star_state: SkyStarState::Verified,
                    banner_message: Some("Your edit was preserved in Human notes.".to_owned()),
                    local_preservation_path: Some(PathBuf::from("preserve/reverted.md")),
                })
            })
        }

        fn list_branches(&self, _project_id: String) -> SkyFuture<SkyBranchInventoryView> {
            let inv = self.branches.lock().unwrap().clone();
            Box::pin(async move { Ok(inv) })
        }

        fn validate_new_branch_name(&self, _project_id: String, name: String) -> SkyFuture<()> {
            self.calls.lock().unwrap().validated_branches.push(name);
            let err = self.validate_branch_err.lock().unwrap().clone();
            Box::pin(async move {
                match err {
                    Some(e) => Err(e),
                    None => Ok(()),
                }
            })
        }

        fn create_branch(&self, _project_id: String, name: String) -> SkyFuture<String> {
            self.calls
                .lock()
                .unwrap()
                .created_branches
                .push(name.clone());
            Box::pin(async move { Ok(name) })
        }

        fn prepare_branch_switch(
            &self,
            _project_id: String,
            target_branch: String,
        ) -> SkyFuture<SkyBranchSwitchPreviewView> {
            self.calls
                .lock()
                .unwrap()
                .prepared_switches
                .push(target_branch.clone());
            let res = self
                .prepare_switch_result
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| {
                    Ok(SkyBranchSwitchPreviewView {
                        source_branch: "main".to_owned(),
                        source_oid: "111".to_owned(),
                        target_branch,
                        target_oid: "222".to_owned(),
                        dirty_worktree: false,
                        checkout_fingerprint: "fp-1".to_owned(),
                        stash_allowed: true,
                        distinct_changed_files: 3,
                        distinct_affected_stars: 2,
                        summary_message: "Changes 3 files; 2 Stars will be re-verified".to_owned(),
                    })
                });
            Box::pin(async move { res })
        }

        fn execute_branch_switch(
            &self,
            _project_id: String,
            request: SkyExecuteBranchSwitchRequest,
        ) -> SkyFuture<SkyBranchSwitchOutcomeView> {
            let target = request.preview.target_branch.clone();
            self.calls.lock().unwrap().executed_switches.push(request);
            let mut results = self.execute_switch_results.lock().unwrap();
            let res = if results.is_empty() {
                Ok(SkyBranchSwitchOutcomeView {
                    target_branch: target.clone(),
                    head_oid: "222".to_owned(),
                    reanchored_stars: 2,
                    need_repair_stars: 0,
                    notice_message: format!("Switched to {target}. 2 re-anchored, 0 need repair."),
                })
            } else {
                results.remove(0)
            };
            Box::pin(async move { res })
        }

        fn resolve_constellation_conflict(
            &self,
            _project_id: String,
            request: SkyResolveConstellationConflictRequest,
        ) -> SkyFuture<SkyConflictResolutionOutcome> {
            self.calls
                .lock()
                .unwrap()
                .constellation_conflicts
                .push(request);
            let err = self.conflict_err.lock().unwrap().clone();
            Box::pin(async move {
                match err {
                    Some(e) => Err(e),
                    None => Ok(SkyConflictResolutionOutcome {
                        staged_paths: vec!["observatory/billing/order.md".to_owned()],
                        remaining_quarantined: Vec::new(),
                    }),
                }
            })
        }

        fn resolve_star_metadata_conflict(
            &self,
            _project_id: String,
            request: SkyResolveStarMetadataConflictRequest,
        ) -> SkyFuture<SkyConflictResolutionOutcome> {
            self.calls.lock().unwrap().metadata_conflicts.push(request);
            let err = self.conflict_err.lock().unwrap().clone();
            Box::pin(async move {
                match err {
                    Some(e) => Err(e),
                    None => Ok(SkyConflictResolutionOutcome {
                        staged_paths: vec![
                            "observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md".to_owned(),
                        ],
                        remaining_quarantined: Vec::new(),
                    }),
                }
            })
        }

        fn approve_duplicate_star_id(
            &self,
            _project_id: String,
            request: SkyApproveDuplicateStarIdRequest,
        ) -> SkyFuture<SkyApproveDuplicateStarIdOutcome> {
            let old = request.duplicate_star_id.clone();
            let new = request.approved_new_star_id.clone();
            let path = request.constellation_path.clone();
            self.calls.lock().unwrap().approved_duplicates.push(request);
            Box::pin(async move {
                Ok(SkyApproveDuplicateStarIdOutcome {
                    old_star_id: old,
                    new_star_id: new,
                    constellation_path: path,
                })
            })
        }
    }

    pub(crate) fn empty_overview(is_git_repo: bool) -> SkyProjectOverview {
        SkyProjectOverview {
            project_id: "proj-1".to_owned(),
            revision: 0,
            is_indexing: false,
            is_git_repo,
            current_branch: is_git_repo.then(|| "main".to_owned()),
            coverage: SkyCoverageView {
                overall_fraction: None,
                ui_label: String::new(),
                by_region: Vec::new(),
                guidance_message: SKY_COVERAGE_GUIDANCE.to_owned(),
            },
            constellations: Vec::new(),
            blocked_journals: Vec::new(),
            unbound_receipts: Vec::new(),
            human_edit_notices: Vec::new(),
            head_watcher_notices: Vec::new(),
            git_import_reports: Vec::new(),
            constellation_conflicts: Vec::new(),
            star_metadata_conflicts: Vec::new(),
            duplicate_star_ids: Vec::new(),
        }
    }

    pub(crate) fn populated_overview() -> SkyProjectOverview {
        SkyProjectOverview {
            project_id: "proj-1".to_owned(),
            revision: 1,
            is_indexing: false,
            is_git_repo: true,
            current_branch: Some("main".to_owned()),
            coverage: SkyCoverageView {
                overall_fraction: Some(0.5),
                ui_label: "Sky: 50% charted".to_owned(),
                by_region: vec![
                    ("src/billing".to_owned(), 75),
                    ("src/shipping".to_owned(), 25),
                ],
                guidance_message: SKY_COVERAGE_GUIDANCE.to_owned(),
            },
            constellations: vec![SkyConstellationView {
                id: "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned(),
                relative_path: "billing/order.md".to_owned(),
                workspace_relative_path: "observatory/billing/order.md".to_owned(),
                constellation_type: "component".to_owned(),
                title: "Order billing".to_owned(),
                region: Some("src/billing".to_owned()),
                stars: vec![
                    SkyStarView {
                        id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
                        constellation_id: "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned(),
                        constellation_path: "billing/order.md".to_owned(),
                        workspace_relative_path: "observatory/billing/order.md".to_owned(),
                        heading: "Stars".to_owned(),
                        kind: "behavior".to_owned(),
                        text: "Shipping is added to the subtotal.".to_owned(),
                        state: SkyStarState::Verified,
                        base: Some("base-1".to_owned()),
                        coordinates: vec![SkyCoordinateView {
                            is_primary: true,
                            also_index: None,
                            path: Some("src/billing/order.rs".to_owned()),
                            declared_symbol: Some("crate::billing::old_total".to_owned()),
                            resolved_symbol: Some("crate::billing::compute_total".to_owned()),
                            state: "verified".to_owned(),
                            line: Some(12),
                            has_symbol_update: true,
                        }],
                    },
                    SkyStarView {
                        id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned(),
                        constellation_id: "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned(),
                        constellation_path: "billing/order.md".to_owned(),
                        workspace_relative_path: "observatory/billing/order.md".to_owned(),
                        heading: "Stars".to_owned(),
                        kind: "invariant".to_owned(),
                        text: "Totals stay non-negative.".to_owned(),
                        state: SkyStarState::Quarantined,
                        base: None,
                        coordinates: Vec::new(),
                    },
                ],
            }],
            blocked_journals: vec![
                SkyBlockedJournalView {
                    scope_label: "Project".to_owned(),
                    is_nebula: false,
                    observatory_root: PathBuf::from("/repo/observatory"),
                    tx_id: "tx-proj-1".to_owned(),
                    operation_kind: Some("observatory_publish".to_owned()),
                    phase: Some("committing".to_owned()),
                    blocked_reason:
                        "One or more files changed independently on disk after an interrupted write."
                            .to_owned(),
                    can_restore_previous: true,
                    targets: vec![SkyBlockedJournalTargetView {
                        display_path: "billing/order.md".to_owned(),
                        disk_state_label: "modified independently (third revision)".to_owned(),
                        is_third_revision: true,
                    }],
                },
                SkyBlockedJournalView {
                    scope_label: "Nebula: arch-docs".to_owned(),
                    is_nebula: true,
                    observatory_root: PathBuf::from("/data/nebulas/arch-docs/observatory"),
                    tx_id: "tx-neb-1".to_owned(),
                    operation_kind: Some("observatory_publish".to_owned()),
                    phase: Some("rolling_back".to_owned()),
                    blocked_reason:
                        "One or more files changed independently on disk after an interrupted write."
                            .to_owned(),
                    can_restore_previous: true,
                    targets: vec![SkyBlockedJournalTargetView {
                        display_path: "adr/044.md".to_owned(),
                        disk_state_label: "modified independently (third revision)".to_owned(),
                        is_third_revision: true,
                    }],
                },
            ],
            unbound_receipts: vec![SkyPublicationReceiptView {
                publication_id: "pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned(),
                branch_ref: "main".to_owned(),
                paths: vec!["observatory/billing/order.md".to_owned()],
            }],
            human_edit_notices: vec![
                SkyHumanEditNoticeView {
                    notice_id: 1,
                    constellation_path: "billing/order.md".to_owned(),
                    workspace_relative_path: "observatory/billing/order.md".to_owned(),
                    affected_stars: vec!["star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned()],
                    plain_english_summary:
                        "The line that links this Star to the code appears more than once in the target file, so Ikore can't tell which one."
                            .to_owned(),
                    include_first_time_orientation_card: true,
                    orientation_card_text: Some(SKY_FIRST_TIME_ORIENTATION_CARD.to_owned()),
                    actions: vec![
                        SkyHumanEditAction::OpenFile,
                        SkyHumanEditAction::FixWithCompanion,
                        SkyHumanEditAction::Revert,
                    ],
                    editor_error_lines: vec![16],
                    persistent_red_banner: false,
                    auto_opened_file: false,
                    incident_revision_hash: "a".repeat(64),
                    primary_star_id: Some("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned()),
                    primary_error_code: Some("fp_not_unique".to_owned()),
                },
                SkyHumanEditNoticeView {
                    notice_id: 2,
                    constellation_path: "billing/decisions.md".to_owned(),
                    workspace_relative_path: "observatory/billing/decisions.md".to_owned(),
                    affected_stars: vec!["star_01JDXK3M9Q7Z4V8B2N6C5T1R0F".to_owned()],
                    plain_english_summary: "Your edit was preserved in Human notes.".to_owned(),
                    include_first_time_orientation_card: false,
                    orientation_card_text: None,
                    actions: vec![SkyHumanEditAction::Open],
                    editor_error_lines: vec![18],
                    persistent_red_banner: true,
                    auto_opened_file: false,
                    incident_revision_hash: "b".repeat(64),
                    primary_star_id: Some("star_01JDXK3M9Q7Z4V8B2N6C5T1R0F".to_owned()),
                    primary_error_code: None,
                },
            ],
            head_watcher_notices: vec![SkyHeadWatcherNoticeView {
                branch_ref: "main".to_owned(),
                head_oid: "abc1234".to_owned(),
                message: "HEAD moved externally; revalidated 2 Stars.".to_owned(),
                recorded_at_ms: 1_700_000_000_000,
            }],
            git_import_reports: vec![SkyGitImportReportView {
                generation_seq: 4,
                commit_oid: Some("def5678".to_owned()),
                git_author: "Alice Dev".to_owned(),
                declared_publication_ids: vec!["pub_01JDXK3M9Q7Z4V8B2N6C5T1R0Z".to_owned()],
                accepted_stars: vec!["star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()],
                quarantined_stars: vec!["star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned()],
                quarantined_star_paths: vec![(
                    "star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned(),
                    "observatory/billing/order.md".to_owned(),
                )],
                notice_message: "This change came from git.".to_owned(),
            }],
            constellation_conflicts: Vec::new(),
            star_metadata_conflicts: Vec::new(),
            duplicate_star_ids: Vec::new(),
        }
    }

    #[test]
    fn sky_ui_omits_coverage_line_without_denominator_and_handles_empty_non_git() {
        let mut sky = SkyUi::default();
        sky.apply_overview(empty_overview(false));
        assert_eq!(sky.coverage_line(), None);
        assert_eq!(sky.guidance_text(), SKY_COVERAGE_GUIDANCE);
        assert!(sky.selected_constellation().is_none());
        assert!(sky.selected_star().is_none());
        assert_eq!(sky.attention_count(), 0);
        assert!(!sky.overview.as_ref().unwrap().is_git_repo);
    }

    #[test]
    fn sky_ui_shows_indexing_label_while_async_open_rebuild_runs_and_restores_coverage_after() {
        let mut sky = SkyUi::default();
        let mut indexing = empty_overview(true);
        indexing.is_indexing = true;
        sky.apply_overview(indexing);
        assert!(sky.is_indexing());
        assert_eq!(sky.coverage_line(), Some("Sky: indexing"));

        let mut ready = populated_overview();
        ready.is_indexing = false;
        sky.apply_overview(ready);
        assert!(!sky.is_indexing());
        assert_eq!(sky.coverage_line(), Some("Sky: 50% charted"));

        // Polling notices flipping `is_indexing = true` immediately surfaces `"Sky: indexing"`.
        sky.apply_notices(SkyNoticesSnapshot {
            project_id: "proj-1".to_owned(),
            revision: 2,
            is_indexing: true,
            is_git_repo: true,
            current_branch: Some("main".to_owned()),
            human_edit_notices: Vec::new(),
            head_watcher_notices: Vec::new(),
            git_import_reports: Vec::new(),
        });
        assert_eq!(sky.coverage_line(), Some("Sky: indexing"));
    }

    #[gpui::test]
    fn sky_vault_actions_delegate_to_backend_and_sync_notifications(cx: &mut gpui::TestAppContext) {
        let backend = Arc::new(FakeSkyBackend::new(populated_overview()));
        let (model, visual) = cx.add_window_view(|_, cx| {
            let mut m = AppModel::new_for_test(cx);
            m.set_sky_backend_for_test(backend.clone());
            m.workspace.update(cx, |ws, _| {
                ws.project_id = Some("proj-1".into());
                ws.root_path = Some("/repo".into());
            });
            m.vault.update(cx, |v, _| {
                v.workspace_root = Some("/repo".into());
            });
            m
        });

        model.update(visual, |m, cx| {
            m.select_view(AppView::Vault, cx);
            m.select_vault_section(VaultSection::Sky, cx);
        });
        visual.run_until_parked();

        // Coverage, notifications, and persistent red banner loaded.
        model.read_with(visual, |m, _| {
            assert_eq!(m.sky.coverage_line(), Some("Sky: 50% charted"));
            assert_eq!(m.sky.persistent_red_banners().len(), 1);
            assert_eq!(m.sky.actionable_human_edit_notices().len(), 1);
            assert!(m.sky.actionable_human_edit_notices()[0].include_first_time_orientation_card);
            // HeadWatcherNotice, human-edit notices, and Git import report all forwarded once.
            let history = m.notifications.queue.history();
            assert!(
                history
                    .iter()
                    .any(|n| n.message.contains("HEAD moved externally"))
            );
            assert!(
                history
                    .iter()
                    .any(|n| n.message.contains("This change came from git."))
            );
            assert!(history.iter().any(|n| {
                n.message
                    .contains("Your edit was preserved in Human notes.")
            }));
        });

        // Persistent red banner renders non-modally and Sky section elements exist.
        assert!(visual.debug_bounds("sky-persistent-red-banner:2").is_some());
        assert!(visual.debug_bounds("sky-coverage-label").is_some());
        assert!(visual.debug_bounds("sky-guidance-text").is_some());
        assert!(visual.debug_bounds("sky-journal-keep:tx-proj-1").is_some());
        assert!(
            visual
                .debug_bounds("sky-journal-restore:tx-proj-1")
                .is_some()
        );
        assert!(visual.debug_bounds("sky-journal-keep:tx-neb-1").is_some());
        assert!(visual.debug_bounds("sky-apply-symbol:0").is_some());
        assert!(
            visual
                .debug_bounds("sky-copy-trailer:pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A")
                .is_some()
        );

        // Trigger [Apply symbol update], [Keep current files], [Restore previous version],
        // [Copy publication trailer], and [Keep quarantined].
        model.update(visual, |m, cx| {
            m.apply_sky_symbol_update(
                SkyApplySymbolUpdateRequest {
                    constellation_path: "billing/order.md".to_owned(),
                    star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
                    expected_base: "base-1".to_owned(),
                    is_primary: true,
                    also_index: None,
                    expected_resolved_symbol: Some("crate::billing::compute_total".to_owned()),
                },
                cx,
            );
        });
        visual.run_until_parked();
        model.update(visual, |m, cx| {
            m.resolve_sky_blocked_journal(
                SkyResolveJournalRequest {
                    observatory_root: PathBuf::from("/repo/observatory"),
                    tx_id: "tx-proj-1".to_owned(),
                    action: SkyJournalAction::KeepCurrentFiles,
                    is_nebula: false,
                },
                cx,
            );
        });
        visual.run_until_parked();
        model.update(visual, |m, cx| {
            m.resolve_sky_blocked_journal(
                SkyResolveJournalRequest {
                    observatory_root: PathBuf::from("/data/nebulas/arch-docs/observatory"),
                    tx_id: "tx-neb-1".to_owned(),
                    action: SkyJournalAction::RestorePreviousVersion,
                    is_nebula: true,
                },
                cx,
            );
        });
        visual.run_until_parked();
        model.update(visual, |m, cx| {
            m.copy_sky_publication_trailer("pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned(), cx);
        });
        visual.run_until_parked();
        model.update(visual, |m, cx| {
            m.keep_sky_git_import_quarantined(4, cx);
        });
        visual.run_until_parked();

        let calls = backend.calls.lock().unwrap();
        assert_eq!(calls.symbol_updates.len(), 1);
        assert_eq!(
            calls.symbol_updates[0].expected_resolved_symbol.as_deref(),
            Some("crate::billing::compute_total")
        );
        assert_eq!(calls.journal_resolutions.len(), 2);
        assert_eq!(
            calls.journal_resolutions[0].action,
            SkyJournalAction::KeepCurrentFiles
        );
        assert_eq!(
            calls.journal_resolutions[1].action,
            SkyJournalAction::RestorePreviousVersion
        );
        assert!(calls.journal_resolutions[1].is_nebula);
        assert_eq!(
            calls.copied_trailers,
            vec!["pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()]
        );
        assert_eq!(calls.kept_quarantined, vec![4]);
    }

    #[gpui::test]
    fn sky_vault_empty_coverage_omits_coverage_label_element(cx: &mut gpui::TestAppContext) {
        let backend = Arc::new(FakeSkyBackend::new(empty_overview(false)));
        let (model, visual) = cx.add_window_view(|_, cx| {
            let mut m = AppModel::new_for_test(cx);
            m.set_sky_backend_for_test(backend.clone());
            m.workspace.update(cx, |ws, _| {
                ws.project_id = Some("proj-1".into());
                ws.root_path = Some("/repo".into());
            });
            m.vault.update(cx, |v, _| {
                v.workspace_root = Some("/repo".into());
            });
            m
        });
        model.update(visual, |m, cx| {
            m.select_view(AppView::Vault, cx);
            m.select_vault_section(VaultSection::Sky, cx);
        });
        visual.run_until_parked();

        assert!(
            visual.debug_bounds("sky-coverage-label").is_none(),
            "coverage line must be omitted completely when denominator is absent (4-Q98, 4d)"
        );
        assert!(visual.debug_bounds("sky-guidance-text").is_some());
        assert!(visual.debug_bounds("sky-non-git-note").is_some());
        assert!(visual.debug_bounds("sky-constellations-empty").is_some());
    }

    #[test]
    fn base_changed_stage_failure_checkpoint_preserves_diagnostic_text() {
        let mut state = crate::failure_checkpoint::FailureCheckpointState::default();
        let checkpoint = ikore_core::persistence_service::StageFailureCheckpoint {
            checkpoint_id: "chk-base".into(),
            pulsation_id: "pulse-1".into(),
            project_id: "proj-1".into(),
            feature_name: "Order billing".into(),
            stage: ikore_core::persistence_service::PulsationStage::Code,
            failure_class: "stale_input".into(),
            error_code: "base_changed".into(),
            diagnostic: "The branch moved under this execution. Review it and resume.".into(),
            allow_retry: true,
            allow_revision: false,
            allow_continue_anyway: false,
            revision_stage: None,
            allowed_revision_targets: Vec::new(),
            attempts: 1,
            remaining_extra_invocations: None,
            stage_execution_id: None,
            state_version: 2,
            created_at: "2026-12-05T00:00:00Z".into(),
            scope_request: None,
        };
        state.load_checkpoint(Some(checkpoint));
        assert_eq!(
            state.checkpoint.as_ref().unwrap().diagnostic,
            "The branch moved under this execution. Review it and resume."
        );
        assert!(state.allows(ikore_core::persistence_service::StageFailureDecision::RetryStage));
        assert!(
            state
                .rationale()
                .unwrap()
                .contains("changed under the execution")
        );
    }

    #[test]
    fn observatory_editor_session_emits_notice_before_edit_started_once() {
        let mut ui = SkyUi::default();
        let first = ui.note_observatory_file_opened("observatory/billing.md");
        assert_eq!(
            first,
            vec![
                SkyEditorLifecycleEvent::NoticeShown(SKY_INITIAL_ENGLISH_NOTICE.to_owned()),
                SkyEditorLifecycleEvent::EditStarted("billing.md".to_owned()),
            ]
        );
        assert_eq!(
            ui.editor_english_notice.as_deref(),
            Some(SKY_INITIAL_ENGLISH_NOTICE)
        );

        // Subsequent open skips NoticeShown but retains the English guidance text.
        let second = ui.note_observatory_file_opened("observatory/checkout.md");
        assert_eq!(
            second,
            vec![SkyEditorLifecycleEvent::EditStarted(
                "checkout.md".to_owned()
            )]
        );
        assert_eq!(
            ui.editor_english_notice.as_deref(),
            Some(SKY_INITIAL_ENGLISH_NOTICE)
        );

        // Internal `.sky/` files and non-Observatory paths do not emit Observatory sessions.
        assert!(
            ui.note_observatory_file_opened("observatory/.sky/index.db")
                .is_empty()
        );
        assert!(ui.editor_english_notice.is_none());
        assert!(ui.note_observatory_file_opened("src/lib.rs").is_empty());
        assert!(ui.editor_english_notice.is_none());
    }

    #[gpui::test]
    fn open_sky_constellation_file_moves_cursor_underlines_lines_and_shows_notice(
        cx: &mut gpui::TestAppContext,
    ) {
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        let content = "# Billing\n\n## Stars\nline 4 broken\nline 5 ok\nline 6 broken\n";
        model.update(visual, |m, cx| {
            m.workspace.update(cx, |w, _| {
                w.project_id = Some("proj-sky".into());
                w.root_path = Some("/tmp/proj".into());
                let _ = w.open_tab_evicting(
                    "observatory/billing.md".to_owned(),
                    content.to_owned(),
                    "rev-1".to_owned(),
                );
                // Leave no active tab yet so `select_workspace_tab` restores the tab's content
                // instead of syncing the initially empty `NativeEditor` buffer back into it.
                w.active_relative_path = None;
            });
            m.open_sky_constellation_file("observatory/billing.md".to_owned(), vec![4, 6], cx);
        });
        visual.run_until_parked();

        model.read_with(visual, |m, cx| {
            assert_eq!(m.active_view(), AppView::Workspace);
            let editor = m.workspace.read(cx).editor.read(cx);
            // 1-based line 4 maps to 0-based line 3.
            assert_eq!(editor.buffer.selection().head.line, 3);
            assert_eq!(editor.error_lines(), &[4, 6]);
            assert_eq!(
                m.sky.editor_english_notice.as_deref(),
                Some(SKY_INITIAL_ENGLISH_NOTICE)
            );
            assert!(m.sky.observatory_first_edit_seen);
        });
        assert!(
            visual
                .debug_bounds("workspace-sky-english-notice")
                .is_some(),
            "English notice must appear in the editor before first keystroke (HE-R12, 4-Q100)"
        );
    }

    #[gpui::test]
    fn home_open_project_displays_initial_english_notice(cx: &mut gpui::TestAppContext) {
        let (_model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual.run_until_parked();
        assert!(
            visual.debug_bounds("home-english-notice").is_some(),
            "initial Home presentation must display the English Observatory notice (HE-R12, 4-Q100)"
        );
    }

    struct FakeSkyChatBackend {
        sent: Mutex<Vec<(String, String)>>,
        created_count: Mutex<usize>,
        reply_content: Mutex<String>,
        reply_status: Mutex<String>,
    }

    impl FakeSkyChatBackend {
        fn new(reply_content: &str, reply_status: &str) -> Self {
            Self {
                sent: Mutex::new(Vec::new()),
                created_count: Mutex::new(0),
                reply_content: Mutex::new(reply_content.to_owned()),
                reply_status: Mutex::new(reply_status.to_owned()),
            }
        }

        fn conversation(id: &str) -> ikore_core::chat_service::ChatConversation {
            ikore_core::chat_service::ChatConversation {
                id: id.into(),
                project_id: "proj-sky".into(),
                connection_id: Some("conn-1".into()),
                provider_id: "openai".into(),
                model_id: "gpt-test".into(),
                transport: ikore_core::chat_service::ChatTransportKind::Api,
                cli_backend: None,
                model_profile: None,
                model_source: ikore_core::terminals::CliModelSelectionSource::Default,
                title: "Sky Companion fix".into(),
                connection_available: true,
                created_at: "now".into(),
                updated_at: "now".into(),
            }
        }

        fn assistant_msg(
            conversation_id: &str,
            id: &str,
            ordinal: i64,
            content: &str,
            status: &str,
        ) -> ikore_core::chat_service::ChatMessage {
            ikore_core::chat_service::ChatMessage {
                id: id.into(),
                conversation_id: conversation_id.into(),
                ordinal,
                role: "assistant".into(),
                content: content.into(),
                status: status.into(),
                execution_id: Some(format!("exec-{id}")),
                generation_id: Some(format!("gen-{id}")),
                last_sequence: 1,
                input_tokens: None,
                output_tokens: None,
                estimated_cost_usd: None,
                error_code: None,
                error_message: None,
                target_label: None,
                model_evidence: None,
                created_at: "now".into(),
                updated_at: "now".into(),
            }
        }
    }

    impl crate::chat::ChatBackend for FakeSkyChatBackend {
        fn hydrate(
            &self,
            _: String,
            _: Option<String>,
        ) -> crate::chat::ChatFuture<crate::chat::ChatHydration> {
            Box::pin(async { Err(crate::errors::UiCommandError::worker("unused")) })
        }
        fn load_conversation(
            &self,
            id: String,
        ) -> crate::chat::ChatFuture<ikore_core::chat_service::GetChatConversationResponse>
        {
            Box::pin(async move {
                Ok(ikore_core::chat_service::GetChatConversationResponse {
                    conversation: Self::conversation(&id),
                    messages: Vec::new(),
                    tool_calls: Vec::new(),
                })
            })
        }
        fn create_conversation(
            &self,
            _: String,
            _: ikore_core::chat_service::ChatExecutionTargetRequest,
        ) -> crate::chat::ChatFuture<ikore_core::chat_service::GetChatConversationResponse>
        {
            let mut n = self.created_count.lock().unwrap();
            *n += 1;
            let id = format!("conv-created-{}", *n);
            Box::pin(async move {
                Ok(ikore_core::chat_service::GetChatConversationResponse {
                    conversation: Self::conversation(&id),
                    messages: Vec::new(),
                    tool_calls: Vec::new(),
                })
            })
        }
        fn delete_conversation(&self, _: String) -> crate::chat::ChatFuture<bool> {
            Box::pin(async { Ok(true) })
        }
        fn send_message(
            &self,
            conversation_id: String,
            content: String,
            _: Option<ikore_core::chat_service::ChatExecutionTargetRequest>,
        ) -> crate::chat::ChatFuture<(
            ikore_core::chat_service::SendChatMessageResponse,
            ikore_core::chat_service::GetChatConversationResponse,
        )> {
            let mut sent = self.sent.lock().unwrap();
            sent.push((conversation_id.clone(), content));
            let turn = sent.len();
            let reply = self.reply_content.lock().unwrap().clone();
            let status = self.reply_status.lock().unwrap().clone();
            let msg = Self::assistant_msg(
                &conversation_id,
                &format!("assistant-{turn}"),
                (turn * 2) as i64,
                &reply,
                &status,
            );
            Box::pin(async move {
                Ok((
                    ikore_core::chat_service::SendChatMessageResponse {
                        execution_id: format!("exec-assistant-{turn}"),
                        generation_id: format!("gen-assistant-{turn}"),
                        user_message_id: format!("user-{turn}"),
                        assistant_message_id: msg.id.clone(),
                    },
                    ikore_core::chat_service::GetChatConversationResponse {
                        conversation: Self::conversation(&conversation_id),
                        messages: vec![msg],
                        tool_calls: Vec::new(),
                    },
                ))
            })
        }
        fn cancel_turn(&self, _: String) -> crate::chat::ChatFuture<bool> {
            Box::pin(async { Ok(true) })
        }
        fn turn_snapshot(
            &self,
            _: String,
        ) -> crate::chat::ChatFuture<ikore_core::chat_service::GetChatTurnSnapshotResponse>
        {
            Box::pin(async { Err(crate::errors::UiCommandError::worker("unused")) })
        }
        fn update_conversation_target(
            &self,
            _: String,
            _: ikore_core::chat_service::ChatExecutionTargetRequest,
        ) -> crate::chat::ChatFuture<ikore_core::chat_service::GetChatConversationResponse>
        {
            Box::pin(async { Err(crate::errors::UiCommandError::worker("unused")) })
        }
        fn save_default_target(
            &self,
            _: String,
            _: ikore_core::chat_service::ChatExecutionTargetRequest,
        ) -> crate::chat::ChatFuture<()> {
            Box::pin(async { Ok(()) })
        }
    }

    fn setup_active_chat_conversation(
        model: &mut AppModel,
        chat_backend: Arc<FakeSkyChatBackend>,
        conv_id: &str,
        acknowledge_disclosure: bool,
        streaming: bool,
        cx: &mut Context<AppModel>,
    ) {
        model.workspace.update(cx, |w, _| {
            w.project_id = Some("proj-sky".into());
            w.root_path = Some("/tmp/proj".into());
        });
        model.chat_backend = Some(chat_backend);
        model.chat.update(cx, |chat, _| {
            chat.project_id = Some("proj-sky".into());
            chat.selected_transport = ikore_core::chat_service::ChatTransportKind::Api;
            chat.selected_connection_id = Some("conn-1".into());
            chat.conversations = vec![FakeSkyChatBackend::conversation(conv_id)];
            chat.active_conversation = Some(conv_id.to_owned().into());
            if acknowledge_disclosure && let Some(id) = chat.active_conversation.clone() {
                chat.acknowledge_disclosure_for(&id);
            }
            if streaming {
                chat.messages_by_conversation.insert(
                    conv_id.to_owned(),
                    vec![FakeSkyChatBackend::assistant_msg(
                        conv_id,
                        "assistant-in-flight",
                        1,
                        "Thinking...",
                        "streaming",
                    )],
                );
            }
        });
    }

    #[gpui::test]
    fn companion_fix_sends_to_chat_extracts_last_fenced_star_and_reports_human_edit_changed(
        cx: &mut gpui::TestAppContext,
    ) {
        const STAR_ID: &str = "star_01ARZ3NDEKTSV4RRFFQ69G5FAV";
        let backend = Arc::new(FakeSkyBackend::new(populated_overview()));
        let expected_ctx = SkyCompanionFixView {
            constellation_path: "billing.md".to_owned(),
            workspace_relative_path: "observatory/billing.md".to_owned(),
            star_id: STAR_ID.to_owned(),
            expected_edit_hash: "sha256-before".to_owned(),
            last_valid_markdown: format!("> [!star] {STAR_ID} · decision\n> Valid body."),
            sanitized_edit: Some(format!("> [!star] {STAR_ID} · decision\n> Broken body")),
            diagnostic: "Missing terminal punctuation.".to_owned(),
            rule_reminder_only: false,
            send_blocked_for_secret: false,
        };
        let expected_prompt = build_companion_fix_message(&expected_ctx).unwrap();
        *backend.companion_fix_ctx.lock().unwrap() = Some(expected_ctx);

        let reply_markdown = format!(
            "Here is a first draft:\n```markdown\n> [!star] {STAR_ID} · decision\n> First draft.\n```\n\
             And the final corrected Star:\n```markdown\n> [!star] {STAR_ID} · decision\n> Clean English body.\n```"
        );
        let chat_backend = Arc::new(FakeSkyChatBackend::new(&reply_markdown, "pending"));

        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        model.update(visual, |m, cx| {
            setup_active_chat_conversation(m, chat_backend.clone(), "conv-1", true, false, cx);
            m.set_sky_backend_for_test(backend.clone());
            m.start_sky_companion_fix("billing.md".to_owned(), STAR_ID.to_owned(), None, cx);
        });
        visual.run_until_parked();

        // Exact sanitized message was sent via send_chat_message_to (`4-Q110`).
        let sent = chat_backend.sent.lock().unwrap().clone();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "conv-1");
        assert_eq!(sent[0].1, expected_prompt);

        // While assistant reply is pending/streaming, card waits and hides [Apply].
        assert!(visual.debug_bounds("sky-companion-fix-card").is_some());
        assert!(visual.debug_bounds("sky-companion-fix-apply").is_none());
        assert!(backend.calls.lock().unwrap().applied_fixes.is_empty());

        // Complete the assistant turn: proposal is extracted and [Apply] appears.
        model.update(visual, |m, cx| {
            m.chat.update(cx, |chat, _| {
                for msg in chat.messages_by_conversation.get_mut("conv-1").unwrap() {
                    msg.status = "completed".into();
                }
            });
            m.sync_sky_companion_fix_reply(cx);
        });
        visual.run_until_parked();

        assert!(visual.debug_bounds("sky-companion-fix-apply").is_some());
        model.read_with(visual, |m, _| {
            let pending = m.sky.companion_fix.as_ref().expect("pending fix");
            assert_eq!(
                pending.proposed_markdown,
                format!("> [!star] {STAR_ID} · decision\n> Clean English body.")
            );
        });
        // Companion never writes on its own before clicking [Apply].
        assert!(backend.calls.lock().unwrap().applied_fixes.is_empty());

        // Simulate `human_edit_changed` refusal first: must stay open and push notification.
        *backend.apply_fix_err.lock().unwrap() = Some(SkyUiError::new(
            "human_edit_changed",
            "The file changed on disk since this fix was prepared.",
        ));
        model.update(visual, |m, cx| m.apply_pending_sky_companion_fix(cx));
        visual.run_until_parked();

        model.read_with(visual, |m, _| {
            assert!(m.sky.companion_fix.is_some());
            assert!(
                m.notifications
                    .queue
                    .history()
                    .iter()
                    .any(|n| n.message.contains("changed on disk")),
                "human_edit_changed refusal must surface as a notification (4-Q100)"
            );
        });
        assert!(
            visual
                .debug_bounds("chat-sky-companion-fix-error")
                .is_some()
        );

        // Clear refusal and click [Apply]: succeeds and passes the extracted block.
        *backend.apply_fix_err.lock().unwrap() = None;
        model.update(visual, |m, cx| m.apply_pending_sky_companion_fix(cx));
        visual.run_until_parked();

        model.read_with(visual, |m, _| {
            assert!(m.sky.companion_fix.is_none());
        });
        let applied = &backend.calls.lock().unwrap().applied_fixes;
        assert_eq!(applied.len(), 2);
        assert_eq!(applied[1].expected_edit_hash, "sha256-before");
        assert_eq!(
            applied[1].proposed_markdown,
            format!("> [!star] {STAR_ID} · decision\n> Clean English body.")
        );
    }

    #[gpui::test]
    fn companion_fix_handles_reply_without_star_and_blocked_composer_states(
        cx: &mut gpui::TestAppContext,
    ) {
        const STAR_ID: &str = "star_01ARZ3NDEKTSV4RRFFQ69G5FAV";
        let backend = Arc::new(FakeSkyBackend::new(populated_overview()));
        *backend.companion_fix_ctx.lock().unwrap() = Some(SkyCompanionFixView {
            constellation_path: "billing.md".to_owned(),
            workspace_relative_path: "observatory/billing.md".to_owned(),
            star_id: STAR_ID.to_owned(),
            expected_edit_hash: "sha256-nostar".to_owned(),
            last_valid_markdown: format!("> [!star] {STAR_ID} · decision\n> Valid body."),
            sanitized_edit: Some(format!("> [!star] {STAR_ID} · decision\n> Broken body")),
            diagnostic: "Missing terminal punctuation.".to_owned(),
            rule_reminder_only: false,
            send_blocked_for_secret: false,
        });

        // 1. Reply without any fenced Star block -> shows exact NoStarInReply state + [Open file], no [Apply].
        let chat_no_star = Arc::new(FakeSkyChatBackend::new(
            "Sorry, please add a period at the end of the sentence.",
            "completed",
        ));
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        model.update(visual, |m, cx| {
            setup_active_chat_conversation(m, chat_no_star.clone(), "conv-nostar", true, false, cx);
            m.set_sky_backend_for_test(backend.clone());
            m.start_sky_companion_fix("billing.md".to_owned(), STAR_ID.to_owned(), None, cx);
        });
        visual.run_until_parked();
        assert_eq!(chat_no_star.sent.lock().unwrap().len(), 1);
        assert!(
            visual.debug_bounds("chat-sky-companion-no-star").is_some(),
            "missing fenced Star block must render the no-star message (4-Q110)"
        );
        assert!(visual.debug_bounds("sky-companion-fix-apply").is_none());

        // 2. Unaccepted privacy notice -> nothing sent, message stays in composer, card shows blocked state.
        let chat_blocked = Arc::new(FakeSkyChatBackend::new("unused", "completed"));
        model.update(visual, |m, cx| {
            setup_active_chat_conversation(
                m,
                chat_blocked.clone(),
                "conv-privacy",
                false,
                false,
                cx,
            );
            m.start_sky_companion_fix("billing.md".to_owned(), STAR_ID.to_owned(), None, cx);
        });
        visual.run_until_parked();
        assert!(chat_blocked.sent.lock().unwrap().is_empty());
        assert!(
            visual
                .debug_bounds("chat-sky-companion-blocked-composer")
                .is_some()
        );
        model.read_with(visual, |m, cx| {
            let composer = m.chat_composer_for("conv-privacy").expect("composer");
            assert!(composer.read(cx).value().contains(STAR_ID));
            assert!(matches!(
                m.sky.companion_fix.as_ref().map(|p| &p.status),
                Some(SkyCompanionFixStatus::BlockedInComposer { .. })
            ));
        });

        // 3. Streaming conversation -> nothing sent, message stays in composer.
        let chat_streaming = Arc::new(FakeSkyChatBackend::new("unused", "completed"));
        model.update(visual, |m, cx| {
            setup_active_chat_conversation(
                m,
                chat_streaming.clone(),
                "conv-stream",
                true,
                true,
                cx,
            );
            m.start_sky_companion_fix("billing.md".to_owned(), STAR_ID.to_owned(), None, cx);
        });
        visual.run_until_parked();
        assert!(chat_streaming.sent.lock().unwrap().is_empty());
        model.read_with(visual, |m, cx| {
            let composer = m.chat_composer_for("conv-stream").expect("composer");
            assert!(composer.read(cx).value().contains(STAR_ID));
        });

        // 4. No active conversation -> automatically creates a new conversation and stages prompt.
        let chat_create = Arc::new(FakeSkyChatBackend::new("unused", "completed"));
        model.update(visual, |m, cx| {
            m.chat_backend = Some(chat_create.clone());
            m.chat.update(cx, |chat, _| {
                chat.project_id = Some("proj-sky".into());
                chat.selected_transport = ikore_core::chat_service::ChatTransportKind::Api;
                chat.selected_connection_id = Some("conn-1".into());
                chat.conversations.clear();
                chat.active_conversation = None;
                chat.messages_by_conversation.clear();
            });
            m.start_sky_companion_fix("billing.md".to_owned(), STAR_ID.to_owned(), None, cx);
        });
        visual.run_until_parked();
        assert_eq!(*chat_create.created_count.lock().unwrap(), 1);
        model.read_with(visual, |m, cx| {
            assert_eq!(
                m.chat
                    .read(cx)
                    .active_conversation
                    .as_ref()
                    .map(AsRef::as_ref),
                Some("conv-created-1")
            );
            let composer = m.chat_composer_for("conv-created-1").expect("new composer");
            assert!(composer.read(cx).value().contains(STAR_ID));
        });
    }

    #[gpui::test]
    fn companion_fix_blocks_secret_and_shows_rule_reminder_without_applying(
        cx: &mut gpui::TestAppContext,
    ) {
        let backend = Arc::new(FakeSkyBackend::new(populated_overview()));
        let chat_backend = Arc::new(FakeSkyChatBackend::new("unused", "pending"));
        *backend.companion_fix_ctx.lock().unwrap() = Some(SkyCompanionFixView {
            constellation_path: "billing.md".to_owned(),
            workspace_relative_path: "observatory/billing.md".to_owned(),
            star_id: "star_01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
            expected_edit_hash: "sha256-secret".to_owned(),
            last_valid_markdown: "> [!star] star_01ARZ3NDEKTSV4RRFFQ69G5FAV · decision\n> Body."
                .to_owned(),
            sanitized_edit: None,
            diagnostic: "A note contains text that looks like a secret.".to_owned(),
            rule_reminder_only: false,
            send_blocked_for_secret: true,
        });
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        model.update(visual, |m, cx| {
            setup_active_chat_conversation(m, chat_backend.clone(), "conv-sec", true, false, cx);
            m.set_sky_backend_for_test(backend.clone());
            m.start_sky_companion_fix(
                "billing.md".to_owned(),
                "star_01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
                None,
                cx,
            );
        });
        visual.run_until_parked();

        assert!(
            chat_backend.sent.lock().unwrap().is_empty(),
            "secret-blocked fix must NEVER send a chat message (4-Q110, HE-R10)"
        );
        assert!(
            visual
                .debug_bounds("chat-sky-companion-secret-blocked")
                .is_some()
        );
        assert!(
            visual.debug_bounds("sky-companion-fix-apply").is_none(),
            "secret-blocked fix must hide [Apply]"
        );
        model.update(visual, |m, cx| {
            m.apply_pending_sky_companion_fix(cx);
        });
        visual.run_until_parked();
        assert!(backend.calls.lock().unwrap().applied_fixes.is_empty());

        // Rule-reminder-only case (non-English edit, HE-R06): sends ONLY rule + last valid version.
        *backend.companion_fix_ctx.lock().unwrap() = Some(SkyCompanionFixView {
            constellation_path: "billing.md".to_owned(),
            workspace_relative_path: "observatory/billing.md".to_owned(),
            star_id: "star_01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
            expected_edit_hash: "sha256-lang".to_owned(),
            last_valid_markdown: "> [!star] star_01ARZ3NDEKTSV4RRFFQ69G5FAV · decision\n> Body."
                .to_owned(),
            sanitized_edit: Some("Rascunho em portugues proibido.".to_owned()),
            diagnostic: "All Observatory documentation must be written in English.".to_owned(),
            rule_reminder_only: true,
            send_blocked_for_secret: false,
        });
        model.update(visual, |m, cx| {
            m.start_sky_companion_fix(
                "billing.md".to_owned(),
                "star_01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
                Some("english_required".to_owned()),
                cx,
            );
        });
        visual.run_until_parked();
        let sent = chat_backend.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].1.contains(SKY_INITIAL_ENGLISH_NOTICE));
        assert!(!sent[0].1.contains("Rascunho em portugues"));
        drop(sent);
        assert!(
            visual
                .debug_bounds("chat-sky-companion-rule-reminder")
                .is_some()
        );
        model.update(visual, |m, cx| {
            m.revert_sky_human_edit(
                SkyRevertHumanEditRequest {
                    constellation_path: "billing.md".to_owned(),
                    star_id: "star_01ARZ3NDEKTSV4RRFFQ69G5FAV".to_owned(),
                    incident_revision_hash: "sha256-lang".to_owned(),
                },
                cx,
            );
        });
        visual.run_until_parked();
        assert_eq!(backend.calls.lock().unwrap().reverts.len(), 1);
    }

    fn sample_preview(dirty_worktree: bool, stash_allowed: bool) -> SkyBranchSwitchPreviewView {
        SkyBranchSwitchPreviewView {
            source_branch: "main".to_owned(),
            source_oid: "1111111".to_owned(),
            target_branch: "feat/billing".to_owned(),
            target_oid: "2222222".to_owned(),
            dirty_worktree,
            checkout_fingerprint: "fp-abc".to_owned(),
            stash_allowed,
            distinct_changed_files: 3,
            distinct_affected_stars: 2,
            summary_message: "3 files changed; 2 Stars affected.".to_owned(),
        }
    }

    #[gpui::test]
    fn branch_selector_hidden_on_non_git_and_validates_new_branch_names(
        cx: &mut gpui::TestAppContext,
    ) {
        let non_git = Arc::new(FakeSkyBackend::new(empty_overview(false)));
        let (model, visual) = cx.add_window_view(|_, cx| {
            let mut m = AppModel::new_for_test(cx);
            m.set_sky_backend_for_test(non_git.clone());
            m.workspace.update(cx, |w, _| {
                w.project_id = Some("proj-ng".into());
                w.root_path = Some("/tmp/ng".into());
            });
            // The Home has no menu of branches (`R78`).
            m.select_view(crate::AppView::Vault, cx);
            m
        });
        model.update(visual, |m, cx| m.refresh_sky_overview(cx));
        visual.run_until_parked();
        assert!(
            visual.debug_bounds("sky-branch-selector").is_none(),
            "non-Git checkout must hide the header branch selector"
        );

        let git_backend = Arc::new(FakeSkyBackend::new(populated_overview()));
        model.update(visual, |m, cx| {
            m.set_sky_backend_for_test(git_backend.clone());
            m.refresh_sky_overview(cx);
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("sky-branch-selector").is_some());

        model.update(visual, |m, cx| m.toggle_sky_branch_dropdown(cx));
        visual.run_until_parked();
        assert!(visual.debug_bounds("sky-branch-dropdown").is_some());
        model.read_with(visual, |m, _| {
            let inv = m.sky.branch_switcher.inventory.as_ref().unwrap();
            assert_eq!(inv.local_branches, vec!["main", "feat/billing"]);
            assert_eq!(inv.remote_branches, vec!["origin/main", "origin/release"]);
        });

        // Invalid branch name surfaces validation error and never calls `create_branch`.
        *git_backend.validate_branch_err.lock().unwrap() = Some(SkyUiError::new(
            "invalid_branch_name",
            "Branch name cannot contain spaces.",
        ));
        model.update(visual, |m, cx| {
            m.create_and_preview_sky_branch("bad name".to_owned(), cx);
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("sky-new-branch-error").is_some());
        assert!(
            git_backend
                .calls
                .lock()
                .unwrap()
                .created_branches
                .is_empty()
        );

        // Valid branch name calls `create_branch` and opens switch preview.
        *git_backend.validate_branch_err.lock().unwrap() = None;
        *git_backend.prepare_switch_result.lock().unwrap() = Some(Ok(sample_preview(false, true)));
        model.update(visual, |m, cx| {
            m.create_and_preview_sky_branch("feat/new-branch".to_owned(), cx);
        });
        visual.run_until_parked();
        assert_eq!(
            git_backend.calls.lock().unwrap().created_branches,
            vec!["feat/new-branch"]
        );
        assert_eq!(
            git_backend.calls.lock().unwrap().prepared_switches,
            vec!["feat/new-branch"]
        );
        assert!(visual.debug_bounds("sky-branch-preview-modal").is_some());
    }

    #[gpui::test]
    fn branch_switch_preview_handles_dirty_stash_hold_pulsation_and_context_changed(
        cx: &mut gpui::TestAppContext,
    ) {
        let backend = Arc::new(FakeSkyBackend::new(populated_overview()));
        let (model, visual) = cx.add_window_view(|_, cx| {
            let mut m = AppModel::new_for_test(cx);
            m.set_sky_backend_for_test(backend.clone());
            m.workspace.update(cx, |w, _| {
                w.project_id = Some("proj-git".into());
                w.root_path = Some("/tmp/repo".into());
            });
            m
        });
        model.update(visual, |m, cx| m.refresh_sky_overview(cx));
        visual.run_until_parked();

        // 1) Writing execution (`pulsation_running`) shows refusal modal instead of preview.
        *backend.prepare_switch_result.lock().unwrap() = Some(Err(SkyUiError::new(
            "pulsation_running",
            "Wait for the active writing execution to finish before switching branches.",
        )));
        model.update(visual, |m, cx| {
            m.prepare_sky_branch_switch("feat/billing".to_owned(), cx);
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("sky-branch-refusal-modal").is_some());
        assert!(visual.debug_bounds("sky-branch-preview-modal").is_none());

        // 2) Dirty tree with `stash_allowed = false` disables stash and shows `execution_holds_files`.
        *backend.prepare_switch_result.lock().unwrap() = Some(Ok(sample_preview(true, false)));
        model.update(visual, |m, cx| {
            m.prepare_sky_branch_switch("feat/billing".to_owned(), cx);
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("sky-branch-preview-modal").is_some());
        assert!(visual.debug_bounds("sky-branch-holds-files").is_some());
        assert!(visual.debug_bounds("sky-branch-commit").is_some());
        assert!(visual.debug_bounds("sky-branch-cancel").is_some());
        model.update(visual, |m, cx| {
            m.confirm_sky_branch_switch(Some(SkyDirtyWorktreeAction::StashAndSwitch), cx);
        });
        visual.run_until_parked();
        assert!(
            backend.calls.lock().unwrap().executed_switches.is_empty(),
            "Stash and switch must be ignored when stash_allowed = false (4-Q101)"
        );

        // 3) `[Commit]` closes preview and opens Settings -> Git.
        model.update(visual, |m, cx| {
            m.confirm_sky_branch_switch(Some(SkyDirtyWorktreeAction::Commit), cx);
        });
        visual.run_until_parked();
        model.read_with(visual, |m, _| {
            assert!(m.sky.branch_switcher.preview.is_none());
            assert!(m.settings_modal.open);
        });

        // 4) Dirty tree with `stash_allowed = true`: `switch_context_changed` reopens preview,
        //    then second confirmation executes cleanly with exact preview shown.
        let dirty_ok = sample_preview(true, true);
        *backend.prepare_switch_result.lock().unwrap() = Some(Ok(dirty_ok.clone()));
        *backend.execute_switch_results.lock().unwrap() = vec![
            Err(SkyUiError::new(
                "switch_context_changed",
                "The repository changed after the preview was calculated.",
            )),
            Ok(SkyBranchSwitchOutcomeView {
                target_branch: "feat/billing".to_owned(),
                head_oid: "2222222".to_owned(),
                reanchored_stars: 2,
                need_repair_stars: 0,
                notice_message: "Switched to feat/billing.".to_owned(),
            }),
        ];
        model.update(visual, |m, cx| {
            m.close_settings(false, cx);
            m.prepare_sky_branch_switch("feat/billing".to_owned(), cx);
        });
        visual.run_until_parked();
        let before_prepare_count = backend.calls.lock().unwrap().prepared_switches.len();
        model.update(visual, |m, cx| {
            m.confirm_sky_branch_switch(Some(SkyDirtyWorktreeAction::StashAndSwitch), cx);
        });
        visual.run_until_parked();
        assert_eq!(
            backend.calls.lock().unwrap().prepared_switches.len(),
            before_prepare_count + 1,
            "switch_context_changed must automatically reopen the preview (4-Q101)"
        );
        assert!(visual.debug_bounds("sky-branch-preview-modal").is_some());

        model.update(visual, |m, cx| {
            m.confirm_sky_branch_switch(Some(SkyDirtyWorktreeAction::StashAndSwitch), cx);
        });
        visual.run_until_parked();
        let executed = &backend.calls.lock().unwrap().executed_switches;
        assert_eq!(executed.len(), 2);
        assert_eq!(executed[1].preview, dirty_ok);
        assert_eq!(
            executed[1].dirty_action,
            Some(SkyDirtyWorktreeAction::StashAndSwitch)
        );
    }

    #[gpui::test]
    fn conflicts_and_duplicate_star_id_resolution_flow(cx: &mut gpui::TestAppContext) {
        let mut overview = populated_overview();
        overview.constellation_conflicts = vec![SkyConstellationConflictView {
            constellation_path: "billing/order.md".to_owned(),
            workspace_relative_path: "observatory/billing/order.md".to_owned(),
            stars: vec![
                SkyStarConflictSideView {
                    star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
                    ours_callout: Some("Ours text".to_owned()),
                    theirs_callout: Some("Theirs text".to_owned()),
                },
                SkyStarConflictSideView {
                    star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned(),
                    ours_callout: Some("Ours kept".to_owned()),
                    theirs_callout: None,
                },
            ],
        }];
        overview.star_metadata_conflicts = vec![SkyStarMetadataConflictView {
            star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
            ours_summary: "status: verified (ours)".to_owned(),
            theirs_summary: "status: stale (theirs)".to_owned(),
            disk_callout: Some("Keep verified?".to_owned()),
        }];
        overview.duplicate_star_ids = vec![SkyDuplicateStarIdView {
            duplicate_star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
            constellation_path: "billing/order.md".to_owned(),
            workspace_relative_path: "observatory/billing/order.md".to_owned(),
            occurrence_index: 1,
            proposed_new_star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T9NEW".to_owned(),
        }];

        let backend = Arc::new(FakeSkyBackend::new(overview));
        let (model, visual) = cx.add_window_view(|_, cx| {
            let mut m = AppModel::new_for_test(cx);
            m.set_sky_backend_for_test(backend.clone());
            m.workspace.update(cx, |w, _| {
                w.project_id = Some("proj-conf".into());
                w.root_path = Some("/tmp/repo".into());
            });
            m.vault.update(cx, |v, _| {
                v.workspace_root = Some("/tmp/repo".into());
            });
            m
        });
        model.update(visual, |m, cx| {
            m.select_view(AppView::Vault, cx);
            m.select_vault_section(VaultSection::Sky, cx);
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("sky-conflicts-panel").is_some());

        // Incoherent Constellation choice refusal surfaces inline (`sky-conflict-error`).
        *backend.conflict_err.lock().unwrap() = Some(SkyUiError::new(
            "incoherent_conflict_choice",
            "Selected sides produce inconsistent Star links.",
        ));
        model.update(visual, |m, cx| {
            m.set_sky_conflict_choice(
                "billing/order.md".to_owned(),
                "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
                SkyConflictSide::Ours,
                cx,
            );
            m.set_sky_conflict_choice(
                "billing/order.md".to_owned(),
                "star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned(),
                SkyConflictSide::Theirs,
                cx,
            );
            m.resolve_sky_constellation_conflict("billing/order.md".to_owned(), cx);
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("sky-conflict-error").is_some());

        // Clear refusal -> resolve Constellation conflict, Star metadata conflict, and approve duplicate ID.
        *backend.conflict_err.lock().unwrap() = None;
        model.update(visual, |m, cx| {
            m.resolve_sky_constellation_conflict("billing/order.md".to_owned(), cx);
        });
        visual.run_until_parked();
        model.update(visual, |m, cx| {
            m.resolve_sky_star_metadata_conflict(
                "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
                SkyConflictSide::Ours,
                cx,
            );
        });
        visual.run_until_parked();
        model.update(visual, |m, cx| {
            m.approve_sky_duplicate_star_id(
                SkyApproveDuplicateStarIdRequest {
                    constellation_path: "billing/order.md".to_owned(),
                    duplicate_star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
                    occurrence_index: 1,
                    approved_new_star_id: "star_01JDXK3M9Q7Z4V8B2N6C5T9NEW".to_owned(),
                },
                cx,
            );
        });
        visual.run_until_parked();

        // Incoherent metadata conflict refusal also displays error.
        *backend.conflict_err.lock().unwrap() = Some(SkyUiError::new(
            "star_metadata_conflict",
            "Metadata side does not match the Star state on disk.",
        ));
        model.update(visual, |m, cx| {
            m.resolve_sky_star_metadata_conflict(
                "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned(),
                SkyConflictSide::Theirs,
                cx,
            );
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("sky-conflict-error").is_some());

        let calls = backend.calls.lock().unwrap();
        assert_eq!(calls.constellation_conflicts.len(), 2);
        assert_eq!(calls.metadata_conflicts.len(), 2);
        assert_eq!(calls.approved_duplicates.len(), 1);
        assert_eq!(
            calls.approved_duplicates[0].approved_new_star_id,
            "star_01JDXK3M9Q7Z4V8B2N6C5T9NEW"
        );
    }

    #[gpui::test]
    fn lifecycle_polls_sky_notices_and_fetches_overview_only_when_sky_visible_or_revision_changes(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut ov = populated_overview();
        ov.revision = 1;
        let backend = Arc::new(FakeSkyBackend::new(ov));
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        model.update(visual, |m, cx| {
            m.workspace.update(cx, |w, _| {
                w.project_id = Some("proj-1".into());
                w.root_path = Some("/tmp/proj".into());
            });
            m.set_sky_backend_for_test(backend.clone());
            m.select_view(AppView::Workspace, cx);
        });
        visual.run_until_parked();

        // Repeated polling while Vault is closed calls ONLY `notices`, never `overview` (`4-Q112`).
        for rev in 1..=3 {
            backend.overview.lock().unwrap().revision = rev;
            model.update(visual, |m, cx| m.refresh_sky_notices(cx));
            visual.run_until_parked();
        }
        {
            let calls = backend.calls.lock().unwrap();
            assert_eq!(calls.notices_calls, 3);
            assert_eq!(calls.overview_calls, 0);
        }
        // Header branch selector pill and persistent red banner still render from `sky_notices`!
        assert!(visual.debug_bounds("sky-branch-selector").is_some());
        assert!(visual.debug_bounds("sky-red-banner-strip").is_some());

        // Switching to Vault on `Files & Graph` still does NOT call `overview`.
        model.update(visual, |m, cx| {
            m.select_view(AppView::Vault, cx);
            m.refresh_sky_notices(cx);
        });
        visual.run_until_parked();
        assert_eq!(backend.calls.lock().unwrap().overview_calls, 0);

        // Opening `Vault -> Sky` fetches `overview` once.
        model.update(visual, |m, cx| {
            m.select_vault_section(VaultSection::Sky, cx)
        });
        visual.run_until_parked();
        assert_eq!(backend.calls.lock().unwrap().overview_calls, 1);

        // Polling with unchanged revision (3) does NOT re-fetch `overview`.
        for _ in 0..2 {
            model.update(visual, |m, cx| m.refresh_sky_notices(cx));
            visual.run_until_parked();
        }
        {
            let calls = backend.calls.lock().unwrap();
            assert_eq!(calls.notices_calls, 6);
            assert_eq!(calls.overview_calls, 1);
        }

        // Bumping revision to 4 while `Vault -> Sky` is open triggers a single `overview` refresh.
        backend.overview.lock().unwrap().revision = 4;
        model.update(visual, |m, cx| m.refresh_sky_notices(cx));
        visual.run_until_parked();
        {
            let calls = backend.calls.lock().unwrap();
            assert_eq!(calls.notices_calls, 7);
            assert_eq!(calls.overview_calls, 2);
        }
    }
}
