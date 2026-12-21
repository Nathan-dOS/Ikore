//! Populated V111 -> V112 and V112 -> V113 upgrades with legacy brief and plan data.
#![allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]

use ikore_core::persistence_service::PersistenceService;
use rusqlite::{Connection, params};
use std::fs;

mod v112_migrations {
    use refinery::embed_migrations;
    embed_migrations!("../ikore-core/migrations");
}

fn populated_database(version: i32) -> (tempfile::TempDir, std::path::PathBuf, String) {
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
    v112_migrations::migrations::runner()
        .set_target(refinery::Target::Version(version))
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
         VALUES('feat-v111','p1','Receipts','Send receipts',?1,?2,'2026-12-19T00:00:00Z','2026-12-19T00:00:00Z')",
        params![empty_brief, empty_eval],
    )
    .unwrap();
    db.execute(
        "INSERT INTO pipeline_executions(id,project_id,pipeline_id,storage,relative_path,
             content_sha256,definition_json,trigger_kind,origin,status,created_at,updated_at)
         VALUES('exec-v111','p1','builtin:create-feature','app','builtin:create-feature',
                'sha','{}','manual','developer','running','2026-12-19T00:00:00Z','2026-12-19T00:00:00Z')",
        [],
    )
    .unwrap();
    let v111_models = r#"{"amber":{"backend":"claude","model":"opus"},"compass":{"backend":"claude","model":"opus"},"prumo":{"backend":"claude","model":"haiku"},"sextant":{"backend":"claude","model":"haiku"}}"#;
    let frozen = r#"{"branch":"main","revision":"abc","principles":[],"knownFeatures":[],"knownTasks":[],"inventory":["src/lib.rs"],"greenfield":false}"#;
    db.execute(
        "INSERT INTO forge_creations(id,project_id,feature_id,execution_id,seed_kind,seed_text,
             frozen_json,models_json,budget_tokens,budget_ms,step,created_at,updated_at)
         VALUES('cre-v111','p1','feat-v111','exec-v111','text','Send receipts',?1,?2,400000,2700000,
                'assessment','2026-12-19T00:00:00Z','2026-12-19T00:00:00Z')",
        params![frozen, v111_models],
    )
    .unwrap();
    for (idx, agent) in ["amber", "compass", "prumo", "sextant"]
        .into_iter()
        .enumerate()
    {
        db.execute(
            "INSERT INTO pipeline_node_runs(id,execution_id,agent_id,run_index,agent_version,
                 agent_json,status,created_at,finished_at)
             VALUES(?1,'exec-v111',?2,1,1,'{}','completed','2026-12-19T00:00:00Z','2026-12-19T00:00:01Z')",
            params![format!("run-v111-{idx}"), agent],
        )
        .unwrap();
    }
    let brief_json = r#"{"title":"Receipts","objective":"Send receipts.","audience":"Customers.","behavior":"Emails receipts.","scope":"Email.","exclusions":"","decisions":[],"pendingDecisions":[],"assumptions":[],"suggestedPrerequisites":[],"sources":[]}"#;
    let plan_json = r#"{"criteria":[{"id":"c1","outcome":"Sent in 60s.","why":"Proof.","verify":"Test."}],"tasks":[{"id":"t1","title":"Send email","kind":"feature","description":"Send.","criteria":[{"id":"t1-1","description":"Sent."}],"criterionLinks":["c1"],"dependsOn":[]}],"foundation":false}"#;
    db.execute(
        "INSERT INTO forge_creation_artifacts(creation_id,kind,version,artifact_json,notices_json,execution_run,created_at)
         VALUES('cre-v111','brief',1,?1,'[]','run-v111-0','2026-12-19T00:00:01Z'),
               ('cre-v111','plan',1,?2,'[]','run-v111-1','2026-12-19T00:00:01Z')",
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
fn populated_v111_upgrade_preserves_legacy_approvals_and_rollback_reopens_once() {
    let (data, _root, path) = populated_database(111);
    let before = table_sql(&path);
    {
        let mut db = Connection::open(&path).unwrap();
        db.execute("INSERT INTO forge_creation_plan_reviews(id,creation_id,plan_version,review_version,node_run_id,verdict,summary,review_json,created_at)
            VALUES('review','cre-v111',1,1,'run-v111-2','ok','Approved.','{\"summary\":\"Approved.\",\"findings\":[],\"checklist\":[]}','now')",[]).unwrap();
        db.execute("UPDATE forge_creations SET approved_plan_version=1,approved_brief_version=1 WHERE id='cre-v111'",[]).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute_batch(include_str!(
            "../../ikore-core/migrations/V112__forge_corrective_revisions.sql"
        ))
        .unwrap();
        assert!(
            tx.prepare("SELECT * FROM forge_corrective_revisions")
                .is_ok()
        );
        drop(tx);
    }
    assert_eq!(before, table_sql(&path));
    for _ in 0..2 {
        let service = PersistenceService::initialize(data.path()).unwrap();
        let c = service.feature_creation("cre-v111").unwrap().unwrap();
        assert_eq!(c.approved_versions, Some((1, 1)));
        assert!(c.brief.unwrap().1.stories.is_empty());
        assert!(c.plan.unwrap().1.tasks[0].story_ids.is_empty());
        assert_eq!(c.plan_review.unwrap().1.summary, "Approved.");
        let db = Connection::open(&path).unwrap();
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM forge_corrective_revisions",
                [],
                |row| row.get::<_, u32>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            db.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM refinery_schema_history WHERE version=112",
                [],
                |row| row.get::<_, u32>(0)
            )
            .unwrap(),
            1
        );
    }
    let after = table_sql(&path);
    assert!(before.iter().all(|table| after.contains(table)));
}

#[test]
fn interrupted_v113_does_not_invent_architecture_or_invalidate_existing_work() {
    let (data, _root, path) = populated_database(112);
    let before = table_sql(&path);
    {
        let mut db = Connection::open(&path).unwrap();
        db.execute("UPDATE forge_creations SET approved_plan_version=1,approved_brief_version=1 WHERE id='cre-v111'",[]).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute_batch(include_str!(
            "../../ikore-core/migrations/V113__forge_architecture.sql"
        ))
        .unwrap();
        assert!(
            tx.prepare("SELECT * FROM forge_creation_architecture")
                .is_ok()
        );
        assert!(
            tx.prepare("SELECT * FROM forge_rupture_publications")
                .is_ok()
        );
        drop(tx);
    }
    assert_eq!(before, table_sql(&path));
    for _ in 0..2 {
        let s = PersistenceService::initialize(data.path()).unwrap();
        let c = s.feature_creation("cre-v111").unwrap().unwrap();
        assert_eq!(c.approved_versions, Some((1, 1)));
        assert!(c.architecture.is_none());
        let plan = c.plan.unwrap().1;
        assert!(plan.tasks[0].touched_modules.is_empty());
        assert!(plan.tasks[0].new_dependencies.is_empty());
        assert_eq!(plan.tasks[0].title, "Send email");
        let db = Connection::open(&path).unwrap();
        for (q, want) in [
            ("PRAGMA user_version", 1),
            (
                "SELECT count(*) FROM refinery_schema_history WHERE version=113",
                1,
            ),
            ("SELECT count(*) FROM forge_creation_architecture", 0),
            ("SELECT count(*) FROM forge_ruptures", 0),
            ("SELECT count(*) FROM forge_approved_fits", 0),
            ("SELECT count(*) FROM forge_rupture_publications", 0),
        ] {
            assert_eq!(
                db.query_row(q, [], |r| r.get::<_, i32>(0)).unwrap(),
                want,
                "{q}"
            );
        }
        assert_eq!(
            db.query_row(
                "SELECT status FROM pipeline_executions WHERE id='exec-v111'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "running"
        );
    }
    let after = table_sql(&path);
    assert!(before.iter().all(|t| after.contains(t)));
}

#[test]
fn v114_adds_authority_records_without_inventing_grants_for_old_runs() {
    let (data, _root, path) = populated_database(113);
    Connection::open(&path).unwrap().execute("UPDATE forge_creations SET approved_plan_version=1,approved_brief_version=1 WHERE id='cre-v111'",[]).unwrap();
    let before = table_sql(&path);
    let tables = [
        "pipeline_execution_servers",
        "pipeline_schedule_revisions",
        "pipeline_join_revisions",
        "pipeline_terminal_accounts",
        "star_repair_conflicts",
    ];
    {
        let mut db = Connection::open(&path).unwrap();
        let tx = db.transaction().unwrap();
        let sql = fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../ikore-core/migrations/V114__pipeline_execution_authority.sql"),
        )
        .unwrap();
        tx.execute_batch(&sql).unwrap();
        for table in tables {
            tx.prepare(&format!("SELECT * FROM {table}")).unwrap();
        }
        drop(tx);
    }
    assert_eq!(before, table_sql(&path));
    for _ in 0..2 {
        let service = PersistenceService::initialize(data.path()).unwrap();
        assert_eq!(
            service
                .feature_creation("cre-v111")
                .unwrap()
                .unwrap()
                .approved_versions,
            Some((1, 1))
        );
        let db = Connection::open(&path).unwrap();
        for key in [
            "PRAGMA user_version",
            "SELECT count(*) FROM refinery_schema_history WHERE version=114",
            "SELECT count(*) FROM pipeline_executions WHERE id='exec-v111' AND status='running'",
        ] {
            assert_eq!(db.query_row(key, [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        }
        for table in tables {
            assert_eq!(
                db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                0
            );
        }
    }
    let after = table_sql(&path);
    assert!(before.iter().all(|t| after.contains(t)));
}
