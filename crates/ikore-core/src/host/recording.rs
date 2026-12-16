//! Host-managed timed terminal recordings stored under the F17 LRU cache budget (`N95`, `N207`).
//!
//! Each run's raw stream (`stream.cast`), seek index (`seek.idx`), and redacted full prompt
//! (`prompt.txt`) live in `<data_root>/stage_candidates/cache/rec-<run_id>/`.
//!
//! Retention policy (informed by `quality/f28-2d-recording-size-2026-12-16.md`):
//! - Keep recordings as long as total app cache stays within the editable `Limits::cache_bytes`
//!   ceiling (default 20 GB).
//! - No time/age expiry by default; LRU whole-directory eviction (`cleanup/cache.rs`, `F17`)
//!   removes the least-recently-used recording directory atomically once over budget while
//!   never touching recordings protected by an active [`CacheUse`] lease.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use chrono::{DateTime, Utc};
use ikore_terminal::host::{RecordingWriteOutcome, TerminalRecordingSession};
use ikore_terminal::{
    AppendFrameOutcome, RecordedStream, RecordingError, SeekIndexEntry, TerminalRun,
    TimedRecordingReader, TimedRecordingWriter, recording_dir_for_run,
};

use super::Host;
use super::cleanup::{CacheUse, OwnedCacheUse, evict_cache_for_host, record_owned_cache_in_db};
use super::disk;
use crate::llm::Clock;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};
use crate::secret_redactor;

/// Default per-run cap for live timed recordings when no host limits registry is attached (`F28-Q36`).
pub const DEFAULT_MAX_RECORDING_BYTES_PER_RUN: u64 = 256 * 1024 * 1024;
/// Enforce LRU cache budget periodically during long live recordings while holding the active lease (`G9`).
const PERIODIC_BUDGET_CHECK_BYTES: u64 = 4 * 1024 * 1024;

struct PersistenceHostBinding {
    host: Weak<Host>,
    clock: Weak<dyn Clock>,
}

fn host_registry() -> &'static Mutex<HashMap<PathBuf, PersistenceHostBinding>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, PersistenceHostBinding>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn registry_key(db_path: &Path) -> PathBuf {
    db_path
        .canonicalize()
        .unwrap_or_else(|_| db_path.to_path_buf())
}

/// Registers a live [`PersistenceService`]'s `Host` and `Clock` by weak references so
/// `CoreTerminalHost::open_recording_session` shares cache leases, editable limits, and
/// disk-full volume pausing without introducing any `Arc` reference cycle (`G9`).
pub(crate) fn register_persistence_host(db_path: &Path, host: Weak<Host>, clock: Weak<dyn Clock>) {
    let key = registry_key(db_path);
    let mut guard = host_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.retain(|_, binding| binding.host.strong_count() > 0);
    guard.insert(key, PersistenceHostBinding { host, clock });
}

fn lookup_persistence_host(db_path: &Path) -> Option<(Arc<Host>, Arc<dyn Clock>)> {
    let key = registry_key(db_path);
    let guard = host_registry()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let binding = guard.get(&key).or_else(|| guard.get(db_path))?;
    let host = binding.host.upgrade()?;
    let clock = binding.clock.upgrade()?;
    Some((host, clock))
}

/// Retention strategy for raw terminal recordings and full CLI prompts (`N95`, `N207`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingRetentionPolicy {
    /// Keep while within the editable app cache budget (20 GB default); evict whole directories
    /// LRU without an age cutoff.
    WithinCacheCap { max_cache_bytes: u64 },
}

/// `'static` cache-leased recording session driven directly by `TerminalService::run_process_inner`
/// on the background event coordinator thread (`G9`, `N95`, `N207`).
pub(crate) struct OwnedRunRecordingSession {
    host: Option<Arc<Host>>,
    clock: Option<Arc<dyn Clock>>,
    db_path: PathBuf,
    base_dir: PathBuf,
    project_id: String,
    pipeline_id: String,
    run_id: String,
    execution_id: String,
    started_at: DateTime<Utc>,
    writer: Option<TimedRecordingWriter>,
    lease: Option<OwnedCacheUse>,
    bytes_since_budget_check: u64,
    closed: bool,
}

impl OwnedRunRecordingSession {
    fn now(&self) -> DateTime<Utc> {
        self.clock
            .as_ref()
            .map_or_else(Utc::now, |clock| clock.now())
    }

    fn handle_recording_error(&self, err: RecordingError) -> String {
        let host_err = map_recording_err(err);
        if disk::full_failure(&host_err)
            && let Some(host) = &self.host
            && let Ok(db) = ikore_terminal::history::open(&self.db_path)
        {
            let _ = disk::pause_volume_for_host(
                host,
                &db,
                &self.db_path,
                &self.base_dir,
                &self.project_id,
                &self.execution_id,
            );
        }
        host_err.to_string()
    }

    fn enforce_budget_if_host(&self) {
        let Some(host) = &self.host else {
            return;
        };
        if let Ok(db) = ikore_terminal::history::open(&self.db_path) {
            let _ = evict_cache_for_host(host, &db, &self.base_dir, host.limits().cache_bytes);
        }
    }

    fn finalize_inner(&mut self) -> Result<(), String> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let dir = if let Some(writer) = self.writer.take() {
            let dir = writer.dir().to_path_buf();
            if let Err(err) = writer.close() {
                let message = self.handle_recording_error(err);
                self.lease.take();
                return Err(message);
            }
            Some(dir)
        } else {
            None
        };
        if let Some(dir) = dir
            && let Ok(db) = ikore_terminal::history::open(&self.db_path)
        {
            let _ = record_owned_cache_in_db(
                &db,
                &self.base_dir,
                self.now().timestamp_micros(),
                &self.project_id,
                &self.pipeline_id,
                &self.run_id,
                &dir,
            );
        }
        // Release active lease BEFORE running LRU cache enforcement (`F17`).
        self.lease.take();
        self.enforce_budget_if_host();
        Ok(())
    }
}

impl Drop for OwnedRunRecordingSession {
    fn drop(&mut self) {
        let _ = self.finalize_inner();
    }
}

impl TerminalRecordingSession for OwnedRunRecordingSession {
    fn write_prompt(&mut self, prompt: &str) -> Result<(), String> {
        let Some(writer) = self.writer.as_ref() else {
            return Ok(());
        };
        writer
            .write_prompt(prompt, redact_text)
            .map(|_| ())
            .map_err(|err| self.handle_recording_error(err))
    }

    fn append_chunk(
        &mut self,
        stream: RecordedStream,
        text: &str,
    ) -> Result<RecordingWriteOutcome, String> {
        let elapsed_ms = self
            .now()
            .signed_duration_since(self.started_at)
            .num_milliseconds()
            .max(0) as u64;
        let write_result = {
            let Some(writer) = self.writer.as_mut() else {
                return Ok(RecordingWriteOutcome::Written);
            };
            let before = writer.cast_bytes_written();
            writer
                .append_frame_capped(elapsed_ms, stream, text, redact_text)
                .map(|outcome| (outcome, writer.cast_bytes_written().saturating_sub(before)))
        };
        let (outcome, delta) = write_result.map_err(|err| self.handle_recording_error(err))?;
        self.bytes_since_budget_check = self.bytes_since_budget_check.saturating_add(delta);
        if self.bytes_since_budget_check >= PERIODIC_BUDGET_CHECK_BYTES {
            self.bytes_since_budget_check = 0;
            // Active lease protects our own directory while evicting stale older recordings (`G9`).
            self.enforce_budget_if_host();
        }
        match outcome {
            AppendFrameOutcome::Written(_) => Ok(RecordingWriteOutcome::Written),
            AppendFrameOutcome::Truncated { limit_bytes } => {
                Ok(RecordingWriteOutcome::Truncated { limit_bytes })
            }
        }
    }

    fn finish(mut self: Box<Self>) -> Result<(), String> {
        self.finalize_inner()
    }
}

/// Opens a live timed recording session for `TerminalService::run_process_inner` (`G9`, `N95`, `N207`).
pub(crate) fn open_live_recording_session(
    db_path: &Path,
    run: &TerminalRun,
) -> Result<Option<Box<dyn TerminalRecordingSession>>, String> {
    let Some(base_dir) = db_path.parent().map(Path::to_path_buf) else {
        return Err("Missing data root for terminal recording.".to_owned());
    };
    let cache_root = base_dir.join("stage_candidates").join("cache");
    let dir = recording_dir_for_run(&cache_root, &run.id);
    let binding = lookup_persistence_host(db_path);
    let (host, clock, max_per_run) = match binding {
        Some((host, clock)) => {
            let cap = host.limits().max_recording_bytes_per_run;
            (Some(host), Some(clock), cap)
        }
        None => (None, None, DEFAULT_MAX_RECORDING_BYTES_PER_RUN),
    };
    let lease = host
        .as_ref()
        .map(|h| OwnedCacheUse::acquire(Arc::clone(h), &dir));
    // Enforce LRU cache cap on open while our active lease protects the new directory (`G9`).
    if let Some(h) = &host
        && let Ok(db) = ikore_terminal::history::open(db_path)
    {
        let _ = evict_cache_for_host(h, &db, &base_dir, h.limits().cache_bytes);
    }
    let started_at = clock.as_ref().map_or_else(Utc::now, |c| c.now());
    let execution_id = run.pulsation_id.clone().unwrap_or_else(|| run.id.clone());
    let pipeline_id = run
        .agent_role
        .map(|role| format!("stage:{}", role.as_str()))
        .unwrap_or_else(|| run.slot_id.clone());
    let writer = match TimedRecordingWriter::create_with_cap(
        &dir,
        &run.id,
        started_at.timestamp(),
        120,
        40,
        Some(max_per_run),
    ) {
        Ok(writer) => writer,
        Err(err) => {
            let host_err = map_recording_err(err);
            if disk::full_failure(&host_err)
                && let Some(h) = &host
                && let Ok(db) = ikore_terminal::history::open(db_path)
            {
                let _ = disk::pause_volume_for_host(
                    h,
                    &db,
                    db_path,
                    &base_dir,
                    &run.project_id,
                    &execution_id,
                );
            }
            drop(lease);
            return Err(host_err.to_string());
        }
    };
    Ok(Some(Box::new(OwnedRunRecordingSession {
        host,
        clock,
        db_path: db_path.to_path_buf(),
        base_dir,
        project_id: run.project_id.clone(),
        pipeline_id,
        run_id: run.id.clone(),
        execution_id,
        started_at,
        writer: Some(writer),
        lease,
        bytes_since_budget_check: 0,
        closed: false,
    })))
}

/// Active cache-leased recording session for one CLI run (`N95`, `N207`).
pub struct RunRecordingSession<'a> {
    service: &'a PersistenceService,
    project_id: String,
    pipeline_id: String,
    run_id: String,
    started_at: DateTime<Utc>,
    writer: TimedRecordingWriter,
    lease: Option<CacheUse<'a>>,
}

impl<'a> RunRecordingSession<'a> {
    /// Writes the full prompt sent to the CLI after mandatory secret redaction (`N207`).
    pub fn write_prompt(&self, prompt: &str) -> Result<u64, Error> {
        self.writer
            .write_prompt(prompt, redact_text)
            .map_err(map_recording_err)
    }

    /// Appends one timed output chunk using the service's injected clock (`ManualClock` in tests).
    pub fn append_now(
        &mut self,
        stream: RecordedStream,
        raw_text: &str,
    ) -> Result<SeekIndexEntry, Error> {
        let elapsed_ms = self
            .service
            .clock
            .now()
            .signed_duration_since(self.started_at)
            .num_milliseconds()
            .max(0) as u64;
        self.append_at_ms(elapsed_ms, stream, raw_text)
    }

    /// Appends one timed output chunk at an explicit `elapsed_ms` offset after mandatory redaction.
    pub fn append_at_ms(
        &mut self,
        elapsed_ms: u64,
        stream: RecordedStream,
        raw_text: &str,
    ) -> Result<SeekIndexEntry, Error> {
        self.writer
            .append_frame(elapsed_ms, stream, raw_text, redact_text)
            .map_err(map_recording_err)
    }

    #[must_use]
    pub fn dir(&self) -> &std::path::Path {
        self.writer.dir()
    }

    #[must_use]
    pub const fn frame_count(&self) -> u64 {
        self.writer.frame_count()
    }

    #[must_use]
    pub const fn is_truncated(&self) -> bool {
        self.writer.is_truncated()
    }

    /// Flushes pending frames to disk while keeping the recording session and its cache lease active.
    pub fn flush(&mut self) -> Result<(), Error> {
        self.writer.flush().map_err(map_recording_err)
    }

    /// Flushes and closes `stream.cast` + `seek.idx`, registers the directory in `host_owned_files`
    /// (`category = 'cache'`), releases the active lease, and runs LRU cache enforcement (`F17`).
    pub fn finish(self) -> Result<PathBuf, Error> {
        let Self {
            service,
            project_id,
            pipeline_id,
            run_id,
            writer,
            lease,
            ..
        } = self;
        let dir = writer.dir().to_path_buf();
        writer.close().map_err(map_recording_err)?;
        service.record_owned(
            &project_id,
            &pipeline_id,
            &run_id,
            true,
            &dir,
            std::iter::empty(),
        )?;
        // Drop the active lease BEFORE enforcing the cache cap (and never hold a lock during I/O).
        drop(lease);
        service.enforce_cache_budget()?;
        Ok(dir)
    }
}

fn redact_text(raw: &str) -> Result<String, String> {
    secret_redactor::redact_secrets(raw).map(|result| result.text)
}

fn map_recording_err(err: RecordingError) -> Error {
    match err {
        RecordingError::Io(io_err) => Error::Io(io_err),
        other => Error::Validation(other.to_string()),
    }
}

impl PersistenceService {
    /// Returns the root cache directory `<data_root>/stage_candidates/cache`.
    pub fn app_cache_root(&self) -> Result<PathBuf, Error> {
        let base = self
            .database_path()
            .parent()
            .ok_or_else(|| Error::Validation("Missing data root.".into()))?;
        Ok(base.join("stage_candidates").join("cache"))
    }

    /// Returns the active retention policy derived from editable `Limits::cache_bytes` (`N95`).
    #[must_use]
    pub fn recording_retention_policy(&self) -> RecordingRetentionPolicy {
        RecordingRetentionPolicy::WithinCacheCap {
            max_cache_bytes: self.host().limits().cache_bytes,
        }
    }

    /// Returns the directory path `<data_root>/stage_candidates/cache/rec-<run_id>` for a run.
    pub fn run_recording_dir(&self, run_id: &str) -> Result<PathBuf, Error> {
        Ok(recording_dir_for_run(&self.app_cache_root()?, run_id))
    }

    /// Opens a new cache-leased timed recording session for `run_id` (`N95`, `N207`).
    pub fn start_run_recording<'a>(
        &'a self,
        project_id: &str,
        pipeline_id: &str,
        run_id: &str,
        width: u16,
        height: u16,
    ) -> Result<RunRecordingSession<'a>, Error> {
        let dir = self.run_recording_dir(run_id)?;
        let lease = self.cache_use(&dir);
        let _ = self.enforce_cache_budget();
        let started_at = self.clock.now();
        let max_per_run = self.host().limits().max_recording_bytes_per_run;
        let writer = TimedRecordingWriter::create_with_cap(
            &dir,
            run_id,
            started_at.timestamp(),
            width,
            height,
            Some(max_per_run),
        )
        .map_err(map_recording_err)?;
        Ok(RunRecordingSession {
            service: self,
            project_id: project_id.to_owned(),
            pipeline_id: pipeline_id.to_owned(),
            run_id: run_id.to_owned(),
            started_at,
            writer,
            lease: Some(lease),
        })
    }

    /// Opens a reader for an existing run recording if its directory has not been evicted.
    pub fn open_run_recording_reader(
        &self,
        run_id: &str,
    ) -> Result<Option<TimedRecordingReader>, Error> {
        let dir = self.run_recording_dir(run_id)?;
        if !dir.join(ikore_terminal::RECORDING_CAST_FILE).try_exists()? {
            return Ok(None);
        }
        Ok(Some(TimedRecordingReader::open(dir)))
    }
}
