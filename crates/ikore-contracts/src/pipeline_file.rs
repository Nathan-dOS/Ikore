//! Strict repository-resident pipeline definition contracts (`PipelineFileV1`).
//!
//! Implements the pure pipeline file contracts for:
//! - `N3`, `N231`: explicit input port (delivery, visibility via `hidden_from`, trigger)
//!   and optional output port validated to have a single exporter agent.
//! - `N4`, `N44`, `N49`, `N182`: repository-resident pipeline logic (agents, links,
//!   permissions, scopes, limits, retrigger policy, ports) with zero visual canvas
//!   coordinates (`x`, `y`, `position`, `layout`, `width`, `height`).
//! - `N60`: closed-by-default eight-capability `AgentPermissionsV1` (git commit and
//!   push are never agent permissions; Sky grants are validated via [`AgentSkyGrantV1::validate`]).
//! - `N61`, `N62`: declared `ArtifactTypeV1` for inter-agent handoffs and typed
//!   `OutputMessageContractV1` for pipeline outputs; no output field references an
//!   internal artifact, and [`OutputMessageContractV1::validate_fields`] enforces
//!   that exported messages carry only declared, type-checked fields.
//! - `N98`: two-phase strict validation (`serde` rejects unknown fields/types;
//!   `validate()` collects all semantic violations) and raw/text/list size ceilings.
//!
//! YAML parsing, duplicate-key detection, and source line reporting belong to the
//! parser in Sublayer `3A`, which must call [`check_raw_len`] before deserializing
//! and [`PipelineFileV1::validate`] afterwards.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::app_actions::AppActionKind;
use crate::custom_pipeline::{
    AgentSkyGrantV1, DefaultEvent, DomainEvent, PipelineTrigger, StepAgent, validate_name,
    validate_step_agent, validate_trigger,
};
use crate::identity::{AgentId, AgentLabel, PipelineId};
use crate::loop_contract::LoopConfigV1;
use crate::validation::{
    ContractViolation, RelativePathProblem, join_path, relative_path_problems,
};

pub use crate::validation::{MAX_LIST_ITEMS, MAX_PIPELINE_FILE_BYTES, MAX_TEXT_BYTES};

/// Current schema version of [`PipelineFileV1`].
pub const PIPELINE_FILE_SCHEMA_VERSION: u32 = 1;

/// Checks raw file size against [`MAX_PIPELINE_FILE_BYTES`] before parsing (`N98`).
///
/// Sublayer `3A`'s YAML loader calls this before passing raw bytes to the parser.
pub fn check_raw_len(bytes: usize) -> Option<ContractViolation> {
    if bytes > MAX_PIPELINE_FILE_BYTES {
        Some(ContractViolation::new(
            "pipeline_file.raw_too_large",
            "",
            format!(
                "Pipeline file size ({bytes} bytes) exceeds the limit of {MAX_PIPELINE_FILE_BYTES} bytes."
            ),
        ))
    } else {
        None
    }
}

/// How a pipeline reacts when triggered again while an execution is already running (`N44`).
///
/// The rule restricting `Parallel` to disjoint write scopes is enforced in Sublayer `3A`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetriggerPolicy {
    #[default]
    Queue,
    CancelPrevious,
    Parallel,
}

/// The artifacts of the "Create feature" action (`I74`): the Brief, the Plan and the Assessment,
/// each checked by the app against `crate::forge`, plus the independent Plan review (`N250`).
pub const CREATE_FEATURE_BRIEF: &str = "brief";
pub const CREATE_FEATURE_PLAN: &str = "plan";
pub const CREATE_FEATURE_PLAN_REVIEW: &str = "plan_review";
pub const CREATE_FEATURE_ASSESSMENT: &str = "assessment";
pub const CREATE_FEATURE_ARCHITECTURE: &str = "architecture_context";
pub const CREATE_FEATURE_RUPTURES: &str = "rupture_decisions";
pub const CREATE_FEATURE_ARTIFACTS: [&str; 5] = [
    CREATE_FEATURE_ARCHITECTURE,
    CREATE_FEATURE_RUPTURES,
    CREATE_FEATURE_BRIEF,
    CREATE_FEATURE_PLAN,
    CREATE_FEATURE_ASSESSMENT,
];

/// Declared wire format of an inter-agent artifact (`N61`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactFormat {
    Json,
    Markdown,
    Text,
}

/// Named inter-agent artifact type declaration (`N61`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactTypeV1 {
    pub name: String,
    pub format: ArtifactFormat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_schema: Option<Value>,
}

/// Repository-relative folder and file extension scope (`N51`, `N60`).
///
/// Scope overlap analysis belongs to Sublayer `3A`; this contract validates only
/// path syntax without touching the filesystem.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PathScopeV1 {
    #[serde(default)]
    pub folders: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
}

impl PathScopeV1 {
    fn validate(&self, path: &str, violations: &mut Vec<ContractViolation>) {
        let folders_path = join_path(path, "folders");
        if self.folders.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.list_too_large",
                folders_path.clone(),
                format!("Folder scope cannot exceed {MAX_LIST_ITEMS} entries."),
            ));
        }
        for (index, folder) in self.folders.iter().enumerate() {
            validate_scope_entry(
                folder,
                &format!("{folders_path}[{index}]"),
                false,
                violations,
            );
        }

        let extensions_path = join_path(path, "extensions");
        if self.extensions.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.list_too_large",
                extensions_path.clone(),
                format!("Extension scope cannot exceed {MAX_LIST_ITEMS} entries."),
            ));
        }
        for (index, extension) in self.extensions.iter().enumerate() {
            validate_scope_entry(
                extension,
                &format!("{extensions_path}[{index}]"),
                true,
                violations,
            );
        }
    }
}

fn validate_scope_entry(
    entry: &str,
    path: &str,
    forbid_slashes: bool,
    violations: &mut Vec<ContractViolation>,
) {
    if entry.len() > MAX_TEXT_BYTES {
        violations.push(ContractViolation::new(
            "pipeline_file.text_too_long",
            path,
            format!("Path scope entry cannot exceed {MAX_TEXT_BYTES} bytes."),
        ));
    }
    let problems = relative_path_problems(entry);
    for problem in &problems {
        match problem {
            RelativePathProblem::Empty => violations.push(ContractViolation::new(
                "pipeline_file.path_scope_empty",
                path,
                "Path scope entry must not be empty.",
            )),
            RelativePathProblem::Whitespace => violations.push(ContractViolation::new(
                "pipeline_file.path_scope_whitespace",
                path,
                "Path scope entry must not have leading or trailing whitespace.",
            )),
            RelativePathProblem::ControlChar => violations.push(ContractViolation::new(
                "pipeline_file.path_scope_control_char",
                path,
                "Path scope entry must not contain control characters.",
            )),
            RelativePathProblem::Traversal => violations.push(ContractViolation::new(
                "pipeline_file.path_scope_traversal",
                path,
                "Path scope entry must not contain `..` traversal segments.",
            )),
            RelativePathProblem::Absolute => violations.push(ContractViolation::new(
                "pipeline_file.path_scope_absolute",
                path,
                "Path scope entry must be repository-relative with no leading slash or drive letter.",
            )),
        }
    }
    let trimmed = entry.trim();
    if forbid_slashes
        && !problems.contains(&RelativePathProblem::Empty)
        && !problems.contains(&RelativePathProblem::Absolute)
        && (trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains(':'))
    {
        violations.push(ContractViolation::new(
            "pipeline_file.path_scope_invalid_extension",
            path,
            "File extension entry must not contain path separators or colons.",
        ));
    }
}

/// Allowlisted command executable and argument list for an agent (`N60`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AllowedCommandV1 {
    pub executable: String,
    #[serde(default)]
    pub args: Vec<String>,
}

/// Closed-by-default capability set of one agent block (`N60`).
///
/// Git commit and push are intentionally absent: publication and git actions are
/// host-owned (`N60`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentPermissionsV1 {
    #[serde(default)]
    pub read_files: PathScopeV1,
    #[serde(default)]
    pub write_files: PathScopeV1,
    #[serde(default)]
    pub run_commands: Vec<AllowedCommandV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sky: Option<AgentSkyGrantV1>,
    #[serde(default)]
    pub consult_agents: Vec<AgentId>,
    #[serde(default)]
    pub ask_developer: bool,
    #[serde(default)]
    pub internet: bool,
    #[serde(default)]
    pub external_mcp: Vec<String>,
}

/// Per-agent runtime limits (`N43`).
///
/// `None` defers to the host default; no product defaults are defined in this crate (`N102`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentLimitsV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_duration_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<u32>,
}

/// One reserve `(backend, model)` target for optional per-agent fallback (`N108`, `I28`).
///
/// Accounts never appear in repository-resident pipeline files (`N49`, `N107`): the project's
/// local account configuration selects which account each CLI uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentFallbackReserveV1 {
    pub backend: String,
    pub model: String,
}

/// Optional per-agent automatic fallback configuration (`N108`, `I28`).
///
/// Disabled by default (`N42`). When enabled, triggers exclusively on quota exhaustion or
/// account quota-cap admission (`I26`), never on timeout, turns, or token limits (`N43`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentFallbackConfigV1 {
    #[serde(default, skip_serializing_if = "is_false")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reserves: Vec<AgentFallbackReserveV1>,
}

impl AgentFallbackConfigV1 {
    #[must_use]
    pub fn is_default(&self) -> bool {
        !self.enabled && self.reserves.is_empty()
    }
}

/// One agent node inside a [`PipelineFileV1`] (`N49`, `N60`, `N123`, `N182`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentBlockV1 {
    pub id: AgentId,
    /// Optional human label; `None` lets the host assign a random initial name (`N123`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub instructions: String,
    pub agent: StepAgent,
    #[serde(default)]
    pub permissions: AgentPermissionsV1,
    #[serde(default)]
    pub limits: AgentLimitsV1,
    #[serde(default, rename = "loop", skip_serializing_if = "Option::is_none")]
    pub loop_config: Option<LoopConfigV1>,
    /// Optional per-agent quota fallback reserves (`N108`, `I28`). Consumed by `2B` and wired
    /// directly from repository definitions in `3A`.
    #[serde(default, skip_serializing_if = "AgentFallbackConfigV1::is_default")]
    pub fallback: AgentFallbackConfigV1,
    /// Optional per-agent 1-line typed summary artifact (`N114`, `I34`). Consumed by `2C` and
    /// wired directly from repository definitions in `3A`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub produces_summary: bool,
    /// Optional per-agent opt-in allowing native CLI subagents (`N115`, `I35`). Disabled by
    /// default (`N19`). Consumed by `2C` and wired directly from repository definitions in `3A`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_cli_subagents: bool,
    /// A human checkpoint on this agent (`N11`, `N35`, `N48`): after it delivers (and its return
    /// loop passes, `N218`), the execution waits for the developer before anything after it
    /// runs. Absent by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<AgentCheckpointV1>,
    /// Pipelines this agent may call and wait for (`N10`, `N111`). The agent ends its turn on a
    /// `CALL` line; the host keeps its session and resumes it with the answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<AgentCallV1>,
}

/// What happens to a called pipeline when the caller's execution is cancelled (`N63`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallCancelPolicy {
    /// The called pipeline goes on by itself (the default).
    #[default]
    Continue,
    /// The called pipeline is cancelled too.
    CancelTogether,
    /// The developer is asked.
    Ask,
}

/// One pipeline an agent may call and wait for (`N10`, `N63`, `N111`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentCallV1 {
    pub pipeline: String,
    #[serde(default)]
    pub on_cancel: CallCancelPolicy,
}

/// The human checkpoint of one agent block (`N11`, `N73`, `N228`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentCheckpointV1 {
    /// The generic `Visualizer` that presents the checkpoint as an agent-written component tree,
    /// in parallel with the host's own tree. It only reads the agent's output, has no tools,
    /// repository or Sky access, and is not a pipeline step (`N73`, `N228`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visualizer: Option<StepAgent>,
}

/// Semantic kind of a directed link between two agent blocks (`N14`, `N15`, `N214`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Forward,
    ReviewerReturnsToAuthor,
}

/// Directed link connecting two agent blocks, optionally typed by a declared artifact (`N61`, `N214`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentLinkV1 {
    pub from: AgentId,
    pub to: AgentId,
    pub kind: LinkKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
}

/// What starts a pipeline at its input port (`N3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    from = "PortTriggerWire"
)]
pub enum PortTrigger {
    Manual,
    AppAction {
        action: AppActionKind,
    },
    DefaultEvent {
        event: DefaultEvent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stage: Option<String>,
    },
    DomainEvent {
        event: DomainEvent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stage: Option<String>,
    },
    /// At a civil time of day, in the schedule's time zone (`N125`, `F28-Q48`).
    Schedule {
        schedule: ScheduleV1,
    },
    /// When another pipeline of the project exports its message (`emit`, `N10`, `N69`).
    Pipelines {
        sources: Vec<String>,
        #[serde(default)]
        join: InputJoinV1,
    },
}

/// How a pipeline fed by several others starts (`N69`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputJoinMode {
    /// One execution per message that arrives (the default).
    #[default]
    Each,
    /// One execution once every source sent a message, within a deadline.
    All,
}

/// Default deadline of a join that waits for every source (`N69`).
pub const DEFAULT_JOIN_DEADLINE_MINUTES: u32 = 60;

/// How a pipeline fed by several others starts (`N69`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputJoinV1 {
    #[serde(default)]
    pub mode: InputJoinMode,
    /// With `all`: minutes from the first message before the developer is called; default 60.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_minutes: Option<u32>,
}

/// A day of the week a schedule runs on (`N125`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleDay {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

/// Default lateness within which a missed occurrence still runs once (`N125`).
pub const DEFAULT_SCHEDULE_TOLERANCE_MINUTES: u32 = 60;
/// Longest tolerance a schedule may declare: a day.
pub const MAX_SCHEDULE_TOLERANCE_MINUTES: u32 = 1440;

fn default_schedule_tolerance() -> u32 {
    DEFAULT_SCHEDULE_TOLERANCE_MINUTES
}

fn default_precheck_timeout() -> u32 {
    60
}

/// When a pipeline runs on its own (`N125`, `F28-Q48`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduleV1 {
    /// Civil time of day, `HH:MM`, in the schedule's time zone.
    pub at: String,
    /// The days it runs on; empty means every day.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub days: Vec<ScheduleDay>,
    /// IANA time zone. Absent, the host stores the zone of the computer with the schedule
    /// when it first sees it, so moving the machine to another zone does not move the schedule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
    /// How late an occurrence may still run once, after the app was closed or the computer
    /// slept; past it the occurrence is recorded as missed (`N125`).
    #[serde(default = "default_schedule_tolerance")]
    pub tolerance_minutes: u32,
    /// A command that must succeed before the first agent; otherwise the occurrence is skipped
    /// without spending quota (`N125`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precheck: Option<SchedulePrecheckV1>,
}

/// The command a schedule runs before its first agent (`N125`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchedulePrecheckV1 {
    pub command: AllowedCommandV1,
    #[serde(default = "default_precheck_timeout")]
    pub timeout_seconds: u32,
}

impl ScheduleV1 {
    /// The time of day as hours and minutes, when `at` is a valid `HH:MM`.
    pub fn time_of_day(&self) -> Option<(u32, u32)> {
        let (hours, minutes) = self.at.split_once(':')?;
        if hours.len() != 2 || minutes.len() != 2 {
            return None;
        }
        let hours: u32 = hours.parse().ok()?;
        let minutes: u32 = minutes.parse().ok()?;
        (hours < 24 && minutes < 60).then_some((hours, minutes))
    }

    fn violations(&self) -> Vec<ContractViolation> {
        let mut violations = Vec::new();
        if self.time_of_day().is_none() {
            violations.push(ContractViolation::new(
                "pipeline_file.schedule_time_invalid",
                "input.trigger.schedule.at",
                "`at` must be a time of day as `HH:MM`, from 00:00 to 23:59.",
            ));
        }
        if !(1..=MAX_SCHEDULE_TOLERANCE_MINUTES).contains(&self.tolerance_minutes) {
            violations.push(ContractViolation::new(
                "pipeline_file.schedule_tolerance_invalid",
                "input.trigger.schedule.toleranceMinutes",
                format!(
                    "`toleranceMinutes` must be between 1 and {MAX_SCHEDULE_TOLERANCE_MINUTES}."
                ),
            ));
        }
        let mut seen = std::collections::HashSet::new();
        if self.days.iter().any(|day| !seen.insert(*day)) {
            violations.push(ContractViolation::new(
                "pipeline_file.schedule_day_duplicate",
                "input.trigger.schedule.days",
                "A day appears twice in `days`.",
            ));
        }
        if let Some(zone) = &self.time_zone
            && (zone.trim().is_empty() || zone.trim() != zone || zone.len() > 64)
        {
            violations.push(ContractViolation::new(
                "pipeline_file.schedule_time_zone_invalid",
                "input.trigger.schedule.timeZone",
                "`timeZone` must be an IANA zone name, such as `America/Sao_Paulo`.",
            ));
        }
        if let Some(precheck) = &self.precheck
            && !(1..=600).contains(&precheck.timeout_seconds)
        {
            violations.push(ContractViolation::new(
                "pipeline_file.schedule_precheck_timeout_invalid",
                "input.trigger.schedule.precheck.timeoutSeconds",
                "The precheck's `timeoutSeconds` must be between 1 and 600.",
            ));
        }
        violations
    }
}

/// Wire helper so `Manual` rejects unknown fields under internally tagged serde (`N98`).
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum PortTriggerWire {
    Manual {},
    AppAction {
        action: AppActionKind,
    },
    DefaultEvent {
        event: DefaultEvent,
        #[serde(default)]
        stage: Option<String>,
    },
    DomainEvent {
        event: DomainEvent,
        #[serde(default)]
        stage: Option<String>,
    },
    Schedule {
        schedule: ScheduleV1,
    },
    Pipelines {
        sources: Vec<String>,
        #[serde(default)]
        join: InputJoinV1,
    },
}

impl From<PortTriggerWire> for PortTrigger {
    fn from(wire: PortTriggerWire) -> Self {
        match wire {
            PortTriggerWire::Manual {} => Self::Manual,
            PortTriggerWire::AppAction { action } => Self::AppAction { action },
            PortTriggerWire::DefaultEvent { event, stage } => Self::DefaultEvent { event, stage },
            PortTriggerWire::DomainEvent { event, stage } => Self::DomainEvent { event, stage },
            PortTriggerWire::Schedule { schedule } => Self::Schedule { schedule },
            PortTriggerWire::Pipelines { sources, join } => Self::Pipelines { sources, join },
        }
    }
}

/// What a host action node does (`N46`, `N126`, `N127`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionNodeKind {
    /// Commits the files of the execution through the app's commit action.
    Commit,
    /// Opens a pull request of the execution's branch.
    PullRequest,
    /// Waits for the checks of the pull request, without a CLI slot.
    WaitChecks,
}

/// Default deadline of a "wait for checks" node, in minutes.
pub const DEFAULT_WAIT_CHECKS_MINUTES: u32 = 120;

/// A step the host runs itself, drawn between agents (`N46`). It holds no CLI slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionNodeV1 {
    pub id: AgentId,
    pub action: ActionNodeKind,
    /// Pull request: the branch it goes into; absent, the repository's default branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_branch: Option<String>,
    /// Pull request: the issue it is linked to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_issue: Option<String>,
    /// Wait for checks: minutes before the node fails; default 120.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_minutes: Option<u32>,
}

/// Default longest chain of pipelines that start one another (`max_hops`).
pub const DEFAULT_MAX_HOPS: u32 = 3;

/// Input port of a pipeline: initial delivery, visibility exclusions, and trigger (`N3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PipelineInputPort {
    pub delivery: Vec<AgentId>,
    /// Agents explicitly denied visibility of the input (all agents see it by default; `N3`).
    #[serde(default)]
    pub hidden_from: Vec<AgentId>,
    pub trigger: PortTrigger,
    /// The named inputs a pipeline that stands in for an app action receives (`N59`, `N126`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
}

/// Value type of one field in an exported pipeline message (`N62`).
///
/// There is intentionally no variant referencing an internal artifact so that
/// internal artifacts can never exit a pipeline by construction (`N15`, `N62`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputFieldKind {
    Text,
    Number,
    Boolean,
    TextList,
}

/// One typed field declared in an [`OutputMessageContractV1`] (`N62`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutputFieldV1 {
    pub name: String,
    pub kind: OutputFieldKind,
    #[serde(default)]
    pub required: bool,
}

/// Schema of the message assembled by the single exporter agent for external consumers (`N62`).
///
/// Because [`OutputFieldKind`] contains only scalar/text-list message fields and no
/// artifact reference, internal artifacts are prevented from leaking out by construction
/// (`N15`, `N62`). Call [`OutputMessageContractV1::validate_fields`] at runtime to check
/// concrete exported payloads against the declared fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OutputMessageContractV1 {
    #[serde(default)]
    pub fields: Vec<OutputFieldV1>,
}

impl OutputMessageContractV1 {
    /// Checks concrete exported message fields against this contract (`N62`).
    ///
    /// Rejects missing required fields, undeclared extra keys (preventing internal
    /// artifacts from leaking through extra fields), and type mismatches.
    pub fn validate_fields(&self, fields: &BTreeMap<String, Value>) -> Vec<ContractViolation> {
        let mut violations = Vec::new();
        let mut declared: HashMap<&str, &OutputFieldV1> = HashMap::with_capacity(self.fields.len());

        for field in &self.fields {
            declared.insert(field.name.as_str(), field);
            let field_path = format!("fields.{}", field.name);
            match fields.get(&field.name) {
                None => {
                    if field.required {
                        violations.push(ContractViolation::new(
                            "pipeline_file.message_field_missing",
                            field_path,
                            format!("Required output message field `{}` is missing.", field.name),
                        ));
                    }
                }
                Some(value) => match field.kind {
                    OutputFieldKind::Text => {
                        if !value.is_string() {
                            violations.push(ContractViolation::new(
                                "pipeline_file.message_field_type_mismatch",
                                field_path,
                                format!("Output field `{}` must be a string.", field.name),
                            ));
                        }
                    }
                    OutputFieldKind::Number => {
                        if !value.is_number() {
                            violations.push(ContractViolation::new(
                                "pipeline_file.message_field_type_mismatch",
                                field_path,
                                format!("Output field `{}` must be a JSON number.", field.name),
                            ));
                        }
                    }
                    OutputFieldKind::Boolean => {
                        if !value.is_boolean() {
                            violations.push(ContractViolation::new(
                                "pipeline_file.message_field_type_mismatch",
                                field_path,
                                format!("Output field `{}` must be a boolean.", field.name),
                            ));
                        }
                    }
                    OutputFieldKind::TextList => match value.as_array() {
                        None => violations.push(ContractViolation::new(
                            "pipeline_file.message_field_type_mismatch",
                            field_path,
                            format!("Output field `{}` must be a list of strings.", field.name),
                        )),
                        Some(items) => {
                            if let Some(bad_index) = items.iter().position(|item| !item.is_string())
                            {
                                violations.push(ContractViolation::new(
                                    "pipeline_file.message_field_type_mismatch",
                                    format!("{field_path}[{bad_index}]"),
                                    format!(
                                        "Output field `{}` item at index {bad_index} must be a string.",
                                        field.name
                                    ),
                                ));
                            }
                        }
                    },
                },
            }
        }

        for key in fields.keys() {
            if !declared.contains_key(key.as_str()) {
                violations.push(ContractViolation::new(
                    "pipeline_file.message_field_undeclared",
                    format!("fields.{key}"),
                    format!("Output message field `{key}` is not declared in the output contract."),
                ));
            }
        }

        violations
    }
}

/// Output port of a pipeline (`N3`, `N62`).
///
/// `exporters` is stored as a list intentionally so deserialization preserves what the
/// author wrote and [`PipelineFileV1::validate`] reports distinct errors for zero vs.
/// multiple exporters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PipelineOutputPort {
    #[serde(default)]
    pub exporters: Vec<AgentId>,
    pub message: OutputMessageContractV1,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Strict logical definition of a repository-resident pipeline (`N49`, `N98`, `N182`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PipelineFileV1 {
    pub schema_version: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub retrigger: RetriggerPolicy,
    /// When true, executions of this pipeline stay in foreground priority and do not run under
    /// background `EcoQoS`/CPU throttling (`N153`). Consumed by unified admission (`2A`) and wired
    /// directly from repository definitions in `3A`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub always_foreground: bool,
    /// When true, executions of this pipeline may start even when the selected CLI account has
    /// reached the configured account quota cap (`N106`, `I26`). Off by default; consumed by `2B`
    /// and wired directly from repository definitions in `3A`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub may_exceed_quota: bool,
    /// When true, the pipeline makes no sound and never appears under "needs you" (`N227`,
    /// the default `Notes` pipeline): its checkpoints, completions and handoffs are recorded
    /// silent. Off by default.
    #[serde(default, skip_serializing_if = "is_false")]
    pub silent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens_per_execution: Option<u64>,
    #[serde(default)]
    pub artifact_types: Vec<ArtifactTypeV1>,
    pub agents: Vec<AgentBlockV1>,
    #[serde(default)]
    pub links: Vec<AgentLinkV1>,
    /// Steps the host runs itself (`N46`): commit, pull request, wait for checks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionNodeV1>,
    /// Longest chain of pipelines that start one another through this one; default 3.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_hops: Option<u32>,
    pub input: PipelineInputPort,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<PipelineOutputPort>,
}

impl PipelineFileV1 {
    /// Collects all semantic violations across schema version, names, references,
    /// loop wiring, ports, permissions, and `N98` size ceilings.
    pub fn validate(&self) -> Vec<ContractViolation> {
        let mut violations = Vec::new();

        if self.schema_version != PIPELINE_FILE_SCHEMA_VERSION {
            violations.push(ContractViolation::new(
                "pipeline_file.schema_version_unsupported",
                "schemaVersion",
                format!(
                    "Only pipeline file schema version {PIPELINE_FILE_SCHEMA_VERSION} is supported."
                ),
            ));
        }

        if let Some(error) = validate_name(&self.name) {
            violations.push(ContractViolation::new(
                format!("pipeline_file.{}", error.code),
                "name",
                error.message,
            ));
        }

        if let Some(description) = &self.description
            && description.len() > MAX_TEXT_BYTES
        {
            violations.push(ContractViolation::new(
                "pipeline_file.description_too_long",
                "description",
                format!("Description cannot exceed {MAX_TEXT_BYTES} bytes."),
            ));
        }

        if self.max_tokens_per_execution == Some(0) {
            violations.push(ContractViolation::new(
                "pipeline_file.max_tokens_must_be_positive",
                "maxTokensPerExecution",
                "Maximum tokens per execution must be at least 1 when set.",
            ));
        }

        let artifact_names = self.validate_artifact_types(&mut violations);
        let agent_index_by_id = self.validate_agents(&mut violations);
        self.validate_consult_agents(&agent_index_by_id, &mut violations);
        let action_ids = self.validate_actions(&agent_index_by_id, &mut violations);
        self.validate_calls(&mut violations);
        self.validate_links(
            &agent_index_by_id,
            &action_ids,
            &artifact_names,
            &mut violations,
        );
        self.validate_input_port(&agent_index_by_id, &mut violations);
        self.validate_output_port(&agent_index_by_id, &mut violations);
        if matches!(
            self.input.trigger,
            PortTrigger::AppAction {
                action: crate::app_actions::AppActionKind::CreateFeature
            }
        ) {
            self.validate_create_feature_contract(&mut violations);
        }

        violations
    }

    /// The contract of the "Create feature" action (`N59`, `N248`, `N251`, `I74`). The app creates
    /// and approves the feature itself, once per revision, after the plan check, the M6 check and a
    /// developer's checkpoint; a pipeline standing in for the default keeps every step the host
    /// judges and never writes to the repository or Sky.
    fn validate_create_feature_contract(&self, violations: &mut Vec<ContractViolation>) {
        let refuse =
            |violations: &mut Vec<ContractViolation>, code: &str, path: String, message: &str| {
                violations.push(ContractViolation::new(
                    format!("pipeline_file.create_feature_{code}"),
                    path,
                    message,
                ));
            };
        for (index, agent) in self.agents.iter().enumerate() {
            let permissions = &agent.permissions;
            if !permissions.write_files.folders.is_empty()
                || !permissions.write_files.extensions.is_empty()
                || !permissions.run_commands.is_empty()
            {
                refuse(
                    violations,
                    "writes",
                    format!("agents[{index}].permissions"),
                    "No agent of \"Create feature\" writes files or runs commands: the app creates the feature.",
                );
            }
            if !agent.calls.is_empty() {
                refuse(
                    violations,
                    "writes",
                    format!("agents[{index}].calls"),
                    "No agent of \"Create feature\" calls other pipelines: the app coordinates every side effect.",
                );
            }
            if permissions.internet || !permissions.external_mcp.is_empty() {
                refuse(
                    violations,
                    "writes",
                    format!("agents[{index}].permissions"),
                    "No agent of \"Create feature\" uses internet or external MCP tools.",
                );
            }
            if let Some(sky) = &permissions.sky
                && (sky.proposal_limit.is_some_and(|limit| limit > 0)
                    || !sky.propose_star_kinds.is_empty()
                    || !sky.delete_star_kinds.is_empty()
                    || !sky.structure_types.is_empty()
                    || !sky.structure_ops.is_empty())
            {
                refuse(
                    violations,
                    "sky_writes",
                    format!("agents[{index}].permissions.sky"),
                    "No agent of \"Create feature\" writes or proposes in Sky: the app records decisions at Ready.",
                );
            }
        }
        if !self.actions.is_empty() {
            refuse(
                violations,
                "writes",
                "actions".into(),
                "\"Create feature\" has no commit nor pull request: the app creates the feature.",
            );
        }
        for field in [CREATE_FEATURE_ARCHITECTURE, CREATE_FEATURE_RUPTURES] {
            if self
                .links
                .iter()
                .any(|link| link.artifact.as_deref() == Some(field))
                || self
                    .output
                    .as_ref()
                    .is_some_and(|p| p.message.fields.iter().any(|f| f.name == field))
                || self
                    .artifact_types
                    .iter()
                    .any(|a| a.name == field && a.json_schema.is_some())
            {
                refuse(
                    violations,
                    "architecture_authority",
                    "artifactTypes".into(),
                    "Only the host supplies the architecture base and records every approved rupture.",
                );
            }
        }
        for name in CREATE_FEATURE_ARTIFACTS {
            if !self
                .artifact_types
                .iter()
                .any(|artifact| artifact.name == name && artifact.format == ArtifactFormat::Json)
            {
                refuse(
                    violations,
                    "artifact_missing",
                    "artifactTypes".into(),
                    &format!(
                        "\"Create feature\" declares the JSON artifact `{name}`: the app checks it before the approval."
                    ),
                );
            }
        }
        let typed_links = |name: &str| -> Vec<&AgentLinkV1> {
            self.links
                .iter()
                .filter(|link| {
                    link.kind == LinkKind::Forward && link.artifact.as_deref() == Some(name)
                })
                .collect()
        };
        let brief_links = typed_links(CREATE_FEATURE_BRIEF);
        if brief_links.len() != 1 {
            refuse(
                violations,
                "brief_link_missing",
                "links".into(),
                "The Brief must go to the planner through exactly one link typed `brief`.",
            );
        }
        let plan_links = typed_links(CREATE_FEATURE_PLAN);
        let brief = (brief_links.len() == 1).then(|| brief_links[0]);
        let is_reviewer_of = |reviewer_id: &AgentId, author_id: &AgentId| -> bool {
            self.links.iter().any(|link| {
                link.kind == LinkKind::ReviewerReturnsToAuthor
                    && &link.from == reviewer_id
                    && &link.to == author_id
            })
        };
        let mut assessor_plan_links = Vec::new();
        let mut invalid_plan_link = false;
        for link in &plan_links {
            if is_reviewer_of(&link.to, &link.from) {
                continue;
            }
            assessor_plan_links.push(*link);
        }
        if assessor_plan_links.len() != 1
            || plan_links
                .iter()
                .any(|link| link.from != assessor_plan_links[0].from)
        {
            invalid_plan_link = true;
        }
        if invalid_plan_link {
            refuse(
                violations,
                "plan_link_missing",
                "links".into(),
                "The Plan must go from the planner to one assessor through a link typed `plan` (and optionally to a reviewer linked back via `reviewer_returns_to_author`): the app checks it first.",
            );
        }
        let plan =
            (!invalid_plan_link && assessor_plan_links.len() == 1).then(|| assessor_plan_links[0]);
        if let Some(brief_link) = brief {
            if !self.input.delivery.contains(&brief_link.from) {
                refuse(
                    violations,
                    "brief_not_entry",
                    "input.delivery".into(),
                    "The Brief author must receive the creation input directly.",
                );
            }
            for (index, agent) in self.agents.iter().enumerate() {
                if agent.permissions.ask_developer && agent.id != brief_link.from {
                    refuse(
                        violations,
                        "ask_developer_forbidden",
                        format!("agents[{index}].permissions.askDeveloper"),
                        "Only the Conversation (Brief) agent may ask the developer questions.",
                    );
                }
            }
            if let Some(plan_link) = plan
                && brief_link.to != plan_link.from
            {
                refuse(
                    violations,
                    "links_disconnected",
                    "links".into(),
                    "The Brief link must deliver to the same planner that emits the Plan link (`brief.to == plan.from`).",
                );
            }
        }
        if let Some(plan) = plan {
            // C3 (`I74`): any reviewer attached to the planner via `ReviewerReturnsToAuthor` must
            // gate the assessor via a Forward link (`reviewer -> assessor`), at most one plan
            // reviewer may exist, and no reviewer may target the assessor to bypass K2.
            let plan_reviewers: Vec<&AgentId> = self
                .links
                .iter()
                .filter(|link| {
                    link.kind == LinkKind::ReviewerReturnsToAuthor && link.to == plan.from
                })
                .map(|link| &link.from)
                .collect();
            if plan_reviewers.len() > 1 {
                refuse(
                    violations,
                    "plan_reviewer_invalid",
                    "links".into(),
                    "At most one independent reviewer may return to the planner.",
                );
            }
            for reviewer_id in &plan_reviewers {
                let gates_assessor = self.links.iter().any(|link| {
                    link.kind == LinkKind::Forward
                        && &link.from == *reviewer_id
                        && link.to == plan.to
                });
                if !gates_assessor {
                    refuse(
                        violations,
                        "plan_reviewer_unwired",
                        "links".into(),
                        "A plan reviewer returning to the planner must also connect forward to the assessor so the Plan checkpoint cannot be bypassed.",
                    );
                }
            }
            if self
                .links
                .iter()
                .any(|link| link.kind == LinkKind::ReviewerReturnsToAuthor && link.to == plan.to)
            {
                refuse(
                    violations,
                    "assessor_reviewer_forbidden",
                    "links".into(),
                    "The Assessment goes directly to the developer's checkpoint, never through a reviewer return link.",
                );
            }
            for (role, id) in [("planner", &plan.from), ("assessor", &plan.to)] {
                let has_checkpoint = self
                    .agents
                    .iter()
                    .find(|agent| &agent.id == id)
                    .is_some_and(|agent| agent.checkpoint.is_some());
                if !has_checkpoint {
                    refuse(
                        violations,
                        "checkpoint_missing",
                        "agents".into(),
                        &format!(
                            "The {role} `{}` stops at the developer's checkpoint: the developer approves, never an agent.",
                            id.as_str()
                        ),
                    );
                }
            }
            if self
                .links
                .iter()
                .any(|link| link.kind == LinkKind::Forward && link.from == plan.to)
            {
                refuse(
                    violations,
                    "assessment_not_last",
                    "links".into(),
                    "The Assessment is the last delivery: the developer approves right after it.",
                );
            }
            // Any agent outside the brief -> plan -> assessment chain (except a reviewer returning
            // to an author in the chain) cannot bypass checkpoints or export on its own.
            let exports_assessment = self.output.as_ref().is_some_and(|output| {
                output.exporters.len() == 1
                    && output.exporters[0] == plan.to
                    && output.message.fields.iter().any(|field| {
                        field.name == CREATE_FEATURE_ASSESSMENT
                            && field.kind == OutputFieldKind::Text
                            && field.required
                    })
            });
            if !exports_assessment {
                refuse(
                    violations,
                    "assessment_export_missing",
                    "output".into(),
                    "The assessor must be the sole exporter of the required `assessment` field on the output port.",
                );
            }
        } else if self.output.is_none() {
            refuse(
                violations,
                "assessment_export_missing",
                "output".into(),
                "The assessor must export the required `assessment` field on the output port.",
            );
        }
    }

    fn validate_artifact_types(&self, violations: &mut Vec<ContractViolation>) -> HashSet<&str> {
        if self.artifact_types.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.artifact_types_too_many",
                "artifactTypes",
                format!("Artifact types cannot exceed {MAX_LIST_ITEMS} items."),
            ));
        }
        let mut seen = HashSet::new();
        for (index, artifact) in self.artifact_types.iter().enumerate() {
            let name_path = format!("artifactTypes[{index}].name");
            if artifact.name.trim().is_empty() {
                violations.push(ContractViolation::new(
                    "pipeline_file.artifact_type_name_empty",
                    name_path,
                    "Artifact type name must not be empty.",
                ));
            } else {
                if artifact.name.len() > MAX_TEXT_BYTES {
                    violations.push(ContractViolation::new(
                        "pipeline_file.artifact_type_name_too_long",
                        name_path.clone(),
                        format!("Artifact type name cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
                if !seen.insert(artifact.name.as_str()) {
                    violations.push(ContractViolation::new(
                        "pipeline_file.artifact_type_duplicate",
                        name_path,
                        format!("Duplicate artifact type name `{}`.", artifact.name),
                    ));
                }
            }

            if let Some(schema) = &artifact.json_schema {
                let schema_path = format!("artifactTypes[{index}].jsonSchema");
                if artifact.format != ArtifactFormat::Json {
                    violations.push(ContractViolation::new(
                        "pipeline_file.artifact_schema_requires_json",
                        schema_path.clone(),
                        "An artifact `jsonSchema` is only permitted when `format` is `json`.",
                    ));
                } else if !schema.is_object() && !schema.is_boolean() {
                    violations.push(ContractViolation::new(
                        "pipeline_file.artifact_schema_invalid",
                        schema_path.clone(),
                        "Artifact `jsonSchema` must be a JSON object or boolean.",
                    ));
                }
                if serde_json::to_string(schema).is_ok_and(|encoded| encoded.len() > MAX_TEXT_BYTES)
                {
                    violations.push(ContractViolation::new(
                        "pipeline_file.artifact_schema_too_large",
                        schema_path,
                        format!(
                            "Serialized artifact `jsonSchema` cannot exceed {MAX_TEXT_BYTES} bytes."
                        ),
                    ));
                }
            }
        }
        seen
    }

    fn validate_agents(&self, violations: &mut Vec<ContractViolation>) -> HashMap<&AgentId, usize> {
        if self.agents.is_empty() {
            violations.push(ContractViolation::new(
                "pipeline_file.agents_empty",
                "agents",
                "A pipeline must declare at least one agent.",
            ));
        }
        if self.agents.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.agents_too_many",
                "agents",
                format!("A pipeline cannot declare more than {MAX_LIST_ITEMS} agents."),
            ));
        }

        let mut agent_index_by_id = HashMap::new();
        for (index, block) in self.agents.iter().enumerate() {
            let base = format!("agents[{index}]");
            if agent_index_by_id.insert(&block.id, index).is_some() {
                violations.push(ContractViolation::new(
                    "pipeline_file.agent_id_duplicate",
                    format!("{base}.id"),
                    format!("Duplicate agent id `{}`.", block.id),
                ));
            }

            if let Some(display_name) = &block.display_name {
                match AgentLabel::try_new(display_name.clone()) {
                    Err(err) => {
                        violations.push(ContractViolation::new(
                            err.code,
                            format!("{base}.displayName"),
                            err.message,
                        ));
                    }
                    Ok(label) if label.as_str() != display_name.as_str() => {
                        violations.push(ContractViolation::new(
                            "pipeline_file.display_name_not_normalized",
                            format!("{base}.displayName"),
                            "Agent `displayName` must not have leading or trailing whitespace.",
                        ));
                    }
                    Ok(_) => {}
                }
            }

            if block.instructions.trim().is_empty() {
                violations.push(ContractViolation::new(
                    "pipeline_file.instructions_empty",
                    format!("{base}.instructions"),
                    "Agent instructions must not be empty.",
                ));
            } else if block.instructions.len() > MAX_TEXT_BYTES {
                violations.push(ContractViolation::new(
                    "pipeline_file.instructions_too_long",
                    format!("{base}.instructions"),
                    format!("Agent instructions cannot exceed {MAX_TEXT_BYTES} bytes."),
                ));
            }

            let mut step_errors = Vec::new();
            validate_step_agent(
                &block.agent,
                Some(block.id.as_str()),
                "agent",
                &mut step_errors,
            );
            if let Some(visualizer) = block
                .checkpoint
                .as_ref()
                .and_then(|checkpoint| checkpoint.visualizer.as_ref())
            {
                let mut visualizer_errors = Vec::new();
                validate_step_agent(
                    visualizer,
                    Some(block.id.as_str()),
                    "visualizer",
                    &mut visualizer_errors,
                );
                for err in visualizer_errors {
                    violations.push(ContractViolation::new(
                        format!("pipeline_file.{}", err.code),
                        format!("{base}.checkpoint.visualizer"),
                        err.message,
                    ));
                }
            }
            for err in step_errors {
                violations.push(ContractViolation::new(
                    format!("pipeline_file.{}", err.code),
                    format!("{base}.agent"),
                    err.message,
                ));
            }

            validate_permissions(
                block.id.as_str(),
                &block.permissions,
                &format!("{base}.permissions"),
                violations,
            );

            if block.limits.max_duration_secs == Some(0) {
                violations.push(ContractViolation::new(
                    "pipeline_file.limit_must_be_positive",
                    format!("{base}.limits.maxDurationSecs"),
                    "Agent `maxDurationSecs` must be at least 1 when set.",
                ));
            }
            if block.limits.max_turns == Some(0) {
                violations.push(ContractViolation::new(
                    "pipeline_file.limit_must_be_positive",
                    format!("{base}.limits.maxTurns"),
                    "Agent `maxTurns` must be at least 1 when set.",
                ));
            }

            if let Some(loop_config) = &block.loop_config {
                violations.extend(loop_config.validate(&format!("{base}.loop")));
            }

            if block.fallback.reserves.len() > MAX_LIST_ITEMS {
                violations.push(ContractViolation::new(
                    "pipeline_file.list_too_large",
                    format!("{base}.fallback.reserves"),
                    format!("Fallback reserves list cannot exceed {MAX_LIST_ITEMS} items."),
                ));
            }
            for (reserve_idx, reserve) in block.fallback.reserves.iter().enumerate() {
                let reserve_path = format!("{base}.fallback.reserves[{reserve_idx}]");
                let backend_trimmed = reserve.backend.trim();
                if backend_trimmed.is_empty() {
                    violations.push(ContractViolation::new(
                        "pipeline_file.fallback_backend_empty",
                        format!("{reserve_path}.backend"),
                        "Fallback reserve backend must not be empty.",
                    ));
                } else if !matches!(
                    backend_trimmed,
                    "claude" | "codex" | "gemini" | "opencode" | "antigravity"
                ) {
                    violations.push(ContractViolation::new(
                        "pipeline_file.fallback_backend_unknown",
                        format!("{reserve_path}.backend"),
                        format!("Unknown CLI backend `{backend_trimmed}` in fallback reserve."),
                    ));
                }
                let model_trimmed = reserve.model.trim();
                if model_trimmed.is_empty() {
                    violations.push(ContractViolation::new(
                        "pipeline_file.fallback_model_empty",
                        format!("{reserve_path}.model"),
                        "Fallback reserve model must not be empty.",
                    ));
                } else if reserve.model.len() > MAX_TEXT_BYTES {
                    violations.push(ContractViolation::new(
                        "pipeline_file.fallback_model_too_long",
                        format!("{reserve_path}.model"),
                        format!("Fallback reserve model cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
            }
        }
        agent_index_by_id
    }

    fn validate_consult_agents(
        &self,
        agent_index_by_id: &HashMap<&AgentId, usize>,
        violations: &mut Vec<ContractViolation>,
    ) {
        for (agent_idx, block) in self.agents.iter().enumerate() {
            let list_path = format!("agents[{agent_idx}].permissions.consultAgents");
            if block.permissions.consult_agents.len() > MAX_LIST_ITEMS {
                violations.push(ContractViolation::new(
                    "pipeline_file.list_too_large",
                    list_path.clone(),
                    format!("Consult agents list cannot exceed {MAX_LIST_ITEMS} items."),
                ));
            }
            let mut seen = HashSet::new();
            for (consult_idx, target) in block.permissions.consult_agents.iter().enumerate() {
                let item_path = format!("{list_path}[{consult_idx}]");
                if target == &block.id {
                    violations.push(ContractViolation::new(
                        "pipeline_file.consult_agent_self",
                        item_path.clone(),
                        format!("Agent `{target}` cannot list itself in `consultAgents`."),
                    ));
                } else if !agent_index_by_id.contains_key(target) {
                    violations.push(ContractViolation::new(
                        "pipeline_file.consult_agent_unknown",
                        item_path.clone(),
                        format!("Consulted agent `{target}` is not declared in this pipeline."),
                    ));
                }
                if !seen.insert(target) {
                    violations.push(ContractViolation::new(
                        "pipeline_file.consult_agent_duplicate",
                        item_path,
                        format!("Duplicate agent `{target}` in `consultAgents`."),
                    ));
                }
            }
        }
    }

    fn validate_actions(
        &self,
        agent_index_by_id: &HashMap<&AgentId, usize>,
        violations: &mut Vec<ContractViolation>,
    ) -> HashSet<AgentId> {
        let mut ids = HashSet::new();
        if self.actions.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.actions_too_many",
                "actions",
                format!("Action nodes cannot exceed {MAX_LIST_ITEMS} items."),
            ));
        }
        for (index, action) in self.actions.iter().enumerate() {
            let base = format!("actions[{index}]");
            if agent_index_by_id.contains_key(&action.id) || !ids.insert(action.id.clone()) {
                violations.push(ContractViolation::new(
                    "pipeline_file.action_id_duplicate",
                    format!("{base}.id"),
                    format!(
                        "`{}` names another agent or action of this pipeline.",
                        action.id
                    ),
                ));
            }
            let pull_request = action.action == ActionNodeKind::PullRequest;
            if !pull_request && (action.base_branch.is_some() || action.linked_issue.is_some()) {
                violations.push(ContractViolation::new(
                    "pipeline_file.action_option_unused",
                    base.clone(),
                    "`baseBranch` and `linkedIssue` belong to a pull request node.",
                ));
            }
            for (field, value) in [
                ("baseBranch", &action.base_branch),
                ("linkedIssue", &action.linked_issue),
            ] {
                if let Some(value) = value
                    && (value.trim().is_empty()
                        || value.len() > 255
                        || value.chars().any(char::is_control))
                {
                    violations.push(ContractViolation::new(
                        "pipeline_file.action_option_invalid",
                        format!("{base}.{field}"),
                        format!("`{field}` must be one line of at most 255 bytes."),
                    ));
                }
            }
            match (action.action, action.timeout_minutes) {
                (ActionNodeKind::WaitChecks, Some(minutes)) if !(1..=1440).contains(&minutes) => {
                    violations.push(ContractViolation::new(
                        "pipeline_file.action_timeout_invalid",
                        format!("{base}.timeoutMinutes"),
                        "`timeoutMinutes` must be between 1 and 1440.",
                    ));
                }
                (ActionNodeKind::WaitChecks, _) | (_, None) => {}
                (_, Some(_)) => violations.push(ContractViolation::new(
                    "pipeline_file.action_option_unused",
                    format!("{base}.timeoutMinutes"),
                    "`timeoutMinutes` belongs to a wait-for-checks node.",
                )),
            }
        }
        if let Some(hops) = self.max_hops
            && !(1..=8).contains(&hops)
        {
            violations.push(ContractViolation::new(
                "pipeline_file.max_hops_invalid",
                "maxHops",
                "`maxHops` must be between 1 and 8.",
            ));
        }
        ids
    }

    fn validate_calls(&self, violations: &mut Vec<ContractViolation>) {
        for (index, block) in self.agents.iter().enumerate() {
            let mut seen = HashSet::new();
            for (at, call) in block.calls.iter().enumerate() {
                let path = format!("agents[{index}].calls[{at}].pipeline");
                if PipelineId::try_new(call.pipeline.clone()).is_err() {
                    violations.push(ContractViolation::new(
                        "pipeline_file.call_pipeline_invalid",
                        path,
                        format!("`{}` is not a pipeline id.", call.pipeline),
                    ));
                } else if !seen.insert(call.pipeline.as_str()) {
                    violations.push(ContractViolation::new(
                        "pipeline_file.call_duplicate",
                        path,
                        format!("Agent `{}` calls `{}` twice.", block.id, call.pipeline),
                    ));
                }
            }
        }
        if let PortTrigger::Pipelines { sources, join } = &self.input.trigger {
            let mut seen = HashSet::new();
            if sources.is_empty() || sources.len() > MAX_LIST_ITEMS {
                violations.push(ContractViolation::new(
                    "pipeline_file.pipeline_sources_invalid",
                    "input.trigger.sources",
                    format!("A pipeline trigger names between 1 and {MAX_LIST_ITEMS} sources."),
                ));
            }
            for (at, source) in sources.iter().enumerate() {
                if PipelineId::try_new(source.clone()).is_err() || !seen.insert(source.as_str()) {
                    violations.push(ContractViolation::new(
                        "pipeline_file.pipeline_source_invalid",
                        format!("input.trigger.sources[{at}]"),
                        format!("`{source}` is not a pipeline id, or it appears twice."),
                    ));
                }
            }
            match (join.mode, join.deadline_minutes) {
                (InputJoinMode::All, Some(minutes)) if !(1..=10_080).contains(&minutes) => {
                    violations.push(ContractViolation::new(
                        "pipeline_file.join_deadline_invalid",
                        "input.trigger.join.deadlineMinutes",
                        "`deadlineMinutes` must be between 1 and 10080.",
                    ));
                }
                (InputJoinMode::Each, Some(_)) => violations.push(ContractViolation::new(
                    "pipeline_file.join_deadline_unused",
                    "input.trigger.join.deadlineMinutes",
                    "`deadlineMinutes` belongs to a join that waits for every source.",
                )),
                _ => {}
            }
        }
        let mut seen = HashSet::new();
        for (at, name) in self.input.inputs.iter().enumerate() {
            if name.trim().is_empty() || name.len() > 64 || !seen.insert(name.as_str()) {
                violations.push(ContractViolation::new(
                    "pipeline_file.input_name_invalid",
                    format!("input.inputs[{at}]"),
                    format!("`{name}` is empty, too long or repeated."),
                ));
            }
        }
        // A pipeline standing in for an app action declares exactly its inputs (`N59`, `N126`).
        if let PortTrigger::AppAction { action } = &self.input.trigger
            && crate::app_actions::action_contract(*action).is_some()
        {
            for violation in
                crate::app_actions::validate_replacement_inputs(*action, &self.input.inputs)
            {
                violations.push(ContractViolation::new(
                    format!(
                        "pipeline_file.{}",
                        violation.code.trim_start_matches("app_actions.")
                    ),
                    format!("input.{}", violation.path),
                    violation.message,
                ));
            }
        }
    }

    fn validate_links(
        &self,
        agent_index_by_id: &HashMap<&AgentId, usize>,
        action_ids: &HashSet<AgentId>,
        artifact_names: &HashSet<&str>,
        violations: &mut Vec<ContractViolation>,
    ) {
        if self.links.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.links_too_many",
                "links",
                format!("Pipeline links cannot exceed {MAX_LIST_ITEMS} items."),
            ));
        }

        let mut agents_with_reviewer_return: HashSet<&AgentId> = HashSet::new();
        let mut seen_links: HashSet<(&AgentId, &AgentId, LinkKind)> = HashSet::new();
        for (index, link) in self.links.iter().enumerate() {
            let base = format!("links[{index}]");
            if link.from == link.to {
                violations.push(ContractViolation::new(
                    "pipeline_file.link_self",
                    base.clone(),
                    format!("Agent `{}` cannot link to itself.", link.from),
                ));
            }
            if !seen_links.insert((&link.from, &link.to, link.kind)) {
                violations.push(ContractViolation::new(
                    "pipeline_file.link_duplicate",
                    base.clone(),
                    format!(
                        "Duplicate link from `{}` to `{}` with the same kind.",
                        link.from, link.to
                    ),
                ));
            }
            let from_action = action_ids.contains(&link.from);
            let to_action = action_ids.contains(&link.to);
            if (from_action || to_action)
                && (link.kind != LinkKind::Forward || link.artifact.is_some())
            {
                violations.push(ContractViolation::new(
                    "pipeline_file.action_link_invalid",
                    base.clone(),
                    "A link to or from an action node is a plain forward link, without an artifact.",
                ));
            }
            if !agent_index_by_id.contains_key(&link.from) && !from_action {
                violations.push(ContractViolation::new(
                    "pipeline_file.link_from_unknown",
                    format!("{base}.from"),
                    format!(
                        "Link source agent `{}` is not declared in this pipeline.",
                        link.from
                    ),
                ));
            }
            let target_agent = agent_index_by_id
                .get(&link.to)
                .map(|&idx| &self.agents[idx]);
            if target_agent.is_none() && !to_action {
                violations.push(ContractViolation::new(
                    "pipeline_file.link_to_unknown",
                    format!("{base}.to"),
                    format!(
                        "Link target agent `{}` is not declared in this pipeline.",
                        link.to
                    ),
                ));
            }
            if let Some(artifact) = &link.artifact
                && !artifact_names.contains(artifact.as_str())
            {
                violations.push(ContractViolation::new(
                    "pipeline_file.link_artifact_unknown",
                    format!("{base}.artifact"),
                    format!("Link references undeclared artifact type `{artifact}`."),
                ));
            }
            if link.kind == LinkKind::ReviewerReturnsToAuthor {
                agents_with_reviewer_return.insert(&link.to);
                if let Some(target) = target_agent {
                    let accepts_reviewer = target
                        .loop_config
                        .as_ref()
                        .is_some_and(|cfg| cfg.enabled && cfg.triggers.reviewer_rejected);
                    if !accepts_reviewer {
                        violations.push(ContractViolation::new(
                            "pipeline_file.reviewer_return_loop_disabled",
                            format!("{base}.to"),
                            format!(
                                "Target agent `{}` of a `reviewer_returns_to_author` link must enable a return loop with `reviewerRejected = true`.",
                                link.to
                            ),
                        ));
                    }
                }
            }
        }

        for (index, block) in self.agents.iter().enumerate() {
            let wants_reviewer = block
                .loop_config
                .as_ref()
                .is_some_and(|cfg| cfg.enabled && cfg.triggers.reviewer_rejected);
            if wants_reviewer && !agents_with_reviewer_return.contains(&block.id) {
                violations.push(ContractViolation::new(
                    "pipeline_file.reviewer_rejected_missing_link",
                    format!("agents[{index}].loop.triggers.reviewerRejected"),
                    format!(
                        "Agent `{}` enables `reviewerRejected` without an incoming `reviewer_returns_to_author` link.",
                        block.id
                    ),
                ));
            }
        }
    }

    fn validate_input_port(
        &self,
        agent_index_by_id: &HashMap<&AgentId, usize>,
        violations: &mut Vec<ContractViolation>,
    ) {
        if self.input.delivery.is_empty() {
            violations.push(ContractViolation::new(
                "pipeline_file.input_delivery_empty",
                "input.delivery",
                "Input port delivery must name at least one agent.",
            ));
        }
        if self.input.delivery.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.input_delivery_too_many",
                "input.delivery",
                format!("Input port delivery cannot exceed {MAX_LIST_ITEMS} agents."),
            ));
        }

        let hidden_set: HashSet<&AgentId> = self.input.hidden_from.iter().collect();
        let mut seen_delivery = HashSet::new();
        for (index, target) in self.input.delivery.iter().enumerate() {
            let path = format!("input.delivery[{index}]");
            if !agent_index_by_id.contains_key(target) {
                violations.push(ContractViolation::new(
                    "pipeline_file.input_delivery_unknown",
                    path.clone(),
                    format!("Input delivery agent `{target}` is not declared in this pipeline."),
                ));
            }
            if !seen_delivery.insert(target) {
                violations.push(ContractViolation::new(
                    "pipeline_file.input_delivery_duplicate",
                    path.clone(),
                    format!("Duplicate agent `{target}` in `input.delivery`."),
                ));
            }
            if hidden_set.contains(target) {
                violations.push(ContractViolation::new(
                    "pipeline_file.input_delivery_hidden",
                    path,
                    format!(
                        "Agent `{target}` cannot appear in both `input.delivery` and `input.hiddenFrom`."
                    ),
                ));
            }
        }

        if self.input.hidden_from.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.input_hidden_from_too_many",
                "input.hiddenFrom",
                format!("Input port `hiddenFrom` cannot exceed {MAX_LIST_ITEMS} agents."),
            ));
        }
        let mut seen_hidden = HashSet::new();
        for (index, hidden) in self.input.hidden_from.iter().enumerate() {
            let path = format!("input.hiddenFrom[{index}]");
            if !agent_index_by_id.contains_key(hidden) {
                violations.push(ContractViolation::new(
                    "pipeline_file.input_hidden_from_unknown",
                    path.clone(),
                    format!(
                        "Input `hiddenFrom` agent `{hidden}` is not declared in this pipeline."
                    ),
                ));
            }
            if !seen_hidden.insert(hidden) {
                violations.push(ContractViolation::new(
                    "pipeline_file.input_hidden_from_duplicate",
                    path,
                    format!("Duplicate agent `{hidden}` in `input.hiddenFrom`."),
                ));
            }
        }

        if let PortTrigger::Schedule { schedule } = &self.input.trigger {
            violations.extend(schedule.violations());
        }
        let trigger_errors = match &self.input.trigger {
            PortTrigger::Manual
            | PortTrigger::AppAction { .. }
            | PortTrigger::Schedule { .. }
            | PortTrigger::Pipelines { .. } => Vec::new(),
            PortTrigger::DefaultEvent { event, stage } => {
                validate_trigger(&PipelineTrigger::DefaultEvent {
                    event: *event,
                    stage: stage.clone(),
                })
            }
            PortTrigger::DomainEvent { event, stage } => {
                validate_trigger(&PipelineTrigger::DomainEvent {
                    event: *event,
                    stage: stage.clone(),
                })
            }
        };
        for err in trigger_errors {
            violations.push(ContractViolation::new(
                format!("pipeline_file.{}", err.code),
                "input.trigger",
                err.message,
            ));
        }
    }

    fn validate_output_port(
        &self,
        agent_index_by_id: &HashMap<&AgentId, usize>,
        violations: &mut Vec<ContractViolation>,
    ) {
        let Some(output) = &self.output else {
            return;
        };

        if output.exporters.is_empty() {
            violations.push(ContractViolation::new(
                "pipeline_file.output_exporter_missing",
                "output.exporters",
                "Output port must declare exactly one exporter agent (found 0).",
            ));
        } else if output.exporters.len() > 1 {
            violations.push(ContractViolation::new(
                "pipeline_file.output_exporter_multiple",
                "output.exporters",
                format!(
                    "Output port must declare exactly one exporter agent (found {}).",
                    output.exporters.len()
                ),
            ));
        }
        if output.exporters.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.output_exporters_too_many",
                "output.exporters",
                format!("Output exporters list cannot exceed {MAX_LIST_ITEMS} items."),
            ));
        }
        for (index, exporter) in output.exporters.iter().enumerate() {
            if !agent_index_by_id.contains_key(exporter) {
                violations.push(ContractViolation::new(
                    "pipeline_file.output_exporter_unknown",
                    format!("output.exporters[{index}]"),
                    format!("Exporter agent `{exporter}` is not declared in this pipeline."),
                ));
            }
        }

        if output.message.fields.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.output_fields_too_many",
                "output.message.fields",
                format!("Output message cannot declare more than {MAX_LIST_ITEMS} fields."),
            ));
        }
        let mut field_names = HashSet::new();
        for (index, field) in output.message.fields.iter().enumerate() {
            let path = format!("output.message.fields[{index}].name");
            if field.name.trim().is_empty() {
                violations.push(ContractViolation::new(
                    "pipeline_file.output_field_name_empty",
                    path,
                    "Output message field name must not be empty.",
                ));
            } else {
                if field.name.len() > MAX_TEXT_BYTES {
                    violations.push(ContractViolation::new(
                        "pipeline_file.text_too_long",
                        path.clone(),
                        format!("Output message field name cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
                if !field_names.insert(field.name.as_str()) {
                    violations.push(ContractViolation::new(
                        "pipeline_file.output_field_duplicate",
                        path,
                        format!("Duplicate output message field `{}`.", field.name),
                    ));
                }
            }
        }
    }
}

fn validate_permissions(
    agent_id: &str,
    permissions: &AgentPermissionsV1,
    path: &str,
    violations: &mut Vec<ContractViolation>,
) {
    permissions
        .read_files
        .validate(&join_path(path, "readFiles"), violations);
    permissions
        .write_files
        .validate(&join_path(path, "writeFiles"), violations);

    let commands_path = join_path(path, "runCommands");
    if permissions.run_commands.len() > MAX_LIST_ITEMS {
        violations.push(ContractViolation::new(
            "pipeline_file.list_too_large",
            commands_path.clone(),
            format!("Allowed commands cannot exceed {MAX_LIST_ITEMS} items."),
        ));
    }
    for (index, cmd) in permissions.run_commands.iter().enumerate() {
        let cmd_path = format!("{commands_path}[{index}]");
        if cmd.executable.trim().is_empty() {
            violations.push(ContractViolation::new(
                "pipeline_file.command_executable_empty",
                format!("{cmd_path}.executable"),
                "Allowed command executable must not be empty.",
            ));
        } else if cmd.executable.len() > MAX_TEXT_BYTES {
            violations.push(ContractViolation::new(
                "pipeline_file.text_too_long",
                format!("{cmd_path}.executable"),
                format!("Allowed command executable cannot exceed {MAX_TEXT_BYTES} bytes."),
            ));
        }
        if cmd.args.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "pipeline_file.list_too_large",
                format!("{cmd_path}.args"),
                format!("Allowed command arguments cannot exceed {MAX_LIST_ITEMS} items."),
            ));
        }
        for (arg_idx, arg) in cmd.args.iter().enumerate() {
            if arg.len() > MAX_TEXT_BYTES {
                violations.push(ContractViolation::new(
                    "pipeline_file.text_too_long",
                    format!("{cmd_path}.args[{arg_idx}]"),
                    format!("Command argument cannot exceed {MAX_TEXT_BYTES} bytes."),
                ));
            }
        }
    }

    if let Some(sky) = &permissions.sky {
        let sky_path = join_path(path, "sky");
        if sky.search_types.len() > MAX_LIST_ITEMS
            || sky.propose_star_kinds.len() > MAX_LIST_ITEMS
            || sky.delete_star_kinds.len() > MAX_LIST_ITEMS
            || sky.structure_types.len() > MAX_LIST_ITEMS
            || sky
                .stage
                .as_ref()
                .is_some_and(|stage| stage.kinds.len() > MAX_LIST_ITEMS)
        {
            violations.push(ContractViolation::new(
                "pipeline_file.list_too_large",
                sky_path.clone(),
                format!("Sky grant lists cannot exceed {MAX_LIST_ITEMS} items."),
            ));
        }
        let mut sky_errors = Vec::new();
        sky.validate(agent_id, &mut sky_errors);
        for err in sky_errors {
            violations.push(ContractViolation::new(
                format!("pipeline_file.{}", err.code),
                sky_path.clone(),
                err.message,
            ));
        }
    }

    let mcp_path = join_path(path, "externalMcp");
    if permissions.external_mcp.len() > MAX_LIST_ITEMS {
        violations.push(ContractViolation::new(
            "pipeline_file.list_too_large",
            mcp_path.clone(),
            format!("External MCP server list cannot exceed {MAX_LIST_ITEMS} items."),
        ));
    }
    for (index, server) in permissions.external_mcp.iter().enumerate() {
        let item_path = format!("{mcp_path}[{index}]");
        if server.trim().is_empty() {
            violations.push(ContractViolation::new(
                "pipeline_file.external_mcp_empty",
                item_path,
                "External MCP server identifier must not be empty.",
            ));
        } else if server.len() > MAX_TEXT_BYTES {
            violations.push(ContractViolation::new(
                "pipeline_file.text_too_long",
                item_path,
                format!("External MCP server identifier cannot exceed {MAX_TEXT_BYTES} bytes."),
            ));
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Contract unit tests construct known-valid fixtures and assert exact violations."
)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::{Value, json};

    use crate::app_actions::AppActionKind;
    use crate::custom_pipeline::{
        AgentSkyGrantV1, AgentSkyRole, AgentSkySearchType, AgentSkyStageProfileV1, DefaultEvent,
        DomainEvent, StepAgent, StepTransport,
    };
    use crate::identity::AgentId;
    use crate::loop_contract::{
        LoopConfigV1, LoopSessionMode, LoopTriggersV1, ProtectedCheckFilesV1,
    };

    use super::{
        AgentBlockV1, AgentFallbackConfigV1, AgentFallbackReserveV1, AgentLimitsV1, AgentLinkV1,
        AgentPermissionsV1, AllowedCommandV1, ArtifactFormat, ArtifactTypeV1, LinkKind,
        MAX_LIST_ITEMS, MAX_PIPELINE_FILE_BYTES, MAX_TEXT_BYTES, OutputFieldKind, OutputFieldV1,
        OutputMessageContractV1, PIPELINE_FILE_SCHEMA_VERSION, PathScopeV1, PipelineFileV1,
        PipelineInputPort, PipelineOutputPort, PortTrigger, RetriggerPolicy, check_raw_len,
    };

    fn cli_agent() -> StepAgent {
        StepAgent {
            transport: StepTransport::Cli,
            backend: Some("codex".to_owned()),
            model: Some("gpt-5".to_owned()),
            model_profile: None,
            thinking_level: "default".to_owned(),
            api_route_id: None,
        }
    }

    fn minimal_pipeline() -> PipelineFileV1 {
        let intake = AgentId::try_new("intake").unwrap();
        PipelineFileV1 {
            schema_version: PIPELINE_FILE_SCHEMA_VERSION,
            name: "Minimal".to_owned(),
            description: None,
            retrigger: RetriggerPolicy::Queue,
            always_foreground: false,
            may_exceed_quota: false,
            silent: false,
            max_tokens_per_execution: None,
            artifact_types: Vec::new(),
            agents: vec![AgentBlockV1 {
                id: intake.clone(),
                display_name: None,
                instructions: "Classify the request.".to_owned(),
                agent: cli_agent(),
                permissions: AgentPermissionsV1::default(),
                limits: AgentLimitsV1::default(),
                loop_config: None,
                fallback: AgentFallbackConfigV1::default(),
                produces_summary: false,
                allow_cli_subagents: false,
                checkpoint: None,
                calls: Vec::new(),
            }],
            links: Vec::new(),
            input: PipelineInputPort {
                delivery: vec![intake],
                hidden_from: Vec::new(),
                trigger: PortTrigger::Manual,
                inputs: Vec::new(),
            },
            output: None,
            actions: Vec::new(),
            max_hops: None,
        }
    }

    fn two_agent_pipeline() -> PipelineFileV1 {
        let mut pipeline = minimal_pipeline();
        pipeline.agents.push(AgentBlockV1 {
            id: AgentId::try_new("reviewer").unwrap(),
            display_name: None,
            instructions: "Review the previous agent's work.".to_owned(),
            agent: cli_agent(),
            permissions: AgentPermissionsV1::default(),
            limits: AgentLimitsV1::default(),
            loop_config: None,
            fallback: AgentFallbackConfigV1::default(),
            produces_summary: false,
            allow_cli_subagents: false,
            checkpoint: None,
            calls: Vec::new(),
        });
        pipeline
    }

    fn full_pipeline() -> PipelineFileV1 {
        let author = AgentId::try_new("author").unwrap();
        let reviewer = AgentId::try_new("reviewer").unwrap();
        let exporter = AgentId::try_new("exporter").unwrap();
        PipelineFileV1 {
            schema_version: PIPELINE_FILE_SCHEMA_VERSION,
            name: "Review Flow".to_owned(),
            description: Some("Drafts, reviews, and exports a concise summary.".to_owned()),
            retrigger: RetriggerPolicy::CancelPrevious,
            always_foreground: false,
            may_exceed_quota: false,
            silent: false,
            max_tokens_per_execution: Some(120_000),
            artifact_types: vec![ArtifactTypeV1 {
                name: "draft_plan".to_owned(),
                format: ArtifactFormat::Json,
                json_schema: Some(json!({ "type": "object", "additionalProperties": false })),
            }],
            agents: vec![
                AgentBlockV1 {
                    id: author.clone(),
                    display_name: Some("Prédio 🚀".to_owned()),
                    instructions: "Write the implementation.".to_owned(),
                    agent: cli_agent(),
                    permissions: AgentPermissionsV1 {
                        read_files: PathScopeV1 {
                            folders: vec!["crates/ikore-contracts".to_owned()],
                            extensions: vec!["rs".to_owned()],
                        },
                        write_files: PathScopeV1 {
                            folders: vec!["crates/ikore-contracts/src".to_owned()],
                            extensions: vec!["rs".to_owned()],
                        },
                        run_commands: vec![AllowedCommandV1 {
                            executable: "cargo".to_owned(),
                            args: vec!["test".to_owned()],
                        }],
                        sky: Some(AgentSkyGrantV1::template(AgentSkyRole::Code)),
                        consult_agents: vec![reviewer.clone()],
                        ask_developer: true,
                        internet: false,
                        external_mcp: vec!["local-docs".to_owned()],
                    },
                    limits: AgentLimitsV1 {
                        max_duration_secs: Some(600),
                        max_turns: Some(12),
                    },
                    loop_config: Some(LoopConfigV1 {
                        enabled: true,
                        triggers: LoopTriggersV1 {
                            host_check_failed: true,
                            invalid_artifact: true,
                            reviewer_rejected: true,
                        },
                        session_mode: LoopSessionMode::SameSession,
                        max_auto_rounds: 2,
                        protected_files: ProtectedCheckFilesV1 {
                            patterns: vec!["tests/**".to_owned()],
                            lifted_when_task_writes_tests: false,
                        },
                        checks: Vec::new(),
                    }),
                    fallback: AgentFallbackConfigV1::default(),
                    produces_summary: false,
                    allow_cli_subagents: false,
                    checkpoint: None,
                    calls: Vec::new(),
                },
                AgentBlockV1 {
                    id: reviewer.clone(),
                    display_name: Some("Revisor 🔎".to_owned()),
                    instructions: "Audit the draft plan.".to_owned(),
                    agent: cli_agent(),
                    permissions: AgentPermissionsV1::default(),
                    limits: AgentLimitsV1::default(),
                    loop_config: None,
                    fallback: AgentFallbackConfigV1::default(),
                    produces_summary: false,
                    allow_cli_subagents: false,
                    checkpoint: None,
                    calls: Vec::new(),
                },
                AgentBlockV1 {
                    id: exporter.clone(),
                    display_name: Some("Nuvem".to_owned()),
                    instructions: "Assemble final output message.".to_owned(),
                    agent: cli_agent(),
                    permissions: AgentPermissionsV1::default(),
                    limits: AgentLimitsV1::default(),
                    loop_config: None,
                    fallback: AgentFallbackConfigV1::default(),
                    produces_summary: false,
                    allow_cli_subagents: false,
                    checkpoint: None,
                    calls: Vec::new(),
                },
            ],
            links: vec![
                AgentLinkV1 {
                    from: author.clone(),
                    to: reviewer.clone(),
                    kind: LinkKind::Forward,
                    artifact: Some("draft_plan".to_owned()),
                },
                AgentLinkV1 {
                    from: reviewer.clone(),
                    to: author.clone(),
                    kind: LinkKind::ReviewerReturnsToAuthor,
                    artifact: None,
                },
                AgentLinkV1 {
                    from: reviewer,
                    to: exporter.clone(),
                    kind: LinkKind::Forward,
                    artifact: None,
                },
            ],
            input: PipelineInputPort {
                delivery: vec![author],
                hidden_from: vec![exporter.clone()],
                trigger: PortTrigger::AppAction {
                    action: AppActionKind::Commit,
                },
                inputs: ["executionFiles", "patch", "branch", "suggestedMessage"]
                    .map(String::from)
                    .to_vec(),
            },
            output: Some(PipelineOutputPort {
                exporters: vec![exporter],
                message: OutputMessageContractV1 {
                    fields: vec![
                        OutputFieldV1 {
                            name: "approved".to_owned(),
                            kind: OutputFieldKind::Boolean,
                            required: true,
                        },
                        OutputFieldV1 {
                            name: "notes".to_owned(),
                            kind: OutputFieldKind::TextList,
                            required: false,
                        },
                    ],
                },
            }),
            actions: Vec::new(),
            max_hops: None,
        }
    }

    fn assert_single_violation(
        pipeline: &PipelineFileV1,
        expected_code: &str,
        expected_path: &str,
    ) {
        let violations = pipeline.validate();
        assert_eq!(
            violations.len(),
            1,
            "expected exactly 1 violation ({expected_code:?}, {expected_path:?}), got {violations:?}"
        );
        assert_eq!(violations[0].code, expected_code);
        assert_eq!(violations[0].path, expected_path);
    }

    fn assert_violations(pipeline: &PipelineFileV1, expected: &[(&str, &str)]) {
        let violations = pipeline.validate();
        let actual: Vec<(&str, &str)> = violations
            .iter()
            .map(|v| (v.code.as_str(), v.path.as_str()))
            .collect();
        assert_eq!(actual, expected);
    }

    macro_rules! violation_case {
        ($name:ident, |$p:ident| $mutate:block, $code:literal, $path:literal) => {
            #[test]
            fn $name() {
                let mut $p = minimal_pipeline();
                $mutate
                assert_single_violation(&$p, $code, $path);
            }
        };
        ($name:ident, two_agents, |$p:ident| $mutate:block, $code:literal, $path:literal) => {
            #[test]
            fn $name() {
                let mut $p = two_agent_pipeline();
                $mutate
                assert_single_violation(&$p, $code, $path);
            }
        };
    }

    #[test]
    fn minimal_and_full_pipelines_validate_and_round_trip_byte_for_byte() {
        for pipeline in [minimal_pipeline(), full_pipeline()] {
            assert!(
                pipeline.validate().is_empty(),
                "unexpected violations: {:?}",
                pipeline.validate()
            );
            let encoded = serde_json::to_string(&pipeline).unwrap();
            let decoded: PipelineFileV1 = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, pipeline);
            assert_eq!(serde_json::to_string(&decoded).unwrap(), encoded);
        }
    }

    #[test]
    fn permissions_default_is_completely_closed() {
        let perms = AgentPermissionsV1::default();
        assert!(perms.read_files.folders.is_empty());
        assert!(perms.read_files.extensions.is_empty());
        assert!(perms.write_files.folders.is_empty());
        assert!(perms.write_files.extensions.is_empty());
        assert!(perms.run_commands.is_empty());
        assert!(perms.sky.is_none());
        assert!(perms.consult_agents.is_empty());
        assert!(!perms.ask_developer);
        assert!(!perms.internet);
        assert!(perms.external_mcp.is_empty());

        let from_empty: AgentPermissionsV1 = serde_json::from_value(json!({})).unwrap();
        assert_eq!(from_empty, perms);
    }

    #[test]
    fn serialized_pipeline_contains_no_visual_layout_keys_and_deserialization_rejects_them_n182() {
        fn visit_keys(value: &Value, forbidden: &[&str]) {
            match value {
                Value::Object(map) => {
                    for (key, child) in map {
                        assert!(
                            !forbidden.contains(&key.as_str()),
                            "forbidden visual layout key `{key}` found in serialized PipelineFileV1"
                        );
                        visit_keys(child, forbidden);
                    }
                }
                Value::Array(items) => {
                    for item in items {
                        visit_keys(item, forbidden);
                    }
                }
                _ => {}
            }
        }

        let forbidden = ["x", "y", "position", "layout", "width", "height"];
        let base_wire = serde_json::to_value(full_pipeline()).unwrap();
        visit_keys(&base_wire, &forbidden);

        type MapSelector = fn(&mut Value) -> &mut serde_json::Map<String, Value>;
        let levels: [(&str, MapSelector); 8] = [
            ("root", |v| v.as_object_mut().unwrap()),
            ("agent", |v| v["agents"][0].as_object_mut().unwrap()),
            ("link", |v| v["links"][0].as_object_mut().unwrap()),
            ("input", |v| v["input"].as_object_mut().unwrap()),
            ("output", |v| v["output"].as_object_mut().unwrap()),
            ("permissions", |v| {
                v["agents"][0]["permissions"].as_object_mut().unwrap()
            }),
            ("limits", |v| {
                v["agents"][0]["limits"].as_object_mut().unwrap()
            }),
            ("loop", |v| v["agents"][0]["loop"].as_object_mut().unwrap()),
        ];

        for (level_name, select_map) in levels {
            for key in forbidden {
                let mut mutated = base_wire.clone();
                select_map(&mut mutated).insert(key.to_owned(), json!(42));
                assert!(
                    serde_json::from_value::<PipelineFileV1>(mutated).is_err(),
                    "visual layout key `{key}` at level `{level_name}` must be rejected"
                );
            }
        }
    }

    // --- One test per PipelineFileV1 validation rule (C1, C3, C4, C6.2, C12) ---

    violation_case!(
        rejects_unsupported_schema_version,
        |p| {
            p.schema_version = 2;
        },
        "pipeline_file.schema_version_unsupported",
        "schemaVersion"
    );

    violation_case!(
        rejects_empty_pipeline_name,
        |p| {
            p.name = "   ".to_owned();
        },
        "pipeline_file.name_invalid",
        "name"
    );

    violation_case!(
        rejects_overlong_pipeline_name,
        |p| {
            p.name = "a".repeat(61);
        },
        "pipeline_file.name_invalid",
        "name"
    );

    violation_case!(
        rejects_reserved_pipeline_name,
        |p| {
            p.name = "Pipeline".to_owned();
        },
        "pipeline_file.name_reserved",
        "name"
    );

    violation_case!(
        rejects_description_too_long,
        |p| {
            p.description = Some("d".repeat(MAX_TEXT_BYTES + 1));
        },
        "pipeline_file.description_too_long",
        "description"
    );

    violation_case!(
        rejects_zero_max_tokens_per_execution,
        |p| {
            p.max_tokens_per_execution = Some(0);
        },
        "pipeline_file.max_tokens_must_be_positive",
        "maxTokensPerExecution"
    );

    violation_case!(
        rejects_too_many_artifact_types,
        |p| {
            p.artifact_types = (0..=MAX_LIST_ITEMS)
                .map(|i| ArtifactTypeV1 {
                    name: format!("art-{i}"),
                    format: ArtifactFormat::Text,
                    json_schema: None,
                })
                .collect();
        },
        "pipeline_file.artifact_types_too_many",
        "artifactTypes"
    );

    violation_case!(
        rejects_empty_artifact_type_name,
        |p| {
            p.artifact_types = vec![ArtifactTypeV1 {
                name: "   ".to_owned(),
                format: ArtifactFormat::Text,
                json_schema: None,
            }];
        },
        "pipeline_file.artifact_type_name_empty",
        "artifactTypes[0].name"
    );

    violation_case!(
        rejects_overlong_artifact_type_name,
        |p| {
            p.artifact_types = vec![ArtifactTypeV1 {
                name: "a".repeat(MAX_TEXT_BYTES + 1),
                format: ArtifactFormat::Text,
                json_schema: None,
            }];
        },
        "pipeline_file.artifact_type_name_too_long",
        "artifactTypes[0].name"
    );

    violation_case!(
        rejects_duplicate_artifact_type_name,
        |p| {
            p.artifact_types = vec![
                ArtifactTypeV1 {
                    name: "plan".to_owned(),
                    format: ArtifactFormat::Markdown,
                    json_schema: None,
                },
                ArtifactTypeV1 {
                    name: "plan".to_owned(),
                    format: ArtifactFormat::Text,
                    json_schema: None,
                },
            ];
        },
        "pipeline_file.artifact_type_duplicate",
        "artifactTypes[1].name"
    );

    violation_case!(
        rejects_artifact_schema_on_non_json_format,
        |p| {
            p.artifact_types = vec![ArtifactTypeV1 {
                name: "notes".to_owned(),
                format: ArtifactFormat::Markdown,
                json_schema: Some(json!({ "type": "object" })),
            }];
        },
        "pipeline_file.artifact_schema_requires_json",
        "artifactTypes[0].jsonSchema"
    );

    violation_case!(
        rejects_artifact_schema_non_object_or_boolean,
        |p| {
            p.artifact_types = vec![ArtifactTypeV1 {
                name: "plan".to_owned(),
                format: ArtifactFormat::Json,
                json_schema: Some(json!(["not", "a", "schema"])),
            }];
        },
        "pipeline_file.artifact_schema_invalid",
        "artifactTypes[0].jsonSchema"
    );

    #[test]
    fn artifact_json_schema_accepts_boolean_and_enforces_exact_64kib_ceiling() {
        let mut bool_schema = minimal_pipeline();
        bool_schema.artifact_types = vec![ArtifactTypeV1 {
            name: "any_json".to_owned(),
            format: ArtifactFormat::Json,
            json_schema: Some(json!(true)),
        }];
        assert!(bool_schema.validate().is_empty());

        // Build a JSON object schema whose serialized length is exact MAX_TEXT_BYTES, then +1.
        let wrapper = r#"{"description":""}"#;
        let fill_len = MAX_TEXT_BYTES - wrapper.len();
        let exact_schema = json!({ "description": "a".repeat(fill_len) });
        assert_eq!(
            serde_json::to_string(&exact_schema).unwrap().len(),
            MAX_TEXT_BYTES
        );
        let mut exact_ok = minimal_pipeline();
        exact_ok.artifact_types = vec![ArtifactTypeV1 {
            name: "exact".to_owned(),
            format: ArtifactFormat::Json,
            json_schema: Some(exact_schema),
        }];
        assert!(exact_ok.validate().is_empty());

        let over_schema = json!({ "description": "a".repeat(fill_len + 1) });
        assert_eq!(
            serde_json::to_string(&over_schema).unwrap().len(),
            MAX_TEXT_BYTES + 1
        );
        let mut over_err = minimal_pipeline();
        over_err.artifact_types = vec![ArtifactTypeV1 {
            name: "over".to_owned(),
            format: ArtifactFormat::Json,
            json_schema: Some(over_schema),
        }];
        assert_single_violation(
            &over_err,
            "pipeline_file.artifact_schema_too_large",
            "artifactTypes[0].jsonSchema",
        );
    }

    #[test]
    fn rejects_empty_agents_list_with_expected_cascade() {
        let mut p = minimal_pipeline();
        p.agents.clear();
        assert_violations(
            &p,
            &[
                ("pipeline_file.agents_empty", "agents"),
                ("pipeline_file.input_delivery_unknown", "input.delivery[0]"),
            ],
        );
    }

    violation_case!(
        rejects_too_many_agents,
        |p| {
            for index in 1..=MAX_LIST_ITEMS {
                p.agents.push(AgentBlockV1 {
                    id: AgentId::try_new(format!("agent-{index}")).unwrap(),
                    display_name: None,
                    instructions: "Work.".to_owned(),
                    agent: cli_agent(),
                    permissions: AgentPermissionsV1::default(),
                    limits: AgentLimitsV1::default(),
                    loop_config: None,
                    fallback: AgentFallbackConfigV1::default(),
                    produces_summary: false,
                    allow_cli_subagents: false,
                    checkpoint: None,
                    calls: Vec::new(),
                });
            }
        },
        "pipeline_file.agents_too_many",
        "agents"
    );

    violation_case!(
        rejects_duplicate_agent_id,
        |p| {
            p.agents.push(p.agents[0].clone());
        },
        "pipeline_file.agent_id_duplicate",
        "agents[1].id"
    );

    violation_case!(
        rejects_empty_display_name,
        |p| {
            p.agents[0].display_name = Some("   ".to_owned());
        },
        "identity.label_empty",
        "agents[0].displayName"
    );

    violation_case!(
        rejects_overlong_display_name,
        |p| {
            p.agents[0].display_name = Some("é".repeat(61));
        },
        "identity.label_too_long",
        "agents[0].displayName"
    );

    violation_case!(
        rejects_control_char_in_display_name,
        |p| {
            p.agents[0].display_name = Some("Bad\nName".to_owned());
        },
        "identity.label_control_char",
        "agents[0].displayName"
    );

    violation_case!(
        rejects_unnormalized_display_name_whitespace,
        |p| {
            p.agents[0].display_name = Some(" Nuvem ".to_owned());
        },
        "pipeline_file.display_name_not_normalized",
        "agents[0].displayName"
    );

    violation_case!(
        rejects_empty_instructions,
        |p| {
            p.agents[0].instructions = "   ".to_owned();
        },
        "pipeline_file.instructions_empty",
        "agents[0].instructions"
    );

    violation_case!(
        rejects_invalid_step_agent_thinking_level,
        |p| {
            p.agents[0].agent.thinking_level = "turbo".to_owned();
        },
        "pipeline_file.thinking_level_invalid",
        "agents[0].agent"
    );

    violation_case!(
        rejects_zero_max_duration_secs,
        |p| {
            p.agents[0].limits.max_duration_secs = Some(0);
        },
        "pipeline_file.limit_must_be_positive",
        "agents[0].limits.maxDurationSecs"
    );

    violation_case!(
        rejects_zero_max_turns,
        |p| {
            p.agents[0].limits.max_turns = Some(0);
        },
        "pipeline_file.limit_must_be_positive",
        "agents[0].limits.maxTurns"
    );

    violation_case!(
        rejects_embedded_loop_max_auto_rounds_out_of_range,
        |p| {
            p.agents[0].loop_config = Some(LoopConfigV1 {
                enabled: true,
                triggers: LoopTriggersV1::default(),
                session_mode: LoopSessionMode::SameSession,
                max_auto_rounds: 4,
                protected_files: ProtectedCheckFilesV1::default(),
                checks: Vec::new(),
            });
        },
        "loop_contract.max_auto_rounds_out_of_range",
        "agents[0].loop.maxAutoRounds"
    );

    violation_case!(
        rejects_embedded_loop_with_no_triggers,
        |p| {
            p.agents[0].loop_config = Some(LoopConfigV1 {
                enabled: true,
                triggers: LoopTriggersV1 {
                    host_check_failed: false,
                    invalid_artifact: false,
                    reviewer_rejected: false,
                },
                session_mode: LoopSessionMode::NewSession,
                max_auto_rounds: 2,
                protected_files: ProtectedCheckFilesV1::default(),
                checks: Vec::new(),
            });
        },
        "loop_contract.triggers_empty",
        "agents[0].loop.triggers"
    );

    // --- Sky grant validation through PipelineFileV1 (C1) ---

    #[test]
    fn sky_grant_templates_for_every_role_pass_pipeline_validation() {
        let roles = [
            AgentSkyRole::Intake,
            AgentSkyRole::Specification,
            AgentSkyRole::Contract,
            AgentSkyRole::Code,
            AgentSkyRole::Test,
            AgentSkyRole::Integrator,
            AgentSkyRole::Learning,
        ];
        for role in roles {
            let mut p = minimal_pipeline();
            p.agents[0].permissions.sky = Some(AgentSkyGrantV1::template(role));
            assert!(
                p.validate().is_empty(),
                "role {role:?} failed validation: {:?}",
                p.validate()
            );
        }
    }

    violation_case!(
        rejects_sky_query_limit_zero,
        |p| {
            let mut grant = AgentSkyGrantV1::template(AgentSkyRole::Code);
            grant.query_limit = Some(0);
            p.agents[0].permissions.sky = Some(grant);
        },
        "pipeline_file.sky_query_limit_out_of_range",
        "agents[0].permissions.sky"
    );

    violation_case!(
        rejects_sky_query_limit_above_twenty,
        |p| {
            let mut grant = AgentSkyGrantV1::template(AgentSkyRole::Code);
            grant.query_limit = Some(21);
            p.agents[0].permissions.sky = Some(grant);
        },
        "pipeline_file.sky_query_limit_out_of_range",
        "agents[0].permissions.sky"
    );

    violation_case!(
        rejects_sky_proposal_limit_above_fifty,
        |p| {
            let mut grant = AgentSkyGrantV1::template(AgentSkyRole::Code);
            grant.proposal_limit = Some(51);
            p.agents[0].permissions.sky = Some(grant);
        },
        "pipeline_file.sky_proposal_limit_out_of_range",
        "agents[0].permissions.sky"
    );

    violation_case!(
        rejects_sky_proposal_limit_negative,
        |p| {
            let mut grant = AgentSkyGrantV1::template(AgentSkyRole::Code);
            grant.proposal_limit = Some(-1);
            p.agents[0].permissions.sky = Some(grant);
        },
        "pipeline_file.sky_proposal_limit_out_of_range",
        "agents[0].permissions.sky"
    );

    violation_case!(
        rejects_sky_stage_search_without_stage_role,
        |p| {
            let mut grant = AgentSkyGrantV1::template(AgentSkyRole::Code);
            grant.search_types.push(AgentSkySearchType::Stage);
            grant.stage = None;
            p.agents[0].permissions.sky = Some(grant);
        },
        "pipeline_file.sky_stage_profile_required",
        "agents[0].permissions.sky"
    );

    violation_case!(
        rejects_sky_stage_profile_with_empty_kinds,
        |p| {
            let mut grant = AgentSkyGrantV1::template(AgentSkyRole::Code);
            grant.stage = Some(AgentSkyStageProfileV1 {
                role: Some(AgentSkyRole::Code),
                kinds: Vec::new(),
            });
            p.agents[0].permissions.sky = Some(grant);
        },
        "pipeline_file.sky_stage_kinds_empty",
        "agents[0].permissions.sky"
    );

    violation_case!(
        rejects_sky_duplicate_search_type,
        |p| {
            let mut grant = AgentSkyGrantV1::template(AgentSkyRole::Code);
            grant.search_types.push(AgentSkySearchType::Feature);
            p.agents[0].permissions.sky = Some(grant);
        },
        "pipeline_file.sky_duplicate_grant",
        "agents[0].permissions.sky"
    );

    #[test]
    fn rejects_sky_grant_list_too_large_with_duplicate_cascade() {
        let mut p = minimal_pipeline();
        p.agents[0].permissions.sky = Some(AgentSkyGrantV1 {
            search_types: vec![AgentSkySearchType::Feature; MAX_LIST_ITEMS + 1],
            ..AgentSkyGrantV1::default()
        });
        assert_violations(
            &p,
            &[
                ("pipeline_file.list_too_large", "agents[0].permissions.sky"),
                (
                    "pipeline_file.sky_duplicate_grant",
                    "agents[0].permissions.sky",
                ),
            ],
        );
    }

    // --- Path scopes, commands, external MCP, consultAgents (C3, C6.2, C12) ---

    #[test]
    fn path_scope_accepts_double_dot_inside_segment_name() {
        let mut p = minimal_pipeline();
        p.agents[0].permissions.read_files.folders = vec!["crates/a..b/src".to_owned()];
        assert!(p.validate().is_empty());
    }

    violation_case!(
        rejects_path_scope_empty,
        |p| {
            p.agents[0].permissions.read_files.folders = vec!["   ".to_owned()];
        },
        "pipeline_file.path_scope_empty",
        "agents[0].permissions.readFiles.folders[0]"
    );

    violation_case!(
        rejects_path_scope_whitespace,
        |p| {
            p.agents[0].permissions.read_files.folders = vec![" src".to_owned()];
        },
        "pipeline_file.path_scope_whitespace",
        "agents[0].permissions.readFiles.folders[0]"
    );

    violation_case!(
        rejects_path_scope_control_char,
        |p| {
            p.agents[0].permissions.read_files.folders = vec!["src\0dir".to_owned()];
        },
        "pipeline_file.path_scope_control_char",
        "agents[0].permissions.readFiles.folders[0]"
    );

    violation_case!(
        rejects_path_scope_traversal,
        |p| {
            p.agents[0].permissions.write_files.folders = vec!["../escape".to_owned()];
        },
        "pipeline_file.path_scope_traversal",
        "agents[0].permissions.writeFiles.folders[0]"
    );

    violation_case!(
        rejects_path_scope_absolute_drive_letter,
        |p| {
            p.agents[0].permissions.read_files.folders = vec![r"C:\Windows".to_owned()];
        },
        "pipeline_file.path_scope_absolute",
        "agents[0].permissions.readFiles.folders[0]"
    );

    violation_case!(
        rejects_path_scope_invalid_extension,
        |p| {
            p.agents[0].permissions.write_files.extensions = vec!["src/rs".to_owned()];
        },
        "pipeline_file.path_scope_invalid_extension",
        "agents[0].permissions.writeFiles.extensions[0]"
    );

    violation_case!(
        rejects_write_extensions_list_too_large,
        |p| {
            p.agents[0].permissions.write_files.extensions =
                (0..=MAX_LIST_ITEMS).map(|i| format!("ext{i}")).collect();
        },
        "pipeline_file.list_too_large",
        "agents[0].permissions.writeFiles.extensions"
    );

    violation_case!(
        rejects_run_commands_list_too_large,
        |p| {
            p.agents[0].permissions.run_commands = (0..=MAX_LIST_ITEMS)
                .map(|_| AllowedCommandV1 {
                    executable: "cargo".to_owned(),
                    args: Vec::new(),
                })
                .collect();
        },
        "pipeline_file.list_too_large",
        "agents[0].permissions.runCommands"
    );

    violation_case!(
        rejects_run_command_args_list_too_large,
        |p| {
            p.agents[0].permissions.run_commands = vec![AllowedCommandV1 {
                executable: "cargo".to_owned(),
                args: vec!["--flag".to_owned(); MAX_LIST_ITEMS + 1],
            }];
        },
        "pipeline_file.list_too_large",
        "agents[0].permissions.runCommands[0].args"
    );

    violation_case!(
        rejects_empty_command_executable,
        |p| {
            p.agents[0].permissions.run_commands = vec![AllowedCommandV1 {
                executable: "   ".to_owned(),
                args: Vec::new(),
            }];
        },
        "pipeline_file.command_executable_empty",
        "agents[0].permissions.runCommands[0].executable"
    );

    violation_case!(
        rejects_overlong_command_executable,
        |p| {
            p.agents[0].permissions.run_commands = vec![AllowedCommandV1 {
                executable: "c".repeat(MAX_TEXT_BYTES + 1),
                args: Vec::new(),
            }];
        },
        "pipeline_file.text_too_long",
        "agents[0].permissions.runCommands[0].executable"
    );

    violation_case!(
        rejects_overlong_command_arg,
        |p| {
            p.agents[0].permissions.run_commands = vec![AllowedCommandV1 {
                executable: "cargo".to_owned(),
                args: vec!["a".repeat(MAX_TEXT_BYTES + 1)],
            }];
        },
        "pipeline_file.text_too_long",
        "agents[0].permissions.runCommands[0].args[0]"
    );

    violation_case!(
        rejects_external_mcp_list_too_large,
        |p| {
            p.agents[0].permissions.external_mcp =
                (0..=MAX_LIST_ITEMS).map(|i| format!("mcp-{i}")).collect();
        },
        "pipeline_file.list_too_large",
        "agents[0].permissions.externalMcp"
    );

    violation_case!(
        rejects_empty_external_mcp_entry,
        |p| {
            p.agents[0].permissions.external_mcp = vec!["  ".to_owned()];
        },
        "pipeline_file.external_mcp_empty",
        "agents[0].permissions.externalMcp[0]"
    );

    violation_case!(
        rejects_overlong_external_mcp_entry,
        |p| {
            p.agents[0].permissions.external_mcp = vec!["m".repeat(MAX_TEXT_BYTES + 1)];
        },
        "pipeline_file.text_too_long",
        "agents[0].permissions.externalMcp[0]"
    );

    violation_case!(
        rejects_unknown_consult_agent,
        |p| {
            p.agents[0].permissions.consult_agents = vec![AgentId::try_new("ghost").unwrap()];
        },
        "pipeline_file.consult_agent_unknown",
        "agents[0].permissions.consultAgents[0]"
    );

    violation_case!(
        rejects_self_consult_agent,
        |p| {
            p.agents[0].permissions.consult_agents = vec![AgentId::try_new("intake").unwrap()];
        },
        "pipeline_file.consult_agent_self",
        "agents[0].permissions.consultAgents[0]"
    );

    violation_case!(
        rejects_duplicate_consult_agent,
        two_agents,
        |p| {
            let reviewer = AgentId::try_new("reviewer").unwrap();
            p.agents[0].permissions.consult_agents = vec![reviewer.clone(), reviewer];
        },
        "pipeline_file.consult_agent_duplicate",
        "agents[0].permissions.consultAgents[1]"
    );

    #[test]
    fn rejects_consult_agents_list_too_large_with_duplicate_cascade() {
        let mut p = two_agent_pipeline();
        let reviewer = AgentId::try_new("reviewer").unwrap();
        p.agents[0].permissions.consult_agents = vec![reviewer; MAX_LIST_ITEMS + 1];
        let violations = p.validate();
        assert_eq!(violations[0].code, "pipeline_file.list_too_large");
        assert_eq!(violations[0].path, "agents[0].permissions.consultAgents");
        assert!(
            violations
                .iter()
                .any(|v| v.code == "pipeline_file.consult_agent_duplicate")
        );
    }

    // --- Links (C3, C12) ---

    violation_case!(
        rejects_self_link,
        |p| {
            let intake = AgentId::try_new("intake").unwrap();
            p.links.push(AgentLinkV1 {
                from: intake.clone(),
                to: intake,
                kind: LinkKind::Forward,
                artifact: None,
            });
        },
        "pipeline_file.link_self",
        "links[0]"
    );

    violation_case!(
        rejects_duplicate_link,
        two_agents,
        |p| {
            let link = AgentLinkV1 {
                from: AgentId::try_new("intake").unwrap(),
                to: AgentId::try_new("reviewer").unwrap(),
                kind: LinkKind::Forward,
                artifact: None,
            };
            p.links = vec![link.clone(), link];
        },
        "pipeline_file.link_duplicate",
        "links[1]"
    );

    violation_case!(
        rejects_unknown_link_from,
        |p| {
            p.links.push(AgentLinkV1 {
                from: AgentId::try_new("ghost").unwrap(),
                to: AgentId::try_new("intake").unwrap(),
                kind: LinkKind::Forward,
                artifact: None,
            });
        },
        "pipeline_file.link_from_unknown",
        "links[0].from"
    );

    violation_case!(
        rejects_unknown_link_to,
        |p| {
            p.links.push(AgentLinkV1 {
                from: AgentId::try_new("intake").unwrap(),
                to: AgentId::try_new("ghost").unwrap(),
                kind: LinkKind::Forward,
                artifact: None,
            });
        },
        "pipeline_file.link_to_unknown",
        "links[0].to"
    );

    violation_case!(
        rejects_unknown_link_artifact,
        two_agents,
        |p| {
            p.links.push(AgentLinkV1 {
                from: AgentId::try_new("intake").unwrap(),
                to: AgentId::try_new("reviewer").unwrap(),
                kind: LinkKind::Forward,
                artifact: Some("missing_artifact".to_owned()),
            });
        },
        "pipeline_file.link_artifact_unknown",
        "links[0].artifact"
    );

    violation_case!(
        rejects_reviewer_rejected_without_incoming_return_link,
        |p| {
            p.agents[0].loop_config = Some(LoopConfigV1 {
                enabled: true,
                triggers: LoopTriggersV1 {
                    host_check_failed: true,
                    invalid_artifact: false,
                    reviewer_rejected: true,
                },
                session_mode: LoopSessionMode::NewSession,
                max_auto_rounds: 2,
                protected_files: ProtectedCheckFilesV1::default(),
                checks: Vec::new(),
            });
        },
        "pipeline_file.reviewer_rejected_missing_link",
        "agents[0].loop.triggers.reviewerRejected"
    );

    violation_case!(
        rejects_reviewer_return_link_into_agent_without_loop,
        two_agents,
        |p| {
            p.links.push(AgentLinkV1 {
                from: AgentId::try_new("reviewer").unwrap(),
                to: AgentId::try_new("intake").unwrap(),
                kind: LinkKind::ReviewerReturnsToAuthor,
                artifact: None,
            });
        },
        "pipeline_file.reviewer_return_loop_disabled",
        "links[0].to"
    );

    #[test]
    fn rejects_links_too_many() {
        let mut p = minimal_pipeline();
        for index in 1..=20 {
            p.agents.push(AgentBlockV1 {
                id: AgentId::try_new(format!("a{index}")).unwrap(),
                display_name: None,
                instructions: "Work.".to_owned(),
                agent: cli_agent(),
                permissions: AgentPermissionsV1::default(),
                limits: AgentLimitsV1::default(),
                loop_config: None,
                fallback: AgentFallbackConfigV1::default(),
                produces_summary: false,
                allow_cli_subagents: false,
                checkpoint: None,
                calls: Vec::new(),
            });
        }
        // Build 257 distinct non-self Forward links across the 21 agents (21 * 20 = 420 pairs).
        'outer: for i in 0..p.agents.len() {
            for j in 0..p.agents.len() {
                if i == j {
                    continue;
                }
                p.links.push(AgentLinkV1 {
                    from: p.agents[i].id.clone(),
                    to: p.agents[j].id.clone(),
                    kind: LinkKind::Forward,
                    artifact: None,
                });
                if p.links.len() > MAX_LIST_ITEMS {
                    break 'outer;
                }
            }
        }
        assert_single_violation(&p, "pipeline_file.links_too_many", "links");
    }

    // --- Input and Output ports (C3, C5, C12) ---

    violation_case!(
        rejects_empty_input_delivery,
        |p| {
            p.input.delivery.clear();
        },
        "pipeline_file.input_delivery_empty",
        "input.delivery"
    );

    violation_case!(
        rejects_unknown_input_delivery,
        |p| {
            p.input.delivery = vec![AgentId::try_new("ghost").unwrap()];
        },
        "pipeline_file.input_delivery_unknown",
        "input.delivery[0]"
    );

    violation_case!(
        rejects_duplicate_input_delivery,
        |p| {
            let intake = AgentId::try_new("intake").unwrap();
            p.input.delivery = vec![intake.clone(), intake];
        },
        "pipeline_file.input_delivery_duplicate",
        "input.delivery[1]"
    );

    violation_case!(
        rejects_agent_in_both_delivery_and_hidden_from,
        |p| {
            p.input.hidden_from = vec![AgentId::try_new("intake").unwrap()];
        },
        "pipeline_file.input_delivery_hidden",
        "input.delivery[0]"
    );

    violation_case!(
        rejects_unknown_input_hidden_from,
        |p| {
            p.input.hidden_from = vec![AgentId::try_new("ghost").unwrap()];
        },
        "pipeline_file.input_hidden_from_unknown",
        "input.hiddenFrom[0]"
    );

    violation_case!(
        rejects_duplicate_input_hidden_from,
        two_agents,
        |p| {
            let reviewer = AgentId::try_new("reviewer").unwrap();
            p.input.hidden_from = vec![reviewer.clone(), reviewer];
        },
        "pipeline_file.input_hidden_from_duplicate",
        "input.hiddenFrom[1]"
    );

    #[test]
    fn rejects_input_delivery_and_hidden_from_too_many() {
        let mut p = minimal_pipeline();
        let intake = AgentId::try_new("intake").unwrap();
        p.input.delivery = vec![intake; MAX_LIST_ITEMS + 1];
        let violations = p.validate();
        assert_eq!(violations[0].code, "pipeline_file.input_delivery_too_many");
        assert_eq!(violations[0].path, "input.delivery");

        let mut p_hidden = two_agent_pipeline();
        let reviewer = AgentId::try_new("reviewer").unwrap();
        p_hidden.input.hidden_from = vec![reviewer; MAX_LIST_ITEMS + 1];
        let violations = p_hidden.validate();
        assert_eq!(
            violations[0].code,
            "pipeline_file.input_hidden_from_too_many"
        );
        assert_eq!(violations[0].path, "input.hiddenFrom");
    }

    violation_case!(
        rejects_trigger_with_unknown_stage,
        |p| {
            p.input.trigger = PortTrigger::DefaultEvent {
                event: DefaultEvent::StagePassed,
                stage: Some("UnknownStage".to_owned()),
            };
        },
        "pipeline_file.stage_unknown",
        "input.trigger"
    );

    violation_case!(
        rejects_zero_output_exporters,
        |p| {
            p.output = Some(PipelineOutputPort {
                exporters: Vec::new(),
                message: OutputMessageContractV1::default(),
            });
        },
        "pipeline_file.output_exporter_missing",
        "output.exporters"
    );

    violation_case!(
        rejects_two_output_exporters,
        two_agents,
        |p| {
            p.output = Some(PipelineOutputPort {
                exporters: vec![
                    AgentId::try_new("intake").unwrap(),
                    AgentId::try_new("reviewer").unwrap(),
                ],
                message: OutputMessageContractV1::default(),
            });
        },
        "pipeline_file.output_exporter_multiple",
        "output.exporters"
    );

    violation_case!(
        rejects_duplicate_output_exporter_as_multiple,
        |p| {
            let intake = AgentId::try_new("intake").unwrap();
            p.output = Some(PipelineOutputPort {
                exporters: vec![intake.clone(), intake],
                message: OutputMessageContractV1::default(),
            });
        },
        "pipeline_file.output_exporter_multiple",
        "output.exporters"
    );

    #[test]
    fn rejects_output_exporters_too_many_with_multiple_cascade() {
        let mut p = minimal_pipeline();
        let intake = AgentId::try_new("intake").unwrap();
        p.output = Some(PipelineOutputPort {
            exporters: vec![intake; MAX_LIST_ITEMS + 1],
            message: OutputMessageContractV1::default(),
        });
        assert_violations(
            &p,
            &[
                ("pipeline_file.output_exporter_multiple", "output.exporters"),
                (
                    "pipeline_file.output_exporters_too_many",
                    "output.exporters",
                ),
            ],
        );
    }

    violation_case!(
        rejects_unknown_output_exporter,
        |p| {
            p.output = Some(PipelineOutputPort {
                exporters: vec![AgentId::try_new("ghost").unwrap()],
                message: OutputMessageContractV1::default(),
            });
        },
        "pipeline_file.output_exporter_unknown",
        "output.exporters[0]"
    );

    violation_case!(
        rejects_output_fields_too_many,
        |p| {
            p.output = Some(PipelineOutputPort {
                exporters: vec![AgentId::try_new("intake").unwrap()],
                message: OutputMessageContractV1 {
                    fields: (0..=MAX_LIST_ITEMS)
                        .map(|i| OutputFieldV1 {
                            name: format!("field_{i}"),
                            kind: OutputFieldKind::Text,
                            required: false,
                        })
                        .collect(),
                },
            });
        },
        "pipeline_file.output_fields_too_many",
        "output.message.fields"
    );

    violation_case!(
        rejects_empty_output_field_name,
        |p| {
            p.output = Some(PipelineOutputPort {
                exporters: vec![AgentId::try_new("intake").unwrap()],
                message: OutputMessageContractV1 {
                    fields: vec![OutputFieldV1 {
                        name: "   ".to_owned(),
                        kind: OutputFieldKind::Text,
                        required: true,
                    }],
                },
            });
        },
        "pipeline_file.output_field_name_empty",
        "output.message.fields[0].name"
    );

    violation_case!(
        rejects_overlong_output_field_name,
        |p| {
            p.output = Some(PipelineOutputPort {
                exporters: vec![AgentId::try_new("intake").unwrap()],
                message: OutputMessageContractV1 {
                    fields: vec![OutputFieldV1 {
                        name: "f".repeat(MAX_TEXT_BYTES + 1),
                        kind: OutputFieldKind::Text,
                        required: true,
                    }],
                },
            });
        },
        "pipeline_file.text_too_long",
        "output.message.fields[0].name"
    );

    violation_case!(
        rejects_duplicate_output_field_name,
        |p| {
            p.output = Some(PipelineOutputPort {
                exporters: vec![AgentId::try_new("intake").unwrap()],
                message: OutputMessageContractV1 {
                    fields: vec![
                        OutputFieldV1 {
                            name: "summary".to_owned(),
                            kind: OutputFieldKind::Text,
                            required: true,
                        },
                        OutputFieldV1 {
                            name: "summary".to_owned(),
                            kind: OutputFieldKind::Boolean,
                            required: false,
                        },
                    ],
                },
            });
        },
        "pipeline_file.output_field_duplicate",
        "output.message.fields[1].name"
    );

    // --- OutputMessageContractV1::validate_fields (C5) ---

    fn all_kinds_output_contract() -> OutputMessageContractV1 {
        OutputMessageContractV1 {
            fields: vec![
                OutputFieldV1 {
                    name: "summary".to_owned(),
                    kind: OutputFieldKind::Text,
                    required: true,
                },
                OutputFieldV1 {
                    name: "score".to_owned(),
                    kind: OutputFieldKind::Number,
                    required: true,
                },
                OutputFieldV1 {
                    name: "approved".to_owned(),
                    kind: OutputFieldKind::Boolean,
                    required: true,
                },
                OutputFieldV1 {
                    name: "notes".to_owned(),
                    kind: OutputFieldKind::TextList,
                    required: false,
                },
            ],
        }
    }

    fn valid_output_fields() -> BTreeMap<String, Value> {
        let mut fields = BTreeMap::new();
        fields.insert("summary".to_owned(), json!("Ready to merge"));
        fields.insert("score".to_owned(), json!(98.5));
        fields.insert("approved".to_owned(), json!(true));
        fields.insert("notes".to_owned(), json!(["no warnings", "tests green"]));
        fields
    }

    #[test]
    fn output_message_validate_fields_accepts_valid_payload_and_omitted_optional() {
        let contract = all_kinds_output_contract();
        let mut fields = valid_output_fields();
        assert!(contract.validate_fields(&fields).is_empty());

        // Optional field omitted is valid.
        fields.remove("notes");
        assert!(contract.validate_fields(&fields).is_empty());

        // Integer numbers are also accepted for Number.
        fields.insert("score".to_owned(), json!(100));
        assert!(contract.validate_fields(&fields).is_empty());
    }

    #[test]
    fn output_message_validate_fields_rejects_missing_required_and_null_required() {
        let contract = all_kinds_output_contract();
        let mut missing = valid_output_fields();
        missing.remove("summary");
        let violations = contract.validate_fields(&missing);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "pipeline_file.message_field_missing");
        assert_eq!(violations[0].path, "fields.summary");

        let mut null_required = valid_output_fields();
        null_required.insert("summary".to_owned(), Value::Null);
        let violations = contract.validate_fields(&null_required);
        assert_eq!(violations.len(), 1);
        assert_eq!(
            violations[0].code,
            "pipeline_file.message_field_type_mismatch"
        );
        assert_eq!(violations[0].path, "fields.summary");
    }

    #[test]
    fn output_message_validate_fields_rejects_undeclared_extra_field() {
        let contract = all_kinds_output_contract();
        let mut fields = valid_output_fields();
        fields.insert("internalArtifact".to_owned(), json!("leaked"));
        let violations = contract.validate_fields(&fields);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "pipeline_file.message_field_undeclared");
        assert_eq!(violations[0].path, "fields.internalArtifact");
    }

    #[test]
    fn output_message_validate_fields_checks_all_four_kinds_and_text_list_item_index() {
        let contract = all_kinds_output_contract();

        let bad_cases = [
            ("summary", json!(42), "fields.summary"),
            ("score", json!("not-a-number"), "fields.score"),
            ("approved", json!("true"), "fields.approved"),
            ("notes", json!("not-a-list"), "fields.notes"),
            ("notes", json!(["ok", 123, "later"]), "fields.notes[1]"),
        ];
        for (key, bad_value, expected_path) in bad_cases {
            let mut fields = valid_output_fields();
            fields.insert(key.to_owned(), bad_value);
            let violations = contract.validate_fields(&fields);
            assert_eq!(violations.len(), 1, "case {key}: {violations:?}");
            assert_eq!(
                violations[0].code,
                "pipeline_file.message_field_type_mismatch"
            );
            assert_eq!(violations[0].path, expected_path);
        }
    }

    #[test]
    fn n98_size_and_list_ceilings_accept_exact_bound_and_reject_one_over() {
        assert!(check_raw_len(MAX_PIPELINE_FILE_BYTES).is_none());
        let raw_err = check_raw_len(MAX_PIPELINE_FILE_BYTES + 1).unwrap();
        assert_eq!(raw_err.code, "pipeline_file.raw_too_large");

        // Exact 64 KiB text accepted; 64 KiB + 1 byte rejected.
        let mut exact_text = minimal_pipeline();
        exact_text.agents[0].instructions = "a".repeat(MAX_TEXT_BYTES);
        assert!(exact_text.validate().is_empty());

        let mut over_text = minimal_pipeline();
        over_text.agents[0].instructions = "a".repeat(MAX_TEXT_BYTES + 1);
        assert_single_violation(
            &over_text,
            "pipeline_file.instructions_too_long",
            "agents[0].instructions",
        );

        // Exact 256 list items accepted; 257 rejected.
        let mut exact_list = minimal_pipeline();
        exact_list.agents[0].permissions.read_files.folders =
            (0..MAX_LIST_ITEMS).map(|i| format!("dir-{i}")).collect();
        assert!(exact_list.validate().is_empty());

        let mut over_list = minimal_pipeline();
        over_list.agents[0].permissions.read_files.folders =
            (0..=MAX_LIST_ITEMS).map(|i| format!("dir-{i}")).collect();
        assert_single_violation(
            &over_list,
            "pipeline_file.list_too_large",
            "agents[0].permissions.readFiles.folders",
        );
    }

    #[test]
    fn unknown_fields_are_rejected_in_every_pipeline_file_struct() {
        assert!(
            serde_json::from_value::<ArtifactTypeV1>(json!({
                "name": "plan",
                "format": "json",
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<PathScopeV1>(json!({ "folders": [], "extra": true })).is_err()
        );
        assert!(
            serde_json::from_value::<AllowedCommandV1>(json!({
                "executable": "cargo",
                "extra": true
            }))
            .is_err()
        );
        assert!(serde_json::from_value::<AgentPermissionsV1>(json!({ "commit": true })).is_err());
        assert!(
            serde_json::from_value::<AgentLimitsV1>(json!({ "maxTurns": 5, "extra": true }))
                .is_err()
        );
        assert!(
            serde_json::from_value::<AgentLinkV1>(json!({
                "from": "a",
                "to": "b",
                "kind": "forward",
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<PortTrigger>(json!({
                "kind": "manual",
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<PipelineInputPort>(json!({
                "delivery": ["intake"],
                "trigger": { "kind": "manual" },
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<OutputFieldV1>(json!({
                "name": "summary",
                "kind": "text",
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<OutputMessageContractV1>(json!({
                "fields": [],
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<PipelineOutputPort>(json!({
                "exporters": ["exporter"],
                "message": { "fields": [] },
                "extra": true
            }))
            .is_err()
        );

        let mut agent_json = serde_json::to_value(&minimal_pipeline().agents[0]).unwrap();
        agent_json
            .as_object_mut()
            .unwrap()
            .insert("x".to_owned(), json!(120));
        assert!(serde_json::from_value::<AgentBlockV1>(agent_json).is_err());

        let mut root_json = serde_json::to_value(minimal_pipeline()).unwrap();
        root_json
            .as_object_mut()
            .unwrap()
            .insert("layout".to_owned(), json!({}));
        assert!(serde_json::from_value::<PipelineFileV1>(root_json).is_err());
    }

    #[test]
    fn n231_implementacao_ports_scenario_is_valid() {
        let stages = [
            ("intake", "Intake"),
            ("specification", "Specification"),
            ("contract", "Contract"),
            ("code", "Code"),
            ("test", "Test"),
            ("integrator", "Integrator"),
        ];
        let agents: Vec<AgentBlockV1> = stages
            .iter()
            .map(|(id, label)| AgentBlockV1 {
                id: AgentId::try_new(*id).unwrap(),
                display_name: Some((*label).to_owned()),
                instructions: format!("Run the {label} stage."),
                agent: cli_agent(),
                permissions: AgentPermissionsV1::default(),
                limits: AgentLimitsV1::default(),
                loop_config: None,
                fallback: AgentFallbackConfigV1::default(),
                produces_summary: false,
                allow_cli_subagents: false,
                checkpoint: None,
                calls: Vec::new(),
            })
            .collect();

        let links: Vec<AgentLinkV1> = stages
            .windows(2)
            .map(|pair| AgentLinkV1 {
                from: AgentId::try_new(pair[0].0).unwrap(),
                to: AgentId::try_new(pair[1].0).unwrap(),
                kind: LinkKind::Forward,
                artifact: None,
            })
            .collect();

        let implementacao = PipelineFileV1 {
            schema_version: PIPELINE_FILE_SCHEMA_VERSION,
            name: "Implementação".to_owned(),
            description: Some("Default implementation pipeline ports (N231).".to_owned()),
            retrigger: RetriggerPolicy::Queue,
            always_foreground: false,
            may_exceed_quota: false,
            silent: false,
            max_tokens_per_execution: None,
            artifact_types: Vec::new(),
            agents,
            links,
            input: PipelineInputPort {
                delivery: vec![AgentId::try_new("intake").unwrap()],
                hidden_from: Vec::new(),
                trigger: PortTrigger::AppAction {
                    action: AppActionKind::Pulsation,
                },
                inputs: Vec::new(),
            },
            output: Some(PipelineOutputPort {
                exporters: vec![AgentId::try_new("integrator").unwrap()],
                message: OutputMessageContractV1 {
                    fields: vec![
                        OutputFieldV1 {
                            name: "summary".to_owned(),
                            kind: OutputFieldKind::Text,
                            required: true,
                        },
                        OutputFieldV1 {
                            name: "changedFiles".to_owned(),
                            kind: OutputFieldKind::TextList,
                            required: true,
                        },
                    ],
                },
            }),
            actions: Vec::new(),
            max_hops: None,
        };
        assert!(
            implementacao.validate().is_empty(),
            "N231 scenario violations: {:?}",
            implementacao.validate()
        );

        let mut stage_trigger = minimal_pipeline();
        stage_trigger.input.trigger = PortTrigger::DefaultEvent {
            event: DefaultEvent::StagePassed,
            stage: Some("Code".to_owned()),
        };
        assert!(stage_trigger.validate().is_empty());

        let mut domain_trigger = minimal_pipeline();
        domain_trigger.input.trigger = PortTrigger::DomainEvent {
            event: DomainEvent::CheckpointReady,
            stage: Some("Test".to_owned()),
        };
        assert!(domain_trigger.validate().is_empty());
    }

    #[test]
    fn always_foreground_is_additive_and_legacy_files_round_trip_identically() {
        // Legacy JSON produced before 2A (no `alwaysForeground` key).
        let base = minimal_pipeline();
        let encoded_without_flag = serde_json::to_string(&base).unwrap();
        assert!(
            !encoded_without_flag.contains("alwaysForeground"),
            "default false must be omitted to keep existing files byte-identical: {encoded_without_flag}"
        );
        let decoded_legacy: PipelineFileV1 = serde_json::from_str(&encoded_without_flag).unwrap();
        assert!(!decoded_legacy.always_foreground);
        assert_eq!(
            serde_json::to_string(&decoded_legacy).unwrap(),
            encoded_without_flag
        );
        assert!(decoded_legacy.validate().is_empty());

        // Additive opt-in: `alwaysForeground: true` serializes, parses, and validates cleanly.
        let mut foreground = minimal_pipeline();
        foreground.always_foreground = true;
        let encoded_with_flag = serde_json::to_string(&foreground).unwrap();
        assert!(encoded_with_flag.contains(r#""alwaysForeground":true"#));
        let decoded_foreground: PipelineFileV1 = serde_json::from_str(&encoded_with_flag).unwrap();
        assert!(decoded_foreground.always_foreground);
        assert_eq!(decoded_foreground, foreground);
        assert!(decoded_foreground.validate().is_empty());

        // Explicit `alwaysForeground: false` in input deserializes cleanly and normalizes away.
        let mut explicit_false_value: serde_json::Value =
            serde_json::from_str(&encoded_without_flag).unwrap();
        explicit_false_value["alwaysForeground"] = serde_json::Value::Bool(false);
        let decoded_false: PipelineFileV1 = serde_json::from_value(explicit_false_value).unwrap();
        assert!(!decoded_false.always_foreground);
        assert_eq!(
            serde_json::to_string(&decoded_false).unwrap(),
            encoded_without_flag
        );
    }

    #[test]
    fn may_exceed_quota_and_fallback_are_additive_and_reject_accounts_or_bad_reserves() {
        let base = minimal_pipeline();
        let legacy_json = serde_json::to_string(&base).unwrap();
        assert!(!legacy_json.contains("mayExceedQuota"));
        assert!(!legacy_json.contains("fallback"));
        let decoded_legacy: PipelineFileV1 = serde_json::from_str(&legacy_json).unwrap();
        assert!(!decoded_legacy.may_exceed_quota);
        assert!(decoded_legacy.agents[0].fallback.is_default());
        assert_eq!(serde_json::to_string(&decoded_legacy).unwrap(), legacy_json);

        let mut updated = minimal_pipeline();
        updated.may_exceed_quota = true;
        updated.agents[0].fallback = AgentFallbackConfigV1 {
            enabled: true,
            reserves: vec![AgentFallbackReserveV1 {
                backend: "codex".to_owned(),
                model: "gpt-5.4".to_owned(),
            }],
        };
        assert!(updated.validate().is_empty());
        let encoded = serde_json::to_string(&updated).unwrap();
        assert!(encoded.contains(r#""mayExceedQuota":true"#));
        assert!(encoded.contains(r#""fallback":{"enabled":true"#));
        let round_trip: PipelineFileV1 = serde_json::from_str(&encoded).unwrap();
        assert_eq!(round_trip, updated);

        // Accounts must NEVER be accepted inside repository-resident reserve definitions (N49, N107).
        let with_account = encoded.replace(
            r#""model":"gpt-5.4""#,
            r#""model":"gpt-5.4","account":"work""#,
        );
        assert!(
            serde_json::from_str::<PipelineFileV1>(&with_account).is_err(),
            "deny_unknown_fields must reject `account` inside pipeline fallback reserve"
        );

        // Invalid backend or empty model produces explicit validation violations.
        let mut bad = updated;
        bad.agents[0].fallback.reserves = vec![AgentFallbackReserveV1 {
            backend: "unknown-cli".to_owned(),
            model: "   ".to_owned(),
        }];
        let violations = bad.validate();
        let codes: Vec<&str> = violations.iter().map(|v| v.code.as_str()).collect();
        assert!(codes.contains(&"pipeline_file.fallback_backend_unknown"));
        assert!(codes.contains(&"pipeline_file.fallback_model_empty"));
    }

    #[test]
    fn produces_summary_and_allow_cli_subagents_are_additive_and_omitted_when_false() {
        let base = minimal_pipeline();
        let json = serde_json::to_string(&base).unwrap();
        assert!(!json.contains("producesSummary"));
        assert!(!json.contains("allowCliSubagents"));
        let decoded: PipelineFileV1 = serde_json::from_str(&json).unwrap();
        assert!(!decoded.agents[0].produces_summary);
        assert!(!decoded.agents[0].allow_cli_subagents);

        let mut updated = base.clone();
        updated.agents[0].produces_summary = true;
        updated.agents[0].allow_cli_subagents = true;
        assert!(updated.validate().is_empty());
        let roundtrip: PipelineFileV1 =
            serde_json::from_str(&serde_json::to_string(&updated).unwrap()).unwrap();
        assert!(roundtrip.agents[0].produces_summary);
        assert!(roundtrip.agents[0].allow_cli_subagents);
    }
}
