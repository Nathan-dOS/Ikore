//! Host capabilities. Authorization proofs remain opaque and are validated by their issuer.

use crate::terminals::{CliBackend, SafeCliWorkspace, TerminalError, TerminalRun};
use ikore_contracts::{
    AgentExecutionTarget, CliTimeoutBudget, ResponseFormat, TokenCounts, UnitDispatch, UsageContext,
};
use std::{
    any::Any,
    fmt::Debug,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

pub use ikore_contracts::redaction::{
    ContextRedaction, MAX_REDACTION_SPANS, RedactionResult, RedactionSpan,
    SANITIZATION_POLICY_VERSION,
};

/// An opaque host-issued proof. Candidates must be checked by `TerminalHost::prepare_input`.
pub trait InputProof: Any + Debug + Send + Sync {
    fn as_any(&self) -> &dyn Any;
    fn system_prompt(&self) -> &str;
    fn user_prompt(&self) -> &str;
    fn policy_identity(&self) -> &str;
    fn redaction_count(&self) -> u64;
    fn categories(&self) -> &[String];
    fn original_bytes(&self) -> usize;
}

pub type PreparedModelInput = Arc<dyn InputProof>;

pub trait TerminalUsageRecorder: Send + Sync {
    fn observe_line(&self, line: &[u8]) -> rusqlite::Result<()>;
    fn totals(&self) -> TokenCounts;
    fn output_tokens_so_far(&self) -> u64;
    fn record_live_partial(&self) -> rusqlite::Result<()>;
    fn mark_partial(&self) -> rusqlite::Result<()>;
}

/// Application services required by the CLI subsystem; no callback runs with raw output in logs.
pub trait TerminalHost: Debug + Send + Sync {
    /// An alternate CLI is denied unless the host proves this exact compositional attempt
    /// has a prior quota refusal, an approved reserve and a live dispatch permit.
    fn quota_retry_account(
        &self,
        _db: &rusqlite::Connection,
        _retry: QuotaRetry<'_>,
    ) -> Option<ApprovedAccount> {
        None
    }
    fn redact_context(&self, text: &str) -> Result<ContextRedaction, String>;
    fn redact_secrets(&self, text: &str) -> Result<RedactionResult, String>;
    fn sanitize_model_text_counted(&self, text: &str) -> Result<RedactionResult, String>;
    fn prepare_input(
        &self,
        system: &str,
        user: &str,
        candidate: Option<PreparedModelInput>,
    ) -> Result<PreparedModelInput, TerminalError>;
    fn record_prepared_input(
        &self,
        db_path: &Path,
        project: &str,
        pulse: Option<&str>,
        call_id: &str,
        proof: &PreparedModelInput,
    ) -> Result<(), TerminalError>;
    fn prepare_workspace(
        &self,
        db_path: &Path,
        workspace: &Path,
        run: &TerminalRun,
    ) -> Result<SafeCliWorkspace, TerminalError> {
        crate::terminals::materialize_safe_workspace(self, db_path, workspace, run)
    }
    fn prepare_snapshot(
        &self,
        _db_path: &Path,
        _workspace: &Path,
        _run: &TerminalRun,
        _max_files: usize,
        _max_bytes: u64,
    ) -> Result<SnapshotPreparation, TerminalError> {
        Err(TerminalError::Security(
            "snapshot source capability is unavailable".into(),
        ))
    }
    fn record_snapshot(
        &self,
        db_path: &Path,
        run: &TerminalRun,
        snapshot: &SnapshotPreparation,
        duration_ms: u64,
    ) -> Result<(), TerminalError>;
    fn create_usage_recorder(
        &self,
        db_path: &Path,
        context: UsageContext,
        backend: CliBackend,
    ) -> rusqlite::Result<Arc<dyn TerminalUsageRecorder>>;
    /// Records a run's status change in the host's exchange log (ADR-037
    /// M2), inside the transaction that changed it; an error rolls the
    /// change back. The default records nothing.
    fn record_run_status(
        &self,
        _transaction: &rusqlite::Connection,
        _project_id: &str,
        _run_id: &str,
        _status: crate::terminals::TerminalRunStatus,
    ) -> rusqlite::Result<()> {
        Ok(())
    }

    /// Projects persisted redacted terminal events into the host's unified
    /// execution timeline inside the same transaction (Feature 28 Sublayer 2D,
    /// `N207`). Default is a no-op for standalone terminal unit tests.
    fn record_timeline_events(
        &self,
        _transaction: &rusqlite::Connection,
        _run: &TimelineRunMetadata,
        _events: &[crate::terminals::TerminalEvent],
    ) -> rusqlite::Result<()> {
        Ok(())
    }

    /// Opens a host-managed timed recording session (`stream.cast` + `seek.idx` + `prompt.txt`)
    /// for a live CLI process run (`N95`, `N207`, `G9`). Default returns `Ok(None)` for standalone
    /// terminal unit tests.
    fn open_recording_session(
        &self,
        _db_path: &Path,
        _run: &TerminalRun,
    ) -> Result<Option<Box<dyn TerminalRecordingSession>>, String> {
        Ok(None)
    }
}

/// Outcome of writing one chunk to a live timed recording (`G9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingWriteOutcome {
    Written,
    Truncated { limit_bytes: u64 },
}

/// Host-managed timed recording session held on the background event coordinator thread
/// for one CLI run (`N95`, `N207`, `G9`).
///
/// Implementations hold the `CacheUse` lease until closed or dropped, flush/close cleanly on
/// both `finish` and `Drop`, and never run on the UI thread.
pub trait TerminalRecordingSession: Send {
    fn write_prompt(&mut self, prompt: &str) -> Result<(), String>;
    fn append_chunk(
        &mut self,
        stream: crate::terminals::RecordedStream,
        text: &str,
    ) -> Result<RecordingWriteOutcome, String>;
    fn finish(self: Box<Self>) -> Result<(), String>;
}

/// Minimal run identity metadata passed into [`TerminalHost::record_timeline_events`]
/// inside the same transaction that persists `terminal_events`.
#[derive(Debug, Clone)]
pub struct TimelineRunMetadata {
    pub run_id: String,
    pub project_id: String,
    pub execution_id: String,
    pub agent_role: Option<ikore_contracts::AgentRole>,
    pub slot_id: String,
    pub agent_run_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ExecutionId(pub String);

#[derive(Debug, Clone, Default)]
pub struct TerminalDispatchPolicy {
    pub prepared_input: Option<PreparedModelInput>,
    pub cli_timeout: Option<CliTimeoutBudget>,
    pub unit: Option<UnitDispatch>,
    pub strict_schema: Option<serde_json::Value>,
    /// When true, native CLI subagents are permitted with warning + full telemetry (`I35`, `N115`).
    pub allow_cli_subagents: bool,
}

/// Only transport inputs; routing, provider selection and request ownership remain with the host.
#[derive(Debug, Clone)]
pub struct LlmRequest {
    pub execution_id: ExecutionId,
    pub project_id: String,
    pub pulsation_id: Option<String>,
    pub job_id: Option<String>,
    pub agent_run_id: Option<String>,
    pub job_chain: String,
    pub target: AgentExecutionTarget,
    pub stage: String,
    pub system_prompt: String,
    pub user_prompt: String,
    pub response_format: ResponseFormat,
    pub max_output_tokens: u32,
    pub deadline: Instant,
    pub dispatch: TerminalDispatchPolicy,
}

/// A safe source selected and projected by the host, ready for runtime materialization.
#[derive(Clone)]
pub struct SnapshotFile {
    pub relative_path: PathBuf,
    pub original_sha256: [u8; 32],
    pub projected_content: String,
}

#[derive(Clone)]
pub struct SnapshotPreparation {
    pub policy_identity: String,
    pub files: Vec<SnapshotFile>,
    pub redaction_count: u64,
    pub categories: Vec<String>,
    pub applied_exceptions: Vec<String>,
    pub original_bytes: usize,
}

/// Identities of a single fresh repair attempt (or its Path C in-turn continuation)
/// under a different CLI model.
pub struct QuotaRetry<'a> {
    pub project: &'a str,
    pub pulse: &'a str,
    pub role: &'a str,
    pub agent_run: Option<&'a str>,
    pub llm_execution: Option<&'a str>,
    pub job: Option<&'a str>,
    pub parent_run: Option<&'a str>,
    pub from_backend: Option<&'a str>,
    pub from_model: Option<&'a str>,
    pub backend: Option<&'a str>,
    pub model: Option<&'a str>,
}

/// Project-scoped account sealed by the approved mandate. A primary account
/// must not be resolved again through the last globally selected CLI profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovedAccount {
    Primary,
    Extra(uuid::Uuid),
}
