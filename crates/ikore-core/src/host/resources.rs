//! Host resource monitoring (`I38`, `I39`) and safe Job-Object termination (`I40`, `N120`, `N45`).
//!
//! - Light mode samples system RAM and tracked Job Objects continuously (default 1000 ms).
//! - Detailed mode collects per-process breakdown + out-of-job owners (app, Ollama, `ikore-mcp`)
//!   **only** when at least one [`ResourceView`] subscriber is open (default 500 ms), sharing
//!   one in-flight/cached sample across concurrent readers.
//! - Memory is always reported **per owner**, never summed into an app-wide grand total (`N119`).
//! - Termination always revalidates `ProcessIdentity { pid, creation_time_100ns, execution_id,
//!   agent_id }` and ends processes strictly via their Job Object (`ProcessTreeJob::terminate()`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

pub use ikore_terminal::{MemoryMetric, ProcessIdentity, SystemMemory};
use ikore_terminal::{
    NativeResourceProbe, OsResourceProbe, ProcessTreeJob, RawProcessEntry, compute_cpu_percent,
    filter_descendants_by_creation_time,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::Limits;
use crate::persistence_service::{
    CancelPulsationJobsRequest, PersistenceService, PersistenceServiceError as Error,
};

/// Color band derived from the 0B baseline thresholds (`M2`, `M3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceBand {
    #[default]
    Green,
    Amber,
    Red,
}

impl ResourceBand {
    #[must_use]
    pub fn for_free_ram(memory: SystemMemory, limits: Limits) -> Self {
        if memory.total_bytes == 0 {
            return Self::Green;
        }
        let free_pct_x100 =
            (u128::from(memory.available_bytes) * 100) / u128::from(memory.total_bytes);
        if free_pct_x100 < u128::from(limits.ram_reserve_percent) {
            Self::Red
        } else if free_pct_x100 < u128::from(limits.ram_amber_percent) {
            Self::Amber
        } else {
            Self::Green
        }
    }

    #[must_use]
    pub fn for_load(active: u32, cap: u32, limits: Limits) -> Self {
        if cap == 0 {
            return Self::Red;
        }
        let load_pct = (u64::from(active) * 100) / u64::from(cap);
        if load_pct >= u64::from(limits.load_red_percent) {
            Self::Red
        } else if load_pct >= u64::from(limits.load_amber_percent) {
            Self::Amber
        } else {
            Self::Green
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerKind {
    App,
    Execution,
    Sky,
    Ollama,
    McpBridge,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessResourceRow {
    pub identity: ProcessIdentity,
    pub exe_name: String,
    pub cpu_percent: f64,
    pub working_set_bytes: u64,
    pub private_bytes: u64,
}

/// Resource usage of a single owner. Memory is NEVER summed across distinct owners (`N119`, `I39`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnerResourceUsage {
    pub owner_id: String,
    pub kind: OwnerKind,
    pub label: String,
    pub project_id: Option<String>,
    pub execution_id: Option<String>,
    pub agent_id: Option<String>,
    pub background: bool,
    pub active_processes: u32,
    pub cpu_percent: f64,
    pub working_set_bytes: u64,
    pub private_bytes: u64,
    pub processes: Vec<ProcessResourceRow>,
}

/// Light continuous resource snapshot used by unified admission (`I38`, `I39`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightResourceSnapshot {
    pub sampled_at_ms: i64,
    pub memory_metric: MemoryMetric,
    pub memory_metric_header: String,
    pub system_memory: SystemMemory,
    pub ram_band: ResourceBand,
    pub load_band: ResourceBand,
    pub active_cli_units: u32,
    pub active_cpu_units: u32,
    pub global_cli_cap: u32,
    pub cpu_knee_warning: bool,
    pub owners: Vec<OwnerResourceUsage>,
}

/// Detailed snapshot collected strictly when a [`ResourceView`] subscriber is alive (`I39`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DetailedResourceSnapshot {
    pub light: LightResourceSnapshot,
    pub external_owners: Vec<OwnerResourceUsage>,
}

/// Externally registered Job Object (used by both `TerminalService` and load harnesses like `R12`).
#[derive(Clone)]
pub struct TrackedJobRegistration {
    pub owner_id: String,
    pub label: String,
    pub project_id: String,
    pub execution_id: String,
    pub agent_id: Option<String>,
    pub identity: ProcessIdentity,
    pub job: Arc<ProcessTreeJob>,
    pub background: bool,
}

/// RAII subscriber guard enabling detailed per-process sampling while alive (`I39`).
pub struct ResourceView {
    subscribers: Arc<AtomicUsize>,
}

impl Drop for ResourceView {
    fn drop(&mut self) {
        self.subscribers.fetch_sub(1, Ordering::AcqRel);
    }
}

struct CachedLight {
    sampled_at_ms: i64,
    snapshot: LightResourceSnapshot,
}

struct DetailedFlight {
    in_flight: bool,
    sampled_at_ms: Option<i64>,
    cached: Option<Arc<DetailedResourceSnapshot>>,
}

/// Host resource monitor with injectable probe and clock (`I38`, `I39`).
pub struct ResourceMonitor {
    probe: Mutex<Arc<dyn NativeResourceProbe>>,
    metric: Mutex<MemoryMetric>,
    subscribers: Arc<AtomicUsize>,
    registered_jobs: Mutex<HashMap<String, TrackedJobRegistration>>,
    prev_owner_cpu: Mutex<HashMap<String, (i64, u64)>>,
    prev_pid_cpu: Mutex<HashMap<u32, (i64, u64)>>,
    light_cache: Mutex<Option<CachedLight>>,
    detailed_flight: Mutex<DetailedFlight>,
    detailed_done: Condvar,
}

impl Default for ResourceMonitor {
    fn default() -> Self {
        Self {
            probe: Mutex::new(Arc::new(OsResourceProbe)),
            metric: Mutex::new(MemoryMetric::WorkingSet),
            subscribers: Arc::new(AtomicUsize::new(0)),
            registered_jobs: Mutex::new(HashMap::new()),
            prev_owner_cpu: Mutex::new(HashMap::new()),
            prev_pid_cpu: Mutex::new(HashMap::new()),
            light_cache: Mutex::new(None),
            detailed_flight: Mutex::new(DetailedFlight {
                in_flight: false,
                sampled_at_ms: None,
                cached: None,
            }),
            detailed_done: Condvar::new(),
        }
    }
}

impl ResourceMonitor {
    pub fn set_probe(&self, probe: Arc<dyn NativeResourceProbe>) {
        *self.probe.lock().unwrap_or_else(PoisonError::into_inner) = probe;
        *self
            .light_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let mut detailed = self
            .detailed_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        detailed.sampled_at_ms = None;
        detailed.cached = None;
    }

    pub fn probe(&self) -> Arc<dyn NativeResourceProbe> {
        Arc::clone(&self.probe.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn set_memory_metric(&self, metric: MemoryMetric) {
        *self.metric.lock().unwrap_or_else(PoisonError::into_inner) = metric;
    }

    #[must_use]
    pub fn memory_metric(&self) -> MemoryMetric {
        *self.metric.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn detailed_subscriber_count(&self) -> usize {
        self.subscribers.load(Ordering::Acquire)
    }

    /// Opens a detailed telemetry view. While at least one guard is held, `sample_detailed` runs.
    #[must_use]
    pub fn open_view(&self) -> ResourceView {
        self.subscribers.fetch_add(1, Ordering::AcqRel);
        ResourceView {
            subscribers: Arc::clone(&self.subscribers),
        }
    }

    pub fn register_job(&self, registration: TrackedJobRegistration) {
        self.registered_jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(registration.owner_id.clone(), registration);
    }

    pub fn unregister_job(&self, owner_id: &str) {
        self.registered_jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(owner_id);
        self.prev_owner_cpu
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(owner_id);
    }

    pub fn registered_jobs(&self) -> Vec<TrackedJobRegistration> {
        self.registered_jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    fn cpu_for_owner(&self, owner_id: &str, now_ms: i64, cpu_100ns: u64, cores: u32) -> f64 {
        let mut prev_map = self
            .prev_owner_cpu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let pct = match prev_map.get(owner_id).copied() {
            Some((prev_ms, prev_cpu)) if now_ms > prev_ms => compute_cpu_percent(
                prev_cpu,
                cpu_100ns,
                Duration::from_millis((now_ms - prev_ms) as u64),
                cores,
            ),
            _ => 0.0,
        };
        prev_map.insert(owner_id.to_owned(), (now_ms, cpu_100ns));
        pct
    }

    fn cpu_for_pid(&self, pid: u32, now_ms: i64, cpu_100ns: u64, cores: u32) -> f64 {
        let mut prev_map = self
            .prev_pid_cpu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let pct = match prev_map.get(&pid).copied() {
            Some((prev_ms, prev_cpu)) if now_ms > prev_ms => compute_cpu_percent(
                prev_cpu,
                cpu_100ns,
                Duration::from_millis((now_ms - prev_ms) as u64),
                cores,
            ),
            _ => 0.0,
        };
        prev_map.insert(pid, (now_ms, cpu_100ns));
        pct
    }

    /// Samples system RAM and tracked Job Objects, respecting `limits.light_sample_interval_ms`.
    pub fn sample_light(
        &self,
        now_ms: i64,
        limits: Limits,
        active_jobs: &[TrackedJobRegistration],
        active_cli_units: u32,
    ) -> LightResourceSnapshot {
        {
            let cache = self
                .light_cache
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(cached) = cache.as_ref()
                && now_ms.saturating_sub(cached.sampled_at_ms)
                    < limits.light_sample_interval_ms as i64
                && cached.snapshot.active_cli_units == active_cli_units
                && cached.snapshot.global_cli_cap == limits.max_concurrent_clis
                && cached.snapshot.owners.len() == active_jobs.len()
            {
                return cached.snapshot.clone();
            }
        }
        let probe = self.probe();
        let cores = probe.logical_cores();
        let metric = self.memory_metric();
        let system_memory = probe.system_memory().unwrap_or_default();
        let mut owners = Vec::with_capacity(active_jobs.len());
        let mut active_cpu_units = 0u32;
        for reg in active_jobs {
            let Ok(sample) = probe.sample_job_light(&reg.job) else {
                continue;
            };
            let cpu_percent =
                self.cpu_for_owner(&reg.owner_id, now_ms, sample.total_cpu_100ns, cores);
            // Count a unit as CPU-active when it consumes >= 20% of a core (M2 knee threshold).
            if cpu_percent >= 20.0 {
                active_cpu_units = active_cpu_units.saturating_add(1);
            }
            owners.push(OwnerResourceUsage {
                owner_id: reg.owner_id.clone(),
                kind: OwnerKind::Execution,
                label: reg.label.clone(),
                project_id: Some(reg.project_id.clone()),
                execution_id: Some(reg.execution_id.clone()),
                agent_id: reg.agent_id.clone(),
                background: reg.background,
                active_processes: sample.active_processes,
                cpu_percent,
                working_set_bytes: sample.working_set_bytes,
                private_bytes: sample.private_bytes,
                processes: Vec::new(),
            });
        }
        let ram_band = ResourceBand::for_free_ram(system_memory, limits);
        let load_band =
            ResourceBand::for_load(active_cli_units, limits.max_concurrent_clis, limits);
        let snapshot = LightResourceSnapshot {
            sampled_at_ms: now_ms,
            memory_metric: metric,
            memory_metric_header: metric.header_label().to_owned(),
            system_memory,
            ram_band,
            load_band,
            active_cli_units,
            active_cpu_units,
            global_cli_cap: limits.max_concurrent_clis,
            cpu_knee_warning: active_cpu_units >= limits.cpu_warning_active_units,
            owners,
        };
        *self
            .light_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(CachedLight {
            sampled_at_ms: now_ms,
            snapshot: snapshot.clone(),
        });
        snapshot
    }

    /// Detailed per-process sample (`I38`, `I39`).
    ///
    /// Returns `None` with **zero** probe calls when no [`ResourceView`] subscriber is open.
    /// Concurrent readers coalesce onto a single in-flight probe and share the same `Arc` within
    /// `limits.detailed_sample_interval_ms`.
    pub fn sample_detailed(
        &self,
        now_ms: i64,
        limits: Limits,
        active_jobs: &[TrackedJobRegistration],
        active_cli_units: u32,
    ) -> Option<Arc<DetailedResourceSnapshot>> {
        if self.detailed_subscriber_count() == 0 {
            return None;
        }
        {
            let mut flight = self
                .detailed_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            loop {
                if let Some(sampled_at) = flight.sampled_at_ms
                    && now_ms.saturating_sub(sampled_at) < limits.detailed_sample_interval_ms as i64
                    && let Some(cached) = flight.cached.as_ref()
                {
                    return Some(Arc::clone(cached));
                }
                if !flight.in_flight {
                    flight.in_flight = true;
                    break;
                }
                flight = self
                    .detailed_done
                    .wait(flight)
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(cached) = flight.cached.as_ref() {
                    return Some(Arc::clone(cached));
                }
            }
        }

        // Perform exactly one detailed probe outside the flight lock.
        let snapshot =
            Arc::new(self.collect_detailed(now_ms, limits, active_jobs, active_cli_units));

        {
            let mut flight = self
                .detailed_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            flight.in_flight = false;
            flight.sampled_at_ms = Some(now_ms);
            flight.cached = Some(Arc::clone(&snapshot));
            self.detailed_done.notify_all();
        }
        Some(snapshot)
    }

    fn collect_detailed(
        &self,
        now_ms: i64,
        limits: Limits,
        active_jobs: &[TrackedJobRegistration],
        active_cli_units: u32,
    ) -> DetailedResourceSnapshot {
        let probe = self.probe();
        let cores = probe.logical_cores();
        let metric = self.memory_metric();
        let system_memory = probe.system_memory().unwrap_or_default();
        let mut owners = Vec::with_capacity(active_jobs.len());
        let mut tracked_pids = std::collections::HashSet::new();
        let mut active_cpu_units = 0u32;

        for reg in active_jobs {
            let Ok(detailed) = probe.sample_job_detailed(&reg.job) else {
                continue;
            };
            let cpu_percent =
                self.cpu_for_owner(&reg.owner_id, now_ms, detailed.light.total_cpu_100ns, cores);
            if cpu_percent >= 20.0 {
                active_cpu_units = active_cpu_units.saturating_add(1);
            }
            let processes = detailed
                .processes
                .into_iter()
                .map(|entry| {
                    tracked_pids.insert(entry.pid);
                    let proc_cpu = self.cpu_for_pid(entry.pid, now_ms, entry.cpu_time_100ns, cores);
                    ProcessResourceRow {
                        identity: ProcessIdentity {
                            pid: entry.pid,
                            creation_time_100ns: entry.creation_time_100ns,
                            execution_id: reg.execution_id.clone(),
                            agent_id: reg.agent_id.clone(),
                        },
                        exe_name: entry.exe_name,
                        cpu_percent: proc_cpu,
                        working_set_bytes: entry.working_set_bytes,
                        private_bytes: entry.private_bytes,
                    }
                })
                .collect();
            owners.push(OwnerResourceUsage {
                owner_id: reg.owner_id.clone(),
                kind: OwnerKind::Execution,
                label: reg.label.clone(),
                project_id: Some(reg.project_id.clone()),
                execution_id: Some(reg.execution_id.clone()),
                agent_id: reg.agent_id.clone(),
                background: reg.background,
                active_processes: detailed.light.active_processes,
                cpu_percent,
                working_set_bytes: detailed.light.working_set_bytes,
                private_bytes: detailed.light.private_bytes,
                processes,
            });
        }

        let table = probe.sample_process_table().unwrap_or_default();
        let external_owners = self.collect_external_owners(now_ms, cores, &table, &tracked_pids);

        let ram_band = ResourceBand::for_free_ram(system_memory, limits);
        let load_band =
            ResourceBand::for_load(active_cli_units, limits.max_concurrent_clis, limits);
        let light = LightResourceSnapshot {
            sampled_at_ms: now_ms,
            memory_metric: metric,
            memory_metric_header: metric.header_label().to_owned(),
            system_memory,
            ram_band,
            load_band,
            active_cli_units,
            active_cpu_units,
            global_cli_cap: limits.max_concurrent_clis,
            cpu_knee_warning: active_cpu_units >= limits.cpu_warning_active_units,
            owners,
        };
        DetailedResourceSnapshot {
            light,
            external_owners,
        }
    }

    fn collect_external_owners(
        &self,
        now_ms: i64,
        cores: u32,
        table: &[RawProcessEntry],
        tracked_pids: &std::collections::HashSet<u32>,
    ) -> Vec<OwnerResourceUsage> {
        let mut external = Vec::new();
        let app_pid = std::process::id();
        let app_tree = filter_descendants_by_creation_time(app_pid, table);
        if !app_tree.is_empty() {
            let mut ws = 0u64;
            let mut priv_b = 0u64;
            let mut cpu_sum = 0.0f64;
            let mut rows = Vec::new();
            for entry in app_tree {
                if tracked_pids.contains(&entry.pid) {
                    continue;
                }
                let cpu = self.cpu_for_pid(entry.pid, now_ms, entry.cpu_time_100ns, cores);
                ws = ws.saturating_add(entry.working_set_bytes);
                priv_b = priv_b.saturating_add(entry.private_bytes);
                cpu_sum += cpu;
                rows.push(ProcessResourceRow {
                    identity: ProcessIdentity {
                        pid: entry.pid,
                        creation_time_100ns: entry.creation_time_100ns,
                        execution_id: "ikore-app".to_owned(),
                        agent_id: None,
                    },
                    exe_name: entry.exe_name,
                    cpu_percent: cpu,
                    working_set_bytes: entry.working_set_bytes,
                    private_bytes: entry.private_bytes,
                });
            }
            external.push(OwnerResourceUsage {
                owner_id: "app:ikore".to_owned(),
                kind: OwnerKind::App,
                label: "Ikore".to_owned(),
                project_id: None,
                execution_id: None,
                agent_id: None,
                background: false,
                active_processes: rows.len() as u32,
                cpu_percent: cpu_sum.min(f64::from(cores) * 100.0),
                working_set_bytes: ws,
                private_bytes: priv_b,
                processes: rows,
            });
        }

        // Separate per-owner entries for Ollama and any untracked `ikore-mcp` bridge processes (`I38`).
        for (needle, kind, owner_id, label) in [
            ("ollama", OwnerKind::Ollama, "subsystem:ollama", "Ollama"),
            (
                "ikore-mcp",
                OwnerKind::McpBridge,
                "subsystem:mcp-bridge",
                "MCP bridge",
            ),
        ] {
            let matched: Vec<&RawProcessEntry> = table
                .iter()
                .filter(|entry| {
                    !tracked_pids.contains(&entry.pid)
                        && entry.exe_name.to_ascii_lowercase().contains(needle)
                })
                .collect();
            if matched.is_empty() {
                continue;
            }
            let mut ws = 0u64;
            let mut priv_b = 0u64;
            let mut cpu_sum = 0.0f64;
            let mut rows = Vec::new();
            for entry in matched {
                let cpu = self.cpu_for_pid(entry.pid, now_ms, entry.cpu_time_100ns, cores);
                ws = ws.saturating_add(entry.working_set_bytes);
                priv_b = priv_b.saturating_add(entry.private_bytes);
                cpu_sum += cpu;
                rows.push(ProcessResourceRow {
                    identity: ProcessIdentity {
                        pid: entry.pid,
                        creation_time_100ns: entry.creation_time_100ns,
                        execution_id: owner_id.to_owned(),
                        agent_id: None,
                    },
                    exe_name: entry.exe_name.clone(),
                    cpu_percent: cpu,
                    working_set_bytes: entry.working_set_bytes,
                    private_bytes: entry.private_bytes,
                });
            }
            external.push(OwnerResourceUsage {
                owner_id: owner_id.to_owned(),
                kind,
                label: label.to_owned(),
                project_id: None,
                execution_id: None,
                agent_id: None,
                background: false,
                active_processes: rows.len() as u32,
                cpu_percent: cpu_sum.min(f64::from(cores) * 100.0),
                working_set_bytes: ws,
                private_bytes: priv_b,
                processes: rows,
            });
        }
        external
    }
}

/// Refusal reason for safe process termination (`I40`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminationRefusal {
    IdentityChanged,
    AlreadyExited,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TerminationOutcome {
    Cancelled {
        execution_id: String,
    },
    Refused {
        reason: TerminationRefusal,
        message: String,
    },
}

/// Phase-1 preview entry for two-phase bulk termination (`I40`, `N120`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkTerminationEntry {
    pub identity: ProcessIdentity,
    pub label: String,
    pub still_valid: bool,
    pub refusal_preview: Option<String>,
}

/// Phase-1 plan listing every execution affected before any cancellation happens (`I40`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkTerminationPlan {
    pub plan_id: String,
    pub entries: Vec<BulkTerminationEntry>,
}

/// Phase-2 execution outcome for each target in a [`BulkTerminationPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkTerminationReport {
    pub plan_id: String,
    pub outcomes: Vec<(ProcessIdentity, TerminationOutcome)>,
}

/// Subsystems shown in the resource manager with a "Restart" action (`I40`, `N120`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubsystemKind {
    Sky,
    Ollama,
    McpBridge,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubsystemRestartOutcome {
    Restarted {
        subsystem: SubsystemKind,
        message: String,
    },
    Unsupported {
        subsystem: SubsystemKind,
        message: String,
    },
}

impl PersistenceService {
    /// Opens a detailed telemetry subscription guard (`I39`). Without a live guard,
    /// `sample_resources_detailed` performs zero detailed OS calls.
    #[must_use]
    pub fn open_resource_view(&self) -> ResourceView {
        self.host.resources.open_view()
    }

    /// `(free, total)` bytes of the disk that holds `path`, or nothing when it cannot be read.
    #[must_use]
    pub fn disk_space(&self, path: &std::path::Path) -> Option<(u64, u64)> {
        self.host.space_of(path)
    }

    pub fn register_tracked_job(&self, registration: TrackedJobRegistration) {
        self.host.resources.register_job(registration);
    }

    pub fn unregister_tracked_job(&self, owner_id: &str) {
        self.host.resources.unregister_job(owner_id);
    }

    fn all_active_tracked_jobs(&self) -> Vec<TrackedJobRegistration> {
        let mut jobs = self.host.resources.registered_jobs();
        if let Some(terminal) = self
            .terminal_service
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            for tracked in terminal.active_tracked_jobs() {
                jobs.push(TrackedJobRegistration {
                    owner_id: format!("terminal:{}", tracked.run_id),
                    label: tracked
                        .agent_id
                        .clone()
                        .unwrap_or_else(|| tracked.run_id.clone()),
                    project_id: tracked.project_id,
                    execution_id: tracked.execution_id,
                    agent_id: tracked.agent_id,
                    identity: tracked.identity,
                    job: tracked.job,
                    background: tracked.background,
                });
            }
        }
        jobs
    }

    /// How many CLIs work now and how many may at once. Counting starts no measurement.
    pub fn cli_units(&self) -> (u32, u32) {
        let active = self.all_active_tracked_jobs().len();
        (
            u32::try_from(active).unwrap_or(u32::MAX),
            self.host.limits().max_concurrent_clis,
        )
    }

    pub fn sample_resources_light(&self, active_cli_units: u32) -> LightResourceSnapshot {
        let now_ms = self.clock.now().timestamp_millis();
        let limits = self.host.limits();
        let active_jobs = self.all_active_tracked_jobs();
        self.host
            .resources
            .sample_light(now_ms, limits, &active_jobs, active_cli_units)
    }

    pub fn sample_resources_detailed(&self) -> Option<Arc<DetailedResourceSnapshot>> {
        if self.host.resources.detailed_subscriber_count() == 0 {
            return None;
        }
        let now_ms = self.clock.now().timestamp_millis();
        let limits = self.host.limits();
        let active_jobs = self.all_active_tracked_jobs();
        let active_cli_units = active_jobs.len().min(u32::MAX as usize) as u32;
        self.host
            .resources
            .sample_detailed(now_ms, limits, &active_jobs, active_cli_units)
    }

    fn revalidate_target(
        &self,
        target: &ProcessIdentity,
    ) -> Result<TrackedJobRegistration, (TerminationRefusal, String)> {
        let jobs = self.all_active_tracked_jobs();
        let Some(matched) = jobs.into_iter().find(|reg| {
            reg.execution_id == target.execution_id
                && (target.agent_id.is_none() || reg.agent_id == target.agent_id)
        }) else {
            return Err((
                TerminationRefusal::AlreadyExited,
                "Process has already exited.".to_owned(),
            ));
        };
        // Check tracked identity first (covers execution/agent/pid/creation_time divergence).
        if matched.identity != *target {
            return Err((
                TerminationRefusal::IdentityChanged,
                "Refresh before trying again".to_owned(),
            ));
        }
        // Re-read live OS process identity via the injectable probe (`I40`).
        let probe = self.host.resources.probe();
        let live = probe
            .read_process_identity(target.pid)
            .ok()
            .flatten()
            .filter(|id| id.alive);
        let Some(live) = live else {
            return Err((
                TerminationRefusal::AlreadyExited,
                "Process has already exited.".to_owned(),
            ));
        };
        if live.creation_time_100ns != target.creation_time_100ns {
            return Err((
                TerminationRefusal::IdentityChanged,
                "Refresh before trying again".to_owned(),
            ));
        }
        Ok(matched)
    }

    /// Safely terminates one execution/agent process strictly via its Job Object and invokes
    /// existing execution cancellation (`N45`, `N120`, `I40`).
    ///
    /// Never calls `TerminateProcess` by PID. Refuses with `"Refresh before trying again"`
    /// if the PID was reused or identity diverged, and refuses without panic if already exited.
    pub fn terminate_execution_process(
        &self,
        target: &ProcessIdentity,
    ) -> Result<TerminationOutcome, Error> {
        let matched = match self.revalidate_target(target) {
            Ok(reg) => reg,
            Err((reason, message)) => {
                return Ok(TerminationOutcome::Refused { reason, message });
            }
        };
        // Terminate exclusively via the Job Object handle (`I40`).
        matched.job.terminate();
        self.unregister_tracked_job(&matched.owner_id);
        // Trigger existing cancellation so files stay intact and diff/undo remain valid (`N45`).
        let is_pulsation: bool = self
            .connection()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pulsations WHERE id=?1)",
                [&target.execution_id],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if is_pulsation {
            let _ = self.cancel_pulsation_jobs(CancelPulsationJobsRequest {
                pulsation_id: target.execution_id.clone(),
            });
        } else {
            self.request_job_cancellation(&target.execution_id);
        }
        self.clear_execution_admission_state(&target.execution_id);
        self.wake_scheduler();
        Ok(TerminationOutcome::Cancelled {
            execution_id: target.execution_id.clone(),
        })
    }

    /// Phase 1 of two-phase bulk termination (`I40`, `N120`): lists every affected execution
    /// without terminating anything.
    #[must_use]
    pub fn plan_bulk_termination(&self, targets: &[ProcessIdentity]) -> BulkTerminationPlan {
        let entries = targets
            .iter()
            .map(|target| match self.revalidate_target(target) {
                Ok(matched) => BulkTerminationEntry {
                    identity: target.clone(),
                    label: matched.label,
                    still_valid: true,
                    refusal_preview: None,
                },
                Err((_, message)) => BulkTerminationEntry {
                    identity: target.clone(),
                    label: target.execution_id.clone(),
                    still_valid: false,
                    refusal_preview: Some(message),
                },
            })
            .collect();
        BulkTerminationPlan {
            plan_id: Uuid::new_v4().to_string(),
            entries,
        }
    }

    /// Phase 2 of two-phase bulk termination (`I40`, `N120`): revalidates and acts on each
    /// entry independently (Lesson 1: one stale entry refuses cleanly without aborting others).
    pub fn confirm_bulk_termination(
        &self,
        plan: &BulkTerminationPlan,
    ) -> Result<BulkTerminationReport, Error> {
        let mut outcomes = Vec::with_capacity(plan.entries.len());
        for entry in &plan.entries {
            let outcome = self.terminate_execution_process(&entry.identity)?;
            outcomes.push((entry.identity.clone(), outcome));
        }
        Ok(BulkTerminationReport {
            plan_id: plan.plan_id.clone(),
            outcomes,
        })
    }

    /// "Restart" action for Sky, MCP bridge, and Ollama (`I40`, `N120`).
    /// Only restarts subsystems whose process/listener is owned by Ikore; external services
    /// without an in-app owner return `Unsupported` (`F28-Q28`).
    pub fn restart_subsystem(
        &self,
        subsystem: SubsystemKind,
    ) -> Result<SubsystemRestartOutcome, Error> {
        match subsystem {
            SubsystemKind::Sky => {
                crate::sky_host::app::restart_sky_app(self.database_path(), self.clone());
                Ok(SubsystemRestartOutcome::Restarted {
                    subsystem,
                    message: "Sky runtime restarted.".to_owned(),
                })
            }
            SubsystemKind::McpBridge => {
                let sky = crate::sky_host::app::sky_app(self.database_path());
                sky.attach_persistence(self.clone());
                match sky.restart_listener() {
                    Ok(true) => Ok(SubsystemRestartOutcome::Restarted {
                        subsystem,
                        message: "MCP bridge listener restarted.".to_owned(),
                    }),
                    Ok(false) => Ok(SubsystemRestartOutcome::Unsupported {
                        subsystem,
                        message: "MCP named-pipe listener is only active on Windows.".to_owned(),
                    }),
                    Err(error) => Err(Error::Io(error)),
                }
            }
            SubsystemKind::Ollama => Ok(SubsystemRestartOutcome::Unsupported {
                subsystem,
                message: "Ollama is an external service not owned by Ikore; restart Ollama outside the app.".to_owned(),
            }),
        }
    }
}
