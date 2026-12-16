//! Timed raw terminal output recording (`asciinema v2` cast + seek index + full prompt)
//! stored per run under the host's LRU cache directory (`N95`, `N207`).
//!
//! Layout inside `<cache_root>/rec-<run_id>/`:
//! - `stream.cast`: asciinema v2 JSON lines (`header` line followed by `[elapsed_secs, "o"|"e", text]`).
//! - `seek.idx`: line-per-entry seek index (`<elapsed_ms> <byte_offset> <sequence>`) enabling
//!   direct `SeekFrom::Start` jumps to any timestamp during Logs replay.
//! - `prompt.txt`: full redacted prompt sent to the CLI (subject to the same LRU cache cap).
//!
//! Every frame and prompt passes through the caller-supplied secret redactor BEFORE any byte
//! is written to disk. Elapsed timestamps are injected in milliseconds so tests remain 100%
//! deterministic without sleeping or reading the wall clock.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Relative filenames inside a per-run recording directory.
pub const RECORDING_CAST_FILE: &str = "stream.cast";
pub const RECORDING_SEEK_INDEX_FILE: &str = "seek.idx";
pub const RECORDING_PROMPT_FILE: &str = "prompt.txt";
/// Marker frame written once when a run hits its editable per-run recording cap (`G9`, `F28-Q36`).
pub const RECORDING_TRUNCATED_MARKER: &str = "\n[recording truncated: per-run limit reached]\n";

/// Result of appending one frame when a per-run byte cap may be active (`G9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppendFrameOutcome {
    Written(SeekIndexEntry),
    /// Per-run ceiling reached; recording wrote the truncation marker and halted further writes.
    Truncated {
        limit_bytes: u64,
    },
}

/// Asciinema v2 header stored on line 1 of `stream.cast`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingHeader {
    pub version: u8,
    pub width: u16,
    pub height: u16,
    pub timestamp: i64,
    pub run_id: String,
}

/// Stream direction of a recorded terminal frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordedStream {
    Stdout,
    Stderr,
}

impl RecordedStream {
    #[must_use]
    pub const fn as_cast_code(self) -> &'static str {
        match self {
            Self::Stdout => "o",
            Self::Stderr => "e",
        }
    }

    #[must_use]
    pub fn from_cast_code(code: &str) -> Option<Self> {
        match code {
            "o" => Some(Self::Stdout),
            "e" => Some(Self::Stderr),
            _ => None,
        }
    }
}

/// One timed output frame read from or written to `stream.cast`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedFrame {
    pub elapsed_ms: u64,
    pub stream: RecordedStream,
    pub text: String,
}

/// One seek-index checkpoint mapping elapsed milliseconds to a byte offset in `stream.cast`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeekIndexEntry {
    pub elapsed_ms: u64,
    pub byte_offset: u64,
    pub sequence: u64,
}

/// Errors returned while writing or reading a timed terminal recording.
#[derive(Debug, thiserror::Error)]
pub enum RecordingError {
    #[error("recording I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("recording JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("recording secret redaction failed: {0}")]
    Redaction(String),
    #[error("invalid recording format: {0}")]
    InvalidFormat(String),
}

/// Computes the deterministic cache subdirectory `<cache_root>/rec-<sanitized_run_id>`.
#[must_use]
pub fn recording_dir_for_run(cache_root: &Path, run_id: &str) -> PathBuf {
    let safe_id: String = run_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let suffix = if safe_id.is_empty() {
        "unnamed".to_owned()
    } else {
        safe_id
    };
    cache_root.join(format!("rec-{suffix}"))
}

/// Append-only writer for one run's timed raw terminal recording (`N207`).
pub struct TimedRecordingWriter {
    dir: PathBuf,
    cast_writer: BufWriter<File>,
    seek_writer: BufWriter<File>,
    cast_offset: u64,
    sequence: u64,
    last_elapsed_ms: u64,
    max_bytes: Option<u64>,
    truncated: bool,
}

impl TimedRecordingWriter {
    /// Creates `<dir>/stream.cast` (writing its asciinema v2 header) and `<dir>/seek.idx`
    /// without a per-run cap.
    pub fn create(
        dir: impl AsRef<Path>,
        run_id: &str,
        started_unix_secs: i64,
        width: u16,
        height: u16,
    ) -> Result<Self, RecordingError> {
        Self::create_with_cap(dir, run_id, started_unix_secs, width, height, None)
    }

    /// Creates `<dir>/stream.cast` and `<dir>/seek.idx` enforcing an optional per-run byte cap
    /// (`G9`, `F28-Q36`). When the next frame would exceed `max_bytes`, writes one final
    /// `recording truncated` marker frame and halts further writes in O(1) memory.
    pub fn create_with_cap(
        dir: impl AsRef<Path>,
        run_id: &str,
        started_unix_secs: i64,
        width: u16,
        height: u16,
        max_bytes: Option<u64>,
    ) -> Result<Self, RecordingError> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;

        let cast_path = dir.join(RECORDING_CAST_FILE);
        let seek_path = dir.join(RECORDING_SEEK_INDEX_FILE);
        let cast_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&cast_path)?;
        let seek_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&seek_path)?;

        let mut cast_writer = BufWriter::new(cast_file);
        let header = RecordingHeader {
            version: 2,
            width: width.max(1),
            height: height.max(1),
            timestamp: started_unix_secs,
            run_id: run_id.to_owned(),
        };
        let mut header_line = serde_json::to_string(&header)?;
        header_line.push('\n');
        cast_writer.write_all(header_line.as_bytes())?;
        let cast_offset = header_line.len() as u64;

        Ok(Self {
            dir,
            cast_writer,
            seek_writer: BufWriter::new(seek_file),
            cast_offset,
            sequence: 0,
            last_elapsed_ms: 0,
            max_bytes,
            truncated: false,
        })
    }

    /// Writes the full redacted prompt sent to the CLI into `<dir>/prompt.txt` (`N207`).
    pub fn write_prompt<F>(&self, prompt: &str, mut redact: F) -> Result<u64, RecordingError>
    where
        F: FnMut(&str) -> Result<String, String>,
    {
        let redacted = redact(prompt).map_err(RecordingError::Redaction)?;
        let path = self.dir.join(RECORDING_PROMPT_FILE);
        fs::write(&path, redacted.as_bytes())?;
        Ok(redacted.len() as u64)
    }

    /// Appends one timed output chunk after redacting secrets.
    ///
    /// Monotonically clamps `elapsed_ms` so out-of-order inputs never corrupt seek ordering.
    pub fn append_frame<F>(
        &mut self,
        elapsed_ms: u64,
        stream: RecordedStream,
        raw_text: &str,
        redact: F,
    ) -> Result<SeekIndexEntry, RecordingError>
    where
        F: FnMut(&str) -> Result<String, String>,
    {
        match self.append_frame_capped(elapsed_ms, stream, raw_text, redact)? {
            AppendFrameOutcome::Written(entry) => Ok(entry),
            AppendFrameOutcome::Truncated { .. } => Ok(SeekIndexEntry {
                elapsed_ms: self.last_elapsed_ms,
                byte_offset: self.cast_offset,
                sequence: self.sequence,
            }),
        }
    }

    /// Appends one timed output chunk respecting `max_bytes` (`G9`, `F28-Q36`).
    ///
    /// Once truncated, subsequent calls return [`AppendFrameOutcome::Truncated`] immediately
    /// without allocating or touching disk.
    pub fn append_frame_capped<F>(
        &mut self,
        elapsed_ms: u64,
        stream: RecordedStream,
        raw_text: &str,
        mut redact: F,
    ) -> Result<AppendFrameOutcome, RecordingError>
    where
        F: FnMut(&str) -> Result<String, String>,
    {
        if self.truncated {
            return Ok(AppendFrameOutcome::Truncated {
                limit_bytes: self.max_bytes.unwrap_or(0),
            });
        }
        let monotonic_ms = elapsed_ms.max(self.last_elapsed_ms);
        self.last_elapsed_ms = monotonic_ms;
        let redacted = redact(raw_text).map_err(RecordingError::Redaction)?;

        let secs = (monotonic_ms as f64) / 1_000.0;
        let mut line = serde_json::to_string(&(secs, stream.as_cast_code(), redacted))?;
        line.push('\n');
        if let Some(limit_bytes) = self.max_bytes
            && self.cast_offset.saturating_add(line.len() as u64) > limit_bytes
        {
            let mut marker = serde_json::to_string(&(
                secs,
                RecordedStream::Stderr.as_cast_code(),
                RECORDING_TRUNCATED_MARKER,
            ))?;
            marker.push('\n');
            let byte_offset = self.cast_offset;
            self.sequence = self.sequence.saturating_add(1);
            self.cast_writer.write_all(marker.as_bytes())?;
            self.cast_offset = self.cast_offset.saturating_add(marker.len() as u64);
            writeln!(
                self.seek_writer,
                "{monotonic_ms} {byte_offset} {}",
                self.sequence
            )?;
            self.flush()?;
            self.truncated = true;
            return Ok(AppendFrameOutcome::Truncated { limit_bytes });
        }

        let byte_offset = self.cast_offset;
        self.sequence = self.sequence.saturating_add(1);
        self.cast_writer.write_all(line.as_bytes())?;
        self.cast_offset = self.cast_offset.saturating_add(line.len() as u64);

        let entry = SeekIndexEntry {
            elapsed_ms: monotonic_ms,
            byte_offset,
            sequence: self.sequence,
        };
        writeln!(
            self.seek_writer,
            "{} {} {}",
            entry.elapsed_ms, entry.byte_offset, entry.sequence
        )?;
        // Flush initial frames and periodic batches to OS page cache so live readers and
        // mid-run crashes immediately observe partial recordings without per-frame fsync overhead.
        if self.sequence <= 8 || self.sequence.is_multiple_of(32) {
            self.cast_writer.flush()?;
            self.seek_writer.flush()?;
        }
        Ok(AppendFrameOutcome::Written(entry))
    }

    #[must_use]
    pub const fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// Flushes both `stream.cast` and `seek.idx` to the OS and syncs file metadata so
    /// concurrent readers (including NTFS directory scans) immediately observe updated sizes.
    pub fn flush(&mut self) -> Result<(), RecordingError> {
        self.cast_writer.flush()?;
        self.cast_writer.get_ref().sync_data()?;
        self.seek_writer.flush()?;
        self.seek_writer.get_ref().sync_data()?;
        Ok(())
    }

    /// Flushes and closes both underlying file handles cleanly.
    pub fn close(mut self) -> Result<(), RecordingError> {
        self.flush()?;
        drop(self.cast_writer);
        drop(self.seek_writer);
        Ok(())
    }

    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    #[must_use]
    pub const fn cast_bytes_written(&self) -> u64 {
        self.cast_offset
    }

    #[must_use]
    pub const fn frame_count(&self) -> u64 {
        self.sequence
    }
}

/// Reader for a persisted timed terminal recording (`N207`).
pub struct TimedRecordingReader {
    dir: PathBuf,
}

impl TimedRecordingReader {
    #[must_use]
    pub fn open(dir: impl AsRef<Path>) -> Self {
        Self {
            dir: dir.as_ref().to_path_buf(),
        }
    }

    /// Reads the asciinema v2 header from line 1 of `stream.cast`.
    pub fn read_header(&self) -> Result<RecordingHeader, RecordingError> {
        let file = File::open(self.dir.join(RECORDING_CAST_FILE))?;
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            return Err(RecordingError::InvalidFormat(
                "recording cast file is empty".into(),
            ));
        }
        let header: RecordingHeader = serde_json::from_str(line.trim_end())?;
        if header.version != 2 {
            return Err(RecordingError::InvalidFormat(format!(
                "unsupported asciinema version {}",
                header.version
            )));
        }
        Ok(header)
    }

    /// Reads the stored redacted full prompt if present.
    pub fn read_prompt(&self) -> Result<Option<String>, RecordingError> {
        let path = self.dir.join(RECORDING_PROMPT_FILE);
        if !path.try_exists()? {
            return Ok(None);
        }
        Ok(Some(fs::read_to_string(path)?))
    }

    /// Loads all entries from `seek.idx`.
    pub fn read_seek_index(&self) -> Result<Vec<SeekIndexEntry>, RecordingError> {
        let file = File::open(self.dir.join(RECORDING_SEEK_INDEX_FILE))?;
        let reader = BufReader::new(file);
        let mut entries = Vec::new();
        for line in reader.lines() {
            let line = line?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut parts = trimmed.split_whitespace();
            let elapsed_ms = parts
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .ok_or_else(|| RecordingError::InvalidFormat("bad seek elapsed_ms".into()))?;
            let byte_offset = parts
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .ok_or_else(|| RecordingError::InvalidFormat("bad seek byte_offset".into()))?;
            let sequence = parts
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .ok_or_else(|| RecordingError::InvalidFormat("bad seek sequence".into()))?;
            entries.push(SeekIndexEntry {
                elapsed_ms,
                byte_offset,
                sequence,
            });
        }
        Ok(entries)
    }

    /// Reads every recorded frame sequentially from `stream.cast`.
    pub fn read_all_frames(&self) -> Result<Vec<RecordedFrame>, RecordingError> {
        let file = File::open(self.dir.join(RECORDING_CAST_FILE))?;
        let mut reader = BufReader::new(file);
        let mut header_line = String::new();
        reader.read_line(&mut header_line)?;
        parse_frames_from_reader(reader)
    }

    /// Uses `seek.idx` binary search + direct `File::seek` to read frames starting at or after
    /// `target_ms`, returning `(seek_byte_offset, frames)`.
    pub fn read_frames_from_ms(
        &self,
        target_ms: u64,
    ) -> Result<(Option<u64>, Vec<RecordedFrame>), RecordingError> {
        let index = self.read_seek_index()?;
        let pos = index.partition_point(|entry| entry.elapsed_ms < target_ms);
        let Some(target_entry) = index.get(pos) else {
            return Ok((None, Vec::new()));
        };
        let mut file = File::open(self.dir.join(RECORDING_CAST_FILE))?;
        file.seek(SeekFrom::Start(target_entry.byte_offset))?;
        let frames = parse_frames_from_reader(BufReader::new(file))?;
        Ok((Some(target_entry.byte_offset), frames))
    }

    /// Computes total on-disk bytes of the recording directory (`stream.cast` + `seek.idx` + `prompt.txt`).
    pub fn total_bytes(&self) -> Result<u64, RecordingError> {
        let mut total = 0u64;
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            let meta = fs::metadata(&path)?;
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
        Ok(total)
    }
}

fn parse_frames_from_reader<R: BufRead>(reader: R) -> Result<Vec<RecordedFrame>, RecordingError> {
    let mut frames = Vec::new();
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (secs, code, text): (f64, String, String) = serde_json::from_str(trimmed)?;
        let stream = RecordedStream::from_cast_code(&code).ok_or_else(|| {
            RecordingError::InvalidFormat(format!("unknown stream code `{code}`"))
        })?;
        let elapsed_ms = if secs.is_finite() && secs >= 0.0 {
            (secs * 1_000.0).round() as u64
        } else {
            return Err(RecordingError::InvalidFormat(
                "negative or non-finite frame timestamp".into(),
            ));
        };
        frames.push(RecordedFrame {
            elapsed_ms,
            stream,
            text,
        });
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_reads_seeks_and_redacts_timed_recording() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = recording_dir_for_run(tmp.path(), "run-42");
        let mut writer = TimedRecordingWriter::create(&dir, "run-42", 1_765_840_000, 120, 40)
            .expect("create writer");
        let redactor = |text: &str| Ok(text.replace("SECRET_TOKEN_XYZ", "[REDACTED]"));

        writer
            .write_prompt("Run tests with SECRET_TOKEN_XYZ", redactor)
            .unwrap();
        writer
            .append_frame(
                100,
                RecordedStream::Stdout,
                "compiling crate...\n",
                redactor,
            )
            .unwrap();
        let mid = writer
            .append_frame(
                2_500,
                RecordedStream::Stderr,
                "token=SECRET_TOKEN_XYZ warning\n",
                redactor,
            )
            .unwrap();
        writer
            .append_frame(5_000, RecordedStream::Stdout, "done\n", redactor)
            .unwrap();
        writer.flush().unwrap();

        let reader = TimedRecordingReader::open(&dir);
        let header = reader.read_header().unwrap();
        assert_eq!(header.version, 2);
        assert_eq!(header.run_id, "run-42");

        let prompt = reader.read_prompt().unwrap().unwrap();
        assert!(!prompt.contains("SECRET_TOKEN_XYZ"));
        assert!(prompt.contains("[REDACTED]"));

        let all = reader.read_all_frames().unwrap();
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].elapsed_ms, 100);
        assert_eq!(all[1].elapsed_ms, 2_500);
        assert_eq!(all[1].stream, RecordedStream::Stderr);
        assert!(!all[1].text.contains("SECRET_TOKEN_XYZ"));
        assert_eq!(all[2].elapsed_ms, 5_000);

        let (offset, sought) = reader.read_frames_from_ms(2_000).unwrap();
        assert_eq!(offset, Some(mid.byte_offset));
        assert_eq!(sought.len(), 2);
        assert_eq!(sought[0].elapsed_ms, 2_500);
        assert_eq!(sought[1].elapsed_ms, 5_000);
    }
}
