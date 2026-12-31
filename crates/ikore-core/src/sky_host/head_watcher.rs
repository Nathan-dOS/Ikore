//! Host HEAD watcher (`I9` batching), app-commit suppression (`E2`, `4-Q77`), external HEAD
//! reconciliation (`BS-R06`–`BS-R09`, `BS-R13`), and writing-execution pausing (`4-Q76`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ikore_sky::git_branch::{
    BASE_CHANGED_PAUSE_MESSAGE, BASE_CHANGED_PAUSE_REASON, BranchNotifier, BranchSwitchError,
    BranchSwitchErrorCode, ExternalHeadChangeInput, ExternalHeadChangeOutcome, GitRunner,
    HeadEventBatcher, HeadWatchTargets, PulsationControl, SkyGitHostContext, WatcherControl,
    compute_head_watch_targets, handle_external_head_change_with, is_object_readable,
    plan_interruption_recovery, read_current_branch_name, read_head_oid,
    recover_index_after_interruption,
};
use ikore_sky::human_edits::HumanEditStore;
use ikore_sky::index::{PersistedGitImportReport, open_sky_index, prune_retired_generations};
use ikore_sky::tools::{ToolErrorCode, ToolErrorEnvelope};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

use super::app::SkyApp;
use super::branch::project_execution_activity;

/// Host [`PulsationControl`] requesting cancellation of active writing executions for `project_id`
/// through their owning engines (`4-Q76`, `4-Q91`).
///
/// `sky_host` never writes `pulsations`, `jobs`, `custom_pipeline_runs`, or
/// `custom_pipeline_step_runs` rows directly: the pulsation and custom pipeline engines observe
/// cancellation and persist `checkpoint` / `interrupted` + `pause_step` in their own transactions.
/// Read-only executions (Companion, read-only API steps) are never cancelled.
pub struct HostPulsationPauser<'a> {
    app: &'a SkyApp,
    project_id: &'a str,
    pause_reason: &'a str,
    pause_message: &'a str,
    pub paused_pulsations: Vec<String>,
    pub paused_jobs: Vec<String>,
    pub paused_pipeline_runs: Vec<String>,
}

impl<'a> HostPulsationPauser<'a> {
    pub fn new(
        app: &'a SkyApp,
        project_id: &'a str,
        pause_reason: &'a str,
        pause_message: &'a str,
    ) -> Self {
        Self {
            app,
            project_id,
            pause_reason,
            pause_message,
            paused_pulsations: Vec::new(),
            paused_jobs: Vec::new(),
            paused_pipeline_runs: Vec::new(),
        }
    }
}

impl PulsationControl for HostPulsationPauser<'_> {
    fn pause_active_pulsation(&mut self) {
        let Some(service) = self.app.attached_persistence() else {
            eprintln!(
                "Sky could not request execution pause on project {}: persistence service is not attached.",
                self.project_id
            );
            return;
        };
        let detail = if self.pause_reason == BASE_CHANGED_PAUSE_REASON {
            format!("base_changed: {}", self.pause_message)
        } else {
            format!(
                "base_changed ({}): {}",
                self.pause_reason, self.pause_message
            )
        };
        match service.request_base_changed_pause_for_project(self.project_id, &detail, &detail) {
            Ok(requested) => {
                self.paused_pulsations = requested.pulsation_ids;
                self.paused_jobs = requested.job_ids;
                self.paused_pipeline_runs = requested.pipeline_run_ids;
            }
            Err(error) => {
                eprintln!(
                    "Sky failed to request pause of writing executions on project {}: {error}",
                    self.project_id
                );
            }
        }
    }
}

/// Live filesystem watcher attached to a project's Git administrative paths (`4-Q77`).
pub struct SkyGitHeadWatcher {
    _watcher: RecommendedWatcher,
    targets: HeadWatchTargets,
    batcher: Arc<Mutex<HeadEventBatcher>>,
}

impl SkyGitHeadWatcher {
    /// Starts watching `HEAD`, current branch ref, `packed-refs`, `MERGE_HEAD`, and rebase folders
    /// using the `I9` batcher (`75 ms` / `100 ms` / `> 5_000` overflow, `4-Q77`).
    pub fn start(repo_root: &Path, git: &dyn GitRunner) -> Result<Self, BranchSwitchError> {
        let targets = compute_head_watch_targets(git, repo_root)?;
        let batcher = Arc::new(Mutex::new(HeadEventBatcher::new()));
        let batcher_cb = Arc::clone(&batcher);
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            if let Ok(event) = result {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64);
                let mut guard = batcher_cb.lock().unwrap_or_else(PoisonError::into_inner);
                for path in event.paths {
                    guard.push(now_ms, path);
                }
            }
        })
        .map_err(|error| BranchSwitchError {
            code: BranchSwitchErrorCode::SwitchFailed,
            message: format!("Failed to start Git HEAD watcher: {error}"),
        })?;

        // Watch `git_dir` (and `git_common_dir` when distinct for worktrees) non-recursively,
        // plus `refs/heads` recursively so branch ref updates are observed even before creation.
        let mut watched = HashSet::new();
        let mut watch_dir = |dir: &Path, mode: RecursiveMode| {
            if dir.is_dir() && watched.insert((dir.to_path_buf(), mode)) {
                let _ = watcher.watch(dir, mode);
            }
        };
        watch_dir(&targets.git_dir, RecursiveMode::NonRecursive);
        watch_dir(&targets.git_common_dir, RecursiveMode::NonRecursive);
        watch_dir(
            &targets.git_common_dir.join("refs").join("heads"),
            RecursiveMode::Recursive,
        );
        watch_dir(
            &targets.git_dir.join("rebase-merge"),
            RecursiveMode::NonRecursive,
        );
        watch_dir(
            &targets.git_dir.join("rebase-apply"),
            RecursiveMode::NonRecursive,
        );

        Ok(Self {
            _watcher: watcher,
            targets,
            batcher,
        })
    }

    pub fn targets(&self) -> &HeadWatchTargets {
        &self.targets
    }

    pub fn poll_ready_batch(&self, now_ms: u64) -> Option<ikore_sky::git_branch::HeadEventBatch> {
        self.batcher
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .poll_ready(now_ms)
    }

    pub(crate) fn poll_ready_or_mark_idle(
        &self,
        now_ms: u64,
    ) -> Option<ikore_sky::git_branch::HeadEventBatch> {
        let mut guard = self.batcher.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(batch) = guard.poll_ready(now_ms) {
            return Some(batch);
        }
        if guard.next_deadline_ms().is_none() {
            guard.mark_idle();
        }
        None
    }

    pub(crate) fn clear_pending_events(&self) {
        *self.batcher.lock().unwrap_or_else(PoisonError::into_inner) = HeadEventBatcher::new();
    }
}

/// Structured notice emitted by the live Git HEAD watcher for log output and `4h` UI display (`4-Q94`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadWatcherNotice {
    pub project_id: String,
    pub branch_ref: String,
    pub head_oid: String,
    pub message: String,
    pub recorded_at_ms: u64,
}

const HEAD_WATCHER_POLL_INTERVAL: Duration = Duration::from_millis(20);
const HEAD_WATCHER_MAX_NOTICES_PER_PROJECT: usize = 64;

fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

struct WatchedProjectHead {
    token: u64,
    workspace_root: PathBuf,
    last_branch: String,
    last_oid: String,
    watcher: SkyGitHeadWatcher,
}

#[derive(Default)]
struct HeadWatcherState {
    shutdown: bool,
    next_token: u64,
    watchers: HashMap<String, WatchedProjectHead>,
    notices: HashMap<String, Vec<HeadWatcherNotice>>,
}

/// Per-`SkyApp` coordinator owning one live [`SkyGitHeadWatcher`] per open Git project and a
/// single background polling loop enforcing `I9` batching (`4-Q94`).
pub(crate) struct HeadWatcherRuntime {
    state: Mutex<HeadWatcherState>,
    wakeup: Condvar,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl HeadWatcherRuntime {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(HeadWatcherState::default()),
            wakeup: Condvar::new(),
            worker: Mutex::new(None),
        }
    }

    fn ensure_worker_started(self: &Arc<Self>, db_path: PathBuf) {
        let mut slot = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_some() {
            return;
        }
        if self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .shutdown
        {
            return;
        }
        let runtime = Arc::clone(self);
        if let Ok(handle) = thread::Builder::new()
            .name("sky-head-watcher".to_owned())
            .spawn(move || run_head_watcher_loop(db_path, runtime))
        {
            *slot = Some(handle);
        }
    }

    pub(crate) fn shutdown(&self) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.shutdown = true;
            state.watchers.clear();
            self.wakeup.notify_all();
        }
        let handle = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        // The worker can release the last reference to SkyApp. It exits on the
        // shutdown flag above in that case; joining itself would panic.
        if let Some(handle) = handle
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

#[derive(Default)]
struct CollectingBranchNotifier {
    messages: Vec<String>,
}

impl BranchNotifier for CollectingBranchNotifier {
    fn notify(&mut self, message: &str) {
        eprintln!("Sky Git HEAD notice: {message}");
        self.messages.push(message.to_owned());
    }
}

struct ReadyWatchedProject {
    overflow: bool,
    project_id: String,
    token: u64,
    workspace_root: PathBuf,
}

fn run_head_watcher_loop(db_path: PathBuf, runtime: Arc<HeadWatcherRuntime>) {
    loop {
        // Snapshot active branch switches without keeping `Arc<SkyApp>` alive across
        // condvar waits so `close_sky_app` + `shutdown` can never stall on this thread.
        let active_switches = super::app::existing_sky_app(&db_path)
            .filter(|sky| Arc::ptr_eq(sky.head_watcher_runtime(), &runtime))
            .filter(|sky| !sky.is_shutting_down())
            .map(|sky| sky.active_branch_switch_projects());
        let ready: Vec<ReadyWatchedProject> = {
            let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                break;
            }
            if state.watchers.is_empty() {
                let _guard = runtime
                    .wakeup
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            let Some(active_switches) = active_switches else {
                let (next_state, _) = runtime
                    .wakeup
                    .wait_timeout(state, HEAD_WATCHER_POLL_INTERVAL)
                    .unwrap_or_else(PoisonError::into_inner);
                if next_state.shutdown {
                    break;
                }
                continue;
            };
            let now_ms = current_epoch_ms();
            let mut batch_ready = Vec::new();
            for (project_id, entry) in &state.watchers {
                if active_switches.contains(project_id) {
                    continue;
                }
                if let Some(batch) = entry.watcher.poll_ready_or_mark_idle(now_ms) {
                    batch_ready.push(ReadyWatchedProject {
                        overflow: batch.overflow,
                        project_id: project_id.clone(),
                        token: entry.token,
                        workspace_root: entry.workspace_root.clone(),
                    });
                }
            }
            if batch_ready.is_empty() {
                let (next_state, _) = runtime
                    .wakeup
                    .wait_timeout(state, HEAD_WATCHER_POLL_INTERVAL)
                    .unwrap_or_else(PoisonError::into_inner);
                state = next_state;
                if state.shutdown {
                    break;
                }
                continue;
            }
            batch_ready
        };

        let Some(app) = super::app::existing_sky_app(&db_path)
            .filter(|sky| Arc::ptr_eq(sky.head_watcher_runtime(), &runtime))
        else {
            continue;
        };
        if app.is_shutting_down() {
            break;
        }
        let Ok(git) = app.shared_git_runner() else {
            continue;
        };

        for item in ready {
            if app.is_shutting_down() {
                return;
            }
            let still_current = {
                let state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
                !state.shutdown
                    && state
                        .watchers
                        .get(&item.project_id)
                        .is_some_and(|entry| entry.token == item.token)
            };
            if !still_current {
                continue;
            }
            if app.is_branch_switch_active(&item.project_id) {
                continue;
            }
            let Ok(observed_branch) = read_current_branch_name(git, &item.workspace_root) else {
                continue;
            };
            let Ok(observed_oid) = read_head_oid(git, &item.workspace_root) else {
                continue;
            };
            let Some((last_branch, last_oid)) = ({
                let state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
                if state.shutdown {
                    return;
                }
                state
                    .watchers
                    .get(&item.project_id)
                    .filter(|entry| entry.token == item.token)
                    .map(|entry| (entry.last_branch.clone(), entry.last_oid.clone()))
            }) else {
                continue;
            };
            if observed_branch == last_branch && observed_oid == last_oid {
                if item.overflow
                    && let Some(service) = app.attached_persistence()
                {
                    let _ = service.rescan_checkout(&item.project_id);
                }
                continue;
            }

            let mut watchers = NoopWatchers;
            let mut notifier = CollectingBranchNotifier::default();
            match app.reconcile_external_head_change_with_runner(
                &item.project_id,
                &item.workspace_root,
                &last_branch,
                &last_oid,
                &mut watchers,
                &mut notifier,
                git,
            ) {
                Ok(host_outcome) => {
                    let recorded_at_ms = current_epoch_ms();
                    let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(entry) = state.watchers.get_mut(&item.project_id)
                        && entry.token == item.token
                    {
                        entry.last_branch = host_outcome.outcome.new_branch.clone();
                        entry.last_oid = host_outcome.outcome.new_oid.clone();
                    }
                    if !notifier.messages.is_empty() {
                        let notices = state.notices.entry(item.project_id.clone()).or_default();
                        for message in notifier.messages {
                            notices.push(HeadWatcherNotice {
                                project_id: item.project_id.clone(),
                                branch_ref: host_outcome.outcome.new_branch.clone(),
                                head_oid: host_outcome.outcome.new_oid.clone(),
                                message,
                                recorded_at_ms,
                            });
                        }
                        if notices.len() > HEAD_WATCHER_MAX_NOTICES_PER_PROJECT {
                            let excess = notices.len() - HEAD_WATCHER_MAX_NOTICES_PER_PROJECT;
                            notices.drain(..excess);
                        }
                        app.bump_project_revision(&item.project_id);
                    }
                }
                Err(error) => {
                    eprintln!(
                        "Sky Git HEAD watcher failed to reconcile project {}: {}",
                        item.project_id, error.message
                    );
                }
            }
        }
    }
}

/// Summary of host-level external HEAD reconciliation (`BS-R06`, `4-Q76`, `4-Q77`, `4-Q79`, `4-Q91`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostExternalHeadOutcome {
    pub app_authored_commit: bool,
    pub outcome: ExternalHeadChangeOutcome,
    pub import_reports: Vec<PersistedGitImportReport>,
    pub paused_pulsations: Vec<String>,
    pub paused_jobs: Vec<String>,
    pub paused_pipeline_runs: Vec<String>,
    pub pause_reason: Option<&'static str>,
}

struct NoopWatchers;
impl WatcherControl for NoopWatchers {
    fn pause_watchers(&mut self) {}
    fn resume_watchers(&mut self) {}
}

struct LogBranchNotifier;
impl BranchNotifier for LogBranchNotifier {
    fn notify(&mut self, message: &str) {
        eprintln!("Sky Git HEAD notice: {message}");
    }
}

fn has_git_entry_in_ancestors(path: &Path) -> bool {
    path.ancestors().any(|dir| dir.join(".git").exists())
}

impl SkyApp {
    /// Marks `(branch_ref, head_oid)` as produced by Ikore's own `git_tool` commit so the HEAD
    /// watcher treats it as an app commit rather than an external switch (`4-Q77`, `E2`).
    pub fn mark_app_commit_head(&self, project_id: &str, branch_ref: &str, head_oid: &str) {
        self.record_app_commit_marker(project_id, branch_ref, head_oid);
    }

    /// Removes a previously marked `(branch_ref, head_oid)` when `git update-ref` fails (`4-Q94`).
    pub fn unmark_app_commit_head(&self, project_id: &str, branch_ref: &str, head_oid: &str) {
        let _ = self.consume_app_commit_marker(project_id, branch_ref, head_oid);
    }

    /// Starts (or replaces on reopen) the live Git HEAD watcher for `project_id` (`4-Q94`).
    ///
    /// Returns `Ok(false)` without spawning any watcher when `workspace_root` is not a Git repository.
    pub fn start_head_watcher(
        &self,
        project_id: &str,
        workspace_root: &Path,
    ) -> Result<bool, BranchSwitchError> {
        if self.is_shutting_down() {
            return Ok(false);
        }
        if !has_git_entry_in_ancestors(workspace_root) {
            self.stop_head_watcher(project_id);
            return Ok(false);
        }
        let git = self.shared_git_runner()?;
        let probe = git.run(workspace_root, &["rev-parse", "--git-dir"], None, true)?;
        if !probe.success {
            self.stop_head_watcher(project_id);
            return Ok(false);
        }
        let last_branch = read_current_branch_name(git, workspace_root)?;
        let last_oid = read_head_oid(git, workspace_root).unwrap_or_default();
        let watcher = SkyGitHeadWatcher::start(workspace_root, git)?;
        let runtime = self.head_watcher_runtime();
        {
            let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return Ok(false);
            }
            state.next_token = state.next_token.saturating_add(1);
            let token = state.next_token;
            state.watchers.insert(
                project_id.to_owned(),
                WatchedProjectHead {
                    token,
                    workspace_root: workspace_root.to_path_buf(),
                    last_branch,
                    last_oid,
                    watcher,
                },
            );
            runtime.wakeup.notify_all();
        }
        runtime.ensure_worker_started(self.db_path().to_path_buf());
        Ok(true)
    }

    /// Returns `true` if the shared `sky-head-watcher` worker thread is currently spawned.
    pub fn is_head_worker_running(&self) -> bool {
        self.head_watcher_runtime()
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Stops and drops the live Git HEAD watcher for `project_id` (`4-Q94`).
    pub fn stop_head_watcher(&self, project_id: &str) -> bool {
        let runtime = self.head_watcher_runtime();
        let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
        let removed = state.watchers.remove(project_id).is_some();
        runtime.wakeup.notify_all();
        removed
    }

    /// Returns `true` when `project_id` currently has an active Git HEAD watcher (`4-Q94`).
    pub fn is_head_watcher_active(&self, project_id: &str) -> bool {
        self.head_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .watchers
            .contains_key(project_id)
    }

    /// Returns the monotonic instance token of `project_id`'s active HEAD watcher (`4-Q94`).
    pub fn head_watcher_token(&self, project_id: &str) -> Option<u64> {
        self.head_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .watchers
            .get(project_id)
            .map(|entry| entry.token)
    }

    /// Returns the last HEAD OID observed and reconciled by `project_id`'s live HEAD watcher (`4-Q94`).
    pub fn head_watcher_observed_oid(&self, project_id: &str) -> Option<String> {
        self.head_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .watchers
            .get(project_id)
            .map(|entry| entry.last_oid.clone())
    }

    /// Returns structured notices recorded by the live Git HEAD watcher for `project_id` (`4-Q94`).
    pub fn head_watcher_notices(&self, project_id: &str) -> Vec<HeadWatcherNotice> {
        self.head_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .notices
            .get(project_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Updates the watched `(branch_ref, head_oid)` after an app-driven branch switch and drops
    /// queued self-triggered watcher events (`4-Q94`).
    pub(crate) fn update_watched_head(&self, project_id: &str, branch_ref: &str, head_oid: &str) {
        let mut state = self
            .head_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = state.watchers.get_mut(project_id) {
            entry.last_branch = branch_ref.to_owned();
            entry.last_oid = head_oid.to_owned();
            entry.watcher.clear_pending_events();
        }
    }

    /// Reconciles an observed HEAD change using the shared `CoreGitRunner` (`BS-R06`–`BS-R09`, `4-Q76`, `4-Q77`, `4-Q79`, `4-Q95`).
    pub fn reconcile_external_head_change(
        &self,
        project_id: &str,
        workspace_root: &Path,
        old_branch: &str,
        old_oid: &str,
        watchers: &mut dyn WatcherControl,
        notifier: &mut dyn BranchNotifier,
    ) -> Result<HostExternalHeadOutcome, BranchSwitchError> {
        let git = self.shared_git_runner()?;
        self.reconcile_external_head_change_with_runner(
            project_id,
            workspace_root,
            old_branch,
            old_oid,
            watchers,
            notifier,
            git,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn reconcile_external_head_change_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        old_branch: &str,
        old_oid: &str,
        watchers: &mut dyn WatcherControl,
        notifier: &mut dyn BranchNotifier,
        git: &dyn GitRunner,
    ) -> Result<HostExternalHeadOutcome, BranchSwitchError> {
        let guard_arc = self.project_branch_lock(project_id);
        let _project_guard = guard_arc.lock().unwrap_or_else(PoisonError::into_inner);
        // 4-Q93: hold the per-project switching signal across external HEAD reconciliation so
        // no new writing job or step starts before the index and pause requests settle.
        let _switch_guard = self.enter_branch_switch_guard(project_id);

        let new_branch = read_current_branch_name(git, workspace_root)?;
        let new_oid = read_head_oid(git, workspace_root)?;

        // 4-Q77, 4-Q94 & E2: app-authored commits never swap the active generation, never pause
        // executions, never revoke E2 tokens, and never emit external-change notices.
        if old_branch == new_branch
            && self.consume_app_commit_marker(project_id, &new_branch, &new_oid)
        {
            self.acknowledge_app_commit_head(project_id, &new_branch, &new_oid);
            if let Some(service) = self.attached_persistence() {
                service
                    .acknowledge_checkout_commit(project_id, &new_branch, &new_oid)
                    .map_err(|err| BranchSwitchError {
                        code: BranchSwitchErrorCode::IndexUnavailable,
                        message: err.to_string(),
                    })?;
            }
            let _ = self.migrate_human_edit_incidents_across_head(
                project_id,
                workspace_root,
                old_branch,
                old_oid,
                &new_branch,
                &new_oid,
                git,
            );
            self.update_watched_head(project_id, &new_branch, &new_oid);
            self.update_human_edit_watcher_head(project_id, workspace_root, &new_branch, &new_oid);
            self.discard_pending_human_edit_events(project_id);
            return Ok(HostExternalHeadOutcome {
                app_authored_commit: true,
                outcome: ExternalHeadChangeOutcome {
                    new_branch,
                    new_oid,
                    diff_paths: Vec::new(),
                },
                import_reports: Vec::new(),
                paused_pulsations: Vec::new(),
                paused_jobs: Vec::new(),
                paused_pipeline_runs: Vec::new(),
                pause_reason: None,
            });
        }

        let db = ikore_terminal::history::open(self.db_path()).map_err(|_| BranchSwitchError {
            code: BranchSwitchErrorCode::IndexUnavailable,
            message: "The Sky index is not ready.".to_owned(),
        })?;
        let activity =
            project_execution_activity(&db, project_id, self.transport()).map_err(|_| {
                BranchSwitchError {
                    code: BranchSwitchErrorCode::IndexUnavailable,
                    message: "The Sky index is not ready.".to_owned(),
                }
            })?;
        drop(db);

        let mut handle =
            open_sky_index(self.index_dir(), project_id).map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        let mut edits = self
            .human_edits_map()
            .get(&(project_id.to_owned(), new_branch.clone(), new_oid.clone()))
            .cloned()
            .unwrap_or_else(HumanEditStore::new);
        let pinned = self.transport().pinned_generations(project_id);
        let mut ctx =
            SkyGitHostContext::new(project_id, workspace_root, &mut handle, &mut edits, git);
        ctx.pinned_generations = &pinned;

        let input = ExternalHeadChangeInput {
            old_branch: old_branch.to_owned(),
            old_oid: old_oid.to_owned(),
            new_branch: new_branch.clone(),
            new_oid: new_oid.clone(),
            pulsation_active: activity.writing_running > 0,
        };
        let (reason, message) = if old_branch == new_branch && old_oid != new_oid {
            (BASE_CHANGED_PAUSE_REASON, BASE_CHANGED_PAUSE_MESSAGE)
        } else {
            (
                "branch switched",
                "The project branch changed externally. Review the execution and resume.",
            )
        };
        let mut pauser = HostPulsationPauser::new(self, project_id, reason, message);
        let result = handle_external_head_change_with(
            &mut ctx,
            &input,
            activity,
            watchers,
            &mut pauser,
            notifier,
        )?;

        if let Some(service) = self.attached_persistence() {
            service
                .observe_checkout_change(project_id, false)
                .map_err(|err| BranchSwitchError {
                    code: BranchSwitchErrorCode::IndexUnavailable,
                    message: err.to_string(),
                })?;
        }
        // Emit `sky_events` before pruning (`4-Q82`).
        self.emit_generation_events(&handle, &result.generation)
            .map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        self.writer().flush();

        // E2 & 4-Q76: only branch changes revoke tokens; same-branch `pull` keeps tokens valid.
        if result.branch_changed {
            let revoked = self
                .transport()
                .revoke_branch_tokens(project_id, old_branch);
            if !revoked.is_empty() {
                eprintln!(
                    "Sky revoked {} token(s) on project {} after external switch from {} to {}.",
                    revoked.len(),
                    project_id,
                    old_branch,
                    result.outcome.new_branch
                );
            }
        }

        let pinned_after = self.transport().pinned_generations(project_id);
        let _ =
            prune_retired_generations(&mut handle, &result.outcome.new_branch, 2, &pinned_after);

        let canonical_root = workspace_root
            .canonicalize()
            .unwrap_or_else(|_| workspace_root.to_path_buf());
        self.attach_synced_generation(project_id, canonical_root, handle, &result.generation)
            .map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        self.update_watched_head(
            project_id,
            &result.outcome.new_branch,
            &result.outcome.new_oid,
        );
        let _ = self.migrate_human_edit_incidents_across_head(
            project_id,
            workspace_root,
            old_branch,
            old_oid,
            &result.outcome.new_branch,
            &result.outcome.new_oid,
            git,
        );
        self.update_human_edit_watcher_head(
            project_id,
            workspace_root,
            &result.outcome.new_branch,
            &result.outcome.new_oid,
        );
        self.discard_pending_human_edit_events(project_id);

        Ok(HostExternalHeadOutcome {
            app_authored_commit: false,
            outcome: result.outcome,
            import_reports: result.import_reports,
            paused_pulsations: pauser.paused_pulsations,
            paused_jobs: pauser.paused_jobs,
            paused_pipeline_runs: pauser.paused_pipeline_runs,
            pause_reason: result.pause_reason,
        })
    }

    /// Checks whether the persisted active generation in `sky/<project_id>.sqlite` matches the
    /// checkout's current `(branch, HEAD)` (`BS-R13`, `4-Q77`).
    ///
    /// Returns `Err(index_unavailable — "The Sky index is not ready.")` while an interruption left
    /// the persisted index pointing at a different branch or HEAD until recovery completes.
    pub fn verify_index_consistent_with_head(
        &self,
        project_id: &str,
        workspace_root: &Path,
        git: &dyn GitRunner,
    ) -> Result<(), BranchSwitchError> {
        let observed_branch = read_current_branch_name(git, workspace_root)?;
        let observed_oid = read_head_oid(git, workspace_root)?;
        let handle =
            open_sky_index(self.index_dir(), project_id).map_err(|_| BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            })?;
        let Some(persisted) = handle.active_generation.as_ref() else {
            return Err(BranchSwitchError {
                code: BranchSwitchErrorCode::IndexUnavailable,
                message: "The Sky index is not ready.".to_owned(),
            });
        };
        if observed_branch == persisted.branch_ref
            && self.is_acknowledged_app_commit(project_id, &observed_branch, &observed_oid)
        {
            return Ok(());
        }
        let readable = is_object_readable(git, workspace_root, &persisted.head_oid);
        recover_index_after_interruption(
            &persisted.branch_ref,
            &persisted.head_oid,
            &observed_branch,
            &observed_oid,
            readable,
            false,
        )
    }

    /// Checks HEAD before pinning a step's generation (`4-Q77`, `BS-R13`), reconciling any
    /// drift before serving results.
    pub fn ensure_head_consistent_for_step(
        &self,
        project_id: &str,
        workspace_root: &Path,
    ) -> Result<(), ToolErrorEnvelope> {
        if !has_git_entry_in_ancestors(workspace_root) {
            return Ok(());
        }
        let git = self
            .shared_git_runner()
            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
        self.ensure_head_consistent_for_step_with_runner(project_id, workspace_root, git)
    }

    pub fn ensure_head_consistent_for_step_with_runner(
        &self,
        project_id: &str,
        workspace_root: &Path,
        git: &dyn GitRunner,
    ) -> Result<(), ToolErrorEnvelope> {
        // Non-Git workspaces (for example Nebula or plain test directories) have no HEAD to check.
        let probe = git
            .run(workspace_root, &["rev-parse", "--git-dir"], None, true)
            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
        if !probe.success {
            return Ok(());
        }
        let observed_branch = read_current_branch_name(git, workspace_root)
            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
        let observed_oid = match read_head_oid(git, workspace_root) {
            Ok(oid) => oid,
            Err(_) => return Ok(()), // Unborn HEAD before first commit.
        };
        let binding = match self.transport().tools().binding(project_id) {
            Ok(binding) => binding,
            Err(_) => return Ok(()),
        };
        let current = binding.generation();
        if observed_branch == current.branch_ref
            && self.is_acknowledged_app_commit(project_id, &observed_branch, &observed_oid)
        {
            return Ok(());
        }
        let diff_readable = is_object_readable(git, workspace_root, &current.head_oid);
        match plan_interruption_recovery(
            &current.branch_ref,
            &current.head_oid,
            &observed_branch,
            &observed_oid,
            diff_readable,
        ) {
            ikore_sky::git_branch::InterruptionRecoveryPlan::AlreadyConsistent => Ok(()),
            ikore_sky::git_branch::InterruptionRecoveryPlan::IncrementalDiff
            | ikore_sky::git_branch::InterruptionRecoveryPlan::FullRebuild => {
                let mut watchers = NoopWatchers;
                let mut notifier = LogBranchNotifier;
                self.reconcile_external_head_change_with_runner(
                    project_id,
                    workspace_root,
                    &current.branch_ref,
                    &current.head_oid,
                    &mut watchers,
                    &mut notifier,
                    git,
                )
                .map(|_| ())
                .map_err(|error| match error.code {
                    BranchSwitchErrorCode::UnsupportedObservatoryFormat => {
                        ToolErrorEnvelope::of(ToolErrorCode::UnsupportedObservatoryFormat)
                    }
                    _ => ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use ikore_contracts::custom_pipeline::{
        AgentSkyGrantV1, AgentSkySearchType, AgentSkyStarKind, AgentStep,
        CustomPipelineDefinitionV1, PipelineStep, PipelineTrigger, StepAgent, StepOutput,
        StepTransport,
    };
    use ikore_sky::git_branch::{
        BASE_CHANGED_PAUSE_MESSAGE, BASE_CHANGED_PAUSE_REASON, BranchNotifier,
        BranchSwitchErrorCode, HEAD_WATCHER_FIRST_BATCH_MS, HEAD_WATCHER_NEXT_BATCH_MS,
        HEAD_WATCHER_OVERFLOW_LIMIT, HeadEventBatcher, SystemGit, WatcherControl,
    };
    use ikore_sky::index::{GitArrivalAction, list_git_import_reports, open_sky_index};
    use ikore_sky::observatory::{ConstellationId, StarId, StarKind, compute_star_base};
    use ikore_sky::search::HostSearchContext;
    use ikore_sky::tools::{
        ExecutionId, ExecutorSkyPolicy, SkyCapability, StepRegistration, ToolErrorCode,
    };
    use rusqlite::params;

    use super::*;
    use crate::custom_pipelines::{
        PipelineRunStatus, SaveCustomPipelineOutcome, SaveCustomPipelineRequest, StepRunStatus,
    };
    use crate::feature_forge::{
        AcceptanceCriterion, CreatePulsationFromTasksRequest, CreateTasksRequest, TaskDraft,
        TaskKind, TaskSelection, TaskService,
    };
    use crate::llm::{RouteTarget, UpsertProviderConnectionRequest, UpsertProviderRouteRequest};
    use crate::orchestration::composition::settings::CompositionSettings;
    use crate::persistence_service::{
        ArchiveProjectRequest, CreateProjectRequest, OpenProjectRequest, PersistenceService,
        PulsationStatus, ResolveStageFailureRequest, StageFailureDecision,
    };
    use crate::sky_host::app::{SkyApp, sky_app};
    use crate::sky_host::listener::StepBinding;
    use crate::sky_host::step_state::load_paused_step;

    struct RecordingWatchers(Vec<&'static str>);
    impl WatcherControl for RecordingWatchers {
        fn pause_watchers(&mut self) {
            self.0.push("pause");
        }
        fn resume_watchers(&mut self) {
            self.0.push("resume");
        }
    }

    struct RecordingNotifier(Vec<String>);
    impl BranchNotifier for RecordingNotifier {
        fn notify(&mut self, message: &str) {
            self.0.push(message.to_owned());
        }
    }

    fn git_ok(repo: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(repo)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never")
            .args([
                "-c",
                "user.name=Sky Test",
                "-c",
                "user.email=sky-test@example.test",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.autocrlf=false",
            ])
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn write_file(root: &Path, rel: &str, content: &str) {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    const CON_ID: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0F";
    const STAR_ID: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0G";
    const PUB_ID: &str = "pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A";

    fn valid_charges_note(prose: &str) -> String {
        format!(
            "\
---
type: component
id: {CON_ID}
title: Billing charges
region: src
---
## Purpose

Calculates bills cleanly.

## Stars

> [!star] {STAR_ID} · behavior
> {prose}
> coordinates: `src/bill.rs` · symbol: `crate::bill::compute_bill` · fp: `amount + fee`
"
        )
    }

    fn seed_project() -> (
        tempfile::TempDir,
        tempfile::TempDir,
        PersistenceService,
        String,
    ) {
        let data_dir = tempfile::tempdir().unwrap();
        let repo_dir = tempfile::tempdir().unwrap();
        git_ok(repo_dir.path(), &["init", "-b", "main"]);
        let note = valid_charges_note("Bill totals include the processing fee.");
        let callout = "\
> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0G · behavior
> Bill totals include the processing fee.
> coordinates: `src/bill.rs` · symbol: `crate::bill::compute_bill` · fp: `amount + fee`";
        let base = compute_star_base(callout, &ConstellationId(CON_ID.to_owned()), "Stars");
        write_file(
            repo_dir.path(),
            "observatory/sky.toml",
            "format_version = 1\n",
        );
        write_file(repo_dir.path(), "observatory/billing/charges.md", &note);
        write_file(
            repo_dir.path(),
            &format!("observatory/.sky/stars/{STAR_ID}.md"),
            &format!("live {STAR_ID} {CON_ID} {} agent p1 p1\n", base.0),
        );
        write_file(
            repo_dir.path(),
            "src/bill.rs",
            "pub fn compute_bill(amount: i64, fee: i64) -> i64 {\n    amount + fee\n}\n",
        );
        git_ok(repo_dir.path(), &["add", "."]);
        git_ok(repo_dir.path(), &["commit", "-m", "Init billing"]);

        let service = PersistenceService::initialize(data_dir.path()).unwrap();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: repo_dir.path().to_string_lossy().into_owned(),
                name: Some("Head Watcher Test".to_owned()),
            })
            .unwrap()
            .project;
        (data_dir, repo_dir, service, project.id)
    }

    #[test]
    fn head_event_batcher_enforces_i9_windows_no_deadline_reset_and_overflow() {
        let mut batcher = HeadEventBatcher::new();
        batcher.push(100, PathBuf::from(".git/HEAD"));
        assert_eq!(
            batcher.next_deadline_ms(),
            Some(100 + HEAD_WATCHER_FIRST_BATCH_MS)
        );
        // Subsequent event does NOT reset the 75 ms deadline (`4-Q77`).
        batcher.push(150, PathBuf::from(".git/refs/heads/main"));
        assert_eq!(
            batcher.next_deadline_ms(),
            Some(100 + HEAD_WATCHER_FIRST_BATCH_MS)
        );
        assert!(batcher.poll_ready(174).is_none());
        let first = batcher.poll_ready(175).expect("first batch at 75ms");
        assert!(!first.overflow);
        assert_eq!(first.paths.len(), 2);

        // Next batch in the burst uses 100 ms.
        batcher.push(200, PathBuf::from(".git/packed-refs"));
        assert_eq!(
            batcher.next_deadline_ms(),
            Some(200 + HEAD_WATCHER_NEXT_BATCH_MS)
        );
        assert!(batcher.poll_ready(299).is_none());
        let second = batcher.poll_ready(300).expect("second batch at 100ms");
        assert!(!second.overflow);
        assert_eq!(second.event_count, 1);

        // Exceeding 5,000 events triggers overflow immediate re-read (`4-Q77`).
        batcher.mark_idle();
        for idx in 0..=HEAD_WATCHER_OVERFLOW_LIMIT {
            batcher.push(1_000, PathBuf::from(format!("f{idx}")));
        }
        let overflow = batcher
            .poll_ready(1_000)
            .expect("overflow flushes immediately");
        assert!(overflow.overflow);
        assert!(overflow.paths.is_empty());
        assert_eq!(overflow.event_count, HEAD_WATCHER_OVERFLOW_LIMIT + 1);
    }

    #[test]
    fn external_same_oid_switch_and_app_commit_suppression_behave_distinctly() {
        let (_data, repo, service, project_id) = seed_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.attach_persistence(service.clone());
        app.ensure_project(&project_id, repo.path()).unwrap();
        let oid_initial = git_ok(repo.path(), &["rev-parse", "HEAD"]);

        // 1. App-authored commit on `main`: does NOT request cancellation or revoke E2 token (`4-Q77`, `E2`).
        let db = service.connection().unwrap();
        db.execute(
            "INSERT INTO pulsations(id, project_id, feature_name, stage, status, created_at, updated_at, pipeline_version)
             VALUES ('p-app', ?1, 'AppCommit', 'Code', 'running', '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z', 4)",
            [&project_id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO jobs(id, pulsation_id, project_id, kind, status, attempts, input_revision, generation, state_version, job_class, idempotency_key, created_at, updated_at)
             VALUES ('job-1', 'p-app', ?1, 'run_stage::Code', 'running', 1, 1, 1, 1, 'main', 'idem-job-1', '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z')",
            [&project_id],
        )
        .unwrap();
        drop(db);

        let exec = ExecutionId("pulsation:job-1:serial".to_owned());
        let token = app
            .transport()
            .open_step(
                StepRegistration::own_project(exec.clone(), &project_id, 5, 5),
                StepBinding {
                    context: HostSearchContext {
                        project_id: project_id.clone(),
                        branch_ref: "main".to_owned(),
                        head_oid: oid_initial.clone(),
                        execution_id: exec.0.clone(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "code".to_owned(),
                        host_context_only: false,
                        capabilities: vec![SkyCapability::ReadStar],
                        query_limit: 5,
                        proposal_limit: 5,
                    },
                },
            )
            .unwrap();

        let gen_before_app = open_sky_index(app.index_dir(), &project_id)
            .unwrap()
            .active_generation
            .expect("active generation before app commit");

        git_ok(
            repo.path(),
            &["commit", "--allow-empty", "-m", "Host commit"],
        );
        let oid_after_app = git_ok(repo.path(), &["rev-parse", "HEAD"]);
        app.mark_app_commit_head(&project_id, "main", &oid_after_app);

        let mut watchers = RecordingWatchers(Vec::new());
        let mut notifier = RecordingNotifier(Vec::new());
        let app_res = app
            .reconcile_external_head_change_with_runner(
                &project_id,
                repo.path(),
                "main",
                &oid_initial,
                &mut watchers,
                &mut notifier,
                &SystemGit,
            )
            .unwrap();
        assert!(app_res.app_authored_commit);
        assert!(app_res.paused_pulsations.is_empty());
        assert!(!service.has_base_changed_job("job-1"));
        assert!(notifier.0.is_empty());
        let gen_after_app = open_sky_index(app.index_dir(), &project_id)
            .unwrap()
            .active_generation
            .expect("active generation after app commit");
        assert_eq!(
            gen_after_app.seq, gen_before_app.seq,
            "app-authored commit must not swap the active generation"
        );
        assert!(
            app.transport()
                .authorize_step_token(&exec, &token.plaintext_token)
                .is_ok(),
            "app commit must preserve E2 token"
        );

        // 2. External switch to another branch at the exact same OID (`BS-R06`, `4-Q91`):
        // requests engine cancellation without ever mutating `pulsations.status` directly.
        git_ok(repo.path(), &["checkout", "-b", "feat/same-oid"]);
        let ext_res = app
            .reconcile_external_head_change_with_runner(
                &project_id,
                repo.path(),
                "main",
                &oid_after_app,
                &mut watchers,
                &mut notifier,
                &SystemGit,
            )
            .unwrap();
        assert!(!ext_res.app_authored_commit);
        assert_eq!(ext_res.outcome.new_branch, "feat/same-oid");
        assert!(ext_res.outcome.diff_paths.is_empty());
        assert_eq!(ext_res.paused_pulsations, vec!["p-app".to_owned()]);
        assert_eq!(ext_res.paused_jobs, vec!["job-1".to_owned()]);
        assert!(service.has_base_changed_job("job-1"));
        // `sky_host` never writes a fake status to `pulsations` (`4-Q91`).
        let db = service.connection().unwrap();
        let pulse_status: String = db
            .query_row(
                "SELECT status FROM pulsations WHERE id = 'p-app'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pulse_status, "running");
        assert!(!notifier.0.is_empty());
        assert!(
            app.transport()
                .authorize_step_token(&exec, &token.plaintext_token)
                .is_err(),
            "external branch switch must revoke E2 token"
        );
    }

    #[test]
    fn pull_on_same_branch_pauses_only_writing_executions_keeps_tokens_and_imports_rebase_once() {
        let (_data, repo, service, project_id) = seed_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.attach_persistence(service.clone());
        app.ensure_project(&project_id, repo.path()).unwrap();
        let base_oid = git_ok(repo.path(), &["rev-parse", "HEAD"]);

        // Seed one writing CLI step (must receive base_changed cancellation request) and one
        // read-only API step (must NOT be cancelled, and keeps its token on same-branch pull, `4-Q76` / `E2`).
        let write_def = CustomPipelineDefinitionV1 {
            schema_version: 1,
            trigger: PipelineTrigger::Manual,
            steps: vec![PipelineStep::Agent(AgentStep {
                id: "writer".to_owned(),
                label: "Writer".to_owned(),
                agent: StepAgent {
                    transport: StepTransport::Cli,
                    backend: Some("claude".to_owned()),
                    model: None,
                    model_profile: None,
                    thinking_level: "default".to_owned(),
                    api_route_id: None,
                },
                instructions: "Edit".to_owned(),
                output: StepOutput::Text,
                sky: None,
            })],
        };
        let ro_def = CustomPipelineDefinitionV1 {
            schema_version: 1,
            trigger: PipelineTrigger::Manual,
            steps: vec![PipelineStep::Agent(AgentStep {
                id: "reader".to_owned(),
                label: "Reader".to_owned(),
                agent: StepAgent {
                    transport: StepTransport::Api,
                    backend: None,
                    model: None,
                    model_profile: None,
                    thinking_level: "default".to_owned(),
                    api_route_id: Some("r1".to_owned()),
                },
                instructions: "Read".to_owned(),
                output: StepOutput::Text,
                sky: Some(Box::new(AgentSkyGrantV1 {
                    search_types: vec![AgentSkySearchType::Project],
                    read_star: true,
                    ..Default::default()
                })),
            })],
        };
        let write_json = serde_json::to_string(&write_def).unwrap();
        let ro_json = serde_json::to_string(&ro_def).unwrap();
        let db = service.connection().unwrap();
        for (pid, name, def_json, rid, sid) in [
            ("p-w", "WriterPipe", &write_json, "run-w", "writer"),
            ("p-r", "ReaderPipe", &ro_json, "run-r", "reader"),
        ] {
            db.execute(
                "INSERT INTO custom_pipelines(id, scope, project_id, name, description, current_version, archived, created_at, updated_at)
                 VALUES (?1, 'project', ?2, ?3, '', 1, 0, '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z')",
                params![pid, project_id, name],
            )
            .unwrap();
            db.execute(
                "INSERT INTO custom_pipeline_versions(pipeline_id, version, definition_json, definition_sha256, created_at)
                 VALUES (?1, 1, ?2, 'sha', '2026-12-05T00:00:00Z')",
                params![pid, def_json],
            )
            .unwrap();
            db.execute(
                "INSERT INTO custom_pipeline_runs(id, pipeline_id, version, project_id, trigger_kind, trigger_payload_json, resolved_definition_json, resolved_sha256, status, current_step, created_at, updated_at)
                 VALUES (?1, ?2, 1, ?3, 'manual', '{}', ?4, 'sha', 'running', 0, '2026-12-05T00:00:00Z', '2026-12-05T00:00:00Z')",
                params![rid, pid, project_id, def_json],
            )
            .unwrap();
            db.execute(
                "INSERT INTO custom_pipeline_step_runs(run_id, step_index, attempt, step_id, kind, status)
                 VALUES (?1, 0, 1, ?2, 'agent', 'running')",
                params![rid, sid],
            )
            .unwrap();
        }
        drop(db);

        let ro_key = crate::sky_host::agent_session::custom_step_key("run-r", 0);
        let ro_tok = app
            .transport()
            .open_step(
                StepRegistration::own_project(ro_key.clone(), &project_id, 5, 0),
                StepBinding {
                    context: HostSearchContext {
                        project_id: project_id.clone(),
                        branch_ref: "main".to_owned(),
                        head_oid: base_oid.clone(),
                        execution_id: ro_key.0.clone(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "reader".to_owned(),
                        host_context_only: false,
                        capabilities: vec![SkyCapability::ReadStar],
                        query_limit: 5,
                        proposal_limit: 0,
                    },
                },
            )
            .unwrap();

        // Advance `main` with two commits (simulating a pull / rebase) where the second introduces
        // an invalid Star and carries a valid `Ikore-Publication` trailer (`4-Q79`).
        write_file(
            repo.path(),
            "observatory/billing/charges.md",
            &valid_charges_note("Bill totals include the processing fee cleanly."),
        );
        git_ok(repo.path(), &["add", "observatory/billing/charges.md"]);
        git_ok(
            repo.path(),
            &[
                "-c",
                "user.name=Casey",
                "-c",
                "user.email=casey@example.test",
                "commit",
                "-m",
                "First arrival",
            ],
        );

        let broken_note = valid_charges_note("Invalid arrival without terminal punctuation");
        write_file(repo.path(), "observatory/billing/charges.md", &broken_note);
        git_ok(repo.path(), &["add", "observatory/billing/charges.md"]);
        let msg = format!("Second arrival\n\nIkore-Publication: {PUB_ID}\n");
        git_ok(
            repo.path(),
            &[
                "-c",
                "user.name=Alex",
                "-c",
                "user.email=alex@example.test",
                "commit",
                "-m",
                &msg,
            ],
        );

        let mut watchers = RecordingWatchers(Vec::new());
        let mut notifier = RecordingNotifier(Vec::new());
        let res = app
            .reconcile_external_head_change_with_runner(
                &project_id,
                repo.path(),
                "main",
                &base_oid,
                &mut watchers,
                &mut notifier,
                &SystemGit,
            )
            .unwrap();

        assert_eq!(res.pause_reason, Some(BASE_CHANGED_PAUSE_REASON));
        assert!(notifier.0.iter().any(|m| m == BASE_CHANGED_PAUSE_MESSAGE));
        assert_eq!(res.paused_pipeline_runs, vec!["run-w".to_owned()]);
        assert_eq!(
            service.take_base_changed_pipeline_run("run-w").as_deref(),
            Some("base_changed: The branch moved under this execution. Review it and resume.")
        );
        assert!(!service.has_base_changed_pipeline_run("run-r"));

        // `sky_host` never mutates `custom_pipeline_runs` directly (`4-Q91`); read-only run stays untouched and keeps its token (`E2`).
        let db = service.connection().unwrap();
        let ro_status: String = db
            .query_row(
                "SELECT status FROM custom_pipeline_runs WHERE id = 'run-r'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(ro_status, "running");
        assert!(
            app.transport()
                .authorize_step_token(&ro_key, &ro_tok.plaintext_token)
                .is_ok(),
            "same-branch pull must keep read-only step token intact"
        );

        // Persisted import reports stored in `sky_git_import_reports` in commit order, with each
        // Star attributed to the last commit touching its note or metadata (`4-Q79`).
        assert_eq!(res.import_reports.len(), 2);
        assert_eq!(res.import_reports[0].git_author, "Casey");
        assert!(res.import_reports[0].quarantined_stars.is_empty());
        let report = &res.import_reports[1];
        assert_eq!(report.git_author, "Alex");
        assert_eq!(report.declared_publication_ids, vec![PUB_ID.to_owned()]);
        assert_eq!(report.quarantined_stars, vec![StarId(STAR_ID.to_owned())]);
        assert_eq!(
            report.actions,
            vec![
                GitArrivalAction::Open,
                GitArrivalAction::FixWithCompanion,
                GitArrivalAction::KeepQuarantined,
            ]
        );
        let handle = open_sky_index(app.index_dir(), &project_id).unwrap();
        let stored = list_git_import_reports(&handle, report.generation_seq).unwrap();
        assert_eq!(stored, res.import_reports);

        // `sky_events` recorded `stars.quarantined` with `git_arrival` cause (`4-Q82`).
        let envelope: String = db
            .query_row(
                "SELECT envelope_json FROM sky_events
                 WHERE project_id = ?1 AND branch_ref = 'main' AND event = 'stars.quarantined'
                 ORDER BY generation_seq DESC LIMIT 1",
                [&project_id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(envelope.contains("\"git_arrival\""));
    }

    #[test]
    fn crash_between_switch_and_reindex_returns_index_unavailable_until_rebuilt() {
        let (_data, repo, service, project_id) = seed_project();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();

        // Simulate crash between `git switch` and reindexing: checkout moves to `feat/crashed`
        // while `sky/<project_id>.sqlite` still points at `main`.
        git_ok(repo.path(), &["checkout", "-b", "feat/crashed"]);
        git_ok(repo.path(), &["commit", "--allow-empty", "-m", "Moved"]);

        let err = app
            .verify_index_consistent_with_head(&project_id, repo.path(), &SystemGit)
            .expect_err("inconsistent persisted branch/HEAD must return index_unavailable");
        assert_eq!(err.code, BranchSwitchErrorCode::IndexUnavailable);
        assert_eq!(err.message, "The Sky index is not ready.");

        // Pre-step reconciliation rebuilds coherent generation on `feat/crashed`.
        app.ensure_head_consistent_for_step(&project_id, repo.path())
            .expect("reconciliation restores consistent generation");
        assert!(
            app.verify_index_consistent_with_head(&project_id, repo.path(), &SystemGit)
                .is_ok()
        );
    }

    #[test]
    fn head_watcher_resolves_linked_worktree_git_dirs_and_separates_overlaid_local_edits() {
        let (_data, repo, service, project_id) = seed_project();
        let worktree_parent = tempfile::tempdir().unwrap();
        let worktree_dir = worktree_parent.path().join("linked-wt");
        git_ok(
            repo.path(),
            &[
                "worktree",
                "add",
                "-b",
                "feat/wt",
                worktree_dir.to_str().unwrap(),
            ],
        );

        // Linked worktree has `.git` as a file and distinct `git_dir` vs `git_common_dir` (`4-Q77`).
        assert!(worktree_dir.join(".git").is_file());
        let watcher = SkyGitHeadWatcher::start(&worktree_dir, &SystemGit)
            .expect("start HEAD watcher on linked worktree");
        assert_ne!(watcher.targets().git_dir, watcher.targets().git_common_dir);
        assert!(
            watcher
                .targets()
                .watch_paths
                .contains(&watcher.targets().git_dir.join("HEAD"))
        );
        assert!(
            watcher
                .targets()
                .watch_paths
                .contains(&watcher.targets().git_common_dir.join("packed-refs"))
        );

        // Separate committed bytes from overlaid local working-tree edits (`BS-R08`, `4-Q79`):
        // Commit a valid Star on `main`, then leave an INVALID local uncommitted edit on disk.
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.ensure_project(&project_id, repo.path()).unwrap();
        let before_oid = git_ok(repo.path(), &["rev-parse", "HEAD"]);

        let valid_committed =
            valid_charges_note("Bill totals include handling and processing fees.");
        write_file(
            repo.path(),
            "observatory/billing/charges.md",
            &valid_committed,
        );
        git_ok(repo.path(), &["add", "observatory/billing/charges.md"]);
        git_ok(repo.path(), &["commit", "-m", "Valid git arrival"]);

        let local_dirty_invalid = valid_charges_note("Unsaved broken human edit without period");
        write_file(
            repo.path(),
            "observatory/billing/charges.md",
            &local_dirty_invalid,
        );

        let mut watchers = RecordingWatchers(Vec::new());
        let mut notifier = RecordingNotifier(Vec::new());
        let outcome = app
            .reconcile_external_head_change_with_runner(
                &project_id,
                repo.path(),
                "main",
                &before_oid,
                &mut watchers,
                &mut notifier,
                &SystemGit,
            )
            .unwrap();
        assert_eq!(outcome.import_reports.len(), 1);
        assert_eq!(
            outcome.import_reports[0].accepted_stars,
            vec![StarId(STAR_ID.to_owned())],
            "committed valid Star must be accepted independently of overlaid local edit"
        );
        assert!(outcome.import_reports[0].quarantined_stars.is_empty());
        assert_eq!(
            fs::read_to_string(repo.path().join("observatory/billing/charges.md")).unwrap(),
            local_dirty_invalid,
            "Git arrival import must never overwrite local working-tree bytes"
        );
    }

    struct BlockingSseServer {
        endpoint: String,
        addr: std::net::SocketAddr,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        started_rx: std::sync::mpsc::Receiver<()>,
        disconnected_rx: std::sync::mpsc::Receiver<()>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl BlockingSseServer {
        fn spawn(release_rx: Option<std::sync::mpsc::Receiver<()>>) -> Self {
            use std::io::{ErrorKind, Read, Write};
            use std::net::TcpListener;
            use std::sync::atomic::{AtomicBool, Ordering};
            use std::sync::{Arc, mpsc};
            use std::time::Duration;

            let listener = TcpListener::bind("127.0.0.1:0").expect("bind blocking sse server");
            let addr = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_thread = Arc::clone(&stop);
            let (started_tx, started_rx) = mpsc::channel();
            let (disconnected_tx, disconnected_rx) = mpsc::channel();
            let handle = std::thread::spawn(move || {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                if stop_thread.load(Ordering::SeqCst) {
                    return;
                }
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                let mut req_buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut expected_total: Option<usize> = None;
                loop {
                    match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            req_buf.extend_from_slice(&tmp[..n]);
                            if expected_total.is_none()
                                && let Some(pos) =
                                    req_buf.windows(4).position(|window| window == b"\r\n\r\n")
                            {
                                let headers = String::from_utf8_lossy(&req_buf[..pos]);
                                let content_len = headers
                                    .lines()
                                    .find_map(|line| {
                                        let (k, v) = line.split_once(':')?;
                                        k.eq_ignore_ascii_case("content-length")
                                            .then(|| v.trim().parse::<usize>().ok())
                                            .flatten()
                                    })
                                    .unwrap_or(0);
                                expected_total = Some(pos + 4 + content_len);
                            }
                            if let Some(total) = expected_total
                                && req_buf.len() >= total
                            {
                                break;
                            }
                        }
                    }
                }
                let _ = started_tx.send(());
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                );
                let first = "data: {\"model\":\"fixture\",\"choices\":[{\"delta\":{\"content\":\"working\"}}]}\n\n";
                let first_chunk = format!("{:X}\r\n{}\r\n", first.len(), first);
                let _ = stream.write_all(first_chunk.as_bytes());
                let _ = stream.flush();

                if let Some(release) = release_rx {
                    let _ = stream.set_nonblocking(true);
                    let mut probe = [0u8; 64];
                    loop {
                        if stop_thread.load(Ordering::SeqCst) {
                            return;
                        }
                        match stream.read(&mut probe) {
                            Ok(0) => {
                                let _ = disconnected_tx.send(());
                                return;
                            }
                            Err(err) if err.kind() != ErrorKind::WouldBlock => {
                                let _ = disconnected_tx.send(());
                                return;
                            }
                            _ => {}
                        }
                        match release.recv_timeout(Duration::from_millis(10)) {
                            Ok(()) => {
                                let _ = stream.set_nonblocking(false);
                                let tail = "data: {\"model\":\"fixture\",\"choices\":[{\"delta\":{\"content\":\" done.\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}\n\ndata: [DONE]\n\n";
                                let tail_chunk =
                                    format!("{:X}\r\n{}\r\n0\r\n\r\n", tail.len(), tail);
                                let _ = stream.write_all(tail_chunk.as_bytes());
                                let _ = stream.flush();
                                let _ = stream.shutdown(std::net::Shutdown::Write);
                                let mut drain = [0u8; 64];
                                while matches!(stream.read(&mut drain), Ok(n) if n > 0) {}
                                return;
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    }
                } else {
                    let _ = stream.set_nonblocking(true);
                    let mut rest = [0u8; 256];
                    loop {
                        if stop_thread.load(Ordering::SeqCst) {
                            return;
                        }
                        match stream.read(&mut rest) {
                            Ok(0) => {
                                let _ = disconnected_tx.send(());
                                return;
                            }
                            Err(err) if err.kind() != ErrorKind::WouldBlock => {
                                let _ = disconnected_tx.send(());
                                return;
                            }
                            _ => std::thread::sleep(Duration::from_millis(10)),
                        }
                    }
                }
            });
            Self {
                endpoint: format!("http://{addr}"),
                addr,
                stop,
                started_rx,
                disconnected_rx,
                handle: Some(handle),
            }
        }
    }

    impl Drop for BlockingSseServer {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = std::net::TcpStream::connect(self.addr);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn register_ollama_route(
        service: &PersistenceService,
        id_prefix: &str,
        endpoint: String,
    ) -> String {
        let conn = service
            .upsert_provider_connection(UpsertProviderConnectionRequest {
                id: Some(format!("conn-{id_prefix}")),
                provider_id: "ollama".to_owned(),
                display_name: format!("Blocking {id_prefix}"),
                endpoint_url: Some(endpoint),
                default_model: "fixture".to_owned(),
                enabled: Some(true),
                max_concurrency: Some(4),
                api_key: None,
                version: None,
            })
            .unwrap()
            .connection;
        let route_id = format!("route-{id_prefix}");
        service
            .upsert_provider_route(UpsertProviderRouteRequest {
                id: Some(route_id.clone()),
                name: format!("Route {id_prefix}"),
                strategy: "priority".to_owned(),
                max_attempts: Some(1),
                attempt_timeout_ms: Some(30_000),
                route_timeout_ms: Some(60_000),
                enabled: Some(true),
                targets: vec![RouteTarget {
                    position: 0,
                    connection_id: conn.id,
                    model_id: "fixture".to_owned(),
                    enabled: true,
                }],
                version: None,
            })
            .unwrap();
        route_id
    }

    #[test]
    fn external_pull_cancels_blocking_executors_parks_pulsation_in_checkpoint_interrupts_pipeline_and_leaves_read_only_running()
     {
        use std::sync::mpsc;
        use std::time::Duration;

        let (_data, repo, service, project_id) = seed_project();
        service
            .open_project(OpenProjectRequest {
                project_id: project_id.clone(),
            })
            .unwrap();
        let app = sky_app(service.database_path());
        // This test drives `reconcile_external_head_change_with_runner` synchronously with custom
        // recording hooks, so stop the background watcher started by `open_project` to keep the
        // manual call deterministic (`open_project_live_head_watcher_...` covers the live loop).
        app.stop_head_watcher(&project_id);
        let base_oid = git_ok(repo.path(), &["rev-parse", "HEAD"]);

        let pulse_server = BlockingSseServer::spawn(None);
        let pipe_writer_server = BlockingSseServer::spawn(None);
        let (ro_release_tx, ro_release_rx) = mpsc::channel();
        let pipe_reader_server = BlockingSseServer::spawn(Some(ro_release_rx));

        let writer_route =
            register_ollama_route(&service, "pipe-w", pipe_writer_server.endpoint.clone());
        let reader_route =
            register_ollama_route(&service, "pipe-r", pipe_reader_server.endpoint.clone());

        // Point the legacy-openai provider connection to our loopback blocking server (same as
        // `composition_support::Harness`), and enable v4 composed stages so the pulsation
        // dispatches directly through `llm_router` without synthetic test fallback.
        {
            let db = service.connection().unwrap();
            db.execute(
                "UPDATE provider_connections SET provider_id='ollama', endpoint_url=?1 WHERE id='legacy-openai'",
                [&pulse_server.endpoint],
            )
            .unwrap();
            db.execute(
                "INSERT INTO runtime_settings(key, value, updated_at)
                 VALUES ('runtime.routing_v2_mode', 'off', '2026-12-05T00:00:00Z')
                 ON CONFLICT(key) DO UPDATE SET value = 'off'",
                [],
            )
            .unwrap();
        }
        service
            .update_composition_settings(
                &project_id,
                CompositionSettings {
                    enabled: true,
                    ..CompositionSettings::default()
                }
                .with_all_recipes_qualified(),
            )
            .unwrap();

        let created_tasks = TaskService::new(service.clone())
            .create(CreateTasksRequest {
                project_id: project_id.clone(),
                request_id: "sky-4q91-task".to_owned(),
                tasks: vec![TaskDraft {
                    title: "Validate billing fee".to_owned(),
                    kind: TaskKind::Feature,
                    description: "Ensure compute_bill in src/bill.rs validates negative fees."
                        .to_owned(),
                    criteria: vec![AcceptanceCriterion {
                        id: "ac-1".to_owned(),
                        description: "compute_bill rejects negative fees".to_owned(),
                    }],
                    dependencies: vec![],
                    feature_id: None,
                }],
            })
            .unwrap();
        let pulse = service
            .create_pulsation_from_tasks(CreatePulsationFromTasksRequest {
                project_id: project_id.clone(),
                request_id: "sky-4q91-dispatch".to_owned(),
                title: "External Pull Pause Proof".to_owned(),
                tasks: created_tasks
                    .iter()
                    .map(|task| TaskSelection {
                        task_id: task.id.clone(),
                        expected_revision: task.revision,
                        manual_path_hint: None,
                    })
                    .collect(),
            })
            .unwrap();
        let pulse_job_id: String = service
            .connection()
            .unwrap()
            .query_row(
                "SELECT id FROM jobs WHERE pulsation_id = ?1 ORDER BY created_at DESC LIMIT 1",
                [&pulse.id],
                |row| row.get(0),
            )
            .unwrap();
        let pulse_sky_key = crate::sky_host::agent_session::stage_unit_key(&pulse_job_id, "serial");
        let _pulse_sky_token = app
            .transport()
            .open_step(
                StepRegistration::own_project(pulse_sky_key.clone(), &project_id, 5, 5),
                StepBinding {
                    context: HostSearchContext {
                        project_id: project_id.clone(),
                        branch_ref: "main".to_owned(),
                        head_oid: base_oid.clone(),
                        execution_id: pulse_sky_key.0.clone(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "intake".to_owned(),
                        host_context_only: false,
                        capabilities: vec![
                            SkyCapability::ReadStar,
                            SkyCapability::ProposeStarsUpsert(StarKind::Behavior),
                        ],
                        query_limit: 5,
                        proposal_limit: 5,
                    },
                },
            )
            .unwrap();

        // Create a writing custom pipeline (API step carrying a Sky write grant).
        let writer_pipeline = match service
            .save_custom_pipeline(SaveCustomPipelineRequest {
                project_id: project_id.clone(),
                pipeline_id: None,
                expected_version: None,
                scope: None,
                parent_pipeline_id: None,
                name: "Writing API Step".to_owned(),
                description: String::new(),
                definition: CustomPipelineDefinitionV1 {
                    schema_version: 1,
                    trigger: PipelineTrigger::Manual,
                    steps: vec![PipelineStep::Agent(AgentStep {
                        id: "writer-step".to_owned(),
                        label: "Writer Step".to_owned(),
                        agent: StepAgent {
                            transport: StepTransport::Api,
                            backend: None,
                            model: None,
                            model_profile: None,
                            thinking_level: "default".to_owned(),
                            api_route_id: Some(writer_route),
                        },
                        instructions: "Propose a star.".to_owned(),
                        output: StepOutput::Text,
                        sky: Some(Box::new(AgentSkyGrantV1 {
                            search_types: vec![AgentSkySearchType::Project],
                            propose_star_kinds: vec![AgentSkyStarKind::Behavior],
                            ..Default::default()
                        })),
                    })],
                },
            })
            .unwrap()
        {
            SaveCustomPipelineOutcome::Saved { pipeline } => *pipeline,
            SaveCustomPipelineOutcome::Invalid { errors } => panic!("{errors:?}"),
        };
        let writer_run_id = service
            .start_custom_pipeline_run(&project_id, &writer_pipeline.id)
            .unwrap();
        let writer_claim = service
            .claim_next_automation_step()
            .unwrap()
            .expect("claim writing pipeline step");
        assert_eq!(writer_claim.run_id, writer_run_id);
        let writer_sky_key = writer_claim.sky_key();
        let _writer_sky_token = app
            .transport()
            .open_step(
                StepRegistration::own_project(writer_sky_key.clone(), &project_id, 5, 5),
                StepBinding {
                    context: HostSearchContext {
                        project_id: project_id.clone(),
                        branch_ref: "main".to_owned(),
                        head_oid: base_oid.clone(),
                        execution_id: writer_sky_key.0.clone(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "writer-step".to_owned(),
                        host_context_only: false,
                        capabilities: vec![
                            SkyCapability::ReadStar,
                            SkyCapability::ProposeStarsUpsert(StarKind::Behavior),
                        ],
                        query_limit: 5,
                        proposal_limit: 5,
                    },
                },
            )
            .unwrap();

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let shutdown = tokio_util::sync::CancellationToken::new();

        let pulse_service = service.clone();
        let pulse_task =
            runtime.spawn(async move { pulse_service.process_next_pending_job().await });
        let writer_service = service.clone();
        let writer_shutdown = shutdown.clone();
        let writer_task = runtime.spawn(async move {
            writer_service
                .run_automation_step(writer_claim, writer_shutdown)
                .await;
        });

        // Wait until BOTH blocking executors are actively in flight inside the fake HTTP servers.
        if let Err(err) = pulse_server
            .started_rx
            .recv_timeout(Duration::from_secs(15))
        {
            let db = service.connection().unwrap();
            let pstate: (String, String) = db
                .query_row(
                    "SELECT stage, status FROM pulsations WHERE id = ?1",
                    [&pulse.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            let jstate: (String, Option<String>) = db
                .query_row(
                    "SELECT status, last_error FROM jobs WHERE id = ?1",
                    [&pulse_job_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            let attempts: Vec<(String, Option<String>)> = db
                .prepare("SELECT outcome, error_kind FROM llm_attempts")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            panic!(
                "pulsation executor must enter blocking call: {err:?}; pulse={pstate:?} job={jstate:?} attempts={attempts:?}"
            );
        }
        pipe_writer_server
            .started_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("writing pipeline executor must enter blocking call");

        // Perform a real Git commit on `main` (simulating an external pull) and reconcile.
        write_file(repo.path(), "src/external_pull.rs", "pub fn pulled() {}\n");
        git_ok(repo.path(), &["add", "src/external_pull.rs"]);
        git_ok(repo.path(), &["commit", "-m", "External pull commit"]);
        let pull_oid = git_ok(repo.path(), &["rev-parse", "HEAD"]);

        let mut watchers = RecordingWatchers(Vec::new());
        let mut notifier = RecordingNotifier(Vec::new());
        let outcome = app
            .reconcile_external_head_change_with_runner(
                &project_id,
                repo.path(),
                "main",
                &base_oid,
                &mut watchers,
                &mut notifier,
                &SystemGit,
            )
            .unwrap();
        assert_eq!(outcome.pause_reason, Some(BASE_CHANGED_PAUSE_REASON));
        assert!(outcome.paused_pulsations.contains(&pulse.id));
        assert!(outcome.paused_jobs.contains(&pulse_job_id));
        assert!(outcome.paused_pipeline_runs.contains(&writer_run_id));

        // 1. Both blocking executors MUST observe cancellation and stop cleanly.
        pulse_server
            .disconnected_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("pulsation blocking executor must receive cancellation");
        pipe_writer_server
            .disconnected_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("writing pipeline blocking executor must receive cancellation");
        let pulse_result = runtime.block_on(pulse_task).unwrap();
        assert!(
            pulse_result.is_ok(),
            "base_changed parks cleanly in checkpoint: {pulse_result:?}"
        );
        runtime.block_on(writer_task).unwrap();

        // 2. Pulsation landed in `PulsationStatus::Checkpoint` (valid enum!), with `stage_failure_requests`
        //    allowing retry, `error_code = 'base_changed'`, exact diagnostic, and saved Sky step state.
        let db = service.connection().unwrap();
        let (pulse_status_raw, state_version): (String, u64) = db
            .query_row(
                "SELECT status, state_version FROM pulsations WHERE id = ?1",
                [&pulse.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            PulsationStatus::from_db_value(&pulse_status_raw),
            Some(PulsationStatus::Checkpoint)
        );
        let (checkpoint_id, failure_class, allow_retry, error_code, diagnostic): (
            String,
            String,
            i64,
            String,
            String,
        ) = db
            .query_row(
                "SELECT checkpoint_id, failure_class, allow_retry, error_code, diagnostic
                 FROM stage_failure_requests
                 WHERE pulsation_id = ?1 AND decision IS NULL
                 ORDER BY created_at DESC LIMIT 1",
                [&pulse.id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(failure_class, "stale_input");
        assert_eq!(allow_retry, 1);
        assert_eq!(error_code, "base_changed");
        assert_eq!(
            diagnostic,
            format!("base_changed: {BASE_CHANGED_PAUSE_MESSAGE}")
        );
        assert!(
            load_paused_step(&db, &pulse_sky_key).unwrap().is_some(),
            "pulsation engine must persist paused Sky step state in the checkpoint transaction"
        );
        assert_eq!(
            crate::sky_host::step_state::load_paused_step_reason(&db, &pulse_sky_key)
                .unwrap()
                .as_deref(),
            Some("base_changed")
        );

        // Retrying the parked stage resumes the pulsation and requeues the job.
        let resumed_pulse = service
            .resolve_stage_failure(ResolveStageFailureRequest {
                checkpoint_id,
                expected_state_version: state_version,
                decision: StageFailureDecision::RetryStage,
                feedback: None,
            })
            .unwrap()
            .pulsation;
        assert_eq!(resumed_pulse.status, PulsationStatus::Planning);
        let (reclaimed_job, _tok) = service
            .claim_next_pending_job()
            .unwrap()
            .expect("retried pulsation job must be claimable again");
        assert_eq!(reclaimed_job.id, pulse_job_id);

        // 3. Writing custom pipeline run & step landed in `interrupted` with exact message + `pause_step`,
        //    and `resume_custom_pipeline_run` queues attempt 2.
        let expected_pipe_error = format!("base_changed: {BASE_CHANGED_PAUSE_MESSAGE}");
        let writer_view = service
            .custom_pipeline_run(&project_id, &writer_run_id)
            .unwrap();
        assert_eq!(writer_view.status, PipelineRunStatus::Interrupted);
        assert_eq!(
            writer_view.error.as_deref(),
            Some(expected_pipe_error.as_str())
        );
        let writer_step = writer_view.step(0).unwrap();
        assert_eq!(writer_step.status, StepRunStatus::Interrupted);
        assert_eq!(
            writer_step.error.as_deref(),
            Some(expected_pipe_error.as_str())
        );
        assert!(
            load_paused_step(&db, &writer_sky_key).unwrap().is_some(),
            "pipeline engine must persist paused Sky step state in its own transaction"
        );
        assert_eq!(
            crate::sky_host::step_state::load_paused_step_reason(&db, &writer_sky_key)
                .unwrap()
                .as_deref(),
            Some("base_changed")
        );
        service
            .resume_custom_pipeline_run(&project_id, &writer_run_id)
            .unwrap();
        let resumed_pipe = service
            .custom_pipeline_run(&project_id, &writer_run_id)
            .unwrap();
        assert_eq!(resumed_pipe.status, PipelineRunStatus::Queued);
        assert_eq!(resumed_pipe.step(0).unwrap().attempt, 2);
        assert_eq!(resumed_pipe.step(0).unwrap().status, StepRunStatus::Queued);
        // Cancel the resumed writer run so the single project automation slot is free for Phase 2.
        service
            .cancel_custom_pipeline_run(&project_id, &writer_run_id)
            .unwrap();
        drop(db);

        // 4. Phase 2 — Read-only custom pipeline step is NEVER cancelled by same-branch pull OR
        //    external branch switch, and continues until E2 revokes its Sky token on branch switch.
        let reader_pipeline = match service
            .save_custom_pipeline(SaveCustomPipelineRequest {
                project_id: project_id.clone(),
                pipeline_id: None,
                expected_version: None,
                scope: None,
                parent_pipeline_id: None,
                name: "Read-Only API Step".to_owned(),
                description: String::new(),
                definition: CustomPipelineDefinitionV1 {
                    schema_version: 1,
                    trigger: PipelineTrigger::Manual,
                    steps: vec![PipelineStep::Agent(AgentStep {
                        id: "reader-step".to_owned(),
                        label: "Reader Step".to_owned(),
                        agent: StepAgent {
                            transport: StepTransport::Api,
                            backend: None,
                            model: None,
                            model_profile: None,
                            thinking_level: "default".to_owned(),
                            api_route_id: Some(reader_route),
                        },
                        instructions: "Inspect billing.".to_owned(),
                        output: StepOutput::Text,
                        sky: Some(Box::new(AgentSkyGrantV1 {
                            search_types: vec![AgentSkySearchType::Project],
                            read_star: true,
                            ..Default::default()
                        })),
                    })],
                },
            })
            .unwrap()
        {
            SaveCustomPipelineOutcome::Saved { pipeline } => *pipeline,
            SaveCustomPipelineOutcome::Invalid { errors } => panic!("{errors:?}"),
        };
        let reader_run_id = service
            .start_custom_pipeline_run(&project_id, &reader_pipeline.id)
            .unwrap();
        let reader_claim = service
            .claim_next_automation_step()
            .unwrap()
            .expect("claim read-only pipeline step");
        assert_eq!(reader_claim.run_id, reader_run_id);
        let reader_sky_key = reader_claim.sky_key();
        let reader_sky_token = app
            .transport()
            .open_step(
                StepRegistration::own_project(reader_sky_key.clone(), &project_id, 5, 0),
                StepBinding {
                    context: HostSearchContext {
                        project_id: project_id.clone(),
                        branch_ref: "main".to_owned(),
                        head_oid: pull_oid.clone(),
                        execution_id: reader_sky_key.0.clone(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "reader-step".to_owned(),
                        host_context_only: false,
                        capabilities: vec![SkyCapability::ReadStar],
                        query_limit: 5,
                        proposal_limit: 0,
                    },
                },
            )
            .unwrap();

        let reader_service = service.clone();
        let reader_shutdown = shutdown.clone();
        let reader_task = runtime.spawn(async move {
            reader_service
                .run_automation_step(reader_claim, reader_shutdown)
                .await;
        });
        pipe_reader_server
            .started_rx
            .recv_timeout(Duration::from_secs(15))
            .expect("read-only pipeline executor must enter blocking call");

        // External switch to a new branch revokes the read-only step's E2 token without cancelling it.
        git_ok(repo.path(), &["checkout", "-b", "feat/external-ro"]);
        let ro_outcome = app
            .reconcile_external_head_change_with_runner(
                &project_id,
                repo.path(),
                "main",
                &pull_oid,
                &mut watchers,
                &mut notifier,
                &SystemGit,
            )
            .unwrap();
        assert!(!ro_outcome.paused_pipeline_runs.contains(&reader_run_id));
        assert!(
            pipe_reader_server.disconnected_rx.try_recv().is_err(),
            "read-only pipeline step must NOT be cancelled on external branch switch"
        );
        let revoked = app
            .transport()
            .authorize_step_token(&reader_sky_key, &reader_sky_token.plaintext_token)
            .expect_err("external branch switch must revoke read-only E2 token");
        assert_eq!(revoked.error.code, ToolErrorCode::InvalidExecution);

        // Release the read-only executor; it finishes cleanly without Sky.
        ro_release_tx.send(()).unwrap();
        runtime.block_on(reader_task).unwrap();
        let finished_ro = service
            .custom_pipeline_run(&project_id, &reader_run_id)
            .unwrap();
        assert_eq!(
            finished_ro.status,
            PipelineRunStatus::Done,
            "read-only pipeline step error={:?}",
            finished_ro.error
        );
        assert!(crate::sky_host::app::shutdown_sky_app(
            service.database_path()
        ));
    }

    #[test]
    fn open_project_live_head_watcher_reconciles_external_git_switch_reopens_archives_and_skips_non_git()
     {
        use std::time::{Duration, Instant};

        let (_data, repo, service, project_id) = seed_project();

        // Create a second branch with a real commit, then return to `main` before opening.
        git_ok(repo.path(), &["checkout", "-b", "feat/live-watch"]);
        write_file(
            repo.path(),
            "observatory/billing/charges.md",
            &valid_charges_note("Bill totals reflect the watched branch."),
        );
        git_ok(repo.path(), &["add", "observatory/billing/charges.md"]);
        git_ok(repo.path(), &["commit", "-m", "Update note on live-watch"]);
        let target_oid = git_ok(repo.path(), &["rev-parse", "HEAD"]);
        git_ok(repo.path(), &["switch", "main"]);

        // 1. Non-Git projects never start a HEAD watcher (`4-Q94`).
        let non_git_dir = tempfile::tempdir().unwrap();
        let non_git_project = service
            .create_project(CreateProjectRequest {
                workspace_path: non_git_dir.path().to_string_lossy().into_owned(),
                name: Some("Plain Non-Git Project".to_owned()),
            })
            .unwrap()
            .project;
        service
            .open_project(OpenProjectRequest {
                project_id: non_git_project.id.clone(),
            })
            .unwrap();
        let app = sky_app(service.database_path());
        assert!(
            !app.is_head_watcher_active(&non_git_project.id),
            "non-Git project must not start a HEAD watcher"
        );

        // 2. Opening a Git project starts a watcher; attaching Sky indexes `main`, and reopening
        //    replaces the watcher (`4-Q94`).
        service
            .open_project(OpenProjectRequest {
                project_id: project_id.clone(),
            })
            .unwrap();
        assert!(app.is_head_watcher_active(&project_id));
        let token_1 = app
            .head_watcher_token(&project_id)
            .expect("first watcher token");
        app.ensure_project(&project_id, repo.path()).unwrap();
        let initial_gen = open_sky_index(app.index_dir(), &project_id)
            .unwrap()
            .active_generation
            .expect("initial active generation on main");
        assert_eq!(initial_gen.branch_ref, "main");

        service
            .open_project(OpenProjectRequest {
                project_id: project_id.clone(),
            })
            .unwrap();
        let token_2 = app
            .head_watcher_token(&project_id)
            .expect("replaced watcher token");
        assert!(
            token_2 > token_1,
            "reopening project must replace its HEAD watcher (token_1={token_1}, token_2={token_2})"
        );

        // 3. External `git switch` with real Git is detected asynchronously by the live watcher
        //    loop and moves the active generation to `feat/live-watch` (polled, no fixed sleep).
        git_ok(repo.path(), &["switch", "feat/live-watch"]);

        let deadline = Instant::now() + Duration::from_secs(15);
        let switched_gen = loop {
            if let Ok(handle) = open_sky_index(app.index_dir(), &project_id)
                && let Some(active) = handle.active_generation
                && active.branch_ref == "feat/live-watch"
                && active.head_oid == target_oid
            {
                break active;
            }
            assert!(
                Instant::now() < deadline,
                "live HEAD watcher did not reconcile external git switch within 15s (observed_oid={:?})",
                app.head_watcher_observed_oid(&project_id)
            );
            std::thread::sleep(Duration::from_millis(15));
        };
        assert_eq!(switched_gen.branch_ref, "feat/live-watch");
        assert_eq!(switched_gen.head_oid, target_oid);
        assert!(switched_gen.seq > initial_gen.seq);

        // Notices are recorded as structured data for slice 4h (`4-Q94`).
        let notices = loop {
            let current = app.head_watcher_notices(&project_id);
            if !current.is_empty() {
                break current;
            }
            assert!(
                Instant::now() < deadline,
                "live HEAD watcher did not record a structured notice after external switch"
            );
            std::thread::sleep(Duration::from_millis(15));
        };
        assert!(
            notices
                .iter()
                .any(|notice| notice.branch_ref == "feat/live-watch"
                    && notice.head_oid == target_oid),
            "expected structured notice for feat/live-watch, got {notices:?}"
        );

        // 4. Archiving the project stops and drops its HEAD watcher (`4-Q94`).
        service
            .archive_project(ArchiveProjectRequest {
                project_id: project_id.clone(),
            })
            .unwrap();
        assert!(
            !app.is_head_watcher_active(&project_id),
            "archiving a project must stop its HEAD watcher"
        );
        assert!(crate::sky_host::app::shutdown_sky_app(
            service.database_path()
        ));
    }

    /// 5-Q12 (1) & (2): when the app crashes between requesting a `base_changed` pause and the
    /// owning engines parking their running executions, startup recovery restores the pulsation
    /// job as a retryable `base_changed` checkpoint (with `FailureClass::StaleInput` and
    /// `base_changed` detail) and the custom pipeline run as a `base_changed` interruption with
    /// paused Sky step state (`V86`, `FD2`), NOT an ordinary restart interruption.
    #[test]
    fn base_changed_pause_survives_crash_between_request_and_parking_for_pulsation_and_pipeline() {
        let (data, repo, service, project_id) = seed_project();
        service
            .open_project(OpenProjectRequest {
                project_id: project_id.clone(),
            })
            .unwrap();
        let app = sky_app(service.database_path());
        app.stop_head_watcher(&project_id);
        let base_oid = read_head_oid(&SystemGit, repo.path()).unwrap();

        // 1. Seed a running pulsation stage job with an open Sky step (and 2 debited queries).
        let pulse_id = service
            .create_pulsation(crate::persistence_service::CreatePulsationRequest {
                project_id: project_id.clone(),
                feature_name: "Crash Between Request And Park".to_owned(),
            })
            .unwrap()
            .pulsation
            .id;
        let (claimed_job, _cancel_tok) = service
            .claim_next_pending_job()
            .unwrap()
            .expect("claim pulsation job");
        assert_eq!(claimed_job.pulsation_id.as_deref(), Some(pulse_id.as_str()));
        let pulse_sky_key =
            crate::sky_host::agent_session::stage_unit_key(&claimed_job.id, "serial");
        app.transport()
            .open_step(
                StepRegistration::own_project(pulse_sky_key.clone(), &project_id, 5, 5),
                StepBinding {
                    context: HostSearchContext {
                        project_id: project_id.clone(),
                        branch_ref: "main".to_owned(),
                        head_oid: base_oid.clone(),
                        execution_id: pulse_sky_key.0.clone(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "intake".to_owned(),
                        host_context_only: false,
                        capabilities: vec![
                            SkyCapability::ReadStar,
                            SkyCapability::ProposeStarsUpsert(StarKind::Behavior),
                        ],
                        query_limit: 5,
                        proposal_limit: 5,
                    },
                },
            )
            .unwrap();
        app.transport()
            .tools()
            .states()
            .reserve_queries(&pulse_sky_key, 2, 5)
            .unwrap();

        // 2. Seed a running writing custom pipeline step with an open Sky step (and 1 debited query).
        let writer_route = register_ollama_route(
            &service,
            "crash-w",
            "http://127.0.0.1:9/v1/chat/completions".to_owned(),
        );
        let writer_pipeline = match service
            .save_custom_pipeline(SaveCustomPipelineRequest {
                project_id: project_id.clone(),
                pipeline_id: None,
                expected_version: None,
                scope: None,
                parent_pipeline_id: None,
                name: "Crash BaseChanged Writer".to_owned(),
                description: "Writing API step with Sky proposal grant".to_owned(),
                definition: CustomPipelineDefinitionV1 {
                    schema_version: 1,
                    trigger: PipelineTrigger::Manual,
                    steps: vec![PipelineStep::Agent(AgentStep {
                        id: "writer-step".to_owned(),
                        label: "Sky Writer".to_owned(),
                        agent: StepAgent {
                            transport: StepTransport::Api,
                            backend: None,
                            model: None,
                            model_profile: None,
                            thinking_level: "default".to_owned(),
                            api_route_id: Some(writer_route),
                        },
                        instructions: "Write Sky notes.".to_owned(),
                        output: StepOutput::Text,
                        sky: Some(Box::new(AgentSkyGrantV1 {
                            read_star: true,
                            propose_star_kinds: vec![AgentSkyStarKind::Behavior],
                            query_limit: Some(5),
                            proposal_limit: Some(5),
                            ..Default::default()
                        })),
                    })],
                },
            })
            .unwrap()
        {
            SaveCustomPipelineOutcome::Saved { pipeline } => *pipeline,
            other => panic!("expected saved writer pipeline, got {other:?}"),
        };
        let writer_run_id = service
            .start_custom_pipeline_run(&project_id, &writer_pipeline.id)
            .unwrap();
        let writer_claim = service
            .claim_next_automation_step()
            .unwrap()
            .expect("claim writing pipeline step");
        assert_eq!(writer_claim.run_id, writer_run_id);
        let writer_sky_key = writer_claim.sky_key();
        app.transport()
            .open_step(
                StepRegistration::own_project(writer_sky_key.clone(), &project_id, 5, 5),
                StepBinding {
                    context: HostSearchContext {
                        project_id: project_id.clone(),
                        branch_ref: "main".to_owned(),
                        head_oid: base_oid.clone(),
                        execution_id: writer_sky_key.0.clone(),
                        active_feature_constellation: None,
                        required_context_paths: Vec::new(),
                        active_stage_role: None,
                        stage_allowed_kinds: None,
                    },
                    policy: ExecutorSkyPolicy {
                        executor_id: "writer-step".to_owned(),
                        host_context_only: false,
                        capabilities: vec![
                            SkyCapability::ReadStar,
                            SkyCapability::ProposeStarsUpsert(StarKind::Behavior),
                        ],
                        query_limit: 5,
                        proposal_limit: 5,
                    },
                },
            )
            .unwrap();
        app.transport()
            .tools()
            .states()
            .reserve_queries(&writer_sky_key, 1, 5)
            .unwrap();

        // 3. External same-branch commit triggers `request_base_changed_pause_for_project`,
        //    persisting `base_changed` requests + Sky step snapshots BEFORE parking runs.
        fs::write(
            repo.path().join("src/bill.rs"),
            "pub fn compute_bill(amount: i64, fee: i64) -> i64 {\n    let subtotal = amount;\n    subtotal + fee\n}\n",
        )
        .unwrap();
        git_ok(repo.path(), &["add", "--", "."]);
        git_ok(repo.path(), &["commit", "-q", "-m", "external pull"]);
        let mut watchers = RecordingWatchers(Vec::new());
        let mut notifier = RecordingNotifier(Vec::new());
        let outcome = app
            .reconcile_external_head_change_with_runner(
                &project_id,
                repo.path(),
                "main",
                &base_oid,
                &mut watchers,
                &mut notifier,
                &SystemGit,
            )
            .unwrap();
        assert_eq!(outcome.paused_jobs, vec![claimed_job.id.clone()]);
        assert_eq!(outcome.paused_pipeline_runs, vec![writer_run_id.clone()]);

        // 4. Simulate an immediate crash BEFORE either engine can run its parking transaction:
        //    stop and evict the in-memory `SkyApp` and drop `service` so zero process memory survives.
        assert!(crate::sky_host::app::shutdown_sky_app(
            service.database_path()
        ));
        drop(app);
        drop(service);

        // 5. Reopen a brand-new `PersistenceService` and run startup recovery.
        let restarted = PersistenceService::initialize(data.path()).unwrap();
        restarted.recover_interrupted_jobs().unwrap();
        restarted.recover_automation_lane().unwrap();

        let db = restarted.connection().unwrap();
        let expected_detail = format!("base_changed: {BASE_CHANGED_PAUSE_MESSAGE}");

        // Pulsation job must be parked in a retryable `base_changed` checkpoint (NOT reset to pending).
        let (pulse_status, job_status, job_last_error): (String, String, Option<String>) = db
            .query_row(
                "SELECT p.status, j.status, j.last_error
                 FROM pulsations p JOIN jobs j ON j.pulsation_id = p.id
                 WHERE j.id = ?1",
                [&claimed_job.id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(pulse_status, "checkpoint");
        assert_eq!(job_status, "interrupted");
        assert_eq!(job_last_error.as_deref(), Some(expected_detail.as_str()));

        let (failure_class, allow_retry, error_code, diagnostic): (String, i64, String, String) =
            db.query_row(
                "SELECT failure_class, allow_retry, error_code, diagnostic
                 FROM stage_failure_requests
                 WHERE pulsation_id = ?1 AND decision IS NULL
                 ORDER BY created_at DESC LIMIT 1",
                [&pulse_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(failure_class, "stale_input");
        assert_eq!(allow_retry, 1);
        assert_eq!(error_code, "base_changed");
        assert_eq!(diagnostic, expected_detail);

        let recovered_pulse_step = load_paused_step(&db, &pulse_sky_key)
            .unwrap()
            .expect("pulsation Sky step state must survive crash");
        assert_eq!(recovered_pulse_step.queries_used, 2);
        assert_eq!(
            crate::sky_host::step_state::load_paused_step_reason(&db, &pulse_sky_key)
                .unwrap()
                .as_deref(),
            Some("base_changed")
        );

        // Custom pipeline run must be `interrupted` with `base_changed` detail (NOT ordinary app close)
        // and its paused Sky step state must survive with `pause_reason = 'base_changed'`.
        let writer_view = restarted
            .custom_pipeline_run(&project_id, &writer_run_id)
            .unwrap();
        assert_eq!(writer_view.status, PipelineRunStatus::Interrupted);
        assert_eq!(writer_view.error.as_deref(), Some(expected_detail.as_str()));
        let writer_step = writer_view.step(0).unwrap();
        assert_eq!(writer_step.status, StepRunStatus::Interrupted);
        assert_eq!(writer_step.error.as_deref(), Some(expected_detail.as_str()));

        let recovered_pipe_step = load_paused_step(&db, &writer_sky_key)
            .unwrap()
            .expect("pipeline Sky step state must survive crash");
        assert_eq!(recovered_pipe_step.queries_used, 1);
        assert_eq!(
            crate::sky_host::step_state::load_paused_step_reason(&db, &writer_sky_key)
                .unwrap()
                .as_deref(),
            Some("base_changed")
        );

        // Pending rows must be consumed by recovery.
        let pending_remaining: i64 = db
            .query_row(
                "SELECT count(*) FROM sky_pending_base_changed_pauses",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(pending_remaining, 0);
    }
}
