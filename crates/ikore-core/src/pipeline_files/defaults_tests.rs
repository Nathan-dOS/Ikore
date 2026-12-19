#![allow(
    clippy::unwrap_used,
    reason = "Default pipeline tests assert the shipped definitions and their switches."
)]

use super::*;
use crate::persistence_service::CreateProjectRequest;

fn choice(backend: &str) -> DefaultAgentChoice {
    DefaultAgentChoice {
        backend: backend.to_owned(),
        model: "fixture-model".to_owned(),
    }
}
use crate::pipeline_files::execution::StartPipelineOutcome;

fn project() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    PersistenceService,
    String,
) {
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let service = PersistenceService::initialize(data.path()).unwrap();
    let project = service
        .create_project(CreateProjectRequest {
            workspace_path: workspace.path().to_string_lossy().into_owned(),
            name: Some("Defaults".to_owned()),
        })
        .unwrap()
        .project
        .id;
    (data, workspace, service, project)
}

#[test]
fn every_default_is_a_valid_pipeline_a_developer_could_save_as_a_file() {
    for id in DEFAULT_PIPELINES.into_iter().chain(CHARGE_PIPELINES) {
        let file = default_definition(id, Some(&choice("claude"))).unwrap();
        assert!(file.validate().is_empty(), "{id}: {:?}", file.validate());
        if id == CREATE_FEATURE {
            // Amber, Compass, Prumo and Sextant; the Plan (Compass) and the Assessment (Sextant)
            // wait for the developer (`N248`, `N250`).
            assert_eq!(file.agents.len(), 4, "{id}");
            assert!(file.agents[0].permissions.ask_developer, "only Amber asks");
            assert!(
                file.agents[1..]
                    .iter()
                    .all(|agent| !agent.permissions.ask_developer)
            );
            assert!(
                file.agents[1].checkpoint.is_some(),
                "Compass has Plan checkpoint"
            );
            assert!(
                file.agents[2].checkpoint.is_none(),
                "Prumo reviews before Plan checkpoint"
            );
            assert!(
                file.agents[3].checkpoint.is_some(),
                "Sextant has Assessment checkpoint"
            );
            assert!(
                file.agents
                    .iter()
                    .all(|agent| agent.permissions.write_files.folders.is_empty())
            );
        } else {
            assert_eq!(
                file.agents.len(),
                1,
                "{id}: one agent (`N221`, `N225`, `N227`)"
            );
            assert!(
                file.agents[0].checkpoint.is_none(),
                "{id}: no checkpoint by default"
            );
        }
        // The copy a developer edits (`N59`) is a strict file like any other (`N98`).
        let yaml = serde_yaml::to_string(&file).unwrap();
        let parsed = crate::pipeline_files::parse_pipeline_file(yaml.as_bytes()).unwrap();
        assert_eq!(parsed.file, file, "{id}");
        // A file id never collides with a default's id.
        assert!(crate::pipeline_files::registry::validate_pipeline_id(id).is_err());
    }
}

#[test]
fn the_repair_and_the_chart_follow_the_sky_matrix_and_notes_has_no_sky_and_is_silent() {
    let repair = default_definition(STAR_REPAIR, Some(&choice("codex"))).unwrap();
    let sky = repair.agents[0].permissions.sky.as_ref().unwrap();
    assert_eq!(sky.query_limit, Some(6), "`N226`: 6 for the repair");
    assert!(!sky.delete_star_kinds.is_empty(), "`N222`: deletions");
    assert_eq!(repair.agents[0].agent.backend.as_deref(), Some("codex"));
    assert_eq!(
        repair.agents[0].agent.thinking_level,
        DEFAULT_THINKING_LEVEL
    );
    assert!(!repair.silent);

    let chart = default_definition(SKY_CHART, Some(&choice("codex"))).unwrap();
    assert_eq!(
        chart.agents[0]
            .permissions
            .sky
            .as_ref()
            .unwrap()
            .query_limit,
        Some(3),
        "`N226`: 3 for the chart"
    );

    let notes = default_definition(NOTES, Some(&choice("codex"))).unwrap();
    assert!(notes.silent, "`N227`: Notes is silent");
    assert!(
        notes.agents[0].permissions.sky.is_none(),
        "zero Sky (ADR-029)"
    );
    assert!(notes.agents[0].permissions.read_files.folders.is_empty());
    assert!(notes.agents[0].permissions.write_files.folders.is_empty());
    let notes_loop = notes.agents[0].loop_config.as_ref().unwrap();
    assert_eq!(notes_loop.max_auto_rounds, 1, "`N214`: one more answer");
    assert!(notes_loop.triggers.invalid_artifact);
}

#[test]
fn a_default_turned_off_starts_nothing_and_turned_on_starts_again() {
    let (_data, _workspace, service, project) = project();
    let start = |service: &PersistenceService| {
        let mut db = service.connection().unwrap();
        let tx = db.transaction().unwrap();
        let started = start_default_in_tx(
            &tx,
            &project,
            STAR_REPAIR,
            Some(&choice("claude")),
            Some("main"),
            false,
            ExecutionTrigger::Manual,
            Some("{}"),
            "2026-12-18T00:00:00Z",
        )
        .unwrap();
        tx.commit().unwrap();
        started.outcome
    };
    service
        .set_default_pipeline_enabled(&project, STAR_REPAIR, false)
        .unwrap();
    assert!(matches!(
        start(&service),
        StartPipelineOutcome::Refused { .. }
    ));
    assert!(
        !service
            .default_pipelines(&project)
            .unwrap()
            .iter()
            .find(|view| view.pipeline_id == STAR_REPAIR)
            .unwrap()
            .enabled
    );
    service
        .set_default_pipeline_enabled(&project, STAR_REPAIR, true)
        .unwrap();
    let StartPipelineOutcome::Started { execution_id, .. } = start(&service) else {
        panic!("an enabled default starts");
    };
    let execution = service.pipeline_execution(&execution_id).unwrap().unwrap();
    assert_eq!(execution.pipeline_id, STAR_REPAIR);
    assert!(
        service
            .set_default_pipeline_enabled(&project, "star-repair", false)
            .is_err(),
        "only the app's own ids"
    );
}

#[test]
fn a_note_event_left_pending_for_a_retired_template_is_discarded_without_a_run() {
    let (_data, _workspace, service, project) = project();
    let db = service.connection().unwrap();
    // As the Feature 27 app left it: the notes template active and a note event pending.
    db.execute(
        "INSERT INTO custom_pipelines(id, scope, project_id, name, description, current_version,
             archived, created_at, updated_at, parent_pipeline_id, template_key)
         VALUES('builtin-companion-notes', 'global', NULL, 'Companion notes', '', 1, 0, 'before',
                'before', NULL, 'builtin:companion-notes')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipeline_versions(pipeline_id, version, definition_json,
             definition_sha256, created_at)
         VALUES('builtin-companion-notes', 1,
                '{\"schemaVersion\":1,\"trigger\":{\"kind\":\"domain_event\",\"event\":\"note_captured\"},\"steps\":[{\"kind\":\"canonical\",\"id\":\"structure-note\",\"label\":\"Notes Scribe\",\"role\":\"notes_scribe\",\"instructionsAppend\":\"\"}]}',
                'sha', 'before')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipeline_activations(project_id, pipeline_id, position, adopted_version,
             adopted_parent_version, state, needs_edit_reason, created_at, updated_at)
         VALUES(?1, 'builtin-companion-notes', 0, 1, NULL, 'ready', NULL, 'before', 'before')",
        [&project],
    )
    .unwrap();
    db.execute(
        "INSERT INTO domain_trigger_outbox(id, project_id, event, stage, subject_id, payload_json,
             state, created_at)
         VALUES('old-note', ?1, 'note_captured', NULL, 'note', '{}', 'pending', 'before')",
        [&project],
    )
    .unwrap();
    drop(db);
    // The Notes runtime already structured that note; nothing calls the Scribe again.
    assert_eq!(service.dispatch_domain_triggers().unwrap(), 0);
    let db = service.connection().unwrap();
    let (state, reason): (String, Option<String>) = db
        .query_row(
            "SELECT state, discard_reason FROM domain_trigger_outbox WHERE id='old-note'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, "discarded");
    assert_eq!(reason.as_deref(), Some("no_ready_listeners"));
    let runs: i64 = db
        .query_row("SELECT count(*) FROM custom_pipeline_runs", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(runs, 0);
}
