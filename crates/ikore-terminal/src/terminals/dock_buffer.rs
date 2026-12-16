//! Bounded bottom-dock terminal buffer (`I5`, `N7`, `N207`).
//!
//! Guarantees that a runaway process (e.g. a 200 MB `cat`) never freezes the UI
//! or bloats memory:
//! - Holds at most [`DOCK_MAX_PENDING_BYTES`] (2 MiB) of pending text per execution.
//! - Coalesces adjacent same-stream chunks smaller than [`DOCK_COALESCE_CHUNK_BYTES`] (64 KiB).
//! - On overflow, discards the oldest lines cleanly at newline/UTF-8 boundaries, preserves the
//!   newest tail, and reports the exact omitted count (`"<N> lines omitted"`).
//! - Bounds UI consumption per tick via [`DockTerminalBuffer::drain_tick`] using a slice cap
//!   (counter-based, zero wall-clock dependency).
//! - Completely independent of the agent's [`TerminalError::OutputLimit`] / `MAX_RUN_OUTPUT_BYTES`,
//!   which remains untouched (`I5`).

use std::collections::VecDeque;

/// Maximum pending output bytes retained per execution in the bottom dock (`I5`: 2 MiB).
pub const DOCK_MAX_PENDING_BYTES: usize = 2 * 1024 * 1024;

/// Adjacent chunks on the same stream smaller than this (64 KiB) are coalesced (`I5`).
pub const DOCK_COALESCE_CHUNK_BYTES: usize = 64 * 1024;

/// Default maximum slices drained from the dock buffer in a single UI tick.
pub const DOCK_MAX_SLICES_PER_TICK: usize = 32;

/// Stream channel inside the dock terminal buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DockStream {
    Stdout,
    Stderr,
    System,
}

impl DockStream {
    #[must_use]
    pub fn from_stream_name(stream: Option<&str>) -> Self {
        match stream {
            Some("stdout") => Self::Stdout,
            Some("stderr") => Self::Stderr,
            _ => Self::System,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
            Self::System => "system",
        }
    }
}

/// One coalesced pending slice waiting for the dock renderer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockChunk {
    pub stream: DockStream,
    pub text: String,
}

/// Result of draining one bounded UI tick from [`DockTerminalBuffer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockTickBatch {
    pub slices: Vec<DockChunk>,
    pub slices_processed: usize,
    pub remaining_pending_slices: usize,
    pub omitted_lines: u64,
    pub omitted_banner: Option<String>,
}

/// Per-execution bounded dock buffer (`I5`).
#[derive(Debug, Clone)]
pub struct DockTerminalBuffer {
    max_pending_bytes: usize,
    coalesce_threshold_bytes: usize,
    pending: VecDeque<DockChunk>,
    pending_bytes: usize,
    peak_pending_bytes: usize,
    completed_omitted_lines: u64,
    partial_line_omitted: bool,
    omitted_bytes: u64,
    coalesced_merges: u64,
    total_ingested_bytes: u64,
}

impl Default for DockTerminalBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl DockTerminalBuffer {
    #[must_use]
    pub fn new() -> Self {
        Self::with_limits(DOCK_MAX_PENDING_BYTES, DOCK_COALESCE_CHUNK_BYTES)
    }

    #[must_use]
    pub fn with_limits(max_pending_bytes: usize, coalesce_threshold_bytes: usize) -> Self {
        let cap = max_pending_bytes.max(1);
        let coalesce = coalesce_threshold_bytes.min(cap).max(1);
        Self {
            max_pending_bytes: cap,
            coalesce_threshold_bytes: coalesce,
            pending: VecDeque::new(),
            pending_bytes: 0,
            peak_pending_bytes: 0,
            completed_omitted_lines: 0,
            partial_line_omitted: false,
            omitted_bytes: 0,
            coalesced_merges: 0,
            total_ingested_bytes: 0,
        }
    }

    /// Pushes one output chunk into the dock buffer, coalescing small adjacent same-stream
    /// chunks (`< 64 KiB`) and trimming oldest lines whenever pending bytes exceed the 2 MiB cap.
    pub fn push_chunk(&mut self, stream: DockStream, text: &str) {
        if text.is_empty() {
            return;
        }
        self.total_ingested_bytes = self.total_ingested_bytes.saturating_add(text.len() as u64);

        // If a single incoming chunk is larger than the entire cap, discard everything currently
        // pending plus the excess prefix of `text`, keeping only the newest tail inside the cap.
        if text.len() >= self.max_pending_bytes {
            while let Some(front) = self.pending.pop_front() {
                self.pending_bytes = self.pending_bytes.saturating_sub(front.text.len());
                self.account_evicted(&front.text);
            }
            let trim_target = text.len() - self.max_pending_bytes;
            let split_at = find_clean_trim_boundary(text, trim_target);
            let (discarded, kept) = text.split_at(split_at);
            self.account_evicted(discarded);
            if !kept.is_empty() {
                self.pending.push_back(DockChunk {
                    stream,
                    text: kept.to_owned(),
                });
                self.pending_bytes = kept.len();
                self.peak_pending_bytes = self.peak_pending_bytes.max(self.pending_bytes);
            }
            return;
        }

        // First evict oldest chunks/lines BEFORE appending so pending bytes never spike above
        // `max_pending_bytes` (preserving strict bounded memory even under 200 MB floods).
        let target_before_insert = self.max_pending_bytes.saturating_sub(text.len());
        self.evict_down_to(target_before_insert);

        let coalesced = if let Some(back) = self.pending.back_mut()
            && back.stream == stream
            && back.text.len() < self.coalesce_threshold_bytes
            && text.len() < self.coalesce_threshold_bytes
            && back.text.len().saturating_add(text.len()) <= self.coalesce_threshold_bytes
        {
            back.text.push_str(text);
            true
        } else {
            false
        };

        if coalesced {
            self.coalesced_merges = self.coalesced_merges.saturating_add(1);
        } else {
            self.pending.push_back(DockChunk {
                stream,
                text: text.to_owned(),
            });
        }
        self.pending_bytes = self.pending_bytes.saturating_add(text.len());
        self.peak_pending_bytes = self.peak_pending_bytes.max(self.pending_bytes);
    }

    fn evict_down_to(&mut self, target_bytes: usize) {
        while self.pending_bytes > target_bytes {
            let overflow = self.pending_bytes - target_bytes;
            let Some(front) = self.pending.front() else {
                self.pending_bytes = 0;
                break;
            };
            if front.text.len() <= overflow {
                let removed = self.pending.pop_front().expect("front exists");
                self.pending_bytes = self.pending_bytes.saturating_sub(removed.text.len());
                self.account_evicted(&removed.text);
            } else {
                let mut removed = self.pending.pop_front().expect("front exists");
                let split_at = find_clean_trim_boundary(&removed.text, overflow);
                let (discarded, kept) = removed.text.split_at(split_at);
                self.account_evicted(discarded);
                let kept_owned = kept.to_owned();
                let removed_len = removed.text.len();
                let kept_len = kept_owned.len();
                self.pending_bytes = self
                    .pending_bytes
                    .saturating_sub(removed_len.saturating_sub(kept_len));
                if !kept_owned.is_empty() {
                    removed.text = kept_owned;
                    self.pending.push_front(removed);
                }
            }
        }
    }

    fn account_evicted(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.omitted_bytes = self.omitted_bytes.saturating_add(text.len() as u64);
        let newlines = text.as_bytes().iter().filter(|&&b| b == b'\n').count() as u64;
        if newlines == 0 {
            self.partial_line_omitted = true;
        } else {
            self.completed_omitted_lines = self.completed_omitted_lines.saturating_add(newlines);
            self.partial_line_omitted = !text.ends_with('\n');
        }
    }

    /// Drains at most `max_slices` chunks for a single UI tick (bounded per-frame work, zero wall clock).
    pub fn drain_tick(&mut self, max_slices: usize) -> DockTickBatch {
        let budget = max_slices.max(1);
        let take = self.pending.len().min(budget);
        let mut slices = Vec::with_capacity(take);
        for _ in 0..take {
            if let Some(chunk) = self.pending.pop_front() {
                self.pending_bytes = self.pending_bytes.saturating_sub(chunk.text.len());
                slices.push(chunk);
            }
        }
        DockTickBatch {
            slices_processed: slices.len(),
            slices,
            remaining_pending_slices: self.pending.len(),
            omitted_lines: self.omitted_lines(),
            omitted_banner: self.omitted_banner(),
        }
    }

    /// Returns the exact count of omitted lines due to the 2 MiB pending buffer ceiling.
    #[must_use]
    pub fn omitted_lines(&self) -> u64 {
        self.completed_omitted_lines
            .saturating_add(u64::from(self.partial_line_omitted))
    }

    /// Returns the English overflow banner (`"<N> lines omitted"`) when lines were discarded.
    #[must_use]
    pub fn omitted_banner(&self) -> Option<String> {
        let count = self.omitted_lines();
        if count == 0 {
            None
        } else {
            Some(format!("{count} lines omitted"))
        }
    }

    #[must_use]
    pub const fn pending_bytes(&self) -> usize {
        self.pending_bytes
    }

    #[must_use]
    pub const fn peak_pending_bytes(&self) -> usize {
        self.peak_pending_bytes
    }

    #[must_use]
    pub const fn omitted_bytes(&self) -> u64 {
        self.omitted_bytes
    }

    #[must_use]
    pub const fn coalesced_merges(&self) -> u64 {
        self.coalesced_merges
    }

    #[must_use]
    pub const fn total_ingested_bytes(&self) -> u64 {
        self.total_ingested_bytes
    }

    #[must_use]
    pub fn pending_chunk_count(&self) -> usize {
        self.pending.len()
    }

    #[must_use]
    pub fn max_pending_bytes(&self) -> usize {
        self.max_pending_bytes
    }

    /// Concatenates the currently retained tail text without draining the queue.
    #[must_use]
    pub fn retained_tail_text(&self) -> String {
        let mut out = String::with_capacity(self.pending_bytes);
        for chunk in &self.pending {
            out.push_str(&chunk.text);
        }
        out
    }

    /// Clears all retained chunks and counters (e.g. when a run is reset).
    pub fn clear(&mut self) {
        self.pending.clear();
        self.pending_bytes = 0;
        self.completed_omitted_lines = 0;
        self.partial_line_omitted = false;
        self.omitted_bytes = 0;
    }
}

/// Finds the smallest valid UTF-8 byte offset `>= min_trim` that lands right after a newline
/// when one exists in the remaining string, preserving complete lines in the tail.
fn find_clean_trim_boundary(text: &str, min_trim: usize) -> usize {
    if min_trim >= text.len() {
        return text.len();
    }
    let mut start = min_trim;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    if let Some(rel_nl) = text[start..].find('\n') {
        start + rel_nl + 1
    } else {
        start
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_adjacent_same_stream_chunks_under_64kb_and_keeps_distinct_streams_separate() {
        let mut buf = DockTerminalBuffer::new();
        buf.push_chunk(DockStream::Stdout, "hello ");
        buf.push_chunk(DockStream::Stdout, "world\n");
        buf.push_chunk(DockStream::Stderr, "warn\n");
        buf.push_chunk(DockStream::Stdout, "next\n");

        assert_eq!(buf.coalesced_merges(), 1);
        assert_eq!(buf.pending_chunk_count(), 3);
        assert_eq!(buf.omitted_lines(), 0);
        assert_eq!(buf.omitted_banner(), None);
        assert_eq!(buf.retained_tail_text(), "hello world\nwarn\nnext\n");
    }

    #[test]
    fn enforces_2mb_cap_exact_omitted_lines_and_preserves_tail() {
        let mut buf = DockTerminalBuffer::with_limits(1_024, 256);
        let total_lines = 200u64;
        for idx in 1..=total_lines {
            buf.push_chunk(
                DockStream::Stdout,
                &format!("line-{idx:04}: payload-data\n"),
            );
        }

        assert!(buf.pending_bytes() <= 1_024);
        assert!(buf.peak_pending_bytes() <= 1_024);
        let tail = buf.retained_tail_text();
        let kept_lines = tail.lines().count() as u64;
        assert_eq!(buf.omitted_lines() + kept_lines, total_lines);
        assert_eq!(
            buf.omitted_banner().as_deref(),
            Some(format!("{} lines omitted", buf.omitted_lines()).as_str())
        );
        assert!(tail.ends_with("line-0200: payload-data\n"));
    }

    #[test]
    fn drain_tick_caps_work_per_frame_without_wall_clock() {
        let mut buf = DockTerminalBuffer::with_limits(DOCK_MAX_PENDING_BYTES, 16);
        for idx in 0..100 {
            let stream = if idx % 2 == 0 {
                DockStream::Stdout
            } else {
                DockStream::Stderr
            };
            buf.push_chunk(stream, &format!("chunk-{idx:03}\n"));
        }
        assert_eq!(buf.pending_chunk_count(), 100);

        let batch1 = buf.drain_tick(DOCK_MAX_SLICES_PER_TICK);
        assert_eq!(batch1.slices_processed, DOCK_MAX_SLICES_PER_TICK);
        assert_eq!(batch1.remaining_pending_slices, 68);

        let batch2 = buf.drain_tick(DOCK_MAX_SLICES_PER_TICK);
        assert_eq!(batch2.slices_processed, DOCK_MAX_SLICES_PER_TICK);
        assert_eq!(batch2.remaining_pending_slices, 36);
    }
}
