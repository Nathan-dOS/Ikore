//! Unified runtime policy resolution per (pipeline, agent) (`N153`, `F28-Q26`).
//!
//! Pipeline files only become the live execution source in Sublayer `3A`. Until then,
//! admission (`2A`), quota/fallback (`2B`), and permissions/subagents/summary (`2C`) all read
//! their per-pipeline and per-agent flags through this single resolver.

use ikore_contracts::pipeline_file::{AgentFallbackConfigV1, PipelineFileV1};
use serde::{Deserialize, Serialize};

/// Origin of a queued or running unit of work (`N78`, `N153`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobOrigin {
    #[default]
    Developer,
    Background,
}

impl JobOrigin {
    pub const fn as_db_value(self) -> &'static str {
        match self {
            Self::Developer => "developer",
            Self::Background => "background",
        }
    }

    pub fn parse_db_value(value: &str) -> Option<Self> {
        match value {
            "developer" => Some(Self::Developer),
            "background" => Some(Self::Background),
            _ => None,
        }
    }
}

/// Resolved runtime policy for one `(pipeline, agent)` execution (`F28-Q26`).
///
/// Extended additively by `2B` (`may_exceed_quota`, `fallback`) and `2C`
/// (`produces_summary`, `allow_cli_subagents`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AgentRuntimePolicy {
    /// When true, executions stay in foreground priority and bypass background
    /// `BelowNormal` / `EcoQoS` / CPU cap throttling (`N153`).
    pub always_foreground: bool,
    /// When true, executions may start even when the selected account has reached the
    /// configured account quota cap (`N106`, `I26`).
    pub may_exceed_quota: bool,
    /// Optional automatic quota fallback reserves for this agent (`N108`, `I28`).
    pub fallback: AgentFallbackConfigV1,
    /// When true, this agent produces a typed 1-line summary artifact (`N114`, `I34`).
    pub produces_summary: bool,
    /// When true, native CLI subagents are permitted with full logging & canvas marking (`N115`, `I35`).
    pub allow_cli_subagents: bool,
}

/// Resolves the effective [`AgentRuntimePolicy`] for a `(pipeline, agent)` pair.
///
/// For the default pipeline (`pipeline_file` is `None`), returns the app defaults (all opt-ins off).
/// For custom pipelines (`pipeline_file` is `Some`), reads directly from the validated contract
/// (wired end-to-end by `3A`).
#[must_use]
pub fn resolve_agent_runtime_policy(
    pipeline_file: Option<&PipelineFileV1>,
    agent_id: &str,
) -> AgentRuntimePolicy {
    match pipeline_file {
        Some(file) => {
            let agent = file
                .agents
                .iter()
                .find(|agent| agent.id.as_str() == agent_id);
            AgentRuntimePolicy {
                always_foreground: file.always_foreground,
                may_exceed_quota: file.may_exceed_quota,
                fallback: agent.map(|a| a.fallback.clone()).unwrap_or_default(),
                produces_summary: agent.is_some_and(|a| a.produces_summary),
                allow_cli_subagents: agent.is_some_and(|a| a.allow_cli_subagents),
            }
        }
        None => AgentRuntimePolicy::default(),
    }
}

/// Returns true when work qualifies as background under `N153`:
/// not triggered by the developer, not currently viewed by the developer, and not marked
/// `alwaysForeground`.
#[must_use]
pub fn is_background_work(
    origin: JobOrigin,
    policy: &AgentRuntimePolicy,
    is_viewing: bool,
) -> bool {
    origin == JobOrigin::Background && !is_viewing && !policy.always_foreground
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_classification_respects_origin_viewing_and_always_foreground() {
        let default_policy = resolve_agent_runtime_policy(None, "code");
        assert!(!default_policy.always_foreground);
        assert!(!default_policy.may_exceed_quota);
        assert!(default_policy.fallback.is_default());
        assert!(!default_policy.produces_summary);
        assert!(!default_policy.allow_cli_subagents);
        assert!(is_background_work(
            JobOrigin::Background,
            &default_policy,
            false
        ));
        assert!(!is_background_work(
            JobOrigin::Background,
            &default_policy,
            true
        ));
        assert!(!is_background_work(
            JobOrigin::Developer,
            &default_policy,
            false
        ));

        let foreground_policy = AgentRuntimePolicy {
            always_foreground: true,
            ..AgentRuntimePolicy::default()
        };
        assert!(!is_background_work(
            JobOrigin::Background,
            &foreground_policy,
            false
        ));
    }
}
