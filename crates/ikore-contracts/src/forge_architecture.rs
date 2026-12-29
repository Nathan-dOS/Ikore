//! Read-only architectural context, host fit and developer-authorized ruptures.
use crate::architecture::{ArchitectureRuleV1, DeclaredDependencyV1, FitUnitV1};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArchitectureBaseV1 {
    A,
    B,
    C,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureContextV1 {
    pub schema_version: u32,
    pub base: ArchitectureBaseV1,
    pub portrait_revision: Option<String>,
    pub summary: String,
    pub parts: Vec<String>,
    /// Part and region names selected by the host at Prepare. Never persisted for C.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub selected_units: Vec<String>,
    pub rules: Vec<ArchitectureRuleV1>,
    pub stars: Vec<String>,
    pub gaps: Vec<String>,
    pub light_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitMarkV1 {
    Fits,
    Extends,
    Breaks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskFitV1 {
    pub task_id: String,
    pub mark: FitMarkV1,
    pub modules: Vec<FitUnitV1>,
    pub dependencies: Vec<DeclaredDependencyV1>,
    pub touched_rules: Vec<String>,
    pub broken_rules: Vec<String>,
    pub to_check: Vec<String>,
    pub gaps: Vec<String>,
    pub comparison: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlacementOptionV1 {
    pub label: String,
    pub consequence: String,
    pub recommended: bool,
    pub touched_modules: Vec<FitUnitV1>,
    #[serde(default)]
    pub new_dependencies: Vec<DeclaredDependencyV1>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuptureEntryV1 {
    Conversation,
    Plan,
    Assessment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuptureReachV1 {
    pub modules: Vec<String>,
    pub files: Vec<String>,
    pub features: Vec<String>,
    pub gaps: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuptureComparisonV1 {
    pub current_cost: String,
    pub current_risk: String,
    pub alternative_cost: String,
    pub alternative_risk: String,
    pub recommendation: String,
    pub rationale: String,
    pub decision_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuptureAnalysisV1 {
    pub rule_id: String,
    pub entry: RuptureEntryV1,
    pub evidence: String,
    pub reach: RuptureReachV1,
    pub plan_version: u32,
    pub state: String,
    pub alternative_version: Option<u32>,
    #[serde(default)]
    pub alternative_reach: Option<RuptureReachV1>,
    pub alternative: Option<super::FeaturePlanV1>,
    pub agent_checked: bool,
    pub comparison: Option<RuptureComparisonV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchitectureViewV1 {
    pub context: ArchitectureContextV1,
    pub base_line: String,
    pub fit_line: String,
    pub fits: Vec<TaskFitV1>,
    pub warning: Option<String>,
    pub offer_load: bool,
    pub load_requested: Option<bool>,
    pub ruptures: Vec<RuptureAnalysisV1>,
    pub stronger_model: Option<String>,
    pub suggested_expiry: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RequestedBreakV1 {
    pub rule_id: String,
    pub developer_input: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuptureDecisionV1 {
    ChangeRule {
        replacement: ArchitectureRuleV1,
    },
    Exception {
        paths: Vec<String>,
    },
    TemporaryException {
        paths: Vec<String>,
        #[serde(default)]
        until: String,
        #[serde(default)]
        condition: Option<String>,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApproveRuptureV1 {
    pub assessment_version: u32,
    pub rule_id: String,
    pub decision: RuptureDecisionV1,
    pub reason: String,
    /// The words that go to Sky, when the developer adjusted the ones of the comparison.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_text: Option<String>,
    pub break_now: bool,
    #[serde(default)]
    pub link_larger_migration: bool,
    #[serde(default)]
    pub migration: Vec<super::PlanTaskV1>,
}
