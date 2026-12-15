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

mod grants;
pub mod host;
pub mod loops;
pub mod mcp;
mod proposals;
pub mod publication;
mod schemas;
mod search_tool;
pub mod state;

pub use host::{
    PoolSlot, ProjectBinding, ProjectSkySetup, SearchPool, SkyToolHost, ToolUseOutcome,
    ToolUseRecord, ToolUseSink,
};
pub use publication::{
    PUBLICATION_RETRIES, StagePublicationReport, cancel_prepared_stage, publish_prepared_stage,
};
pub use search_tool::SearchToolRequest;
pub use state::{
    PreparedProposal, ProposalTool, REPLAY_CAPACITY, ReplayEntry, StepRegistration,
    StepStateSnapshot, StepStateStore, canonical_digest,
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
    ProjectNotGranted,
}

impl ToolErrorCode {
    /// The fixed English message of this code (`ST-R13`, `OF`, `BS`, `3-Q2`, `4-Q52`).
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidQuery => "Invalid search query.",
            Self::ContextUnavailable => "Required search context is unavailable.",
            Self::TypeNotGranted => "Search type is not granted.",
            Self::ToolNotGranted => "Tool is not granted.",
            Self::KindNotGranted => "Star kind is not granted.",
            Self::BudgetExhausted => "Search budget exhausted.",
            Self::SkyBusy => "Sky is busy. Retry the search.",
            Self::UnknownStar => "Unknown star reference.",
            Self::RetiredStar => "Star identifier is retired.",
            Self::StarConflict => "Star changed since it was read.",
            Self::UnknownConstellation => "Unknown constellation reference.",
            Self::ConstellationConflict => "Constellation path is already in use.",
            Self::SectionConflict => "Section text changed since it was read.",
            Self::InvalidProposal => "Invalid star proposal.",
            Self::ProposalLimitExceeded => "Star proposal limit exceeded.",
            Self::InvalidExecution => "Execution context is invalid.",
            Self::TransportUnavailable => "Sky tool transport is unavailable.",
            Self::UnsupportedObservatoryFormat => "This Observatory format is not supported.",
            Self::IndexUnavailable => "The Sky index is not ready.",
            Self::FrameTooLarge => "Message frame is too large.",
            Self::ProjectNotGranted => "Project is not granted.",
        }
    }

    /// The `snake_case` wire name of this code.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidQuery => "invalid_query",
            Self::ContextUnavailable => "context_unavailable",
            Self::TypeNotGranted => "type_not_granted",
            Self::ToolNotGranted => "tool_not_granted",
            Self::KindNotGranted => "kind_not_granted",
            Self::BudgetExhausted => "budget_exhausted",
            Self::SkyBusy => "sky_busy",
            Self::UnknownStar => "unknown_star",
            Self::RetiredStar => "retired_star",
            Self::StarConflict => "star_conflict",
            Self::UnknownConstellation => "unknown_constellation",
            Self::ConstellationConflict => "constellation_conflict",
            Self::SectionConflict => "section_conflict",
            Self::InvalidProposal => "invalid_proposal",
            Self::ProposalLimitExceeded => "proposal_limit_exceeded",
            Self::InvalidExecution => "invalid_execution",
            Self::TransportUnavailable => "transport_unavailable",
            Self::UnsupportedObservatoryFormat => "unsupported_observatory_format",
            Self::IndexUnavailable => "index_unavailable",
            Self::FrameTooLarge => "frame_too_large",
            Self::ProjectNotGranted => "project_not_granted",
        }
    }
}

impl ToolErrorEnvelope {
    /// Builds the standard envelope of `code` with its fixed message (`ST-R13`).
    pub fn of(code: ToolErrorCode) -> Self {
        Self {
            error: ToolErrorBody {
                code,
                message: code.message().to_owned(),
            },
        }
    }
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

/// Environment variable carrying the execution token to `ikore-mcp`, never `argv` (`ST-R10`, `4-Q6`).
pub const MCP_TOKEN_ENV: &str = "IKORE_MCP_TOKEN";
/// Environment variable carrying the local pipe name to `ikore-mcp` (`ST-R10`).
pub const MCP_PIPE_ENV: &str = "IKORE_MCP_PIPE";
/// Editor and console notice of Path C (`ST-R11`).
pub const PATH_C_WARNING: &str = "Host-mediated search: each search costs an extra turn.";
/// Highlighted notice when MCP injection failed and Path C takes over (`ST-R11`, `ST-R13`).
pub const MCP_SETUP_FAILED_WARNING: &str = "MCP setup failed. Switching to host-mediated search.";
/// Red alert when neither MCP nor resume is available (`ST-R12`).
pub const TRANSPORT_DISABLED_ALERT: &str = "Sky search is disabled: this executor cannot resume.";
/// Queries per execution when the executor configuration says nothing (`sky.tools.query_limit_per_executor`).
pub const DEFAULT_QUERY_LIMIT: u32 = 3;
/// Distinct proposal keys per execution by default (`sky.tools.proposal_limit_per_executor`).
pub const DEFAULT_PROPOSAL_LIMIT: u32 = 12;
/// Companion queries per human message (`1b-Q2`, `sky.companion.query_limit_per_message`).
pub const COMPANION_QUERY_LIMIT_PER_MESSAGE: u32 = 5;
/// Tool names announced over MCP and accepted by the other transports (`ST-R10`).
pub const TOOL_SEARCH: &str = "search";
pub const TOOL_READ_STAR: &str = "read_star";
pub const TOOL_PROPOSE_STARS: &str = "propose_stars";
pub const TOOL_PROPOSE_CONSTELLATION: &str = "propose_constellation";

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

/// One error of a rejected item, with the `OF`/`CO` dictionary code or a tool code (`ST-R08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalItemError {
    pub code: String,
    pub message: String,
}

/// Rejected item detail (`ST-R08`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RejectedStarProposal {
    pub key: String,
    pub errors: Vec<ProposalItemError>,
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

/// Response payload for `propose_constellation` (`ST-R14`, `ST-R15`); absent fields are omitted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposeConstellationResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub constellation: ConstellationId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headings: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
    used: u32,
    limit: u32,
}

impl QueryBudget {
    /// Creates a new live budget with `limit` available queries (`ST-R04`).
    pub fn new(limit: u32) -> Self {
        Self { used: 0, limit }
    }

    /// Rebuilds a budget that already spent `used` queries, as restored after a pause (`FD2`).
    pub fn with_used(used: u32, limit: u32) -> Self {
        Self { used, limit }
    }

    /// Returns the remaining unspent query balance (`ST-R04`, `ST-R13`, `E5`).
    pub fn remaining(&self) -> u32 {
        self.limit.saturating_sub(self.used)
    }

    /// Returns the number of queries consumed so far (`ST-R04`).
    pub fn used(&self) -> u32 {
        self.used
    }

    /// Returns the configured limit for this execution (`ST-R04`).
    pub fn limit(&self) -> u32 {
        self.limit
    }

    /// Changes the limit to the one of the policy in force; the spent count stays (`ST-R10`).
    pub fn set_limit(&mut self, limit: u32) {
        self.limit = limit;
    }

    /// Debits `count` queries when they all fit, or refuses the whole batch with
    /// `budget_exhausted` and leaves the balance untouched (`ST-R04`).
    pub fn try_debit(&mut self, count: u32) -> Result<(), ToolErrorEnvelope> {
        if count > self.remaining() {
            return Err(ToolErrorEnvelope::of(ToolErrorCode::BudgetExhausted));
        }
        self.used += count;
        Ok(())
    }

    /// Gives back `count` queries debited for a call that never delivered a result (`ST-R04`).
    pub fn refund(&mut self, count: u32) {
        self.used = self.used.saturating_sub(count);
    }
}

/// Live state of an admitted IPC connection (`ST-R13`, `E4`, `E5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcConnectionState {
    connection_id: u64,
    open: bool,
    in_flight: usize,
}

impl IpcConnectionState {
    /// Opens an IPC connection handle with zero in-flight calls (`E4`).
    pub fn open(connection_id: u64) -> Self {
        Self {
            connection_id,
            open: true,
            in_flight: 0,
        }
    }

    /// Returns the assigned connection identifier (`E4`).
    pub fn connection_id(&self) -> u64 {
        self.connection_id
    }

    /// Returns whether the IPC connection is currently open (`ST-R13`, `E4`, `E5`).
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Returns the number of currently in-flight calls on this connection (`ST-R13`, `E4`).
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// Frees the slot of a call that finished, failed, or was cancelled (`E4`).
    pub fn finish_call(&mut self) {
        self.in_flight = self.in_flight.saturating_sub(1);
    }

    /// Marks the connection closed; later calls are refused (`E4`, `3-Q2`).
    pub fn close(&mut self) {
        self.open = false;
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
    /// Forwards a sanitized write diagnostic before it becomes a tool envelope.
    /// Implementations must defer database work until outside the checkout guard.
    fn write_failure(&mut self, _message: &str) {}
    /// The host claims the complete batch before staging. A rejected batch
    /// cannot reach the checkout guard. Standalone Sky has no host journal.
    fn before_batch(&mut self, _paths: &[String]) -> Result<(), ToolErrorEnvelope> {
        Ok(())
    }
    fn record(&mut self, event: PublicationPhaseEvent);
}

/// Collaborator trait performing the atomic temp-file rename inside the checkout guard (`E11`).
pub trait AtomicFileRenamer {
    fn atomic_rename(&mut self, from: &Path, to: &Path) -> Result<(), std::io::Error>;
}

/// Validates, authorizes, debits, and executes a `sky::search` batch (`ST-R01`–`ST-R05`, `ST-R13`).
pub fn sky_search(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &SearchRequest,
    call_id: &str,
) -> Result<SearchResponse, ToolErrorEnvelope> {
    search_tool::search(
        host,
        context,
        policy,
        &SearchToolRequest::from(request),
        call_id,
    )
}

/// `search` in its transport form, with the optional project list (`FD1`, `4-Q52`, `4-Q53`).
pub fn sky_search_tool(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &SearchToolRequest,
    call_key: &str,
) -> Result<SearchResponse, ToolErrorEnvelope> {
    search_tool::search(host, context, policy, request, call_key)
}

/// Validates and checks per-executor Sky capabilities (`ST-R03`, `4f`).
pub fn authorize_sky_capability(
    policy: &ExecutorSkyPolicy,
    required: &SkyCapability,
) -> Result<(), ToolErrorEnvelope> {
    grants::check_capability(policy, required)
}

/// Executes `sky::read_star` returning the full projection without `fp` or source code (`ST-R06`, `C6`, `D23`).
pub fn sky_read_star(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &ReadStarRequest,
) -> Result<ReadStarResponse, ToolErrorEnvelope> {
    search_tool::read_star(host, context, policy, request)
}

/// Validates and prepares Star upserts or deletions (`ST-R07`, `ST-R08`, `ST-R16`).
pub fn sky_propose_stars(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &ProposeStarsRequest,
    call_id: &str,
) -> Result<ProposeStarsResponse, ToolErrorEnvelope> {
    proposals::propose_stars(host, context, policy, request, call_id)
}

/// Executes `propose_constellation` (`ensure`, `inspect`, `set_prose`, `ST-R14`, `ST-R15`).
pub fn sky_propose_constellation(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    request: &ProposeConstellationRequest,
    call_id: &str,
) -> Result<ProposeConstellationResponse, ToolErrorEnvelope> {
    proposals::propose_constellation(host, context, policy, request, call_id)
}

/// Publishes prepared stage proposals under `WriteSource::SkyPublication` and the short guard (`ST-R08`, `ST-R14`, `1b-Q3`, `E11`).
///
/// Validation and embedding run before acquiring the checkout guard; atomic file rename runs
/// inside the guard; up to 2 retries are performed when rename/input concurrency fails.
pub fn publish_stage_proposals(
    checkout_root: &Path,
    execution_id: &ExecutionId,
    prepared_constellation_path: &str,
    prepared_markdown: &str,
    probe: &mut dyn PublicationProbe,
    renamer: &mut dyn AtomicFileRenamer,
) -> Result<(), ToolErrorEnvelope> {
    publication::publish_note(
        checkout_root,
        execution_id,
        prepared_constellation_path,
        prepared_markdown,
        probe,
        renamer,
    )
}

/// Rejects any `EditSetV1` path targeting `observatory/` as defense in depth (`1b-Q3`, `OF-R01`).
pub fn reject_edit_set_touching_observatory(relative_path: &str) -> Result<(), ToolErrorEnvelope> {
    if crate::observatory::is_root_observatory_path(relative_path) {
        return Err(ToolErrorEnvelope::of(ToolErrorCode::InvalidProposal));
    }
    Ok(())
}

/// Returns the default Companion Sky read policy (`1b-Q2`, `ST-R09`).
pub fn default_companion_sky_policy() -> CompanionSkyPolicy {
    CompanionSkyPolicy {
        enabled_by_default: true,
        disableable_per_project: true,
        query_limit_per_message: COMPANION_QUERY_LIMIT_PER_MESSAGE,
        allowed_search_types: vec![
            SearchQueryType::Project,
            SearchQueryType::Kind,
            SearchQueryType::Language,
            SearchQueryType::Docs,
            SearchQueryType::Symbol,
            SearchQueryType::Path,
            SearchQueryType::Recent,
        ],
        allow_read_star: true,
        allow_propose_writes: false,
    }
}

/// Runs one tool-calling round for an API executor (`ST-R09`, `C28`).
///
/// The same core serves every transport: a `search` here debits the same balance and replays
/// under the same rules as over MCP or Path C. An unknown tool is `tool_not_granted`.
pub fn dispatch_api_tool_call(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    call_id: &str,
    tool_name: &str,
    arguments: &serde_json::Value,
) -> Result<serde_json::Value, ToolErrorEnvelope> {
    fn parse<T: serde::de::DeserializeOwned>(
        arguments: &serde_json::Value,
        code: ToolErrorCode,
    ) -> Result<T, ToolErrorEnvelope> {
        serde_json::from_value(arguments.clone()).map_err(|_| ToolErrorEnvelope::of(code))
    }
    fn encode<T: Serialize>(value: &T) -> Result<serde_json::Value, ToolErrorEnvelope> {
        serde_json::to_value(value)
            .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::IndexUnavailable))
    }
    match tool_name {
        TOOL_SEARCH => {
            let request: SearchToolRequest = parse(arguments, ToolErrorCode::InvalidQuery)?;
            encode(&sky_search_tool(host, context, policy, &request, call_id)?)
        }
        TOOL_READ_STAR => {
            let request: ReadStarRequest = parse(arguments, ToolErrorCode::InvalidQuery)?;
            encode(&sky_read_star(host, context, policy, &request)?)
        }
        TOOL_PROPOSE_STARS => {
            let request: ProposeStarsRequest = parse(arguments, ToolErrorCode::InvalidProposal)?;
            encode(&sky_propose_stars(
                host, context, policy, &request, call_id,
            )?)
        }
        TOOL_PROPOSE_CONSTELLATION => {
            let request: ProposeConstellationRequest =
                parse(arguments, ToolErrorCode::InvalidProposal)?;
            encode(&sky_propose_constellation(
                host, context, policy, &request, call_id,
            )?)
        }
        _ => Err(ToolErrorEnvelope::of(ToolErrorCode::ToolNotGranted)),
    }
}

/// Negotiates CLI transport between MCP injection, Path C with warnings, or disabled with red alert (`ST-R10`–`ST-R12`).
pub fn negotiate_cli_transport(
    capabilities: &CliTransportCapabilities,
    policy: &ExecutorSkyPolicy,
    mcp_injection_failed: bool,
) -> CliTransportDecision {
    negotiate_cli_transport_with_bridge(
        capabilities,
        policy,
        mcp_injection_failed,
        default_bridge_binary(),
    )
}

/// Same negotiation with the bridge path the host resolved and verified (`ADR-010`, `ST-R10`).
pub fn negotiate_cli_transport_with_bridge(
    capabilities: &CliTransportCapabilities,
    policy: &ExecutorSkyPolicy,
    mcp_injection_failed: bool,
    bridge_binary: PathBuf,
) -> CliTransportDecision {
    if capabilities.supports_mcp && !mcp_injection_failed {
        return CliTransportDecision::Mcp {
            bridge_binary,
            env_token_var: MCP_TOKEN_ENV.to_owned(),
            env_pipe_var: MCP_PIPE_ENV.to_owned(),
            announced_tools: announced_sky_tools(policy),
        };
    }
    if capabilities.native_resume {
        return CliTransportDecision::PathC {
            editor_warning: PATH_C_WARNING.to_owned(),
            console_warning: PATH_C_WARNING.to_owned(),
            injection_failure_warning: (capabilities.supports_mcp && mcp_injection_failed)
                .then(|| MCP_SETUP_FAILED_WARNING.to_owned()),
        };
    }
    CliTransportDecision::Disabled {
        red_alert: TRANSPORT_DISABLED_ALERT.to_owned(),
        capabilities_removed: true,
    }
}

/// Tools announced to an executor: only the families the policy grants, in a fixed order (`ST-R10`).
pub fn announced_sky_tools(policy: &ExecutorSkyPolicy) -> Vec<String> {
    let grants = |test: fn(&SkyCapability) -> bool| policy.capabilities.iter().any(test);
    let mut tools = Vec::new();
    if grants(|cap| matches!(cap, SkyCapability::Search(_))) {
        tools.push(TOOL_SEARCH.to_owned());
    }
    if grants(|cap| matches!(cap, SkyCapability::ReadStar)) {
        tools.push(TOOL_READ_STAR.to_owned());
    }
    if grants(|cap| {
        matches!(
            cap,
            SkyCapability::ProposeStarsUpsert(_) | SkyCapability::ProposeStarsDelete(_)
        )
    }) {
        tools.push(TOOL_PROPOSE_STARS.to_owned());
    }
    if grants(|cap| {
        matches!(
            cap,
            SkyCapability::ProposeConstellationEnsure(_)
                | SkyCapability::ProposeConstellationInspect(_)
                | SkyCapability::ProposeConstellationSetProse(_)
        )
    }) {
        tools.push(TOOL_PROPOSE_CONSTELLATION.to_owned());
    }
    tools
}

/// The bridge shipped next to the running host binary (`1b-Q1`, `ADR-010`).
pub fn default_bridge_binary() -> PathBuf {
    let name = if cfg!(windows) {
        "ikore-mcp.exe"
    } else {
        "ikore-mcp"
    };
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Parses and dispatches a closed Path C structured-output turn (`ST-R11`).
pub fn parse_and_dispatch_path_c_turn(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    raw_json: &str,
) -> Result<(PathCOperation, serde_json::Value), ToolErrorEnvelope> {
    let turn_key = format!("path-c:{}", crate::observatory::issue_star_id().0);
    parse_and_dispatch_path_c_turn_with_key(host, context, policy, raw_json, &turn_key)
}

/// Path C with the turn identity the host assigned, the replay key of `4-Q53`.
///
/// The turn holds exactly one closed operation; anything else is `invalid_query` and nothing
/// is debited. The operation then runs through the same core as the other transports.
pub fn parse_and_dispatch_path_c_turn_with_key(
    host: &SkyToolHost,
    context: &HostSearchContext,
    policy: &ExecutorSkyPolicy,
    raw_json: &str,
    turn_key: &str,
) -> Result<(PathCOperation, serde_json::Value), ToolErrorEnvelope> {
    let operation: PathCOperation = serde_json::from_str(raw_json.trim())
        .map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::InvalidQuery))?;
    let (tool, arguments) = match &operation {
        PathCOperation::Search(queries) => (
            TOOL_SEARCH,
            serde_json::to_value(SearchToolRequest {
                queries: queries.clone(),
                projects: None,
            }),
        ),
        PathCOperation::ReadStar(request) => (TOOL_READ_STAR, serde_json::to_value(request)),
        PathCOperation::ProposeStars(request) => {
            (TOOL_PROPOSE_STARS, serde_json::to_value(request))
        }
        PathCOperation::ProposeConstellation(request) => {
            (TOOL_PROPOSE_CONSTELLATION, serde_json::to_value(request))
        }
    };
    let arguments = arguments.map_err(|_| ToolErrorEnvelope::of(ToolErrorCode::InvalidQuery))?;
    let result = dispatch_api_tool_call(host, context, policy, turn_key, tool, &arguments)?;
    Ok((operation, result))
}

/// Handles a residual tool call when transport is disabled (`ST-R12`).
pub fn reject_disabled_transport_call(_tool_name: &str) -> ToolErrorEnvelope {
    ToolErrorEnvelope::of(ToolErrorCode::TransportUnavailable)
}

/// Pure `sky.mcp.revocation_policy` rule: returns `true` when `event` revokes an execution token (`ST-R10`, `E2`).
///
/// Host commits and external HEAD advances on the same branch return `false`; execution end,
/// cancellation, project close/delete, and branch switch return `true`.
pub fn should_revoke_token(event: TokenRevocationEvent) -> bool {
    match event {
        TokenRevocationEvent::ExecutionEnded
        | TokenRevocationEvent::ExecutionCancelled
        | TokenRevocationEvent::ProjectClosed
        | TokenRevocationEvent::ProjectDeleted
        | TokenRevocationEvent::BranchSwitched => true,
        TokenRevocationEvent::HostCommitSameBranch
        | TokenRevocationEvent::ExternalHeadAdvanceSameBranch => false,
    }
}

/// Evaluates IPC connection admission against `sky.mcp.max_connections` (`ST-R13`, `E4`).
pub fn admit_ipc_connection(
    active_connections: usize,
    limits: &IpcListenerLimits,
) -> IpcConnectionAdmission {
    if active_connections >= limits.max_connections {
        return IpcConnectionAdmission::ClosedBeforeHandshake;
    }
    IpcConnectionAdmission::Accepted(IpcConnectionState::open(active_connections as u64))
}

/// Evaluates per-call admission against `max_in_flight_per_connection` and `queue_timeout_ms`,
/// debiting `budget` and incrementing `conn.in_flight()` only when admitted (`ST-R04`, `ST-R13`, `E4`, `E5`).
///
/// A refusal never touches the budget nor the in-flight count. `Busy` carries `sky_busy` for a
/// full connection or an exhausted pool wait, `budget_exhausted` when the batch does not fit,
/// and `transport_unavailable` on a closed connection.
pub fn admit_ipc_call(
    conn: &mut IpcConnectionState,
    budget: &mut QueryBudget,
    query_count: u32,
    pool_wait_timed_out: bool,
    limits: &IpcListenerLimits,
) -> IpcCallAdmission {
    if !conn.is_open() {
        return IpcCallAdmission::Busy(ToolErrorEnvelope::of(ToolErrorCode::TransportUnavailable));
    }
    if conn.in_flight >= limits.max_in_flight_per_connection || pool_wait_timed_out {
        return IpcCallAdmission::Busy(ToolErrorEnvelope::of(ToolErrorCode::SkyBusy));
    }
    if let Err(refusal) = budget.try_debit(query_count) {
        return IpcCallAdmission::Busy(refusal);
    }
    conn.in_flight += 1;
    IpcCallAdmission::Admitted
}

/// Validates an incoming IPC JSON-RPC frame size against `sky.mcp.max_frame_bytes` (`E4`).
/// Frames up to `max_frame_bytes` succeed with `conn.is_open() == true`; larger frames fail
/// with `ToolErrorCode::FrameTooLarge` and close the connection.
pub fn validate_ipc_frame(
    conn: &mut IpcConnectionState,
    frame_bytes: usize,
    limits: &IpcListenerLimits,
) -> Result<(), ToolErrorEnvelope> {
    if !conn.is_open() {
        return Err(ToolErrorEnvelope::of(ToolErrorCode::TransportUnavailable));
    }
    if frame_bytes > limits.max_frame_bytes {
        conn.close();
        return Err(ToolErrorEnvelope::of(ToolErrorCode::FrameTooLarge));
    }
    Ok(())
}

#[cfg(test)]
mod proposals_tests;
#[cfg(test)]
mod search_tool_tests;
#[cfg(test)]
mod transport_tests;
