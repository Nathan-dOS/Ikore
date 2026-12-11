//! Named application commands, idempotent receipts, and state-change events.
//!
//! Implements the pure command/event catalog for `N157` and `N167`:
//! - Every UI or Companion action is represented as a named [`AppCommandV1`]
//!   carrying an idempotent [`CommandId`] and a [`CommandOrigin`].
//! - Every state transition is represented as a sequenced [`AppEventV1`].
//! - First response wins at runtime, returning a [`CommandReceiptV1`] whose
//!   `receipt_text` is assembled by the host (for example, recording which
//!   device applied the command first).
//!
//! This catalog is intentionally initial and grows by adding new command and
//! event variants in later sublayers. Queuing, delivery, LAN transport, and
//! runtime deduplication live outside `ikore-contracts`.

use serde::{Deserialize, Serialize};

use crate::identity::{
    AgentRenameV1, AgentRunRef, PipelineExecutionId, PipelineId, define_id_newtype,
};
use crate::loop_contract::{LoopExhaustedAction, LoopRoundStateV1};
use crate::validation::{ContractViolation, MAX_TEXT_BYTES};

define_id_newtype!(
    /// Caller-supplied idempotency key for an [`AppCommandV1`] (`N157`, `N167`).
    pub struct CommandId,
    code_prefix = "app_commands"
);

/// Surface that issued an [`AppCommandV1`] (`N157`, `N167`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    from = "CommandOriginWire"
)]
pub enum CommandOrigin {
    LocalUi,
    CompanionCard,
    Remote { device: String },
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum CommandOriginWire {
    LocalUi {},
    CompanionCard {},
    Remote { device: String },
}

impl From<CommandOriginWire> for CommandOrigin {
    fn from(wire: CommandOriginWire) -> Self {
        match wire {
            CommandOriginWire::LocalUi {} => Self::LocalUi,
            CommandOriginWire::CompanionCard {} => Self::CompanionCard,
            CommandOriginWire::Remote { device } => Self::Remote { device },
        }
    }
}

/// Envelope for one named, idempotent application command (`N157`, `N167`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppCommandV1 {
    pub command_id: CommandId,
    pub issued_at_unix_ms: i64,
    pub origin: CommandOrigin,
    pub command: AppCommandKind,
}

impl AppCommandV1 {
    /// Validates command origin metadata, non-empty identifiers, answer payloads,
    /// text ceilings, and embedded `AgentRunRef` invariants (`N157`, `N167`, `N98`).
    pub fn validate(&self) -> Vec<ContractViolation> {
        let mut violations = Vec::new();
        if let CommandOrigin::Remote { device } = &self.origin {
            if device.trim().is_empty() {
                violations.push(ContractViolation::new(
                    "app_commands.remote_device_empty",
                    "origin.device",
                    "Remote command origin must identify a non-empty device name.",
                ));
            } else if device.len() > MAX_TEXT_BYTES {
                violations.push(ContractViolation::new(
                    "app_commands.text_too_long",
                    "origin.device",
                    format!("Remote device name cannot exceed {MAX_TEXT_BYTES} bytes."),
                ));
            }
        }

        match &self.command {
            AppCommandKind::ExecutionStop { .. }
            | AppCommandKind::ExecutionPause { .. }
            | AppCommandKind::ExecutionResume { .. }
            | AppCommandKind::PipelineRun { .. } => {}
            AppCommandKind::CheckpointApprove { checkpoint_id, .. } => {
                if checkpoint_id.trim().is_empty() {
                    violations.push(ContractViolation::new(
                        "app_commands.checkpoint_id_empty",
                        "command.checkpointId",
                        "Checkpoint approval requires a non-empty `checkpointId`.",
                    ));
                } else if checkpoint_id.len() > MAX_TEXT_BYTES {
                    violations.push(ContractViolation::new(
                        "app_commands.text_too_long",
                        "command.checkpointId",
                        format!("`checkpointId` cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
            }
            AppCommandKind::CheckpointReject {
                checkpoint_id,
                reason,
                ..
            } => {
                if checkpoint_id.trim().is_empty() {
                    violations.push(ContractViolation::new(
                        "app_commands.checkpoint_id_empty",
                        "command.checkpointId",
                        "Checkpoint rejection requires a non-empty `checkpointId`.",
                    ));
                } else if checkpoint_id.len() > MAX_TEXT_BYTES {
                    violations.push(ContractViolation::new(
                        "app_commands.text_too_long",
                        "command.checkpointId",
                        format!("`checkpointId` cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
                if let Some(text) = reason
                    && text.len() > MAX_TEXT_BYTES
                {
                    violations.push(ContractViolation::new(
                        "app_commands.text_too_long",
                        "command.reason",
                        format!("Rejection `reason` cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
            }
            AppCommandKind::QuestionAnswer {
                question_id,
                option_id,
                free_text,
                ..
            } => {
                if question_id.trim().is_empty() {
                    violations.push(ContractViolation::new(
                        "app_commands.question_id_empty",
                        "command.questionId",
                        "Question answer requires a non-empty `questionId`.",
                    ));
                } else if question_id.len() > MAX_TEXT_BYTES {
                    violations.push(ContractViolation::new(
                        "app_commands.text_too_long",
                        "command.questionId",
                        format!("`questionId` cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
                let has_option = option_id
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty());
                let has_free_text = free_text
                    .as_deref()
                    .is_some_and(|text| !text.trim().is_empty());
                if !has_option && !has_free_text {
                    violations.push(ContractViolation::new(
                        "app_commands.answer_empty",
                        "command",
                        "Question answer must provide a non-empty `optionId` or `freeText`.",
                    ));
                }
                if let Some(text) = option_id
                    && text.len() > MAX_TEXT_BYTES
                {
                    violations.push(ContractViolation::new(
                        "app_commands.text_too_long",
                        "command.optionId",
                        format!("`optionId` cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
                if let Some(text) = free_text
                    && text.len() > MAX_TEXT_BYTES
                {
                    violations.push(ContractViolation::new(
                        "app_commands.text_too_long",
                        "command.freeText",
                        format!("`freeText` cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
            }
            AppCommandKind::LoopResolveExhausted { run, .. } => {
                violations.extend(run.validate("command.run"));
            }
        }

        violations
    }
}

/// Initial catalog of named application commands (`area.verb`) (`N157`, `N167`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum AppCommandKind {
    #[serde(rename = "execution.stop")]
    ExecutionStop { execution_id: PipelineExecutionId },
    #[serde(rename = "execution.pause")]
    ExecutionPause { execution_id: PipelineExecutionId },
    #[serde(rename = "execution.resume")]
    ExecutionResume { execution_id: PipelineExecutionId },
    #[serde(rename = "checkpoint.approve")]
    CheckpointApprove {
        execution_id: PipelineExecutionId,
        checkpoint_id: String,
    },
    #[serde(rename = "checkpoint.reject")]
    CheckpointReject {
        execution_id: PipelineExecutionId,
        checkpoint_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    #[serde(rename = "question.answer")]
    QuestionAnswer {
        execution_id: PipelineExecutionId,
        question_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        option_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        free_text: Option<String>,
    },
    #[serde(rename = "loop.resolve_exhausted")]
    LoopResolveExhausted {
        run: AgentRunRef,
        action: LoopExhaustedAction,
    },
    #[serde(rename = "pipeline.run")]
    PipelineRun { pipeline_id: PipelineId },
}

impl AppCommandKind {
    /// Returns the stable wire `name` tag for this command variant.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::ExecutionStop { .. } => "execution.stop",
            Self::ExecutionPause { .. } => "execution.pause",
            Self::ExecutionResume { .. } => "execution.resume",
            Self::CheckpointApprove { .. } => "checkpoint.approve",
            Self::CheckpointReject { .. } => "checkpoint.reject",
            Self::QuestionAnswer { .. } => "question.answer",
            Self::LoopResolveExhausted { .. } => "loop.resolve_exhausted",
            Self::PipelineRun { .. } => "pipeline.run",
        }
    }
}

/// Resolution status of a submitted [`AppCommandV1`] (`N157`, `N167`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    from = "CommandOutcomeWire"
)]
pub enum CommandOutcome {
    Applied,
    DuplicateIgnored { first_applied_at_unix_ms: i64 },
    Rejected { code: String },
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum CommandOutcomeWire {
    Applied {},
    DuplicateIgnored { first_applied_at_unix_ms: i64 },
    Rejected { code: String },
}

impl From<CommandOutcomeWire> for CommandOutcome {
    fn from(wire: CommandOutcomeWire) -> Self {
        match wire {
            CommandOutcomeWire::Applied {} => Self::Applied,
            CommandOutcomeWire::DuplicateIgnored {
                first_applied_at_unix_ms,
            } => Self::DuplicateIgnored {
                first_applied_at_unix_ms,
            },
            CommandOutcomeWire::Rejected { code } => Self::Rejected { code },
        }
    }
}

/// Receipt returned after evaluating an [`AppCommandV1`] (`N167`).
///
/// The human-readable `receipt_text` (e.g. which device answered first and when)
/// is formatted by the host; this contract only transports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandReceiptV1 {
    pub command_id: CommandId,
    pub outcome: CommandOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_text: Option<String>,
}

/// Lifecycle state of a pipeline execution (`N157`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionState {
    Queued,
    Running,
    WaitingCheckpoint,
    Paused,
    Stopped,
    Completed,
    Failed,
}

/// Sequenced application state-change event (`N157`, `N167`).
///
/// Named `AppEventV1` to avoid colliding with `ikore_core::AppEvent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppEventV1 {
    pub sequence: u64,
    pub occurred_at_unix_ms: i64,
    pub event: AppEventKind,
}

impl AppEventV1 {
    /// Validates embedded run references, loop round states, and command receipt codes (`N157`, `N167`).
    pub fn validate(&self) -> Vec<ContractViolation> {
        let mut violations = Vec::new();
        match &self.event {
            AppEventKind::ExecutionStateChanged { .. } | AppEventKind::AgentRenamed { .. } => {}
            AppEventKind::AgentRunStarted { run } | AppEventKind::AgentRunFinished { run, .. } => {
                violations.extend(run.validate("event.run"));
            }
            AppEventKind::LoopRoundStarted { state } => {
                violations.extend(state.validate("event.state"));
            }
            AppEventKind::CommandReceipt { receipt } => {
                if let CommandOutcome::Rejected { code } = &receipt.outcome
                    && code.trim().is_empty()
                {
                    violations.push(ContractViolation::new(
                        "app_commands.rejected_code_empty",
                        "event.receipt.outcome.code",
                        "A rejected command receipt must carry a non-empty rejection `code`.",
                    ));
                }
                if let Some(text) = &receipt.receipt_text
                    && text.len() > MAX_TEXT_BYTES
                {
                    violations.push(ContractViolation::new(
                        "app_commands.text_too_long",
                        "event.receipt.receiptText",
                        format!("Receipt text cannot exceed {MAX_TEXT_BYTES} bytes."),
                    ));
                }
            }
        }
        violations
    }
}

/// Initial catalog of named application events (`N157`, `N167`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum AppEventKind {
    #[serde(rename = "execution.state_changed")]
    ExecutionStateChanged {
        execution_id: PipelineExecutionId,
        state: ExecutionState,
    },
    #[serde(rename = "agent_run.started")]
    AgentRunStarted { run: AgentRunRef },
    #[serde(rename = "agent_run.finished")]
    AgentRunFinished { run: AgentRunRef, ok: bool },
    #[serde(rename = "loop.round_started")]
    LoopRoundStarted { state: LoopRoundStateV1 },
    #[serde(rename = "agent.renamed")]
    AgentRenamed { rename: AgentRenameV1 },
    #[serde(rename = "command.receipt")]
    CommandReceipt { receipt: CommandReceiptV1 },
}

impl AppEventKind {
    /// Returns the stable wire `name` tag for this event variant.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::ExecutionStateChanged { .. } => "execution.state_changed",
            Self::AgentRunStarted { .. } => "agent_run.started",
            Self::AgentRunFinished { .. } => "agent_run.finished",
            Self::LoopRoundStarted { .. } => "loop.round_started",
            Self::AgentRenamed { .. } => "agent.renamed",
            Self::CommandReceipt { .. } => "command.receipt",
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    reason = "Contract unit tests verify round-trip serialization, tags, and validation."
)]
mod tests {
    use serde_json::json;

    use crate::identity::{
        AgentId, AgentLabel, AgentRenameV1, AgentRunId, AgentRunRef, PipelineExecutionId,
        PipelineId,
    };
    use crate::loop_contract::{
        LoopExhaustedAction, LoopRoundStateV1, LoopSessionMode, LoopTrigger,
    };
    use crate::validation::MAX_TEXT_BYTES;

    use super::{
        AppCommandKind, AppCommandV1, AppEventKind, AppEventV1, CommandId, CommandOrigin,
        CommandOutcome, CommandReceiptV1, ExecutionState,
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

    fn command_envelope(origin: CommandOrigin, command: AppCommandKind) -> AppCommandV1 {
        AppCommandV1 {
            command_id: CommandId::try_new("cmd-1").unwrap(),
            issued_at_unix_ms: 1_700_000_000_000,
            origin,
            command,
        }
    }

    fn event_envelope(event: AppEventKind) -> AppEventV1 {
        AppEventV1 {
            sequence: 1,
            occurred_at_unix_ms: 1_700_000_000_100,
            event,
        }
    }

    #[test]
    fn every_command_variant_round_trips_validates_and_matches_name_tag() {
        let exec = PipelineExecutionId::try_new("exec-1").unwrap();
        let pipeline = PipelineId::try_new("implementacao").unwrap();
        let variants = vec![
            AppCommandKind::ExecutionStop {
                execution_id: exec.clone(),
            },
            AppCommandKind::ExecutionPause {
                execution_id: exec.clone(),
            },
            AppCommandKind::ExecutionResume {
                execution_id: exec.clone(),
            },
            AppCommandKind::CheckpointApprove {
                execution_id: exec.clone(),
                checkpoint_id: "cp-1".to_owned(),
            },
            AppCommandKind::CheckpointReject {
                execution_id: exec.clone(),
                checkpoint_id: "cp-1".to_owned(),
                reason: Some("Needs error path test".to_owned()),
            },
            AppCommandKind::QuestionAnswer {
                execution_id: exec,
                question_id: "q-1".to_owned(),
                option_id: Some("opt-a".to_owned()),
                free_text: Some("Run one more round".to_owned()),
            },
            AppCommandKind::LoopResolveExhausted {
                run: sample_run_ref(),
                action: LoopExhaustedAction::MoreRound,
            },
            AppCommandKind::PipelineRun {
                pipeline_id: pipeline,
            },
        ];
        assert_eq!(variants.len(), 8);

        for (index, kind) in variants.into_iter().enumerate() {
            let tag_wire = serde_json::to_value(&kind).unwrap();
            assert_eq!(tag_wire["name"], json!(kind.name()));
            assert_eq!(
                serde_json::from_value::<AppCommandKind>(tag_wire).unwrap(),
                kind
            );

            let origin = match index % 3 {
                0 => CommandOrigin::LocalUi,
                1 => CommandOrigin::CompanionCard,
                _ => CommandOrigin::Remote {
                    device: "notebook-nathan".to_owned(),
                },
            };
            let envelope = AppCommandV1 {
                command_id: CommandId::try_new(format!("cmd-{index}")).unwrap(),
                issued_at_unix_ms: 1_700_000_000_000 + index as i64,
                origin,
                command: kind,
            };
            assert!(
                envelope.validate().is_empty(),
                "valid command failed validate(): {:?}",
                envelope.validate()
            );
            let wire = serde_json::to_value(&envelope).unwrap();
            assert_eq!(
                serde_json::from_value::<AppCommandV1>(wire).unwrap(),
                envelope
            );
        }
    }

    #[test]
    fn every_event_variant_round_trips_validates_and_matches_name_tag() {
        let exec = PipelineExecutionId::try_new("exec-1").unwrap();
        let receipt = CommandReceiptV1 {
            command_id: CommandId::try_new("cmd-dup").unwrap(),
            outcome: CommandOutcome::DuplicateIgnored {
                first_applied_at_unix_ms: 1_700_000_000_500,
            },
            receipt_text: Some("respondida no notebook às 14:32".to_owned()),
        };
        let events = vec![
            AppEventKind::ExecutionStateChanged {
                execution_id: exec,
                state: ExecutionState::WaitingCheckpoint,
            },
            AppEventKind::AgentRunStarted {
                run: sample_run_ref(),
            },
            AppEventKind::AgentRunFinished {
                run: sample_run_ref(),
                ok: true,
            },
            AppEventKind::LoopRoundStarted {
                state: LoopRoundStateV1 {
                    run: sample_run_ref(),
                    trigger: Some(LoopTrigger::HostCheckFailed),
                    session_mode: LoopSessionMode::SameSession,
                    auto_rounds_used: 1,
                    manual_rounds_used: 0,
                },
            },
            AppEventKind::AgentRenamed {
                rename: AgentRenameV1 {
                    agent_id: AgentId::try_new("code").unwrap(),
                    previous_label: AgentLabel::try_new("Cosmic Behavior").unwrap(),
                    new_label: AgentLabel::try_new("Nuvem").unwrap(),
                    renamed_at_unix_ms: 1_700_000_000_900,
                },
            },
            AppEventKind::CommandReceipt { receipt },
        ];
        assert_eq!(events.len(), 6);

        for (index, event) in events.into_iter().enumerate() {
            let tag_wire = serde_json::to_value(&event).unwrap();
            assert_eq!(tag_wire["name"], json!(event.name()));
            assert_eq!(
                serde_json::from_value::<AppEventKind>(tag_wire).unwrap(),
                event
            );

            let envelope = AppEventV1 {
                sequence: index as u64 + 1,
                occurred_at_unix_ms: 1_700_000_001_000 + index as i64,
                event,
            };
            assert!(
                envelope.validate().is_empty(),
                "valid event failed validate(): {:?}",
                envelope.validate()
            );
            let wire = serde_json::to_value(&envelope).unwrap();
            assert_eq!(
                serde_json::from_value::<AppEventV1>(wire).unwrap(),
                envelope
            );
        }
    }

    #[test]
    fn command_validate_rejects_empty_ids_empty_answer_remote_device_text_limit_and_bad_run() {
        let exec = PipelineExecutionId::try_new("exec-1").unwrap();

        let empty_device = command_envelope(
            CommandOrigin::Remote {
                device: "   ".to_owned(),
            },
            AppCommandKind::ExecutionStop {
                execution_id: exec.clone(),
            },
        );
        let violations = empty_device.validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_commands.remote_device_empty");
        assert_eq!(violations[0].path, "origin.device");

        let empty_cp = command_envelope(
            CommandOrigin::LocalUi,
            AppCommandKind::CheckpointApprove {
                execution_id: exec.clone(),
                checkpoint_id: "  ".to_owned(),
            },
        );
        let violations = empty_cp.validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_commands.checkpoint_id_empty");
        assert_eq!(violations[0].path, "command.checkpointId");

        let long_reason = command_envelope(
            CommandOrigin::LocalUi,
            AppCommandKind::CheckpointReject {
                execution_id: exec.clone(),
                checkpoint_id: "cp-1".to_owned(),
                reason: Some("r".repeat(MAX_TEXT_BYTES + 1)),
            },
        );
        let violations = long_reason.validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_commands.text_too_long");
        assert_eq!(violations[0].path, "command.reason");

        let empty_qid = command_envelope(
            CommandOrigin::CompanionCard,
            AppCommandKind::QuestionAnswer {
                execution_id: exec.clone(),
                question_id: "".to_owned(),
                option_id: Some("opt-1".to_owned()),
                free_text: None,
            },
        );
        let violations = empty_qid.validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_commands.question_id_empty");
        assert_eq!(violations[0].path, "command.questionId");

        let empty_answer = command_envelope(
            CommandOrigin::CompanionCard,
            AppCommandKind::QuestionAnswer {
                execution_id: exec.clone(),
                question_id: "q-1".to_owned(),
                option_id: Some("   ".to_owned()),
                free_text: None,
            },
        );
        let violations = empty_answer.validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_commands.answer_empty");
        assert_eq!(violations[0].path, "command");

        let long_free_text = command_envelope(
            CommandOrigin::CompanionCard,
            AppCommandKind::QuestionAnswer {
                execution_id: exec,
                question_id: "q-1".to_owned(),
                option_id: None,
                free_text: Some("f".repeat(MAX_TEXT_BYTES + 1)),
            },
        );
        let violations = long_free_text.validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_commands.text_too_long");
        assert_eq!(violations[0].path, "command.freeText");

        let mut bad_run = sample_run_ref();
        bad_run.run_index = 0;
        bad_run.runs_max = None;
        let resolve_bad_run = command_envelope(
            CommandOrigin::LocalUi,
            AppCommandKind::LoopResolveExhausted {
                run: bad_run,
                action: LoopExhaustedAction::Stop,
            },
        );
        let violations = resolve_bad_run.validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.run_index_zero");
        assert_eq!(violations[0].path, "command.run.runIndex");
    }

    #[test]
    fn event_validate_delegates_run_loop_state_and_checks_rejected_receipt_code() {
        let mut bad_run = sample_run_ref();
        bad_run.run_index = 0;
        bad_run.runs_max = None;
        let run_event = event_envelope(AppEventKind::AgentRunStarted { run: bad_run });
        let violations = run_event.validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "identity.run_index_zero");
        assert_eq!(violations[0].path, "event.run.runIndex");

        let bad_loop_event = event_envelope(AppEventKind::LoopRoundStarted {
            state: LoopRoundStateV1 {
                run: sample_run_ref(),
                trigger: None,
                session_mode: LoopSessionMode::SameSession,
                auto_rounds_used: 1,
                manual_rounds_used: 0,
            },
        });
        let violations = bad_loop_event.validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(
            violations[0].code,
            "loop_contract.round_initial_with_rounds"
        );
        assert_eq!(violations[0].path, "event.state.trigger");

        let empty_rejected_code = event_envelope(AppEventKind::CommandReceipt {
            receipt: CommandReceiptV1 {
                command_id: CommandId::try_new("cmd-rej").unwrap(),
                outcome: CommandOutcome::Rejected {
                    code: "   ".to_owned(),
                },
                receipt_text: None,
            },
        });
        let violations = empty_rejected_code.validate();
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "app_commands.rejected_code_empty");
        assert_eq!(violations[0].path, "event.receipt.outcome.code");
    }

    #[test]
    fn command_id_is_required_duplicates_are_runtime_concern_and_unknowns_are_rejected() {
        let shared_id = CommandId::try_new("cmd-same-1").unwrap();
        let first = AppCommandV1 {
            command_id: shared_id.clone(),
            issued_at_unix_ms: 1_000,
            origin: CommandOrigin::LocalUi,
            command: AppCommandKind::ExecutionPause {
                execution_id: PipelineExecutionId::try_new("exec-1").unwrap(),
            },
        };
        let second = AppCommandV1 {
            command_id: shared_id,
            issued_at_unix_ms: 1_005,
            origin: CommandOrigin::CompanionCard,
            command: AppCommandKind::ExecutionPause {
                execution_id: PipelineExecutionId::try_new("exec-1").unwrap(),
            },
        };
        assert_eq!(first.command_id, second.command_id);
        assert!(first.validate().is_empty());
        assert!(second.validate().is_empty());

        assert!(
            serde_json::from_value::<AppCommandV1>(json!({
                "issuedAtUnixMs": 1000,
                "origin": { "kind": "local_ui" },
                "command": { "name": "execution.stop", "executionId": "exec-1" }
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<AppCommandKind>(json!({
                "name": "execution.teleport",
                "executionId": "exec-1"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<AppEventKind>(json!({
                "name": "execution.exploded",
                "executionId": "exec-1"
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<CommandOrigin>(json!({
                "kind": "local_ui",
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<CommandOrigin>(json!({
                "kind": "companion_card",
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<CommandOutcome>(json!({
                "kind": "applied",
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<CommandReceiptV1>(json!({
                "commandId": "cmd-1",
                "outcome": { "kind": "applied" },
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<AppEventV1>(json!({
                "sequence": 1,
                "occurredAtUnixMs": 100,
                "event": {
                    "name": "execution.state_changed",
                    "executionId": "exec-1",
                    "state": "running"
                },
                "extra": true
            }))
            .is_err()
        );
    }
}
