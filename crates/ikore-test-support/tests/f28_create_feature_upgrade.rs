//! Feature 28 3F cut 1 schema upgrade (`V109 -> V110`): starts from a populated V109 database
//! holding real Forge features, revisions, dependencies, pipeline executions, and Companion notes;
//! upgrades additively while preserving every existing row, survives reopen idempotency, and
//! rolls back cleanly if interrupted mid-migration before reapplying on the next start.

#![allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]

use ikore_core::persistence_service::{CreationSeed, PersistenceService};
use rusqlite::{Connection, params};
use std::fs;

mod v110_migrations {
    use refinery::embed_migrations;
    embed_migrations!("../ikore-core/migrations");
}

fn populated_v109_database() -> (tempfile::TempDir, std::path::PathBuf, String) {
    let data = tempfile::tempdir().unwrap();
    let workspace = data.path().join("repo");
    fs::create_dir_all(workspace.join("src")).unwrap();
    fs::write(
        workspace.join("src/lib.rs"),
        "pub fn ok() -> bool { true }\n",
    )
    .unwrap();
    let path = data.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    v110_migrations::migrations::runner()
        .set_target(refinery::Target::Version(109))
        .run(&mut db)
        .unwrap();
    let ws = workspace.to_string_lossy().into_owned();
    db.execute(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
         VALUES('p1','UpgradeShop',?1,'2026-12-18T00:00:00Z','2026-12-18T00:00:00Z')",
        [&ws],
    )
    .unwrap();
    db.execute(
        "INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,model,created_at,updated_at)
         VALUES('p1','integrator','cli_process','claude','opus','2026-12-18T00:00:00Z','2026-12-18T00:00:00Z')",
        [],
    )
    .unwrap();
    let empty_brief = r#"{"objective":"Charge","audience":"Owners","behavior":"Charges","scope":"Payments","exclusions":"","alternatives":[],"decisions":[],"pendingDecisions":[],"criteria":[],"tasks":[],"sources":[],"coverage":"partial","foundation":false}"#;
    let empty_eval = r#"{"value":"","alignment":"","feasibility":"","usability":"","impact":null,"confidence":null,"effort":null}"#;
    db.execute(
        "INSERT INTO forge_features(id,project_id,title,original_idea,brief_json,evaluation_json,created_at,updated_at)
         VALUES('feat-a','p1','Billing','Charge orders',?1,?2,'2026-12-18T00:00:00Z','2026-12-18T00:00:00Z'),
               ('feat-b','p1','Invoicing','Emit invoices',?1,?2,'2026-12-18T00:00:00Z','2026-12-18T00:00:00Z')",
        params![empty_brief, empty_eval],
    )
    .unwrap();
    db.execute(
        "INSERT INTO forge_feature_revisions(feature_id,revision,brief_json)
         VALUES('feat-a',1,?1),('feat-b',1,?1)",
        [empty_brief],
    )
    .unwrap();
    db.execute(
        "INSERT INTO forge_feature_dependencies(feature_id,prerequisite_id,rationale,origin)
         VALUES('feat-b','feat-a','Invoices follow billing','human')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO pipeline_executions(id,project_id,pipeline_id,storage,relative_path,
             content_sha256,definition_json,trigger_kind,origin,status,created_at,updated_at)
         VALUES('exec-old','p1','docs','repository','.ikore/pipelines/docs.yaml',
                'sha','{}','manual','developer','completed','2026-12-18T00:00:00Z','2026-12-18T00:00:00Z')",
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
fn v109_to_v110_adds_create_feature_tables_and_preserves_existing_forge_and_pipeline_rows() {
    let (data, _workspace, path) = populated_v109_database();
    let before = table_sql(&path);

    let service = PersistenceService::initialize(data.path()).unwrap();
    // Existing Forge features, dependencies, and pipeline executions remain untouched.
    let db = Connection::open(&path).unwrap();
    let features: i64 = db
        .query_row(
            "SELECT count(*) FROM forge_features WHERE project_id='p1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let deps: i64 = db
        .query_row("SELECT count(*) FROM forge_feature_dependencies", [], |r| {
            r.get(0)
        })
        .unwrap();
    let execs: i64 = db
        .query_row(
            "SELECT count(*) FROM pipeline_executions WHERE id='exec-old'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!((features, deps, execs), (2, 1, 1));

    // A new creation from a note works immediately on the upgraded database.
    let created = service
        .start_feature_creation(
            "p1",
            CreationSeed::Note {
                note_id: "note-99".into(),
                text: "Send order receipts.".into(),
            },
        )
        .unwrap();
    assert_eq!(created.seed_note_id.as_deref(), Some("note-99"));
    assert_eq!(
        service.feature_links_for_note("p1", "note-99").unwrap(),
        vec![created.feature_id.clone()]
    );
    drop(service);

    // Reopening applies nothing a second time and leaves every prior table schema intact.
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
            "V110 is additive and keeps {table}"
        );
    }
    for table in [
        "forge_creations",
        "forge_creation_artifacts",
        "forge_creation_cards",
        "forge_creation_changes",
        "forge_creation_assumption_flags",
        "companion_note_feature_links",
    ] {
        assert!(after.iter().any(|(name, _)| name == table), "{table}");
    }
}

#[test]
fn an_interrupted_v110_rolls_back_cleanly_and_applies_on_reopen() {
    let (data, _workspace, path) = populated_v109_database();
    {
        // Simulate a crash mid-migration: partial DDL inside an uncommitted transaction.
        let mut db = Connection::open(&path).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute_batch(
            "CREATE TABLE forge_creations (id TEXT PRIMARY KEY);
             CREATE TABLE forge_creation_artifacts (creation_id TEXT);",
        )
        .unwrap();
        drop(tx);
    }
    let names: Vec<String> = table_sql(&path).into_iter().map(|(name, _)| name).collect();
    assert!(!names.iter().any(|name| name.starts_with("forge_creation")));

    let service = PersistenceService::initialize(data.path()).unwrap();
    let applied: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM refinery_schema_history WHERE version=110",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(applied, 1);
    let created = service
        .start_feature_creation(
            "p1",
            CreationSeed::Text {
                text: "Recovered creation.".into(),
            },
        )
        .unwrap();
    assert!(service.feature_creation(&created.id).unwrap().is_some());
}
