//! The Sky runtime of one Ikore database: tool host, Ollama provider, exact token counter, the
//! `E8` writer, and the Companion's reading of the Sky (`1b-Q2`, `ST-R09`, `4-Q57`).
//!
//! Projects attach on first use: the host opens `sky/<project_id>.sqlite`, rebuilds it from the
//! Observatory, and repairs the embeddings in the background, so a search right after the first
//! attach may still degrade to lexical results (`SS-R13`). Watching HEAD and reindexing on
//! change belong to slice `4g`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::persistence_service::{PersistenceService, PersistenceServiceError};
use ikore_contracts::custom_pipeline::{AgentSkyGrantV1, AgentSkySearchType};
use ikore_contracts::exchange::{ExchangeItemV1, ExchangeKind, Producer, ToolProducer};
use ikore_sky::events::{SkyEventCause, SkyEventCauseKind};
use ikore_sky::index::{
    EmbeddingProvider, GenerationEvents, GenerationIdentity, IndexError, IndexErrorCode,
    SkyIndexHandle, WordPieceTokenCounter, active_branch_generations, derive_generation_events,
    open_sky_index, pinned_embedding_model, prune_retired_generations, rebuild_index_with_cause,
    reconcile_pending_embeddings, sky_index_artifact_paths,
};
use ikore_sky::observatory::{BootstrapFeatureInput, bootstrap_feature_constellation};
use ikore_sky::search::{
    DegradedReason, HostSearchContext, InitialFeaturePackage, QueryEmbeddings, QueryResultGroup,
    SearchAblations, SearchBudget, SearchInputs, SearchRequest, SearchResponse,
    build_initial_feature_package, execute_search, project_initial_feature_stars,
    search_degraded_lexical,
};
use ikore_sky::tools::{
    ExecutionId, ExecutorSkyPolicy, SearchToolRequest, SkyCapability, SkyToolHost,
    StagePublicationReport, StepRegistration, TOOL_READ_STAR, TOOL_SEARCH, ToolErrorCode,
    ToolErrorEnvelope, default_companion_sky_policy, dispatch_api_tool_call,
    publish_prepared_stage,
};
#[cfg(test)]
use rusqlite::Connection;
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::listener::SkyTransportHost;
use super::ollama::{OLLAMA_BASE_URL, OllamaEmbeddingProvider};
use super::writer::{SkyAuditWriter, WriterSettings};

/// Companion tool names; they call `search` and `read_star` of the Sky core.
pub const COMPANION_SKY_SEARCH: &str = "sky_search";
pub const COMPANION_SKY_READ_STAR: &str = "sky_read_star";

/// The Sky of one database.
pub struct SkyApp {
    db_path: PathBuf,
    index_dir: PathBuf,
    transport: Arc<SkyTransportHost>,
    writer: Arc<SkyAuditWriter>,
    attached: Mutex<BTreeSet<String>>,
    /// Per-project mutex serializing index rebuild/attach operations so rebuilding one project
    /// never stalls another (`5-Q12` (5)).
    attach_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Projects whose asynchronous project-open rebuild is currently running (`5-Q12` (5)).
    indexing_projects: Mutex<BTreeSet<String>>,
    indexing_done: Condvar,
    branch_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Per-project mutex serializing every load -> seed -> mutate -> save of `HumanEditStore` (`4-Q109`).
    human_edit_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Per-project monotonic revision counter polled via lightweight `sky_notices` (`4-Q112`).
    revisions: Mutex<HashMap<String, u64>>,
    branch_switch_active: Mutex<HashMap<String, usize>>,
    paused_watcher_paths: Mutex<HashMap<String, Vec<String>>>,
    app_commit_markers: Mutex<HashMap<(String, String), BTreeSet<String>>>,
    app_acknowledged_heads: Mutex<HashMap<(String, String), String>>,
    human_edits: Mutex<HashMap<(String, String, String), ikore_sky::human_edits::HumanEditStore>>,
    persistence: Mutex<Option<PersistenceService>>,
    git_runner: OnceLock<Result<super::git_runner::CoreGitRunner, String>>,
    head_watcher_runtime: Arc<super::head_watcher::HeadWatcherRuntime>,
    human_edit_watcher_runtime: Arc<super::human_edit_watcher::HumanEditWatcherRuntime>,
    shutting_down: AtomicBool,
    open_rebuild_workers: Mutex<Vec<JoinHandle<()>>>,
    background_embeddings: bool,
    #[cfg(windows)]
    listener: Mutex<Option<super::listener::SkyListener>>,
}

pub(crate) struct PipelineSkyBinding {
    pub transport: super::listener::StepBinding,
    pub source: ikore_sky::search::SearchSource,
    pub binding: Arc<ikore_sky::tools::ProjectBinding>,
}

/// RAII guard marking a project's branch switch / HEAD reconciliation active while held, and
/// waking queued execution engines when dropped (`4-Q93`).
pub(crate) struct BranchSwitchSignalGuard<'a> {
    app: &'a SkyApp,
    project_id: String,
}

impl Drop for BranchSwitchSignalGuard<'_> {
    fn drop(&mut self) {
        let released = {
            let mut active = self
                .app
                .branch_switch_active
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match active.get_mut(&self.project_id) {
                Some(count) if *count > 1 => {
                    *count -= 1;
                    false
                }
                Some(_) => {
                    active.remove(&self.project_id);
                    true
                }
                None => false,
            }
        };
        if released && let Some(service) = self.app.attached_persistence() {
            service.wake_scheduler();
        }
    }
}

impl Drop for SkyApp {
    fn drop(&mut self) {
        self.shutting_down.store(true, Ordering::Release);
        self.head_watcher_runtime.shutdown();
        self.human_edit_watcher_runtime.shutdown();
        self.join_open_rebuild_workers();
    }
}

impl std::fmt::Debug for SkyApp {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SkyApp")
            .field("db_path", &self.db_path)
            .finish_non_exhaustive()
    }
}

/// The Sky of the database at `db_path`, created on first use.
fn sky_apps() -> &'static Mutex<HashMap<PathBuf, Arc<SkyApp>>> {
    static APPS: OnceLock<Mutex<HashMap<PathBuf, Arc<SkyApp>>>> = OnceLock::new();
    APPS.get_or_init(Mutex::default)
}

pub fn sky_app(db_path: &Path) -> Arc<SkyApp> {
    let mut apps = sky_apps().lock().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(apps.entry(db_path.to_path_buf()).or_insert_with(|| {
        let provider = OllamaEmbeddingProvider::new(OLLAMA_BASE_URL, pinned_embedding_model().tag)
            .ok()
            .map(|provider| Box::new(provider) as Box<dyn EmbeddingProvider + Send>);
        Arc::new(SkyApp::new_with(db_path, provider, true))
    }))
}

pub(crate) fn existing_sky_app(db_path: &Path) -> Option<Arc<SkyApp>> {
    sky_apps()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(db_path)
        .cloned()
}

/// Tests register an app without an embedding provider, so nothing reaches a model server.
#[cfg(test)]
pub(crate) fn install_sky_app_for_tests(db_path: &Path, app: Arc<SkyApp>) {
    sky_apps()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(db_path.to_path_buf(), app);
}

pub(crate) fn close_sky_app(db_path: &Path) -> Option<Arc<SkyApp>> {
    sky_apps()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(db_path)
}

/// Removes the Sky runtime for `db_path` from the process registry and synchronously stops
/// and joins its background watchers and asynchronous project-open rebuild workers.
pub(crate) fn shutdown_sky_app(db_path: &Path) -> bool {
    let Some(app) = close_sky_app(db_path) else {
        return false;
    };
    app.shutdown();
    drop(app);
    true
}

/// Restarts the host-owned Sky runtime for `db_path` by closing the previous instance and
/// creating a fresh one attached to `service` (`I40`, `N120`).
pub(crate) fn restart_sky_app(db_path: &Path, service: PersistenceService) -> Arc<SkyApp> {
    let _ = shutdown_sky_app(db_path);
    let fresh = sky_app(db_path);
    fresh.attach_persistence(service);
    fresh
}

impl PersistenceService {
    /// Resolves the Forge link for this pulsation, including completed and mixed-source batches.
    pub(crate) fn active_sky_feature(
        &self,
        project_id: &str,
        pulsation_id: Option<&str>,
    ) -> Result<Option<BootstrapFeatureInput>, PersistenceServiceError> {
        let Some(pulsation_id) = pulsation_id else {
            return Ok(None);
        };
        let db = self.connection()?;
        let belongs: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pulsations WHERE id=?1 AND project_id=?2)",
            params![pulsation_id, project_id],
            |row| row.get(0),
        )?;
        if !belongs {
            return Ok(None);
        }
        if let Some(manifest) = crate::feature_forge::pipeline::manifest(&db, pulsation_id)? {
            return Ok(match manifest.features.as_slice() {
                [feature] if feature.project_id == project_id => Some(BootstrapFeatureInput {
                    feature_id: feature.id.clone(),
                    source_title: feature.title.clone(),
                }),
                _ => None,
            });
        }
        let mut statement = db.prepare(
            "SELECT DISTINCT f.id, f.title FROM work_tasks t
             JOIN forge_features f ON f.id=t.feature_id AND f.project_id=t.project_id
             WHERE t.project_id=?1 AND (t.active_pulsation_id=?2 OR t.completed_pulsation_id=?2)
             LIMIT 2",
        )?;
        let features = statement
            .query_map(params![project_id, pulsation_id], |row| {
                Ok(BootstrapFeatureInput {
                    feature_id: row.get(0)?,
                    source_title: row.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(match features.as_slice() {
            [feature] => Some(feature.clone()),
            _ => None,
        })
    }

    pub(crate) fn record_sky_human_edit(
        &self,
        root: &Path,
        path: &str,
    ) -> Result<(), PersistenceServiceError> {
        let root = root.canonicalize()?;
        let db = self.connection()?;
        let mut projects =
            db.prepare("SELECT id, workspace_path FROM projects WHERE is_archived=0")?;
        let project = projects
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .filter_map(Result::ok)
            .find(|(_, path)| Path::new(path).canonicalize().ok().as_ref() == Some(&root));
        if let Some((project, _)) = project {
            let app = sky_app(self.database_path());
            app.attach_persistence(self.clone());
            let normalized = path.replace('\\', "/");
            if let Some(rel) = normalized.strip_prefix("observatory/")
                && !rel.starts_with(".sky/")
                && rel.ends_with(".md")
            {
                // 4-Q109: enqueue into the grace queue and wake the single watcher thread; never
                // validate inline on the editor save hook.
                let _ = app.record_observatory_file_change(&project, &root, rel);
            } else {
                app.reindex_after_human_edit(&project, &root, path)
                    .map_err(|error| PersistenceServiceError::Runtime(error.error.message))?;
            }
        }
        Ok(())
    }
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(root).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(super::mcp_bridge::CREATE_NO_WINDOW_FLAG);
    }
    let output = command.output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|text| !text.is_empty())
}

fn index_failure(error: IndexError) -> ToolErrorEnvelope {
    ToolErrorEnvelope::of(match error.code {
        IndexErrorCode::UnsupportedObservatoryFormat => ToolErrorCode::UnsupportedObservatoryFormat,
        _ => ToolErrorCode::IndexUnavailable,
    })
}

pub(crate) fn initial_package_prompt(package: &InitialFeaturePackage) -> String {
    let item = ExchangeItemV1::new(
        ExchangeKind::ToolResult,
        Producer::Tool(ToolProducer::SkyInitialFeaturePackage),
    );
    let body = serde_json::json!({
        "constellationId": package.constellation_id,
        "stars": package.stars,
        "budgetAfter": package.budget_after,
    })
    .to_string();
    crate::exchange::render::render_for_model(&item, "Sky — initial feature package", &body).text
}

/// Host-internal M6 pre-flight reader (`1b-Q4`, `4-Q120`): reads decision
/// Constellations and `kind: decision` Stars from the active generation of the
/// project's current branch without grants, budget debits, or search traces.
/// Returns `None` when the project has no Sky index or active generation on disk.
pub(crate) fn host_internal_read_decisions(
    db_path: &Path,
    project_id: &str,
    root: &Path,
    feature_id: Option<&str>,
) -> Option<Vec<ikore_sky::index::SkyDecisionUnit>> {
    let index_dir = db_path.parent()?.join("sky");
    let [index_file, ..] = sky_index_artifact_paths(&index_dir, project_id).ok()?;
    if !index_file.is_file() {
        return None;
    }
    let handle = open_sky_index(&index_dir, project_id).ok()?;
    let branch =
        git(root, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_else(|| "HEAD".to_owned());
    let generations = active_branch_generations(&handle).ok()?;
    let generation = generations
        .into_iter()
        .find(|candidate| candidate.branch_ref == branch)?;
    let feature_path = feature_id.map(ikore_sky::observatory::feature_constellation_relative_path);
    ikore_sky::index::read_host_internal_decisions(&handle, &generation, feature_path.as_deref())
        .ok()
}

impl SkyApp {
    /// A Sky over `db_path` with `provider` for queries; `background_embeddings` repairs the
    /// document embeddings through Ollama after each attach.
    pub fn new_with(
        db_path: &Path,
        provider: Option<Box<dyn EmbeddingProvider + Send>>,
        background_embeddings: bool,
    ) -> Self {
        let data_dir = db_path
            .parent()
            .map_or_else(PathBuf::new, Path::to_path_buf);
        let writer = Arc::new(
            SkyAuditWriter::start(db_path.to_path_buf(), WriterSettings::default())
                .expect("the Sky audit writer thread starts"),
        );
        let mut tools = SkyToolHost::new();
        if let Some(provider) = provider {
            tools.set_embedding_provider(provider);
        }
        tools.set_tool_use_sink(writer.clone());
        Self {
            db_path: db_path.to_path_buf(),
            index_dir: data_dir.join("sky"),
            transport: SkyTransportHost::new(Arc::new(tools)),
            writer,
            attached: Mutex::new(BTreeSet::new()),
            attach_locks: Mutex::new(HashMap::new()),
            indexing_projects: Mutex::new(BTreeSet::new()),
            indexing_done: Condvar::new(),
            branch_locks: Mutex::new(HashMap::new()),
            human_edit_locks: Mutex::new(HashMap::new()),
            revisions: Mutex::new(HashMap::new()),
            branch_switch_active: Mutex::new(HashMap::new()),
            paused_watcher_paths: Mutex::new(HashMap::new()),
            app_commit_markers: Mutex::new(HashMap::new()),
            app_acknowledged_heads: Mutex::new(HashMap::new()),
            human_edits: Mutex::new(HashMap::new()),
            persistence: Mutex::new(None),
            git_runner: OnceLock::new(),
            head_watcher_runtime: Arc::new(super::head_watcher::HeadWatcherRuntime::new()),
            human_edit_watcher_runtime: Arc::new(
                super::human_edit_watcher::HumanEditWatcherRuntime::new(),
            ),
            shutting_down: AtomicBool::new(false),
            open_rebuild_workers: Mutex::new(Vec::new()),
            background_embeddings,
            #[cfg(windows)]
            listener: Mutex::new(None),
        }
    }

    pub(crate) fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub(crate) fn index_dir(&self) -> &Path {
        &self.index_dir
    }

    /// Returns `true` once [`Self::shutdown`] has been requested.
    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    /// Stops and joins all Sky background workers (HEAD watcher, human-edit watcher, and
    /// asynchronous project-open rebuild threads) before releasing the attached persistence
    /// handle and shutting down the audit writer.
    pub fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        self.head_watcher_runtime.shutdown();
        self.human_edit_watcher_runtime.shutdown();
        self.join_open_rebuild_workers();
        *self
            .persistence
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        self.writer.shutdown();
    }

    fn join_open_rebuild_workers(&self) {
        let handles = std::mem::take(
            &mut *self
                .open_rebuild_workers
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let current = std::thread::current().id();
        for handle in handles {
            if handle.thread().id() != current {
                let _ = handle.join();
            }
        }
    }

    /// Attaches the owning [`PersistenceService`] so branch reconciliation, pause requests
    /// (`4-Q91`), scheduler wakeups (`4-Q93`), and live HEAD watching (`4-Q94`) invoke the
    /// execution engines directly without mutating execution rows from `sky_host`.
    pub fn attach_persistence(&self, service: PersistenceService) {
        *self
            .persistence
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(service);
    }

    pub(crate) fn attached_persistence(&self) -> Option<PersistenceService> {
        self.persistence
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Returns the current per-project monotonic revision counter (`4-Q112`).
    pub(crate) fn project_revision(&self, project_id: &str) -> u64 {
        self.revisions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(project_id)
            .copied()
            .unwrap_or(0)
    }

    /// Increments and returns the per-project monotonic revision counter (`4-Q112`).
    pub(crate) fn bump_project_revision(&self, project_id: &str) -> u64 {
        let mut map = self
            .revisions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let entry = map.entry(project_id.to_owned()).or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    }

    /// Exclusive per-project guard serializing index rebuild/attach (`5-Q12` (5)).
    fn project_attach_lock(&self, project_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .attach_locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            locks
                .entry(project_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// True while an asynchronous project-open Observatory rebuild is in progress (`5-Q12` (5)).
    pub fn is_project_indexing(&self, project_id: &str) -> bool {
        self.indexing_projects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(project_id)
    }

    /// Marks or clears `project_id`'s asynchronous project-open indexing state and bumps the
    /// project's UI revision counter so polling reflects `"Sky: indexing"` immediately (`5-Q12` (5)).
    pub fn set_project_indexing(&self, project_id: &str, indexing: bool) -> bool {
        let changed = {
            let mut set = self
                .indexing_projects
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if indexing {
                set.insert(project_id.to_owned())
            } else {
                let removed = set.remove(project_id);
                self.indexing_done.notify_all();
                removed
            }
        };
        if changed {
            self.bump_project_revision(project_id);
        }
        changed
    }

    /// Waits up to `timeout` for any in-flight asynchronous project-open rebuild on `project_id`
    /// to finish. Returns `true` when idle, `false` on timeout.
    pub fn wait_for_project_indexing(&self, project_id: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut set = self
            .indexing_projects
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while set.contains(project_id) {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            if remaining.is_zero() {
                return false;
            }
            let (guard, result) = self
                .indexing_done
                .wait_timeout(set, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            set = guard;
            if result.timed_out() && set.contains(project_id) {
                return false;
            }
        }
        true
    }

    /// Attaches an already-persisted SQLite active generation (if present on disk) without
    /// rebuilding, so degraded lexical search can answer immediately while an asynchronous
    /// project-open rebuild runs (`5-Q12` (5)).
    fn attach_existing_generation_if_present(
        &self,
        project_id: &str,
        workspace_root: &Path,
    ) -> bool {
        let Ok([sqlite_path, ..]) = sky_index_artifact_paths(&self.index_dir, project_id) else {
            return false;
        };
        if !sqlite_path.is_file() {
            return false;
        }
        let Ok(canonical_root) = workspace_root.canonicalize() else {
            return false;
        };
        let Ok(handle) = open_sky_index(&self.index_dir, project_id) else {
            return false;
        };
        let Some(generation) = handle.active_generation.clone() else {
            return false;
        };
        self.transport
            .tools()
            .attach_generation(
                project_id,
                canonical_root,
                handle,
                &generation,
                recent_pulsations(&self.db_path, project_id),
            )
            .is_ok()
    }

    /// Activates Sky on project open (`4-Q83`, `4-Q112`, `5-Q12` (5)).
    ///
    /// When the workspace has an `observatory/` directory, the Observatory rebuild runs
    /// asynchronously on a background worker while `"Sky: indexing"` is exposed to the UI and
    /// Companion searches fall back immediately to degraded lexical mode. Workspaces without an
    /// `observatory/` directory complete synchronously in sub-millisecond time without showing
    /// `"Sky: indexing"`.
    pub fn activate_project_on_open(self: &Arc<Self>, project_id: &str, workspace_root: &Path) {
        if self.is_shutting_down() {
            return;
        }
        // 4-Q83: run the 5-step crash/event recovery order synchronously BEFORE any async rebuild
        // or generation pruning can run.
        if let Err(error) = self.open_project_sky(project_id, workspace_root) {
            eprintln!("Sky project open recovery failed: {}", error.message);
        }
        if self.is_shutting_down() {
            return;
        }
        // Start lightweight HEAD and human-edit watchers synchronously on open (`4-Q94`, `4-Q97`)
        // so project open immediately observes Git and Observatory changes and background rebuild
        // completion can never resurrect a watcher stopped by `stop_head_watcher` / archive.
        if let Err(error) = self.start_head_watcher(project_id, workspace_root) {
            eprintln!("Sky Git HEAD watcher failed to start: {}", error.message);
        }
        self.start_human_edit_watcher(project_id, workspace_root);
        if !workspace_root.join("observatory").is_dir() {
            self.bump_project_revision(project_id);
            return;
        }

        if !self.set_project_indexing(project_id, true) {
            // An async open-rebuild is already running for this project.
            return;
        }
        let _ = self.attach_existing_generation_if_present(project_id, workspace_root);

        let mut workers = self
            .open_rebuild_workers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        workers.retain(|handle| !handle.is_finished());
        if self.is_shutting_down() {
            drop(workers);
            self.set_project_indexing(project_id, false);
            return;
        }

        let app = Arc::clone(self);
        let project = project_id.to_owned();
        let workspace = workspace_root.to_path_buf();
        let spawn = std::thread::Builder::new()
            .name(format!("sky-open-rebuild-{project}"))
            .spawn(move || {
                struct IndexingResetGuard {
                    app: Arc<SkyApp>,
                    project: String,
                }
                impl Drop for IndexingResetGuard {
                    fn drop(&mut self) {
                        self.app.set_project_indexing(&self.project, false);
                    }
                }
                let _reset = IndexingResetGuard {
                    app: Arc::clone(&app),
                    project: project.clone(),
                };
                if app.is_shutting_down() {
                    return;
                }
                if workspace.join("observatory").is_dir()
                    && app.ensure_project(&project, &workspace).is_err()
                    && !app.is_shutting_down()
                    && workspace.join("observatory").is_dir()
                {
                    let (branch_ref, head_oid, _) =
                        super::human_edit_watcher::current_checkout_identity(&app, &workspace);
                    if !app.is_shutting_down() {
                        app.rebuild_index_after_human_edit(
                            &project,
                            &workspace,
                            &branch_ref,
                            &head_oid,
                            "",
                        );
                    }
                }
                if !app.is_shutting_down() {
                    app.bump_project_revision(&project);
                }
            });
        match spawn {
            Ok(handle) => workers.push(handle),
            Err(_) => {
                drop(workers);
                self.set_project_indexing(project_id, false);
            }
        }
    }

    /// Exclusive per-project guard serializing branch switches and HEAD reconciliation (`BS-R04`).
    pub(crate) fn project_branch_lock(&self, project_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .branch_locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            locks
                .entry(project_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// Exclusive per-project guard serializing every `HumanEditStore` load -> seed -> mutate ->
    /// save operation (`4-Q109`). Lock order: `project_branch_lock` (outer) ->
    /// `project_human_edit_lock` (inner) -> watcher runtime state (leaf).
    pub(crate) fn project_human_edit_lock(&self, project_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .human_edit_locks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            locks
                .entry(project_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    /// Marks `project_id` as undergoing a branch switch or external HEAD reconciliation so
    /// execution engines do not claim new writing jobs or steps until the guard drops (`4-Q93`).
    pub(crate) fn enter_branch_switch_guard(
        &self,
        project_id: &str,
    ) -> BranchSwitchSignalGuard<'_> {
        let mut active = self
            .branch_switch_active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *active.entry(project_id.to_owned()).or_insert(0) += 1;
        drop(active);
        BranchSwitchSignalGuard {
            app: self,
            project_id: project_id.to_owned(),
        }
    }

    /// Returns `true` while a branch switch or external HEAD reconciliation holds
    /// `project_branch_lock` for `project_id` (`4-Q93`).
    pub(crate) fn is_branch_switch_active(&self, project_id: &str) -> bool {
        self.branch_switch_active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(project_id)
            .copied()
            .unwrap_or(0)
            > 0
    }

    /// Snapshots all project IDs with an active branch switch so background watcher loops can
    /// release `Arc<SkyApp>` before acquiring their own mutex or blocking on a condvar.
    pub(crate) fn active_branch_switch_projects(&self) -> BTreeSet<String> {
        self.branch_switch_active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(project_id, _)| project_id.clone())
            .collect()
    }

    /// Resolves `git` and initializes `SecretRedactor` once per `SkyApp` and reuses the same
    /// [`CoreGitRunner`] across branch switches, step consistency checks, conflicts, and project
    /// opening (`4-Q95`).
    pub(crate) fn shared_git_runner(
        &self,
    ) -> Result<&super::git_runner::CoreGitRunner, ikore_sky::git_branch::BranchSwitchError> {
        let cached = self.git_runner.get_or_init(|| {
            super::git_runner::CoreGitRunner::from_system_path().map_err(|error| error.message)
        });
        cached
            .as_ref()
            .map_err(|message| ikore_sky::git_branch::BranchSwitchError {
                code: ikore_sky::git_branch::BranchSwitchErrorCode::SwitchFailed,
                message: message.clone(),
            })
    }

    /// Records a relative path observed while watchers were paused during a switch (`BS-R04`, `4-Q82`).
    pub fn record_paused_watcher_path(&self, project_id: &str, relative_path: &str) {
        let mut map = self
            .paused_watcher_paths
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.entry(project_id.to_owned())
            .or_default()
            .push(relative_path.to_owned());
    }

    pub(crate) fn drain_paused_watcher_paths(&self, project_id: &str) -> Vec<String> {
        let mut map = self
            .paused_watcher_paths
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.remove(project_id).unwrap_or_default()
    }

    pub(crate) fn record_app_commit_marker(
        &self,
        project_id: &str,
        branch_ref: &str,
        head_oid: &str,
    ) {
        let mut map = self
            .app_commit_markers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        map.entry((project_id.to_owned(), branch_ref.to_owned()))
            .or_default()
            .insert(head_oid.to_owned());
    }

    pub(crate) fn consume_app_commit_marker(
        &self,
        project_id: &str,
        branch_ref: &str,
        head_oid: &str,
    ) -> bool {
        let mut map = self
            .app_commit_markers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = (project_id.to_owned(), branch_ref.to_owned());
        let Some(oids) = map.get_mut(&key) else {
            return false;
        };
        let found = oids.remove(head_oid);
        if oids.is_empty() {
            map.remove(&key);
        }
        found
    }

    pub(crate) fn acknowledge_app_commit_head(
        &self,
        project_id: &str,
        branch_ref: &str,
        head_oid: &str,
    ) {
        self.app_acknowledged_heads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(
                (project_id.to_owned(), branch_ref.to_owned()),
                head_oid.to_owned(),
            );
    }

    pub(crate) fn is_acknowledged_app_commit(
        &self,
        project_id: &str,
        branch_ref: &str,
        head_oid: &str,
    ) -> bool {
        let marked = self
            .app_commit_markers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(project_id.to_owned(), branch_ref.to_owned()))
            .is_some_and(|oids| oids.contains(head_oid));
        if marked {
            return true;
        }
        self.app_acknowledged_heads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(project_id.to_owned(), branch_ref.to_owned()))
            .is_some_and(|oid| oid == head_oid)
    }

    pub(crate) fn head_watcher_runtime(&self) -> &Arc<super::head_watcher::HeadWatcherRuntime> {
        &self.head_watcher_runtime
    }

    pub(crate) fn human_edit_watcher_runtime(
        &self,
    ) -> &Arc<super::human_edit_watcher::HumanEditWatcherRuntime> {
        &self.human_edit_watcher_runtime
    }

    pub(crate) fn human_edits_map(
        &self,
    ) -> std::sync::MutexGuard<
        '_,
        HashMap<(String, String, String), ikore_sky::human_edits::HumanEditStore>,
    > {
        self.human_edits
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn attach_synced_generation(
        &self,
        project_id: &str,
        workspace_root: PathBuf,
        handle: SkyIndexHandle,
        generation: &GenerationIdentity,
    ) -> Result<(), ToolErrorEnvelope> {
        self.transport.tools().attach_generation(
            project_id,
            workspace_root,
            handle,
            generation,
            recent_pulsations(&self.db_path, project_id),
        )?;
        self.attached
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(project_id.to_owned());
        self.bump_project_revision(project_id);
        Ok(())
    }

    pub(crate) fn emit_generation_events(
        &self,
        handle: &SkyIndexHandle,
        generation: &GenerationIdentity,
    ) -> Result<(), ToolErrorEnvelope> {
        self.write_generation_events(handle, generation)
    }

    pub fn transport(&self) -> &Arc<SkyTransportHost> {
        &self.transport
    }

    pub fn writer(&self) -> &Arc<SkyAuditWriter> {
        &self.writer
    }

    /// Restarts the host-owned Sky MCP named-pipe listener on Windows (`I40`, `N120`).
    /// Returns `Ok(true)` when restarted, `Ok(false)` on platforms without the named-pipe listener.
    pub fn restart_listener(&self) -> std::io::Result<bool> {
        #[cfg(windows)]
        {
            let mut listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
            let old = listener.take();
            drop(old);
            if tokio::runtime::Handle::try_current().is_ok() {
                *listener = Some(super::listener::SkyListener::start(
                    Arc::clone(&self.transport),
                    super::listener::default_listener_limits(),
                )?);
            }
            Ok(true)
        }
        #[cfg(not(windows))]
        {
            Ok(false)
        }
    }

    #[cfg(windows)]
    pub(crate) fn sky_mcp_injection(
        &self,
        bridge_binary: PathBuf,
        token: &super::runtime::IssuedExecutionToken,
        policy: &ExecutorSkyPolicy,
    ) -> std::io::Result<crate::terminals::sky_mcp::SkyMcpInjection> {
        let mut listener = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
        if listener
            .as_ref()
            .is_none_or(|listener| !listener.is_running())
        {
            *listener = Some(super::listener::SkyListener::start(
                Arc::clone(&self.transport),
                super::listener::default_listener_limits(),
            )?);
        }
        let listener = listener.as_ref().expect("initialized Sky listener");
        Ok(crate::terminals::sky_mcp::SkyMcpInjection {
            bridge_binary,
            pipe_name: listener.pipe_name().to_owned(),
            token: token.plaintext_token.clone(),
            announced_tools: ikore_sky::tools::announced_sky_tools(policy)
                .into_iter()
                .chain(
                    self.transport
                        .toolbox
                        .list(&token.execution_id)
                        .into_iter()
                        .filter_map(|tool| tool["name"].as_str().map(str::to_owned)),
                )
                .collect(),
        })
    }

    pub(crate) fn prepare_pipeline_context(
        &self,
        project_id: &str,
        root: &Path,
        execution: &ExecutionId,
        grant: &AgentSkyGrantV1,
        feature: Option<&BootstrapFeatureInput>,
    ) -> Result<PipelineSkyBinding, ToolErrorEnvelope> {
        let can_bootstrap = grant.search_types.contains(&AgentSkySearchType::Feature)
            || !grant.propose_star_kinds.is_empty()
            || !grant.delete_star_kinds.is_empty()
            || !grant.structure_types.is_empty();
        let feature = if let Some(feature) = feature.filter(|_| can_bootstrap) {
            let note = bootstrap_feature_constellation(root, feature)
                .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
            let source = crate::orchestration::mandate::guard::WriteSource::SkyPublication;
            if note.created {
                self.reindex_sky_publication(project_id, root, source, &[note.relative_path])?;
            }
            Some(note.id)
        } else {
            None
        };
        self.ensure_project(project_id, root)?;
        self.ensure_head_consistent_for_step(project_id, root)?;
        let binding = self.transport.tools().binding(project_id)?;
        let source = binding.source();
        let generation = source.snapshot().generation();
        let context = HostSearchContext {
            project_id: project_id.to_owned(),
            branch_ref: generation.branch_ref.clone(),
            head_oid: generation.head_oid.clone(),
            execution_id: execution.0.clone(),
            active_feature_constellation: feature,
            required_context_paths: Vec::new(),
            active_stage_role: grant
                .stage
                .as_ref()
                .and_then(|stage| stage.role)
                .map(|role| role.as_str().to_owned()),
            stage_allowed_kinds: grant.stage.as_ref().map(|stage| {
                stage
                    .kinds
                    .iter()
                    .copied()
                    .map(super::agent_policy::star_kind)
                    .collect()
            }),
        };
        let policy = super::agent_policy::effective_sky_policy(Some(grant), &context);
        Ok(PipelineSkyBinding {
            transport: super::listener::StepBinding { context, policy },
            source,
            binding,
        })
    }

    pub(crate) fn initial_feature_package(
        &self,
        step: &PipelineSkyBinding,
    ) -> Result<Option<InitialFeaturePackage>, ToolErrorEnvelope> {
        let Some(feature) = step.transport.context.active_feature_constellation.as_ref() else {
            return Ok(None);
        };
        let tools = self.transport.tools();
        let config = tools.search_config();
        let ids = ikore_sky::index::feature_star_ids_in_document_order(
            step.binding.handle(),
            step.source.snapshot().generation(),
            feature,
            config.initial_feature_stars,
        )
        .map_err(index_failure)?;
        let stars =
            project_initial_feature_stars(&step.transport.context, config, &step.source, &ids);
        let budget = tools
            .states()
            .budget(
                &ExecutionId(step.transport.context.execution_id.clone()),
                step.transport.policy.query_limit,
            )
            .unwrap_or(ikore_sky::search::SearchBudget {
                used: 0,
                limit: step.transport.policy.query_limit,
            });
        let package =
            build_initial_feature_package(&step.transport.context, &stars, &budget, config);
        eprintln!(
            "Sky initial feature package: {} Stars, IDs: {:?}",
            package.stars.len(),
            package
                .stars
                .iter()
                .map(|star| &star.id)
                .collect::<Vec<_>>(),
        );
        Ok(Some(package))
    }

    pub(crate) fn open_pipeline_step(
        &self,
        step: &PipelineSkyBinding,
        pulse: Option<&str>,
    ) -> Result<super::runtime::IssuedExecutionToken, ToolErrorEnvelope> {
        let context = &step.transport.context;
        let policy = &step.transport.policy;
        let execution = ExecutionId(context.execution_id.clone());
        let states = self.transport.tools().states();
        let mut registration = StepRegistration::own_project(
            execution.clone(),
            &context.project_id,
            policy.query_limit,
            policy.proposal_limit,
        );
        registration.pulse_id = pulse.map(str::to_owned);
        let generation_seq = step.source.snapshot().generation().seq;
        if states.project_of(&execution).is_ok() {
            let token = self
                .transport
                .open_step(registration, step.transport.clone())?;
            self.transport
                .pin_step_generation(&execution, &context.project_id, generation_seq);
            return Ok(token);
        }
        let db = ikore_terminal::history::open(&self.db_path)
            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
        let pending = super::step_state::recover_step_after_crash(&db, &execution)
            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
        if let Some(mut saved) = pending {
            if saved.project_id != context.project_id {
                return Err(ToolErrorEnvelope::of(ToolErrorCode::InvalidExecution));
            }
            saved.query_limit = policy.query_limit;
            saved.proposal_limit = policy.proposal_limit;
            let token = self.transport.resume_step(saved, step.transport.clone());
            self.transport
                .pin_step_generation(&execution, &context.project_id, generation_seq);
            return Ok(token);
        }
        let durable = super::step_state::step_debits(&db, &execution, &context.project_id)
            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
        let token = self
            .transport
            .open_step(registration, step.transport.clone())?;
        if durable == 0 {
            self.transport
                .pin_step_generation(&execution, &context.project_id, generation_seq);
            return Ok(token);
        }
        let mut saved = states
            .snapshot(&execution)
            .ok_or_else(|| ToolErrorEnvelope::of(ToolErrorCode::InvalidExecution))?;
        saved.queries_used = durable;
        let resumed = self.transport.resume_step(saved, step.transport.clone());
        self.transport
            .pin_step_generation(&execution, &context.project_id, generation_seq);
        Ok(resumed)
    }

    pub(crate) fn end_pipeline_step(
        &self,
        tx: &rusqlite::Transaction<'_>,
        execution: &ExecutionId,
    ) -> Result<(), PersistenceServiceError> {
        self.transport.end_step(execution);
        super::step_state::delete_step_state(tx, execution)
    }

    /// Attaches the project's Sky once per app session and repairs embeddings in the background.
    pub fn ensure_project(
        &self,
        project_id: &str,
        workspace_root: &Path,
    ) -> Result<(), ToolErrorEnvelope> {
        self.publish_checkout_generation(project_id, workspace_root, None)
    }

    pub(crate) fn reindex_after_human_edit(
        &self,
        project_id: &str,
        root: &Path,
        path: &str,
    ) -> Result<(), ToolErrorEnvelope> {
        let [index, ..] =
            sky_index_artifact_paths(&self.index_dir, project_id).map_err(index_failure)?;
        if !index.is_file() && !root.join("observatory/sky.toml").is_file() {
            return Ok(());
        }
        self.publish_checkout_generation(
            project_id,
            root,
            Some(SkyEventCause {
                kind: SkyEventCauseKind::HumanEdit,
                paths: vec![path.to_owned()],
            }),
        )
    }

    fn publish_checkout_generation(
        &self,
        project_id: &str,
        workspace_root: &Path,
        cause: Option<SkyEventCause>,
    ) -> Result<(), ToolErrorEnvelope> {
        let project_lock = self.project_attach_lock(project_id);
        let _project_guard = project_lock.lock().unwrap_or_else(PoisonError::into_inner);
        let already_attached = self
            .attached
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(project_id);
        if cause.is_none() && already_attached {
            return Ok(());
        }
        let workspace_root = workspace_root
            .canonicalize()
            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
        let branch = git(&workspace_root, &["rev-parse", "--abbrev-ref", "HEAD"])
            .unwrap_or_else(|| "HEAD".to_owned());
        let head =
            git(&workspace_root, &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());
        let cause = cause.unwrap_or(SkyEventCause {
            kind: SkyEventCauseKind::Reindex,
            paths: Vec::new(),
        });
        let mut handle = open_sky_index(&self.index_dir, project_id).map_err(index_failure)?;
        self.replay_generation_events(&handle)?;
        let generation =
            rebuild_index_with_cause(&mut handle, &workspace_root, &branch, &head, &cause)
                .map_err(index_failure)?;
        self.write_generation_events(&handle, &generation)?;
        if !already_attached {
            // No in-process search can hold a generation before this project's first attachment.
            prune_retired_generations(&mut handle, &branch, 2, &[]).map_err(index_failure)?;
        }
        self.transport.tools().attach_generation(
            project_id,
            workspace_root,
            handle,
            &generation,
            recent_pulsations(&self.db_path, project_id),
        )?;
        self.attached
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(project_id.to_owned());
        if !self.background_embeddings {
            return Ok(());
        }
        let tools = Arc::clone(self.transport.tools());
        let project = project_id.to_owned();
        std::thread::spawn(move || {
            let Ok(binding) = tools.binding(&project) else {
                return;
            };
            let Ok(mut provider) =
                OllamaEmbeddingProvider::new(OLLAMA_BASE_URL, pinned_embedding_model().tag)
            else {
                return;
            };
            if reconcile_pending_embeddings(
                binding.handle(),
                &generation,
                &pinned_embedding_model(),
                &mut WordPieceTokenCounter,
                &mut provider,
            )
            .is_ok()
                && binding.generation() == generation
            {
                let _ = tools.publish_generation(&project, &generation);
            }
        });
        Ok(())
    }

    /// Recovers events from an existing project index before a rebuild can replace its active generation.
    pub(crate) fn recover_project_events(&self, project_id: &str) -> Result<(), ToolErrorEnvelope> {
        let _guard = self.attached.lock().unwrap_or_else(PoisonError::into_inner);
        let [index, ..] =
            sky_index_artifact_paths(&self.index_dir, project_id).map_err(index_failure)?;
        if index.is_file() {
            let handle = open_sky_index(&self.index_dir, project_id).map_err(index_failure)?;
            self.replay_generation_events(&handle)?;
        }
        Ok(())
    }

    fn replay_generation_events(&self, handle: &SkyIndexHandle) -> Result<(), ToolErrorEnvelope> {
        let mut db = ikore_terminal::history::open(&self.db_path)
            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
        let _ = db.pragma_update(None, "foreign_keys", "ON");
        let _ = db.busy_timeout(std::time::Duration::from_secs(5));
        let mut emitted_any = false;
        for generation in active_branch_generations(handle).map_err(index_failure)? {
            let last: Option<u64> = db
                .query_row(
                    "SELECT max(generation_seq) FROM sky_events WHERE project_id=?1 AND branch_ref=?2",
                    params![generation.project_id, generation.branch_ref],
                    |row| row.get(0),
                )
                .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
            if generation.seq > last.unwrap_or_default() {
                match derive_generation_events(handle, &generation).map_err(index_failure)? {
                    GenerationEvents::Envelopes(envelopes) => {
                        if !envelopes.is_empty() {
                            super::events::replay_unemitted_generation_events_on_startup(
                                &mut db,
                                &generation.project_id,
                                &generation.branch_ref,
                                generation.seq,
                                &envelopes,
                            )
                            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
                            emitted_any = true;
                        }
                    }
                    GenerationEvents::PreviousGenerationPruned(previous) => eprintln!(
                        "Sky events could not be recovered for project {} generation {}: predecessor {previous} was pruned.",
                        generation.project_id, generation.seq,
                    ),
                }
            }
        }
        if emitted_any && let Some(service) = self.attached_persistence() {
            service.wake_scheduler();
        }
        Ok(())
    }

    fn write_generation_events(
        &self,
        handle: &SkyIndexHandle,
        generation: &GenerationIdentity,
    ) -> Result<(), ToolErrorEnvelope> {
        match derive_generation_events(handle, generation).map_err(index_failure)? {
            GenerationEvents::Envelopes(envelopes) => {
                let has_envelopes = !envelopes.is_empty();
                self.writer
                    .write_generation_events(envelopes)
                    .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
                if has_envelopes && let Some(service) = self.attached_persistence() {
                    service.wake_scheduler();
                }
            }
            GenerationEvents::PreviousGenerationPruned(previous) => eprintln!(
                "Sky events could not be recovered for project {} generation {}: predecessor {previous} was pruned.",
                generation.project_id, generation.seq,
            ),
        }
        Ok(())
    }

    /// Whether the Companion reads the Sky of the project: on unless turned off (`1b-Q2`).
    pub fn companion_enabled(&self, project_id: &str) -> bool {
        ikore_terminal::history::open(&self.db_path)
            .ok()
            .and_then(|db| {
                db.query_row(
                    "SELECT companion_sky_enabled FROM sky_project_settings WHERE project_id = ?1",
                    [project_id],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .ok()
                .flatten()
            })
            .is_none_or(|enabled| enabled != 0)
    }

    /// Turns the Companion's reading of the Sky on or off for a project (`1b-Q2`).
    pub fn set_companion_enabled(&self, project_id: &str, enabled: bool) -> rusqlite::Result<()> {
        ikore_terminal::history::open(&self.db_path)?.execute(
            "INSERT INTO sky_project_settings(project_id, companion_sky_enabled) VALUES (?1, ?2)
             ON CONFLICT(project_id) DO UPDATE SET companion_sky_enabled = excluded.companion_sky_enabled",
            params![project_id, i64::from(enabled)],
        )?;
        Ok(())
    }

    /// Runs one Companion Sky tool. Each human message is one step with the default Companion
    /// policy: seven search types and `read_star`, five queries, never a proposal (`ST-R09`).
    pub fn run_companion_tool(
        &self,
        project_id: &str,
        workspace_root: &Path,
        message_id: &str,
        call_id: &str,
        tool: &str,
        arguments: &Value,
    ) -> Result<Value, ToolErrorEnvelope> {
        if !self.companion_enabled(project_id) {
            return Err(ToolErrorEnvelope::of(ToolErrorCode::ToolNotGranted));
        }
        if self.is_project_indexing(project_id) {
            return self.run_companion_tool_while_indexing(project_id, message_id, tool, arguments);
        }
        self.ensure_project(project_id, workspace_root)?;
        let defaults = default_companion_sky_policy();
        let mut capabilities: Vec<SkyCapability> = defaults
            .allowed_search_types
            .iter()
            .map(|kind| SkyCapability::Search(*kind))
            .collect();
        if defaults.allow_read_star {
            capabilities.push(SkyCapability::ReadStar);
        }
        let policy = ExecutorSkyPolicy {
            executor_id: "companion".to_owned(),
            host_context_only: false,
            capabilities,
            query_limit: defaults.query_limit_per_message,
            proposal_limit: 0,
        };
        let execution = ExecutionId(format!("companion:{message_id}"));
        let tools = self.transport.tools();
        let generation = tools.binding(project_id)?.generation();
        tools.open_step(StepRegistration::own_project(
            execution.clone(),
            project_id,
            policy.query_limit,
            0,
        ))?;
        let context = HostSearchContext {
            project_id: project_id.to_owned(),
            branch_ref: generation.branch_ref,
            head_oid: generation.head_oid,
            execution_id: execution.0,
            active_feature_constellation: None,
            required_context_paths: Vec::new(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        };
        let name = match tool {
            COMPANION_SKY_SEARCH => TOOL_SEARCH,
            COMPANION_SKY_READ_STAR => TOOL_READ_STAR,
            _ => return Err(ToolErrorEnvelope::of(ToolErrorCode::ToolNotGranted)),
        };
        dispatch_api_tool_call(tools, &context, &policy, call_id, name, arguments)
    }

    /// Serves a Companion Sky search in immediate degraded lexical mode while an asynchronous
    /// project-open rebuild is running (`5-Q12` (5), `SS-R13`).
    fn run_companion_tool_while_indexing(
        &self,
        project_id: &str,
        message_id: &str,
        tool: &str,
        arguments: &Value,
    ) -> Result<Value, ToolErrorEnvelope> {
        let tools = self.transport.tools();
        match tool {
            COMPANION_SKY_SEARCH => {
                let req: SearchToolRequest = serde_json::from_value(arguments.clone())
                    .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::InvalidQuery))?;
                let request = SearchRequest {
                    queries: req.queries,
                };
                let defaults = default_companion_sky_policy();
                let binding = tools.binding(project_id).ok();
                let (branch_ref, head_oid, sources) = match binding {
                    Some(b) => {
                        let generation = b.generation();
                        (generation.branch_ref, generation.head_oid, vec![b.source()])
                    }
                    None => ("HEAD".to_owned(), "unknown".to_owned(), Vec::new()),
                };
                let context = HostSearchContext {
                    project_id: project_id.to_owned(),
                    branch_ref,
                    head_oid,
                    execution_id: format!("companion:{message_id}"),
                    active_feature_constellation: None,
                    required_context_paths: Vec::new(),
                    active_stage_role: None,
                    stage_allowed_kinds: None,
                };
                let budget = SearchBudget {
                    used: request.queries.len() as u32,
                    limit: defaults.query_limit_per_message,
                };
                let response = if sources.is_empty() {
                    let mut groups = Vec::with_capacity(request.queries.len());
                    let mut degraded = None;
                    let mut warning = None;
                    for (idx, query) in request.queries.iter().enumerate() {
                        let single =
                            search_degraded_lexical(query, &context, tools.search_config());
                        if let Some(mut g) = single.results.into_iter().next() {
                            g.query_index = idx;
                            groups.push(g);
                        } else {
                            groups.push(QueryResultGroup {
                                query_index: idx,
                                coverage: None,
                                coverage_by_region: std::collections::BTreeMap::new(),
                                below_threshold: 0,
                                truncated: false,
                                stars: Vec::new(),
                                shared_star_ids: Vec::new(),
                            });
                        }
                        if single.degraded.is_some() {
                            degraded = single.degraded;
                            warning = single.warning;
                        }
                    }
                    SearchResponse {
                        results: groups,
                        budget,
                        degraded: degraded.or(Some(DegradedReason::EmbeddingsUnavailable)),
                        warning: warning.or_else(|| {
                            Some(
                                "Semantic search is unavailable. Showing lexical results."
                                    .to_owned(),
                            )
                        }),
                    }
                } else {
                    let vectors = QueryEmbeddings::unavailable(&request);
                    execute_search(&SearchInputs {
                        context: &context,
                        request: &request,
                        config: tools.search_config(),
                        ablations: SearchAblations::default(),
                        sources: &sources,
                        query_vectors: &vectors,
                        budget,
                    })?
                    .response
                };
                serde_json::to_value(response)
                    .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))
            }
            COMPANION_SKY_READ_STAR => Err(ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable)),
            _ => Err(ToolErrorEnvelope::of(ToolErrorCode::ToolNotGranted)),
        }
    }
}

impl SkyApp {
    /// Publishes the prepared proposals of a step whose stage ended, as
    /// `WriteSource::SkyPublication`, then rebuilds the project's index so the published Stars
    /// become searchable in a new coherent generation (`ST-R08`, `1b-Q3`, `E9`, `E11`).
    pub fn publish_stage(
        &self,
        project_id: &str,
        workspace_root: &Path,
        execution: &ExecutionId,
    ) -> Result<
        (
            crate::orchestration::mandate::guard::WriteSource,
            StagePublicationReport,
        ),
        ToolErrorEnvelope,
    > {
        let tools = self.transport.tools();
        let persistence = self.attached_persistence();
        let mut journal =
            crate::mediated_writes::SkyJournal::new(persistence.as_ref(), project_id, execution);
        let result = publish_prepared_stage(tools, execution, &mut journal);
        journal.finish(result.is_ok())?;
        let report = result?;
        let source = crate::orchestration::mandate::guard::WriteSource::SkyPublication;
        if !report.published_paths.is_empty()
            && workspace_root
                .ancestors()
                .any(|dir| dir.join(".git").exists())
            && let Ok(git) = self.shared_git_runner()
            && let Err(error) = self.record_publication_receipt_for_paths_with_runner(
                project_id,
                workspace_root,
                &report.published_paths,
                git,
            )
        {
            eprintln!(
                "Sky publication receipt recording failed: {}",
                error.message
            );
        }
        for note in &report.notes {
            self.record_host_note_hash(project_id, workspace_root, note);
        }
        self.reindex_sky_publication(project_id, workspace_root, source, &report.notes)?;
        self.writer.flush();
        Ok((source, report))
    }

    fn reindex_sky_publication(
        &self,
        project_id: &str,
        root: &Path,
        source: crate::orchestration::mandate::guard::WriteSource,
        notes: &[String],
    ) -> Result<(), ToolErrorEnvelope> {
        debug_assert_eq!(
            source,
            crate::orchestration::mandate::guard::WriteSource::SkyPublication
        );
        if !notes.is_empty() {
            self.publish_checkout_generation(
                project_id,
                root,
                Some(SkyEventCause {
                    kind: SkyEventCauseKind::Publication,
                    paths: notes
                        .iter()
                        .map(|path| format!("observatory/{path}"))
                        .collect(),
                }),
            )?;
        }
        Ok(())
    }

    /// Saves a pausing step inside the caller's pause transaction and revokes its token.
    /// The caller drains E8 before taking its write transaction.
    pub fn pause_step(
        &self,
        transaction: &rusqlite::Transaction<'_>,
        execution: &ExecutionId,
    ) -> Result<bool, crate::persistence_service::PersistenceServiceError> {
        self.pause_step_with_reason(transaction, execution, None)
    }

    /// Saves a pausing step with an optional durable `pause_reason` and revokes its token (`V86`, `5-Q12`).
    pub fn pause_step_with_reason(
        &self,
        transaction: &rusqlite::Transaction<'_>,
        execution: &ExecutionId,
        pause_reason: Option<&str>,
    ) -> Result<bool, crate::persistence_service::PersistenceServiceError> {
        match self.transport.pause_step(execution) {
            Some(snapshot) => {
                super::step_state::save_paused_step_with_reason(
                    transaction,
                    &snapshot,
                    pause_reason,
                )?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Snapshots an active in-memory Sky step into `sky_step_state` with `pause_reason` without
    /// revoking its token yet, so a crash between a `base_changed` pause request and parking still
    /// preserves step state (`V86`, `5-Q12`, `FD2`).
    pub fn snapshot_step_for_pause_with_reason(
        &self,
        transaction: &rusqlite::Transaction<'_>,
        execution: &ExecutionId,
        pause_reason: &str,
    ) -> Result<bool, crate::persistence_service::PersistenceServiceError> {
        match self.transport.tools().states().snapshot(execution) {
            Some(snapshot) => {
                super::step_state::save_paused_step_with_reason(
                    transaction,
                    &snapshot,
                    Some(pause_reason),
                )?;
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

/// The project's pulsations, newest first, ID ascending on ties (`ST-R02`).
fn recent_pulsations(db_path: &Path, project_id: &str) -> Vec<String> {
    let Ok(db) = ikore_terminal::history::open(db_path) else {
        return Vec::new();
    };
    let Ok(mut statement) = db.prepare(
        "SELECT id FROM pulsations WHERE project_id = ?1 ORDER BY created_at DESC, id ASC LIMIT 64",
    ) else {
        return Vec::new();
    };
    statement
        .query_map([project_id], |row| row.get::<_, String>(0))
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// The Companion's wire schemas of the Sky tools.
pub fn companion_sky_schemas() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            COMPANION_SKY_SEARCH,
            "Search the project's Sky documentation (Stars and Constellations) for facts about the code. At most five queries per message; results never contain source code.",
            serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["queries"],
                "properties": {
                    "queries": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "required": ["type"],
                            "properties": {
                                "type": {"enum": ["project", "kind", "language", "docs", "symbol", "path", "recent"]},
                                "query": {"type": "string"},
                                "kinds": {"type": "array", "items": {"type": "string"}},
                                "language": {"type": "string"},
                                "symbol": {"type": "string"},
                                "path": {"type": "string"},
                                "pulsations": {"type": "integer", "minimum": 1}
                            }
                        }
                    }
                }
            }),
        ),
        (
            COMPANION_SKY_READ_STAR,
            "Read one Star of this project's Sky by its ID.",
            serde_json::json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["id"],
                "properties": {"id": {"type": "string"}}
            }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ikore_sky::observatory::{ConstellationId, compute_star_base};
    use serde_json::json;

    use super::*;
    use crate::persistence_service::{CreateProjectRequest, PersistenceService};

    const NOTE_ID: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
    const STAR_ID: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";

    /// A workspace whose Observatory holds one Star with `text`.
    fn workspace(text: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("workspace");
        let observatory = dir.path().join("observatory");
        fs::create_dir_all(observatory.join("billing")).expect("mkdir");
        fs::create_dir_all(observatory.join(".sky/stars")).expect("mkdir");
        fs::write(observatory.join("sky.toml"), "format_version = 1\n").expect("manifest");
        let callout = format!("> [!star] {STAR_ID} · decision\n> {text}");
        let note = format!(
            "---\ntype: decision\nid: {NOTE_ID}\ntitle: Billing decisions\nregion: src\n---\n## Context\n\nBilling needed one rule.\n\n## Decision\n\n{callout}\n\n## Consequences\n\nEvery total follows it.\n"
        );
        fs::write(observatory.join("billing/decisions.md"), note).expect("note");
        let base = compute_star_base(&callout, &ConstellationId(NOTE_ID.to_owned()), "Decision");
        fs::write(
            observatory.join(format!(".sky/stars/{STAR_ID}.md")),
            format!(
                "live {STAR_ID} {NOTE_ID} {} agent pulse_a pulse_a\n",
                base.0
            ),
        )
        .expect("metadata");
        dir
    }

    fn project(service: &PersistenceService, root: &Path) -> String {
        service
            .create_project(CreateProjectRequest {
                workspace_path: root.to_string_lossy().into_owned(),
                name: Some("Companion Sky".to_owned()),
            })
            .expect("project")
            .project
            .id
    }

    fn texts(result: &Value) -> Vec<String> {
        result["results"][0]["stars"]
            .as_array()
            .expect("stars")
            .iter()
            .map(|star| star["text"].as_str().expect("text").to_owned())
            .collect()
    }

    const ORDER_NOTE: &str =
        include_str!("../../../ikore-sky/tests/fixtures/observatory/billing/order.md");
    const DECISIONS_NOTE: &str =
        include_str!("../../../ikore-sky/tests/fixtures/observatory/billing/decisions.md");
    const ORDER_PYTHON: &str =
        include_str!("../../../ikore-sky/tests/fixtures/code/src/billing/order.py");
    const ORDER_RUST: &str =
        include_str!("../../../ikore-sky/tests/fixtures/code/src/billing/order.rs");

    fn workspace_with_two_verified_stars() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let observatory = root.join("observatory");
        fs::create_dir_all(observatory.join("billing")).unwrap();
        fs::create_dir_all(observatory.join(".sky/stars")).unwrap();
        fs::create_dir_all(root.join("src/billing")).unwrap();
        fs::write(observatory.join("sky.toml"), "format_version = 1\n").unwrap();
        for (path, note, constellation, heading) in [
            ("billing/order.md", ORDER_NOTE, NOTE_ID, "Stars"),
            (
                "billing/decisions.md",
                DECISIONS_NOTE,
                "con_01JDXK3M9Q7Z4V8B2N6C5T1R0D",
                "Decision",
            ),
        ] {
            let note = note.replace("\r\n", "\n");
            fs::write(observatory.join(path), &note).unwrap();
            for star in note
                .split("\n\n")
                .filter(|block| block.starts_with("> [!star] "))
            {
                let id = star.split_whitespace().nth(2).unwrap();
                let base =
                    compute_star_base(star, &ConstellationId(constellation.to_owned()), heading);
                fs::write(
                    observatory.join(format!(".sky/stars/{id}.md")),
                    format!(
                        "live {id} {constellation} {} agent pulse_a pulse_a\n",
                        base.0
                    ),
                )
                .unwrap();
            }
        }
        fs::write(root.join("src/billing/order.py"), ORDER_PYTHON).unwrap();
        fs::write(root.join("src/billing/order.rs"), ORDER_RUST).unwrap();
        dir
    }

    fn change_shipping_source(root: &Path) {
        fs::write(
            root.join("src/billing/order.py"),
            ORDER_PYTHON
                .replace("return subtotal + shipping", "return subtotal - shipping")
                .replace("assert order.total() == 125", "assert order.total() == 75"),
        )
        .unwrap();
    }

    fn project_event_rows(
        app: &SkyApp,
        project_id: &str,
    ) -> Vec<ikore_sky::events::SkyEventEnvelope> {
        let db = Connection::open(&app.db_path).unwrap();
        let mut statement = db.prepare("SELECT envelope_json FROM sky_events WHERE project_id = ?1 ORDER BY generation_seq").unwrap();
        statement
            .query_map([project_id], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|row| serde_json::from_str(&row.unwrap()).unwrap())
            .collect()
    }

    #[test]
    fn publication_batches_two_stale_stars_and_reindex_does_not_repeat_them() {
        let workspace = workspace_with_two_verified_stars();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let root = workspace.path();
        let project = project(&service, root);
        app.ensure_project(&project, root).unwrap();
        assert!(project_event_rows(&app, &project).is_empty());
        change_shipping_source(root);
        let cause = SkyEventCause {
            kind: SkyEventCauseKind::Publication,
            paths: vec!["src/billing/order.py".to_owned()],
        };
        app.publish_checkout_generation(&project, root, Some(cause.clone()))
            .unwrap();
        let events = project_event_rows(&app, &project);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].cause, cause);
        assert_eq!(events[0].event, ikore_sky::events::SkyEventKind::StarsStale);
        assert_eq!(events[0].stars.len(), 2);
        assert!(
            events[0]
                .stars
                .iter()
                .all(|star| star.previous_state == ikore_sky::coordinates::StarState::Verified)
        );
        app.publish_checkout_generation(
            &project,
            root,
            Some(SkyEventCause {
                kind: SkyEventCauseKind::Reindex,
                paths: Vec::new(),
            }),
        )
        .unwrap();
        assert_eq!(project_event_rows(&app, &project), events);
    }

    #[test]
    fn real_publication_turning_stars_stale_enqueues_docs_stale_and_dispatches_listener() {
        use crate::custom_pipelines::{
            CUSTOM_PIPELINE_SCHEMA_VERSION, CustomPipelineDefinitionV1, DomainEvent, GateStep,
            PipelineStep, PipelineTrigger, SaveCustomPipelineOutcome, SaveCustomPipelineRequest,
        };

        let workspace = workspace_with_two_verified_stars();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        app.attach_persistence(service.clone());
        let root = workspace.path();
        let project = project(&service, root);

        let saved = service
            .save_custom_pipeline(SaveCustomPipelineRequest {
                project_id: project.clone(),
                pipeline_id: None,
                expected_version: None,
                scope: None,
                parent_pipeline_id: None,
                name: "Sky stale watcher".to_owned(),
                description: "Dispatched when Sky marks Stars stale.".to_owned(),
                definition: CustomPipelineDefinitionV1 {
                    schema_version: CUSTOM_PIPELINE_SCHEMA_VERSION,
                    trigger: PipelineTrigger::DomainEvent {
                        event: DomainEvent::DocsStale,
                        stage: None,
                    },
                    steps: vec![PipelineStep::Gate(GateStep {
                        id: "inspect".to_owned(),
                        label: "Inspect stale Stars".to_owned(),
                        prompt: "Inspect the stale Stars reported by Sky.".to_owned(),
                    })],
                },
            })
            .unwrap();
        let pipeline_id = match saved {
            SaveCustomPipelineOutcome::Saved { pipeline } => pipeline.id,
            other => panic!("expected saved pipeline, got {other:?}"),
        };

        app.ensure_project(&project, root).unwrap();
        change_shipping_source(root);
        let cause = SkyEventCause {
            kind: SkyEventCauseKind::Publication,
            paths: vec!["src/billing/order.py".to_owned()],
        };
        app.publish_checkout_generation(&project, root, Some(cause))
            .unwrap();

        let db = service.connection().unwrap();
        let outbox_rows: Vec<(String, String, String)> = db
            .prepare(
                "SELECT subject_id, state, payload_json
                   FROM domain_trigger_outbox
                  WHERE project_id=?1 AND event='docs_stale'",
            )
            .unwrap()
            .query_map([&project], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(outbox_rows.len(), 1);
        assert!(outbox_rows[0].0.starts_with("sky:"));
        assert!(outbox_rows[0].0.ends_with(":stars.stale"));
        assert_eq!(outbox_rows[0].1, "pending");
        let payload: Value = serde_json::from_str(&outbox_rows[0].2).unwrap();
        assert_eq!(payload["source"], "sky");
        assert_eq!(payload["starIds"].as_array().unwrap().len(), 2);
        assert!(payload.get("signalId").is_none());
        assert!(payload.get("notePath").is_none());
        assert!(payload.get("codePath").is_none());

        let started = service.dispatch_domain_triggers().unwrap();
        assert_eq!(started, 1);

        let runs: Vec<(String, String)> = db
            .prepare(
                "SELECT pipeline_id, trigger_kind
                   FROM custom_pipeline_runs
                  WHERE project_id=?1",
            )
            .unwrap()
            .query_map([&project], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(runs, vec![(pipeline_id, "domain_event".to_owned())]);
    }

    #[test]
    fn opening_recovers_unemitted_generation_before_its_predecessor_is_pruned() {
        let workspace = workspace_with_two_verified_stars();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let root = workspace.path();
        let project = project(&service, root);
        app.ensure_project(&project, root).unwrap();
        let mut handle = open_sky_index(&app.index_dir, &project).unwrap();
        let previous = handle.active_generation.clone().unwrap();
        change_shipping_source(root);
        let cause = SkyEventCause {
            kind: SkyEventCauseKind::HumanEdit,
            paths: vec!["src/billing/order.py".to_owned()],
        };
        let generation = rebuild_index_with_cause(
            &mut handle,
            root,
            &previous.branch_ref,
            &previous.head_oid,
            &cause,
        )
        .unwrap();
        assert!(project_event_rows(&app, &project).is_empty());

        let request = || crate::persistence_service::OpenProjectRequest {
            project_id: project.clone(),
        };
        service.open_project(request()).unwrap();
        let events = project_event_rows(&app, &project);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].generation_seq, generation.seq);
        assert_eq!(events[0].cause, cause);
        assert_eq!(events[0].stars.len(), 2);
        assert_eq!(
            ikore_sky::index::prune_retired_generations(
                &mut handle,
                &generation.branch_ref,
                1,
                &[],
            )
            .unwrap(),
            [generation.seq]
        );
        service.open_project(request()).unwrap();
        assert_eq!(project_event_rows(&app, &project), events);
        assert!(shutdown_sky_app(service.database_path()));
    }

    #[test]
    fn pipeline_package_bootstraps_the_feature_and_reads_twelve_eligible_stars_without_a_debit() {
        use ikore_contracts::custom_pipeline::AgentSkyRole;

        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let root = workspace.path();
        let project = project(&service, root);
        let feature = BootstrapFeatureInput {
            feature_id: "shipping".to_owned(),
            source_title: "Shipping feature".to_owned(),
        };
        let execution = ExecutionId("pipeline:feature:0".to_owned());
        let grant = AgentSkyGrantV1::template(AgentSkyRole::Code);
        let first = app
            .prepare_pipeline_context(&project, root, &execution, &grant, Some(&feature))
            .unwrap();
        let constellation = first
            .transport
            .context
            .active_feature_constellation
            .unwrap();
        use ikore_sky::coordinates::CoordinateSpec;
        use ikore_sky::observatory::{
            StarAuthor, StarKind, StarPublishMutation, load_observatory_snapshot,
            publish_star_mutations,
        };

        assert!(root.join("observatory/features/shipping.md").is_file());
        fs::create_dir_all(root.join("src/billing")).unwrap();
        fs::write(
            root.join("src/billing/order.py"),
            include_str!("../../../ikore-sky/tests/fixtures/code/src/billing/order.py"),
        )
        .unwrap();
        let mutations: Vec<_> = (1..=14)
            .map(|rule| StarPublishMutation {
                star_id: None,
                expected_base: None,
                heading: "Stars".to_owned(),
                kind: StarKind::Behavior,
                text: format!("The shipping rule is version {rule}."),
                primary_coordinate: Some(if rule == 2 {
                    CoordinateSpec::Concrete {
                        path: "src/billing/order.py".to_owned(),
                        symbol: Some("billing.order.Order.total".to_owned()),
                        fp: "return subtotal + shipping".to_owned(),
                    }
                } else {
                    CoordinateSpec::Pending
                }),
                also: Vec::new(),
                lines: Vec::new(),
                author: StarAuthor::Agent,
                pulse_id: None,
            })
            .collect();
        let published = publish_star_mutations(root, "features/shipping.md", &mutations).unwrap();
        assert!(published.conflicts.is_empty(), "{:?}", published.conflicts);
        let snapshot = load_observatory_snapshot(root).unwrap();
        let note = snapshot
            .constellations
            .iter()
            .find(|note| note.id == constellation)
            .unwrap();
        let ids: Vec<_> = note.stars.iter().map(|star| star.id.clone()).collect();
        assert_eq!(ids.len(), 14);
        app.reindex_after_human_edit(&project, root, "observatory/features/shipping.md")
            .unwrap();
        let shelf = app.transport().tools().binding(&project).unwrap();
        let db = Connection::open(&shelf.handle().sqlite_path).unwrap();
        db.execute(
            "UPDATE stars SET state='quarantined' WHERE id=?1 AND to_generation IS NULL",
            [&ids[0].0],
        )
        .unwrap();
        app.transport()
            .tools()
            .publish_generation(&project, &shelf.generation())
            .unwrap();
        let step = app
            .prepare_pipeline_context(&project, root, &execution, &grant, Some(&feature))
            .unwrap();
        app.open_pipeline_step(&step, None).unwrap();
        let states = app.transport().tools().states();
        states.reserve_queries(&execution, 1, 3).unwrap();
        let package = app.initial_feature_package(&step).unwrap().unwrap();
        let package_ids: Vec<_> = package.stars.iter().map(|star| star.id.clone()).collect();
        assert_eq!(package_ids, ids[1..13]);
        assert_eq!(package.budget_after.used, 1);
        assert_eq!(states.budget(&execution, 3).unwrap().used, 1);
        let rendered = initial_package_prompt(&package);
        assert!(rendered.contains("Sky — initial feature package"));
        assert!(rendered.contains("> provenance: tool_output"));
        assert!(rendered.contains("src/billing/order.py"));
        assert!(!rendered.contains("\"fp\""));
        assert!(!rendered.contains("return subtotal + shipping"));
    }

    #[test]
    fn pipeline_without_a_feature_has_other_search_capabilities_but_no_package() {
        use ikore_contracts::custom_pipeline::AgentSkyRole;
        use ikore_sky::search::SearchQueryType;

        let workspace = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let app = SkyApp::new_with(service.database_path(), None, false);
        let root = workspace.path();
        let project = project(&service, root);
        let grant = AgentSkyGrantV1::template(AgentSkyRole::Code);
        let step = app
            .prepare_pipeline_context(
                &project,
                root,
                &ExecutionId("pipeline:no-feature:0".to_owned()),
                &grant,
                None,
            )
            .unwrap();
        assert!(
            step.transport
                .policy
                .capabilities
                .contains(&SkyCapability::Search(SearchQueryType::Path))
        );
        assert!(
            !step
                .transport
                .policy
                .capabilities
                .contains(&SkyCapability::Search(SearchQueryType::Feature))
        );
        assert!(app.initial_feature_package(&step).unwrap().is_none());
    }

    #[test]
    fn the_companion_reads_each_project_sky_with_five_queries_per_message() {
        let data = tempfile::tempdir().expect("data");
        let service = PersistenceService::initialize(data.path()).expect("db");
        let db_path = data.path().join(crate::app_names::DATABASE_FILE_NAME);
        let app = SkyApp::new_with(&db_path, None, false);
        let first = workspace("Totals are stored in integer cents.");
        let second = workspace("Refunds always return the full shipping fee.");
        let project_a = project(&service, first.path());
        let project_b = project(&service, second.path());
        let search = |project: &str, root: &Path, message: &str, call: &str, query: &str| {
            app.run_companion_tool(
                project,
                root,
                message,
                call,
                COMPANION_SKY_SEARCH,
                &json!({"queries": [{"type": "docs", "query": query}]}),
            )
        };
        let found_a = search(&project_a, first.path(), "m1", "c1", "cents").expect("a");
        assert_eq!(texts(&found_a), ["Totals are stored in integer cents."]);
        let found_b = search(&project_b, second.path(), "m2", "c1", "refunds shipping").expect("b");
        assert_eq!(
            texts(&found_b),
            ["Refunds always return the full shipping fee."]
        );
        assert_eq!(
            found_a["degraded"], "embeddings_unavailable",
            "no provider here"
        );

        let five = app
            .run_companion_tool(
                &project_a,
                first.path(),
                "m3",
                "c1",
                COMPANION_SKY_SEARCH,
                &json!({"queries": [
                    {"type": "docs", "query": "a"}, {"type": "docs", "query": "b"},
                    {"type": "docs", "query": "c"}, {"type": "docs", "query": "d"},
                    {"type": "docs", "query": "e"}
                ]}),
            )
            .expect("five fit one message");
        assert_eq!(five["budget"], json!({"used": 5, "limit": 5}));
        let sixth = search(&project_a, first.path(), "m3", "c2", "f").expect_err("sixth query");
        assert_eq!(sixth.error.code, ToolErrorCode::BudgetExhausted);
        search(&project_a, first.path(), "m4", "c1", "g").expect("a new message has its own five");

        let unbound = app
            .run_companion_tool(
                &project_a,
                first.path(),
                "m5",
                "c1",
                COMPANION_SKY_SEARCH,
                &json!({"queries": [{"type": "feature", "query": "x"}]}),
            )
            .expect_err("feature needs a binding");
        assert_eq!(unbound.error.code, ToolErrorCode::TypeNotGranted);
        let star = app
            .run_companion_tool(
                &project_a,
                first.path(),
                "m6",
                "c1",
                COMPANION_SKY_READ_STAR,
                &json!({"id": STAR_ID}),
            )
            .expect("read");
        assert_eq!(star["star"]["text"], "Totals are stored in integer cents.");

        app.set_companion_enabled(&project_a, false).expect("off");
        let off = search(&project_a, first.path(), "m7", "c1", "cents").expect_err("disabled");
        assert_eq!(off.error.code, ToolErrorCode::ToolNotGranted);
        assert!(app.companion_enabled(&project_b));
        app.writer().flush();
        let uses: i64 = service
            .connection()
            .expect("db")
            .query_row(
                "SELECT COUNT(*) FROM capability_uses WHERE subject = 'sky-executor:companion'",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert!(uses >= 5, "{uses}");
    }

    #[test]
    fn a_published_stage_is_searchable_next_and_a_pause_saves_the_step() {
        use ikore_sky::observatory::StarKind;
        use ikore_sky::tools::{ProposeStarItem, ProposeStarsRequest, sky_propose_stars};

        use super::super::listener::StepBinding;

        let data = tempfile::tempdir().expect("data");
        let service = PersistenceService::initialize(data.path()).expect("db");
        let db_path = data.path().join(crate::app_names::DATABASE_FILE_NAME);
        let app = SkyApp::new_with(&db_path, None, false);
        let root = workspace("Totals are stored in integer cents.");
        let project = project(&service, root.path());
        app.ensure_project(&project, root.path()).expect("attach");
        let execution = ExecutionId("writer-step".to_owned());
        let policy = ExecutorSkyPolicy {
            executor_id: "writer".to_owned(),
            host_context_only: false,
            capabilities: vec![SkyCapability::ProposeStarsUpsert(StarKind::Decision)],
            query_limit: 3,
            proposal_limit: 3,
        };
        let generation = app
            .transport()
            .tools()
            .binding(&project)
            .expect("binding")
            .generation();
        let context = HostSearchContext {
            project_id: project.clone(),
            branch_ref: generation.branch_ref,
            head_oid: generation.head_oid,
            execution_id: execution.0.clone(),
            active_feature_constellation: None,
            required_context_paths: Vec::new(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        };
        app.transport()
            .open_step(
                StepRegistration::own_project(execution.clone(), project.clone(), 3, 3),
                StepBinding {
                    context: context.clone(),
                    policy: policy.clone(),
                },
            )
            .expect("token");
        let receipt = sky_propose_stars(
            app.transport().tools(),
            &context,
            &policy,
            &ProposeStarsRequest {
                items: vec![ProposeStarItem::Upsert {
                    key: "rounding".to_owned(),
                    constellation: ikore_sky::observatory::ConstellationId(NOTE_ID.to_owned()),
                    heading: "Decision".to_owned(),
                    kind: StarKind::Decision,
                    text: "Discounts never exceed the order subtotal.".to_owned(),
                    coordinates: None,
                    also: Vec::new(),
                    lines: Vec::new(),
                    id: None,
                    base: None,
                }],
            },
            "p1",
        )
        .expect("prepare");
        assert_eq!(receipt.accepted.len(), 1, "{:?}", receipt.rejected);

        // Drain the background E8 audit writer and use an IMMEDIATE transaction (matching
        // `commit_stage_with_sky`) so a deferred-tx write upgrade cannot race with `SQLITE_BUSY`.
        app.writer().flush();
        let mut db = service.connection().expect("db");
        let transaction = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .expect("tx");
        assert!(app.pause_step(&transaction, &execution).expect("pause"));
        transaction.commit().expect("commit");
        let saved = super::super::step_state::load_paused_step(&db, &execution)
            .expect("load")
            .expect("saved");
        assert_eq!(saved.proposals.len(), 1);
        app.transport()
            .resume_step(saved, StepBinding { context, policy });

        let (source, report) = app
            .publish_stage(&project, root.path(), &execution)
            .expect("publish");
        assert_eq!(
            source,
            crate::orchestration::mandate::guard::WriteSource::SkyPublication
        );
        assert_eq!(report.published, ["rounding"]);
        let found = app
            .run_companion_tool(
                &project,
                root.path(),
                "after",
                "c1",
                COMPANION_SKY_SEARCH,
                &json!({"queries": [{"type": "docs", "query": "discounts subtotal"}]}),
            )
            .expect("search");
        assert!(
            texts(&found).contains(&"Discounts never exceed the order subtotal.".to_owned()),
            "{found}"
        );
    }

    #[test]
    fn shutdown_is_idempotent_and_blocks_post_shutdown_watchers_and_open_rebuild() {
        let workspace = workspace_with_two_verified_stars();
        let data = tempfile::tempdir().unwrap();
        let service = PersistenceService::initialize(data.path()).unwrap();
        let project_id = project(&service, workspace.path());
        let app = Arc::new(SkyApp::new_with(service.database_path(), None, false));
        app.attach_persistence(service.clone());

        app.shutdown();
        app.shutdown();

        assert!(app.is_shutting_down());
        app.activate_project_on_open(&project_id, workspace.path());
        assert!(
            !app.start_head_watcher(&project_id, workspace.path())
                .unwrap()
        );
        assert!(!app.start_human_edit_watcher(&project_id, workspace.path()));
        assert!(
            app.record_observatory_file_change(&project_id, workspace.path(), "billing/order.md",)
                .is_empty()
        );
        assert!(!app.is_project_indexing(&project_id));
        assert!(!app.is_head_watcher_active(&project_id));
        assert!(!app.is_human_edit_watcher_active(&project_id));
        assert!(!app.is_head_worker_running());
        assert!(!app.is_human_edit_worker_running());
    }
}
