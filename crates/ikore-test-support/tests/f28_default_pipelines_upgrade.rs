//! Feature 28 3E (`I61`, `N230`): an installation upgraded from V105 keeps the Feature 27
//! templates it had seeded, with their history, while the default pipelines replace three of
//! them. Nothing is deleted or re-pointed: the retired templates stop listening and say what
//! replaced them. 3F (`I75`) retires `builtin:feature-handoff` the same way: the plan check of
//! "Create feature" runs the readiness check before the approval.

#![allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]

use ikore_contracts::custom_pipeline::{
    REPLACED_HANDOFF_TEMPLATE_WARNING, REPLACED_NOTES_TEMPLATE_WARNING,
    REPLACED_VISUALIZER_TEMPLATE_WARNING, RETIRED_LEARNING_TEMPLATE_WARNING,
};
use ikore_core::persistence_service::PersistenceService;
use rusqlite::{Connection, params};
use std::fs;

mod migrations_v105 {
    use refinery::embed_migrations;
    embed_migrations!("../ikore-core/migrations");
}

/// The four templates as the Feature 27 app seeded them (`2026-11-26`).
const TEMPLATES: [(&str, &str, &str, &str); 4] = [
    (
        "builtin-companion-notes",
        "builtin:companion-notes",
        "Companion notes",
        r#"{"schemaVersion":1,"trigger":{"kind":"domain_event","event":"note_captured"},"steps":[{"kind":"canonical","id":"structure-note","label":"Notes Scribe","role":"notes_scribe","instructionsAppend":""},{"kind":"gate","id":"review-note","label":"Review structured note","prompt":"Review the structured note output and approve or reject."}]}"#,
    ),
    (
        "builtin-checkpoint-visualizer",
        "builtin:checkpoint-visualizer",
        "Checkpoint review notes",
        r#"{"schemaVersion":1,"trigger":{"kind":"domain_event","event":"checkpoint_ready","stage":"Integrator"},"steps":[{"kind":"canonical","id":"visualize-checkpoint","label":"Visualizer","role":"visualizer","instructionsAppend":""}]}"#,
    ),
    (
        "builtin-post-pulsation-learning",
        "builtin:post-pulsation-learning",
        "Post-pulsation learning",
        r#"{"schemaVersion":1,"trigger":{"kind":"default_event","event":"pulsation_done"},"steps":[{"kind":"canonical","id":"extract-learning","label":"Learning agent","role":"learning_agent","instructionsAppend":""},{"kind":"gate","id":"review-learning","label":"Review context insights","prompt":"Review the extracted context insights and approve or reject."}]}"#,
    ),
    (
        "builtin-feature-handoff",
        "builtin:feature-handoff",
        "Feature handoff review",
        r#"{"schemaVersion":1,"trigger":{"kind":"domain_event","event":"feature_approved"},"steps":[{"kind":"canonical","id":"feature-readiness","label":"Feature agent","role":"feature_agent","instructionsAppend":""},{"kind":"gate","id":"confirm-handoff","label":"Confirm handoff notes","prompt":"Review the readiness checklist and approve to complete handoff."}]}"#,
    ),
];

/// A V105 database as the Feature 27 app left it: the four templates seeded, three of them
/// active in a project, a finished run of the notes template and a note event still pending.
fn v105_installation() -> (tempfile::TempDir, std::path::PathBuf) {
    let data = tempfile::tempdir().unwrap();
    let workspace = data.path().join("repo");
    fs::create_dir(&workspace).unwrap();
    let path = data.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    migrations_v105::migrations::runner()
        .set_target(refinery::Target::Version(105))
        .run(&mut db)
        .unwrap();
    db.execute(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
         VALUES('upgrade-project','Upgrade',?1,'before','before')",
        [workspace.to_string_lossy().into_owned()],
    )
    .unwrap();
    for (position, (id, key, name, json)) in TEMPLATES.iter().enumerate() {
        db.execute(
            "INSERT INTO custom_pipelines(id, scope, project_id, name, description, current_version,
                 archived, created_at, updated_at, parent_pipeline_id, template_key)
             VALUES(?1, 'global', NULL, ?2, '', 1, 0, '2026-11-26T00:00:00Z',
                    '2026-11-26T00:00:00Z', NULL, ?3)",
            params![id, name, key],
        )
        .unwrap();
        db.execute(
            "INSERT INTO custom_pipeline_versions(pipeline_id, version, definition_json,
                 definition_sha256, created_at)
             VALUES(?1, 1, ?2, 'sha', '2026-11-26T00:00:00Z')",
            params![id, json],
        )
        .unwrap();
        if *id != "builtin-feature-handoff" {
            db.execute(
                "INSERT INTO custom_pipeline_activations(project_id, pipeline_id, position,
                     adopted_version, adopted_parent_version, state, needs_edit_reason, created_at,
                     updated_at)
                 VALUES('upgrade-project', ?1, ?2, 1, NULL, 'ready', NULL, 'before', 'before')",
                params![id, position],
            )
            .unwrap();
        }
    }
    db.execute(
        "INSERT INTO domain_trigger_outbox(id, project_id, event, stage, subject_id, payload_json,
             state, created_at)
         VALUES('old-note-event', 'upgrade-project', 'note_captured', NULL, 'old-note',
                '{\"kind\":\"domain_event\",\"event\":\"note_captured\",\"noteId\":\"old-note\"}',
                'pending', 'before')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipeline_runs(id, pipeline_id, version, project_id, trigger_kind,
             trigger_payload_json, resolved_definition_json, resolved_sha256, status, current_step,
             created_at, updated_at, finished_at, domain_event_id)
         VALUES('old-notes-run', 'builtin-companion-notes', 1, 'upgrade-project', 'domain_event',
                '{}', ?1, 'sha', 'done', 2, 'before', 'before', 'before', NULL)",
        [TEMPLATES[0].3],
    )
    .unwrap();
    (data, path)
}

#[test]
fn v105_to_v106_keeps_the_feature_27_templates_and_their_history_and_retires_three() {
    let (data, path) = v105_installation();
    // Opened twice: nothing is seeded or migrated a second time.
    drop(PersistenceService::initialize(data.path()).unwrap());
    let service = PersistenceService::initialize(data.path()).unwrap();

    // Nothing is deleted or re-seeded: the four rows and their versions stay as they were.
    let db = Connection::open(&path).unwrap();
    let keys: Vec<String> = db
        .prepare(
            "SELECT template_key FROM custom_pipelines WHERE template_key IS NOT NULL ORDER BY 1",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        keys,
        [
            "builtin:checkpoint-visualizer",
            "builtin:companion-notes",
            "builtin:feature-handoff",
            "builtin:post-pulsation-learning"
        ]
    );

    let snapshot = service
        .custom_pipelines_snapshot("upgrade-project")
        .unwrap();
    // No template is offered for a new activation: 3F retired the handoff.
    let offered: Vec<&str> = snapshot
        .available_globals
        .iter()
        .filter(|global| global.is_builtin)
        .map(|global| global.id.as_str())
        .collect();
    assert!(offered.is_empty(), "{offered:?}");

    // The project's activations stay visible, do not run, and say what replaced them.
    for (id, warning) in [
        ("builtin-companion-notes", REPLACED_NOTES_TEMPLATE_WARNING),
        (
            "builtin-checkpoint-visualizer",
            REPLACED_VISUALIZER_TEMPLATE_WARNING,
        ),
        (
            "builtin-post-pulsation-learning",
            RETIRED_LEARNING_TEMPLATE_WARNING,
        ),
    ] {
        let view = snapshot
            .pipelines
            .iter()
            .find(|pipeline| pipeline.id == id)
            .unwrap_or_else(|| panic!("{id} stays visible"));
        assert!(!view.ready, "{id}");
        assert_eq!(view.needs_edit_reason.as_deref(), Some(warning), "{id}");
        let refused = service
            .start_custom_pipeline_run("upgrade-project", id)
            .unwrap_err();
        assert!(refused.to_string().contains(warning), "{id}: {refused}");
    }

    // The finished run keeps the definition it followed: history never changes meaning.
    let run = service
        .custom_pipeline_run("upgrade-project", "old-notes-run")
        .unwrap();
    assert_eq!(run.pipeline_id, "builtin-companion-notes");
    assert_eq!(
        run.definition.steps.len(),
        2,
        "the Scribe and the gate it had"
    );

    // 3F (`I75`): the handoff no longer runs nor listens to the Forge's approval, and says what
    // replaced it; its row and history stay.
    let refused = service
        .activate_custom_pipeline("upgrade-project", "builtin-feature-handoff")
        .map(|outcome| match outcome {
            ikore_core::custom_pipelines::SaveCustomPipelineOutcome::Saved { pipeline } => {
                assert!(!pipeline.ready, "a retired template never runs");
                pipeline.needs_edit_reason.unwrap_or_default()
            }
            other => format!("{other:?}"),
        })
        .unwrap_or_else(|error| error.to_string());
    assert_eq!(refused, REPLACED_HANDOFF_TEMPLATE_WARNING);

    // The defaults are there, on, beside the developer's own pipelines.
    let defaults: Vec<String> = service
        .default_pipelines("upgrade-project")
        .unwrap()
        .into_iter()
        .filter(|view| view.enabled)
        .map(|view| view.pipeline_id)
        .collect();
    assert_eq!(
        defaults,
        ["builtin:star-repair", "builtin:sky-chart", "builtin:notes"]
    );
}

#[test]
fn a_new_installation_seeds_no_template() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("ikore.db");
    let _service = PersistenceService::initialize(data.path()).unwrap();
    let _again = PersistenceService::initialize(data.path()).unwrap();
    let db = Connection::open(path).unwrap();
    let keys: Vec<String> = db
        .prepare("SELECT template_key FROM custom_pipelines WHERE template_key IS NOT NULL")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(keys.is_empty(), "{keys:?}");
}
