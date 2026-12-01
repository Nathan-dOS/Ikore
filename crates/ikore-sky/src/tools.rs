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

/// Outcome of attempting to open a new IPC connection against `max_connections` (`ST-R13`, `E4`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IpcConnectionAdmission {
    Accepted {
        connection_id: u64,
    },
    ClosedBeforeHandshake {
        triggers_path_c_or_disabled: bool,
        emits_sky_busy: bool,
    },
}

/// Outcome of admitting a single call over an open IPC connection (`ST-R04`, `ST-R13`, `E4`, `E5`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IpcCallAdmission {
    Admitted,
    Busy {
        error: ToolErrorEnvelope,
        connection_remains_alive: bool,
        budget_debited: bool,
    },
}

/// Process launch specification for the dedicated `ikore-mcp` console bridge (`1b-Q1`, `E1`, `E12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpBridgeSpawnSpec {
    pub executable: PathBuf,
    pub argv: Vec<String>,
    pub env_token_key: String,
    pub env_pipe_key: String,
    pub windows_creation_flags: u32,
    pub attached_to_process_tree_job: bool,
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

/// Publication guard telemetry proving `F1`–`F8` and Ollama run outside the checkout guard (`E11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicationGuardReport {
    pub validation_outside_guard: bool,
    pub ollama_outside_guard: bool,
    pub atomic_rename_inside_guard: bool,
    pub retry_count: u32,
    pub max_retries: u32,
}

/// End-to-end Layer `4.0` skeleton request (`4.0`: minimal Constellation + Star -> validator -> binary index -> `search(project)` -> MCP).
pub fn run_layer_4_0_skeleton_e2e(
    _checkout_root: &Path,
    _query: &str,
) -> Result<SearchResponse, ToolErrorEnvelope> {
    todo!("sky:4.0")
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
pub fn publish_stage_proposals(
    _checkout_root: &Path,
    _execution_id: &ExecutionId,
    _embedding_input_changed_retries: u32,
) -> Result<PublicationGuardReport, ToolErrorEnvelope> {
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

/// Evaluates whether an execution's 256-bit MCP token remains valid after an event (`ST-R10`, `E2`).
pub fn evaluate_token_revocation(
    _execution_id: &ExecutionId,
    _token_plaintext: &str,
    _event: TokenRevocationEvent,
) -> Result<(), ToolErrorEnvelope> {
    todo!("sky:4e")
}

/// Verifies strict per-`ExecutionId` isolation of budget, proposals, replay, and token identity (`E3`, `E12`).
pub fn verify_execution_isolation(
    _exec_a: &ExecutionId,
    _token_a: &str,
    _exec_b: &ExecutionId,
    _token_b: &str,
) -> Result<(), ToolErrorEnvelope> {
    todo!("sky:4e")
}

/// Evaluates IPC connection admission against `sky.mcp.max_connections` (`ST-R13`, `E4`).
pub fn admit_ipc_connection(
    _active_connections: usize,
    _limits: &IpcListenerLimits,
) -> IpcConnectionAdmission {
    todo!("sky:4e")
}

/// Evaluates per-call admission against `max_in_flight_per_connection` and `queue_timeout_ms` (`ST-R04`, `ST-R13`, `E4`, `E5`).
pub fn admit_ipc_call(
    _in_flight_on_connection: usize,
    _pool_wait_timed_out: bool,
    _limits: &IpcListenerLimits,
) -> IpcCallAdmission {
    todo!("sky:4e")
}

/// Builds the Windows/Unix spawn spec for the dedicated `ikore-mcp` bridge (`1b-Q1`, `E1`, `E12`).
pub fn build_mcp_bridge_command(
    _bridge_binary: &Path,
    _token: &str,
    _pipe_name: &str,
) -> McpBridgeSpawnSpec {
    todo!("sky:4e")
}

/// Spawns a CLI + `ikore-mcp` bridge under a `ProcessTreeJob` and verifies bridge termination when the CLI dies (`E1`, `E12`).
pub fn verify_mcp_bridge_terminates_with_cli(
    _bridge_spec: &McpBridgeSpawnSpec,
) -> Result<bool, ToolErrorEnvelope> {
    todo!("sky:4e")
}
