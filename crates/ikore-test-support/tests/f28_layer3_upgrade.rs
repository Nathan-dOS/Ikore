//! Feature 28 Layer 3 schema upgrades: each new migration starts from a database at the
//! previous version holding real rows, keeps them, and survives an interrupted application.
//! The frozen `serial_upgrade.rs` suite stays untouched (`F28-Q44`).

#![allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]

use ikore_core::persistence_service::PersistenceService;
use ikore_core::pipeline_files::registry::{ActivationState, DefinitionState};
use rusqlite::{Connection, params};
use std::fs;

mod layer3_migrations {
    use refinery::embed_migrations;
    embed_migrations!("../ikore-core/migrations");
}

const LEGACY_DEFINITION: &str = r#"{"schemaVersion":1,"trigger":{"kind":"manual"},"steps":[{"kind":"agent","id":"review","label":"Review","instructions":"Review the change.","agent":{"transport":"cli","backend":"codex","model":"gpt-5"},"output":"text"}]}"#;

const DOCS_YAML: &str = "\
schemaVersion: 1
name: Docs
agents:
  - id: writer
    instructions: Write the docs.
    agent: {transport: cli, backend: codex, model: gpt-5}
input: {delivery: [writer], trigger: {kind: manual}}
";

/// A database migrated to `version` with a project and a legacy (Feature 25) pipeline.
fn legacy_database(version: i32) -> (tempfile::TempDir, std::path::PathBuf, String) {
    let data = tempfile::tempdir().unwrap();
    let workspace = data.path().join("repo");
    fs::create_dir(&workspace).unwrap();
    let path = data.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    layer3_migrations::migrations::runner()
        .set_target(refinery::Target::Version(version))
        .run(&mut db)
        .unwrap();
    let workspace_text = workspace.to_string_lossy().into_owned();
    db.execute(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
         VALUES('upgrade-project','Upgrade',?1,'before','before')",
        [&workspace_text],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipelines(id,scope,project_id,name,description,current_version,created_at,updated_at)
         VALUES('legacy-review','project','upgrade-project','Legacy review','',1,'before','before')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipeline_versions(pipeline_id,version,definition_json,definition_sha256,created_at)
         VALUES('legacy-review',1,?1,'sha','before')",
        params![LEGACY_DEFINITION],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipeline_activations(project_id,pipeline_id,position,adopted_version,created_at,updated_at)
         VALUES('upgrade-project','legacy-review',0,1,'before','before')",
        [],
    )
    .unwrap();
    (data, workspace, path.to_string_lossy().into_owned())
}

fn table_sql(path: &str) -> Vec<(String, String)> {
    let db = Connection::open(path).unwrap();
    db.prepare(
        "SELECT name, sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
    )
    .unwrap()
    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

#[test]
fn v95_to_v96_adds_pipeline_definitions_and_keeps_legacy_pipelines_running() {
    let (data, workspace, path) = legacy_database(95);
    let before = table_sql(&path);

    let service = PersistenceService::initialize(data.path()).unwrap();
    // The Feature 25 pipeline is still listed and still adopted (F28-Q41).
    let snapshot = service
        .custom_pipelines_snapshot("upgrade-project")
        .unwrap();
    assert!(
        snapshot
            .pipelines
            .iter()
            .any(|pipeline| pipeline.id == "legacy-review" && pipeline.ready),
        "{:?}",
        snapshot.pipelines
    );
    // The new registry starts empty and discovers files without activating them.
    assert!(
        service
            .scan_pipeline_definitions("upgrade-project")
            .unwrap()
            .is_empty()
    );
    fs::create_dir_all(workspace.join(".ikore/pipelines")).unwrap();
    fs::write(workspace.join(".ikore/pipelines/docs.yaml"), DOCS_YAML).unwrap();
    let views = service
        .scan_pipeline_definitions("upgrade-project")
        .unwrap();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].state, DefinitionState::Valid);
    assert_eq!(views[0].activation, ActivationState::Inactive);
    drop(service);

    // Reopening applies nothing twice.
    drop(PersistenceService::initialize(data.path()).unwrap());
    let after = table_sql(&path);
    for (table, sql) in &before {
        let kept = after
            .iter()
            .find(|(name, _)| name == table)
            .map(|(_, sql)| sql.as_str());
        assert_eq!(
            kept,
            Some(sql.as_str()),
            "V96 is additive and keeps {table}"
        );
    }
    for table in [
        "pipeline_definitions",
        "pipeline_activations",
        "pipeline_label_history",
        "pipeline_app_definitions",
        "project_access_ceilings",
    ] {
        assert!(after.iter().any(|(name, _)| name == table), "{table}");
    }
}

#[test]
fn an_interrupted_v96_leaves_nothing_behind_and_applies_cleanly_on_the_next_start() {
    let (data, _workspace, path) = legacy_database(95);
    {
        // The app dies in the middle of V96: half the statements ran, nothing committed.
        let mut db = Connection::open(&path).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute_batch(
            "CREATE TABLE pipeline_definitions (project_id TEXT, pipeline_id TEXT);
             CREATE TABLE pipeline_activations (project_id TEXT);",
        )
        .unwrap();
        drop(tx);
    }
    let names: Vec<String> = table_sql(&path).into_iter().map(|(name, _)| name).collect();
    assert!(
        !names
            .iter()
            .any(|name| name.starts_with("pipeline_definitions"))
    );

    let service = PersistenceService::initialize(data.path()).unwrap();
    let applied: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM refinery_schema_history WHERE version=96",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(applied, 1);
    assert!(
        service
            .scan_pipeline_definitions("upgrade-project")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn v96_to_v97_adds_executions_and_keeps_definitions_and_their_activation() {
    let (data, workspace, path) = legacy_database(96);
    fs::create_dir_all(workspace.join(".ikore/pipelines")).unwrap();
    fs::write(workspace.join(".ikore/pipelines/docs.yaml"), DOCS_YAML).unwrap();
    {
        let db = Connection::open(&path).unwrap();
        db.execute(
            "INSERT INTO pipeline_definitions(project_id,pipeline_id,storage,relative_path,state,
                 discovered_at,updated_at)
             VALUES('upgrade-project','docs','repository','.ikore/pipelines/docs.yaml','valid',
                 'before','before')",
            [],
        )
        .unwrap();
    }
    let before = table_sql(&path);
    let service = PersistenceService::initialize(data.path()).unwrap();
    let views = service
        .scan_pipeline_definitions("upgrade-project")
        .unwrap();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].state, DefinitionState::Valid);
    assert!(
        service
            .pipeline_executions("upgrade-project", "docs")
            .unwrap()
            .is_empty()
    );
    drop(service);
    drop(PersistenceService::initialize(data.path()).unwrap());
    let after = table_sql(&path);
    for (table, sql) in &before {
        let kept = after
            .iter()
            .find(|(name, _)| name == table)
            .map(|(_, sql)| sql.as_str());
        assert_eq!(
            kept,
            Some(sql.as_str()),
            "V97 is additive and keeps {table}"
        );
    }
    for table in [
        "pipeline_executions",
        "pipeline_node_runs",
        "pipeline_artifacts",
        "pipeline_node_edits",
    ] {
        assert!(after.iter().any(|(name, _)| name == table), "{table}");
    }
}

#[test]
fn v97_to_v98_adds_generic_agents_and_keeps_executions() {
    let (data, _workspace, path) = legacy_database(97);
    {
        let db = Connection::open(&path).unwrap();
        db.execute(
            "INSERT INTO pipeline_executions(id,project_id,pipeline_id,storage,relative_path,
                 content_sha256,definition_json,trigger_kind,origin,status,created_at,updated_at)
             VALUES('old-run','upgrade-project','docs','repository','.ikore/pipelines/docs.yaml',
                 'sha','{}','manual','developer','completed','before','before')",
            [],
        )
        .unwrap();
    }
    let before = table_sql(&path);
    let service = PersistenceService::initialize(data.path()).unwrap();
    assert!(service.generic_agents().unwrap().is_empty());
    drop(service);
    let after = table_sql(&path);
    for (table, sql) in &before {
        let kept = after
            .iter()
            .find(|(name, _)| name == table)
            .map(|(_, sql)| sql.as_str());
        assert_eq!(
            kept,
            Some(sql.as_str()),
            "V98 is additive and keeps {table}"
        );
    }
    let kept: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pipeline_executions WHERE id='old-run'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 1);
    for table in [
        "generic_agents",
        "generic_agent_links",
        "pipeline_agent_model_choices",
    ] {
        assert!(after.iter().any(|(name, _)| name == table), "{table}");
    }
}

#[test]
fn v98_to_v99_adds_conversion_intents_and_keeps_the_legacy_box() {
    let (data, _workspace, path) = legacy_database(98);
    let before = table_sql(&path);
    let service = PersistenceService::initialize(data.path()).unwrap();
    let preview = service
        .preview_legacy_export("upgrade-project", "legacy-review")
        .unwrap();
    assert_eq!(preview.pipeline_id, "legacy-review");
    assert!(
        preview.unrepresentable.is_empty(),
        "{:?}",
        preview.unrepresentable
    );
    drop(service);
    let after = table_sql(&path);
    for (table, sql) in &before {
        let kept = after
            .iter()
            .find(|(name, _)| name == table)
            .map(|(_, sql)| sql.as_str());
        assert_eq!(
            kept,
            Some(sql.as_str()),
            "V99 is additive and keeps {table}"
        );
    }
    assert!(
        after
            .iter()
            .any(|(name, _)| name == "legacy_pipeline_exports")
    );
}

#[test]
fn v99_to_v101_adds_the_loop_tables_and_keeps_every_existing_table() {
    let (data, _workspace, path) = legacy_database(99);
    let before = table_sql(&path);
    let service = PersistenceService::initialize(data.path()).unwrap();
    drop(service);
    let after = table_sql(&path);
    for (table, sql) in &before {
        let kept = after
            .iter()
            .find(|(name, _)| name == table)
            .map(|(_, sql)| sql.as_str());
        assert_eq!(
            kept,
            Some(sql.as_str()),
            "V100 and V101 are additive and keep {table}"
        );
    }
    for table in [
        "pipeline_node_loops",
        "pipeline_loop_rounds",
        "pipeline_loop_actions",
        "pipeline_node_waits",
        "stage_budget_loop_reserves",
        "stage_loop_reservations",
    ] {
        assert!(after.iter().any(|(name, _)| name == table), "{table}");
    }
}
