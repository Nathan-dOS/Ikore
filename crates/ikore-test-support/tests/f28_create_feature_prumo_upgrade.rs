//! Feature 28 3F cut 2 schema upgrade (`V110 -> V111`): starts from a populated V110 database
//! containing an active `forge_creations` row whose `models_json` has NO `prumo` key (the V110
//! shape); upgrades additively to V111, verifies legacy `models_json` deserializes cleanly with
//! `prumo == sextant`, preserves every V110 table/row, survives reopen idempotency, and rolls
//! back cleanly if interrupted mid-migration before reapplying on the next start.

#![allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]

use ikore_core::persistence_service::{CreationSeed, CreationStep, PersistenceService};
use rusqlite::{Connection, params};
use std::fs;

mod v111_migrations {
    use refinery::embed_migrations;
    embed_migrations!("../ikore-core/migrations");
}

fn populated_v110_database() -> (tempfile::TempDir, std::path::PathBuf, String) {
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
    v111_migrations::migrations::runner()
        .set_target(refinery::Target::Version(110))
        .run(&mut db)
        .unwrap();
    let ws = workspace.to_string_lossy().into_owned();
    db.execute(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
         VALUES('p1','PrumoUpgrade',?1,'2026-12-19T00:00:00Z','2026-12-19T00:00:00Z')",
        [&ws],
    )
    .unwrap();
    db.execute(
        "INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,model,created_at,updated_at)
         VALUES('p1','integrator','cli_process','claude','opus','2026-12-19T00:00:00Z','2026-12-19T00:00:00Z')",
        [],
    )
    .unwrap();
    let empty_brief = r#"{"objective":"Charge","audience":"Owners","behavior":"Charges","scope":"Payments","exclusions":"","alternatives":[],"decisions":[],"pendingDecisions":[],"criteria":[],"tasks":[],"sources":[],"coverage":"partial","foundation":false}"#;
    let empty_eval = r#"{"value":"","alignment":"","feasibility":"","usability":"","impact":null,"confidence":null,"effort":null}"#;
    db.execute(
        "INSERT INTO forge_features(id,project_id,title,original_idea,brief_json,evaluation_json,created_at,updated_at)
         VALUES('feat-v110','p1','Receipts','Send receipts',?1,?2,'2026-12-19T00:00:00Z','2026-12-19T00:00:00Z')",
        params![empty_brief, empty_eval],
    )
    .unwrap();
    db.execute(
        "INSERT INTO pipeline_executions(id,project_id,pipeline_id,storage,relative_path,
             content_sha256,definition_json,trigger_kind,origin,status,created_at,updated_at)
         VALUES('exec-v110','p1','builtin:create-feature','app','builtin:create-feature',
                'sha','{}','manual','developer','running','2026-12-19T00:00:00Z','2026-12-19T00:00:00Z')",
        [],
    )
    .unwrap();
    // Legacy V110 `models_json` without `"prumo"` must still deserialize cleanly after V111.
    let v110_models = r#"{"amber":{"backend":"claude","model":"opus"},"compass":{"backend":"claude","model":"opus"},"sextant":{"backend":"claude","model":"haiku"}}"#;
    let frozen = r#"{"branch":"main","revision":"abc","principles":[],"knownFeatures":[],"knownTasks":[],"inventory":["src/lib.rs"],"greenfield":false}"#;
    db.execute(
        "INSERT INTO forge_creations(id,project_id,feature_id,execution_id,seed_kind,seed_text,
             frozen_json,models_json,budget_tokens,budget_ms,step,created_at,updated_at)
         VALUES('cre-v110','p1','feat-v110','exec-v110','text','Send receipts',?1,?2,400000,2700000,
                'assessment','2026-12-19T00:00:00Z','2026-12-19T00:00:00Z')",
        params![frozen, v110_models],
    )
    .unwrap();
    // Seed the legacy V110 3-agent node runs (no `prumo` row!) + Brief/Plan v1 so we can verify
    // `change_feature_creation` ("Mudar") works cleanly on upgraded in-flight V110 creations (H3).
    for (idx, agent) in ["amber", "compass", "sextant"].into_iter().enumerate() {
        db.execute(
            "INSERT INTO pipeline_node_runs(id,execution_id,agent_id,run_index,agent_version,
                 agent_json,status,created_at,finished_at)
             VALUES(?1,'exec-v110',?2,1,1,'{}','completed','2026-12-19T00:00:00Z','2026-12-19T00:00:01Z')",
            params![format!("run-v110-{idx}"), agent],
        )
        .unwrap();
    }
    let brief_json = r#"{"title":"Receipts","objective":"Send receipts.","audience":"Customers.","behavior":"Emails receipts.","scope":"Email.","exclusions":"","decisions":[],"pendingDecisions":[],"assumptions":[],"suggestedPrerequisites":[],"sources":[]}"#;
    let plan_json = r#"{"criteria":[{"id":"c1","outcome":"Sent in 60s.","why":"Proof.","verify":"Test."}],"tasks":[{"id":"t1","title":"Send email","kind":"feature","description":"Send.","criteria":[{"id":"t1-1","description":"Sent."}],"criterionLinks":["c1"],"dependsOn":[]}],"foundation":false}"#;
    db.execute(
        "INSERT INTO forge_creation_artifacts(creation_id,kind,version,artifact_json,notices_json,execution_run,created_at)
         VALUES('cre-v110','brief',1,?1,'[]','run-v110-0','2026-12-19T00:00:01Z'),
               ('cre-v110','plan',1,?2,'[]','run-v110-1','2026-12-19T00:00:01Z')",
        params![brief_json, plan_json],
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
fn v110_to_v111_adds_prumo_tables_and_reads_legacy_v110_creations_cleanly() {
    let (data, _workspace, path) = populated_v110_database();
    let before = table_sql(&path);

    let service = PersistenceService::initialize(data.path()).unwrap();
    let legacy = service
        .feature_creation("cre-v110")
        .unwrap()
        .expect("V110 creation must survive V111 upgrade");
    assert_eq!(legacy.models.amber.model, "opus");
    assert_eq!(legacy.models.sextant.model, "haiku");
    assert_eq!(
        legacy.models.prumo.model, "haiku",
        "legacy V110 models_json without prumo falls back to sextant cleanly"
    );
    assert!(legacy.plan_review.is_none());
    assert!(legacy.plan_card_why.is_empty());

    // H3: `change_feature_creation` ("Mudar") on Plan works cleanly on a 3-agent V110 creation
    // that has no `prumo` node run!
    service
        .change_feature_creation("cre-v110", CreationStep::Plan, "Refine tasks after V111.")
        .unwrap();
    assert_eq!(
        service.feature_creation("cre-v110").unwrap().unwrap().step,
        CreationStep::Plan
    );

    // Starting a new creation works immediately with all four agents.
    let fresh = service
        .start_feature_creation(
            "p1",
            CreationSeed::Text {
                text: "Fresh creation after V111.".into(),
            },
        )
        .unwrap();
    assert!(service.feature_creation(&fresh.id).unwrap().is_some());
    drop(service);

    // Reopening is idempotent and leaves every prior table schema intact.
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
            "V111 is additive and keeps {table}"
        );
    }
    for table in [
        "forge_creation_plan_reviews",
        "forge_creation_plan_review_notes",
        "forge_creation_card_note_deliveries",
        "forge_creation_checklist_flags",
    ] {
        assert!(after.iter().any(|(name, _)| name == table), "{table}");
    }
}

#[test]
fn an_interrupted_v111_rolls_back_cleanly_and_applies_on_reopen() {
    let (data, _workspace, path) = populated_v110_database();
    {
        let mut db = Connection::open(&path).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute_batch(
            "CREATE TABLE forge_creation_plan_reviews (id TEXT PRIMARY KEY);
             CREATE TABLE forge_creation_plan_review_notes (creation_id TEXT);",
        )
        .unwrap();
        drop(tx);
    }
    let names: Vec<String> = table_sql(&path).into_iter().map(|(name, _)| name).collect();
    assert!(
        !names
            .iter()
            .any(|name| name == "forge_creation_plan_reviews")
    );

    let service = PersistenceService::initialize(data.path()).unwrap();
    let applied: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM refinery_schema_history WHERE version=111",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(applied, 1);
    assert!(service.feature_creation("cre-v110").unwrap().is_some());
}
