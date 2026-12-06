//! Host-level `observatory/` human-edit watcher, grace-period queue, and notification store (`4-Q97`).
//!
//! Uses a single shared background thread (`sky-human-edit-watcher`) per [`SkyApp`] — matching
//! [`super::head_watcher::HeadWatcherRuntime`] without spawning a thread per project.
//!
//! For each open project:
//! - Watches `<workspace_root>/observatory/` recursively (ignoring `.sky/`).
//! - Applies the provisional grace period from [`default_human_edits_config`] (30 s quiet or
//!   switching to another file) via an injected [`HumanEditClock`] so tests never sleep.
//! - Separates Ikore's own publications from local human edits via [`classify_local_revision`]
//!   against unbound publication receipts (`sky_publication_receipts`) and host note digests.
//! - Runs [`process_human_edit_with_store`] with the `(project_id, branch_ref, head_oid)`
//!   [`HumanEditStore`] and the production embedding provider, then persists the store to `V83`
//!   via [`SkyApp::save_project_human_edit_store`].
//! - Rebuilds the project's index isolating broken Stars as `quarantined` while keeping valid
//!   siblings searchable, and queues plain-English notifications per project.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ikore_sky::events::{SkyEventCause, SkyEventCauseKind};
use ikore_sky::git_branch::{
    GitRunner, hash_object_with_filters, read_current_branch_name, read_head_oid,
};
use ikore_sky::human_edits::{
    HumanEditDiagnosticSummary, HumanEditError, HumanEditErrorCode, HumanEditNotification,
    HumanEditOutcome, HumanEditStore, HumanEditsConfig, LocalRevisionClassification,
    build_human_edit_notification, classify_local_revision, default_human_edits_config,
    diagnose_constellation_human_edit, evaluate_grace_period, note_content_sha256,
    process_human_edit_with_store, sync_published_constellation_into_store,
};
use ikore_sky::index::{
    EmbeddingProvider, IndexError, IndexErrorCode, contains_git_conflict_markers, open_sky_index,
    pinned_embedding_model, prune_retired_generations, rebuild_index_isolating_invalid_stars,
};
use ikore_sky::observatory::StarId;
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::Connection;

use super::app::{SkyApp, existing_sky_app};
use super::git_state::load_unbound_publication_receipts;
use super::ollama::{OLLAMA_BASE_URL, OllamaEmbeddingProvider};

/// Maximum human-edit notifications retained in memory per project.
const HUMAN_EDIT_MAX_NOTICES_PER_PROJECT: usize = 64;
/// Fallback wakeup poll when no pending grace deadline is scheduled.
const HUMAN_EDIT_WATCHER_IDLE_POLL: Duration = Duration::from_secs(5);

/// Injected monotonic/wall clock in whole seconds used by the grace-period tracker (`4-Q97`).
pub trait HumanEditClock: Send + Sync {
    fn now_seconds(&self) -> u64;
}

/// Production wall clock backed by [`SystemTime`].
#[derive(Debug, Default)]
pub struct SystemHumanEditClock;

impl HumanEditClock for SystemHumanEditClock {
    fn now_seconds(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

/// Deterministic manual clock for grace-period tests without sleeps (`4-Q97`).
#[derive(Debug)]
pub struct ManualHumanEditClock {
    seconds: Mutex<u64>,
}

impl ManualHumanEditClock {
    pub fn new(initial_seconds: u64) -> Self {
        Self {
            seconds: Mutex::new(initial_seconds),
        }
    }

    pub fn advance(&self, delta_seconds: u64) -> u64 {
        let mut guard = self.seconds.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = guard.saturating_add(delta_seconds);
        *guard
    }

    pub fn set(&self, seconds: u64) {
        *self.seconds.lock().unwrap_or_else(PoisonError::into_inner) = seconds;
    }
}

impl HumanEditClock for ManualHumanEditClock {
    fn now_seconds(&self) -> u64 {
        *self.seconds.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Pure grace-period queue for one project's edited Constellations (`HE-R02`, `4-Q97`).
#[derive(Debug, Default, Clone)]
pub struct HumanEditGraceQueue {
    pending: HashMap<String, u64>,
    active_file: Option<String>,
}

impl HumanEditGraceQueue {
    /// Records a file edit at `now_seconds`, returning any previously active file flushed
    /// immediately because the user switched to a different file, plus any files whose quiet
    /// grace period has already elapsed.
    pub fn record_change(
        &mut self,
        constellation_path: String,
        now_seconds: u64,
        config: &HumanEditsConfig,
    ) -> Vec<String> {
        let mut ready = Vec::new();
        if let Some(prev) = self.active_file.as_ref()
            && prev != &constellation_path
            && let Some(&prev_time) = self.pending.get(prev)
            && evaluate_grace_period(prev_time, now_seconds, true, config).should_validate_now
        {
            let flushed = prev.clone();
            self.pending.remove(&flushed);
            ready.push(flushed);
        }
        self.pending.insert(constellation_path.clone(), now_seconds);
        self.active_file = Some(constellation_path);

        for due in self.poll_due(now_seconds, config) {
            if !ready.contains(&due) {
                ready.push(due);
            }
        }
        ready
    }

    /// Returns and removes all pending files whose quiet period has elapsed at `now_seconds`.
    pub fn poll_due(&mut self, now_seconds: u64, config: &HumanEditsConfig) -> Vec<String> {
        let mut due: Vec<String> = self
            .pending
            .iter()
            .filter(|&(_, &last_at)| {
                evaluate_grace_period(last_at, now_seconds, false, config).should_validate_now
            })
            .map(|(path, _)| path.clone())
            .collect();
        due.sort();
        for path in &due {
            self.pending.remove(path);
            if self.active_file.as_deref() == Some(path.as_str()) {
                self.active_file = None;
            }
        }
        due
    }

    /// Returns the earliest pending validation deadline in whole seconds, if any.
    pub fn next_deadline_seconds(&self, config: &HumanEditsConfig) -> Option<u64> {
        self.pending
            .values()
            .map(|&last_at| last_at.saturating_add(config.quiet_seconds))
            .min()
    }

    pub fn clear(&mut self) {
        self.pending.clear();
        self.active_file = None;
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

/// Structured human-edit notification queued per project for the UI (`4-Q96`, `4-Q97`, `4-Q99`, `4-Q100`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanEditNoticeItem {
    pub notice_id: u64,
    pub project_id: String,
    pub notification: HumanEditNotification,
    pub incident_revision_hash: String,
    pub primary_star_id: Option<StarId>,
    pub primary_error_code: Option<HumanEditErrorCode>,
    pub recorded_at_ms: u64,
}

/// Outcome of processing one observed local Constellation revision through the host pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostHumanEditProcessOutcome {
    pub classification: LocalRevisionClassification,
    pub branch_ref: String,
    pub head_oid: String,
    pub outcome: Option<HumanEditOutcome>,
    pub notice: Option<HumanEditNoticeItem>,
    pub note_error: Option<HumanEditError>,
}

struct WatchedProjectObservatory {
    token: u64,
    workspace_root: PathBuf,
    watched_observatory: bool,
    last_branch: String,
    last_oid: String,
    grace: HumanEditGraceQueue,
    last_seen_hashes: HashMap<String, String>,
    _watcher: Option<RecommendedWatcher>,
}

#[derive(Default)]
struct HumanEditWatcherState {
    next_token: u64,
    next_notice_id: u64,
    shutdown: bool,
    watchers: HashMap<String, WatchedProjectObservatory>,
    raw_changed_paths: HashMap<String, Vec<PathBuf>>,
    host_note_hashes: HashMap<(String, String), String>,
    notices: HashMap<String, Vec<HumanEditNoticeItem>>,
    first_incident_shown_projects: HashSet<String>,
}

/// Shared single-thread background runtime driving all active `observatory/` watchers (`4-Q97`).
pub(crate) struct HumanEditWatcherRuntime {
    state: Mutex<HumanEditWatcherState>,
    wakeup: Condvar,
    clock: Mutex<Arc<dyn HumanEditClock>>,
    config: HumanEditsConfig,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl HumanEditWatcherRuntime {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(HumanEditWatcherState::default()),
            wakeup: Condvar::new(),
            clock: Mutex::new(Arc::new(SystemHumanEditClock)),
            config: default_human_edits_config(),
            worker: Mutex::new(None),
        }
    }

    pub(crate) fn set_clock(&self, clock: Arc<dyn HumanEditClock>) {
        *self.clock.lock().unwrap_or_else(PoisonError::into_inner) = clock;
        self.wakeup.notify_all();
    }

    pub(crate) fn now_seconds(&self) -> u64 {
        let clock = Arc::clone(&self.clock.lock().unwrap_or_else(PoisonError::into_inner));
        clock.now_seconds()
    }

    pub(crate) fn shutdown(&self) {
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.shutdown = true;
            state.watchers.clear();
            state.raw_changed_paths.clear();
            self.wakeup.notify_all();
        }
        let handle = self
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    fn ensure_worker_started(self: &Arc<Self>, db_path: PathBuf) {
        let mut guard = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.is_some() {
            return;
        }
        let runtime = Arc::clone(self);
        let builder = thread::Builder::new().name("sky-human-edit-watcher".to_owned());
        match builder.spawn(move || runtime.run_loop(db_path)) {
            Ok(handle) => *guard = Some(handle),
            Err(error) => {
                eprintln!("Sky human-edit watcher thread failed to start: {error}");
            }
        }
    }

    fn run_loop(self: Arc<Self>, db_path: PathBuf) {
        loop {
            let ready_batch: Vec<(String, u64, PathBuf, Vec<String>)> = {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if state.shutdown {
                    return;
                }
                let now_s = self.now_seconds();
                let mut batch = self.collect_ready_locked(&mut state, now_s);
                if batch.is_empty() {
                    let wait_for = self
                        .next_wait_duration_locked(&state, now_s)
                        .unwrap_or(HUMAN_EDIT_WATCHER_IDLE_POLL);
                    let (mut guard, _) = self
                        .wakeup
                        .wait_timeout(state, wait_for)
                        .unwrap_or_else(PoisonError::into_inner);
                    if guard.shutdown {
                        return;
                    }
                    let woke_s = self.now_seconds();
                    batch = self.collect_ready_locked(&mut guard, woke_s);
                }
                batch
            };

            if ready_batch.is_empty() {
                continue;
            }
            let Some(app) = existing_sky_app(&db_path) else {
                continue;
            };
            for (project_id, token, workspace_root, constellations) in ready_batch {
                // Skip if watcher was replaced or stopped since collection.
                let still_current = self
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .watchers
                    .get(&project_id)
                    .is_some_and(|entry| entry.token == token);
                if !still_current {
                    continue;
                }
                if app.is_branch_switch_active(&project_id) {
                    // Defer validation until the branch switch finishes.
                    let now_s = self.now_seconds();
                    let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(entry) = state.watchers.get_mut(&project_id)
                        && entry.token == token
                    {
                        for path in constellations {
                            let _ = entry.grace.record_change(path, now_s, &self.config);
                        }
                    }
                    continue;
                }
                for rel in constellations {
                    if let Err(error) =
                        app.process_observed_human_edit(&project_id, &workspace_root, &rel)
                    {
                        eprintln!(
                            "Sky human-edit watcher could not process {rel} for project {project_id}: {}",
                            error.message
                        );
                    }
                }
            }
        }
    }

    fn collect_ready_locked(
        &self,
        state: &mut HumanEditWatcherState,
        now_seconds: u64,
    ) -> Vec<(String, u64, PathBuf, Vec<String>)> {
        let mut ready = Vec::new();
        let raw_events = std::mem::take(&mut state.raw_changed_paths);
        for (project_id, paths) in raw_events {
            if let Some(entry) = state.watchers.get_mut(&project_id) {
                let mut due_for_project = Vec::new();
                for path in paths {
                    if let Some(rel) = constellation_relative_from_abs(&entry.workspace_root, &path)
                    {
                        for flushed in entry.grace.record_change(rel, now_seconds, &self.config) {
                            if !due_for_project.contains(&flushed) {
                                due_for_project.push(flushed);
                            }
                        }
                    }
                }
                if !due_for_project.is_empty() {
                    ready.push((
                        project_id,
                        entry.token,
                        entry.workspace_root.clone(),
                        due_for_project,
                    ));
                }
            }
        }

        let project_ids: Vec<String> = state.watchers.keys().cloned().collect();
        for project_id in project_ids {
            if let Some(entry) = state.watchers.get_mut(&project_id) {
                let due = entry.grace.poll_due(now_seconds, &self.config);
                if !due.is_empty() {
                    if let Some((_, _, _, existing)) =
                        ready.iter_mut().find(|(id, _, _, _)| id == &project_id)
                    {
                        for path in due {
                            if !existing.contains(&path) {
                                existing.push(path);
                            }
                        }
                    } else {
                        ready.push((project_id, entry.token, entry.workspace_root.clone(), due));
                    }
                }
            }
        }

        ready
    }

    fn next_wait_duration_locked(
        &self,
        state: &HumanEditWatcherState,
        now_seconds: u64,
    ) -> Option<Duration> {
        let earliest = state
            .watchers
            .values()
            .filter_map(|entry| entry.grace.next_deadline_seconds(&self.config))
            .min()?;
        let remaining_secs = earliest.saturating_sub(now_seconds);
        Some(Duration::from_secs(remaining_secs.max(1)))
    }
}

/// Extracts the normalized Observatory-relative Markdown path (`billing/order.md`) if `path`
/// points to a Constellation note under `<workspace_root>/observatory/` and outside `.sky/`.
pub(crate) fn constellation_relative_from_abs(
    workspace_root: &Path,
    path: &Path,
) -> Option<String> {
    let obs = workspace_root.join("observatory");
    let rel_buf = match path.strip_prefix(&obs) {
        Ok(r) => r.to_path_buf(),
        Err(_) => {
            let canon_obs = fs::canonicalize(&obs).ok()?;
            let canon_path = fs::canonicalize(path).ok()?;
            canon_path.strip_prefix(&canon_obs).ok()?.to_path_buf()
        }
    };
    let normalized = rel_buf.to_string_lossy().replace('\\', "/");
    let trimmed = normalized.trim_start_matches("./");
    if trimmed.is_empty()
        || trimmed.starts_with(".sky/")
        || trimmed == ".sky"
        || trimmed.contains("/.sky/")
        || !trimmed.ends_with(".md")
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn current_checkout_identity(app: &SkyApp, workspace_root: &Path) -> (String, String, bool) {
    if workspace_root
        .ancestors()
        .any(|dir| dir.join(".git").exists())
        && let Ok(git) = app.shared_git_runner()
        && let Ok(probe) = git.run(workspace_root, &["rev-parse", "--git-dir"], None, true)
        && probe.success
    {
        let branch =
            read_current_branch_name(git, workspace_root).unwrap_or_else(|_| "HEAD".to_owned());
        let oid = read_head_oid(git, workspace_root).unwrap_or_else(|_| "-".to_owned());
        return (branch, oid, true);
    }
    ("HEAD".to_owned(), "unknown".to_owned(), false)
}

fn note_matches_unbound_receipt(
    db_path: &Path,
    project_id: &str,
    branch_ref: &str,
    head_oid: &str,
    workspace_root: &Path,
    constellation_rel: &str,
    disk_bytes: &[u8],
    git: Option<&dyn GitRunner>,
) -> bool {
    let Some(git) = git else {
        return false;
    };
    let Ok(db) = Connection::open(db_path) else {
        return false;
    };
    let Ok(receipts) = load_unbound_publication_receipts(&db, project_id, branch_ref) else {
        return false;
    };
    if receipts.is_empty() {
        return false;
    }
    let repo_rel = format!("observatory/{constellation_rel}");
    let Ok(current_blob) = hash_object_with_filters(git, workspace_root, &repo_rel, disk_bytes)
    else {
        return false;
    };
    receipts.iter().any(|receipt| {
        receipt.base_oid == head_oid
            && receipt.path_blobs.iter().any(|(path, blob)| {
                path == &repo_rel && blob.as_deref() == Some(current_blob.as_str())
            })
    })
}

fn spawn_observatory_watcher(
    runtime: Arc<HumanEditWatcherRuntime>,
    project_id: String,
    workspace_root: &Path,
) -> (Option<RecommendedWatcher>, bool) {
    let obs_dir = workspace_root.join("observatory");
    let (watch_target, mode, watching_obs) = if obs_dir.is_dir() {
        (obs_dir, RecursiveMode::Recursive, true)
    } else if workspace_root.is_dir() {
        (
            workspace_root.to_path_buf(),
            RecursiveMode::NonRecursive,
            false,
        )
    } else {
        return (None, false);
    };

    let cb_runtime = Arc::clone(&runtime);
    let cb_project = project_id;
    let watcher_res = notify::recommended_watcher(move |event: notify::Result<Event>| {
        let Ok(event) = event else {
            return;
        };
        if event.paths.is_empty() {
            return;
        }
        let mut state = cb_runtime
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.shutdown || !state.watchers.contains_key(&cb_project) {
            return;
        }
        let entry = state
            .raw_changed_paths
            .entry(cb_project.clone())
            .or_default();
        for path in event.paths {
            entry.push(path);
        }
        cb_runtime.wakeup.notify_all();
    });

    let Ok(mut watcher) = watcher_res else {
        return (None, false);
    };
    if watcher.watch(&watch_target, mode).is_err() {
        return (None, false);
    }
    (Some(watcher), watching_obs)
}

/// Fallback no-op embedding provider used only when the Ollama provider cannot be constructed
/// (degrades gracefully per `SS-R13` without failing human edit processing).
struct UnavailableHumanEditEmbedder;

impl EmbeddingProvider for UnavailableHumanEditEmbedder {
    fn embed_batch(
        &mut self,
        _inputs: &[String],
        _keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError> {
        Err(IndexError {
            code: IndexErrorCode::EmbeddingsUnavailable,
            message: "Embedding provider is unavailable.".to_owned(),
        })
    }

    fn check_model_digest(&mut self) -> Result<String, IndexError> {
        Err(IndexError {
            code: IndexErrorCode::EmbeddingsUnavailable,
            message: "Embedding provider is unavailable.".to_owned(),
        })
    }
}

fn production_human_edit_embedder() -> Box<dyn EmbeddingProvider + Send> {
    match OllamaEmbeddingProvider::new(OLLAMA_BASE_URL, pinned_embedding_model().tag) {
        Ok(provider) => Box::new(provider),
        Err(_) => Box::new(UnavailableHumanEditEmbedder),
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_error_code_str(code: &str) -> Option<HumanEditErrorCode> {
    HumanEditErrorCode::ALL
        .iter()
        .copied()
        .find(|variant| variant.as_str() == code)
}

impl SkyApp {
    /// Overrides the clock used by the human-edit watcher's grace period (used by tests with
    /// [`ManualHumanEditClock`] so no test ever sleeps, `4-Q97`).
    pub fn set_human_edit_clock(&self, clock: Arc<dyn HumanEditClock>) {
        self.human_edit_watcher_runtime().set_clock(clock);
    }

    /// Starts (or replaces on reopen) the live `observatory/` human-edit watcher for `project_id` (`4-Q97`).
    pub fn start_human_edit_watcher(&self, project_id: &str, workspace_root: &Path) -> bool {
        if !workspace_root.is_dir() {
            self.stop_human_edit_watcher(project_id);
            return false;
        }
        let (last_branch, last_oid, _) = current_checkout_identity(self, workspace_root);
        let runtime = Arc::clone(self.human_edit_watcher_runtime());
        let (watcher, watched_observatory) =
            spawn_observatory_watcher(Arc::clone(&runtime), project_id.to_owned(), workspace_root);
        {
            let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.next_token = state.next_token.saturating_add(1);
            let token = state.next_token;
            state.watchers.insert(
                project_id.to_owned(),
                WatchedProjectObservatory {
                    token,
                    workspace_root: workspace_root.to_path_buf(),
                    watched_observatory,
                    last_branch,
                    last_oid,
                    grace: HumanEditGraceQueue::default(),
                    last_seen_hashes: HashMap::new(),
                    _watcher: watcher,
                },
            );
            state.raw_changed_paths.remove(project_id);
            runtime.wakeup.notify_all();
        }
        runtime.ensure_worker_started(self.db_path().to_path_buf());
        true
    }

    /// Stops and removes the `observatory/` human-edit watcher for `project_id` (`4-Q97`).
    pub fn stop_human_edit_watcher(&self, project_id: &str) -> bool {
        let runtime = self.human_edit_watcher_runtime();
        let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
        let removed = state.watchers.remove(project_id).is_some();
        state.raw_changed_paths.remove(project_id);
        runtime.wakeup.notify_all();
        removed
    }

    /// Returns `true` when `project_id` has an active `observatory/` human-edit watcher (`4-Q97`).
    pub fn is_human_edit_watcher_active(&self, project_id: &str) -> bool {
        self.human_edit_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .watchers
            .contains_key(project_id)
    }

    /// Records the SHA-256 digest of a Constellation note just written by Ikore itself so the
    /// watcher classifies it as [`LocalRevisionClassification::HostPublicationEcho`] (`4-Q97`).
    pub fn record_host_note_hash(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_rel: &str,
    ) {
        let norm = constellation_rel
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches("observatory/")
            .to_owned();
        let disk = workspace_root.join("observatory").join(&norm);
        if let Ok(bytes) = fs::read(&disk) {
            let hash = note_content_sha256(&bytes);
            let runtime = self.human_edit_watcher_runtime();
            let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
            state
                .host_note_hashes
                .insert((project_id.to_owned(), norm.clone()), hash.clone());
            if let Some(entry) = state.watchers.get_mut(project_id) {
                entry.last_seen_hashes.insert(norm, hash);
            }
        }
    }

    /// Updates the watched `(branch_ref, head_oid)` baseline and clears stale grace timers when
    /// the checkout moves to another branch or HEAD (`4-Q97`).
    pub(crate) fn update_human_edit_watcher_head(
        &self,
        project_id: &str,
        workspace_root: &Path,
        branch_ref: &str,
        head_oid: &str,
    ) {
        let runtime = self.human_edit_watcher_runtime();
        let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = state.watchers.get_mut(project_id) {
            entry.last_branch = branch_ref.to_owned();
            entry.last_oid = head_oid.to_owned();
            entry.grace.clear();
            entry.last_seen_hashes.clear();
            // Upgrade watcher if `observatory/` was created after the project first opened.
            if !entry.watched_observatory && workspace_root.join("observatory").is_dir() {
                let (watcher, watched_obs) = spawn_observatory_watcher(
                    Arc::clone(runtime),
                    project_id.to_owned(),
                    workspace_root,
                );
                entry._watcher = watcher;
                entry.watched_observatory = watched_obs;
            }
        }
        state.raw_changed_paths.remove(project_id);
        runtime.wakeup.notify_all();
    }

    /// Feeds a locally saved Constellation file (e.g. from Ikore's native editor or a test) into
    /// the project's grace queue using the injected [`HumanEditClock`], returning any files whose
    /// grace period became immediately ready (`4-Q97`).
    pub fn record_observatory_file_change(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_rel: &str,
    ) -> Vec<String> {
        let norm = constellation_rel
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches("observatory/")
            .to_owned();
        let runtime = self.human_edit_watcher_runtime();
        let now_s = runtime.now_seconds();
        let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = state
            .watchers
            .entry(project_id.to_owned())
            .or_insert_with(|| {
                let (branch, oid, _) = current_checkout_identity(self, workspace_root);
                WatchedProjectObservatory {
                    token: 0,
                    workspace_root: workspace_root.to_path_buf(),
                    watched_observatory: false,
                    last_branch: branch,
                    last_oid: oid,
                    grace: HumanEditGraceQueue::default(),
                    last_seen_hashes: HashMap::new(),
                    _watcher: None,
                }
            });
        let ready = entry.grace.record_change(norm, now_s, &runtime.config);
        runtime.wakeup.notify_all();
        ready
    }

    /// Synchronously flushes any due human edits for `project_id` using the injected clock and
    /// `embedder` (used by deterministic tests with [`ManualHumanEditClock`] and zero sleeps, `4-Q97`).
    pub fn flush_due_human_edits_with_embedder(
        &self,
        project_id: &str,
        workspace_root: &Path,
        embedder: &mut dyn EmbeddingProvider,
    ) -> Result<Vec<HostHumanEditProcessOutcome>, HumanEditError> {
        let runtime = self.human_edit_watcher_runtime();
        let now_s = runtime.now_seconds();
        let due = {
            let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
            state
                .watchers
                .get_mut(project_id)
                .map(|entry| entry.grace.poll_due(now_s, &runtime.config))
                .unwrap_or_default()
        };
        let mut outcomes = Vec::with_capacity(due.len());
        for rel in due {
            outcomes.push(self.process_observed_human_edit_with_embedder(
                project_id,
                workspace_root,
                &rel,
                embedder,
            )?);
        }
        Ok(outcomes)
    }

    /// Returns queued human-edit notifications for `project_id` (`4-Q97`, `4-Q99`).
    pub fn human_edit_notices(&self, project_id: &str) -> Vec<HumanEditNoticeItem> {
        self.human_edit_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .notices
            .get(project_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Removes one human-edit notification by `notice_id` for `project_id`.
    pub fn dismiss_human_edit_notice(&self, project_id: &str, notice_id: u64) -> bool {
        let mut state = self
            .human_edit_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(list) = state.notices.get_mut(project_id) else {
            return false;
        };
        let before = list.len();
        list.retain(|item| item.notice_id != notice_id);
        list.len() < before
    }

    /// Processes an observed Constellation change with the production embedding provider (`4-Q97`).
    pub fn process_observed_human_edit(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_rel: &str,
    ) -> Result<HostHumanEditProcessOutcome, HumanEditError> {
        let mut embedder = production_human_edit_embedder();
        self.process_observed_human_edit_with_embedder(
            project_id,
            workspace_root,
            constellation_rel,
            embedder.as_mut(),
        )
    }

    /// Processes an observed Constellation change through `classify_local_revision` ->
    /// `process_human_edit_with_store` -> `save_project_human_edit_store` -> index rebuild ->
    /// per-project notification queue (`4-Q97`, `4-Q22`).
    pub fn process_observed_human_edit_with_embedder(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_rel: &str,
        embedder: &mut dyn EmbeddingProvider,
    ) -> Result<HostHumanEditProcessOutcome, HumanEditError> {
        let norm_rel = constellation_rel
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches("observatory/")
            .to_owned();
        let disk_path = workspace_root.join("observatory").join(&norm_rel);
        let Ok(disk_bytes) = fs::read(&disk_path) else {
            let (branch_ref, head_oid, _) = current_checkout_identity(self, workspace_root);
            return Ok(HostHumanEditProcessOutcome {
                classification: LocalRevisionClassification::DuplicateHashIgnored,
                branch_ref,
                head_oid,
                outcome: None,
                notice: None,
                note_error: None,
            });
        };
        let current_hash = note_content_sha256(&disk_bytes);
        let has_conflict_markers = std::str::from_utf8(&disk_bytes)
            .map(contains_git_conflict_markers)
            .unwrap_or(false);

        let (branch_ref, head_oid, is_git) = current_checkout_identity(self, workspace_root);
        let (same_head, already_seen_hash, matches_host_digest) = {
            let state = self
                .human_edit_watcher_runtime()
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let same_head = state
                .watchers
                .get(project_id)
                .is_none_or(|entry| entry.last_branch == branch_ref && entry.last_oid == head_oid);
            let already_seen = state
                .watchers
                .get(project_id)
                .and_then(|entry| entry.last_seen_hashes.get(&norm_rel))
                .is_some_and(|seen| seen == &current_hash);
            let matches_host = state
                .host_note_hashes
                .get(&(project_id.to_owned(), norm_rel.clone()))
                .is_some_and(|recorded| recorded == &current_hash);
            (same_head, already_seen, matches_host)
        };

        let git_runner: Option<&dyn GitRunner> = if is_git {
            self.shared_git_runner().ok().map(|g| g as &dyn GitRunner)
        } else {
            None
        };
        let matches_receipt = matches_host_digest
            || note_matches_unbound_receipt(
                self.db_path(),
                project_id,
                &branch_ref,
                &head_oid,
                workspace_root,
                &norm_rel,
                &disk_bytes,
                git_runner,
            );

        let classification = classify_local_revision(
            same_head,
            matches_receipt,
            already_seen_hash,
            has_conflict_markers,
        );

        match classification {
            LocalRevisionClassification::HostPublicationEcho => {
                // Record seen hash and seed valid Star snapshots in HumanEditStore without changing
                // `author: agent` or emitting any notification.
                let mut store =
                    self.load_or_cached_human_edit_store(project_id, &branch_ref, &head_oid);
                if sync_published_constellation_into_store(
                    &mut store,
                    project_id,
                    workspace_root,
                    &norm_rel,
                )
                .is_ok()
                {
                    let _ = self.save_project_human_edit_store(
                        project_id,
                        &branch_ref,
                        &head_oid,
                        store,
                    );
                }
                self.record_seen_hash(project_id, &norm_rel, current_hash);
                return Ok(HostHumanEditProcessOutcome {
                    classification,
                    branch_ref,
                    head_oid,
                    outcome: None,
                    notice: None,
                    note_error: None,
                });
            }
            LocalRevisionClassification::DuplicateHashIgnored
            | LocalRevisionClassification::GitHeadChangeOrConflict => {
                return Ok(HostHumanEditProcessOutcome {
                    classification,
                    branch_ref,
                    head_oid,
                    outcome: None,
                    notice: None,
                    note_error: None,
                });
            }
            LocalRevisionClassification::HumanLocalEdit => {}
        }

        let mut store = self.load_or_cached_human_edit_store(project_id, &branch_ref, &head_oid);
        let config = default_human_edits_config();

        let process_result = process_human_edit_with_store(
            &mut store,
            project_id,
            workspace_root,
            &norm_rel,
            &config,
            embedder,
        );

        // 4-Q97 (4g obligation): always persist the HumanEditStore to V83 after processing.
        let _ =
            self.save_project_human_edit_store(project_id, &branch_ref, &head_oid, store.clone());

        // Refresh post-processing disk hash (auto-revert rewrites the note on disk).
        let post_hash = fs::read(&disk_path)
            .map(|bytes| note_content_sha256(&bytes))
            .unwrap_or(current_hash);
        self.record_seen_hash(project_id, &norm_rel, post_hash.clone());

        // Rebuild index isolating any quarantined Stars while keeping valid siblings searchable.
        self.rebuild_index_after_human_edit(
            project_id,
            workspace_root,
            &branch_ref,
            &head_oid,
            &norm_rel,
        );

        match process_result {
            Ok(outcome) => {
                let notice = if let Some(red_banner) = outcome.notification.clone() {
                    let primary_star = red_banner.affected_stars.first().cloned();
                    Some(self.push_human_edit_notice(
                        project_id,
                        red_banner,
                        post_hash,
                        primary_star,
                        None,
                    ))
                } else if !outcome.quarantined_stars.is_empty() {
                    let diag = diagnose_constellation_human_edit(
                        &store,
                        project_id,
                        workspace_root,
                        &norm_rel,
                    )
                    .ok();
                    Some(self.enqueue_failure_notification(
                        project_id,
                        &norm_rel,
                        &outcome.quarantined_stars,
                        diag.as_ref(),
                        None,
                        &post_hash,
                    ))
                } else {
                    self.clear_non_persistent_notices_for_constellation(project_id, &norm_rel);
                    None
                };
                Ok(HostHumanEditProcessOutcome {
                    classification,
                    branch_ref,
                    head_oid,
                    outcome: Some(outcome),
                    notice,
                    note_error: None,
                })
            }
            Err(error) => {
                let diag = diagnose_constellation_human_edit(
                    &store,
                    project_id,
                    workspace_root,
                    &norm_rel,
                )
                .ok();
                let notice = self.enqueue_failure_notification(
                    project_id,
                    &norm_rel,
                    &[],
                    diag.as_ref(),
                    Some(error.code),
                    &post_hash,
                );
                Ok(HostHumanEditProcessOutcome {
                    classification,
                    branch_ref,
                    head_oid,
                    outcome: None,
                    notice: Some(notice),
                    note_error: Some(error),
                })
            }
        }
    }

    pub(crate) fn load_or_cached_human_edit_store(
        &self,
        project_id: &str,
        branch_ref: &str,
        head_oid: &str,
    ) -> HumanEditStore {
        let key = (
            project_id.to_owned(),
            branch_ref.to_owned(),
            head_oid.to_owned(),
        );
        if let Some(cached) = self.human_edits_map().get(&key).cloned() {
            return cached;
        }
        self.load_project_human_edit_store(project_id, branch_ref, head_oid)
            .unwrap_or_else(|_| HumanEditStore::new())
    }

    fn record_seen_hash(&self, project_id: &str, constellation_rel: &str, hash: String) {
        let mut state = self
            .human_edit_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = state.watchers.get_mut(project_id) {
            entry
                .last_seen_hashes
                .insert(constellation_rel.to_owned(), hash);
        }
    }

    fn enqueue_failure_notification(
        &self,
        project_id: &str,
        constellation_rel: &str,
        quarantined_stars: &[StarId],
        diag: Option<&HumanEditDiagnosticSummary>,
        fallback_error: Option<HumanEditErrorCode>,
        fallback_hash: &str,
    ) -> HumanEditNoticeItem {
        let affected: Vec<StarId> = if !quarantined_stars.is_empty() {
            quarantined_stars.to_vec()
        } else if let Some(diag) = diag {
            diag.affected_stars.clone()
        } else {
            Vec::new()
        };

        let mut error_code_strings: Vec<String> =
            diag.map(|d| d.error_codes.clone()).unwrap_or_default();
        if let Some(code) = fallback_error {
            let s = code.as_str().to_owned();
            if !error_code_strings.contains(&s) {
                error_code_strings.push(s);
            }
        }
        let code_refs: Vec<&str> = error_code_strings.iter().map(String::as_str).collect();

        let first_incident = {
            let mut state = self
                .human_edit_watcher_runtime()
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state
                .first_incident_shown_projects
                .insert(project_id.to_owned())
        };

        let mut notif = build_human_edit_notification(
            constellation_rel,
            &affected,
            &code_refs,
            first_incident,
            false,
        );
        if let Some(diag) = diag {
            notif.editor_error_lines = diag.editor_error_lines.clone();
        }
        if notif.editor_error_lines.is_empty() {
            notif.editor_error_lines.push(1);
        }

        let primary_star_id = diag
            .and_then(|d| d.star_diagnostics.first().map(|s| s.star_id.clone()))
            .or_else(|| affected.first().cloned());
        let primary_error_code = diag
            .and_then(|d| d.star_diagnostics.first().map(|s| s.primary_error_code))
            .or(fallback_error)
            .or_else(|| {
                error_code_strings
                    .first()
                    .and_then(|c| parse_error_code_str(c))
            });
        let revision_hash = diag
            .map(|d| d.note_sha256.clone())
            .unwrap_or_else(|| fallback_hash.to_owned());

        self.push_human_edit_notice(
            project_id,
            notif,
            revision_hash,
            primary_star_id,
            primary_error_code,
        )
    }

    fn push_human_edit_notice(
        &self,
        project_id: &str,
        notification: HumanEditNotification,
        incident_revision_hash: String,
        primary_star_id: Option<StarId>,
        primary_error_code: Option<HumanEditErrorCode>,
    ) -> HumanEditNoticeItem {
        let mut state = self
            .human_edit_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.next_notice_id = state.next_notice_id.saturating_add(1);
        let item = HumanEditNoticeItem {
            notice_id: state.next_notice_id,
            project_id: project_id.to_owned(),
            notification,
            incident_revision_hash,
            primary_star_id,
            primary_error_code,
            recorded_at_ms: now_unix_ms(),
        };
        let queue = state.notices.entry(project_id.to_owned()).or_default();
        // Replace an earlier non-persistent notice for the exact same Constellation so one
        // Constellation always surfaces a single up-to-date notification (`4-Q96`).
        if !item.notification.persistent_red_banner {
            queue.retain(|existing| {
                existing.notification.persistent_red_banner
                    || existing.notification.constellation_path
                        != item.notification.constellation_path
            });
        }
        queue.push(item.clone());
        if queue.len() > HUMAN_EDIT_MAX_NOTICES_PER_PROJECT {
            let excess = queue.len() - HUMAN_EDIT_MAX_NOTICES_PER_PROJECT;
            queue.drain(..excess);
        }
        item
    }

    fn clear_non_persistent_notices_for_constellation(
        &self,
        project_id: &str,
        constellation_rel: &str,
    ) {
        let mut state = self
            .human_edit_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(queue) = state.notices.get_mut(project_id) {
            queue.retain(|item| {
                item.notification.persistent_red_banner
                    || item.notification.constellation_path != constellation_rel
            });
        }
    }

    pub(crate) fn rebuild_index_after_human_edit(
        &self,
        project_id: &str,
        workspace_root: &Path,
        branch_ref: &str,
        head_oid: &str,
        constellation_rel: &str,
    ) {
        let Ok(mut handle) = open_sky_index(self.index_dir(), project_id) else {
            return;
        };
        let cause = SkyEventCause {
            kind: SkyEventCauseKind::HumanEdit,
            paths: vec![format!("observatory/{constellation_rel}")],
        };
        let Ok(outcome) = rebuild_index_isolating_invalid_stars(
            &mut handle,
            workspace_root,
            branch_ref,
            head_oid,
            &cause,
            &[],
            &HashMap::new(),
            &[],
        ) else {
            return;
        };
        let _ = self.emit_generation_events(&handle, &outcome.generation);
        self.writer().flush();
        let pinned = self.transport().pinned_generations(project_id);
        let _ = prune_retired_generations(&mut handle, &outcome.generation.branch_ref, 2, &pinned);
        let _ = self.attach_synced_generation(
            project_id,
            workspace_root.to_path_buf(),
            handle,
            &outcome.generation,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use ikore_sky::coordinates::StarState;
    use ikore_sky::git_branch::{GitRunner, read_current_branch_name, read_head_oid};
    use ikore_sky::human_edits::{HumanEditActionButton, LocalRevisionClassification};
    use ikore_sky::index::{
        EmbeddingProvider, IndexError, open_sky_index, read_star_state_in_branch,
    };
    use ikore_sky::observatory::{
        ConstellationId, JournalReviewAction, StarAuthor, StarId, StarMetadataRecord,
        compute_star_base, parse_star_metadata_file, render_star_metadata_file,
        resolve_blocked_recovery_journal,
    };

    use super::{HumanEditGraceQueue, ManualHumanEditClock};
    use crate::persistence_service::{CreateProjectRequest, PersistenceService};
    use crate::sky_host::app::SkyApp;
    use crate::sky_host::git_runner::CoreGitRunner;

    struct FakeEmbedder {
        calls: usize,
    }

    impl EmbeddingProvider for FakeEmbedder {
        fn embed_batch(
            &mut self,
            inputs: &[String],
            _keep_alive: &str,
        ) -> Result<Vec<Vec<f32>>, IndexError> {
            self.calls += 1;
            Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
        }

        fn check_model_digest(&mut self) -> Result<String, IndexError> {
            Ok("test-digest".to_owned())
        }
    }

    const CON_ID: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0D";
    const STAR_A: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0E";
    const STAR_B: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0F";

    fn run_git(git: &CoreGitRunner, root: &Path, args: &[&str]) {
        let out = git.run(root, args, None, true).expect("git exec");
        assert!(
            out.success,
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn seed_git_observatory_project(
        git: &CoreGitRunner,
        root: &Path,
        service: &PersistenceService,
    ) -> (String, String, String) {
        run_git(git, root, &["init", "-b", "main"]);
        run_git(git, root, &["config", "user.name", "Test User"]);
        run_git(git, root, &["config", "user.email", "test@example.com"]);

        let obs = root.join("observatory");
        fs::create_dir_all(obs.join("billing")).unwrap();
        fs::create_dir_all(obs.join(".sky/stars")).unwrap();
        fs::write(obs.join("sky.toml"), b"format_version = 1\n").unwrap();

        let callout_a = format!(
            "> [!star] {STAR_A} · decision\n> Billing stores monetary amounts as integer minor units."
        );
        let callout_b = format!(
            "> [!star] {STAR_B} · decision\n> Shipping surcharges are calculated after discounts."
        );
        let note = format!(
            "---\ntype: decision\nid: {CON_ID}\ntitle: Billing decisions\n---\n## Context\n\nBilling rules.\n\n## Decision\n\n{callout_a}\n\n{callout_b}\n\n## Consequences\n\nConsistent totals.\n"
        );
        fs::write(obs.join("billing/decisions.md"), &note).unwrap();

        let con_id = ConstellationId(CON_ID.to_owned());
        for (star, callout) in [(STAR_A, &callout_a), (STAR_B, &callout_b)] {
            let star_id = StarId(star.to_owned());
            let base = compute_star_base(callout, &con_id, "Decision");
            let meta = render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: star_id.clone(),
                constellation_id: con_id.clone(),
                base,
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_01".to_owned()),
                last_pulse: Some("pulse_01".to_owned()),
            });
            fs::write(obs.join(format!(".sky/stars/{star}.md")), meta).unwrap();
        }

        run_git(git, root, &["add", "."]);
        run_git(git, root, &["commit", "-m", "initial observatory"]);

        let project_id = service
            .create_project(CreateProjectRequest {
                workspace_path: root.to_string_lossy().into_owned(),
                name: Some("Sky HE Test".to_owned()),
            })
            .unwrap()
            .project
            .id;

        let branch = read_current_branch_name(git, root).unwrap();
        let head = read_head_oid(git, root).unwrap();
        (project_id, branch, head)
    }

    #[test]
    fn valid_human_edit_becomes_author_human_and_saves_store_to_v83() {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, branch, head) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        let note_path = workspace.path().join("observatory/billing/decisions.md");
        let updated = fs::read_to_string(&note_path).unwrap().replace(
            "Billing stores monetary amounts as integer minor units.",
            "Billing stores all monetary totals as integer minor units.",
        );
        fs::write(&note_path, updated).unwrap();

        let mut embedder = FakeEmbedder { calls: 0 };
        let res = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();

        assert_eq!(
            res.classification,
            LocalRevisionClassification::HumanLocalEdit
        );
        assert!(res.notice.is_none());
        let outcome = res.outcome.expect("human edit outcome");
        assert!(outcome.accepted_stars.contains(&StarId(STAR_A.to_owned())));
        assert!(outcome.quarantined_stars.is_empty());

        // Metadata file on disk must now have `author: human`.
        let meta_raw = fs::read_to_string(
            workspace
                .path()
                .join(format!("observatory/.sky/stars/{STAR_A}.md")),
        )
        .unwrap();
        let parsed = parse_star_metadata_file(&StarId(STAR_A.to_owned()), &meta_raw).unwrap();
        match parsed {
            StarMetadataRecord::Live {
                author, last_pulse, ..
            } => {
                assert_eq!(author, StarAuthor::Human);
                assert_eq!(last_pulse, None);
            }
            other => panic!("expected live metadata record, got {other:?}"),
        }

        // Store must be persisted in V83 (`sky_human_edit_state`).
        app.human_edits_map().clear();
        let reloaded = app
            .load_project_human_edit_store(&project_id, &branch, &head)
            .unwrap();
        assert!(
            reloaded
                .last_valid_star(
                    &project_id,
                    "billing/decisions.md",
                    &StarId(STAR_A.to_owned())
                )
                .is_some(),
            "HumanEditStore must persist to V83 after processing"
        );
    }

    #[test]
    fn invalid_human_edit_quarantines_only_broken_star_and_queues_plain_english_notification() {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, branch, _head) =
            seed_git_observatory_project(&git, workspace.path(), &service);
        let mut embedder = FakeEmbedder { calls: 0 };

        // First observe the valid published baseline so store has last valid snapshots.
        app.record_host_note_hash(&project_id, workspace.path(), "billing/decisions.md");
        let seed_res = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert_eq!(
            seed_res.classification,
            LocalRevisionClassification::HostPublicationEcho
        );

        // Break ONLY STAR_B (missing terminal punctuation), leaving STAR_A valid.
        let note_path = workspace.path().join("observatory/billing/decisions.md");
        let valid_note = fs::read_to_string(&note_path).unwrap();
        let broken_first = valid_note.replace(
            "Shipping surcharges are calculated after discounts.",
            "Shipping surcharges without terminal punctuation",
        );
        fs::write(&note_path, &broken_first).unwrap();

        let first = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert_eq!(
            first.classification,
            LocalRevisionClassification::HumanLocalEdit
        );
        let outcome = first.outcome.expect("outcome");
        assert_eq!(outcome.quarantined_stars, vec![StarId(STAR_B.to_owned())]);
        assert_eq!(
            outcome.searchable_sibling_stars,
            vec![StarId(STAR_A.to_owned())]
        );

        // Verify index isolated ONLY STAR_B as quarantined while STAR_A stays verified.
        let handle = open_sky_index(app.index_dir(), &project_id).unwrap();
        assert_eq!(
            read_star_state_in_branch(&handle, &branch, &StarId(STAR_B.to_owned())).unwrap(),
            Some(StarState::Quarantined)
        );
        assert_eq!(
            read_star_state_in_branch(&handle, &branch, &StarId(STAR_A.to_owned())).unwrap(),
            Some(StarState::Verified)
        );

        // First incident queues notification with orientation card and three action buttons.
        let notices = app.human_edit_notices(&project_id);
        assert_eq!(notices.len(), 1);
        let notif = &notices[0].notification;
        assert!(notif.include_first_time_orientation_card);
        assert!(!notif.persistent_red_banner);
        assert!(!notif.plain_english_summary.contains("invalid_star_text"));
        assert!(!notif.editor_error_lines.is_empty());
        assert_eq!(
            notif.actions,
            vec![
                HumanEditActionButton::OpenFile,
                HumanEditActionButton::FixWithCompanion,
                HumanEditActionButton::Revert,
            ]
        );

        // Second distinct invalid revision on STAR_B auto-reverts with persistent red banner.
        let broken_second = valid_note.replace(
            "Shipping surcharges are calculated after discounts.",
            "Another unfinished shipping surcharge note",
        );
        fs::write(&note_path, &broken_second).unwrap();
        let second = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        let red = second.notice.expect("persistent red banner notice");
        assert!(red.notification.persistent_red_banner);
        assert!(!red.notification.auto_opened_file);
        assert_eq!(red.notification.actions, vec![HumanEditActionButton::Open]);
        assert!(
            fs::read_to_string(&note_path)
                .unwrap()
                .contains("## Human notes")
        );
    }

    #[test]
    fn app_authored_publication_with_receipt_does_not_become_human_edit() {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, _branch, _head) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        // Simulate an app publication updating STAR_A and recording a publication receipt.
        let note_path = workspace.path().join("observatory/billing/decisions.md");
        let new_callout = format!(
            "> [!star] {STAR_A} · decision\n> Billing stores currency amounts in integer cents."
        );
        let updated_note = fs::read_to_string(&note_path).unwrap().replace(
            &format!(
                "> [!star] {STAR_A} · decision\n> Billing stores monetary amounts as integer minor units."
            ),
            &new_callout,
        );
        fs::write(&note_path, &updated_note).unwrap();
        let con_id = ConstellationId(CON_ID.to_owned());
        let new_base = compute_star_base(&new_callout, &con_id, "Decision");
        let meta_path = workspace
            .path()
            .join(format!("observatory/.sky/stars/{STAR_A}.md"));
        fs::write(
            &meta_path,
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: StarId(STAR_A.to_owned()),
                constellation_id: con_id,
                base: new_base,
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_01".to_owned()),
                last_pulse: Some("pulse_02".to_owned()),
            }),
        )
        .unwrap();

        app.record_publication_receipt_for_paths_with_runner(
            &project_id,
            workspace.path(),
            &["observatory/billing/decisions.md".to_owned()],
            &git,
        )
        .unwrap();

        let mut embedder = FakeEmbedder { calls: 0 };
        let res = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert_eq!(
            res.classification,
            LocalRevisionClassification::HostPublicationEcho
        );
        assert!(res.notice.is_none());
        assert_eq!(embedder.calls, 0);

        let parsed = parse_star_metadata_file(
            &StarId(STAR_A.to_owned()),
            &fs::read_to_string(&meta_path).unwrap(),
        )
        .unwrap();
        match parsed {
            StarMetadataRecord::Live {
                author, last_pulse, ..
            } => {
                assert_eq!(author, StarAuthor::Agent);
                assert_eq!(last_pulse.as_deref(), Some("pulse_02"));
            }
            other => panic!("expected live agent metadata, got {other:?}"),
        }
    }

    #[test]
    fn human_edit_store_saved_on_branch_a_does_not_appear_on_branch_b() {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, branch_a, head_a) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        // Create branch B with its own commit so (branch, head) differs from branch A.
        run_git(&git, workspace.path(), &["checkout", "-b", "feat/other"]);
        fs::write(workspace.path().join("README.md"), "branch b\n").unwrap();
        run_git(&git, workspace.path(), &["add", "README.md"]);
        run_git(&git, workspace.path(), &["commit", "-m", "branch b commit"]);
        let branch_b = read_current_branch_name(&git, workspace.path()).unwrap();
        let head_b = read_head_oid(&git, workspace.path()).unwrap();

        // Switch back to branch A and process a human edit so store saves for (project, branch_a, head_a).
        run_git(&git, workspace.path(), &["checkout", &branch_a]);
        let note_path = workspace.path().join("observatory/billing/decisions.md");
        fs::write(
            &note_path,
            fs::read_to_string(&note_path).unwrap().replace(
                "Billing stores monetary amounts as integer minor units.",
                "Billing stores all totals in minor currency units.",
            ),
        )
        .unwrap();
        let mut embedder = FakeEmbedder { calls: 0 };
        app.process_observed_human_edit_with_embedder(
            &project_id,
            workspace.path(),
            "billing/decisions.md",
            &mut embedder,
        )
        .unwrap();

        // Verify branch A has the persisted store, while branch B starts completely isolated.
        app.human_edits_map().clear();
        let store_a = app
            .load_project_human_edit_store(&project_id, &branch_a, &head_a)
            .unwrap();
        assert!(
            store_a
                .last_valid_star(
                    &project_id,
                    "billing/decisions.md",
                    &StarId(STAR_A.to_owned())
                )
                .is_some()
        );
        let store_b = app
            .load_project_human_edit_store(&project_id, &branch_b, &head_b)
            .unwrap();
        assert!(
            store_b
                .last_valid_star(
                    &project_id,
                    "billing/decisions.md",
                    &StarId(STAR_A.to_owned())
                )
                .is_none(),
            "HumanEditStore saved on branch A must never leak into branch B"
        );
    }

    #[test]
    fn grace_period_uses_manual_clock_without_sleeps_and_flushes_on_file_switch() {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, _branch, _head) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        let clock = Arc::new(ManualHumanEditClock::new(100));
        app.set_human_edit_clock(clock.clone());

        let note_path = workspace.path().join("observatory/billing/decisions.md");
        fs::write(
            &note_path,
            fs::read_to_string(&note_path).unwrap().replace(
                "Billing stores monetary amounts as integer minor units.",
                "Billing stores totals as minor integer units.",
            ),
        )
        .unwrap();

        let immediate = app.record_observatory_file_change(
            &project_id,
            workspace.path(),
            "billing/decisions.md",
        );
        assert!(immediate.is_empty(), "edit inside grace period must wait");

        // Advance 29s: still inside 30s grace window.
        clock.advance(29);
        let mut embedder = FakeEmbedder { calls: 0 };
        let still_waiting = app
            .flush_due_human_edits_with_embedder(&project_id, workspace.path(), &mut embedder)
            .unwrap();
        assert!(still_waiting.is_empty());

        // Advance 1s more (total 30s): flushes and validates without any sleep.
        clock.advance(1);
        let flushed = app
            .flush_due_human_edits_with_embedder(&project_id, workspace.path(), &mut embedder)
            .unwrap();
        assert_eq!(flushed.len(), 1);
        assert_eq!(
            flushed[0].classification,
            LocalRevisionClassification::HumanLocalEdit
        );

        // Switching to a second file flushes the first file immediately without waiting 30s.
        let mut queue = HumanEditGraceQueue::default();
        let cfg = ikore_sky::human_edits::default_human_edits_config();
        assert!(
            queue
                .record_change("billing/decisions.md".to_owned(), 200, &cfg)
                .is_empty()
        );
        let switched = queue.record_change("billing/order.md".to_owned(), 202, &cfg);
        assert_eq!(switched, vec!["billing/decisions.md".to_owned()]);
    }

    #[test]
    fn keep_current_files_from_blocked_journal_routes_third_revision_to_human_edit_validation() {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, _branch, _head) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        let obs = workspace.path().join("observatory");
        let note_path = obs.join("billing/decisions.md");
        let original = fs::read_to_string(&note_path).unwrap();
        let third_revision = original.replace(
            "Billing stores monetary amounts as integer minor units.",
            "Billing records monetary totals as minor integer units.",
        );
        fs::write(&note_path, &third_revision).unwrap();

        fs::create_dir_all(obs.join(".sky/recovery")).unwrap();
        let obs_hash = {
            let list_target = fs::canonicalize(&obs).unwrap();
            let mut rendered = list_target.to_string_lossy().into_owned();
            if let Some(s) = rendered.strip_prefix(r"\\?\UNC\") {
                rendered = format!("//{s}");
            } else if let Some(s) = rendered.strip_prefix(r"\\?\") {
                rendered = s.to_owned();
            }
            rendered = rendered.replace('\\', "/");
            #[cfg(windows)]
            {
                rendered = rendered.to_ascii_lowercase();
            }
            ikore_sky::human_edits::note_content_sha256(rendered.as_bytes())
        };
        let journal = serde_json::json!({
            "format_version": 2,
            "tx_id": "tx-keep-route",
            "observatory_root_sha256": obs_hash,
            "operation_kind": "observatory_publish",
            "phase": "committing",
            "operations": [
                {
                    "target": {
                        "kind": "constellation_note",
                        "relative_path": "billing/decisions.md"
                    },
                    "original_bytes_hex": ikore_text_policy::lower_hex(original.as_bytes()),
                    "target_bytes_hex": ikore_text_policy::lower_hex(b"target note")
                }
            ]
        });
        fs::write(
            obs.join(".sky/recovery/tx-keep-route.json"),
            serde_json::to_vec(&journal).unwrap(),
        )
        .unwrap();

        let review = resolve_blocked_recovery_journal(
            &obs,
            &app.preservation_dir(&project_id),
            "tx-keep-route",
            JournalReviewAction::KeepCurrentFiles,
        )
        .unwrap();
        assert_eq!(
            review.constellations_for_human_validation,
            vec!["billing/decisions.md".to_owned()]
        );

        let mut embedder = FakeEmbedder { calls: 0 };
        for rel in &review.constellations_for_human_validation {
            let outcome = app
                .process_observed_human_edit_with_embedder(
                    &project_id,
                    workspace.path(),
                    rel,
                    &mut embedder,
                )
                .unwrap();
            assert_eq!(
                outcome.classification,
                LocalRevisionClassification::HumanLocalEdit
            );
            assert!(
                outcome
                    .outcome
                    .unwrap()
                    .accepted_stars
                    .contains(&StarId(STAR_A.to_owned()))
            );
        }
    }

    #[test]
    fn ensure_project_for_workspace_starts_human_edit_watcher_on_existing_project() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let obs = workspace.path().join("observatory");
        fs::create_dir_all(&obs).unwrap();
        let service = PersistenceService::initialize(dir.path()).unwrap();
        let db_path = service.database_path().to_path_buf();

        let created = service
            .create_project(crate::persistence_service::CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Existing".to_owned()),
            })
            .unwrap()
            .project;

        // Before reopening the existing project, stop any watcher to mirror a fresh app startup.
        let app = crate::sky_host::app::sky_app(&db_path);
        app.stop_human_edit_watcher(&created.id);
        assert!(!app.is_human_edit_watcher_active(&created.id));

        let ensured = service
            .ensure_project_for_workspace(
                crate::persistence_service::EnsureProjectForWorkspaceRequest {
                    workspace_path: workspace.path().to_string_lossy().into_owned(),
                    preferred_name: None,
                },
            )
            .unwrap()
            .project;
        assert_eq!(ensured.id, created.id);
        assert!(
            app.is_human_edit_watcher_active(&created.id),
            "reopening an existing project via ensure_project_for_workspace must start the Observatory human-edit watcher"
        );
        app.stop_human_edit_watcher(&created.id);
    }
}
