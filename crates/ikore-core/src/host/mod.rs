//! Host safety controls shared across the pipelines and the native shell.
pub mod cleanup;
pub mod close;
pub mod disk;
#[cfg(windows)]
pub mod power;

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
        }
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
        let mut limits: Limits = raw
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|e| Error::Validation(e.to_string()))?
            .unwrap_or_default();
        if limits.cache_bytes == 0 {
            limits.cache_bytes = Limits::default().cache_bytes;
        }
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
        if limits.cache_bytes == 0 {
            return Err(Error::Validation(
                "Cache size must be greater than zero.".into(),
            ));
        }
        if limits.yellow_percent > 100
            || limits.red_percent > limits.yellow_percent
            || limits.red_bytes > limits.yellow_bytes
        {
            return Err(Error::Validation("Invalid disk warning thresholds.".into()));
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut current = self
            .host
            .limits
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        tx.execute(
            "INSERT INTO runtime_settings(key,value,updated_at) VALUES('host.limits.v1',?1,?2)
        ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at",
            [
                serde_json::to_string(&limits).map_err(|e| Error::Validation(e.to_string()))?,
                chrono::Utc::now().to_rfc3339(),
            ],
        )?;
        tx.commit()?;
        *current = limits;
        Ok(())
    }
}
