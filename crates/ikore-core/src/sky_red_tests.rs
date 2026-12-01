//! Layer 3 red tests inside `ikore-core` covering `E12` concurrency/bridge/Windows
//! `CREATE_NO_WINDOW`, Sky `docs_stale` transactional emission & crash dedup (`E10`),
//! and retirement of the `DocumentationReconciler` role (`4i`).
//!
//! Every test is marked `#[ignore = "sky-red:<slice>:<id>"]` so normal workspace gates
//! stay green while `scripts/sky-red.ps1` verifies that every test fails for the
//! expected reason. No `ikore-core` production behavior is altered in Layer 3.

use std::path::Path;

use ikore_sky::coordinates::{StarState, StarStateTransition};
use ikore_sky::events::{
    SkyEventCause, SkyEventCauseKind, SkyEventEnvelope, SkyEventKind, build_docs_stale_payload,
    emit_sky_events_and_docs_stale_in_tx, format_docs_stale_subject_id,
};
use ikore_sky::observatory::{ConstellationId, StarId};
use ikore_sky::tools::{build_mcp_bridge_command, verify_mcp_bridge_terminates_with_cli};

use crate::custom_pipelines::{
    CUSTOM_PIPELINE_SCHEMA_VERSION, CanonicalPipelineRole, CustomPipelineDefinitionV1, DomainEvent,
    GateStep, PipelineStep, PipelineTrigger, SaveCustomPipelineOutcome, SaveCustomPipelineRequest,
    parse_definition, validate_definition,
};
use crate::persistence_service::{CreateProjectRequest, PersistenceService};

const RETIRED_RECONCILER_WARNING: &str =
    "This pipeline uses the retired Documentation Reconciler role.";
const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn setup_v79_project_with_docs_stale_listener() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    PersistenceService,
    String,
) {
    let data = tempfile::tempdir().expect("temp data dir");
    let workspace = tempfile::tempdir().expect("temp workspace dir");
    let service = PersistenceService::initialize(data.path()).expect("initialize V79 db");
    let project_id = service
        .create_project(CreateProjectRequest {
            workspace_path: workspace.path().to_string_lossy().into_owned(),
            name: Some("Sky Layer 3 E12 fixture".to_owned()),
        })
        .expect("create project")
        .project
        .id;

    let saved = service
        .save_custom_pipeline(SaveCustomPipelineRequest {
            project_id: project_id.clone(),
            pipeline_id: None,
            expected_version: None,
            scope: None,
            parent_pipeline_id: None,
            name: "Sky stale listener".to_owned(),
            description: "Listens to docs_stale without using retired roles.".to_owned(),
            definition: CustomPipelineDefinitionV1 {
                schema_version: CUSTOM_PIPELINE_SCHEMA_VERSION,
                trigger: PipelineTrigger::DomainEvent {
                    event: DomainEvent::DocsStale,
                    stage: None,
                },
                steps: vec![PipelineStep::Gate(GateStep {
                    id: "inspect-stale".to_owned(),
                    label: "Inspect stale stars".to_owned(),
                    prompt: "Review the stale stars reported by Sky.".to_owned(),
                })],
            },
        })
        .expect("save docs_stale listener");
    assert!(matches!(saved, SaveCustomPipelineOutcome::Saved { .. }));

    (data, workspace, service, project_id)
}

fn two_stale_stars_envelope(project_id: &str) -> SkyEventEnvelope {
    let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
    SkyEventEnvelope {
        event: SkyEventKind::StarsStale,
        project_id: project_id.to_owned(),
        branch_ref: "main".to_owned(),
        head_oid: "deadbeef01".to_owned(),
        generation_seq: 7,
        cause: SkyEventCause {
            kind: SkyEventCauseKind::Publication,
            paths: vec!["src/billing/order.py".to_owned()],
        },
        stars: vec![
            StarStateTransition {
                star_id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()),
                constellation_id: con_id.clone(),
                previous_state: StarState::Verified,
                state: StarState::Stale,
            },
            StarStateTransition {
                star_id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned()),
                constellation_id: con_id,
                previous_state: StarState::Verified,
                state: StarState::Stale,
            },
        ],
    }
}

#[test]
#[ignore = "sky-red:4i:E10"]
fn sky_red_e10_docs_stale_single_outbox_row_per_generation_with_both_stale_stars() {
    let (_data, _ws, service, project_id) = setup_v79_project_with_docs_stale_listener();
    let db = service.connection().expect("db connection");
    let has_outbox_table: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='domain_trigger_outbox')",
            [],
            |row| row.get(0),
        )
        .expect("check V79 domain_trigger_outbox");
    assert!(has_outbox_table);

    let envelope = two_stale_stars_envelope(&project_id);
    let subject_id = format_docs_stale_subject_id(&envelope.branch_ref, envelope.generation_seq);
    assert_eq!(subject_id, "sky:main:7:stars.stale");

    let payload = build_docs_stale_payload(&envelope).expect("stars.stale maps to docs_stale");
    assert_eq!(payload.kind, "domain_event");
    assert_eq!(payload.event, "docs_stale");
    assert_eq!(payload.source, "sky");
    assert_eq!(payload.branch_ref, "main");
    assert_eq!(payload.generation_seq, 7);
    assert_eq!(payload.star_ids.len(), 2);

    let serialized = serde_json::to_string(&payload).expect("serialize docs_stale payload");
    assert!(!serialized.contains("signalId"));
    assert!(!serialized.contains("notePath"));
    assert!(!serialized.contains("codePath"));

    let outcome = emit_sky_events_and_docs_stale_in_tx(&envelope, true, &[]);
    assert_eq!(outcome.sky_event_rows_written, 1);
    assert_eq!(outcome.docs_stale_outbox_rows_written, 1);
    assert_eq!(
        outcome.subject_id.as_deref(),
        Some("sky:main:7:stars.stale")
    );
}

#[test]
#[ignore = "sky-red:4i:E10"]
fn sky_red_e10_docs_stale_no_duplicate_after_crash_preserves_v79_without_unique_index() {
    let (_data, _ws, service, project_id) = setup_v79_project_with_docs_stale_listener();
    let db = service.connection().expect("db connection");

    // Section 12 + Section 2.2: V79 domain_trigger_outbox stays without a unique index on subject_id.
    let unique_subject_indexes: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND tbl_name='domain_trigger_outbox' AND sql LIKE '%UNIQUE%' AND sql LIKE '%subject_id%'",
            [],
            |row| row.get(0),
        )
        .expect("inspect domain_trigger_outbox indexes");
    assert_eq!(
        unique_subject_indexes, 0,
        "V79 domain_trigger_outbox must not add a unique index; dedup runs inside the transaction"
    );

    let envelope = two_stale_stars_envelope(&project_id);
    let subject_id = format_docs_stale_subject_id(&envelope.branch_ref, envelope.generation_seq);
    assert_eq!(subject_id, "sky:main:7:stars.stale");

    // Simulate replay after a crash between generation commit and sky_events/domain_trigger_outbox.
    let replay = emit_sky_events_and_docs_stale_in_tx(&envelope, true, &[subject_id]);
    assert_eq!(
        replay.docs_stale_outbox_rows_written, 0,
        "existing (project_id, 'docs_stale', subject_id) must suppress duplicate row"
    );
}

#[test]
#[ignore = "sky-red:4i:E12"]
fn sky_red_e12_retired_documentation_reconciler_readable_from_json_but_rejected_with_exact_warning()
{
    // Existing persisted JSON containing `documentation_reconciler` must remain deserializable.
    let stored_json = r#"{
        "schemaVersion": 1,
        "trigger": { "kind": "domain_event", "event": "docs_stale" },
        "steps": [
            {
                "kind": "canonical",
                "id": "reconcile-docs",
                "label": "Documentation Reconciler",
                "role": "documentation_reconciler",
                "instructionsAppend": ""
            }
        ]
    }"#;
    let parsed = parse_definition(stored_json).expect("retired role JSON must remain readable");
    assert!(matches!(
        parsed.steps.first(),
        Some(PipelineStep::Canonical(step))
            if step.role == CanonicalPipelineRole::DocumentationReconciler
    ));

    // Slice 4i requirement: execution validation rejects the retired role with the exact warning.
    let errors = validate_definition(&parsed, true);
    assert!(
        errors
            .iter()
            .any(|err| err.message == RETIRED_RECONCILER_WARNING),
        "assertion failed (sky:4i): expected validation error '{RETIRED_RECONCILER_WARNING}', got {errors:?}"
    );

    // Persisted pipeline using the retired role must stay disabled (`!ready`) and refuse execution.
    let (_data, _ws, service, project_id) = setup_v79_project_with_docs_stale_listener();
    let snapshot = service
        .custom_pipelines_snapshot(&project_id)
        .expect("pipelines snapshot");
    if let Some(reconciler_box) = snapshot.pipelines.iter().find(|p| {
        p.definition.steps.iter().any(|step| {
            matches!(
                step,
                PipelineStep::Canonical(c) if c.role == CanonicalPipelineRole::DocumentationReconciler
            )
        })
    }) {
        assert!(!reconciler_box.ready);
        assert_eq!(
            reconciler_box.needs_edit_reason.as_deref(),
            Some(RETIRED_RECONCILER_WARNING)
        );
        let run_err = service
            .start_custom_pipeline_run(&project_id, &reconciler_box.id)
            .expect_err("retired role pipeline must not start");
        assert!(run_err.to_string().contains(RETIRED_RECONCILER_WARNING));
    }
}

#[test]
#[ignore = "sky-red:4e:E1"]
fn sky_red_e1_ikore_mcp_bridge_terminates_when_parent_cli_dies() {
    let spec = build_mcp_bridge_command(
        Path::new("target/debug/ikore-mcp.exe"),
        "ephemeral-256-bit-token",
        r"\\.\pipe\ikore-sky-test-e1",
    );
    assert!(spec.attached_to_process_tree_job);
    assert!(
        spec.argv
            .iter()
            .all(|arg| !arg.contains("ephemeral-256-bit-token")),
        "MCP token must never be passed in argv"
    );

    let terminated = verify_mcp_bridge_terminates_with_cli(&spec)
        .expect("bridge termination verification under ProcessTreeJob");
    assert!(terminated);
}

#[test]
#[ignore = "sky-red:4e:E12"]
fn sky_red_e12_ikore_mcp_launches_with_create_no_window_on_windows() {
    let spec = build_mcp_bridge_command(
        Path::new("target/debug/ikore-mcp.exe"),
        "ephemeral-256-bit-token",
        r"\\.\pipe\ikore-sky-test-win",
    );
    assert_eq!(spec.env_token_key, "IKORE_MCP_TOKEN");
    assert_eq!(spec.env_pipe_key, "IKORE_MCP_PIPE");
    assert_ne!(
        spec.windows_creation_flags & WINDOWS_CREATE_NO_WINDOW,
        0,
        "ikore-mcp launched under a CLI on Windows must set CREATE_NO_WINDOW (0x0800_0000)"
    );
    assert!(spec.attached_to_process_tree_job);
}
