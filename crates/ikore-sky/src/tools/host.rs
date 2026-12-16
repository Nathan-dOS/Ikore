//! The explicit host of the Sky tools (`4-Q49`): attached project indexes pinned to a
//! generation, the shared step states, the bounded search pool, the embedding provider, and the
//! sink of tool uses and traces written by the host's batched writer (`E5`, `E8`, `E9`).
//!
//! Every tool function receives this object. Nothing about a project or a step is found by
//! convention: the host attaches the project and opens the step before any call.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

use super::{ExecutionId, StepRegistration, StepStateStore, ToolErrorCode, ToolErrorEnvelope};
use crate::index::{
    EmbeddingProvider, GenerationIdentity, IndexError, IndexErrorCode, SkyIndexHandle,
    open_sky_index, rebuild_index,
};
use crate::observatory::{ConstellationId, ConstellationType, issue_constellation_id};
use crate::search::{
    GenerationSnapshot, SearchConfig, SearchSource, SearchTraceRecord, default_search_config,
};

/// What the host supplies to attach one project's Sky (`4-Q49`, `ST-R02`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSkySetup {
    pub project_id: String,
    pub checkout_root: PathBuf,
    /// Directory holding `sky/<project_id>.sqlite`.
    pub index_data_dir: PathBuf,
    pub branch_ref: String,
    pub head_oid: String,
    /// The project's pulsations, newest first; a `recent` query takes its window (`ST-R02`).
    pub recent_pulsations: Vec<String>,
}

#[derive(Debug)]
struct BindingState {
    snapshot: Arc<GenerationSnapshot>,
    recent_pulsations: Vec<String>,
    changed_files: Vec<String>,
}

/// One attached project: its checkout, its index, and the generation every call reads (`E9`).
#[derive(Debug)]
pub struct ProjectBinding {
    project_id: String,
    checkout_root: PathBuf,
    handle: SkyIndexHandle,
    state: RwLock<BindingState>,
}

impl ProjectBinding {
    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn checkout_root(&self) -> &std::path::Path {
        &self.checkout_root
    }

    pub fn handle(&self) -> &SkyIndexHandle {
        &self.handle
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, BindingState> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The generation the next call reads.
    pub fn generation(&self) -> GenerationIdentity {
        self.read().snapshot.generation().clone()
    }

    /// A search source over the pinned generation with the host's per-request state (`4-Q40`).
    pub fn source(&self) -> SearchSource {
        let state = self.read();
        SearchSource::with_snapshot(
            &self.handle,
            Arc::clone(&state.snapshot),
            Some(self.checkout_root.clone()),
            state.changed_files.clone(),
            state.recent_pulsations.clone(),
        )
    }
}

/// The bounded search pool of `E5`: at most `max_concurrent` computations, and a call that
/// waits longer than `queue_timeout` is refused with `sky_busy` before any debit.
#[derive(Debug)]
pub struct SearchPool {
    max_concurrent: usize,
    queue_timeout: Duration,
    active: Mutex<usize>,
    freed: Condvar,
}

/// A held slot of the [`SearchPool`]; dropping it frees the slot, on success, error, or panic.
#[derive(Debug)]
pub struct PoolSlot<'a> {
    pool: &'a SearchPool,
}

impl Drop for PoolSlot<'_> {
    fn drop(&mut self) {
        let mut active = self.pool.lock();
        *active = active.saturating_sub(1);
        self.pool.freed.notify_one();
    }
}

impl SearchPool {
    pub fn new(max_concurrent: usize, queue_timeout: Duration) -> Self {
        Self {
            max_concurrent: max_concurrent.max(1),
            queue_timeout,
            active: Mutex::new(0),
            freed: Condvar::new(),
        }
    }

    /// `max(2, min(8, logical cores / 2))` slots and a 2,000 ms wait (`E5`).
    pub fn for_this_machine() -> Self {
        let cores = std::thread::available_parallelism().map_or(2, std::num::NonZero::get);
        Self::new((cores / 2).clamp(2, 8), Duration::from_millis(2_000))
    }

    fn lock(&self) -> MutexGuard<'_, usize> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent
    }

    /// Takes a slot, waiting at most the queue timeout; `sky_busy` when none frees up (`E5`).
    pub fn acquire(&self) -> Result<PoolSlot<'_>, ToolErrorEnvelope> {
        let deadline = Instant::now() + self.queue_timeout;
        let mut active = self.lock();
        while *active >= self.max_concurrent {
            let now = Instant::now();
            if now >= deadline {
                return Err(ToolErrorEnvelope::of(ToolErrorCode::SkyBusy));
            }
            active = self
                .freed
                .wait_timeout(active, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *active += 1;
        Ok(PoolSlot { pool: self })
    }
}

/// Whether a tool call was served or refused, for `capability_uses` (`E8`, `ST-R04`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolUseOutcome {
    Allowed,
    Refused(ToolErrorCode),
}

/// One tool use the host's batched writer records: the capability use and, for a search,
/// one trace per admitted query, never the query text, `fp`, or code (`E8`, `SS-R16`).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolUseRecord {
    pub project_id: String,
    pub execution_id: String,
    pub executor_id: String,
    pub tool: String,
    /// The grant identifiers the call needed (`ADR-043`).
    pub capabilities: Vec<String>,
    pub outcome: ToolUseOutcome,
    pub traces: Vec<SearchTraceRecord>,
}

/// Receives tool uses; the host implementation queues them on the `E8` writer, which blocks
/// (back-pressure) rather than dropping a record.
pub trait ToolUseSink: Send + Sync {
    fn submit(&self, record: ToolUseRecord);
}

/// The one shared reservation of a new note's path in a checkout (`E3`, `ST-R14`).
#[derive(Debug, Clone)]
struct PathReservation {
    constellation: ConstellationId,
    constellation_type: ConstellationType,
    region: Option<String>,
    holders: HashSet<ExecutionId>,
}

/// Callback invoked while a [`SearchPool`] slot is actively held during `search`.
pub type SearchPoolObserver = Arc<dyn Fn(&str) + Send + Sync>;

/// The explicit host of the Sky tools (`4-Q49`).
pub struct SkyToolHost {
    reservations: Mutex<HashMap<(String, String), PathReservation>>,
    states: StepStateStore,
    projects: RwLock<HashMap<String, Arc<ProjectBinding>>>,
    provider: Mutex<Option<Box<dyn EmbeddingProvider + Send>>>,
    search_config: SearchConfig,
    pool: SearchPool,
    sink: Option<Arc<dyn ToolUseSink>>,
    pool_observer: Option<SearchPoolObserver>,
}

impl std::fmt::Debug for SkyToolHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SkyToolHost")
            .field("projects", &self.attached_projects())
            .field("pool", &self.pool)
            .finish_non_exhaustive()
    }
}

impl Default for SkyToolHost {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn index_tool_error(error: &IndexError) -> ToolErrorEnvelope {
    match error.code {
        IndexErrorCode::UnsupportedObservatoryFormat => {
            ToolErrorEnvelope::of(ToolErrorCode::UnsupportedObservatoryFormat)
        }
        _ => ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable),
    }
}

impl SkyToolHost {
    /// A host with no project, no provider (searches degrade to lexical), and its own states.
    pub fn new() -> Self {
        Self::with_states(StepStateStore::default())
    }

    /// A host over step states shared with the execution registry (`E3`).
    pub fn with_states(states: StepStateStore) -> Self {
        Self {
            reservations: Mutex::new(HashMap::new()),
            states,
            projects: RwLock::new(HashMap::new()),
            provider: Mutex::new(None),
            search_config: default_search_config(),
            pool: SearchPool::for_this_machine(),
            sink: None,
            pool_observer: None,
        }
    }

    pub fn states(&self) -> &StepStateStore {
        &self.states
    }

    pub fn search_config(&self) -> &SearchConfig {
        &self.search_config
    }

    pub fn pool(&self) -> &SearchPool {
        &self.pool
    }

    /// Uses `provider` for query and document embeddings (`E7`).
    pub fn set_embedding_provider(&mut self, provider: Box<dyn EmbeddingProvider + Send>) {
        *self.provider.lock().unwrap_or_else(PoisonError::into_inner) = Some(provider);
    }

    pub fn set_search_pool(&mut self, pool: SearchPool) {
        self.pool = pool;
    }

    pub fn set_tool_use_sink(&mut self, sink: Arc<dyn ToolUseSink>) {
        self.sink = Some(sink);
    }

    /// Optional callback invoked while a [`SearchPool`] slot is actively held during `search`.
    /// Used by concurrency overlap tests (`I30`) to prove simultaneous pool execution without
    /// wall-clock timing assertions.
    pub fn set_pool_observer(&mut self, observer: SearchPoolObserver) {
        self.pool_observer = Some(observer);
    }

    pub(crate) fn notify_pool_slot_held(&self, execution_id: &str) {
        if let Some(observer) = &self.pool_observer {
            observer(execution_id);
        }
    }

    pub(crate) fn submit(&self, record: ToolUseRecord) {
        if let Some(sink) = &self.sink {
            sink.submit(record);
        }
    }

    /// Runs `apply` with the provider, if any, held for the duration (`E7`).
    pub(crate) fn with_provider<R>(
        &self,
        apply: impl FnOnce(Option<&mut dyn EmbeddingProvider>) -> R,
    ) -> R {
        let mut provider = self.provider.lock().unwrap_or_else(PoisonError::into_inner);
        match provider.as_deref_mut() {
            Some(provider) => apply(Some(provider)),
            None => apply(None),
        }
    }

    /// Rebuilds the project's index from its Markdown and pins the new generation (`SS-R01`, `E9`).
    pub fn attach_project(
        &self,
        setup: ProjectSkySetup,
    ) -> Result<GenerationIdentity, ToolErrorEnvelope> {
        std::fs::create_dir_all(&setup.index_data_dir)
            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))?;
        let mut handle = open_sky_index(&setup.index_data_dir, &setup.project_id)
            .map_err(|error| index_tool_error(&error))?;
        let generation = rebuild_index(
            &mut handle,
            &setup.checkout_root,
            &setup.branch_ref,
            &setup.head_oid,
        )
        .map_err(|error| index_tool_error(&error))?;
        handle.active_generation = Some(generation.clone());
        self.attach_generation(
            &setup.project_id,
            setup.checkout_root,
            handle,
            &generation,
            setup.recent_pulsations,
        )?;
        Ok(generation)
    }

    /// Attaches a project whose index already holds a coherent `generation` (`E9`).
    pub fn attach_generation(
        &self,
        project_id: &str,
        checkout_root: PathBuf,
        handle: SkyIndexHandle,
        generation: &GenerationIdentity,
        recent_pulsations: Vec<String>,
    ) -> Result<(), ToolErrorEnvelope> {
        let snapshot = GenerationSnapshot::load(&handle, generation)?;
        let binding = Arc::new(ProjectBinding {
            project_id: project_id.to_owned(),
            checkout_root,
            handle,
            state: RwLock::new(BindingState {
                snapshot,
                recent_pulsations,
                changed_files: Vec::new(),
            }),
        });
        self.projects
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(project_id.to_owned(), binding);
        Ok(())
    }

    /// Pins a newer coherent generation of an attached project (`E9`, `4g`).
    pub fn publish_generation(
        &self,
        project_id: &str,
        generation: &GenerationIdentity,
    ) -> Result<(), ToolErrorEnvelope> {
        let binding = self.binding(project_id)?;
        let snapshot = GenerationSnapshot::load(&binding.handle, generation)?;
        binding
            .state
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .snapshot = snapshot;
        Ok(())
    }

    /// Replaces the project's pulsations, newest first (`ST-R02`).
    pub fn set_recent_pulsations(
        &self,
        project_id: &str,
        pulsations: Vec<String>,
    ) -> Result<(), ToolErrorEnvelope> {
        self.binding(project_id)?
            .state
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .recent_pulsations = pulsations;
        Ok(())
    }

    /// Code files changed since the pinned generation, resolved again before filters (`ST-R02`, `4-Q46`).
    pub fn set_changed_files(
        &self,
        project_id: &str,
        changed_files: Vec<String>,
    ) -> Result<(), ToolErrorEnvelope> {
        self.binding(project_id)?
            .state
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .changed_files = changed_files;
        Ok(())
    }

    /// Detaches a closed or deleted project; its steps end through the registry (`E2`).
    pub fn detach_project(&self, project_id: &str) {
        self.projects
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(project_id);
    }

    pub fn attached_projects(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .projects
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        ids.sort();
        ids
    }

    /// The attached project, or `index_unavailable` when the host has no index for it.
    pub fn binding(&self, project_id: &str) -> Result<Arc<ProjectBinding>, ToolErrorEnvelope> {
        self.projects
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(project_id)
            .cloned()
            .ok_or_else(|| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))
    }

    pub(crate) fn is_attached(&self, project_id: &str) -> bool {
        self.projects
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(project_id)
    }

    /// Reserves a new note's path for `holder`, sharing the ID with compatible concurrent
    /// creations; another type or Region gets `constellation_conflict` (`ST-R14`, `E3`).
    pub(crate) fn reserve_path(
        &self,
        project_id: &str,
        relative_path: &str,
        constellation_type: ConstellationType,
        region: Option<&str>,
        holder: &ExecutionId,
    ) -> Result<ConstellationId, ToolErrorEnvelope> {
        let mut reservations = self
            .reservations
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let key = (project_id.to_owned(), relative_path.to_owned());
        let reservation = reservations.entry(key).or_insert_with(|| PathReservation {
            constellation: issue_constellation_id(),
            constellation_type,
            region: region.map(str::to_owned),
            holders: HashSet::new(),
        });
        if reservation.constellation_type != constellation_type
            || reservation.region.as_deref() != region
        {
            return Err(ToolErrorEnvelope::of(ToolErrorCode::ConstellationConflict));
        }
        reservation.holders.insert(holder.clone());
        Ok(reservation.constellation.clone())
    }

    /// Drops `holder` from every reservation; a path whose last holder left is free again (`ST-R14`).
    pub fn release_reservations(&self, holder: &ExecutionId) {
        self.reservations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, reservation| {
                reservation.holders.remove(holder);
                !reservation.holders.is_empty()
            });
    }

    /// Releases a path once its note is published (`ST-R14`).
    pub(crate) fn release_path(&self, project_id: &str, relative_path: &str) {
        self.reservations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(project_id.to_owned(), relative_path.to_owned()));
    }

    /// Opens a step for the tools (`4-Q54`); the registry does this when it issues a token.
    pub fn open_step(&self, registration: StepRegistration) -> Result<(), ToolErrorEnvelope> {
        self.states.open_step(registration)
    }
}
