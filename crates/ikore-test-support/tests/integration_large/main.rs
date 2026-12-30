#[path = "../composition_support/mod.rs"]
mod composition_support;

#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod antigravity_live_pulsation;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod attestation;
mod brownfield_bf5;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod cli_validation_gate;
mod composition_benchmark;
#[allow(
    clippy::unwrap_used,
    reason = "Integration fixtures fail immediately when host state is invalid"
)]
mod composition_cargo;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod composition_checks;
mod composition_cli;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod composition_failures;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod composition_parallel;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod composition_path_confirmation;
mod composition_pipeline;
mod composition_recipes;
#[allow(
    clippy::unwrap_used,
    reason = "Isolated integration fixture assertions"
)]
mod composition_recovery_context;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod composition_review;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod composition_units;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only fixture helpers fail immediately on invalid isolated setup"
)]
mod composition_validation;
mod coordination_upgrade;
mod corrective_retry;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod custom_pipelines;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod execution_mandate;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only offline usage proof fails immediately on broken fixture setup"
)]
mod f28_4b_usage_proof;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_architecture_close_e2e;
#[cfg(windows)]
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_bench_claude_rehearsal;
#[cfg(windows)]
mod f28_bench_smoke;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_create_feature_e2e;
#[allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]
mod f28_create_feature_prumo_upgrade;
#[allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]
mod f28_create_feature_stories_upgrade;
#[allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]
mod f28_create_feature_upgrade;
#[cfg(windows)]
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_default_pipelines_e2e;
#[allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]
mod f28_default_pipelines_upgrade;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_edit_and_approve;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_implementation_loop;
#[allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]
mod f28_layer3_upgrade;
#[allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]
mod f28_notes_v4_upgrade;
#[allow(
    clippy::unwrap_used,
    reason = "Every probe constructs a known local wire value."
)]
mod f28_offline_limits;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_pipeline_actions_e2e;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_pipeline_calls_e2e;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_pipeline_files_e2e;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_pipeline_loop_e2e;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod f28_pipeline_schedule_e2e;
#[allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]
mod f28_quota_request_upgrade;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only harnesses fail immediately when fixture setup is invalid"
)]
mod f28_quota_usage_request_e2e;
mod git_host;
mod host_lifecycle;
mod host_toolbox;
mod layer2_review_fixes_e2e;
mod learning_worker;
mod mediated_writes;
mod permissions_subagents_mcp_e2e;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod preparation_workflow;
mod prompt_input_inventory;
mod pulsation_m5;
mod quota_fallback_e2e;
mod reserved_exchange_kinds;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod review_brief;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod scope_escalation;
mod serial_upgrade;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod serial_worker;
mod stage_failure_checkpoint;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration suite fails immediately when fixture setup is invalid"
)]
mod stage_verifiers_e2e;
#[allow(
    clippy::unwrap_used,
    reason = "Integration fixtures fail immediately when isolated setup is invalid"
)]
mod terminal_host_integration;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod thinking_budget_ab;
mod token_usage;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod tool_scope_ab;
#[allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod trust_layers;
mod unified_admission;
mod unified_events_recording_fts5_e2e;
#[cfg(windows)]
#[allow(
    clippy::unwrap_used,
    reason = "Test-only fixture helpers fail immediately on invalid isolated setup"
)]
mod voice_runtime;
mod workspace_reading;
