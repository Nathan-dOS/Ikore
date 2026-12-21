//! Named app-action contracts and immutable inbound origin envelopes.
//!
//! Implements the pure action and provenance contracts for:
//! - `N13`, `N59`: named contracts per app action (`CreateFeature`, `Pulsation`,
//!   `Commit`, `PullRequest`), checked when saving a replacement pipeline.
//! - `N62`: pipelines exchange structured output messages rather than raw internal
//!   artifacts.
//! - `N70`: every inbound message carries an immutable [`OriginEnvelopeV1`] attached
//!   by the host (`pipeline_id`, `execution_id`, `agent_id`, `sent_at_unix_ms`).
//!   The host **must only** construct [`InboundMessageV1`] via [`InboundMessageV1::new`]
//!   with the origin the host itself knows, and **must never** deserialize
//!   [`InboundMessageV1`] or [`OriginEnvelopeV1`] from bytes authored by an agent or
//!   external sender (a sender produces only the fields map).
//! - `N126` (`OF7`): named inputs for `Commit` and `PullRequest`, and the strict
//!   invariant that a git hook failure never skips hooks and never commits.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::identity::{AgentId, PipelineExecutionId, PipelineId};
use crate::validation::{ContractViolation, MAX_LIST_ITEMS, MAX_TEXT_BYTES};

/// App-level actions that may be bound to a pipeline (`N13`, `N59`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppActionKind {
    CreateFeature,
    Pulsation,
    Commit,
    PullRequest,
}

/// Immutable host-attached provenance envelope carried by every inbound message (`N70`).
///
/// All fields are private so callers cannot mutate provenance after construction.
/// The host may serialize and deserialize this envelope for its own persistence,
/// but **must never** deserialize an `OriginEnvelopeV1` from untrusted bytes produced
/// by an agent or sender.
///
/// # Construction and read-only access
///
/// ```rust
/// use ikore_contracts::app_actions::OriginEnvelopeV1;
/// use ikore_contracts::{AgentId, PipelineExecutionId, PipelineId};
///
/// let origin = OriginEnvelopeV1::new(
///     PipelineId::try_new("implementacao").unwrap(),
///     PipelineExecutionId::try_new("exec-1").unwrap(),
///     AgentId::try_new("integrator").unwrap(),
///     1_700_000_000_000,
/// );
/// assert_eq!(origin.pipeline_id().as_str(), "implementacao");
/// assert_eq!(origin.execution_id().as_str(), "exec-1");
/// assert_eq!(origin.agent_id().as_str(), "integrator");
/// assert_eq!(origin.sent_at_unix_ms(), 1_700_000_000_000);
/// ```
///
/// # Direct mutation is rejected at compile time
///
/// ```rust,compile_fail,E0616
/// use ikore_contracts::app_actions::OriginEnvelopeV1;
/// use ikore_contracts::{AgentId, PipelineExecutionId, PipelineId};
///
/// let mut origin = OriginEnvelopeV1::new(
///     PipelineId::try_new("implementacao").unwrap(),
///     PipelineExecutionId::try_new("exec-1").unwrap(),
///     AgentId::try_new("integrator").unwrap(),
///     1_700_000_000_000,
/// );
/// origin.sent_at_unix_ms = 0;
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OriginEnvelopeV1 {
    pipeline_id: PipelineId,
    execution_id: PipelineExecutionId,
    agent_id: AgentId,
    sent_at_unix_ms: i64,
}

impl OriginEnvelopeV1 {
    /// Constructs a new immutable origin envelope.
    pub fn new(
        pipeline_id: PipelineId,
        execution_id: PipelineExecutionId,
        agent_id: AgentId,
        sent_at_unix_ms: i64,
    ) -> Self {
        Self {
            pipeline_id,
            execution_id,
            agent_id,
            sent_at_unix_ms,
        }
    }

    /// Fixed identifier of the pipeline that produced this message.
    pub fn pipeline_id(&self) -> &PipelineId {
        &self.pipeline_id
    }

    /// Fixed identifier of the pipeline execution that produced this message.
    pub fn execution_id(&self) -> &PipelineExecutionId {
        &self.execution_id
    }

    /// Fixed identifier of the exporting agent that produced this message.
    pub fn agent_id(&self) -> &AgentId {
        &self.agent_id
    }

    /// Unix timestamp in milliseconds when the host attached this origin envelope.
    pub const fn sent_at_unix_ms(&self) -> i64 {
        self.sent_at_unix_ms
    }
}

/// Inbound message delivered to a pipeline or host consumer with mandatory host provenance (`N70`).
///
/// Both `origin` and `fields` are private and immutable after construction. The host
/// **must only** assemble an `InboundMessageV1` via [`InboundMessageV1::new`] using the
/// origin the host itself knows, and **must never** deserialize an `InboundMessageV1`
/// from bytes produced by an agent or sender (a sender produces only the fields map).
///
/// # Construction and getters
///
/// ```rust
/// use std::collections::BTreeMap;
/// use ikore_contracts::app_actions::{InboundMessageV1, OriginEnvelopeV1};
/// use ikore_contracts::{AgentId, PipelineExecutionId, PipelineId};
/// use serde_json::json;
///
/// let origin = OriginEnvelopeV1::new(
///     PipelineId::try_new("implementacao").unwrap(),
///     PipelineExecutionId::try_new("exec-1").unwrap(),
///     AgentId::try_new("integrator").unwrap(),
///     1_700_000_000_000,
/// );
/// let mut fields = BTreeMap::new();
/// fields.insert("approved".to_owned(), json!(true));
/// let msg = InboundMessageV1::new(origin, fields);
/// assert_eq!(msg.origin().agent_id().as_str(), "integrator");
/// assert_eq!(msg.fields().get("approved"), Some(&json!(true)));
/// ```
///
/// # Swapping `origin` after construction is rejected at compile time
///
/// ```rust,compile_fail,E0616
/// use std::collections::BTreeMap;
/// use ikore_contracts::app_actions::{InboundMessageV1, OriginEnvelopeV1};
/// use ikore_contracts::{AgentId, PipelineExecutionId, PipelineId};
///
/// let origin = OriginEnvelopeV1::new(
///     PipelineId::try_new("implementacao").unwrap(),
///     PipelineExecutionId::try_new("exec-1").unwrap(),
///     AgentId::try_new("integrator").unwrap(),
///     1_700_000_000_000,
/// );
/// let forged = OriginEnvelopeV1::new(
///     PipelineId::try_new("other").unwrap(),
///     PipelineExecutionId::try_new("exec-2").unwrap(),
///     AgentId::try_new("other").unwrap(),
///     0,
/// );
/// let mut msg = InboundMessageV1::new(origin, BTreeMap::new());
/// msg.origin = forged;
/// ```
///
/// # Direct struct-literal construction outside this module is rejected at compile time
///
/// ```rust,compile_fail,E0451
/// use std::collections::BTreeMap;
/// use ikore_contracts::app_actions::{InboundMessageV1, OriginEnvelopeV1};
/// use ikore_contracts::{AgentId, PipelineExecutionId, PipelineId};
///
/// let origin = OriginEnvelopeV1::new(
///     PipelineId::try_new("implementacao").unwrap(),
///     PipelineExecutionId::try_new("exec-1").unwrap(),
///     AgentId::try_new("integrator").unwrap(),
///     1_700_000_000_000,
/// );
/// let _msg = InboundMessageV1 {
///     origin,
///     fields: BTreeMap::new(),
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboundMessageV1 {
    origin: OriginEnvelopeV1,
    #[serde(default)]
    fields: BTreeMap<String, Value>,
}

/// Maximum compact JSON on one pipeline edge, including the host origin (F28-Q49).
pub const MAX_INBOUND_MESSAGE_BYTES: usize = 64 * 1024;

impl InboundMessageV1 {
    /// Constructs an immutable inbound message with host-owned `origin` and payload `fields`.
    pub fn new(origin: OriginEnvelopeV1, fields: BTreeMap<String, Value>) -> Self {
        Self { origin, fields }
    }

    /// Returns the immutable host-attached provenance envelope.
    pub fn origin(&self) -> &OriginEnvelopeV1 {
        &self.origin
    }

    /// Returns the immutable map of message fields.
    pub fn fields(&self) -> &BTreeMap<String, Value> {
        &self.fields
    }

    /// Validates key count and syntax (N98) and the entire wire envelope (F28-Q49).
    pub fn validate(&self) -> Vec<ContractViolation> {
        let mut violations = Vec::new();
        if !crate::validation::fits_json_budget(self, MAX_INBOUND_MESSAGE_BYTES) {
            violations.push(ContractViolation::new(
                "app_actions.message_too_large",
                "fields",
                format!(
                    "The message with its origin exceeds {MAX_INBOUND_MESSAGE_BYTES} JSON bytes."
                ),
            ));
        }
        if self.fields.len() > MAX_LIST_ITEMS {
            violations.push(ContractViolation::new(
                "app_actions.fields_too_many",
                "fields",
                format!("Inbound message cannot carry more than {MAX_LIST_ITEMS} field entries."),
            ));
        }
        for key in self.fields.keys() {
            if key.trim().is_empty() {
                violations.push(ContractViolation::new(
                    "app_actions.field_key_empty",
                    "fields",
                    "Inbound message field key must not be empty.",
                ));
            } else if key.len() > MAX_TEXT_BYTES {
                violations.push(ContractViolation::new(
                    "app_actions.field_key_too_long",
                    "fields",
                    format!("Inbound message field key cannot exceed {MAX_TEXT_BYTES} bytes."),
                ));
            }
        }
        violations
    }
}

/// Named inputs passed into a `Commit` action pipeline (`N59`, `N126`).
///
/// There is intentionally no `skip_hooks` field: git hooks must never be bypassed (`OF7`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitActionInputV1 {
    pub execution_files: Vec<String>,
    pub patch: String,
    pub branch: String,
    pub suggested_message: String,
}

/// Reason a `Commit` action failed (`N126`, `OF7`).
///
/// When `HookFailed` occurs, the host and replacement pipeline must not skip the
/// failing git hook and must not create a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitFailureReason {
    /// A git hook rejected the commit. Never skip hooks and never commit (`N126`, `OF7`).
    HookFailed,
    NothingToCommit,
    Other,
}

/// Structured result of a `Commit` action (`N59`, `N126`).
///
/// On hook failure (`CommitFailureReason::HookFailed`), hooks must never be skipped
/// and no commit may be created (`OF7`). No `skip_hooks` field exists in this contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CommitActionOutputV1 {
    Committed {
        commit_sha: String,
        branch: String,
        message: String,
    },
    Failed {
        reason: CommitFailureReason,
        detail: String,
    },
}

/// Named inputs passed into a `PullRequest` action pipeline (`N59`, `N126`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PullRequestInputV1 {
    pub base_branch: String,
    pub commit_summaries: Vec<String>,
    pub changed_files: Vec<String>,
    pub patch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_issue: Option<String>,
}

/// Structured result of a `PullRequest` action (`N59`, `N126`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PullRequestOutputV1 {
    Created {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number: Option<u64>,
    },
    Failed {
        detail: String,
    },
}

/// Named input contract for replacing the default pipeline of an [`AppActionKind`] (`N59`, `N126`).
///
/// `input_names` lists every accepted input in canonical order; `optional_input_names`
/// marks the subset that a replacement pipeline may omit without violating the contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionContractV1 {
    pub action: AppActionKind,
    pub input_names: Vec<&'static str>,
    pub optional_input_names: Vec<&'static str>,
}

/// Returns the frozen named-input contract for `action`, when one is defined (`N59`, `N126`).
///
/// `AppActionKind::CreateFeature` takes no named input: the app delivers what it froze for the
/// creation, and the pipeline file keeps the action's structural contract (`I74`, checked in
/// `PipelineFileV1::validate`). `AppActionKind::Pulsation` intentionally returns `None`.
pub fn action_contract(action: AppActionKind) -> Option<ActionContractV1> {
    match action {
        AppActionKind::Commit => Some(ActionContractV1 {
            action,
            input_names: vec!["executionFiles", "patch", "branch", "suggestedMessage"],
            optional_input_names: Vec::new(),
        }),
        AppActionKind::PullRequest => Some(ActionContractV1 {
            action,
            input_names: vec![
                "baseBranch",
                "commitSummaries",
                "changedFiles",
                "patch",
                "linkedIssue",
            ],
            optional_input_names: vec!["linkedIssue"],
        }),
        AppActionKind::CreateFeature => Some(ActionContractV1 {
            action,
            input_names: Vec::new(),
            optional_input_names: Vec::new(),
        }),
        AppActionKind::Pulsation => None,
    }
}

/// Validates that a replacement pipeline declares every required input for `action`,
/// declares no unknown input names, and repeats no input name (`N59`).
pub fn validate_replacement_inputs(
    action: AppActionKind,
    declared_inputs: &[String],
) -> Vec<ContractViolation> {
    let Some(contract) = action_contract(action) else {
        return vec![ContractViolation::new(
            "app_actions.no_contract",
            "action",
            format!("No replacement input contract is defined yet for `{action:?}`."),
        )];
    };

    let mut violations = Vec::new();
    for required in &contract.input_names {
        if contract.optional_input_names.contains(required) {
            continue;
        }
        if !declared_inputs.iter().any(|declared| declared == *required) {
            violations.push(ContractViolation::new(
                "app_actions.input_missing",
                format!("inputs.{required}"),
                format!(
                    "Replacement pipeline for `{action:?}` is missing required input `{required}`."
                ),
            ));
        }
    }

    let mut seen: HashSet<&str> = HashSet::new();
    for declared in declared_inputs {
        if !contract.input_names.contains(&declared.as_str()) {
            violations.push(ContractViolation::new(
                "app_actions.input_unknown",
                format!("inputs.{declared}"),
                format!("Input `{declared}` is not part of the `{action:?}` action contract."),
            ));
        }
        if !seen.insert(declared.as_str()) {
            violations.push(ContractViolation::new(
                "app_actions.input_duplicate",
                format!("inputs.{declared}"),
                format!("Input `{declared}` is declared more than once."),
            ));
        }
    }

    violations
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Contract unit tests assert exact action input names and serialization."
)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use crate::identity::{AgentId, PipelineExecutionId, PipelineId};
    use crate::validation::{MAX_LIST_ITEMS, MAX_TEXT_BYTES};

    use super::{
        AppActionKind, CommitActionInputV1, CommitActionOutputV1, CommitFailureReason,
        InboundMessageV1, OriginEnvelopeV1, PullRequestInputV1, PullRequestOutputV1,
        action_contract, validate_replacement_inputs,
    };

    fn sample_origin() -> OriginEnvelopeV1 {
        OriginEnvelopeV1::new(
            PipelineId::try_new("implementacao").unwrap(),
            PipelineExecutionId::try_new("exec-42").unwrap(),
            AgentId::try_new("integrator").unwrap(),
            1_700_000_000_123,
        )
    }

    #[test]
    fn origin_envelope_and_inbound_message_round_trip_and_deny_unknown_fields() {
        let origin = sample_origin();
        assert_eq!(origin.pipeline_id().as_str(), "implementacao");
        assert_eq!(origin.execution_id().as_str(), "exec-42");
        assert_eq!(origin.agent_id().as_str(), "integrator");
        assert_eq!(origin.sent_at_unix_ms(), 1_700_000_000_123);

        let origin_wire = serde_json::to_value(&origin).unwrap();
        assert_eq!(
            origin_wire,
            json!({
                "pipelineId": "implementacao",
                "executionId": "exec-42",
                "agentId": "integrator",
                "sentAtUnixMs": 1_700_000_000_123_i64
            })
        );
        assert_eq!(
            serde_json::from_value::<OriginEnvelopeV1>(origin_wire).unwrap(),
            origin
        );

        let mut fields = BTreeMap::new();
        fields.insert("approved".to_owned(), json!(true));
        let inbound = InboundMessageV1::new(origin, fields);
        assert!(inbound.validate().is_empty());
        assert_eq!(inbound.origin().agent_id().as_str(), "integrator");
        assert_eq!(inbound.fields().get("approved"), Some(&json!(true)));

        let inbound_wire = serde_json::to_value(&inbound).unwrap();
        assert_eq!(
            serde_json::from_value::<InboundMessageV1>(inbound_wire).unwrap(),
            inbound
        );

        assert!(
            serde_json::from_value::<OriginEnvelopeV1>(json!({
                "pipelineId": "implementacao",
                "executionId": "exec-42",
                "agentId": "integrator",
                "sentAtUnixMs": 1,
                "forged": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<InboundMessageV1>(json!({
                "origin": {
                    "pipelineId": "implementacao",
                    "executionId": "exec-42",
                    "agentId": "integrator",
                    "sentAtUnixMs": 1
                },
                "fields": {},
                "extra": true
            }))
            .is_err()
        );
    }

    #[test]
    fn inbound_message_validate_checks_fields_count_and_key_rules() {
        let mut too_many = BTreeMap::new();
        for index in 0..=MAX_LIST_ITEMS {
            too_many.insert(format!("k{index}"), json!(index));
        }
        let violations = InboundMessageV1::new(sample_origin(), too_many).validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_actions.fields_too_many");
        assert_eq!(violations[0].path, "fields");

        let mut empty_key = BTreeMap::new();
        empty_key.insert("   ".to_owned(), json!(1));
        let violations = InboundMessageV1::new(sample_origin(), empty_key).validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_actions.field_key_empty");
        assert_eq!(violations[0].path, "fields");

        let mut long_key = BTreeMap::new();
        long_key.insert("k".repeat(MAX_TEXT_BYTES + 1), json!(1));
        let violations = InboundMessageV1::new(sample_origin(), long_key).validate();
        assert_eq!(violations.len(), 2);
        assert!(
            violations
                .iter()
                .any(|v| v.code == "app_actions.message_too_large" && v.path == "fields")
        );
        assert!(
            violations
                .iter()
                .any(|v| v.code == "app_actions.field_key_too_long" && v.path == "fields")
        );

        let mut oversized = BTreeMap::new();
        oversized.insert(
            "body".to_owned(),
            json!("x".repeat(super::MAX_INBOUND_MESSAGE_BYTES)),
        );
        let violations = InboundMessageV1::new(sample_origin(), oversized).validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_actions.message_too_large");
        assert_eq!(violations[0].path, "fields");
    }

    #[test]
    fn action_contracts_match_n126_fields_and_create_feature_takes_no_input() {
        let commit_contract = action_contract(AppActionKind::Commit).unwrap();
        assert_eq!(commit_contract.action, AppActionKind::Commit);
        assert_eq!(
            commit_contract.input_names,
            vec!["executionFiles", "patch", "branch", "suggestedMessage"]
        );
        assert!(commit_contract.optional_input_names.is_empty());

        let commit_input = CommitActionInputV1 {
            execution_files: vec!["src/lib.rs".to_owned()],
            patch: "diff --git a/src/lib.rs b/src/lib.rs".to_owned(),
            branch: "feat/demo".to_owned(),
            suggested_message: "feat: demo".to_owned(),
        };
        let commit_obj = serde_json::to_value(&commit_input).unwrap();
        for name in &commit_contract.input_names {
            assert!(commit_obj.get(*name).is_some(), "missing key {name}");
        }
        assert_eq!(
            serde_json::from_value::<CommitActionInputV1>(commit_obj).unwrap(),
            commit_input
        );

        let pr_contract = action_contract(AppActionKind::PullRequest).unwrap();
        assert_eq!(pr_contract.action, AppActionKind::PullRequest);
        assert_eq!(
            pr_contract.input_names,
            vec![
                "baseBranch",
                "commitSummaries",
                "changedFiles",
                "patch",
                "linkedIssue",
            ]
        );
        assert_eq!(pr_contract.optional_input_names, vec!["linkedIssue"]);

        let pr_input = PullRequestInputV1 {
            base_branch: "main".to_owned(),
            commit_summaries: vec!["feat(contracts): base".to_owned()],
            changed_files: vec!["src/lib.rs".to_owned()],
            patch: "diff".to_owned(),
            linked_issue: Some("#42".to_owned()),
        };
        let pr_obj = serde_json::to_value(&pr_input).unwrap();
        for name in &pr_contract.input_names {
            assert!(pr_obj.get(*name).is_some(), "missing key {name}");
        }
        assert_eq!(
            serde_json::from_value::<PullRequestInputV1>(pr_obj).unwrap(),
            pr_input
        );

        // F28 3F (`I74`): "Create feature" takes no named input; its contract is structural.
        let create = action_contract(AppActionKind::CreateFeature).unwrap();
        assert!(create.input_names.is_empty());
        assert_eq!(action_contract(AppActionKind::Pulsation), None);
    }

    #[test]
    fn validate_replacement_inputs_handles_optional_missing_unknown_duplicate_and_uncontracted() {
        let complete_commit: Vec<String> =
            ["executionFiles", "patch", "branch", "suggestedMessage"]
                .into_iter()
                .map(str::to_owned)
                .collect();
        assert!(validate_replacement_inputs(AppActionKind::Commit, &complete_commit).is_empty());

        // PR without optional linkedIssue is valid (C10).
        let pr_without_issue: Vec<String> =
            ["baseBranch", "commitSummaries", "changedFiles", "patch"]
                .into_iter()
                .map(str::to_owned)
                .collect();
        assert!(
            validate_replacement_inputs(AppActionKind::PullRequest, &pr_without_issue).is_empty()
        );

        // PR missing required `patch` is rejected.
        let pr_missing_patch: Vec<String> = ["baseBranch", "commitSummaries", "changedFiles"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let violations = validate_replacement_inputs(AppActionKind::PullRequest, &pr_missing_patch);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_actions.input_missing");
        assert_eq!(violations[0].path, "inputs.patch");

        // Unknown input name (case typo) is rejected.
        let mut with_unknown = complete_commit.clone();
        with_unknown.push("executionfiles".to_owned());
        let violations = validate_replacement_inputs(AppActionKind::Commit, &with_unknown);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_actions.input_unknown");
        assert_eq!(violations[0].path, "inputs.executionfiles");

        // Duplicate input name is rejected.
        let mut with_dup = complete_commit;
        with_dup.push("patch".to_owned());
        let violations = validate_replacement_inputs(AppActionKind::Commit, &with_dup);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_actions.input_duplicate");
        assert_eq!(violations[0].path, "inputs.patch");

        assert!(validate_replacement_inputs(AppActionKind::CreateFeature, &[]).is_empty());
        let with_input =
            validate_replacement_inputs(AppActionKind::CreateFeature, &["idea".into()]);
        assert_eq!(with_input.len(), 1);
        assert_eq!(with_input[0].code, "app_actions.input_unknown");

        let no_contract_pulsation = validate_replacement_inputs(AppActionKind::Pulsation, &[]);
        assert_eq!(no_contract_pulsation.len(), 1);
        assert_eq!(no_contract_pulsation[0].code, "app_actions.no_contract");
        assert_eq!(no_contract_pulsation[0].path, "action");
    }

    #[test]
    fn commit_hook_failure_has_no_skip_hook_field_and_outputs_round_trip() {
        let hook_failed = CommitActionOutputV1::Failed {
            reason: CommitFailureReason::HookFailed,
            detail: "pre-commit clippy check failed".to_owned(),
        };
        let wire = serde_json::to_value(&hook_failed).unwrap();
        assert_eq!(
            wire,
            json!({
                "kind": "failed",
                "reason": "hook_failed",
                "detail": "pre-commit clippy check failed"
            })
        );
        let serialized_text = wire.to_string().to_lowercase();
        assert!(!serialized_text.contains("skip"));
        assert_eq!(
            serde_json::from_value::<CommitActionOutputV1>(wire).unwrap(),
            hook_failed
        );

        assert!(
            serde_json::from_value::<CommitActionInputV1>(json!({
                "executionFiles": [],
                "patch": "",
                "branch": "main",
                "suggestedMessage": "msg",
                "skipHooks": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<CommitActionOutputV1>(json!({
                "kind": "failed",
                "reason": "hook_failed",
                "detail": "hook failed",
                "skipHooks": true
            }))
            .is_err()
        );

        let committed = CommitActionOutputV1::Committed {
            commit_sha: "90338f1".to_owned(),
            branch: "feat/f28".to_owned(),
            message: "feat(contracts): add base".to_owned(),
        };
        let committed_wire = serde_json::to_value(&committed).unwrap();
        assert_eq!(
            serde_json::from_value::<CommitActionOutputV1>(committed_wire).unwrap(),
            committed
        );

        let pr_created = PullRequestOutputV1::Created {
            url: "https://example.invalid/pr/42".to_owned(),
            number: Some(42),
        };
        let pr_wire = serde_json::to_value(&pr_created).unwrap();
        assert_eq!(
            serde_json::from_value::<PullRequestOutputV1>(pr_wire).unwrap(),
            pr_created
        );
        let pr_failed = PullRequestOutputV1::Failed {
            detail: "branch not pushed".to_owned(),
        };
        let pr_failed_wire = serde_json::to_value(&pr_failed).unwrap();
        assert_eq!(
            serde_json::from_value::<PullRequestOutputV1>(pr_failed_wire).unwrap(),
            pr_failed
        );
        assert!(
            serde_json::from_value::<PullRequestOutputV1>(json!({
                "kind": "failed",
                "detail": "err",
                "extra": 1
            }))
            .is_err()
        );
    }
}
