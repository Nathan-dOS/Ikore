#![allow(
    clippy::unwrap_used,
    reason = "Integration and boundary contract tests use deterministic fixtures and assert exact outcomes."
)]

use std::collections::{BTreeMap, HashSet};

use ikore_contracts::{
    AgentId, AgentRunId, CommandId, ContractViolation, PipelineExecutionId, PipelineId,
    app_actions::{
        AppActionKind, CommitActionOutputV1, CommitFailureReason, InboundMessageV1,
        OriginEnvelopeV1, action_contract, validate_replacement_inputs,
    },
    app_commands::{
        AppCommandKind, AppCommandV1, AppEventKind, AppEventV1, CommandOrigin, CommandOutcome,
        CommandReceiptV1, ExecutionState,
    },
    component_tree::{
        COMPONENT_TREE_SCHEMA_VERSION, ComponentTreeV1, ComponentV1, Tone, TreeProfile,
        TreeProvenance,
    },
    custom_pipeline::{StepAgent, StepTransport},
    identity::{AgentLabel, AgentLabelHistoryV1, AgentRenameV1, AgentRunRef, display_label},
    loop_contract::{
        FailedCheckV1, LoopConfigV1, LoopExhaustedAction, LoopFailureDigestV1, LoopRoundStateV1,
        LoopSessionMode, LoopTrigger, LoopTriggersV1, ProtectedCheckFilesV1,
    },
    pipeline_file::{
        AgentBlockV1, AgentLimitsV1, AgentLinkV1, AgentPermissionsV1, AllowedCommandV1,
        ArtifactFormat, ArtifactTypeV1, LinkKind, MAX_LIST_ITEMS, MAX_PIPELINE_FILE_BYTES,
        MAX_TEXT_BYTES, OutputFieldKind, OutputFieldV1, OutputMessageContractV1,
        PIPELINE_FILE_SCHEMA_VERSION, PipelineFileV1, PipelineInputPort, PipelineOutputPort,
        PortTrigger, RetriggerPolicy, check_raw_len,
    },
};
use serde_json::json;

fn cli_step_agent() -> StepAgent {
    StepAgent {
        transport: StepTransport::Cli,
        backend: Some("codex".to_owned()),
        model: Some("gpt-5".to_owned()),
        model_profile: None,
        thinking_level: "default".to_owned(),
        api_route_id: None,
    }
}

#[test]
fn cross_module_f28_workflow_round_trips_through_public_crate_api() {
    let pipeline_id = PipelineId::try_new("implementacao").unwrap();
    let execution_id = PipelineExecutionId::try_new("exec-2026-01").unwrap();
    let author_id = AgentId::try_new("code").unwrap();
    let integrator_id = AgentId::try_new("integrator").unwrap();
    let run_id = AgentRunId::try_new("run-2").unwrap();
    let cmd_id = CommandId::try_new("cmd-001").unwrap();

    let pipeline = PipelineFileV1 {
        schema_version: PIPELINE_FILE_SCHEMA_VERSION,
        name: "Feature 28 Smoke".to_owned(),
        description: Some("End-to-end contract wiring check.".to_owned()),
        retrigger: RetriggerPolicy::Queue,
        always_foreground: false,
        may_exceed_quota: false,
        silent: false,
        max_tokens_per_execution: Some(50_000),
        artifact_types: Vec::new(),
        agents: vec![
            AgentBlockV1 {
                id: author_id.clone(),
                display_name: Some("Nuvem".to_owned()),
                instructions: "Implement the requested contract.".to_owned(),
                agent: cli_step_agent(),
                permissions: AgentPermissionsV1::default(),
                limits: AgentLimitsV1::default(),
                loop_config: Some(LoopConfigV1 {
                    enabled: true,
                    triggers: LoopTriggersV1::default(),
                    session_mode: LoopSessionMode::SameSession,
                    max_auto_rounds: 2,
                    protected_files: ProtectedCheckFilesV1 {
                        patterns: vec!["crates/ikore-contracts/tests/**".to_owned()],
                        lifted_when_task_writes_tests: false,
                    },
                    checks: Vec::new(),
                }),
                fallback: Default::default(),
                produces_summary: false,
                allow_cli_subagents: false,
                checkpoint: None,
                calls: Vec::new(),
            },
            AgentBlockV1 {
                id: integrator_id.clone(),
                display_name: Some("Integrador".to_owned()),
                instructions: "Export the final commit message.".to_owned(),
                agent: cli_step_agent(),
                permissions: AgentPermissionsV1::default(),
                limits: AgentLimitsV1::default(),
                loop_config: None,
                fallback: Default::default(),
                produces_summary: false,
                allow_cli_subagents: false,
                checkpoint: None,
                calls: Vec::new(),
            },
        ],
        links: vec![AgentLinkV1 {
            from: author_id.clone(),
            to: integrator_id.clone(),
            kind: LinkKind::Forward,
            artifact: None,
        }],
        input: PipelineInputPort {
            delivery: vec![author_id.clone()],
            hidden_from: Vec::new(),
            trigger: PortTrigger::AppAction {
                action: AppActionKind::Commit,
            },
            inputs: ["executionFiles", "patch", "branch", "suggestedMessage"]
                .map(String::from)
                .to_vec(),
        },
        output: Some(PipelineOutputPort {
            exporters: vec![integrator_id.clone()],
            message: OutputMessageContractV1 {
                fields: vec![OutputFieldV1 {
                    name: "summary".to_owned(),
                    kind: OutputFieldKind::Text,
                    required: true,
                }],
            },
        }),
        actions: Vec::new(),
        max_hops: None,
    };
    assert!(pipeline.validate().is_empty());

    // Verify commit action replacement contract and hook failure invariant.
    let commit_contract = action_contract(AppActionKind::Commit).unwrap();
    let declared: Vec<String> = commit_contract
        .input_names
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    assert!(validate_replacement_inputs(AppActionKind::Commit, &declared).is_empty());

    let origin = OriginEnvelopeV1::new(
        pipeline_id,
        execution_id.clone(),
        integrator_id,
        1_700_000_000_000,
    );
    assert_eq!(origin.sent_at_unix_ms(), 1_700_000_000_000);
    let mut fields = BTreeMap::new();
    fields.insert(
        "result".to_owned(),
        serde_json::to_value(CommitActionOutputV1::Failed {
            reason: CommitFailureReason::HookFailed,
            detail: "pre-commit hook failed".to_owned(),
        })
        .unwrap(),
    );
    let inbound = InboundMessageV1::new(origin, fields);
    assert!(inbound.validate().is_empty());
    assert_eq!(inbound.origin().sent_at_unix_ms(), 1_700_000_000_000);
    assert!(inbound.fields().contains_key("result"));
    assert_eq!(
        serde_json::from_value::<InboundMessageV1>(serde_json::to_value(&inbound).unwrap())
            .unwrap(),
        inbound
    );

    // Loop round state + failure digest + command + event round-trip.
    let run_ref = AgentRunRef {
        execution_id: execution_id.clone(),
        agent_id: author_id,
        run_id,
        run_index: 2,
        runs_max: Some(3),
    };
    let digest = LoopFailureDigestV1 {
        trigger: LoopTrigger::HostCheckFailed,
        failed_tests: vec![FailedCheckV1 {
            name: "f28_contracts::smoke".to_owned(),
            message: "expected 1, got 2".to_owned(),
        }],
        build_error: None,
        artifact_type_diff: None,
        reviewer_opinion: None,
        truncated: false,
    };
    assert!(digest.validate(10).is_empty());

    let round_state = LoopRoundStateV1 {
        run: run_ref.clone(),
        trigger: Some(LoopTrigger::HostCheckFailed),
        session_mode: LoopSessionMode::SameSession,
        auto_rounds_used: 2,
        manual_rounds_used: 0,
    };
    assert!(round_state.auto_rounds_exhausted(pipeline.agents[0].loop_config.as_ref().unwrap()));

    let cmd = AppCommandV1 {
        command_id: cmd_id.clone(),
        issued_at_unix_ms: 1_700_000_000_200,
        origin: CommandOrigin::CompanionCard,
        command: AppCommandKind::LoopResolveExhausted {
            run: run_ref,
            action: LoopExhaustedAction::MoreRound,
        },
    };
    assert_eq!(cmd.command.name(), "loop.resolve_exhausted");
    assert_eq!(
        serde_json::from_value::<AppCommandV1>(serde_json::to_value(&cmd).unwrap()).unwrap(),
        cmd
    );

    let event = AppEventV1 {
        sequence: 7,
        occurred_at_unix_ms: 1_700_000_000_250,
        event: AppEventKind::CommandReceipt {
            receipt: CommandReceiptV1 {
                command_id: cmd_id,
                outcome: CommandOutcome::Applied,
                receipt_text: None,
            },
        },
    };
    assert_eq!(event.event.name(), "command.receipt");
    assert_eq!(
        serde_json::from_value::<AppEventV1>(serde_json::to_value(&event).unwrap()).unwrap(),
        event
    );

    let state_event = AppEventV1 {
        sequence: 8,
        occurred_at_unix_ms: 1_700_000_000_300,
        event: AppEventKind::ExecutionStateChanged {
            execution_id,
            state: ExecutionState::WaitingCheckpoint,
        },
    };
    assert_eq!(
        serde_json::from_value::<AppEventV1>(serde_json::to_value(&state_event).unwrap()).unwrap(),
        state_event
    );
}

#[test]
fn boundary_n98_oversized_payloads_are_refused_and_multiple_violations_are_collected() {
    // Raw file above 256 KiB.
    let raw_violation: ContractViolation = check_raw_len(MAX_PIPELINE_FILE_BYTES + 1).unwrap();
    assert_eq!(raw_violation.code, "pipeline_file.raw_too_large");

    // Multiple simultaneous violations collected in one pass (T6).
    let broken = PipelineFileV1 {
        schema_version: 99,
        name: "Pipeline".to_owned(),
        description: Some("d".repeat(MAX_TEXT_BYTES + 1)),
        retrigger: RetriggerPolicy::Queue,
        always_foreground: false,
        may_exceed_quota: false,
        silent: false,
        max_tokens_per_execution: Some(0),
        artifact_types: Vec::new(),
        agents: vec![AgentBlockV1 {
            id: AgentId::try_new("a1").unwrap(),
            display_name: None,
            instructions: "i".repeat(MAX_TEXT_BYTES + 1),
            agent: cli_step_agent(),
            permissions: AgentPermissionsV1::default(),
            limits: AgentLimitsV1::default(),
            loop_config: None,
            fallback: Default::default(),
            produces_summary: false,
            allow_cli_subagents: false,
            checkpoint: None,
            calls: Vec::new(),
        }],
        links: (0..=MAX_LIST_ITEMS)
            .map(|_| AgentLinkV1 {
                from: AgentId::try_new("a1").unwrap(),
                to: AgentId::try_new("a1").unwrap(),
                kind: LinkKind::Forward,
                artifact: None,
            })
            .collect(),
        input: PipelineInputPort {
            delivery: Vec::new(),
            hidden_from: Vec::new(),
            trigger: PortTrigger::Manual,
            inputs: Vec::new(),
        },
        output: Some(PipelineOutputPort {
            exporters: Vec::new(),
            message: OutputMessageContractV1::default(),
        }),
        actions: Vec::new(),
        max_hops: None,
    };
    let violations = broken.validate();
    let codes: Vec<&str> = violations.iter().map(|v| v.code.as_str()).collect();
    assert!(codes.contains(&"pipeline_file.schema_version_unsupported"));
    assert!(codes.contains(&"pipeline_file.name_reserved"));
    assert!(codes.contains(&"pipeline_file.description_too_long"));
    assert!(codes.contains(&"pipeline_file.max_tokens_must_be_positive"));
    assert!(codes.contains(&"pipeline_file.instructions_too_long"));
    assert!(codes.contains(&"pipeline_file.links_too_many"));
    assert!(codes.contains(&"pipeline_file.input_delivery_empty"));
    assert!(codes.contains(&"pipeline_file.output_exporter_missing"));
}

#[test]
fn boundary_unicode_emojis_and_non_latin_scripts_work_in_agent_names() {
    let agent_id = AgentId::try_new("agent-i18n").unwrap();
    let japanese = AgentLabel::try_new("コード検証エージェント 🛠️").unwrap();
    let arabic = AgentLabel::try_new("مراجع الكود ✨").unwrap();
    let portuguese = AgentLabel::try_new("Prédio 🚀").unwrap();

    let history = AgentLabelHistoryV1 {
        agent_id: agent_id.clone(),
        current: portuguese.clone(),
        renames: vec![
            AgentRenameV1 {
                agent_id: agent_id.clone(),
                previous_label: japanese.clone(),
                new_label: arabic.clone(),
                renamed_at_unix_ms: 100,
            },
            AgentRenameV1 {
                agent_id,
                previous_label: arabic.clone(),
                new_label: portuguese.clone(),
                renamed_at_unix_ms: 200,
            },
        ],
    };

    assert!(history.matches("コード検証"));
    assert!(history.matches("مراجع"));
    assert!(history.matches("prédio"));
    assert_eq!(
        display_label(&portuguese, &japanese),
        "Prédio 🚀 (antes: コード検証エージェント 🛠️)"
    );
}

#[test]
fn boundary_component_tree_rejects_unknown_fields_and_unknown_variants_at_crate_boundary() {
    let valid_tree = ComponentTreeV1 {
        schema_version: COMPONENT_TREE_SCHEMA_VERSION,
        provenance: TreeProvenance::AgentWritten,
        root: vec![ComponentV1::Callout {
            tone: Tone::Ok,
            text: "All checks green".to_owned(),
        }],
    };
    assert!(
        valid_tree
            .validate(TreeProfile::CheckpointReview)
            .is_empty()
    );

    assert!(
        serde_json::from_value::<ComponentTreeV1>(json!({
            "schemaVersion": 1,
            "provenance": "agent_written",
            "root": [
                { "kind": "callout", "tone": "info", "text": "ok", "injected": true }
            ]
        }))
        .is_err()
    );

    assert!(
        serde_json::from_value::<ComponentTreeV1>(json!({
            "schemaVersion": 1,
            "provenance": "agent_written",
            "root": [
                { "kind": "script_tag", "src": "https://invalid.example" }
            ]
        }))
        .is_err()
    );
}

#[test]
fn boundary_single_pipeline_exceeding_every_n98_ceiling_collects_all_expected_codes() {
    let agent_ids: Vec<AgentId> = (0..=MAX_LIST_ITEMS)
        .map(|i| AgentId::try_new(format!("agent-{i}")).unwrap())
        .collect();

    let mut agents: Vec<AgentBlockV1> = agent_ids
        .iter()
        .map(|id| AgentBlockV1 {
            id: id.clone(),
            display_name: None,
            instructions: "Work.".to_owned(),
            agent: cli_step_agent(),
            permissions: AgentPermissionsV1::default(),
            limits: AgentLimitsV1::default(),
            loop_config: None,
            fallback: Default::default(),
            produces_summary: false,
            allow_cli_subagents: false,
            checkpoint: None,
            calls: Vec::new(),
        })
        .collect();

    agents[0].instructions = "i".repeat(MAX_TEXT_BYTES + 1);
    agents[0].permissions.run_commands = (0..=MAX_LIST_ITEMS)
        .map(|i| AllowedCommandV1 {
            executable: format!("cmd-{i}"),
            args: Vec::new(),
        })
        .collect();
    agents[0].permissions.external_mcp = (0..=MAX_LIST_ITEMS).map(|i| format!("mcp-{i}")).collect();
    agents[0].permissions.consult_agents = agent_ids[1..].to_vec();
    agents[0]
        .permissions
        .consult_agents
        .push(agent_ids[1].clone());

    let artifact_types: Vec<ArtifactTypeV1> = (0..=MAX_LIST_ITEMS)
        .map(|i| ArtifactTypeV1 {
            name: format!("art-{i}"),
            format: ArtifactFormat::Text,
            json_schema: None,
        })
        .collect();

    let mut links = Vec::with_capacity(MAX_LIST_ITEMS + 1);
    for i in 1..=MAX_LIST_ITEMS {
        links.push(AgentLinkV1 {
            from: agent_ids[0].clone(),
            to: agent_ids[i].clone(),
            kind: LinkKind::Forward,
            artifact: None,
        });
    }
    links.push(AgentLinkV1 {
        from: agent_ids[1].clone(),
        to: agent_ids[2].clone(),
        kind: LinkKind::Forward,
        artifact: None,
    });

    let broken = PipelineFileV1 {
        schema_version: PIPELINE_FILE_SCHEMA_VERSION,
        name: "All N98 Ceilings".to_owned(),
        description: Some("d".repeat(MAX_TEXT_BYTES + 1)),
        retrigger: RetriggerPolicy::Queue,
        always_foreground: false,
        may_exceed_quota: false,
        silent: false,
        max_tokens_per_execution: None,
        artifact_types,
        agents,
        links,
        input: PipelineInputPort {
            delivery: agent_ids.clone(),
            hidden_from: agent_ids,
            trigger: PortTrigger::Manual,
            inputs: Vec::new(),
        },
        output: None,
        actions: Vec::new(),
        max_hops: None,
    };

    let codes: HashSet<String> = broken.validate().into_iter().map(|v| v.code).collect();
    let expected: HashSet<String> = [
        "pipeline_file.description_too_long",
        "pipeline_file.artifact_types_too_many",
        "pipeline_file.agents_too_many",
        "pipeline_file.instructions_too_long",
        "pipeline_file.list_too_large",
        "pipeline_file.consult_agent_duplicate",
        "pipeline_file.links_too_many",
        "pipeline_file.input_delivery_too_many",
        "pipeline_file.input_delivery_hidden",
        "pipeline_file.input_hidden_from_too_many",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(codes, expected);
}
