//! Sky search and proposal tools, grants, budget, transports, MCP, Path C, and IPC concurrency (`ST-R01`–`ST-R16`, `E1`–`E5`, `E11`, `E12`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::coordinates::CoordinateSpec;
use crate::observatory::{
    ConstellationId, ConstellationType, SectionRevisionBase, StarId, StarKind, StarRevisionBase,
};
use crate::search::{
    HostSearchContext, SearchQueryType, SearchRequest, SearchResponse, StarHit, StarLineProjection,
};

/// Opaque execution identifier isolating tokens, budgets, proposals, replay, and `F8` attempts (`E2`, `E3`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ExecutionId(pub String);

/// Capability grant taxonomy under `ADR-043` (`ST-R03`, `ST-R14`–`ST-R16`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SkyCapability {
    Search(SearchQueryType),
    ReadStar,
    ProposeStarsUpsert(StarKind),
    ProposeStarsDelete(StarKind),
    ProposeConstellationEnsure(ConstellationType),
    ProposeConstellationInspect(ConstellationType),
    ProposeConstellationSetProse(ConstellationType),
}

/// Configurable Sky grants and budgets for an executor (`ST-R03`, `ST-R04`, `ST-R08`, `C8`, `C32`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutorSkyPolicy {
    pub executor_id: String,
    pub host_context_only: bool,
    pub capabilities: Vec<SkyCapability>,
    pub query_limit: u32,
    pub proposal_limit: u32,
}

/// Deterministic error codes returned by Sky tools (`ST-R01`–`ST-R16`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolErrorCode {
    InvalidQuery,
    ContextUnavailable,
    TypeNotGranted,
    ToolNotGranted,
    KindNotGranted,
    BudgetExhausted,
    SkyBusy,
    UnknownStar,
    RetiredStar,
    StarConflict,
    UnknownConstellation,
    ConstellationConflict,
    SectionConflict,
    InvalidProposal,
    ProposalLimitExceeded,
    InvalidExecution,
    TransportUnavailable,
    UnsupportedObservatoryFormat,
    IndexUnavailable,
    FrameTooLarge,
}

/// Wire error body inside `ToolErrorEnvelope` (`ST-R13`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolErrorBody {
    pub code: ToolErrorCode,
    pub message: String,
}

/// Standard `{"error":{"code":"...","message":"..."}}` envelope (`ST-R13`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolErrorEnvelope {
    pub error: ToolErrorBody,
}

/// Request payload for `read_star` (`ST-R06`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadStarRequest {
    pub id: StarId,
}

/// Response payload for `read_star` (`ST-R06`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadStarResponse {
    pub star: StarHit,
}

/// Proposal item for `propose_stars` (`ST-R07`, `ST-R16`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProposeStarItem {
    Upsert {
        key: String,
        constellation: ConstellationId,
        heading: String,
        kind: StarKind,
        text: String,
        coordinates: Option<CoordinateSpec>,
        also: Vec<CoordinateSpec>,
        lines: Vec<StarLineProjection>,
        id: Option<StarId>,
        base: Option<StarRevisionBase>,
    },
    Delete {
        key: String,
        constellation: ConstellationId,
        id: StarId,
        base: StarRevisionBase,
    },
}

/// Request payload for `propose_stars` (`ST-R07`, `ST-R08`, `ST-R16`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProposeStarsRequest {
    pub items: Vec<ProposeStarItem>,
}

/// Accepted item receipt (`ST-R07`, `ST-R08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AcceptedStarProposal {
    pub key: String,
    pub id: StarId,
}

/// Rejected item detail (`ST-R08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RejectedStarProposal {
    pub key: String,
    pub errors: Vec<ToolErrorBody>,
    pub state: String,
}

/// Response payload for `propose_stars` (`ST-R08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposeStarsResponse {
    pub accepted: Vec<AcceptedStarProposal>,
    pub rejected: Vec<RejectedStarProposal>,
}

/// Request payload for `propose_constellation` (`ST-R14`, `ST-R15`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProposeConstellationRequest {
    Ensure {
        key: String,
        path: String,
        #[serde(rename = "type")]
        constellation_type: ConstellationType,
        title: String,
        region: Option<String>,
    },
    Inspect {
        path: String,
        heading: Option<String>,
    },
    SetProse {
        key: String,
        constellation: ConstellationId,
        heading: String,
        #[serde(rename = "sectionBase")]
        section_base: SectionRevisionBase,
        text: String,
    },
}

/// Response payload for `propose_constellation` (`ST-R14`, `ST-R15`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposeConstellationResponse {
    pub constellation: ConstellationId,
    pub path: Option<String>,
    pub status: Option<String>,
    pub headings: Option<Vec<String>>,
    pub heading: Option<String>,
    pub text: Option<String>,
    pub section_base: Option<SectionRevisionBase>,
}

/// CLI adapter capabilities extended with `supports_mcp` (`ST-R10`, `ST-R11`, `ST-R12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CliTransportCapabilities {
    pub backend: String,
    pub adapter_version: String,
    pub supports_mcp: bool,
    pub native_resume: bool,
}

/// Negotiated transport regime for a CLI execution (`ST-R10`–`ST-R12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum CliTransportDecision {
    Mcp {
        bridge_binary: PathBuf,
        env_token_var: String,
        env_pipe_var: String,
        announced_tools: Vec<String>,
    },
    PathC {
        editor_warning: String,
        console_warning: String,
        injection_failure_warning: Option<String>,
    },
    Disabled {
        red_alert: String,
        capabilities_removed: bool,
    },
}

/// Events affecting `ikore-mcp` execution token revocation (`ST-R10`, `E2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenRevocationEvent {
    ExecutionEnded,
    ExecutionCancelled,
    ProjectClosed,
    ProjectDeleted,
    BranchSwitched,
    HostCommitSameBranch,
    ExternalHeadAdvanceSameBranch,
}

/// Concurrent IPC listener limits (`E4`, `ST-R04`, `ST-R13`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcListenerLimits {
    pub max_connections: usize,
    pub max_in_flight_per_connection: usize,
    pub max_frame_bytes: usize,
    pub queue_timeout_ms: u64,
}

/// Stateful query budget whose remaining balance is observed directly by callers and tests (`ST-R04`, `ST-R13`, `E5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryBudget {
    _private: (),
}

impl QueryBudget {
    /// Creates a new live budget with `limit` available queries (`ST-R04`).
    pub fn new(_limit: u32) -> Self {
        todo!("sky:4e")
    }

    /// Returns the remaining unspent query balance (`ST-R04`, `ST-R13`, `E5`).
    pub fn remaining(&self) -> u32 {
        todo!("sky:4e")
    }

    /// Returns the number of queries consumed so far (`ST-R04`).
    pub fn used(&self) -> u32 {
        todo!("sky:4e")
    }

    /// Returns the configured limit for this execution (`ST-R04`).
    pub fn limit(&self) -> u32 {
        todo!("sky:4e")
    }
}

/// Live state of an admitted IPC connection (`ST-R13`, `E4`, `E5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcConnectionState {
    _private: (),
}

impl IpcConnectionState {
    /// Opens an IPC connection handle with zero in-flight calls (`E4`).
    pub fn open(_connection_id: u64) -> Self {
        todo!("sky:4e")
    }

    /// Returns the assigned connection identifier (`E4`).
    pub fn connection_id(&self) -> u64 {
        todo!("sky:4e")
    }

    /// Returns whether the IPC connection is currently open (`ST-R13`, `E4`, `E5`).
    pub fn is_open(&self) -> bool {
        todo!("sky:4e")
    }

    /// Returns the number of currently in-flight calls on this connection (`ST-R13`, `E4`).
    pub fn in_flight(&self) -> usize {
        todo!("sky:4e")
    }
}

/// Outcome of attempting to open a new IPC connection against `max_connections` (`ST-R13`, `E4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcConnectionAdmission {
    Accepted(IpcConnectionState),
    ClosedBeforeHandshake,
}

/// Outcome of admitting a single call over an open IPC connection (`ST-R04`, `ST-R13`, `E4`, `E5`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IpcCallAdmission {
    Admitted,
    Busy(ToolErrorEnvelope),
}

/// Companion default Sky read policy (`1b-Q2`, `ST-R09`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionSkyPolicy {
    pub enabled_by_default: bool,
    pub disableable_per_project: bool,
    pub query_limit_per_message: u32,
    pub allowed_search_types: Vec<SearchQueryType>,
    pub allow_read_star: bool,
    pub allow_propose_writes: bool,
}

/// Closed Path C structured output payload (`ST-R11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathCOperation {
    Search(Vec<crate::search::SearchQuery>),
    ReadStar(ReadStarRequest),
    ProposeStars(ProposeStarsRequest),
    ProposeConstellation(ProposeConstellationRequest),
}

/// Observable lifecycle phase recorded by an injected [`PublicationProbe`] during short-guard publication (`E11`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicationPhaseEvent {
    Validate,
    Embed,
    GuardAcquire,
    Rename,
    GuardRelease,
}

/// Collaborator trait observing the exact order of short-guard publication phases (`E11`).
pub trait PublicationProbe {
    fn record(&mut self, event: PublicationPhaseEvent);
}

/// Collaborator trait performing the atomic temp-file rename inside the checkout guard (`E11`).
pub trait AtomicFileRenamer {
    fn atomic_rename(&mut self, from: &Path, to: &Path) -> Result<(), std::io::Error>;
}

/// End-to-end Layer `4.0` skeleton request (`4.0`: minimal Constellation + Star -> validator -> binary index -> `search(project)` -> MCP).
pub fn run_layer_4_0_skeleton_e2e(
    checkout_root: &Path,
    query: &str,
) -> Result<SearchResponse, ToolErrorEnvelope> {
    crate::skeleton::run_skeleton_mcp_roundtrip(checkout_root, query)
}

/// Validates, authorizes, debits, and executes a `sky::search` batch (`ST-R01`–`ST-R05`, `ST-R13`).
pub fn sky_search(
    _context: &HostSearchContext,
    _policy: &ExecutorSkyPolicy,
    _request: &SearchRequest,
    _call_id: &str,
) -> Result<SearchResponse, ToolErrorEnvelope> {
    todo!("sky:4e")
}

/// Validates and checks per-executor Sky capabilities (`ST-R03`, `4f`).
pub fn authorize_sky_capability(
    _policy: &ExecutorSkyPolicy,
    _required: &SkyCapability,
) -> Result<(), ToolErrorEnvelope> {
    todo!("sky:4f")
}

/// Executes `sky::read_star` returning the full projection without `fp` or source code (`ST-R06`, `C6`, `D23`).
pub fn sky_read_star(
    _context: &HostSearchContext,
    _policy: &ExecutorSkyPolicy,
    _request: &ReadStarRequest,
) -> Result<ReadStarResponse, ToolErrorEnvelope> {
    todo!("sky:4e")
}

/// Validates and prepares Star upserts or deletions (`ST-R07`, `ST-R08`, `ST-R16`).
pub fn sky_propose_stars(
    _context: &HostSearchContext,
    _policy: &ExecutorSkyPolicy,
    _request: &ProposeStarsRequest,
    _call_id: &str,
) -> Result<ProposeStarsResponse, ToolErrorEnvelope> {
    todo!("sky:4e")
}

/// Executes `propose_constellation` (`ensure`, `inspect`, `set_prose`, `ST-R14`, `ST-R15`).
pub fn sky_propose_constellation(
    _context: &HostSearchContext,
    _policy: &ExecutorSkyPolicy,
    _request: &ProposeConstellationRequest,
    _call_id: &str,
) -> Result<ProposeConstellationResponse, ToolErrorEnvelope> {
    todo!("sky:4e")
}

/// Publishes prepared stage proposals under `WriteSource::SkyPublication` and the short guard (`ST-R08`, `ST-R14`, `1b-Q3`, `E11`).
///
/// Validation and embedding run before acquiring the checkout guard; atomic file rename runs
/// inside the guard; up to 2 retries are performed when rename/input concurrency fails.
pub fn publish_stage_proposals(
    _checkout_root: &Path,
    _execution_id: &ExecutionId,
    _prepared_constellation_path: &str,
    _prepared_markdown: &str,
    _probe: &mut dyn PublicationProbe,
    _renamer: &mut dyn AtomicFileRenamer,
) -> Result<(), ToolErrorEnvelope> {
    todo!("sky:4e")
}

/// Rejects any `EditSetV1` path targeting `observatory/` as defense in depth (`1b-Q3`, `OF-R01`).
pub fn reject_edit_set_touching_observatory(_relative_path: &str) -> Result<(), ToolErrorEnvelope> {
    todo!("sky:4e")
}

/// Returns the default Companion Sky read policy (`1b-Q2`, `ST-R09`).
pub fn default_companion_sky_policy() -> CompanionSkyPolicy {
    todo!("sky:4e")
}

/// Runs one tool-calling round for an API executor (`ST-R09`, `C28`).
pub fn dispatch_api_tool_call(
    _context: &HostSearchContext,
    _policy: &ExecutorSkyPolicy,
    _call_id: &str,
    _tool_name: &str,
    _arguments: &serde_json::Value,
) -> Result<serde_json::Value, ToolErrorEnvelope> {
    todo!("sky:4e")
}

/// Negotiates CLI transport between MCP injection, Path C with warnings, or disabled with red alert (`ST-R10`–`ST-R12`).
pub fn negotiate_cli_transport(
    _capabilities: &CliTransportCapabilities,
    _policy: &ExecutorSkyPolicy,
    _mcp_injection_failed: bool,
) -> CliTransportDecision {
    todo!("sky:4e")
}

/// Parses and dispatches a closed Path C structured-output turn (`ST-R11`).
pub fn parse_and_dispatch_path_c_turn(
    _context: &HostSearchContext,
    _policy: &ExecutorSkyPolicy,
    _raw_json: &str,
) -> Result<(PathCOperation, serde_json::Value), ToolErrorEnvelope> {
    todo!("sky:4e")
}

/// Handles a residual tool call when transport is disabled (`ST-R12`).
pub fn reject_disabled_transport_call(_tool_name: &str) -> ToolErrorEnvelope {
    todo!("sky:4e")
}

/// Pure `sky.mcp.revocation_policy` rule: returns `true` when `event` revokes an execution token (`ST-R10`, `E2`).
///
/// Host commits and external HEAD advances on the same branch return `false`; execution end,
/// cancellation, project close/delete, and branch switch return `true`.
pub fn should_revoke_token(_event: TokenRevocationEvent) -> bool {
    todo!("sky:4e")
}

/// Evaluates IPC connection admission against `sky.mcp.max_connections` (`ST-R13`, `E4`).
pub fn admit_ipc_connection(
    _active_connections: usize,
    _limits: &IpcListenerLimits,
) -> IpcConnectionAdmission {
    todo!("sky:4e")
}

/// Evaluates per-call admission against `max_in_flight_per_connection` and `queue_timeout_ms`,
/// debiting `budget` and incrementing `conn.in_flight()` only when admitted (`ST-R04`, `ST-R13`, `E4`, `E5`).
pub fn admit_ipc_call(
    _conn: &mut IpcConnectionState,
    _budget: &mut QueryBudget,
    _query_count: u32,
    _pool_wait_timed_out: bool,
    _limits: &IpcListenerLimits,
) -> IpcCallAdmission {
    todo!("sky:4e")
}

/// Validates an incoming IPC JSON-RPC frame size against `sky.mcp.max_frame_bytes` (`E4`).
/// Frames up to `max_frame_bytes` succeed with `conn.is_open() == true`; larger frames fail
/// with `ToolErrorCode::FrameTooLarge` and close the connection.
pub fn validate_ipc_frame(
    _conn: &mut IpcConnectionState,
    _frame_bytes: usize,
    _limits: &IpcListenerLimits,
) -> Result<(), ToolErrorEnvelope> {
    todo!("sky:4e")
}
