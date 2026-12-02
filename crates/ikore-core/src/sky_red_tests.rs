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
    format_docs_stale_subject_id,
};
use ikore_sky::observatory::{ConstellationId, StarId};
use ikore_sky::tools::{build_mcp_bridge_command, verify_mcp_bridge_terminates_with_cli};
use rusqlite::params;

use crate::custom_pipelines::{
    CUSTOM_PIPELINE_SCHEMA_VERSION, CanonicalPipelineRole, CustomPipelineDefinitionV1, DomainEvent,
    GateStep, PipelineStep, PipelineTrigger, SaveCustomPipelineOutcome, SaveCustomPipelineRequest,
    parse_definition, validate_definition,
};
use crate::persistence_service::{CreateProjectRequest, PersistenceService};
use crate::sky_host::events::{
    emit_sky_events_and_docs_stale_in_tx, replay_unemitted_generation_events_on_startup,
};

const RETIRED_RECONCILER_WARNING: &str =
    "This pipeline uses the retired Documentation Reconciler role.";
const WINDOWS_CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn setup_v79_project(
    with_docs_stale_listener: bool,
) -> (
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

    if with_docs_stale_listener {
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
    }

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
    let (_data, _ws, service, project_id) = setup_v79_project(true);
    let mut db = service.connection().expect("db connection");
    let envelope = two_stale_stars_envelope(&project_id);

    let tx = db.transaction().expect("begin tx");
    emit_sky_events_and_docs_stale_in_tx(&tx, &envelope)
        .expect("emit sky_events and docs_stale in transaction");
    tx.commit().expect("commit tx");

    let mut stmt = db
        .prepare(
            "SELECT project_id, event, subject_id, payload_json
               FROM domain_trigger_outbox
              WHERE project_id = ?1 AND event = 'docs_stale'",
        )
        .expect("prepare outbox query");
    let rows: Vec<(String, String, Option<String>, String)> = stmt
        .query_map([&project_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .expect("query outbox")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect outbox rows");

    assert_eq!(
        rows.len(),
        1,
        "two stale Stars in one generation must produce a single docs_stale outbox row"
    );
    let (row_project_id, row_event, row_subject_id, row_payload_json) = &rows[0];
    assert_eq!(row_project_id, &project_id);
    assert_eq!(row_event, "docs_stale");
    assert_eq!(row_subject_id.as_deref(), Some("sky:main:7:stars.stale"));
    assert_eq!(
        format_docs_stale_subject_id(&envelope.branch_ref, envelope.generation_seq),
        "sky:main:7:stars.stale"
    );

    let payload_json: serde_json::Value =
        serde_json::from_str(row_payload_json).expect("parse outbox payload_json");
    assert_eq!(
        payload_json
            .get("source")
            .and_then(serde_json::Value::as_str),
        Some("sky")
    );
    let star_ids: Vec<&str> = payload_json
        .get("starIds")
        .and_then(serde_json::Value::as_array)
        .expect("starIds array")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert_eq!(star_ids.len(), 2);
    assert!(star_ids.contains(&"star_01JDXK3M9Q7Z4V8B2N6C5T1R0B"));
    assert!(star_ids.contains(&"star_01JDXK3M9Q7Z4V8B2N6C5T1R0C"));
    assert!(payload_json.get("signalId").is_none());
    assert!(payload_json.get("notePath").is_none());
    assert!(payload_json.get("codePath").is_none());

    let pure_payload = build_docs_stale_payload(&envelope).expect("pure docs_stale payload");
    assert_eq!(pure_payload.source, "sky");
    assert_eq!(pure_payload.star_ids.len(), 2);
}

#[test]
#[ignore = "sky-red:4i:E10"]
fn sky_red_e10_docs_stale_no_duplicate_after_crash_preserves_v79_without_unique_index() {
    let (_data, _ws, service, project_id) = setup_v79_project(true);
    let mut db = service.connection().expect("db connection");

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
    let tx = db.transaction().expect("begin tx");
    emit_sky_events_and_docs_stale_in_tx(&tx, &envelope).expect("initial emit in transaction");
    tx.commit().expect("commit initial emit");

    // Simulate startup replay after a crash with generation 7 already committed.
    replay_unemitted_generation_events_on_startup(
        &mut db,
        &project_id,
        "main",
        7,
        std::slice::from_ref(&envelope),
    )
    .expect("startup replay over existing ikore.db");

    let row_count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM domain_trigger_outbox
              WHERE project_id = ?1 AND event = 'docs_stale' AND subject_id = 'sky:main:7:stars.stale'",
            [&project_id],
            |row| row.get(0),
        )
        .expect("count outbox rows after replay");
    assert_eq!(
        row_count, 1,
        "startup replay must not duplicate an already-emitted (project_id, 'docs_stale', subject_id) row"
    );
}

#[test]
#[ignore = "sky-red:4i:E10"]
fn sky_red_e10_docs_stale_rollback_before_commit_leaves_zero_rows() {
    let (_data, _ws, service, project_id) = setup_v79_project(true);
    let mut db = service.connection().expect("db connection");
    let envelope = two_stale_stars_envelope(&project_id);

    // Emit inside a real SQLite transaction and drop it without commit (crash before commit).
    {
        let tx = db.transaction().expect("begin uncommitted tx");
        emit_sky_events_and_docs_stale_in_tx(&tx, &envelope)
            .expect("emit inside uncommitted transaction");
        drop(tx);
    }

    let outbox_rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM domain_trigger_outbox WHERE project_id = ?1 AND event = 'docs_stale'",
            [&project_id],
            |row| row.get(0),
        )
        .expect("count outbox rows after rollback");
    assert_eq!(
        outbox_rows, 0,
        "rolled-back transaction must leave zero rows in domain_trigger_outbox"
    );

    let sky_event_rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sky_events WHERE project_id = ?1 AND branch_ref = 'main' AND generation_seq = 7",
            [&project_id],
            |row| row.get(0),
        )
        .expect("count sky_events rows after rollback");
    assert_eq!(
        sky_event_rows, 0,
        "rolled-back transaction must leave zero rows in sky_events"
    );
}

#[test]
#[ignore = "sky-red:4i:E10"]
fn sky_red_e10_docs_stale_without_listener_writes_sky_events_only() {
    let (_data, _ws, service, project_id) = setup_v79_project(false);
    let mut db = service.connection().expect("db connection");
    let envelope = two_stale_stars_envelope(&project_id);

    let tx = db.transaction().expect("begin tx");
    emit_sky_events_and_docs_stale_in_tx(&tx, &envelope).expect("emit without docs_stale listener");
    tx.commit().expect("commit tx");

    let outbox_rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM domain_trigger_outbox WHERE project_id = ?1 AND event = 'docs_stale'",
            [&project_id],
            |row| row.get(0),
        )
        .expect("count outbox rows without listener");
    assert_eq!(
        outbox_rows, 0,
        "project without docs_stale listener must not enqueue domain_trigger_outbox rows"
    );

    let sky_event_rows: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM sky_events WHERE project_id = ?1 AND branch_ref = 'main' AND generation_seq = 7 AND event = 'stars.stale'",
            [&project_id],
            |row| row.get(0),
        )
        .expect("count sky_events rows without listener");
    assert_eq!(
        sky_event_rows, 1,
        "envelope must still be persisted in sky_events even without a docs_stale listener"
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

    // Seed a pre-4i persisted pipeline directly via SQL (since post-4i save APIs reject the retired role).
    let (_data, _ws, service, project_id) = setup_v79_project(false);
    let retired_pipeline_id = "pipe-retired-reconciler-pre-4i";
    let now = "2026-11-26T00:00:00Z";
    {
        let db = service.connection().expect("db connection");
        db.execute(
            "INSERT INTO custom_pipelines(
                id, scope, project_id, name, description, current_version,
                archived, created_at, updated_at, parent_pipeline_id
             ) VALUES(?1, 'project', ?2, 'Legacy Reconciler', 'Pre-4i fixture', 1, 0, ?3, ?3, NULL)",
            params![retired_pipeline_id, project_id, now],
        )
        .expect("insert pre-4i custom_pipelines row");
        db.execute(
            "INSERT INTO custom_pipeline_versions(
                pipeline_id, version, definition_json, definition_sha256, created_at
             ) VALUES(?1, 1, ?2, ?3, ?4)",
            params![retired_pipeline_id, stored_json, "0".repeat(64), now],
        )
        .expect("insert pre-4i custom_pipeline_versions row");
        db.execute(
            "INSERT INTO custom_pipeline_activations(
                project_id, pipeline_id, position, adopted_version,
                adopted_parent_version, state, needs_edit_reason, created_at, updated_at
             ) VALUES(?1, ?2, 0, 1, NULL, 'ready', NULL, ?3, ?3)",
            params![project_id, retired_pipeline_id, now],
        )
        .expect("insert pre-4i custom_pipeline_activations row");
    }

    let snapshot = service
        .custom_pipelines_snapshot(&project_id)
        .expect("pipelines snapshot");
    let reconciler_box = snapshot
        .pipelines
        .iter()
        .find(|p| p.id == retired_pipeline_id)
        .expect("fixture pipeline with retired role");

    // Slice 4i requirement: execution validation rejects the retired role with the exact warning.
    let errors = validate_definition(&parsed, true);
    assert!(
        errors
            .iter()
            .any(|err| err.message == RETIRED_RECONCILER_WARNING),
        "assertion failed (sky:4i): expected validation error '{RETIRED_RECONCILER_WARNING}', got {errors:?}"
    );

    assert!(
        !reconciler_box.ready,
        "assertion failed (sky:4i): retired role pipeline must be disabled (!ready)"
    );
    assert_eq!(
        reconciler_box.needs_edit_reason.as_deref(),
        Some(RETIRED_RECONCILER_WARNING),
        "assertion failed (sky:4i): retired role pipeline must carry the exact needs_edit_reason"
    );
    let run_err = service
        .start_custom_pipeline_run(&project_id, &reconciler_box.id)
        .expect_err("assertion failed (sky:4i): retired role pipeline must not start");
    assert!(
        run_err.to_string().contains(RETIRED_RECONCILER_WARNING),
        "assertion failed (sky:4i): start_custom_pipeline_run error must include exact warning, got: {run_err}"
    );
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
