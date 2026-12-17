//! Return-loop contracts for agent self-correction rounds.
//!
//! Implements the pure loop contracts for `N213`–`N220`:
//! - `N213`, `N219`: host-controlled return loop with per-block `LoopSessionMode`
//!   selection in custom pipelines (default-pipeline resume policy and CLI resume
//!   capability detection remain host concerns in Sublayer `3B`).
//! - `N214`: three loop triggers (`HostCheckFailed`, `InvalidArtifact`,
//!   `ReviewerRejected`), with the first two enabled by default.
//! - `N215`: structured `LoopFailureDigestV1` bounded by a caller-supplied `max_lines`
//!   limit (the concrete line budget is decided in Sublayer `3B`).
//! - `N216`: `ProtectedCheckFilesV1` protecting verification files during rounds unless
//!   the task itself is writing those tests.
//! - `N217`, `N218`: default 2 automatic rounds, configurable up to 3, and explicit
//!   exhaustion actions (`MoreRound`, `EditAndApprove`, `Stop`).
//! - `N220`: per-round state referencing `AgentRunRef`.

use serde::{Deserialize, Serialize};

use crate::identity::AgentRunRef;
use crate::validation::{
    ContractViolation, MAX_LIST_ITEMS, MAX_TEXT_BYTES, RelativePathProblem, join_path,
    relative_path_problems,
};

/// Default number of automatic return rounds after the initial attempt (`N217`).
pub const DEFAULT_LOOP_AUTO_ROUNDS: u8 = 2;

/// Maximum configurable automatic return rounds (`N217`).
pub const MAX_LOOP_AUTO_ROUNDS: u8 = 3;

/// Event that triggered a return loop round (`N214`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopTrigger {
    HostCheckFailed,
    InvalidArtifact,
    ReviewerRejected,
}

/// Session strategy for return rounds on a custom pipeline block (`N213`, `N219`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopSessionMode {
    SameSession,
    NewSession,
}

/// Developer actions offered when automatic loop rounds are exhausted (`N218`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopExhaustedAction {
    MoreRound,
    EditAndApprove,
    Stop,
}

const fn default_true() -> bool {
    true
}

const fn default_loop_auto_rounds() -> u8 {
    DEFAULT_LOOP_AUTO_ROUNDS
}

/// Enabled triggers for an agent's return loop (`N214`).
///
/// Defaults to `host_check_failed = true`, `invalid_artifact = true`, and
/// `reviewer_rejected = false`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoopTriggersV1 {
    #[serde(default = "default_true")]
    pub host_check_failed: bool,
    #[serde(default = "default_true")]
    pub invalid_artifact: bool,
    #[serde(default)]
    pub reviewer_rejected: bool,
}

impl Default for LoopTriggersV1 {
    fn default() -> Self {
        Self {
            host_check_failed: true,
            invalid_artifact: true,
            reviewer_rejected: false,
        }
    }
}

impl LoopTriggersV1 {
    /// Returns `true` when at least one return trigger is enabled.
    pub const fn any_enabled(&self) -> bool {
        self.host_check_failed || self.invalid_artifact || self.reviewer_rejected
    }
}

/// Verification files protected from writes during return rounds (`N216`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProtectedCheckFilesV1 {
    #[serde(default)]
    pub patterns: Vec<String>,
    #[serde(default)]
    pub lifted_when_task_writes_tests: bool,
}

/// Per-block return loop configuration (`N213`–`N219`).
///
/// Default-pipeline session-resume heuristics and per-CLI resume fallback (`N219`)
/// are owned by the host (`3B`); this contract stores only the block's choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoopConfigV1 {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub triggers: LoopTriggersV1,
    pub session_mode: LoopSessionMode,
    #[serde(default = "default_loop_auto_rounds")]
    pub max_auto_rounds: u8,
    #[serde(default)]
    pub protected_files: ProtectedCheckFilesV1,
    /// Commands the host runs after each delivery when `triggers.hostCheckFailed` is on: a
    /// failing one sends the agent back with its failure (`N214`, `F28-Q54`). Each is approved
    /// like any repository command (`N100`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<crate::pipeline_file::AllowedCommandV1>,
}

impl LoopConfigV1 {
    /// Validates loop bounds, active triggers, and protected file patterns.
    pub fn validate(&self, path: &str) -> Vec<ContractViolation> {
        let mut violations = Vec::new();
        if self.enabled {
            if !(1..=MAX_LOOP_AUTO_ROUNDS).contains(&self.max_auto_rounds) {
                violations.push(ContractViolation::new(
                    "loop_contract.max_auto_rounds_out_of_range",
                    join_path(path, "maxAutoRounds"),
                    format!(
                        "Automatic loop rounds must be between 1 and {MAX_LOOP_AUTO_ROUNDS} when enabled."
                    ),
                ));
            }
            if !self.triggers.any_enabled() {
                violations.push(ContractViolation::new(
                    "loop_contract.triggers_empty",
                    join_path(path, "triggers"),
                    "An enabled return loop requires at least one active trigger.",
                ));
            }
        }
        let patterns_path = join_path(path, "protectedFiles.patterns");
        if self.protected_files.patterns.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "loop_contract.protected_patterns_too_many",
                patterns_path.clone(),
                format!("Protected file patterns cannot exceed {MAX_LIST_ITEMS} items."),
            ));
        }
        for (index, pattern) in self.protected_files.patterns.iter().enumerate() {
            let item_path = format!("{patterns_path}[{index}]");
            if pattern.len() > MAX_TEXT_BYTES {
                violations.push(ContractViolation::new(
                    "loop_contract.protected_pattern_too_long",
                    item_path.clone(),
                    format!("Protected file pattern cannot exceed {MAX_TEXT_BYTES} bytes."),
                ));
            }
            for problem in relative_path_problems(pattern) {
                match problem {
                    RelativePathProblem::Empty => violations.push(ContractViolation::new(
                        "loop_contract.protected_pattern_empty",
                        item_path.clone(),
                        "Protected file pattern must not be empty.",
                    )),
                    RelativePathProblem::Traversal => violations.push(ContractViolation::new(
                        "loop_contract.protected_pattern_traversal",
                        item_path.clone(),
                        "Protected file pattern must not contain `..` traversal segments.",
                    )),
                    RelativePathProblem::Absolute => violations.push(ContractViolation::new(
                        "loop_contract.protected_pattern_absolute",
                        item_path.clone(),
                        "Protected file pattern must be repository-relative.",
                    )),
                    RelativePathProblem::ControlChar => violations.push(ContractViolation::new(
                        "loop_contract.protected_pattern_control_char",
                        item_path.clone(),
                        "Protected file pattern must not contain control characters.",
                    )),
                    RelativePathProblem::Whitespace => {}
                }
            }
        }
        violations
    }
}

/// Summary of one failed host check or test (`N215`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FailedCheckV1 {
    pub name: String,
    pub message: String,
}

/// Difference between an expected artifact type and what the agent returned (`N215`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactTypeDiffV1 {
    pub expected: String,
    pub found: String,
}

/// Bounded structured failure excerpt sent back to the agent on a return round (`N215`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoopFailureDigestV1 {
    pub trigger: LoopTrigger,
    #[serde(default)]
    pub failed_tests: Vec<FailedCheckV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_type_diff: Option<ArtifactTypeDiffV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_opinion: Option<String>,
    #[serde(default)]
    pub truncated: bool,
}

impl LoopFailureDigestV1 {
    /// Counts the total lines carried across all populated fields of this digest.
    pub fn line_count(&self) -> usize {
        let tests_lines: usize = self
            .failed_tests
            .iter()
            .map(|check| check.name.lines().count().max(1) + check.message.lines().count())
            .sum();
        let build_lines = self
            .build_error
            .as_deref()
            .map_or(0, |text| text.lines().count());
        let diff_lines = self.artifact_type_diff.as_ref().map_or(0, |diff| {
            diff.expected.lines().count() + diff.found.lines().count()
        });
        let reviewer_lines = self
            .reviewer_opinion
            .as_deref()
            .map_or(0, |text| text.lines().count());
        tests_lines + build_lines + diff_lines + reviewer_lines
    }

    /// Validates trigger-to-payload coherence, size limits, and the caller-provided `max_lines` bound (`N215`).
    pub fn validate(&self, max_lines: usize) -> Vec<ContractViolation> {
        let mut violations = Vec::new();
        let has_build_error = self
            .build_error
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
        let has_reviewer_opinion = self
            .reviewer_opinion
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());

        match self.trigger {
            LoopTrigger::HostCheckFailed => {
                if self.failed_tests.is_empty() && !has_build_error {
                    violations.push(ContractViolation::new(
                        "loop_contract.digest_missing_host_failure",
                        "failedTests",
                        "A `host_check_failed` digest requires at least one failed test or a build error.",
                    ));
                }
                if self.artifact_type_diff.is_some() {
                    violations.push(ContractViolation::new(
                        "loop_contract.digest_trigger_mismatch",
                        "artifactTypeDiff",
                        "A `host_check_failed` digest must not carry `artifactTypeDiff`.",
                    ));
                }
                if self.reviewer_opinion.is_some() {
                    violations.push(ContractViolation::new(
                        "loop_contract.digest_trigger_mismatch",
                        "reviewerOpinion",
                        "A `host_check_failed` digest must not carry `reviewerOpinion`.",
                    ));
                }
            }
            LoopTrigger::InvalidArtifact => {
                match &self.artifact_type_diff {
                    None => violations.push(ContractViolation::new(
                        "loop_contract.digest_missing_artifact_diff",
                        "artifactTypeDiff",
                        "An `invalid_artifact` digest requires `artifactTypeDiff`.",
                    )),
                    Some(diff) => {
                        if diff.expected.trim().is_empty() {
                            violations.push(ContractViolation::new(
                                "loop_contract.digest_artifact_diff_empty",
                                "artifactTypeDiff.expected",
                                "Artifact diff `expected` description must not be empty.",
                            ));
                        }
                        if diff.found.trim().is_empty() {
                            violations.push(ContractViolation::new(
                                "loop_contract.digest_artifact_diff_empty",
                                "artifactTypeDiff.found",
                                "Artifact diff `found` description must not be empty.",
                            ));
                        }
                    }
                }
                if !self.failed_tests.is_empty() {
                    violations.push(ContractViolation::new(
                        "loop_contract.digest_trigger_mismatch",
                        "failedTests",
                        "An `invalid_artifact` digest must not carry `failedTests`.",
                    ));
                }
                if self.build_error.is_some() {
                    violations.push(ContractViolation::new(
                        "loop_contract.digest_trigger_mismatch",
                        "buildError",
                        "An `invalid_artifact` digest must not carry `buildError`.",
                    ));
                }
                if self.reviewer_opinion.is_some() {
                    violations.push(ContractViolation::new(
                        "loop_contract.digest_trigger_mismatch",
                        "reviewerOpinion",
                        "An `invalid_artifact` digest must not carry `reviewerOpinion`.",
                    ));
                }
            }
            LoopTrigger::ReviewerRejected => {
                if !has_reviewer_opinion {
                    violations.push(ContractViolation::new(
                        "loop_contract.digest_missing_reviewer_opinion",
                        "reviewerOpinion",
                        "A `reviewer_rejected` digest requires a non-empty `reviewerOpinion`.",
                    ));
                }
                if !self.failed_tests.is_empty() {
                    violations.push(ContractViolation::new(
                        "loop_contract.digest_trigger_mismatch",
                        "failedTests",
                        "A `reviewer_rejected` digest must not carry `failedTests`.",
                    ));
                }
                if self.build_error.is_some() {
                    violations.push(ContractViolation::new(
                        "loop_contract.digest_trigger_mismatch",
                        "buildError",
                        "A `reviewer_rejected` digest must not carry `buildError`.",
                    ));
                }
                if self.artifact_type_diff.is_some() {
                    violations.push(ContractViolation::new(
                        "loop_contract.digest_trigger_mismatch",
                        "artifactTypeDiff",
                        "A `reviewer_rejected` digest must not carry `artifactTypeDiff`.",
                    ));
                }
            }
        }

        if self.failed_tests.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "loop_contract.failed_tests_too_many",
                "failedTests",
                format!("Failed checks list cannot exceed {MAX_LIST_ITEMS} items."),
            ));
        }
        for (index, check) in self.failed_tests.iter().enumerate() {
            if check.name.trim().is_empty() {
                violations.push(ContractViolation::new(
                    "loop_contract.failed_test_name_empty",
                    format!("failedTests[{index}].name"),
                    "Failed check name must not be empty.",
                ));
            }
            if check.name.len() > MAX_TEXT_BYTES {
                violations.push(ContractViolation::new(
                    "loop_contract.text_too_long",
                    format!("failedTests[{index}].name"),
                    format!("Failed check name cannot exceed {MAX_TEXT_BYTES} bytes."),
                ));
            }
            if check.message.len() > MAX_TEXT_BYTES {
                violations.push(ContractViolation::new(
                    "loop_contract.text_too_long",
                    format!("failedTests[{index}].message"),
                    format!("Failed check message cannot exceed {MAX_TEXT_BYTES} bytes."),
                ));
            }
        }
        if let Some(build_error) = &self.build_error
            && build_error.len() > MAX_TEXT_BYTES
        {
            violations.push(ContractViolation::new(
                "loop_contract.text_too_long",
                "buildError",
                format!("Build error cannot exceed {MAX_TEXT_BYTES} bytes."),
            ));
        }
        if let Some(diff) = &self.artifact_type_diff {
            if diff.expected.len() > MAX_TEXT_BYTES {
                violations.push(ContractViolation::new(
                    "loop_contract.text_too_long",
                    "artifactTypeDiff.expected",
                    format!("Artifact diff `expected` cannot exceed {MAX_TEXT_BYTES} bytes."),
                ));
            }
            if diff.found.len() > MAX_TEXT_BYTES {
                violations.push(ContractViolation::new(
                    "loop_contract.text_too_long",
                    "artifactTypeDiff.found",
                    format!("Artifact diff `found` cannot exceed {MAX_TEXT_BYTES} bytes."),
                ));
            }
        }
        if let Some(opinion) = &self.reviewer_opinion
            && opinion.len() > MAX_TEXT_BYTES
        {
            violations.push(ContractViolation::new(
                "loop_contract.text_too_long",
                "reviewerOpinion",
                format!("Reviewer opinion cannot exceed {MAX_TEXT_BYTES} bytes."),
            ));
        }

        if max_lines == 0 {
            violations.push(ContractViolation::new(
                "loop_contract.digest_max_lines_zero",
                "",
                "Digest `max_lines` budget must be at least 1.",
            ));
        } else if self.line_count() > max_lines {
            violations.push(ContractViolation::new(
                "loop_contract.digest_exceeds_max_lines",
                "",
                format!(
                    "Failure digest has {} lines, exceeding the limit of {max_lines} lines.",
                    self.line_count()
                ),
            ));
        }

        violations
    }
}

/// Runtime snapshot of one attempt or return round of an agent (`N217`, `N218`, `N220`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoopRoundStateV1 {
    pub run: AgentRunRef,
    /// `None` on the initial attempt; `Some` on return rounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<LoopTrigger>,
    pub session_mode: LoopSessionMode,
    #[serde(default)]
    pub auto_rounds_used: u8,
    #[serde(default)]
    pub manual_rounds_used: u32,
}

impl LoopRoundStateV1 {
    /// Returns `true` when no further automatic return rounds are permitted under `config` (`N217`, `N218`).
    ///
    /// A disabled loop (`config.enabled == false`) is always treated as exhausted because
    /// zero automatic return rounds are permitted.
    pub fn auto_rounds_exhausted(&self, config: &LoopConfigV1) -> bool {
        !config.enabled || self.auto_rounds_used >= config.max_auto_rounds
    }

    /// Validates the embedded `AgentRunRef`, initial-attempt round counts, and automatic
    /// round ceiling (`N217`, `N220`).
    pub fn validate(&self, path: &str) -> Vec<ContractViolation> {
        let mut violations = self.run.validate(&join_path(path, "run"));
        if self.trigger.is_none() && (self.auto_rounds_used > 0 || self.manual_rounds_used > 0) {
            violations.push(ContractViolation::new(
                "loop_contract.round_initial_with_rounds",
                join_path(path, "trigger"),
                "Initial attempt (`trigger = None`) cannot record used automatic or manual return rounds.",
            ));
        }
        if self.auto_rounds_used > MAX_LOOP_AUTO_ROUNDS {
            violations.push(ContractViolation::new(
                "loop_contract.auto_rounds_over_max",
                join_path(path, "autoRoundsUsed"),
                format!(
                    "`autoRoundsUsed` ({}) cannot exceed `MAX_LOOP_AUTO_ROUNDS` ({MAX_LOOP_AUTO_ROUNDS}).",
                    self.auto_rounds_used
                ),
            ));
        }
        violations
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Contract unit tests assert exact serialization and validation rules."
)]
mod tests {
    use serde_json::json;

    use crate::identity::{AgentId, AgentRunId, AgentRunRef, PipelineExecutionId};
    use crate::validation::{MAX_LIST_ITEMS, MAX_TEXT_BYTES};

    use super::{
        ArtifactTypeDiffV1, DEFAULT_LOOP_AUTO_ROUNDS, FailedCheckV1, LoopConfigV1,
        LoopExhaustedAction, LoopFailureDigestV1, LoopRoundStateV1, LoopSessionMode, LoopTrigger,
        LoopTriggersV1, MAX_LOOP_AUTO_ROUNDS, ProtectedCheckFilesV1,
    };

    fn sample_run_ref() -> AgentRunRef {
        AgentRunRef {
            execution_id: PipelineExecutionId::try_new("exec-1").unwrap(),
            agent_id: AgentId::try_new("code").unwrap(),
            run_id: AgentRunId::try_new("run-2").unwrap(),
            run_index: 2,
            runs_max: Some(3),
        }
    }

    fn sample_loop_config(max_auto_rounds: u8) -> LoopConfigV1 {
        LoopConfigV1 {
            enabled: true,
            triggers: LoopTriggersV1::default(),
            session_mode: LoopSessionMode::SameSession,
            max_auto_rounds,
            protected_files: ProtectedCheckFilesV1 {
                patterns: vec!["tests/**".to_owned()],
                lifted_when_task_writes_tests: false,
            },
            checks: Vec::new(),
        }
    }

    #[test]
    fn default_triggers_enable_host_check_and_invalid_artifact_only() {
        let triggers = LoopTriggersV1::default();
        assert!(triggers.host_check_failed);
        assert!(triggers.invalid_artifact);
        assert!(!triggers.reviewer_rejected);

        let from_empty: LoopTriggersV1 = serde_json::from_value(json!({})).unwrap();
        assert_eq!(from_empty, triggers);

        let partial: LoopTriggersV1 =
            serde_json::from_value(json!({ "hostCheckFailed": false })).unwrap();
        assert!(!partial.host_check_failed);
        assert!(partial.invalid_artifact);
        assert!(!partial.reviewer_rejected);
    }

    #[test]
    fn loop_config_validates_auto_round_bounds_triggers_and_patterns() {
        assert_eq!(DEFAULT_LOOP_AUTO_ROUNDS, 2);
        assert_eq!(MAX_LOOP_AUTO_ROUNDS, 3);

        for allowed in [1, 2, 3] {
            let config = sample_loop_config(allowed);
            assert!(
                config.validate("agents[0].loop").is_empty(),
                "expected {allowed} rounds to pass"
            );
        }

        for rejected in [0, 4] {
            let config = sample_loop_config(rejected);
            let violations = config.validate("agents[0].loop");
            assert_eq!(violations.len(), 1);
            assert_eq!(
                violations[0].code,
                "loop_contract.max_auto_rounds_out_of_range"
            );
            assert_eq!(violations[0].path, "agents[0].loop.maxAutoRounds");
        }

        let mut no_triggers = sample_loop_config(2);
        no_triggers.triggers = LoopTriggersV1 {
            host_check_failed: false,
            invalid_artifact: false,
            reviewer_rejected: false,
        };
        let violations = no_triggers.validate("agents[0].loop");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "loop_contract.triggers_empty");
        assert_eq!(violations[0].path, "agents[0].loop.triggers");

        let mut empty_pattern = sample_loop_config(2);
        empty_pattern.protected_files.patterns = vec!["   ".to_owned()];
        let violations = empty_pattern.validate("agents[0].loop");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "loop_contract.protected_pattern_empty");
        assert_eq!(
            violations[0].path,
            "agents[0].loop.protectedFiles.patterns[0]"
        );

        let mut too_many_patterns = sample_loop_config(2);
        too_many_patterns.protected_files.patterns = vec!["tests/*.rs".to_owned(); 257];
        let violations = too_many_patterns.validate("agents[0].loop");
        assert_eq!(violations.len(), 1);
        assert_eq!(
            violations[0].code,
            "loop_contract.protected_patterns_too_many"
        );
    }

    #[test]
    fn auto_rounds_exhausted_tracks_disabled_and_one_two_three_round_limits() {
        let limit_one = sample_loop_config(1);
        let limit_two = sample_loop_config(2);
        let limit_three = sample_loop_config(3);

        let mut state = LoopRoundStateV1 {
            run: sample_run_ref(),
            trigger: None,
            session_mode: LoopSessionMode::SameSession,
            auto_rounds_used: 0,
            manual_rounds_used: 0,
        };
        assert!(!state.auto_rounds_exhausted(&limit_one));
        assert!(!state.auto_rounds_exhausted(&limit_two));
        assert!(!state.auto_rounds_exhausted(&limit_three));

        state.auto_rounds_used = 1;
        state.trigger = Some(LoopTrigger::HostCheckFailed);
        assert!(state.auto_rounds_exhausted(&limit_one));
        assert!(!state.auto_rounds_exhausted(&limit_two));
        assert!(!state.auto_rounds_exhausted(&limit_three));

        state.auto_rounds_used = 2;
        assert!(state.auto_rounds_exhausted(&limit_two));
        assert!(!state.auto_rounds_exhausted(&limit_three));

        state.auto_rounds_used = 3;
        assert!(state.auto_rounds_exhausted(&limit_two));
        assert!(state.auto_rounds_exhausted(&limit_three));

        let mut disabled = limit_three;
        disabled.enabled = false;
        state.auto_rounds_used = 0;
        assert!(state.auto_rounds_exhausted(&disabled));
    }

    #[test]
    fn protected_patterns_allow_globs_and_reject_traversal_absolute_and_control_chars() {
        let mut globs_ok = sample_loop_config(2);
        globs_ok.protected_files.patterns =
            vec!["tests/**/*.rs".to_owned(), "src/?/a..b.rs".to_owned()];
        assert!(globs_ok.validate("agents[0].loop").is_empty());

        let cases = [
            (
                "tests/../secrets/**",
                "loop_contract.protected_pattern_traversal",
            ),
            ("/etc/passwd", "loop_contract.protected_pattern_absolute"),
            (
                "tests/\nfoo.rs",
                "loop_contract.protected_pattern_control_char",
            ),
        ];
        for (pattern, expected_code) in cases {
            let mut config = sample_loop_config(2);
            config.protected_files.patterns = vec![pattern.to_owned()];
            let violations = config.validate("agents[0].loop");
            assert_eq!(violations.len(), 1, "pattern {pattern:?}: {violations:?}");
            assert_eq!(violations[0].code, expected_code);
            assert_eq!(
                violations[0].path,
                "agents[0].loop.protectedFiles.patterns[0]"
            );
        }
    }

    #[test]
    fn loop_round_state_validate_checks_initial_rounds_max_and_run_ref() {
        let valid_initial = LoopRoundStateV1 {
            run: sample_run_ref(),
            trigger: None,
            session_mode: LoopSessionMode::SameSession,
            auto_rounds_used: 0,
            manual_rounds_used: 0,
        };
        assert!(valid_initial.validate("state").is_empty());

        let mut initial_with_auto = valid_initial.clone();
        initial_with_auto.auto_rounds_used = 1;
        let violations = initial_with_auto.validate("state");
        assert_eq!(violations.len(), 1);
        assert_eq!(
            violations[0].code,
            "loop_contract.round_initial_with_rounds"
        );
        assert_eq!(violations[0].path, "state.trigger");

        let mut initial_with_manual = valid_initial.clone();
        initial_with_manual.manual_rounds_used = 1;
        let violations = initial_with_manual.validate("state");
        assert_eq!(violations.len(), 1);
        assert_eq!(
            violations[0].code,
            "loop_contract.round_initial_with_rounds"
        );
        assert_eq!(violations[0].path, "state.trigger");

        let mut over_max = valid_initial.clone();
        over_max.trigger = Some(LoopTrigger::HostCheckFailed);
        over_max.auto_rounds_used = MAX_LOOP_AUTO_ROUNDS + 1;
        let violations = over_max.validate("state");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "loop_contract.auto_rounds_over_max");
        assert_eq!(violations[0].path, "state.autoRoundsUsed");

        let mut zero_run = valid_initial;
        zero_run.run.run_index = 0;
        zero_run.run.runs_max = None;
        let violations = zero_run.validate("state");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.run_index_zero");
        assert_eq!(violations[0].path, "state.run.runIndex");
    }

    #[test]
    fn protected_pattern_too_long_and_digest_edge_codes_are_enforced() {
        let mut long_pattern = sample_loop_config(2);
        long_pattern.protected_files.patterns = vec!["p".repeat(MAX_TEXT_BYTES + 1)];
        let violations = long_pattern.validate("agents[0].loop");
        assert_eq!(violations.len(), 1);
        assert_eq!(
            violations[0].code,
            "loop_contract.protected_pattern_too_long"
        );
        assert_eq!(
            violations[0].path,
            "agents[0].loop.protectedFiles.patterns[0]"
        );

        let empty_diff = LoopFailureDigestV1 {
            trigger: LoopTrigger::InvalidArtifact,
            failed_tests: Vec::new(),
            build_error: None,
            artifact_type_diff: Some(ArtifactTypeDiffV1 {
                expected: "PlanV1".to_owned(),
                found: "   ".to_owned(),
            }),
            reviewer_opinion: None,
            truncated: false,
        };
        let violations = empty_diff.validate(10);
        assert_eq!(violations.len(), 1);
        assert_eq!(
            violations[0].code,
            "loop_contract.digest_artifact_diff_empty"
        );
        assert_eq!(violations[0].path, "artifactTypeDiff.found");

        let zero_budget = LoopFailureDigestV1 {
            trigger: LoopTrigger::ReviewerRejected,
            failed_tests: Vec::new(),
            build_error: None,
            artifact_type_diff: None,
            reviewer_opinion: Some("Fix edge case.".to_owned()),
            truncated: false,
        };
        let violations = zero_budget.validate(0);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "loop_contract.digest_max_lines_zero");
        assert_eq!(violations[0].path, "");

        let empty_test_name = LoopFailureDigestV1 {
            trigger: LoopTrigger::HostCheckFailed,
            failed_tests: vec![FailedCheckV1 {
                name: "   ".to_owned(),
                message: "assertion failed".to_owned(),
            }],
            build_error: None,
            artifact_type_diff: None,
            reviewer_opinion: None,
            truncated: false,
        };
        let violations = empty_test_name.validate(10);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "loop_contract.failed_test_name_empty");
        assert_eq!(violations[0].path, "failedTests[0].name");

        let too_many_tests = LoopFailureDigestV1 {
            trigger: LoopTrigger::HostCheckFailed,
            failed_tests: (0..=MAX_LIST_ITEMS)
                .map(|i| FailedCheckV1 {
                    name: format!("t{i}"),
                    message: "fail".to_owned(),
                })
                .collect(),
            build_error: None,
            artifact_type_diff: None,
            reviewer_opinion: None,
            truncated: false,
        };
        let violations = too_many_tests.validate(1_000);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "loop_contract.failed_tests_too_many");
        assert_eq!(violations[0].path, "failedTests");

        let long_opinion = LoopFailureDigestV1 {
            trigger: LoopTrigger::ReviewerRejected,
            failed_tests: Vec::new(),
            build_error: None,
            artifact_type_diff: None,
            reviewer_opinion: Some("o".repeat(MAX_TEXT_BYTES + 1)),
            truncated: false,
        };
        let violations = long_opinion.validate(10);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "loop_contract.text_too_long");
        assert_eq!(violations[0].path, "reviewerOpinion");
    }

    #[test]
    fn failure_digest_enforces_trigger_coherence_and_max_lines() {
        let host_ok = LoopFailureDigestV1 {
            trigger: LoopTrigger::HostCheckFailed,
            failed_tests: vec![FailedCheckV1 {
                name: "tests::builds".to_owned(),
                message: "assertion failed".to_owned(),
            }],
            build_error: None,
            artifact_type_diff: None,
            reviewer_opinion: None,
            truncated: false,
        };
        assert_eq!(host_ok.line_count(), 2);
        assert!(host_ok.validate(2).is_empty());

        let over_lines = host_ok.validate(1);
        assert_eq!(over_lines.len(), 1);
        assert_eq!(over_lines[0].code, "loop_contract.digest_exceeds_max_lines");

        let artifact_ok = LoopFailureDigestV1 {
            trigger: LoopTrigger::InvalidArtifact,
            failed_tests: Vec::new(),
            build_error: None,
            artifact_type_diff: Some(ArtifactTypeDiffV1 {
                expected: "json schema PlanV1".to_owned(),
                found: "plain markdown".to_owned(),
            }),
            reviewer_opinion: None,
            truncated: false,
        };
        assert!(artifact_ok.validate(10).is_empty());

        let reviewer_ok = LoopFailureDigestV1 {
            trigger: LoopTrigger::ReviewerRejected,
            failed_tests: Vec::new(),
            build_error: None,
            artifact_type_diff: None,
            reviewer_opinion: Some("Missing error path for empty input.".to_owned()),
            truncated: false,
        };
        assert!(reviewer_ok.validate(10).is_empty());

        // Incoherent: InvalidArtifact trigger with reviewer_opinion instead of artifact_type_diff.
        let incoherent = LoopFailureDigestV1 {
            trigger: LoopTrigger::InvalidArtifact,
            failed_tests: Vec::new(),
            build_error: None,
            artifact_type_diff: None,
            reviewer_opinion: Some("Looks wrong".to_owned()),
            truncated: false,
        };
        let violations = incoherent.validate(10);
        let codes: Vec<&str> = violations.iter().map(|v| v.code.as_str()).collect();
        assert!(codes.contains(&"loop_contract.digest_missing_artifact_diff"));
        assert!(codes.contains(&"loop_contract.digest_trigger_mismatch"));

        // Missing payload for HostCheckFailed and ReviewerRejected.
        let missing_host = LoopFailureDigestV1 {
            trigger: LoopTrigger::HostCheckFailed,
            failed_tests: Vec::new(),
            build_error: Some("   ".to_owned()),
            artifact_type_diff: None,
            reviewer_opinion: None,
            truncated: false,
        };
        assert_eq!(
            missing_host.validate(10)[0].code,
            "loop_contract.digest_missing_host_failure"
        );

        let missing_reviewer = LoopFailureDigestV1 {
            trigger: LoopTrigger::ReviewerRejected,
            failed_tests: Vec::new(),
            build_error: None,
            artifact_type_diff: None,
            reviewer_opinion: None,
            truncated: false,
        };
        assert_eq!(
            missing_reviewer.validate(10)[0].code,
            "loop_contract.digest_missing_reviewer_opinion"
        );
    }

    #[test]
    fn all_loop_structs_round_trip_and_deny_unknown_fields() {
        let config = sample_loop_config(2);
        let config_wire = serde_json::to_value(&config).unwrap();
        assert_eq!(
            serde_json::from_value::<LoopConfigV1>(config_wire).unwrap(),
            config
        );

        let state = LoopRoundStateV1 {
            run: sample_run_ref(),
            trigger: Some(LoopTrigger::ReviewerRejected),
            session_mode: LoopSessionMode::NewSession,
            auto_rounds_used: 2,
            manual_rounds_used: 1,
        };
        let state_wire = serde_json::to_value(&state).unwrap();
        assert_eq!(
            serde_json::from_value::<LoopRoundStateV1>(state_wire).unwrap(),
            state
        );

        for action in [
            LoopExhaustedAction::MoreRound,
            LoopExhaustedAction::EditAndApprove,
            LoopExhaustedAction::Stop,
        ] {
            let wire = serde_json::to_value(action).unwrap();
            assert_eq!(
                serde_json::from_value::<LoopExhaustedAction>(wire).unwrap(),
                action
            );
        }

        assert!(serde_json::from_value::<LoopTriggersV1>(json!({ "unknown": true })).is_err());
        assert!(
            serde_json::from_value::<ProtectedCheckFilesV1>(json!({ "unknown": true })).is_err()
        );
        assert!(
            serde_json::from_value::<LoopConfigV1>(json!({
                "enabled": true,
                "sessionMode": "same_session",
                "unknown": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<FailedCheckV1>(json!({
                "name": "a",
                "message": "b",
                "unknown": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<ArtifactTypeDiffV1>(json!({
                "expected": "a",
                "found": "b",
                "unknown": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<LoopFailureDigestV1>(json!({
                "trigger": "host_check_failed",
                "unknown": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<LoopRoundStateV1>(json!({
                "run": {
                    "executionId": "exec-1",
                    "agentId": "code",
                    "runId": "run-1",
                    "runIndex": 1
                },
                "sessionMode": "same_session",
                "unknown": true
            }))
            .is_err()
        );
    }
}
