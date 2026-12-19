//! Shared domain values and pure contracts for the host, pipelines, and terminal subsystem.
//!
//! This crate contains no persistence, process execution or authorization logic.

pub mod app_actions;
pub mod app_commands;
pub mod architecture;
pub mod component_tree;
pub mod custom_pipeline;
pub mod env;
pub mod exchange;
pub mod external_changes;
pub mod forge;
pub mod git_tool;
pub mod identity;
pub mod line_diff;
pub mod llm;
pub mod loop_contract;
pub mod pipeline_file;
pub mod redaction;
pub mod stage_verifier;
pub mod stages;
pub mod timeout;
pub mod usage;
pub mod validation;

pub use self::{
    app_commands::CommandId,
    identity::{AgentId, AgentRunId, PipelineExecutionId, PipelineId},
    validation::ContractViolation,
};
pub use env::{env_flag_with_legacy, var_os_with_legacy, var_with_legacy};
pub use llm::{AgentExecutionTarget, AgentRole, ResponseFormat, UnitContextScope, UnitDispatch};
pub use stages::{PulsationStage, STAGES, canonical_stage, parse_stage, stage_role};
pub use timeout::{AgentTimeoutPolicy, CliTimeoutBudget, TimeoutReason};
pub use usage::{TokenCounts, UsageContext, UsageMeasurement, UsageTransport};
