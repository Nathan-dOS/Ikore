use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gpui::SharedString;
use ikore_core::AppCore;
use ikore_core::llm::{LlmEventEnvelope, LlmExecutionSnapshot, LlmRoutingMetric, LlmStreamEvent};
use ikore_core::persistence_service::{
    GetLlmExecutionSnapshotRequest, LogFrame, LogRunDetail, LogsQuery, LogsReading,
    PersistenceCommandError, PersistenceServiceError,
};
use ikore_core::workspace_service::WorkspaceChangedEvent;

use crate::errors::UiCommandError;

const MAX_VISIBLE_EVENTS: usize = 200;
/// Bytes of live LLM output kept for the Logs monitor. The whole string is re-shaped on every
/// streamed batch, so an unbounded answer would stall the window; the persisted execution keeps
/// the full text.
const MAX_VISIBLE_OUTPUT_BYTES: usize = 32 * 1024;
const OUTPUT_TRIMMED_MARKER: &str = "[earlier output trimmed]
";

/// Keeps the last `MAX_VISIBLE_OUTPUT_BYTES` of `output` (on a char boundary) behind a marker.
fn keep_output_tail(output: String) -> String {
    if output.len() <= MAX_VISIBLE_OUTPUT_BYTES {
        return output;
    }
    let mut start = output.len() - MAX_VISIBLE_OUTPUT_BYTES;
    while !output.is_char_boundary(start) {
        start += 1;
    }
    let body = output[start..]
        .strip_prefix(OUTPUT_TRIMMED_MARKER)
        .unwrap_or(&output[start..]);
    format!("{OUTPUT_TRIMMED_MARKER}{body}")
}

pub(crate) type LogsFuture<T> =
    Pin<Box<dyn Future<Output = Result<T, UiCommandError>> + Send + 'static>>;

/// How the providers of the app have been doing, for the panel of the Logs.
#[derive(Debug, Clone, Default)]
pub(crate) struct LogsSnapshot {
    pub(crate) metrics: Vec<LlmRoutingMetric>,
}

pub(crate) trait LogsBackend: Send + Sync {
    fn observability(&self) -> LogsFuture<LogsSnapshot>;
    fn execution_snapshot(&self, execution_id: String) -> LogsFuture<LlmExecutionSnapshot>;
    /// Every run of a project since a moment (RFC 3339), with what was kept of each.
    fn reading(&self, project_id: String, since: String) -> LogsFuture<LogsReading>;
    /// One run with the whole content of what was kept.
    fn run(&self, project_id: String, run_id: String) -> LogsFuture<LogRunDetail>;
    /// The raw output of a session, while its recording is kept.
    fn recording(&self, project_id: String, run_id: String) -> LogsFuture<Option<Vec<LogFrame>>>;
}

/// Runs of each engine read at most for one screen.
const MOST_RUNS: usize = 1_000;

pub(crate) struct CoreLogsBackend {
    core: Arc<AppCore>,
}

impl CoreLogsBackend {
    pub(crate) fn new(core: Arc<AppCore>) -> Self {
        Self { core }
    }

    /// Runs a read of the database away from the thread that draws.
    fn read<T: Send + 'static>(
        &self,
        read: impl FnOnce(&AppCore) -> Result<T, PersistenceServiceError> + Send + 'static,
    ) -> LogsFuture<T> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || read(&core))
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("log reader interrupted: {error}"))
                })?
                .map_err(command_error)
        })
    }
}

fn command_error(
    error: ikore_core::persistence_service::PersistenceServiceError,
) -> UiCommandError {
    UiCommandError::from(PersistenceCommandError::from(error))
}

impl LogsBackend for CoreLogsBackend {
    fn observability(&self) -> LogsFuture<LogsSnapshot> {
        self.read(|core| {
            Ok(LogsSnapshot {
                metrics: core.persistence().get_llm_routing_metrics()?.metrics,
            })
        })
    }

    fn execution_snapshot(&self, execution_id: String) -> LogsFuture<LlmExecutionSnapshot> {
        let core = Arc::clone(&self.core);
        let runtime = core.runtime_handle().clone();
        Box::pin(async move {
            runtime
                .spawn_blocking(move || {
                    core.persistence()
                        .get_llm_execution_snapshot(GetLlmExecutionSnapshotRequest { execution_id })
                })
                .await
                .map_err(|error| {
                    UiCommandError::worker(format!("resync worker interrupted: {error}"))
                })?
                .map(|response| response.snapshot)
                .map_err(command_error)
        })
    }

    fn reading(&self, project_id: String, since: String) -> LogsFuture<LogsReading> {
        self.read(move |core| {
            core.persistence().logs_reading(
                &project_id,
                &LogsQuery {
                    since,
                    most_runs: MOST_RUNS,
                },
            )
        })
    }

    fn run(&self, project_id: String, run_id: String) -> LogsFuture<LogRunDetail> {
        self.read(move |core| core.persistence().log_run(&project_id, &run_id))
    }

    fn recording(&self, project_id: String, run_id: String) -> LogsFuture<Option<Vec<LogFrame>>> {
        self.read(move |core| core.persistence().log_recording(&project_id, &run_id))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SequenceClassification {
    Next,
    Stale,
    Gap,
}

#[derive(Debug, Clone)]
pub(crate) struct RuntimeEventRecord {
    pub(crate) category: SharedString,
    pub(crate) name: SharedString,
    pub(crate) summary: SharedString,
    pub(crate) sequence: Option<u64>,
    pub(crate) timestamp: SharedString,
}

#[derive(Debug, Default)]
pub(crate) struct LogsModel {
    pub(crate) collapsed_routing: bool,
    pub(crate) collapsed_events: bool,
    pub(crate) visible_event_limit: usize,
    routing_visibility_initialized: bool,
    pub(crate) snapshot: LogsSnapshot,
    pub(crate) loading: bool,
    pub(crate) poll_in_flight: bool,
    pub(crate) events: Vec<RuntimeEventRecord>,
    pub(crate) visible_output: SharedString,
    pub(crate) visible_output_complete: bool,
    pub(crate) active_execution_id: Option<SharedString>,
    pub(crate) active_generation_id: Option<SharedString>,
    pub(crate) error: Option<UiCommandError>,
    resync_pending: bool,
    poll_generation: u64,
    resync_generation: u64,
    last_sequences: HashMap<(String, String), u64>,
}

impl LogsModel {
    pub(crate) fn begin_poll(&mut self) -> Option<u64> {
        if self.poll_in_flight {
            return None;
        }
        self.poll_in_flight = true;
        self.loading = self.snapshot.metrics.is_empty();
        self.poll_generation = self.poll_generation.saturating_add(1);
        Some(self.poll_generation)
    }

    pub(crate) fn apply_poll(&mut self, generation: u64, snapshot: LogsSnapshot) -> bool {
        if generation != self.poll_generation {
            return false;
        }
        self.poll_in_flight = false;
        self.loading = false;
        self.error = None;
        if !self.routing_visibility_initialized && !snapshot.metrics.is_empty() {
            self.collapsed_routing = snapshot.metrics.len() > 3;
            self.routing_visibility_initialized = true;
        }
        self.snapshot = snapshot;
        true
    }

    pub(crate) fn visible_events(&self) -> impl Iterator<Item = &RuntimeEventRecord> {
        self.events
            .iter()
            .rev()
            .take(self.visible_event_limit.max(50))
    }

    pub(crate) fn show_more_events(&mut self) {
        self.visible_event_limit = self.visible_event_limit.max(50).saturating_add(50);
    }

    pub(crate) fn fail_poll(&mut self, generation: u64, error: UiCommandError) -> bool {
        if generation != self.poll_generation {
            return false;
        }
        self.poll_in_flight = false;
        self.loading = false;
        self.error = Some(error);
        true
    }

    pub(crate) fn record_workspace(&mut self, event: WorkspaceChangedEvent) {
        self.push_event(RuntimeEventRecord {
            category: "watcher".into(),
            name: event.kind.into(),
            summary: event.relative_path.into(),
            sequence: None,
            timestamp: crate::time::current_time_only().into(),
        });
    }

    pub(crate) fn record_llm(&mut self, envelope: LlmEventEnvelope) -> SequenceClassification {
        self.record_llm_batch(std::iter::once(envelope))
    }

    /// Applies a contiguous group of LLM events while materializing `visible_output` once. The
    /// event receiver still validates every sequence number, so batching presentation never
    /// hides a gap or changes the persisted event order.
    pub(crate) fn record_llm_batch(
        &mut self,
        envelopes: impl IntoIterator<Item = LlmEventEnvelope>,
    ) -> SequenceClassification {
        let mut result = SequenceClassification::Stale;
        let mut pending_output: Option<String> = None;

        for envelope in envelopes {
            let classification = self.classify(&envelope);
            let summary = llm_summary(&envelope.event);
            self.push_event(RuntimeEventRecord {
                category: "llm".into(),
                name: envelope.event.event_name().into(),
                summary: summary.into(),
                sequence: Some(envelope.sequence),
                timestamp: crate::time::current_time_only().into(),
            });

            if classification == SequenceClassification::Stale {
                continue;
            }
            result = classification;
            self.active_execution_id = Some(envelope.execution_id.clone().into());
            self.active_generation_id = Some(envelope.generation_id.clone().into());
            if classification == SequenceClassification::Gap {
                self.visible_output_complete = false;
                self.resync_pending = true;
                result = SequenceClassification::Gap;
                continue;
            }
            if self.resync_pending {
                continue;
            }

            match envelope.event {
                LlmStreamEvent::RouteStarted { .. } => {
                    pending_output = Some(String::new());
                    self.visible_output_complete = false;
                }
                LlmStreamEvent::TokenDelta { text } => {
                    pending_output
                        .get_or_insert_with(|| self.visible_output.to_string())
                        .push_str(&text);
                }
                LlmStreamEvent::RouteCompleted { .. } => self.visible_output_complete = true,
                LlmStreamEvent::RouteFailed { .. } => self.visible_output_complete = false,
                _ => {}
            }
        }

        if let Some(output) = pending_output {
            self.visible_output = keep_output_tail(output).into();
        }
        result
    }

    pub(crate) fn begin_resync(&mut self) -> u64 {
        self.resync_generation = self.resync_generation.saturating_add(1);
        self.resync_generation
    }

    pub(crate) fn apply_execution_snapshot(
        &mut self,
        request_generation: u64,
        snapshot: LlmExecutionSnapshot,
    ) -> bool {
        if request_generation != self.resync_generation {
            return false;
        }
        if self
            .active_execution_id
            .as_ref()
            .is_none_or(|id| id.as_ref() != snapshot.execution_id)
            || self
                .active_generation_id
                .as_ref()
                .is_none_or(|id| id.as_ref() != snapshot.generation_id)
        {
            return false;
        }
        self.visible_output = snapshot.visible_output.unwrap_or_default().into();
        self.visible_output_complete = snapshot.visible_output_complete;
        self.resync_pending = false;
        true
    }

    fn classify(&mut self, envelope: &LlmEventEnvelope) -> SequenceClassification {
        let key = (
            envelope.execution_id.clone(),
            envelope.generation_id.clone(),
        );
        let previous = self.last_sequences.get(&key).copied().unwrap_or(0);
        if envelope.sequence <= previous {
            return SequenceClassification::Stale;
        }
        self.last_sequences.insert(key, envelope.sequence);
        if envelope.sequence == previous.saturating_add(1) {
            SequenceClassification::Next
        } else {
            SequenceClassification::Gap
        }
    }

    fn push_event(&mut self, event: RuntimeEventRecord) {
        self.events.push(event);
        let overflow = self.events.len().saturating_sub(MAX_VISIBLE_EVENTS);
        if overflow > 0 {
            self.events.drain(0..overflow);
        }
    }
}

fn llm_summary(event: &LlmStreamEvent) -> String {
    match event {
        LlmStreamEvent::RouteStarted { route_id } => format!("route {route_id} started"),
        LlmStreamEvent::AttemptStarted {
            ordinal,
            provider_id,
            model,
            ..
        } => format!("attempt {ordinal}: {provider_id}/{model}"),
        LlmStreamEvent::TokenDelta { text } => {
            crate::companion_reading::plural(text.chars().count(), "character", "characters")
        }
        LlmStreamEvent::AttemptFailed {
            ordinal,
            error_code,
        } => format!("attempt {ordinal} failed: {error_code}"),
        LlmStreamEvent::RouteCompleted {
            provider_id, model, ..
        } => format!("completed by {provider_id}/{model}"),
        LlmStreamEvent::RouteFailed { error_code, .. } => {
            format!("route failed: {error_code}")
        }
        LlmStreamEvent::ResilienceChanged {
            scope_id,
            from_state,
            to_state,
            ..
        } => format!("{scope_id}: {from_state} → {to_state}"),
    }
}

#[cfg(test)]
mod output_tail_tests {
    use super::*;

    #[test]
    fn live_output_keeps_a_bounded_tail_on_a_char_boundary() {
        let short = "answer".to_string();
        assert_eq!(keep_output_tail(short.clone()), short);

        let long = format!("{}{}", "→".repeat(MAX_VISIBLE_OUTPUT_BYTES), "the end");
        let kept = keep_output_tail(long);
        assert!(kept.starts_with(OUTPUT_TRIMMED_MARKER));
        assert!(kept.ends_with("the end"));
        assert!(kept.len() <= MAX_VISIBLE_OUTPUT_BYTES + OUTPUT_TRIMMED_MARKER.len());
        // Trimming again (the next streamed batch) never stacks markers.
        let again = keep_output_tail(format!("{kept}{}", "x".repeat(10)));
        assert_eq!(again.matches(OUTPUT_TRIMMED_MARKER).count(), 1);
    }
}

#[cfg(test)]
mod tests {
    use ikore_core::llm::{LlmEventEnvelope, LlmExecutionSnapshot, LlmStreamEvent};
    use serde_json::json;

    use super::{LogsModel, SequenceClassification};

    fn event(sequence: u64) -> LlmEventEnvelope {
        LlmEventEnvelope {
            protocol_version: 1,
            execution_id: "execution-1".into(),
            generation_id: "generation-1".into(),
            sequence,
            context: None,
            event: LlmStreamEvent::TokenDelta { text: "x".into() },
        }
    }

    #[test]
    fn classifies_consecutive_stale_and_gap_llm_events() {
        let mut model = LogsModel::default();

        assert_eq!(model.record_llm(event(1)), SequenceClassification::Next);
        assert_eq!(model.record_llm(event(1)), SequenceClassification::Stale);
        assert_eq!(model.record_llm(event(3)), SequenceClassification::Gap);
        assert_eq!(model.record_llm(event(4)), SequenceClassification::Next);
        assert_eq!(model.visible_output, "x");
        assert!(!model.visible_output_complete);
    }

    #[test]
    fn batches_contiguous_deltas_without_losing_sequence_or_output() {
        let mut model = LogsModel::default();
        let mut second = event(2);
        second.event = LlmStreamEvent::TokenDelta { text: "y".into() };
        let mut third = event(3);
        third.event = LlmStreamEvent::TokenDelta { text: "z".into() };

        assert_eq!(
            model.record_llm_batch(vec![event(1), second, third]),
            SequenceClassification::Next
        );
        assert_eq!(model.visible_output, "xyz");
        assert_eq!(model.events.len(), 3);
        assert_eq!(
            model.events.last().and_then(|event| event.sequence),
            Some(3)
        );
    }

    #[test]
    fn caps_visible_runtime_events_at_two_hundred() {
        let mut model = LogsModel::default();
        for sequence in 1..=225 {
            model.record_llm(event(sequence));
        }
        assert_eq!(model.events.len(), 200);
        assert_eq!(model.events[0].sequence, Some(26));
        assert_eq!(model.visible_events().count(), 50);
        assert_eq!(model.visible_events().next().unwrap().sequence, Some(225));
        model.show_more_events();
        assert_eq!(model.visible_events().count(), 100);
        assert_eq!(model.events.len(), 200);
    }

    #[test]
    fn resynchronizes_gap_and_rejects_a_late_snapshot() {
        let mut model = LogsModel::default();
        model.record_llm(event(1));
        assert_eq!(model.record_llm(event(3)), SequenceClassification::Gap);
        let stale_request = model.begin_resync();
        let current_request = model.begin_resync();
        let snapshot = || LlmExecutionSnapshot {
            execution_id: "execution-1".into(),
            generation_id: "generation-1".into(),
            route_id: "route-1".into(),
            status: "streaming".into(),
            decision: json!({}),
            next_eligible_at: None,
            visible_output: Some("reliable snapshot".into()),
            visible_output_complete: false,
            attempts: Vec::new(),
        };

        assert!(!model.apply_execution_snapshot(stale_request, snapshot()));
        assert!(model.apply_execution_snapshot(current_request, snapshot()));
        assert_eq!(model.visible_output, "reliable snapshot");
        assert_eq!(model.record_llm(event(4)), SequenceClassification::Next);
        assert_eq!(model.visible_output, "reliable snapshotx");
    }

    #[test]
    fn prevents_overlapping_observability_polls() {
        let mut model = LogsModel::default();
        let generation = model.begin_poll().unwrap();
        assert!(model.begin_poll().is_none());
        assert!(model.apply_poll(generation, Default::default()));
        assert!(model.begin_poll().is_some());
    }
}
