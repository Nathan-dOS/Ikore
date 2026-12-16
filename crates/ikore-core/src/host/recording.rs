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

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use ikore_terminal::{
    RecordedStream, RecordingError, SeekIndexEntry, TimedRecordingReader, TimedRecordingWriter,
    recording_dir_for_run,
};

use super::cleanup::CacheUse;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};
use crate::secret_redactor;

/// Retention strategy for raw terminal recordings and full CLI prompts (`N95`, `N207`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingRetentionPolicy {
    /// Keep while within the editable app cache budget (20 GB default); evict whole directories
    /// LRU without an age cutoff.
    WithinCacheCap { max_cache_bytes: u64 },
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
        let started_at = self.clock.now();
        let writer =
            TimedRecordingWriter::create(&dir, run_id, started_at.timestamp(), width, height)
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
