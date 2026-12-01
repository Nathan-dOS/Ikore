//! Sky batch events (`stars.stale`, `stars.quarantined`) and `docs_stale` domain trigger bridge (`CO-R16`, `E10`, `E12`).

use serde::{Deserialize, Serialize};

use crate::coordinates::StarStateTransition;
use crate::observatory::StarId;

/// Event types emitted by Sky into `sky_events` (`CO-R16`, `E10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SkyEventKind {
    #[serde(rename = "stars.stale")]
    StarsStale,
    #[serde(rename = "stars.quarantined")]
    StarsQuarantined,
}

/// Cause recorded inside a Sky batch event envelope (`E10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyEventCauseKind {
    Reindex,
    BranchSwitch,
    GitArrival,
    HumanEdit,
    Publication,
}

/// Structured cause block in `SkyEventEnvelope` (`E10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkyEventCause {
    pub kind: SkyEventCauseKind,
    pub paths: Vec<String>,
}

/// Batch event envelope emitted once per event type and `(project, branch)` per generation (`CO-R16`, `E10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkyEventEnvelope {
    pub event: SkyEventKind,
    pub project_id: String,
    pub branch_ref: String,
    pub head_oid: String,
    pub generation_seq: u64,
    pub cause: SkyEventCause,
    pub stars: Vec<StarStateTransition>,
}

/// New `docs_stale` domain event payload emitted by Sky in slice `4i` (`E10`, `V79`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocsStalePayload {
    pub kind: String,
    pub event: String,
    pub source: String,
    pub branch_ref: String,
    pub head_oid: String,
    pub generation_seq: u64,
    pub star_ids: Vec<StarId>,
}

/// Emission outcome combining `sky_events` and transactional `domain_trigger_outbox` (`E10`, `E12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyEventEmissionOutcome {
    pub sky_event_rows_written: usize,
    pub docs_stale_outbox_rows_written: usize,
    pub subject_id: Option<String>,
    pub reemitted_after_crash: bool,
}

/// Builds deduplicated batch `stars.stale` / `stars.quarantined` envelopes for one generation (`CO-R16`, `E10`, `4f`).
pub fn build_generation_event_envelopes(
    _project_id: &str,
    _branch_ref: &str,
    _head_oid: &str,
    _generation_seq: u64,
    _cause: SkyEventCause,
    _transitions: &[StarStateTransition],
) -> Vec<SkyEventEnvelope> {
    todo!("sky:4f")
}

/// Re-derives and emits missing `sky_events` after a simulated crash between generation commit and event persistence (`E10`, `E12`, `4f`).
pub fn replay_unemitted_generation_events(
    _already_emitted_generation_seq: u64,
    _committed_generation_seq: u64,
    _envelopes: &[SkyEventEnvelope],
) -> Vec<SkyEventEnvelope> {
    todo!("sky:4f")
}

/// Formats the canonical `domain_trigger_outbox.subject_id` string `sky:<branch>:<generationSeq>:stars.stale` (`E10`, `4i`).
pub fn format_docs_stale_subject_id(_branch_ref: &str, _generation_seq: u64) -> String {
    todo!("sky:4i")
}

/// Builds the `docs_stale` JSON payload from a `stars.stale` batch envelope (`E10`, `4i`).
pub fn build_docs_stale_payload(_envelope: &SkyEventEnvelope) -> Option<DocsStalePayload> {
    todo!("sky:4i")
}

/// Emits `sky_events` and (for `stars.stale` when a listener exists) deduplicated `docs_stale` in the same SQLite transaction without requiring a new unique index (`E10`, `E12`, `4i`).
pub fn emit_sky_events_and_docs_stale_in_tx(
    _envelope: &SkyEventEnvelope,
    _has_ready_docs_stale_listener: bool,
    _existing_outbox_subject_ids: &[String],
) -> SkyEventEmissionOutcome {
    todo!("sky:4i")
}
