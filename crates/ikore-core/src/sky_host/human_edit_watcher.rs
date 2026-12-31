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
    GitRevisionObject, GitRunner, hash_object_with_filters, read_current_branch_name,
    read_git_objects_batch, read_head_oid,
};
use ikore_sky::human_edits::{
    CompanionFixContext, HumanEditActionButton, HumanEditDiagnosticSummary, HumanEditError,
    HumanEditErrorCode, HumanEditNotification, HumanEditOutcome, HumanEditStore, HumanEditsConfig,
    LocalRevisionClassification, RevertOutcome, apply_companion_fix_with_store,
    build_human_edit_notification, classify_local_revision, default_human_edits_config,
    diagnose_constellation_human_edit, evaluate_grace_period, note_content_sha256,
    prepare_companion_fix_context, process_human_edit_with_store,
    reconcile_before_pulsation_with_store, revert_human_edit_with_store,
    seed_constellation_from_bytes, sync_published_constellation_into_store,
};
use ikore_sky::index::{
    EmbeddingProvider, IndexError, IndexErrorCode, contains_git_conflict_markers, open_sky_index,
    pinned_embedding_model, prune_retired_generations, rebuild_index_isolating_invalid_stars,
};
use ikore_sky::observatory::{StarId, StarRevisionBase};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

use super::app::{SkyApp, existing_sky_app};
use super::git_state::{
    NEBULA_HEAD_OID_MARKER, SKY_FLAG_HUMAN_EDIT_ORIENTATION_CARD, claim_sky_ui_flag_once,
    delete_persistent_red_banner, load_human_edit_state_if_present,
    load_latest_human_edit_state_for_branch, load_persistent_red_banners,
    load_unbound_publication_receipts, save_persistent_red_banner,
};
use super::ollama::{OLLAMA_BASE_URL, OllamaEmbeddingProvider};

/// Maximum non-persistent human-edit notifications retained in memory per project.
const HUMAN_EDIT_MAX_NOTICES_PER_PROJECT: usize = 64;
/// Offset separating in-memory ephemeral notice IDs from durable SQLite `banner_id`s (`V86`, `5-Q12`).
const EPHEMERAL_NOTICE_ID_OFFSET: u64 = 1u64 << 62;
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
    /// Constellations already flushed immediately (e.g. file switch on editor save) waiting for
    /// the single `sky-human-edit-watcher` background thread to process (`4-Q109`).
    ready_queue: Vec<String>,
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
        // The worker can release the last reference to SkyApp. It exits on the
        // shutdown flag above in that case; joining itself would panic.
        if let Some(handle) = handle
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }

    fn ensure_worker_started(self: &Arc<Self>, db_path: PathBuf) {
        let mut guard = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.is_some() {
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
            // Check registration without retaining `Arc<SkyApp>` across condvar waits so
            // `close_sky_app` + `shutdown` can never stall on this thread.
            let registered = existing_sky_app(&db_path).is_some_and(|app| {
                Arc::ptr_eq(app.human_edit_watcher_runtime(), &self) && !app.is_shutting_down()
            });
            if !registered {
                let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if state.shutdown {
                    return;
                }
                let _ = self
                    .wakeup
                    .wait_timeout(state, HUMAN_EDIT_WATCHER_IDLE_POLL)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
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
            let Some(app) = existing_sky_app(&db_path)
                .filter(|app| Arc::ptr_eq(app.human_edit_watcher_runtime(), &self))
            else {
                continue;
            };
            if app.is_shutting_down() {
                return;
            }
            for (project_id, token, workspace_root, constellations) in ready_batch {
                if app.is_shutting_down() {
                    return;
                }
                // Skip if watcher was replaced or stopped since collection.
                let still_current = {
                    let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    !state.shutdown
                        && state
                            .watchers
                            .get(&project_id)
                            .is_some_and(|entry| entry.token == token)
                };
                if !still_current {
                    continue;
                }
                if app.is_branch_switch_active(&project_id) {
                    // Defer validation until the branch switch finishes.
                    let now_s = self.now_seconds();
                    let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    if state.shutdown {
                        return;
                    }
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
                    if app.is_shutting_down() {
                        return;
                    }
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
                let mut due: Vec<String> = std::mem::take(&mut entry.ready_queue);
                for path in entry.grace.poll_due(now_seconds, &self.config) {
                    if !due.contains(&path) {
                        due.push(path);
                    }
                }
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
        || trimmed
            .rsplit('/')
            .next()
            .is_some_and(ikore_sky::observatory::is_sky_staging_temp_file_name)
        || !trimmed.ends_with(".md")
    {
        return None;
    }
    Some(trimmed.to_owned())
}

pub(crate) fn current_checkout_identity(
    app: &SkyApp,
    workspace_root: &Path,
) -> (String, String, bool) {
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

fn read_head_blob_object(
    git: Option<&dyn GitRunner>,
    workspace_root: &Path,
    head_oid: &str,
    constellation_rel: &str,
) -> Option<GitRevisionObject> {
    let git = git?;
    if head_oid.is_empty() || head_oid == "-" || head_oid == "unknown" {
        return None;
    }
    let spec = format!("{head_oid}:observatory/{constellation_rel}");
    let mut batch = read_git_objects_batch(git, workspace_root, &[spec.as_str()]).ok()?;
    batch.pop().flatten().filter(|obj| obj.kind == "blob")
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
    let Ok(db) = ikore_terminal::history::open(db_path) else {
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

/// Returns the set of Observatory-relative paths modified between `old_oid` and `new_oid`, or
/// `None` if Git cannot prove the diff (for example an unreadable/pruned object or Nebula).
fn diff_changed_observatory_constellations(
    git: &dyn GitRunner,
    workspace_root: &Path,
    old_oid: &str,
    new_oid: &str,
) -> Option<HashSet<String>> {
    if old_oid == new_oid {
        return Some(HashSet::new());
    }
    if old_oid.is_empty()
        || new_oid.is_empty()
        || old_oid == NEBULA_HEAD_OID_MARKER
        || new_oid == NEBULA_HEAD_OID_MARKER
    {
        return None;
    }
    let out = git
        .run(
            workspace_root,
            &[
                "diff",
                "--no-renames",
                "--name-only",
                "-z",
                old_oid,
                new_oid,
                "--",
                "observatory",
            ],
            None,
            true,
        )
        .ok()?;
    if !out.success {
        return None;
    }
    let mut changed = HashSet::new();
    for raw in out.stdout.split(|&b| b == 0) {
        if raw.is_empty() {
            continue;
        }
        let path = String::from_utf8_lossy(raw).replace('\\', "/");
        let trimmed = path
            .trim_start_matches("./")
            .trim_start_matches("observatory/");
        if !trimmed.is_empty() {
            changed.insert(trimmed.to_owned());
        }
    }
    Some(changed)
}

impl SkyApp {
    /// Overrides the clock used by the human-edit watcher's grace period (used by tests with
    /// [`ManualHumanEditClock`] so no test ever sleeps, `4-Q97`).
    pub fn set_human_edit_clock(&self, clock: Arc<dyn HumanEditClock>) {
        self.human_edit_watcher_runtime().set_clock(clock);
    }

    /// Starts (or replaces on reopen) the live `observatory/` human-edit watcher for `project_id` (`4-Q97`).
    pub fn start_human_edit_watcher(&self, project_id: &str, workspace_root: &Path) -> bool {
        if self.is_shutting_down() {
            return false;
        }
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
            if state.shutdown {
                return false;
            }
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
                    ready_queue: Vec::new(),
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
        if norm
            .rsplit('/')
            .next()
            .is_some_and(ikore_sky::observatory::is_sky_staging_temp_file_name)
        {
            return;
        }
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
            entry.ready_queue.clear();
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
        drop(state);
        self.bump_project_revision(project_id);
    }

    /// Returns the last known branch tracked by the human-edit watcher without spawning `git` (`4-Q112`).
    pub(crate) fn cached_watcher_branch(&self, project_id: &str) -> Option<String> {
        self.human_edit_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .watchers
            .get(project_id)
            .map(|entry| entry.last_branch.clone())
    }

    /// Discards pending raw watcher events and grace/ready queues for `project_id` after a branch
    /// switch or external `HEAD` change so checkout rewrites are not replayed as human edits (`4-Q113`).
    pub(crate) fn discard_pending_human_edit_events(&self, project_id: &str) {
        let runtime = self.human_edit_watcher_runtime();
        let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.raw_changed_paths.remove(project_id);
        if let Some(entry) = state.watchers.get_mut(project_id) {
            entry.grace.clear();
            entry.ready_queue.clear();
        }
    }

    /// Runs `f` while holding the exclusive per-project `HumanEditStore` lock (`4-Q109`).
    pub(crate) fn with_human_edit_store_lock<T>(
        &self,
        project_id: &str,
        f: impl FnOnce() -> T,
    ) -> T {
        let lock = self.project_human_edit_lock(project_id);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        f()
    }

    /// Seeds `store` for `constellation_rel` from `HEAD:observatory/<constellation_rel>` when the
    /// store has no state for that Constellation yet (`4-Q108`). Non-Git checkouts (including
    /// Nebula) and notes absent from `HEAD` are left untouched.
    ///
    /// Caller must hold [`Self::project_human_edit_lock`] for `project_id`.
    pub(crate) fn seed_store_from_head_if_missing(
        &self,
        store: &mut HumanEditStore,
        project_id: &str,
        workspace_root: &Path,
        head_oid: &str,
        is_git: bool,
        constellation_rel: &str,
        prefetched_head_bytes: Option<&[u8]>,
    ) -> bool {
        if !is_git || store.has_constellation_state(project_id, constellation_rel) {
            return false;
        }
        let owned_bytes;
        let head_bytes = if let Some(bytes) = prefetched_head_bytes {
            bytes
        } else {
            let git = self.shared_git_runner().ok().map(|g| g as &dyn GitRunner);
            let Some(obj) = read_head_blob_object(git, workspace_root, head_oid, constellation_rel)
            else {
                return false;
            };
            owned_bytes = obj.bytes;
            &owned_bytes
        };
        seed_constellation_from_bytes(
            store,
            project_id,
            workspace_root,
            constellation_rel,
            head_bytes,
        )
        .is_ok()
            && store.has_constellation_state(project_id, constellation_rel)
    }

    /// Returns `true` if the single shared `sky-human-edit-watcher` worker thread is currently spawned.
    pub fn is_human_edit_worker_running(&self) -> bool {
        self.human_edit_watcher_runtime()
            .worker
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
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
        if self.is_shutting_down() {
            return Vec::new();
        }
        let norm = constellation_rel
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches("observatory/")
            .to_owned();
        if norm
            .rsplit('/')
            .next()
            .is_some_and(ikore_sky::observatory::is_sky_staging_temp_file_name)
        {
            return Vec::new();
        }
        let runtime = Arc::clone(self.human_edit_watcher_runtime());
        let now_s = runtime.now_seconds();
        let ready = {
            let mut state = runtime.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return Vec::new();
            }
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
                        ready_queue: Vec::new(),
                        last_seen_hashes: HashMap::new(),
                        _watcher: None,
                    }
                });
            let ready = entry.grace.record_change(norm, now_s, &runtime.config);
            for path in &ready {
                if !entry.ready_queue.contains(path) {
                    entry.ready_queue.push(path.clone());
                }
            }
            runtime.wakeup.notify_all();
            ready
        };
        // 4-Q109: ensure the single watcher worker runs even if OS directory watching could not start.
        runtime.ensure_worker_started(self.db_path().to_path_buf());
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
            if let Some(entry) = state.watchers.get_mut(project_id) {
                let mut items = std::mem::take(&mut entry.ready_queue);
                for path in entry.grace.poll_due(now_s, &runtime.config) {
                    if !items.contains(&path) {
                        items.push(path);
                    }
                }
                items
            } else {
                Vec::new()
            }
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

    /// Returns human-edit notifications for `project_id`: durable persistent red banners from
    /// `V86` (`sky_persistent_red_banners`, `5-Q12` (3)) followed by in-memory non-persistent notices.
    pub fn human_edit_notices(&self, project_id: &str) -> Vec<HumanEditNoticeItem> {
        let mut combined = ikore_terminal::history::open(self.db_path())
            .ok()
            .and_then(|db| load_persistent_red_banners(&db, project_id).ok())
            .map(|rows| {
                rows.into_iter()
                    .map(|row| HumanEditNoticeItem {
                        notice_id: row.banner_id,
                        project_id: row.project_id,
                        notification: row.notification,
                        incident_revision_hash: row.incident_revision_hash,
                        primary_star_id: row.primary_star_id,
                        primary_error_code: row
                            .primary_error_code
                            .as_deref()
                            .and_then(parse_error_code_str),
                        recorded_at_ms: row.recorded_at_ms,
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let ephemeral = self
            .human_edit_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .notices
            .get(project_id)
            .cloned()
            .unwrap_or_default();
        combined.extend(ephemeral);
        combined
    }

    /// Removes one human-edit notification by `notice_id` for `project_id`.
    ///
    /// Persistent red banners (`notice_id < EPHEMERAL_NOTICE_ID_OFFSET`) are deleted from `V86`
    /// `sky_persistent_red_banners` so dismissal persists across restarts (`5-Q12` (3)); other
    /// notices are removed from memory.
    pub fn dismiss_human_edit_notice(&self, project_id: &str, notice_id: u64) -> bool {
        if notice_id < EPHEMERAL_NOTICE_ID_OFFSET {
            let deleted = ikore_terminal::history::open(self.db_path())
                .ok()
                .and_then(|db| delete_persistent_red_banner(&db, project_id, notice_id).ok())
                .unwrap_or(false);
            if deleted {
                self.bump_project_revision(project_id);
                return true;
            }
        }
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
        let removed = list.len() < before;
        drop(state);
        if removed {
            self.bump_project_revision(project_id);
        }
        removed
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

        // 4-Q109: hold the per-project HumanEditStore lock across the full read -> seed ->
        // process -> save cycle so concurrent Revert / Companion Apply / reconcile cannot lose updates.
        self.with_human_edit_store_lock(project_id, || {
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
                let same_head = state.watchers.get(project_id).is_none_or(|entry| {
                    entry.last_branch == branch_ref && entry.last_oid == head_oid
                });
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
                    // Record seen hash and seed valid Star snapshots in HumanEditStore without
                    // changing `author: agent` or emitting any notification.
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

            // 4-Q108 & 4-Q113: if the working-tree note matches the `HEAD` blob under Git filters
            // (`hash_object_with_filters`), it is NOT a human edit — only seed valid Stars into the
            // store and never flip `author: agent` or queue a human-edit notification.
            let head_obj = read_head_blob_object(git_runner, workspace_root, &head_oid, &norm_rel);
            if let (Some(git), Some(obj)) = (git_runner, head_obj.as_ref()) {
                let repo_rel = format!("observatory/{norm_rel}");
                if hash_object_with_filters(git, workspace_root, &repo_rel, &disk_bytes)
                    .ok()
                    .as_deref()
                    == Some(obj.oid.as_str())
                {
                    let mut store =
                        self.load_or_cached_human_edit_store(project_id, &branch_ref, &head_oid);
                    if self.seed_store_from_head_if_missing(
                        &mut store,
                        project_id,
                        workspace_root,
                        &head_oid,
                        is_git,
                        &norm_rel,
                        Some(&obj.bytes),
                    ) {
                        let _ = self.save_project_human_edit_store(
                            project_id,
                            &branch_ref,
                            &head_oid,
                            store,
                        );
                    }
                    self.record_seen_hash(project_id, &norm_rel, current_hash);
                    return Ok(HostHumanEditProcessOutcome {
                        classification: LocalRevisionClassification::GitHeadChangeOrConflict,
                        branch_ref,
                        head_oid,
                        outcome: None,
                        notice: None,
                        note_error: None,
                    });
                }
            }

            let mut store = self.load_or_migrate_human_edit_store_locked(
                project_id,
                workspace_root,
                &branch_ref,
                &head_oid,
                git_runner,
            );
            // 4-Q108: seed last-valid Star snapshots from `HEAD` when the store has no entry yet.
            let _ = self.seed_store_from_head_if_missing(
                &mut store,
                project_id,
                workspace_root,
                &head_oid,
                is_git,
                &norm_rel,
                head_obj.as_ref().map(|obj| obj.bytes.as_slice()),
            );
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
            let _ = self.save_project_human_edit_store(
                project_id,
                &branch_ref,
                &head_oid,
                store.clone(),
            );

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
                        if outcome.quarantined_stars.is_empty() {
                            self.clear_non_persistent_notices_for_constellation(
                                project_id, &norm_rel,
                            );
                        }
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
        })
    }

    /// Prepares sanitized Companion fix context under the per-project `HumanEditStore` lock,
    /// seeding `last_valid_stars` from `HEAD` if absent (`4-Q108`, `4-Q109`, `HE-R06`, `HE-R10`).
    pub(crate) fn prepare_companion_fix_locked(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_path: &str,
        star_id: &str,
        error_code: Option<&str>,
    ) -> Result<(String, CompanionFixContext, String), HumanEditError> {
        let norm_rel = constellation_path
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches("observatory/")
            .to_owned();
        self.with_human_edit_store_lock(project_id, || {
            let (branch_ref, head_oid, is_git) = current_checkout_identity(self, workspace_root);
            let git_runner = if is_git {
                self.shared_git_runner().ok().map(|g| g as &dyn GitRunner)
            } else {
                None
            };
            let mut store = self.load_or_migrate_human_edit_store_locked(
                project_id,
                workspace_root,
                &branch_ref,
                &head_oid,
                git_runner,
            );
            if self.seed_store_from_head_if_missing(
                &mut store,
                project_id,
                workspace_root,
                &head_oid,
                is_git,
                &norm_rel,
                None,
            ) {
                let _ = self.save_project_human_edit_store(
                    project_id,
                    &branch_ref,
                    &head_oid,
                    store.clone(),
                );
            }
            let diag =
                diagnose_constellation_human_edit(&store, project_id, workspace_root, &norm_rel)?;
            let target_star = StarId(star_id.to_owned());
            let star_diag = diag
                .star_diagnostics
                .iter()
                .find(|s| s.star_id == target_star);

            let last_valid = star_diag
                .and_then(|s| s.last_valid_markdown.clone())
                .or_else(|| {
                    store
                        .last_valid_star(project_id, &norm_rel, &target_star)
                        .map(|snap| snap.raw_callout.clone())
                })
                .unwrap_or_default();
            let edited_markdown = star_diag.map(|s| s.raw_callout.clone()).unwrap_or_else(|| {
                fs::read_to_string(workspace_root.join("observatory").join(&norm_rel))
                    .unwrap_or_default()
            });
            let resolved_code = error_code
                .and_then(parse_error_code_str)
                .or_else(|| star_diag.map(|s| s.primary_error_code))
                .unwrap_or(HumanEditErrorCode::InvalidCoordinates);

            let ctx = prepare_companion_fix_context(
                &target_star,
                &last_valid,
                &edited_markdown,
                resolved_code,
            )?;
            Ok((norm_rel, ctx, diag.note_sha256))
        })
    }

    /// Applies an explicit human-approved Companion fix under the per-project `HumanEditStore`
    /// lock, seeding from `HEAD` if absent (`4-Q108`, `4-Q109`, `HE-R06`).
    pub(crate) fn apply_companion_fix_locked(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_path: &str,
        star_id: &str,
        expected_edit_hash: &str,
        proposed_markdown: &str,
    ) -> Result<StarRevisionBase, HumanEditError> {
        let norm_rel = constellation_path
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches("observatory/")
            .to_owned();
        self.with_human_edit_store_lock(project_id, || {
            let (branch_ref, head_oid, is_git) = current_checkout_identity(self, workspace_root);
            let disk_bytes =
                fs::read(workspace_root.join("observatory").join(&norm_rel)).map_err(|_| {
                    HumanEditError {
                        code: HumanEditErrorCode::ObservatoryIoError,
                        message: "The Observatory could not be read or written.".to_owned(),
                    }
                })?;
            let current_hash = note_content_sha256(&disk_bytes);

            let git_runner = if is_git {
                self.shared_git_runner().ok().map(|g| g as &dyn GitRunner)
            } else {
                None
            };
            let mut store = self.load_or_migrate_human_edit_store_locked(
                project_id,
                workspace_root,
                &branch_ref,
                &head_oid,
                git_runner,
            );
            let _ = self.seed_store_from_head_if_missing(
                &mut store,
                project_id,
                workspace_root,
                &head_oid,
                is_git,
                &norm_rel,
                None,
            );
            let new_base = apply_companion_fix_with_store(
                &mut store,
                project_id,
                workspace_root,
                &norm_rel,
                &StarId(star_id.to_owned()),
                expected_edit_hash,
                &current_hash,
                proposed_markdown,
            )?;

            let _ = self.save_project_human_edit_store(project_id, &branch_ref, &head_oid, store);
            self.record_host_note_hash(project_id, workspace_root, &norm_rel);
            self.clear_non_persistent_notices_for_constellation(project_id, &norm_rel);
            self.rebuild_index_after_human_edit(
                project_id,
                workspace_root,
                &branch_ref,
                &head_oid,
                &norm_rel,
            );
            Ok(new_base)
        })
    }

    /// Reverts an invalid Star edit under the per-project `HumanEditStore` lock, seeding from
    /// `HEAD` if absent (`4-Q108`, `4-Q109`, `HE-R07`).
    pub fn revert_human_edit_locked(
        &self,
        project_id: &str,
        workspace_root: &Path,
        constellation_path: &str,
        star_id: &str,
        incident_revision_hash: &str,
    ) -> Result<RevertOutcome, HumanEditError> {
        let norm_rel = constellation_path
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches("observatory/")
            .to_owned();
        let target_star = StarId(star_id.to_owned());
        self.with_human_edit_store_lock(project_id, || {
            let (branch_ref, head_oid, is_git) = current_checkout_identity(self, workspace_root);
            let git_runner = if is_git {
                self.shared_git_runner().ok().map(|g| g as &dyn GitRunner)
            } else {
                None
            };
            let mut store = self.load_or_migrate_human_edit_store_locked(
                project_id,
                workspace_root,
                &branch_ref,
                &head_oid,
                git_runner,
            );
            let seeded = self.seed_store_from_head_if_missing(
                &mut store,
                project_id,
                workspace_root,
                &head_oid,
                is_git,
                &norm_rel,
                None,
            );
            let valid_base_available = store
                .last_valid_star(project_id, &norm_rel, &target_star)
                .is_some();

            let preserve_dir = self.preservation_dir(project_id);
            fs::create_dir_all(&preserve_dir).map_err(|_| HumanEditError {
                code: HumanEditErrorCode::ObservatoryIoError,
                message: "The Observatory could not be read or written.".to_owned(),
            })?;

            let res = revert_human_edit_with_store(
                &mut store,
                project_id,
                workspace_root,
                &preserve_dir,
                &norm_rel,
                &target_star,
                incident_revision_hash,
                valid_base_available,
            );
            if seeded || res.is_ok() {
                let _ =
                    self.save_project_human_edit_store(project_id, &branch_ref, &head_oid, store);
            }
            let outcome = res?;
            self.record_host_note_hash(project_id, workspace_root, &norm_rel);
            self.clear_non_persistent_notices_for_constellation(project_id, &norm_rel);
            self.rebuild_index_after_human_edit(
                project_id,
                workspace_root,
                &branch_ref,
                &head_oid,
                &norm_rel,
            );
            Ok(outcome)
        })
    }

    /// Reconciles active unresolved human-edit incidents before starting any Sky agent session
    /// (`4-Q107`, `HE-R08`, `HE-R10`, step 7 of section 9).
    ///
    /// Runs under the per-project `HumanEditStore` lock (`4-Q109`). Reverted notes are persisted
    /// to `V83`, recorded as host hashes (avoiding watcher echo), reindexed, and announced via a
    /// persistent notice carrying `RevertOutcome.banner_message` and `[Open]`. Preservation
    /// refusals (such as secrets) leave the Star quarantined and the file untouched; any error
    /// becomes a plain-English notice and never fails the agent step.
    pub fn reconcile_active_incidents_before_session(
        &self,
        project_id: &str,
        workspace_root: &Path,
    ) {
        if !workspace_root.join("observatory").is_dir() {
            return;
        }
        self.with_human_edit_store_lock(project_id, || {
            let (branch_ref, head_oid, is_git) = current_checkout_identity(self, workspace_root);
            let git_runner = if is_git {
                self.shared_git_runner().ok().map(|g| g as &dyn GitRunner)
            } else {
                None
            };
            let mut store = self.load_or_migrate_human_edit_store_locked(
                project_id,
                workspace_root,
                &branch_ref,
                &head_oid,
                git_runner,
            );
            let active_paths = store.active_incident_constellations(project_id);
            if active_paths.is_empty() {
                return;
            }

            let mut store_dirty = false;
            for rel in active_paths {
                let seeded = self.seed_store_from_head_if_missing(
                    &mut store,
                    project_id,
                    workspace_root,
                    &head_oid,
                    is_git,
                    &rel,
                    None,
                );
                if seeded {
                    store_dirty = true;
                }
                let result = reconcile_before_pulsation_with_store(
                    &mut store,
                    project_id,
                    workspace_root,
                    &rel,
                    true,
                );
                let disk_path = workspace_root.join("observatory").join(&rel);
                match result {
                    Ok(Some(outcome)) => {
                        store_dirty = false;
                        let _ = self.save_project_human_edit_store(
                            project_id,
                            &branch_ref,
                            &head_oid,
                            store.clone(),
                        );
                        self.record_host_note_hash(project_id, workspace_root, &rel);
                        let post_hash = fs::read(&disk_path)
                            .map(|bytes| note_content_sha256(&bytes))
                            .unwrap_or_default();
                        if !post_hash.is_empty() {
                            self.record_seen_hash(project_id, &rel, post_hash.clone());
                        }
                        if !store
                            .active_incident_constellations(project_id)
                            .contains(&rel)
                        {
                            self.clear_non_persistent_notices_for_constellation(project_id, &rel);
                        }
                        self.rebuild_index_after_human_edit(
                            project_id,
                            workspace_root,
                            &branch_ref,
                            &head_oid,
                            &rel,
                        );
                        let summary = outcome.banner_message.unwrap_or_else(|| {
                            "Your edit was preserved in Human notes.".to_owned()
                        });
                        let notif = HumanEditNotification {
                            constellation_path: rel.clone(),
                            affected_stars: Vec::new(),
                            plain_english_summary: summary,
                            include_first_time_orientation_card: false,
                            actions: vec![HumanEditActionButton::Open],
                            editor_error_lines: vec![1],
                            persistent_red_banner: true,
                            auto_opened_file: false,
                        };
                        self.push_human_edit_notice(project_id, notif, post_hash, None, None);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        let diag = diagnose_constellation_human_edit(
                            &store,
                            project_id,
                            workspace_root,
                            &rel,
                        )
                        .ok();
                        let post_hash = diag
                            .as_ref()
                            .map(|d| d.note_sha256.clone())
                            .or_else(|| {
                                fs::read(&disk_path)
                                    .ok()
                                    .map(|bytes| note_content_sha256(&bytes))
                            })
                            .unwrap_or_default();
                        let affected_stars = diag
                            .as_ref()
                            .map(|d| d.affected_stars.clone())
                            .unwrap_or_default();
                        let mut editor_error_lines = diag
                            .as_ref()
                            .map(|d| d.editor_error_lines.clone())
                            .unwrap_or_default();
                        if editor_error_lines.is_empty() {
                            editor_error_lines.push(1);
                        }
                        let primary_star = diag
                            .as_ref()
                            .and_then(|d| d.star_diagnostics.first().map(|s| s.star_id.clone()))
                            .or_else(|| affected_stars.first().cloned());
                        let notif = HumanEditNotification {
                            constellation_path: rel.clone(),
                            affected_stars,
                            plain_english_summary: error.message,
                            include_first_time_orientation_card: false,
                            actions: vec![HumanEditActionButton::OpenFile],
                            editor_error_lines,
                            persistent_red_banner: false,
                            auto_opened_file: false,
                        };
                        self.push_human_edit_notice(
                            project_id,
                            notif,
                            post_hash,
                            primary_star,
                            Some(error.code),
                        );
                    }
                }
            }
            if store_dirty {
                let _ =
                    self.save_project_human_edit_store(project_id, &branch_ref, &head_oid, store);
            }
        });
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

    /// Migrates active human-edit incidents across a `HEAD` change (`old_branch`, `old_oid`) ->
    /// (`new_branch`, `new_oid`) for Constellations whose file did not change between `old_oid`
    /// and `new_oid`, leaving changed Constellations reset to 0 (`5-Q12` (4)).
    ///
    /// Lock ordering (`4-Q109`): callers may hold `project_branch_lock`; this acquires only
    /// `project_human_edit_lock` -> `human_edits_map`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn migrate_human_edit_incidents_across_head(
        &self,
        project_id: &str,
        workspace_root: &Path,
        old_branch: &str,
        old_oid: &str,
        new_branch: &str,
        new_oid: &str,
        git: &dyn GitRunner,
    ) -> bool {
        if old_branch == new_branch && old_oid == new_oid {
            return false;
        }
        self.with_human_edit_store_lock(project_id, || {
            let previous = self.load_or_cached_human_edit_store(project_id, old_branch, old_oid);
            if previous
                .active_incident_constellations(project_id)
                .is_empty()
            {
                return false;
            }
            let Some(changed) =
                diff_changed_observatory_constellations(git, workspace_root, old_oid, new_oid)
            else {
                return false;
            };
            let mut target = self.load_or_cached_human_edit_store(project_id, new_branch, new_oid);
            if target.carry_over_unchanged_constellations(&previous, project_id, &changed) {
                let _ = self.save_project_human_edit_store(project_id, new_branch, new_oid, target);
                true
            } else {
                false
            }
        })
    }

    /// Loads `(project_id, branch_ref, head_oid)` while holding `project_human_edit_lock`, lazily
    /// migrating active incidents from the most recent earlier `HEAD` on `branch_ref` when no row
    /// exists yet for `head_oid` and the Constellation file did not change (`5-Q12` (4)).
    fn load_or_migrate_human_edit_store_locked(
        &self,
        project_id: &str,
        workspace_root: &Path,
        branch_ref: &str,
        head_oid: &str,
        git_runner: Option<&dyn GitRunner>,
    ) -> HumanEditStore {
        let key = (
            project_id.to_owned(),
            branch_ref.to_owned(),
            head_oid.to_owned(),
        );
        if let Some(cached) = self.human_edits_map().get(&key).cloned() {
            return cached;
        }
        let Ok(db) = ikore_terminal::history::open(self.db_path()) else {
            return HumanEditStore::new();
        };
        if let Ok(Some(existing)) =
            load_human_edit_state_if_present(&db, project_id, branch_ref, head_oid)
        {
            self.human_edits_map().insert(key, existing.clone());
            return existing;
        }
        if let Some(git) = git_runner
            && head_oid != NEBULA_HEAD_OID_MARKER
            && let Ok(Some((prev_oid, prev_store))) =
                load_latest_human_edit_state_for_branch(&db, project_id, branch_ref, head_oid)
            && !prev_store
                .active_incident_constellations(project_id)
                .is_empty()
            && let Some(changed) =
                diff_changed_observatory_constellations(git, workspace_root, &prev_oid, head_oid)
        {
            let mut migrated = HumanEditStore::new();
            if migrated.carry_over_unchanged_constellations(&prev_store, project_id, &changed) {
                let _ = self.save_project_human_edit_store(
                    project_id,
                    branch_ref,
                    head_oid,
                    migrated.clone(),
                );
                return migrated;
            }
        }
        HumanEditStore::new()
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

        let first_incident = ikore_terminal::history::open(self.db_path())
            .ok()
            .and_then(|db| {
                claim_sky_ui_flag_once(&db, Some(project_id), SKY_FLAG_HUMAN_EDIT_ORIENTATION_CARD)
                    .ok()
            })
            .unwrap_or(false);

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
        let recorded_at_ms = now_unix_ms();
        // 5-Q12 (3): auto-revert persistent red banners are persisted in `V86` until dismissed;
        // all other human-edit notices remain in memory only.
        if notification.persistent_red_banner
            && let Ok(db) = ikore_terminal::history::open(self.db_path())
            && let Ok(banner_id) = save_persistent_red_banner(
                &db,
                project_id,
                &notification,
                &incident_revision_hash,
                primary_star_id.as_ref(),
                primary_error_code,
                recorded_at_ms,
            )
        {
            let item = HumanEditNoticeItem {
                notice_id: banner_id,
                project_id: project_id.to_owned(),
                notification,
                incident_revision_hash,
                primary_star_id,
                primary_error_code,
                recorded_at_ms,
            };
            self.bump_project_revision(project_id);
            return item;
        }
        let mut state = self
            .human_edit_watcher_runtime()
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.next_notice_id = state.next_notice_id.saturating_add(1);
        let item = HumanEditNoticeItem {
            notice_id: EPHEMERAL_NOTICE_ID_OFFSET.saturating_add(state.next_notice_id),
            project_id: project_id.to_owned(),
            notification,
            incident_revision_hash,
            primary_star_id,
            primary_error_code,
            recorded_at_ms,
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
        drop(state);
        self.bump_project_revision(project_id);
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
        let mut changed = false;
        if let Some(queue) = state.notices.get_mut(project_id) {
            let before = queue.len();
            queue.retain(|item| {
                item.notification.persistent_red_banner
                    || item.notification.constellation_path != constellation_rel
            });
            changed = queue.len() != before;
        }
        drop(state);
        if changed {
            self.bump_project_revision(project_id);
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

    use super::{HumanEditGraceQueue, HumanEditWatcherRuntime, ManualHumanEditClock};
    use crate::persistence_service::{CreateProjectRequest, PersistenceService};
    use crate::sky_host::app::SkyApp;
    use crate::sky_host::git_runner::CoreGitRunner;

    #[test]
    fn watcher_can_request_shutdown_from_its_own_thread() {
        use std::sync::mpsc;
        use std::thread;
        use std::time::Duration;

        let runtime = Arc::new(HumanEditWatcherRuntime::new());
        let (start, ready) = mpsc::channel();
        let (done, finished) = mpsc::channel();
        let worker_runtime = Arc::clone(&runtime);
        let handle = thread::spawn(move || {
            ready.recv().unwrap();
            worker_runtime.shutdown();
            done.send(()).unwrap();
        });
        *runtime.worker.lock().unwrap() = Some(handle);
        start.send(()).unwrap();

        finished
            .recv_timeout(Duration::from_secs(5))
            .expect("watcher shutdown should return to the worker");
        assert!(runtime.state.lock().unwrap().shutdown);
        assert!(runtime.worker.lock().unwrap().is_none());
    }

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
            app.human_edit_notices(&project_id)
                .iter()
                .all(|n| n.notification.persistent_red_banner),
            "auto-revert with no remaining quarantined Stars clears the superseded warning notice"
        );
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
        // Reopening also starts asynchronous indexing. Keep the temporary
        // checkout alive until its final Git child has been collected.
        assert!(app.wait_for_project_indexing(&created.id, std::time::Duration::from_secs(30)));
        assert!(crate::sky_host::app::shutdown_sky_app(&db_path));
        assert!(!app.is_human_edit_worker_running());
    }

    #[test]
    fn head_seeding_enables_second_failure_auto_revert_revert_after_commit_and_skips_invalid_head_star()
     {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, branch, head1) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        // Add a third Star in HEAD that is INVALID (missing terminal punctuation) alongside valid STAR_A & STAR_B.
        const STAR_INVALID: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0G";
        let note_path = workspace.path().join("observatory/billing/decisions.md");
        let base_note = fs::read_to_string(&note_path).unwrap();
        let invalid_callout =
            format!("> [!star] {STAR_INVALID} · decision\n> Missing terminal punctuation in HEAD");
        let note_with_invalid = base_note.replace(
            "## Consequences",
            &format!("{invalid_callout}\n\n## Consequences"),
        );
        fs::write(&note_path, &note_with_invalid).unwrap();
        let con_id = ConstellationId(CON_ID.to_owned());
        let inv_id = StarId(STAR_INVALID.to_owned());
        fs::write(
            workspace
                .path()
                .join(format!("observatory/.sky/stars/{STAR_INVALID}.md")),
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: inv_id.clone(),
                constellation_id: con_id,
                base: compute_star_base(
                    &invalid_callout,
                    &ConstellationId(CON_ID.to_owned()),
                    "Decision",
                ),
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_01".to_owned()),
                last_pulse: Some("pulse_01".to_owned()),
            }),
        )
        .unwrap();
        run_git(&git, workspace.path(), &["add", "."]);
        run_git(
            &git,
            workspace.path(),
            &["commit", "-m", "Add invalid HEAD star"],
        );
        let head2 = read_head_oid(&git, workspace.path()).unwrap();
        assert_ne!(head1, head2);

        // Brand-new SkyApp with EMPTY V83 for `head2` (`4-Q108`).
        let app = SkyApp::new_with(service.database_path(), None, false);
        let mut embedder = FakeEmbedder { calls: 0 };
        let initial_store = app
            .load_project_human_edit_store(&project_id, &branch, &head2)
            .unwrap();
        assert!(!initial_store.has_constellation_state(&project_id, "billing/decisions.md"));

        // First invalid edit on STAR_A: seeded from HEAD, STAR_A quarantined, STAR_INVALID NOT seeded.
        let edit1 = note_with_invalid.replace(
            "Billing stores monetary amounts as integer minor units.",
            "Billing stores amounts without punctuation first",
        );
        fs::write(&note_path, &edit1).unwrap();
        let r1 = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert_eq!(
            r1.classification,
            LocalRevisionClassification::HumanLocalEdit
        );
        assert!(
            r1.outcome
                .as_ref()
                .unwrap()
                .quarantined_stars
                .contains(&StarId(STAR_A.to_owned()))
        );
        let store_after_1 = app
            .load_project_human_edit_store(&project_id, &branch, &head2)
            .unwrap();
        assert!(
            store_after_1
                .last_valid_star(
                    &project_id,
                    "billing/decisions.md",
                    &StarId(STAR_A.to_owned())
                )
                .is_some()
        );
        assert!(
            store_after_1
                .last_valid_star(
                    &project_id,
                    "billing/decisions.md",
                    &StarId(STAR_B.to_owned())
                )
                .is_some()
        );
        assert!(
            store_after_1
                .last_valid_star(&project_id, "billing/decisions.md", &inv_id)
                .is_none(),
            "an invalid Star in HEAD must never enter last_valid_stars (4-Q108)"
        );

        // Second distinct invalid edit on STAR_A -> auto-reverts with persistent_red_banner + Human notes!
        let edit2 = note_with_invalid.replace(
            "Billing stores monetary amounts as integer minor units.",
            "Billing stores amounts without punctuation second",
        );
        fs::write(&note_path, &edit2).unwrap();
        let r2 = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        let banner = r2
            .notice
            .expect("second distinct failure must emit persistent red banner (4-Q108, HE-R04)");
        assert!(banner.notification.persistent_red_banner);
        assert!(!banner.notification.auto_opened_file);
        assert_eq!(
            banner.notification.actions,
            vec![HumanEditActionButton::Open]
        );
        let disk_after_revert = fs::read_to_string(&note_path).unwrap();
        assert!(
            disk_after_revert.contains("Billing stores monetary amounts as integer minor units.")
        );
        assert!(disk_after_revert.contains("## Human notes"));
        assert!(disk_after_revert.contains("Billing stores amounts without punctuation second"));

        // New Git commit -> empty V83 for new HEAD -> break STAR_B -> [Revert] works via HEAD seeding!
        run_git(&git, workspace.path(), &["add", "."]);
        run_git(
            &git,
            workspace.path(),
            &["commit", "-m", "Commit after revert"],
        );
        let head3 = read_head_oid(&git, workspace.path()).unwrap();
        assert_ne!(head2, head3);
        let app2 = SkyApp::new_with(service.database_path(), None, false);
        let committed_note = fs::read_to_string(&note_path).unwrap();
        let broken_b = committed_note.replace(
            "Shipping surcharges are calculated after discounts.",
            "Shipping surcharges broken after commit",
        );
        fs::write(&note_path, &broken_b).unwrap();
        let rev_hash = ikore_sky::human_edits::note_content_sha256(broken_b.as_bytes());
        let rev_out = app2
            .revert_human_edit_locked(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                STAR_B,
                &rev_hash,
            )
            .expect("Revert must succeed on empty V83 by seeding from HEAD (4-Q108)");
        assert_eq!(rev_out.star_state, StarState::Verified);
        let after_manual_revert = fs::read_to_string(&note_path).unwrap();
        assert!(
            after_manual_revert.contains("Shipping surcharges are calculated after discounts.")
        );
        assert!(after_manual_revert.contains("Shipping surcharges broken after commit"));
    }

    #[test]
    fn human_edit_store_lock_prevents_lost_update_between_processing_and_revert() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Barrier, Condvar, Mutex};

        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, branch, head) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        // Add a second Constellation `billing/shipping.md` with STAR_C so Thread 1 processes
        // `decisions.md` while Thread 2 reverts `shipping.md` concurrently on the same project store.
        const CON_2: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0H";
        const STAR_C: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0J";
        let callout_c = format!(
            "> [!star] {STAR_C} · decision\n> Carriers require verified postal codes before dispatch."
        );
        let note_c = format!(
            "---\ntype: decision\nid: {CON_2}\ntitle: Shipping policy\n---\n## Context\n\nDispatch rules.\n\n## Decision\n\n{callout_c}\n\n## Consequences\n\nFewer returns.\n"
        );
        let note_c_path = workspace.path().join("observatory/billing/shipping.md");
        fs::write(&note_c_path, &note_c).unwrap();
        fs::write(
            workspace
                .path()
                .join(format!("observatory/.sky/stars/{STAR_C}.md")),
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: StarId(STAR_C.to_owned()),
                constellation_id: ConstellationId(CON_2.to_owned()),
                base: compute_star_base(&callout_c, &ConstellationId(CON_2.to_owned()), "Decision"),
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_01".to_owned()),
                last_pulse: Some("pulse_01".to_owned()),
            }),
        )
        .unwrap();
        run_git(&git, workspace.path(), &["add", "."]);
        run_git(
            &git,
            workspace.path(),
            &["commit", "-m", "Add shipping policy"],
        );
        let head_now = read_head_oid(&git, workspace.path()).unwrap();
        assert_ne!(head, head_now);

        // Modify STAR_A validly in `decisions.md` (triggers embed_batch) and break STAR_C in `shipping.md`.
        let note_a_path = workspace.path().join("observatory/billing/decisions.md");
        let updated_a = fs::read_to_string(&note_a_path).unwrap().replace(
            "Billing stores monetary amounts as integer minor units.",
            "Billing stores all monetary values as integer minor units.",
        );
        fs::write(&note_a_path, &updated_a).unwrap();
        let broken_c = note_c.replace(
            "Carriers require verified postal codes before dispatch.",
            "Carriers broken line without punctuation",
        );
        fs::write(&note_c_path, &broken_c).unwrap();
        let rev_hash_c = ikore_sky::human_edits::note_content_sha256(broken_c.as_bytes());

        struct BarrierEmbedder {
            entered: Arc<(Mutex<Option<bool>>, Condvar)>,
            release: Arc<(Mutex<bool>, Condvar)>,
            signaled: bool,
        }
        impl Drop for BarrierEmbedder {
            fn drop(&mut self) {
                if !self.signaled {
                    let (mu, cv) = &*self.entered;
                    let mut state = mu.lock().unwrap();
                    if state.is_none() {
                        *state = Some(false);
                        cv.notify_all();
                    }
                }
            }
        }
        impl EmbeddingProvider for BarrierEmbedder {
            fn embed_batch(
                &mut self,
                inputs: &[String],
                _keep_alive: &str,
            ) -> Result<Vec<Vec<f32>>, IndexError> {
                Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
            }
            fn embed_document_updates(
                &mut self,
                inputs: &[String],
            ) -> Result<Vec<Vec<f32>>, IndexError> {
                if !self.signaled {
                    self.signaled = true;
                    let (mu, cv) = &*self.entered;
                    *mu.lock().unwrap() = Some(true);
                    cv.notify_all();
                    let (rmu, rcv) = &*self.release;
                    let mut ready = rmu.lock().unwrap();
                    while !*ready {
                        ready = rcv.wait(ready).unwrap();
                    }
                }
                Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
            }
            fn check_model_digest(&mut self) -> Result<String, IndexError> {
                Ok("test-digest".to_owned())
            }
        }

        let app = Arc::new(SkyApp::new_with(service.database_path(), None, false));
        let entered = Arc::new((Mutex::new(None), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let revert_finished_early = Arc::new(AtomicBool::new(false));

        let app_t1 = Arc::clone(&app);
        let pid_t1 = project_id.clone();
        let root_t1 = workspace.path().to_path_buf();
        let entered_t1 = Arc::clone(&entered);
        let release_t1 = Arc::clone(&release);
        let t1 = std::thread::spawn(move || {
            let mut embedder = BarrierEmbedder {
                entered: entered_t1,
                release: release_t1,
                signaled: false,
            };
            app_t1
                .process_observed_human_edit_with_embedder(
                    &pid_t1,
                    &root_t1,
                    "billing/decisions.md",
                    &mut embedder,
                )
                .unwrap()
        });

        // Wait deterministically until Thread 1 is parked inside `embed_document_updates` mid-processing.
        {
            let (mu, cv) = &*entered;
            let mut state = mu.lock().unwrap();
            while state.is_none() {
                state = cv.wait(state).unwrap();
            }
            assert_eq!(
                *state,
                Some(true),
                "Thread 1 must enter embed_document_updates while holding the per-project lock"
            );
        }

        // The per-project store lock MUST currently be held by Thread 1 (without the lock this fails).
        let proj_lock = app.project_human_edit_lock(&project_id);
        assert!(
            proj_lock.try_lock().is_err(),
            "per-project HumanEditStore lock must be held across load -> process -> save (4-Q109)"
        );

        let app_t2 = Arc::clone(&app);
        let pid_t2 = project_id.clone();
        let root_t2 = workspace.path().to_path_buf();
        let hash_t2 = rev_hash_c.clone();
        let release_t2 = Arc::clone(&release);
        let early_t2 = Arc::clone(&revert_finished_early);
        let t2_started = Arc::new(Barrier::new(2));
        let t2_started_c = Arc::clone(&t2_started);
        let t2 = std::thread::spawn(move || {
            t2_started_c.wait();
            let outcome = app_t2
                .revert_human_edit_locked(
                    &pid_t2,
                    &root_t2,
                    "billing/shipping.md",
                    STAR_C,
                    &hash_t2,
                )
                .unwrap();
            if !*release_t2.0.lock().unwrap() {
                early_t2.store(true, Ordering::SeqCst);
            }
            outcome
        });
        t2_started.wait();
        for _ in 0..64 {
            std::thread::yield_now();
        }

        // Release Thread 1 so Thread 1 saves first, then Thread 2 acquires the lock, reads Thread 1's
        // saved state, applies its revert, and saves BOTH effects without losing either update.
        {
            let (mu, cv) = &*release;
            *mu.lock().unwrap() = true;
            cv.notify_all();
        }
        let _ = t1.join().unwrap();
        let rev_out = t2.join().unwrap();
        assert_eq!(rev_out.star_state, StarState::Verified);
        assert!(
            !revert_finished_early.load(Ordering::SeqCst),
            "Revert must wait until concurrent processing releases the per-project lock"
        );

        // Reload fresh from V83 SQLite (new SkyApp, empty cache) and assert BOTH effects persisted!
        let fresh = SkyApp::new_with(service.database_path(), None, false);
        let persisted = fresh
            .load_project_human_edit_store(&project_id, &branch, &head_now)
            .unwrap();
        let star_a_snap = persisted
            .last_valid_star(
                &project_id,
                "billing/decisions.md",
                &StarId(STAR_A.to_owned()),
            )
            .expect("STAR_A update from Thread 1 must survive concurrent Revert");
        assert!(
            star_a_snap
                .raw_callout
                .contains("all monetary values as integer minor units.")
        );
        assert!(
            persisted
                .revert_receipt(
                    &project_id,
                    "billing/shipping.md",
                    &StarId(STAR_C.to_owned()),
                    &rev_hash_c
                )
                .is_some(),
            "STAR_C revert receipt from Thread 2 must survive concurrent processing"
        );
    }

    #[test]
    fn record_sky_human_edit_does_not_process_inline_and_starts_worker_without_os_watcher() {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, branch, head) =
            seed_git_observatory_project(&git, workspace.path(), &service);
        let app = crate::sky_host::app::sky_app(service.database_path());
        app.stop_human_edit_watcher(&project_id);
        let clock = Arc::new(ManualHumanEditClock::new(500));
        app.set_human_edit_clock(clock.clone());

        let note_path = workspace.path().join("observatory/billing/decisions.md");
        fs::write(
            &note_path,
            fs::read_to_string(&note_path).unwrap().replace(
                "Billing stores monetary amounts as integer minor units.",
                "Billing stores editor save amounts as integer minor units.",
            ),
        )
        .unwrap();

        // Save event on a project whose OS watcher is absent starts the worker thread and queues
        // the change without processing inline (`4-Q109`).
        service
            .record_sky_human_edit(workspace.path(), "observatory/billing/decisions.md")
            .unwrap();
        assert!(app.is_human_edit_worker_running());
        let meta_before = parse_star_metadata_file(
            &StarId(STAR_A.to_owned()),
            &fs::read_to_string(
                workspace
                    .path()
                    .join(format!("observatory/.sky/stars/{STAR_A}.md")),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(matches!(
            meta_before,
            StarMetadataRecord::Live {
                author: StarAuthor::Agent,
                ..
            }
        ));

        // Saving a second Observatory file flushes the first via the background worker thread only.
        let second_path = workspace.path().join("observatory/billing/second.md");
        fs::write(
            &second_path,
            "---\ntype: decision\nid: con_01JDXK3M9Q7Z4V8B2N6C5T1R0K\ntitle: Second\n---\n## Context\n\nOk.\n",
        )
        .unwrap();
        service
            .record_sky_human_edit(workspace.path(), "observatory/billing/second.md")
            .unwrap();

        // Poll state without fixed sleeps until the background worker persists the processed edit.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut saw_human = false;
        while std::time::Instant::now() < deadline {
            if let Ok(store) = app.load_project_human_edit_store(&project_id, &branch, &head)
                && store
                    .last_valid_star(
                        &project_id,
                        "billing/decisions.md",
                        &StarId(STAR_A.to_owned()),
                    )
                    .is_some_and(|s| s.raw_callout.contains("editor save amounts"))
            {
                saw_human = true;
                break;
            }
            std::thread::yield_now();
        }
        assert!(
            saw_human,
            "sky-human-edit-watcher background thread must process enqueued file-switch edit"
        );
        app.stop_human_edit_watcher(&project_id);
    }

    #[test]
    fn branch_switch_to_invalid_and_different_notes_is_not_classified_as_human_edit() {
        use ikore_sky::git_branch::WatcherControl;
        struct NoopCtrl;
        impl WatcherControl for NoopCtrl {
            fn pause_watchers(&mut self) {}
            fn resume_watchers(&mut self) {}
        }

        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, _main_branch, _main_head) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        // Create `feature` branch where:
        // 1) `billing/decisions.md` has STAR_B broken (missing terminal punctuation), author: agent.
        // 2) `billing/extra.md` is a different valid note, author: agent.
        const CON_EXTRA: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0M";
        const STAR_EXTRA: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0N";
        run_git(&git, workspace.path(), &["checkout", "-b", "feature"]);
        let dec_path = workspace.path().join("observatory/billing/decisions.md");
        let broken_dec = fs::read_to_string(&dec_path).unwrap().replace(
            "Shipping surcharges are calculated after discounts.",
            "Shipping surcharges broken on feature branch",
        );
        fs::write(&dec_path, &broken_dec).unwrap();
        let callout_extra = format!(
            "> [!star] {STAR_EXTRA} · decision\n> Invoices include a sequential numeric identifier."
        );
        let extra_note = format!(
            "---\ntype: decision\nid: {CON_EXTRA}\ntitle: Invoice numbering\n---\n## Context\n\nBilling sequence.\n\n## Decision\n\n{callout_extra}\n\n## Consequences\n\nAuditable order.\n"
        );
        fs::write(
            workspace.path().join("observatory/billing/extra.md"),
            &extra_note,
        )
        .unwrap();
        fs::write(
            workspace
                .path()
                .join(format!("observatory/.sky/stars/{STAR_EXTRA}.md")),
            render_star_metadata_file(&StarMetadataRecord::Live {
                star_id: StarId(STAR_EXTRA.to_owned()),
                constellation_id: ConstellationId(CON_EXTRA.to_owned()),
                base: compute_star_base(
                    &callout_extra,
                    &ConstellationId(CON_EXTRA.to_owned()),
                    "Decision",
                ),
                author: StarAuthor::Agent,
                origin_pulse: Some("pulse_02".to_owned()),
                last_pulse: Some("pulse_02".to_owned()),
            }),
        )
        .unwrap();
        run_git(&git, workspace.path(), &["add", "."]);
        run_git(&git, workspace.path(), &["commit", "-m", "Feature notes"]);
        let feature_head = read_head_oid(&git, workspace.path()).unwrap();

        // Switch back to `main`, open SkyApp, start watcher with manual clock, and seed a stale raw event.
        run_git(&git, workspace.path(), &["checkout", "main"]);
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.attach_persistence(service.clone());
        let clock = Arc::new(ManualHumanEditClock::new(1_000));
        app.set_human_edit_clock(clock.clone());
        app.open_project_sky(&project_id, workspace.path()).unwrap();
        app.start_human_edit_watcher(&project_id, workspace.path());
        app.record_observatory_file_change(&project_id, workspace.path(), "billing/decisions.md");

        // Switch to `feature` via the real app branch-switch flow.
        let preview = app
            .prepare_branch_switch(&project_id, workspace.path(), "feature")
            .unwrap();
        let mut ctrl = NoopCtrl;
        let _outcome = app
            .execute_branch_switch(&project_id, workspace.path(), &preview, None, &mut ctrl)
            .unwrap();

        // Stale pre-switch watcher events were discarded by execute_branch_switch (`4-Q113`).
        clock.advance(35);
        let mut embedder = FakeEmbedder { calls: 0 };
        let stale_flushed = app
            .flush_due_human_edits_with_embedder(&project_id, workspace.path(), &mut embedder)
            .unwrap();
        assert!(
            stale_flushed.is_empty(),
            "branch switch must discard stale pending watcher events (4-Q113)"
        );

        // Simulate late post-checkout filesystem events arriving AFTER `update_human_edit_watcher_head`!
        let _ = app.record_observatory_file_change(
            &project_id,
            workspace.path(),
            "billing/decisions.md",
        );
        let _ =
            app.record_observatory_file_change(&project_id, workspace.path(), "billing/extra.md");
        clock.advance(35);
        let flushed = app
            .flush_due_human_edits_with_embedder(&project_id, workspace.path(), &mut embedder)
            .unwrap();
        assert_eq!(flushed.len(), 2);
        for item in &flushed {
            assert_eq!(
                item.classification,
                LocalRevisionClassification::GitHeadChangeOrConflict,
                "files matching HEAD after checkout must never be classified as human edits (4-Q113)"
            );
            assert!(item.notice.is_none());
        }
        assert!(
            app.human_edit_notices(&project_id).is_empty(),
            "branch switch must never queue human-edit notices"
        );

        // No Star was flipped to `author: human`.
        for sid in [STAR_A, STAR_B, STAR_EXTRA] {
            let raw = fs::read_to_string(
                workspace
                    .path()
                    .join(format!("observatory/.sky/stars/{sid}.md")),
            )
            .unwrap();
            let rec = parse_star_metadata_file(&StarId(sid.to_owned()), &raw).unwrap();
            assert!(
                matches!(
                    rec,
                    StarMetadataRecord::Live {
                        author: StarAuthor::Agent,
                        ..
                    }
                ),
                "Star {sid} must keep author: agent after checkout"
            );
        }

        // Valid Stars were seeded into V83 while the invalid Star on `feature` stayed out of the base.
        let store = app
            .load_project_human_edit_store(&project_id, "feature", &feature_head)
            .unwrap();
        assert!(
            store
                .last_valid_star(
                    &project_id,
                    "billing/extra.md",
                    &StarId(STAR_EXTRA.to_owned())
                )
                .is_some()
        );
        assert!(
            store
                .last_valid_star(
                    &project_id,
                    "billing/decisions.md",
                    &StarId(STAR_B.to_owned())
                )
                .is_none()
        );

        // Invalid STAR_B is quarantined through the 4g branch-switch index path.
        let handle = open_sky_index(app.index_dir(), &project_id).unwrap();
        let active = ikore_sky::index::active_generation_for_branch(&handle, "feature")
            .unwrap()
            .expect("feature branch generation");
        let quarantined = ikore_sky::index::read_quarantined_stars(&handle, &active).unwrap();
        assert!(
            quarantined.iter().any(|row| row.id.0 == STAR_B),
            "invalid STAR_B on target branch must be quarantined via branch switch"
        );
        app.stop_human_edit_watcher(&project_id);
    }

    #[test]
    fn prepare_sky_agent_session_reconciles_active_incident_and_queues_persistent_banner() {
        use crate::sky_host::agent_session::custom_step_key;
        use crate::sky_host::app::sky_app;
        use ikore_contracts::custom_pipeline::{AgentSkyGrantV1, AgentSkyRole};

        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, branch, head) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        let app = sky_app(service.database_path());
        app.attach_persistence(service.clone());
        app.open_project_sky(&project_id, workspace.path()).unwrap();

        // Create an active safe-English invalid human edit on STAR_B (1st failure -> quarantined).
        let dec_path = workspace.path().join("observatory/billing/decisions.md");
        let broken = fs::read_to_string(&dec_path).unwrap().replace(
            "Shipping surcharges are calculated after discounts.",
            "Unfinished draft surcharge rule without dot",
        );
        fs::write(&dec_path, &broken).unwrap();
        let mut embedder = FakeEmbedder { calls: 0 };
        let proc_out = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert!(
            proc_out
                .outcome
                .as_ref()
                .is_some_and(|o| o.quarantined_stars.contains(&StarId(STAR_B.to_owned())))
        );
        assert_eq!(app.human_edit_notices(&project_id).len(), 1);
        assert!(
            !app.human_edit_notices(&project_id)[0]
                .notification
                .persistent_red_banner
        );

        // Starting a Sky agent session reconciles before returning (`4-Q107`, step 7).
        let _session = service
            .prepare_sky_agent_session(
                &project_id,
                workspace.path(),
                &custom_step_key("reconcile-ok", 0),
                &AgentSkyGrantV1::template(AgentSkyRole::Code),
                None,
            )
            .expect("prepare_sky_agent_session must succeed");

        let reconciled_text = fs::read_to_string(&dec_path).unwrap();
        assert!(
            reconciled_text.contains("Shipping surcharges are calculated after discounts."),
            "STAR_B must be reverted to its last valid version before pulsation"
        );
        assert!(
            reconciled_text.contains("## Human notes")
                && reconciled_text.contains("Unfinished draft surcharge rule without dot"),
            "safe English human edit must be preserved under ## Human notes"
        );

        // V83 store cleared the active incident.
        let fresh = SkyApp::new_with(service.database_path(), None, false);
        let persisted = fresh
            .load_project_human_edit_store(&project_id, &branch, &head)
            .unwrap();
        assert!(
            persisted
                .active_incident_constellations(&project_id)
                .is_empty(),
            "active incident must be cleared in V83 after reconciliation"
        );

        // Persistent notice queued with banner_message and [Open]; stale warning cleared.
        let notices = app.human_edit_notices(&project_id);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].notification.persistent_red_banner);
        assert!(!notices[0].notification.auto_opened_file);
        assert_eq!(
            notices[0].notification.plain_english_summary,
            "Your edit was preserved in Human notes."
        );
        assert_eq!(
            notices[0].notification.actions,
            vec![HumanEditActionButton::Open]
        );

        // Index rebuilt: STAR_B is no longer quarantined.
        let handle = open_sky_index(app.index_dir(), &project_id).unwrap();
        let active = ikore_sky::index::active_generation_for_branch(&handle, &branch)
            .unwrap()
            .expect("active generation");
        let quarantined = ikore_sky::index::read_quarantined_stars(&handle, &active).unwrap();
        assert!(
            !quarantined.iter().any(|row| row.id.0 == STAR_B),
            "reconciled STAR_B must leave quarantine after reindex"
        );

        // Host hash recorded so the watcher ignores its own reconciliation write.
        let echo = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert_eq!(
            echo.classification,
            LocalRevisionClassification::HostPublicationEcho
        );
    }

    #[test]
    fn prepare_sky_agent_session_without_active_incidents_leaves_files_and_notices_untouched() {
        use crate::sky_host::agent_session::custom_step_key;
        use crate::sky_host::app::sky_app;
        use ikore_contracts::custom_pipeline::{AgentSkyGrantV1, AgentSkyRole};

        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, _branch, _head) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        let app = sky_app(service.database_path());
        app.attach_persistence(service.clone());
        let dec_path = workspace.path().join("observatory/billing/decisions.md");
        let before_bytes = fs::read(&dec_path).unwrap();

        let _session = service
            .prepare_sky_agent_session(
                &project_id,
                workspace.path(),
                &custom_step_key("reconcile-noop", 0),
                &AgentSkyGrantV1::template(AgentSkyRole::Intake),
                None,
            )
            .expect("prepare_sky_agent_session must succeed");

        assert_eq!(fs::read(&dec_path).unwrap(), before_bytes);
        assert!(app.human_edit_notices(&project_id).is_empty());
    }

    #[test]
    fn prepare_sky_agent_session_keeps_secret_incident_quarantined_without_failing_step() {
        use crate::sky_host::agent_session::custom_step_key;
        use crate::sky_host::app::sky_app;
        use ikore_contracts::custom_pipeline::{AgentSkyGrantV1, AgentSkyRole};

        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, branch, head) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        let app = sky_app(service.database_path());
        app.attach_persistence(service.clone());
        app.open_project_sky(&project_id, workspace.path()).unwrap();

        // First create an active incident on STAR_B (1st invalid edit), then introduce a secret
        // so `store.active_incident_constellations` includes the note and preservation into
        // `## Human notes` is blocked (`HE-R10`, `4-Q107`).
        let dec_path = workspace.path().join("observatory/billing/decisions.md");
        let original = fs::read_to_string(&dec_path).unwrap();
        let broken = original.replace(
            "Shipping surcharges are calculated after discounts.",
            "Unfinished draft surcharge rule without dot",
        );
        fs::write(&dec_path, &broken).unwrap();
        let mut embedder = FakeEmbedder { calls: 0 };
        let first_out = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert!(
            first_out
                .outcome
                .as_ref()
                .is_some_and(|o| o.quarantined_stars.contains(&StarId(STAR_B.to_owned())))
        );

        let secret = format!("{}_{}_{}", "sk", "live", "0".repeat(24));
        let secret_note = original.replace(
            "Shipping surcharges are calculated after discounts.",
            &format!("Leaked token {secret}."),
        );
        fs::write(&dec_path, &secret_note).unwrap();
        let secret_bytes = fs::read(&dec_path).unwrap();

        let proc_out = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert_eq!(
            proc_out.note_error.as_ref().map(|e| e.code),
            Some(ikore_sky::human_edits::HumanEditErrorCode::StarSecret),
            "secret edit must be refused with StarSecret"
        );

        // Session preparation must NOT fail, must NOT modify the file, and must NOT leak the secret.
        let _session = service
            .prepare_sky_agent_session(
                &project_id,
                workspace.path(),
                &custom_step_key("reconcile-secret", 0),
                &AgentSkyGrantV1::template(AgentSkyRole::Code),
                None,
            )
            .expect("secret preservation refusal must never fail the agent step");

        assert_eq!(
            fs::read(&dec_path).unwrap(),
            secret_bytes,
            "note containing a secret must remain untouched on disk"
        );
        let fresh = SkyApp::new_with(service.database_path(), None, false);
        let persisted = fresh
            .load_project_human_edit_store(&project_id, &branch, &head)
            .unwrap();
        assert_eq!(
            persisted.active_incident_constellations(&project_id),
            vec!["billing/decisions.md".to_owned()]
        );

        // STAR_B stays quarantined and excluded from valid indexed rows.
        let handle = open_sky_index(app.index_dir(), &project_id).unwrap();
        let active = ikore_sky::index::active_generation_for_branch(&handle, &branch)
            .unwrap()
            .expect("active generation");
        let quarantined = ikore_sky::index::read_quarantined_stars(&handle, &active).unwrap();
        assert!(quarantined.iter().any(|row| row.id.0 == STAR_B));
        let rows = ikore_sky::index::read_generation_rows(&handle, &active).unwrap();
        assert!(!rows.stars.iter().any(|star| star.id.0 == STAR_B));

        // Notice is plain English and never contains the secret literal.
        let notices = app.human_edit_notices(&project_id);
        assert!(!notices.is_empty());
        assert!(
            notices
                .iter()
                .all(|n| !n.notification.persistent_red_banner)
        );
        assert!(
            notices
                .iter()
                .any(|n| n.notification.plain_english_summary.contains("Human notes"))
        );
        assert!(
            notices
                .iter()
                .all(|n| !n.notification.plain_english_summary.contains(&secret))
        );
    }

    /// 5-Q12 (3): auto-revert persistent red banners survive app restarts in `V86`
    /// `sky_persistent_red_banners` until explicitly dismissed, while non-persistent notices stay
    /// in memory only.
    #[test]
    fn persistent_red_banner_survives_restart_until_dismissed_while_other_notices_stay_in_memory() {
        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, _branch, _head) =
            seed_git_observatory_project(&git, workspace.path(), &service);
        let mut embedder = FakeEmbedder { calls: 0 };

        // Observe the valid baseline so last-valid snapshots are recorded.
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

        let note_path = workspace.path().join("observatory/billing/decisions.md");
        let original = fs::read_to_string(&note_path).unwrap();

        // 1st invalid edit -> non-persistent actionable notice (memory only).
        let broken_1 = original.replace(
            "Shipping surcharges are calculated after discounts.",
            "Shipping surcharges without terminal punctuation",
        );
        fs::write(&note_path, &broken_1).unwrap();
        let first = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert!(
            first
                .notice
                .as_ref()
                .is_some_and(|n| !n.notification.persistent_red_banner),
            "first failure must produce a non-persistent notice"
        );

        // Restart before 2nd failure: non-persistent notice must NOT survive in DB.
        let app_after_first = SkyApp::new_with(service.database_path(), None, false);
        assert!(
            app_after_first.human_edit_notices(&project_id).is_empty(),
            "non-persistent notices remain in memory only"
        );

        // 2nd distinct invalid edit -> auto-revert with persistent red banner stored in V86.
        let broken_2 = original.replace(
            "Shipping surcharges are calculated after discounts.",
            "Another unfinished shipping surcharge note",
        );
        fs::write(&note_path, &broken_2).unwrap();
        let second = app_after_first
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        let banner = second
            .notice
            .expect("second failure auto-revert must emit persistent red banner");
        assert!(banner.notification.persistent_red_banner);
        assert!(
            banner.notice_id < super::EPHEMERAL_NOTICE_ID_OFFSET,
            "persistent red banner must carry a durable SQLite banner_id"
        );

        // Restart #1 (fresh SkyApp over the same ikore.db): the red banner MUST return.
        let restarted_1 = SkyApp::new_with(service.database_path(), None, false);
        let restored = restarted_1.human_edit_notices(&project_id);
        assert_eq!(restored.len(), 1);
        assert!(restored[0].notification.persistent_red_banner);
        assert_eq!(restored[0].notice_id, banner.notice_id);
        assert_eq!(
            restored[0].notification.constellation_path,
            "billing/decisions.md"
        );

        // Dismiss the red banner, then restart #2: it must NOT return.
        assert!(restarted_1.dismiss_human_edit_notice(&project_id, banner.notice_id));
        assert!(restarted_1.human_edit_notices(&project_id).is_empty());

        let restarted_2 = SkyApp::new_with(service.database_path(), None, false);
        assert!(
            restarted_2.human_edit_notices(&project_id).is_empty(),
            "dismissed red banner must stay dismissed across restart"
        );
        drop((data, workspace, service));
    }

    /// 5-Q12 (4): active human-edit incidents migrate across `HEAD` changes when the Constellation
    /// file itself did not change (so 1st failure -> commit in another file -> 2nd failure
    /// auto-reverts with a persistent red banner), and reset to 0 when the Constellation changed.
    #[test]
    fn active_human_edit_incident_migrates_across_head_change_for_unchanged_note_and_resets_when_changed()
     {
        struct NoopWatchers;
        impl ikore_sky::git_branch::WatcherControl for NoopWatchers {
            fn pause_watchers(&mut self) {}
            fn resume_watchers(&mut self) {}
        }
        struct NoopNotifier;
        impl ikore_sky::git_branch::BranchNotifier for NoopNotifier {
            fn notify(&mut self, _message: &str) {}
        }

        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, branch, head_1) =
            seed_git_observatory_project(&git, workspace.path(), &service);
        let mut embedder = FakeEmbedder { calls: 0 };

        // Baseline observation so last-valid snapshots are seeded for H1.
        app.record_host_note_hash(&project_id, workspace.path(), "billing/decisions.md");
        let _ = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();

        let note_path = workspace.path().join("observatory/billing/decisions.md");
        let original = fs::read_to_string(&note_path).unwrap();

        // --- Part 1: 1st invalid edit -> commit in ANOTHER file -> 2nd invalid edit auto-reverts ---
        let broken_1 = original.replace(
            "Shipping surcharges are calculated after discounts.",
            "Shipping surcharges without terminal punctuation",
        );
        fs::write(&note_path, &broken_1).unwrap();
        let first = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert!(
            first
                .notice
                .as_ref()
                .is_some_and(|n| !n.notification.persistent_red_banner),
            "first invalid edit must emit a non-persistent actionable notice"
        );

        // Commit an unrelated source file; observatory/billing/decisions.md stays untouched in Git.
        fs::create_dir_all(workspace.path().join("src")).unwrap();
        fs::write(
            workspace.path().join("src/unrelated.rs"),
            "pub fn ok() {}\n",
        )
        .unwrap();
        run_git(&git, workspace.path(), &["add", "src/unrelated.rs"]);
        run_git(
            &git,
            workspace.path(),
            &["commit", "-m", "unrelated source commit"],
        );
        let head_2 = read_head_oid(&git, workspace.path()).unwrap();
        assert_ne!(head_1, head_2);

        // Reconcile the HEAD change via the host reconciliation path.
        let mut watchers = NoopWatchers;
        let mut notifier = NoopNotifier;
        let _ = app
            .reconcile_external_head_change_with_runner(
                &project_id,
                workspace.path(),
                &branch,
                &head_1,
                &mut watchers,
                &mut notifier,
                &git,
            )
            .unwrap();

        // 2nd distinct invalid edit on the same Star at H2 must auto-revert with a red banner.
        let broken_2 = original.replace(
            "Shipping surcharges are calculated after discounts.",
            "Another unfinished shipping surcharge note",
        );
        fs::write(&note_path, &broken_2).unwrap();
        let second = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        let red_banner = second
            .notice
            .expect("second invalid edit after unrelated commit must auto-revert with red banner");
        assert!(red_banner.notification.persistent_red_banner);
        assert!(
            fs::read_to_string(&note_path)
                .unwrap()
                .contains("## Human notes"),
            "auto-revert must preserve the human draft in Human notes"
        );
        assert!(app.dismiss_human_edit_notice(&project_id, red_banner.notice_id));

        // --- Part 2: 1st invalid edit -> commit changing the Constellation itself -> resets to 0 ---
        // Restore clean baseline at H2 and start a fresh 1st failure on STAR_A.
        fs::write(&note_path, &original).unwrap();
        let broken_a1 = original.replace(
            "Billing stores monetary amounts as integer minor units.",
            "Billing stores monetary amounts without a period",
        );
        fs::write(&note_path, &broken_a1).unwrap();
        let a_first = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        assert!(
            a_first
                .notice
                .as_ref()
                .is_some_and(|n| !n.notification.persistent_red_banner)
        );

        // Commit a valid update directly to observatory/billing/decisions.md (H2 -> H3).
        let updated_committed = original.replace(
            "Consistent totals.",
            "Consistent totals across all invoices.",
        );
        fs::write(&note_path, &updated_committed).unwrap();
        run_git(
            &git,
            workspace.path(),
            &["add", "observatory/billing/decisions.md"],
        );
        run_git(
            &git,
            workspace.path(),
            &["commit", "-m", "update billing decisions constellation"],
        );
        let head_3 = read_head_oid(&git, workspace.path()).unwrap();
        assert_ne!(head_2, head_3);

        let _ = app
            .reconcile_external_head_change_with_runner(
                &project_id,
                workspace.path(),
                &branch,
                &head_2,
                &mut watchers,
                &mut notifier,
                &git,
            )
            .unwrap();

        // Next invalid edit on STAR_A at H3 must be treated as failure #1 (NOT auto-revert).
        let broken_a2 = updated_committed.replace(
            "Billing stores monetary amounts as integer minor units.",
            "Billing stores amounts missing punctuation after commit",
        );
        fs::write(&note_path, &broken_a2).unwrap();
        let after_changed_commit = app
            .process_observed_human_edit_with_embedder(
                &project_id,
                workspace.path(),
                "billing/decisions.md",
                &mut embedder,
            )
            .unwrap();
        let notice = after_changed_commit
            .notice
            .expect("invalid edit after constellation commit must emit non-persistent notice");
        assert!(
            !notice.notification.persistent_red_banner,
            "counter must reset to 0 when the Constellation file itself changed in the commit"
        );
    }

    #[test]
    fn open_project_cleans_orphaned_staging_temps_and_watcher_ignores_them_in_git_repo() {
        use crate::sky_host::app::sky_app;
        use crate::sky_host::human_edit_watcher::constellation_relative_from_abs;

        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let git = CoreGitRunner::from_system_path().unwrap();
        let (project_id, branch, head) =
            seed_git_observatory_project(&git, workspace.path(), &service);

        let obs = workspace.path().join("observatory");
        let billing_dir = obs.join("billing");
        let stars_dir = obs.join(".sky").join("stars");
        let recovery_dir = obs.join(".sky").join("recovery");
        fs::create_dir_all(&recovery_dir).unwrap();
        fs::write(recovery_dir.join(".gitignore"), "*\n").unwrap();

        let run_git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(workspace.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        assert_eq!(
            run_git(&["status", "--porcelain", "observatory/"]).trim(),
            ""
        );

        // Plant orphaned pre-stage files left by a simulated hard crash (`5-Q24`).
        let orphan_note_tmp = billing_dir.join(".sky-tmp-01JDXK3M9Q7Z4V8B2N6C5T1R0C");
        let orphan_star_tmp = stars_dir.join(".sky-tmp-01JDXK3M9Q7Z4V8B2N6C5T1R0D");
        let orphan_stage = recovery_dir.join(".sky-stage-01JDXK3M9Q7Z4V8B2N6C5T1R0E");
        fs::write(&orphan_note_tmp, b"partial staged note").unwrap();
        fs::write(&orphan_star_tmp, b"partial staged star meta").unwrap();
        fs::write(&orphan_stage, b"{\"state\":\"preparing\"}").unwrap();

        // Human-edit watcher filters must explicitly ignore these filenames without opening incidents.
        assert!(constellation_relative_from_abs(workspace.path(), &orphan_note_tmp).is_none());
        assert!(constellation_relative_from_abs(workspace.path(), &orphan_stage).is_none());
        let app = sky_app(service.database_path());
        app.attach_persistence(service.clone());
        assert!(
            app.record_observatory_file_change(
                &project_id,
                workspace.path(),
                "billing/.sky-tmp-01JDXK3M9Q7Z4V8B2N6C5T1R0C",
            )
            .is_empty()
        );
        assert!(
            app.record_observatory_file_change(
                &project_id,
                workspace.path(),
                ".sky/recovery/.sky-stage-01JDXK3M9Q7Z4V8B2N6C5T1R0E",
            )
            .is_empty()
        );

        // Reopen the project (`open_project` runs step-1 startup recovery synchronously).
        service
            .open_project(crate::persistence_service::OpenProjectRequest {
                project_id: project_id.clone(),
            })
            .unwrap();

        assert!(
            !orphan_note_tmp.exists(),
            "orphan note temp must be deleted"
        );
        assert!(
            !orphan_star_tmp.exists(),
            "orphan star temp must be deleted"
        );
        assert!(
            !orphan_stage.exists(),
            "orphan staged journal must be deleted"
        );
        assert!(!workspace.path().join(".gitignore").exists());
        assert!(!obs.join(".gitignore").exists());
        assert_eq!(
            run_git(&["status", "--porcelain", "observatory/"]).trim(),
            "",
            "git status --porcelain observatory/ must be clean after reopen"
        );
        let fresh = SkyApp::new_with(service.database_path(), None, false);
        let loaded_store = fresh
            .load_project_human_edit_store(&project_id, &branch, &head)
            .unwrap();
        assert!(
            loaded_store
                .active_incident_constellations(&project_id)
                .is_empty(),
            "orphaned staging temps must not create any human-edit incident"
        );
        assert!(
            app.human_edit_notices(&project_id).is_empty(),
            "orphaned staging temps must not emit human-edit notices"
        );
        assert!(app.wait_for_project_indexing(&project_id, std::time::Duration::from_secs(30)));
        assert!(crate::sky_host::app::shutdown_sky_app(
            service.database_path()
        ));
        assert_eq!(
            (
                app.is_project_indexing(&project_id),
                app.is_head_watcher_active(&project_id),
                app.is_human_edit_watcher_active(&project_id),
                app.is_head_worker_running(),
                app.is_human_edit_worker_running(),
                crate::sky_host::app::existing_sky_app(service.database_path()).is_some(),
            ),
            (false, false, false, false, false, false),
            "indexing, watchers, worker threads and Sky registry must be idle before checkout removal"
        );
    }
}
