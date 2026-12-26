//! Host safety controls shared across the pipelines and the native shell.
pub mod accounts;
pub mod admission;
pub mod agent_names;
pub mod cleanup;
pub mod close;
pub mod disk;
pub mod execution_summary;
pub mod fallback;
pub mod history_fts;
pub mod permissions;
pub mod policy;
#[cfg(windows)]
pub mod power;
pub mod quota_runtime;
pub mod recording;
pub mod resources;
pub mod summary;
pub mod timeline;
mod timeline_redaction;

#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod audit_redaction_tests;
#[cfg(test)]
mod permissions_tests;
#[cfg(test)]
mod quota_tests;
#[cfg(test)]
mod timeline_redaction_tests;
#[cfg(test)]
mod timeline_tests;

use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};
use disk::GB;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::sync::{
    Mutex, RwLock,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Limits {
    pub prevent_idle_sleep: bool,
    pub yellow_percent: u8,
    pub red_percent: u8,
    pub yellow_bytes: u64,
    pub red_bytes: u64,
    pub cache_bytes: u64,
    /// Global editable CLI ceiling (`F28-Q4` Option B; default 30 from M2 `heavy_384mb_duty20`).
    pub max_concurrent_clis: u32,
    /// Active CPU-heavy CLI threshold that triggers a non-blocking warning (M2 measured knee = 8).
    pub cpu_warning_active_units: u32,
    /// Free RAM reserve percent of total RAM (`M2` criterion = 10%, red edge).
    pub ram_reserve_percent: u8,
    /// Free RAM amber warning percent of total RAM (`M3` design choice = 25%).
    pub ram_amber_percent: u8,
    /// Load amber threshold as percent of global CLI cap (`M3` design choice = 60%).
    pub load_amber_percent: u8,
    /// Load red threshold as percent of global CLI cap (`M3` design choice = 90%).
    pub load_red_percent: u8,
    /// Continuous light resource sampling interval in ms (`M3` design choice = 1000 ms).
    pub light_sample_interval_ms: u64,
    /// Detailed per-process sampling interval in ms while `ResourceView` is open (`M3` = 500 ms).
    pub detailed_sample_interval_ms: u64,
    /// Editable machine-wide CPU hard cap percent shared by all background CLIs (`F28-Q3` = 50%).
    pub background_cpu_cap_percent: u8,
    /// Enable Windows `EcoQoS` (`PROCESS_POWER_THROTTLING_EXECUTION_SPEED`) for background CLIs (`N153`).
    pub background_eco_qos: bool,
    /// Per-account quota admission ceiling percent (`I26`, `N106`; default 90%, editable up to 100%).
    pub quota_limit_percent: u8,
    /// Grace period (ms) before an unmeasured admitted execution's pending RAM reservation expires (`G6`, `I39`).
    pub ram_reservation_grace_ms: u64,
    /// Expiration TTL (ms) for the "currently viewing execution" priority signal if not renewed (`G8`, `N78`).
    pub viewing_execution_ttl_ms: u64,
    /// Per-run ceiling (bytes) for live timed terminal recordings (`stream.cast`) before truncating
    /// cleanly with a `"recording truncated"` marker (`G9`, `N95`, `N207`, `F28-Q36`). Default 256 MiB.
    pub max_recording_bytes_per_run: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            prevent_idle_sleep: true,
            yellow_percent: 15,
            red_percent: 5,
            yellow_bytes: 50 * GB,
            red_bytes: 15 * GB,
            cache_bytes: 20 * GB,
            max_concurrent_clis: 30,
            cpu_warning_active_units: 8,
            ram_reserve_percent: 10,
            ram_amber_percent: 25,
            load_amber_percent: 60,
            load_red_percent: 90,
            light_sample_interval_ms: 1_000,
            detailed_sample_interval_ms: 500,
            background_cpu_cap_percent: 50,
            background_eco_qos: true,
            quota_limit_percent: 90,
            ram_reservation_grace_ms: 15_000,
            viewing_execution_ttl_ms: 30_000,
            max_recording_bytes_per_run: 256 * 1024 * 1024,
        }
    }
}

impl Limits {
    fn sanitize_loaded(mut self) -> Self {
        let defaults = Self::default();
        if self.cache_bytes == 0 {
            self.cache_bytes = defaults.cache_bytes;
        }
        if self.max_concurrent_clis == 0 || self.max_concurrent_clis > 256 {
            self.max_concurrent_clis = defaults.max_concurrent_clis;
        }
        if self.cpu_warning_active_units == 0 || self.cpu_warning_active_units > 256 {
            self.cpu_warning_active_units = defaults.cpu_warning_active_units;
        }
        if self.ram_reserve_percent == 0 || self.ram_reserve_percent >= 100 {
            self.ram_reserve_percent = defaults.ram_reserve_percent;
        }
        if self.ram_amber_percent > 100 || self.ram_amber_percent < self.ram_reserve_percent {
            self.ram_amber_percent = defaults.ram_amber_percent.max(self.ram_reserve_percent);
        }
        if self.load_amber_percent == 0
            || self.load_amber_percent > 100
            || self.load_red_percent == 0
            || self.load_red_percent > 100
            || self.load_amber_percent > self.load_red_percent
        {
            self.load_amber_percent = defaults.load_amber_percent;
            self.load_red_percent = defaults.load_red_percent;
        }
        if !(250..=60_000).contains(&self.light_sample_interval_ms) {
            self.light_sample_interval_ms = defaults.light_sample_interval_ms;
        }
        if !(250..=60_000).contains(&self.detailed_sample_interval_ms) {
            self.detailed_sample_interval_ms = defaults.detailed_sample_interval_ms;
        }
        if self.background_cpu_cap_percent == 0 || self.background_cpu_cap_percent > 100 {
            self.background_cpu_cap_percent = defaults.background_cpu_cap_percent;
        }
        if self.quota_limit_percent == 0 || self.quota_limit_percent > 100 {
            self.quota_limit_percent = defaults.quota_limit_percent;
        }
        if !(1_000..=300_000).contains(&self.ram_reservation_grace_ms) {
            self.ram_reservation_grace_ms = defaults.ram_reservation_grace_ms;
        }
        if !(1_000..=600_000).contains(&self.viewing_execution_ttl_ms) {
            self.viewing_execution_ttl_ms = defaults.viewing_execution_ttl_ms;
        }
        if !(1024 * 1024..=10 * GB).contains(&self.max_recording_bytes_per_run) {
            self.max_recording_bytes_per_run = defaults.max_recording_bytes_per_run;
        }
        self
    }

    pub fn validate(&self) -> Result<(), Error> {
        if self.cache_bytes == 0 {
            return Err(Error::Validation(
                "Cache size must be greater than zero.".into(),
            ));
        }
        if self.yellow_percent > 100
            || self.red_percent > self.yellow_percent
            || self.red_bytes > self.yellow_bytes
        {
            return Err(Error::Validation("Invalid disk warning thresholds.".into()));
        }
        if self.max_concurrent_clis == 0 || self.max_concurrent_clis > 256 {
            return Err(Error::Validation(
                "Global CLI limit must be between 1 and 256.".into(),
            ));
        }
        if self.cpu_warning_active_units == 0 || self.cpu_warning_active_units > 256 {
            return Err(Error::Validation(
                "CPU warning threshold must be between 1 and 256.".into(),
            ));
        }
        if self.ram_reserve_percent == 0
            || self.ram_reserve_percent >= 100
            || self.ram_amber_percent > 100
            || self.ram_amber_percent < self.ram_reserve_percent
        {
            return Err(Error::Validation("Invalid RAM warning thresholds.".into()));
        }
        if self.load_amber_percent == 0
            || self.load_amber_percent > 100
            || self.load_red_percent == 0
            || self.load_red_percent > 100
            || self.load_amber_percent > self.load_red_percent
        {
            return Err(Error::Validation("Invalid load warning thresholds.".into()));
        }
        if !(250..=60_000).contains(&self.light_sample_interval_ms)
            || !(250..=60_000).contains(&self.detailed_sample_interval_ms)
        {
            return Err(Error::Validation(
                "Resource sampling intervals must be between 250 ms and 60,000 ms.".into(),
            ));
        }
        if self.background_cpu_cap_percent == 0 || self.background_cpu_cap_percent > 100 {
            return Err(Error::Validation(
                "Background CPU cap must be between 1% and 100%.".into(),
            ));
        }
        if self.quota_limit_percent == 0 || self.quota_limit_percent > 100 {
            return Err(Error::Validation(
                "Account quota limit must be between 1% and 100%.".into(),
            ));
        }
        if !(1_000..=300_000).contains(&self.ram_reservation_grace_ms) {
            return Err(Error::Validation(
                "RAM reservation grace period must be between 1,000 ms and 300,000 ms.".into(),
            ));
        }
        if !(1_000..=600_000).contains(&self.viewing_execution_ttl_ms) {
            return Err(Error::Validation(
                "Viewing execution TTL must be between 1,000 ms and 600,000 ms.".into(),
            ));
        }
        if !(1024 * 1024..=10 * GB).contains(&self.max_recording_bytes_per_run) {
            return Err(Error::Validation(
                "Per-run recording limit must be between 1 MiB and 10 GB.".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Host {
    pub commands: crate::toolbox::approval::Checkpoints,
    closing: AtomicBool,
    cancel_on_exit: AtomicBool,
    limits: RwLock<Limits>,
    disk: Mutex<disk::State>,
    cleanup: Mutex<cleanup::State>,
    pub(crate) admission: Mutex<admission::AdmissionState>,
    pub(crate) quota_runtime: Mutex<quota_runtime::QuotaRuntimeState>,
    pub(crate) permissions: Mutex<permissions::PermissionAlertState>,
    pub(crate) resources: resources::ResourceMonitor,
    /// Serializes FTS5 cache writes/deletes between the background supervisor and explicit syncs
    /// (`G11`). Never held by `search_history_fts`, admission, UI, or main DB writes.
    pub(crate) fts_sync_lock: Mutex<()>,
}

impl Host {
    pub(crate) fn load(db: &Connection) -> Result<Self, Error> {
        let raw: Option<String> = db
            .query_row(
                "SELECT value FROM runtime_settings WHERE key='host.limits.v1'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        let limits: Limits = raw
            .map(|s| serde_json::from_str::<Limits>(&s))
            .transpose()
            .map_err(|e| Error::Validation(e.to_string()))?
            .unwrap_or_default()
            .sanitize_loaded();
        Ok(Self {
            limits: RwLock::new(limits),
            disk: Mutex::new(disk::State::load(db)?),
            ..Default::default()
        })
    }
    pub fn limits(&self) -> Limits {
        *self
            .limits
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn resources(&self) -> &resources::ResourceMonitor {
        &self.resources
    }
    pub fn closing(&self) -> bool {
        self.closing.load(Ordering::Acquire)
    }
    pub fn can_claim(&self) -> bool {
        !self.closing() && ikore_terminal::awake::queue_ready()
    }
    pub fn cancel_on_exit(&self) {
        self.set_closing(true);
        self.cancel_on_exit.store(true, Ordering::Release);
    }
    pub fn set_closing(&self, closing: bool) {
        self.closing.store(closing, Ordering::Release);
    }
    pub fn now(&self) -> tokio::time::Instant {
        ikore_terminal::awake::now()
    }
}

impl PersistenceService {
    pub fn host(&self) -> &Host {
        &self.host
    }

    pub fn update_host_limits(&self, limits: Limits) -> Result<(), Error> {
        limits.validate()?;
        let serialized =
            serde_json::to_string(&limits).map_err(|e| Error::Validation(e.to_string()))?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO runtime_settings(key,value,updated_at) VALUES('host.limits.v1',?1,?2)
        ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
            [serialized, chrono::Utc::now().to_rfc3339()],
        )?;
        tx.commit()?;
        // Update in-memory limits AFTER SQLite commit so UI readers are never blocked on disk I/O (Lesson 9).
        *self
            .host
            .limits
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = limits;
        let _ = ikore_terminal::set_shared_background_cpu_cap(u32::from(
            limits.background_cpu_cap_percent,
        ));
        self.wake_scheduler();
        Ok(())
    }
}
