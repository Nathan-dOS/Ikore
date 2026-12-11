//! Fixed identities, editable agent labels, rename history, and run references.
//!
//! Implements the pure identity contracts for:
//! - `N123`: each agent carries an editable display label separate from its fixed identity.
//! - `N138`: fixed `AgentId` identity, recorded run-time label history, rename events,
//!   case-insensitive search across current and historical labels, and historical
//!   display formatting (`"Nuvem (antes: Cosmic Behavior)"`).
//! - `N220`: 1-based `AgentRunRef` identifying each agent attempt (`run_index` / `runs_max`)
//!   without embedding UI formatting helpers.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::custom_pipeline::MAX_NAME_CHARS;
use crate::validation::{ContractViolation, MAX_LIST_ITEMS, join_path};

const MAX_ID_LEN: usize = 64;

/// Validates a contract identifier against the ASCII `[A-Za-z0-9_.-]` (1–64 chars) rule.
pub(crate) fn validate_id_str(
    raw: &str,
    code_prefix: &str,
    type_name: &str,
) -> Result<(), ContractViolation> {
    if raw.is_empty() {
        return Err(ContractViolation::new(
            format!("{code_prefix}.id_empty"),
            "",
            format!("{type_name} must not be empty."),
        ));
    }
    if raw.len() > MAX_ID_LEN {
        return Err(ContractViolation::new(
            format!("{code_prefix}.id_too_long"),
            "",
            format!("{type_name} must have at most {MAX_ID_LEN} ASCII characters."),
        ));
    }
    if !raw
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    {
        return Err(ContractViolation::new(
            format!("{code_prefix}.id_invalid_chars"),
            "",
            format!("{type_name} must use only ASCII [A-Za-z0-9_.-] characters without spaces."),
        ));
    }
    Ok(())
}

macro_rules! define_id_newtype {
    ($(#[$meta:meta])* $vis:vis struct $name:ident, code_prefix = $prefix:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        $vis struct $name(String);

        impl $name {
            /// Validates and wraps a raw identifier string.
            pub fn try_new(
                value: impl Into<String>,
            ) -> Result<Self, $crate::validation::ContractViolation> {
                let raw = value.into();
                $crate::identity::validate_id_str(&raw, $prefix, stringify!($name))?;
                Ok(Self(raw))
            }

            /// Returns the underlying identifier slice.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = $crate::validation::ContractViolation;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::try_new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl ::std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                formatter.write_str(&self.0)
            }
        }
    };
}

pub(crate) use define_id_newtype;

define_id_newtype!(
    /// Fixed identifier of an agent block (`N138`).
    pub struct AgentId,
    code_prefix = "identity"
);

define_id_newtype!(
    /// Fixed identifier of a pipeline definition.
    pub struct PipelineId,
    code_prefix = "identity"
);

define_id_newtype!(
    /// Fixed identifier of a single pipeline execution.
    pub struct PipelineExecutionId,
    code_prefix = "identity"
);

define_id_newtype!(
    /// Fixed identifier of a single agent run within a pipeline execution (`N220`).
    pub struct AgentRunId,
    code_prefix = "identity"
);

/// Editable human-readable label for an agent (`N123`, `N138`).
///
/// Trimmed text of 1 to 60 Unicode scalar values (`MAX_NAME_CHARS`) with no control
/// characters. Accented scripts and emojis are valid.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AgentLabel(String);

impl AgentLabel {
    /// Validates and normalizes an agent label.
    pub fn try_new(value: impl Into<String>) -> Result<Self, ContractViolation> {
        let raw = value.into();
        if raw.chars().any(char::is_control) {
            return Err(ContractViolation::new(
                "identity.label_control_char",
                "",
                "Agent label must not contain control characters.",
            ));
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(ContractViolation::new(
                "identity.label_empty",
                "",
                "Agent label must not be empty.",
            ));
        }
        if trimmed.chars().count() > MAX_NAME_CHARS {
            return Err(ContractViolation::new(
                "identity.label_too_long",
                "",
                format!("Agent label must have at most {MAX_NAME_CHARS} characters."),
            ));
        }
        Ok(Self(trimmed.to_owned()))
    }

    /// Returns the normalized label text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AgentLabel {
    type Error = ContractViolation;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_new(value)
    }
}

impl From<AgentLabel> for String {
    fn from(value: AgentLabel) -> Self {
        value.0
    }
}

impl AsRef<str> for AgentLabel {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for AgentLabel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Event payload recording an agent label change (`N138`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRenameV1 {
    pub agent_id: AgentId,
    pub previous_label: AgentLabel,
    pub new_label: AgentLabel,
    pub renamed_at_unix_ms: i64,
}

/// Complete label history for one fixed `AgentId` (`N138`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentLabelHistoryV1 {
    pub agent_id: AgentId,
    pub current: AgentLabel,
    #[serde(default)]
    pub renames: Vec<AgentRenameV1>,
}

impl AgentLabelHistoryV1 {
    /// Returns every distinct label this agent has held, preserving historical order.
    pub fn all_labels(&self) -> Vec<&AgentLabel> {
        let mut labels: Vec<&AgentLabel> = Vec::new();
        for rename in &self.renames {
            if !labels.contains(&&rename.previous_label) {
                labels.push(&rename.previous_label);
            }
            if !labels.contains(&&rename.new_label) {
                labels.push(&rename.new_label);
            }
        }
        if !labels.contains(&&self.current) {
            labels.push(&self.current);
        }
        labels
    }

    /// Returns `true` when `query` is a case-insensitive substring of any current or
    /// historical label (`N138`).
    pub fn matches(&self, query: &str) -> bool {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return false;
        }
        self.all_labels()
            .into_iter()
            .any(|label| label.as_str().to_lowercase().contains(&needle))
    }

    /// Validates rename chain integrity, timestamps, matching agent id, and list ceiling (`N98`, `N138`).
    pub fn validate(&self, path: &str) -> Vec<ContractViolation> {
        let mut violations = Vec::new();
        let renames_path = join_path(path, "renames");
        if self.renames.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "identity.history_too_long",
                renames_path.clone(),
                format!("Agent rename history cannot exceed {MAX_LIST_ITEMS} entries."),
            ));
        }

        for (index, rename) in self.renames.iter().enumerate() {
            let item_path = format!("{renames_path}[{index}]");
            if rename.agent_id != self.agent_id {
                violations.push(ContractViolation::new(
                    "identity.history_agent_mismatch",
                    join_path(&item_path, "agentId"),
                    format!(
                        "Rename entry references agent `{}` instead of `{}`.",
                        rename.agent_id, self.agent_id
                    ),
                ));
            }
            if rename.previous_label == rename.new_label {
                violations.push(ContractViolation::new(
                    "identity.history_noop_rename",
                    join_path(&item_path, "newLabel"),
                    "Rename entry must change the agent label to a different value.",
                ));
            }
            if let Some(prev) = index.checked_sub(1).and_then(|i| self.renames.get(i)) {
                if prev.new_label != rename.previous_label {
                    violations.push(ContractViolation::new(
                        "identity.history_chain_broken",
                        join_path(&item_path, "previousLabel"),
                        format!(
                            "Rename chain expected previous label `{}` but found `{}`.",
                            prev.new_label, rename.previous_label
                        ),
                    ));
                }
                if rename.renamed_at_unix_ms < prev.renamed_at_unix_ms {
                    violations.push(ContractViolation::new(
                        "identity.history_time_regressed",
                        join_path(&item_path, "renamedAtUnixMs"),
                        "Rename timestamp must not precede the previous rename.",
                    ));
                }
            }
        }

        if let Some(last) = self.renames.last()
            && last.new_label != self.current
        {
            violations.push(ContractViolation::new(
                "identity.history_chain_broken",
                join_path(path, "current"),
                format!(
                    "Current label `{}` does not match the latest rename `{}`.",
                    self.current, last.new_label
                ),
            ));
        }

        violations
    }
}

/// Formats an agent's current label alongside the label recorded at run time when they differ (`N138`).
///
/// Example from `N138`: `"Nuvem (antes: Cosmic Behavior)"`, or `"Nuvem"` when unchanged.
pub fn display_label(current: &AgentLabel, recorded_at_run: &AgentLabel) -> String {
    if current == recorded_at_run {
        current.as_str().to_owned()
    } else {
        format!("{} (antes: {})", current.as_str(), recorded_at_run.as_str())
    }
}

/// Reference to a single 1-based run of an agent within a pipeline execution (`N220`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRunRef {
    pub execution_id: PipelineExecutionId,
    pub agent_id: AgentId,
    pub run_id: AgentRunId,
    /// 1-based attempt counter for this agent within the execution (`run X of Y`).
    pub run_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_max: Option<u32>,
}

impl AgentRunRef {
    /// Validates 1-based `run_index` and optional `runs_max` bounds (`N220`).
    pub fn validate(&self, path: &str) -> Vec<ContractViolation> {
        let mut violations = Vec::new();
        if self.run_index == 0 {
            violations.push(ContractViolation::new(
                "identity.run_index_zero",
                join_path(path, "runIndex"),
                "Agent `runIndex` is 1-based and must be at least 1.",
            ));
        }
        if let Some(max) = self.runs_max
            && (max == 0 || max < self.run_index)
        {
            violations.push(ContractViolation::new(
                "identity.runs_max_below_index",
                join_path(path, "runsMax"),
                format!(
                    "`runsMax` ({max}) must be at least 1 and greater than or equal to `runIndex` ({}).",
                    self.run_index
                ),
            ));
        }
        violations
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Contract unit tests assert exact serialization and validation behavior."
)]
mod tests {
    use serde_json::json;

    use super::{
        AgentId, AgentLabel, AgentLabelHistoryV1, AgentRenameV1, AgentRunId, AgentRunRef,
        PipelineExecutionId, PipelineId, display_label,
    };

    #[test]
    fn identifiers_accept_valid_ascii_and_reject_invalid_values() {
        let exact_64 = "a".repeat(64);
        assert_eq!(
            AgentId::try_new("intake_1.v2-a").unwrap().as_str(),
            "intake_1.v2-a"
        );
        assert_eq!(
            PipelineId::try_new(exact_64.clone()).unwrap().as_str(),
            exact_64
        );
        assert_eq!(
            PipelineExecutionId::try_new("exec-01.run_2")
                .unwrap()
                .as_str(),
            "exec-01.run_2"
        );
        assert_eq!(AgentRunId::try_new("run_001").unwrap().as_str(), "run_001");

        let over_64 = "a".repeat(65);
        for invalid in ["", over_64.as_str(), "has space", "bad/slash", "prédio"] {
            assert!(
                AgentId::try_new(invalid).is_err(),
                "AgentId accepted {invalid:?}"
            );
            assert!(
                PipelineId::try_new(invalid).is_err(),
                "PipelineId accepted {invalid:?}"
            );
            assert!(
                PipelineExecutionId::try_new(invalid).is_err(),
                "PipelineExecutionId accepted {invalid:?}"
            );
            assert!(
                AgentRunId::try_new(invalid).is_err(),
                "AgentRunId accepted {invalid:?}"
            );
            assert!(
                serde_json::from_value::<AgentId>(json!(invalid)).is_err(),
                "serde accepted {invalid:?}"
            );
        }

        let id = AgentId::try_new("integrator").unwrap();
        let serialized = serde_json::to_value(&id).unwrap();
        assert_eq!(serialized, json!("integrator"));
        assert_eq!(serde_json::from_value::<AgentId>(serialized).unwrap(), id);
    }

    #[test]
    fn agent_label_validates_unicode_length_and_control_characters() {
        assert_eq!(AgentLabel::try_new("Nuvem").unwrap().as_str(), "Nuvem");
        assert_eq!(
            AgentLabel::try_new("Cosmic Behavior").unwrap().as_str(),
            "Cosmic Behavior"
        );
        assert_eq!(
            AgentLabel::try_new("Prédio 🚀").unwrap().as_str(),
            "Prédio 🚀"
        );
        assert_eq!(AgentLabel::try_new("  Nuvem  ").unwrap().as_str(), "Nuvem");

        let exact_60 = "é".repeat(60);
        assert_eq!(
            AgentLabel::try_new(exact_60.clone()).unwrap().as_str(),
            exact_60
        );

        let over_60 = "é".repeat(61);
        for invalid in [
            "",
            "   ",
            over_60.as_str(),
            "\n",
            "Nuvem\n",
            "Line1\nLine2",
            "Tab\tName",
        ] {
            assert!(
                AgentLabel::try_new(invalid).is_err(),
                "AgentLabel accepted {invalid:?}"
            );
            assert!(
                serde_json::from_value::<AgentLabel>(json!(invalid)).is_err(),
                "serde accepted {invalid:?}"
            );
        }
    }

    #[test]
    fn label_history_matches_current_and_previous_names_case_insensitively() {
        let agent_id = AgentId::try_new("agent-1").unwrap();
        let original = AgentLabel::try_new("Cosmic Behavior").unwrap();
        let intermediate = AgentLabel::try_new("Prédio 🚀").unwrap();
        let current = AgentLabel::try_new("Nuvem").unwrap();

        let history = AgentLabelHistoryV1 {
            agent_id: agent_id.clone(),
            current: current.clone(),
            renames: vec![
                AgentRenameV1 {
                    agent_id: agent_id.clone(),
                    previous_label: original.clone(),
                    new_label: intermediate.clone(),
                    renamed_at_unix_ms: 1_700_000_000_000,
                },
                AgentRenameV1 {
                    agent_id,
                    previous_label: intermediate.clone(),
                    new_label: current.clone(),
                    renamed_at_unix_ms: 1_700_000_001_000,
                },
            ],
        };

        assert_eq!(
            history.all_labels(),
            vec![&original, &intermediate, &current]
        );
        assert!(history.matches("nuvem"));
        assert!(history.matches("NUVEM"));
        assert!(history.matches("cosmic behavior"));
        assert!(history.matches("COSMIC"));
        assert!(history.matches("prédio"));
        assert!(!history.matches("Orquestrador"));
        assert!(!history.matches(""));
        assert!(!history.matches("   "));

        let wire = serde_json::to_value(&history).unwrap();
        assert_eq!(
            serde_json::from_value::<AgentLabelHistoryV1>(wire).unwrap(),
            history
        );
    }

    #[test]
    fn display_label_matches_n138_literal_format() {
        let current = AgentLabel::try_new("Nuvem").unwrap();
        let previous = AgentLabel::try_new("Cosmic Behavior").unwrap();

        assert_eq!(display_label(&current, &current), "Nuvem");
        assert_eq!(
            display_label(&current, &previous),
            "Nuvem (antes: Cosmic Behavior)"
        );
    }

    #[test]
    fn rename_history_and_run_ref_round_trip_and_deny_unknown_fields() {
        let run_ref = AgentRunRef {
            execution_id: PipelineExecutionId::try_new("exec-1").unwrap(),
            agent_id: AgentId::try_new("code").unwrap(),
            run_id: AgentRunId::try_new("run-2").unwrap(),
            run_index: 2,
            runs_max: Some(3),
        };
        let wire = serde_json::to_value(&run_ref).unwrap();
        assert_eq!(
            wire,
            json!({
                "executionId": "exec-1",
                "agentId": "code",
                "runId": "run-2",
                "runIndex": 2,
                "runsMax": 3
            })
        );
        assert_eq!(
            serde_json::from_value::<AgentRunRef>(wire).unwrap(),
            run_ref
        );

        let unknown_run = json!({
            "executionId": "exec-1",
            "agentId": "code",
            "runId": "run-2",
            "runIndex": 1,
            "extra": true
        });
        assert!(serde_json::from_value::<AgentRunRef>(unknown_run).is_err());

        let unknown_rename = json!({
            "agentId": "code",
            "previousLabel": "Cosmic Behavior",
            "newLabel": "Nuvem",
            "renamedAtUnixMs": 100,
            "extra": true
        });
        assert!(serde_json::from_value::<AgentRenameV1>(unknown_rename).is_err());

        let unknown_history = json!({
            "agentId": "code",
            "current": "Nuvem",
            "renames": [],
            "extra": true
        });
        assert!(serde_json::from_value::<AgentLabelHistoryV1>(unknown_history).is_err());
    }

    fn valid_chained_history() -> AgentLabelHistoryV1 {
        let agent_id = AgentId::try_new("agent-1").unwrap();
        let first = AgentLabel::try_new("Cosmic Behavior").unwrap();
        let second = AgentLabel::try_new("Orquestrador").unwrap();
        let current = AgentLabel::try_new("Nuvem").unwrap();
        AgentLabelHistoryV1 {
            agent_id: agent_id.clone(),
            current: current.clone(),
            renames: vec![
                AgentRenameV1 {
                    agent_id: agent_id.clone(),
                    previous_label: first,
                    new_label: second.clone(),
                    renamed_at_unix_ms: 1_000,
                },
                AgentRenameV1 {
                    agent_id,
                    previous_label: second,
                    new_label: current,
                    renamed_at_unix_ms: 2_000,
                },
            ],
        }
    }

    #[test]
    fn label_history_validate_accepts_valid_n138_chain() {
        assert!(valid_chained_history().validate("history").is_empty());
    }

    #[test]
    fn label_history_validate_detects_agent_mismatch() {
        let mut history = valid_chained_history();
        history.renames[1].agent_id = AgentId::try_new("other-agent").unwrap();
        let violations = history.validate("history");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.history_agent_mismatch");
        assert_eq!(violations[0].path, "history.renames[1].agentId");
    }

    #[test]
    fn label_history_validate_detects_noop_rename() {
        let agent_id = AgentId::try_new("agent-1").unwrap();
        let same = AgentLabel::try_new("Nuvem").unwrap();
        let history = AgentLabelHistoryV1 {
            agent_id: agent_id.clone(),
            current: same.clone(),
            renames: vec![AgentRenameV1 {
                agent_id,
                previous_label: same.clone(),
                new_label: same,
                renamed_at_unix_ms: 1_000,
            }],
        };
        let violations = history.validate("history");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.history_noop_rename");
        assert_eq!(violations[0].path, "history.renames[0].newLabel");
    }

    #[test]
    fn label_history_validate_detects_broken_chain_between_renames_and_current() {
        let mut mid_break = valid_chained_history();
        mid_break.renames[1].previous_label = AgentLabel::try_new("Unexpected").unwrap();
        let violations = mid_break.validate("history");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.history_chain_broken");
        assert_eq!(violations[0].path, "history.renames[1].previousLabel");

        let mut tail_break = valid_chained_history();
        tail_break.current = AgentLabel::try_new("Prédio").unwrap();
        let violations = tail_break.validate("history");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.history_chain_broken");
        assert_eq!(violations[0].path, "history.current");
    }

    #[test]
    fn label_history_validate_detects_time_regression() {
        let mut history = valid_chained_history();
        history.renames[1].renamed_at_unix_ms = 999;
        let violations = history.validate("history");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.history_time_regressed");
        assert_eq!(violations[0].path, "history.renames[1].renamedAtUnixMs");
    }

    #[test]
    fn label_history_validate_detects_history_too_long() {
        let agent_id = AgentId::try_new("agent-1").unwrap();
        let mut prev = AgentLabel::try_new("Name 0").unwrap();
        let mut renames = Vec::with_capacity(257);
        for index in 1..=257 {
            let next = AgentLabel::try_new(format!("Name {index}")).unwrap();
            renames.push(AgentRenameV1 {
                agent_id: agent_id.clone(),
                previous_label: prev,
                new_label: next.clone(),
                renamed_at_unix_ms: index as i64 * 10,
            });
            prev = next;
        }
        let history = AgentLabelHistoryV1 {
            agent_id,
            current: prev,
            renames,
        };
        let violations = history.validate("history");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.history_too_long");
        assert_eq!(violations[0].path, "history.renames");
    }

    #[test]
    fn agent_run_ref_validate_checks_one_based_index_and_runs_max() {
        let valid = AgentRunRef {
            execution_id: PipelineExecutionId::try_new("exec-1").unwrap(),
            agent_id: AgentId::try_new("code").unwrap(),
            run_id: AgentRunId::try_new("run-1").unwrap(),
            run_index: 2,
            runs_max: Some(2),
        };
        assert!(valid.validate("run").is_empty());

        let mut no_max = valid.clone();
        no_max.runs_max = None;
        assert!(no_max.validate("run").is_empty());

        let mut zero_index = valid.clone();
        zero_index.run_index = 0;
        zero_index.runs_max = None;
        let violations = zero_index.validate("run");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.run_index_zero");
        assert_eq!(violations[0].path, "run.runIndex");

        let mut max_below = valid.clone();
        max_below.run_index = 3;
        max_below.runs_max = Some(2);
        let violations = max_below.validate("run");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.runs_max_below_index");
        assert_eq!(violations[0].path, "run.runsMax");

        let mut max_zero = valid;
        max_zero.run_index = 1;
        max_zero.runs_max = Some(0);
        let violations = max_zero.validate("run");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.runs_max_below_index");
        assert_eq!(violations[0].path, "run.runsMax");
    }
}
