use ikore_core::{
    orchestration::ContentSha256,
    persistence_service::{
        ApplyHitlDecisionRequest, CreatePulsationRequest, HitlDecision, PersistenceService,
        PersistenceServiceError, PulsationStage,
    },
};
use ikore_test_support::{LegacyPulseLayout, PulsationFixture};
use rusqlite::{Connection, params};
use std::fs;

mod cli_migrations {
    use refinery::embed_migrations;
    embed_migrations!("../ikore-core/migrations");
}

fn latest_migration_version() -> i64 {
    cli_migrations::migrations::runner()
        .get_migrations()
        .iter()
        .map(|migration| i64::from(migration.version()))
        .max()
        .expect("the embedded migration set is nonempty")
}

/// Columns later migrations add to existing tables. `ADD COLUMN` is additive
/// (no rebuild, no row rewritten), but SQLite writes it into the table's
/// stored definition: a test of an earlier migration compares the table as
/// that migration left it.
const LATER_COLUMNS: [(&str, &str); 6] = [
    (
        "CREATE TABLE terminal_events (",
        // V67, ADR-040 M1.
        ", detail_json TEXT\n  CHECK(detail_json IS NULL OR json_valid(detail_json)), observed_at TEXT",
    ),
    (
        "CREATE TABLE \"cli_agent_configs\" (",
        // V74, configurable CLI silence timeout.
        ", cli_silence_timeout_ms INTEGER\n  CHECK(cli_silence_timeout_ms IS NULL OR cli_silence_timeout_ms BETWEEN 30000 AND 900000)",
    ),
    (
        "CREATE TABLE custom_pipelines (",
        // V79, Feature 27.
        ", template_key TEXT",
    ),
    (
        "CREATE TABLE custom_pipelines (",
        // V95, Feature 28 Layer 2 review (G7).
        ", always_foreground INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "CREATE TABLE custom_pipeline_runs (",
        // V95, Feature 28 Layer 2 review (G7).
        ", origin TEXT NOT NULL DEFAULT 'developer'",
    ),
    (
        "CREATE TABLE jobs (",
        // V91, Feature 28 Sublayer 2A job origin.
        ", origin TEXT NOT NULL DEFAULT 'developer' CHECK(origin IN ('developer','background'))",
    ),
];

fn without_later_columns(sql: &str) -> String {
    LATER_COLUMNS
        .iter()
        .fold(sql.to_owned(), |sql, (table, columns)| {
            if sql.starts_with(table) {
                // The migration file may reach SQLite with either line ending.
                sql.replace(columns, "")
                    .replace(&columns.replace('\n', "\r\n"), "")
            } else {
                sql
            }
        })
}

#[test]
fn v65_to_v66_preserves_legacy_failures_without_inventing_validation_evidence() {
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(65))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('recovery-project','Preserved','C:/fixture-recovery-upgrade','before','before')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version,input_revision,state_version) VALUES('recovery-pulse','recovery-project','Fixture','Test','checkpoint','before','before',4,1,1)",[]).unwrap();
    db.execute("INSERT INTO jobs(id,pulsation_id,project_id,kind,status,created_at,updated_at) VALUES('recovery-job','recovery-pulse','recovery-project','run_stage::Test','interrupted','before','before')",[]).unwrap();
    db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,purpose,input_revision,state_version,producer_job_id) VALUES('recovery-checkpoint','recovery-pulse','Test','waiting','before','before','stage_failure','stage_failure',1,1,'recovery-job')",[]).unwrap();
    db.execute("INSERT INTO stage_failure_requests(checkpoint_id,pulsation_id,job_id,stage,failure_class,allow_retry,allow_revision,revision_stage,error_code,diagnostic,created_at,updated_at) VALUES('recovery-checkpoint','recovery-pulse','recovery-job','Test','validation_failed',0,1,'Code','validation_failed','Original failure','before','before')",[]).unwrap();
    let before: Vec<(String, String)> = db.prepare("SELECT name,sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name").unwrap().query_map([],|row|Ok((row.get(0)?,row.get(1)?))).unwrap().collect::<Result<_,_>>().unwrap();
    drop(db);
    let service = PersistenceService::initialize(data.path()).unwrap();
    assert!(
        service
            .read_stage_failure_detail("recovery-checkpoint")
            .unwrap()
            .validation_context
            .is_none()
    );
    drop(service);
    let _reopened = PersistenceService::initialize(data.path()).unwrap();
    let db = Connection::open(path).unwrap();
    for (table, sql) in before.into_iter().filter(|(table, _)| {
        !REBUILT_BY_V70.contains(&table.as_str())
            && !REBUILT_BY_V75.contains(&table.as_str())
            && !REBUILT_BY_V79.contains(&table.as_str())
            && !REBUILT_BY_V91.contains(&table.as_str())
            && !DROPPED_BY_V85.contains(&table.as_str())
    }) {
        assert_eq!(
            without_later_columns(
                &db.query_row(
                    "SELECT sql FROM sqlite_master WHERE type='table' AND name=?1",
                    [&table],
                    |row| row.get::<_, String>(0)
                )
                .unwrap()
            ),
            sql,
            "additive migration preserves {table}"
        );
    }
    for table in [
        "validation_failure_contexts",
        "validation_failure_recovery_jobs",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            0,
            "legacy evidence is not invented"
        );
    }
    assert_eq!(db.query_row("SELECT diagnostic FROM stage_failure_requests WHERE checkpoint_id='recovery-checkpoint'",[],|row|row.get::<_,String>(0)).unwrap(),"Original failure");
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM refinery_schema_history WHERE version=66",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap(),
        0
    );
}

#[test]
fn v64_to_v65_preserves_resolution_history_and_adds_durable_unsent_drafts() {
    use ikore_core::companion_dock::{CompanionDockItem, CompanionDockLayout, CompanionDraft};
    let data = tempfile::tempdir().unwrap();
    let path = data.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(64))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('dock-project','Preserved','C:/fixture-companion-upgrade','before','before')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version,input_revision,state_version) VALUES('dock-pulse','dock-project','Fixture','SPECIFICATION','checkpoint','before','before',4,1,1)",[]).unwrap();
    db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,purpose,input_revision,state_version) VALUES('dock-checkpoint','dock-pulse','SPECIFICATION','waiting','before','before','clarification','clarification',1,1)",[]).unwrap();
    for (id, provider, model) in [
        ("dock-host", "specification", "host-presented"),
        ("dock-chat", "fixture", "fixture-model"),
    ] {
        db.execute("INSERT INTO chat_conversations(id,project_id,provider_id_snapshot,model_id_snapshot,title,created_at,updated_at) VALUES(?1,'dock-project',?2,?3,'Keep history','before','before')",params![id,provider,model]).unwrap();
    }
    db.execute("INSERT INTO specification_question_sets(id,checkpoint_id,pulsation_id,input_revision,generation,state_version,conversation_id,questions_json) VALUES('dock-set','dock-checkpoint','dock-pulse',1,1,1,'dock-host','[]')",[]).unwrap();
    db.execute("INSERT INTO specification_resolution_conversations(question_set_id,conversation_id,created_at) VALUES('dock-set','dock-chat','before')",[]).unwrap();
    db.execute("INSERT INTO chat_messages(id,conversation_id,ordinal,role,content,status,created_at,updated_at) VALUES('dock-message','dock-chat',0,'user','Preserve original human content.','completed','before','before')",[]).unwrap();
    let history: Vec<(i64, String, String)> = db
        .prepare("SELECT version,name,checksum FROM refinery_schema_history ORDER BY version")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    drop(db);
    let service = PersistenceService::initialize(data.path()).unwrap();
    let layout = CompanionDockLayout {
        open: true,
        conversations: vec![CompanionDockItem {
            topic_id: "decision:checkpoint:dock-checkpoint".into(),
            conversation_id: Some("dock-chat".into()),
            decision_id: Some("checkpoint:dock-checkpoint".into()),
            minimized: false,
        }],
    };
    service
        .save_companion_dock("dock-project", 1, &layout)
        .unwrap();
    service
        .save_companion_draft(
            "dock-project",
            &CompanionDraft {
                topic_id: "dock-chat".into(),
                conversation_id: Some("dock-chat".into()),
                revision: 2,
                content: "Unsent answer 🦀".into(),
                decision_id: Some("checkpoint:dock-checkpoint".into()),
                decision_state_version: Some(1),
            },
        )
        .unwrap();
    drop(service);
    let service = PersistenceService::initialize(data.path()).unwrap();
    let snapshot = service.load_companion_dock("dock-project").unwrap();
    assert_eq!(snapshot.layout, layout);
    assert_eq!(snapshot.drafts[0].content, "Unsent answer 🦀");
    let db = Connection::open(path).unwrap();
    assert_eq!(db.query_row("SELECT conversation_id FROM decision_conversations WHERE decision_id='checkpoint:dock-checkpoint'",[],|row|row.get::<_,String>(0)).unwrap(),"dock-chat");
    assert_eq!(
        db.query_row(
            "SELECT content FROM chat_messages WHERE id='dock-message'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "Preserve original human content."
    );
    let preserved:Vec<(i64,String,String)>=db.prepare("SELECT version,name,checksum FROM refinery_schema_history WHERE version<=64 ORDER BY version").unwrap().query_map([],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap().collect::<Result<_,_>>().unwrap();
    assert_eq!(history, preserved);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM refinery_schema_history WHERE version=65",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn v57_to_v58_adds_canvas_authoring_without_rewriting_drawings_chat_or_history() {
    use ikore_core::companion_drawings::{CanvasSceneV1, CanvasViewportV1};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(57))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('project','Preserved','C:/canvas-authoring-upgrade','before','before')", []).unwrap();
    let scene = serde_json::to_string(&CanvasSceneV1::default()).unwrap();
    let viewport = serde_json::to_string(&CanvasViewportV1::default()).unwrap();
    db.execute("INSERT INTO companion_drawings(id,project_id,title,scene_json,viewport_json,revision,basename,created_at,updated_at) VALUES('drawing','project','Keep me',?1,?2,7,'drawing','before','before')", params![scene, viewport]).unwrap();
    db.execute("INSERT INTO chat_conversations(id,project_id,provider_id_snapshot,model_id_snapshot,title,created_at,updated_at,transport_kind,cli_backend,model_source) VALUES('conversation','project','codex','default','Keep chat','before','before','cli','codex','default')", []).unwrap();
    db.execute("INSERT INTO chat_messages(id,conversation_id,ordinal,role,content,status,created_at,updated_at) VALUES('answer','conversation',0,'assistant','Preserve the explanation.','completed','before','before')", []).unwrap();
    let history: Vec<(i64, String, String)> = db
        .prepare("SELECT version,name,checksum FROM refinery_schema_history ORDER BY version")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    drop(db);
    PersistenceService::initialize(root.path()).unwrap();
    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(path).unwrap();
    let drawing: (String, String, String, u64) = db.query_row("SELECT title,scene_json,viewport_json,revision FROM companion_drawings WHERE id='drawing'", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).unwrap();
    assert_eq!(drawing, ("Keep me".into(), scene, viewport, 7));
    assert_eq!(
        db.query_row(
            "SELECT content FROM chat_messages WHERE id='answer'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "Preserve the explanation."
    );
    let preserved: Vec<(i64, String, String)> = db.prepare("SELECT version,name,checksum FROM refinery_schema_history WHERE version<=57 ORDER BY version").unwrap().query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(history, preserved);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM refinery_schema_history WHERE version=58",
            [],
            |row| row.get::<_, u64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM companion_canvas_requests",
            [],
            |row| row.get::<_, u64>(0)
        )
        .unwrap(),
        0
    );
    let columns: Vec<String> = db
        .prepare("SELECT name FROM pragma_table_info('companion_canvas_requests')")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for forbidden in [
        "api_key",
        "credential",
        "password",
        "access_token",
        "refresh_token",
    ] {
        assert!(columns.iter().all(|column| !column.contains(forbidden)));
    }
    let violations: u64 = db
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(violations, 0);
}

/// V54 rebuilds the three role-checked tables for the Documentation
/// Reconciler (ADR-034 M5); its own test proves their rows survive. The
/// earlier "nothing is rebuilt" checks, which upgrade to the latest version,
/// leave exactly those three out.
fn rebuilt_by_v54(sql: &str) -> bool {
    ["cli_agent_configs", "terminal_slots", "terminal_runs"]
        .iter()
        .any(|table| {
            sql.starts_with(&format!("CREATE TABLE \"{table}\" "))
                || sql.starts_with(&format!("CREATE TABLE {table} "))
        })
}

/// V70 rebuilds the slot and run tables for the `automation` slot kind and
/// the `automation` and `verification` origins, and the API executions for
/// an automation slot as target (feature 25, M2a); the core's
/// `v69_databases_keep_their_slots_runs_and_executions` proves their rows
/// survive. The earlier "nothing is rebuilt" checks leave them out.
const REBUILT_BY_V70: [&str; 3] = ["terminal_slots", "terminal_runs", "llm_route_executions"];

fn rebuilt_by_v70(sql: &str) -> bool {
    REBUILT_BY_V70.iter().any(|table| {
        sql.starts_with(&format!("CREATE TABLE \"{table}\" "))
            || sql.starts_with(&format!("CREATE TABLE {table} "))
    })
}

/// V75 rebuilds `checkpoints`, `stage_failure_requests` and
/// `checkpoint_approval_receipts` to admit stage verifier rejections,
/// `Continue anyway` and `verification_error` checkpoints (feature 25, M4);
/// `v74_to_v75_rebuilds_checkpoint_tables_and_adds_stage_verifiers` proves
/// their rows, indexes, trigger and foreign keys survive. The earlier
/// "nothing is rebuilt" checks leave them out.
const REBUILT_BY_V75: [&str; 3] = [
    "checkpoints",
    "stage_failure_requests",
    "checkpoint_approval_receipts",
];

fn rebuilt_by_v75(sql: &str) -> bool {
    REBUILT_BY_V75.iter().any(|table| {
        sql.starts_with(&format!("CREATE TABLE \"{table}\" "))
            || sql.starts_with(&format!("CREATE TABLE {table} "))
    })
}

/// V79 rebuilds `custom_pipeline_runs` and `custom_pipeline_step_runs` to widen
/// `trigger_kind` and `kind` checks and link `domain_trigger_outbox` (feature 27).
const REBUILT_BY_V79: [&str; 2] = ["custom_pipeline_runs", "custom_pipeline_step_runs"];

fn rebuilt_by_v79(sql: &str) -> bool {
    REBUILT_BY_V79.iter().any(|table| {
        sql.starts_with(&format!("CREATE TABLE \"{table}\" "))
            || sql.starts_with(&format!("CREATE TABLE {table} "))
    })
}

/// V91 rebuilds `runtime_slots` to drop the single-slot `job_class TEXT PRIMARY KEY`
/// constraint for unified multi-project admission (Feature 28 Sublayer 2A, `I21`);
/// `host_lifecycle::v91_migration_backups_bumps_user_version_and_old_format_rejects_writes`
/// verifies row preservation and `user_version` enforcement directly.
const REBUILT_BY_V91: [&str; 1] = ["runtime_slots"];

fn rebuilt_by_v91(sql: &str) -> bool {
    REBUILT_BY_V91.iter().any(|table| {
        sql.starts_with(&format!("CREATE TABLE \"{table}\" "))
            || sql.starts_with(&format!("CREATE TABLE {table} "))
    })
}

/// V85 retires the 16 legacy-only knowledge tables (Sky slice 4i, `4-Q122`).
/// Earlier "nothing is rebuilt" checks upgrade all the way to the latest version,
/// so they exclude these retired tables; `v84_to_v85_...` verifies the drop directly.
const DROPPED_BY_V85: [&str; 16] = [
    "workspace_note_embeddings",
    "embedding_deltas",
    "embedding_sync_state",
    "brownfield_component_sources",
    "brownfield_component_notes",
    "brownfield_enrichment_runs",
    "learning_context_assessments",
    "learning_graph_proposals",
    "context_retrieval_items",
    "context_retrieval_runs",
    "doc_reconciliation_proposals",
    "doc_drift_signals",
    "doc_reconciliation_baselines",
    "doc_reconciliation_blobs",
    "doc_reconciliation_scans",
    "doc_reconciliation_pulsations",
];

fn dropped_by_v85(sql: &str) -> bool {
    DROPPED_BY_V85.iter().any(|table| {
        sql.starts_with(&format!("CREATE TABLE \"{table}\" "))
            || sql.starts_with(&format!("CREATE TABLE {table} "))
    })
}

#[test]
fn v23_cli_and_companion_schema_has_no_credential_columns() {
    let root = tempfile::tempdir().unwrap();
    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(root.path().join("ikore.db")).unwrap();
    let tables = [
        "chat_conversations",
        "chat_model_calls",
        "cli_agent_configs",
        "terminal_slots",
        "terminal_runs",
        "cli_model_catalog_snapshots",
        "cli_model_catalog_entries",
        "companion_agent_output_documents",
    ];
    let forbidden = [
        "api_key",
        "apikey",
        "credential",
        "password",
        "secret",
        "access_token",
        "refresh_token",
        "auth_token",
    ];

    for table in tables {
        let mut statement = db
            .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .unwrap();
        let columns = statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(!columns.is_empty(), "expected V23 table {table}");
        for column in columns {
            let normalized = column.to_ascii_lowercase();
            assert!(
                forbidden.iter().all(|term| !normalized.contains(term)),
                "V23 table {table} exposes forbidden credential column {column}"
            );
        }
    }
}

#[test]
fn v20_to_v24_backfills_slots_and_preserves_terminal_and_chat_history() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(20))
        .run(&mut db)
        .unwrap();
    db.execute(
        "INSERT INTO projects(id,name,workspace_path,is_archived,created_at,updated_at)
         VALUES('project-cli','CLI','C:/fixture-cli',0,'2026-01-01','2026-01-01')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO cli_agent_configs(
           project_id,agent_role,execution_mode,backend,model,thinking_level,
           custom_args_json,custom_risk_ack,version,created_at,updated_at
         ) VALUES('project-cli','backend_agent','cli_process','codex','legacy-model','high',
                  '[]',0,3,'2026-01-01','2026-01-02')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO terminal_runs(
           id,project_id,slot_kind,agent_role,origin,execution_mode,backend,status,
           created_at,updated_at
         ) VALUES('run-cli','project-cli','canonical','backend_agent','manual',
                  'cli_process','codex','completed','2026-01-03','2026-01-03')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO terminal_events(id,run_id,sequence,kind,content,created_at)
         VALUES('event-cli','run-cli',1,'message','preserved','2026-01-03')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO provider_connections(
           id,provider_id,display_name,credential_ref,default_model,enabled,state,
           max_concurrency,version,created_at,updated_at
         ) VALUES('connection-cli','openai','OpenAI fixture','fixture-ref','gpt-fixture',
                  1,'active',1,1,'2026-01-01','2026-01-01')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO chat_conversations(
           id,project_id,connection_id,provider_id_snapshot,model_id_snapshot,title,created_at,updated_at
         ) VALUES('chat-cli','project-cli','connection-cli','openai','gpt-fixture','Fixture chat',
                  '2026-01-01','2026-01-01')",
        [],
    )
    .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(db_path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    for table in ["terminal_model_observations", "llm_model_observations"] {
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |row| row.get::<_, u32>(0),
            )
            .unwrap(),
            1,
            "migration V41 must create {table}"
        );
    }
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('terminal_model_observations') WHERE name='evidence_source'",
            [],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        1,
        "migration V42 must preserve the source of CLI model evidence"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM pragma_table_info('llm_attempts') WHERE name='observed_model'",
            [],
            |row| row.get::<_, u32>(0),
        )
        .unwrap(),
        1,
        "migration V41 must retain the primary observed model on each API attempt"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM terminal_slots
             WHERE project_id='project-cli' AND kind='canonical' AND agent_role='backend_agent'",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT slot_id FROM terminal_runs WHERE id='run-cli'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "canonical:project-cli:backend_agent"
    );
    assert_eq!(
        db.query_row(
            "SELECT content FROM terminal_events WHERE id='event-cli'",
            [],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        "preserved"
    );
    let legacy_selection = db
        .query_row(
            "SELECT model,thinking_level,model_profile,model_source
             FROM cli_agent_configs
             WHERE project_id='project-cli' AND agent_role='backend_agent'",
            [],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(legacy_selection.0.as_deref(), Some("legacy-model"));
    assert_eq!(legacy_selection.1, "high");
    assert_eq!(legacy_selection.2, None);
    assert_eq!(legacy_selection.3, "manual");
    let chat_target = db
        .query_row(
            "SELECT transport_kind,connection_id,model_id_snapshot,cli_backend
             FROM chat_conversations WHERE id='chat-cli'",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(chat_target.0, "api");
    assert_eq!(chat_target.1.as_deref(), Some("connection-cli"));
    assert_eq!(chat_target.2, "gpt-fixture");
    assert_eq!(chat_target.3, None);
}

#[test]
fn v1_to_v24_is_idempotent_and_creates_the_cli_and_companion_schema() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(1))
        .run(&mut db)
        .unwrap();
    drop(db);
    PersistenceService::initialize(root.path()).unwrap();
    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(db_path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE type='table' AND name IN (
               'terminal_slots','terminal_runs','terminal_events',
               'cli_model_catalog_snapshots','cli_model_catalog_entries',
               'companion_agent_output_documents','companion_agent_output_fts'
             )",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        7
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM refinery_schema_history WHERE version=23",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn v9_upgrade_preserves_outputs_checkpoints_and_restorable_wal_backup() {
    let fixture = PulsationFixture::new(LegacyPulseLayout::OneActive);
    let db = fixture.connection();
    db.pragma_update(None, "journal_mode", "WAL").unwrap();
    db.execute("INSERT INTO logs(id,level,message,created_at) VALUES(1,'info','WAL backup proof','2026-08-27')",[]).unwrap();
    let original: String = db
        .query_row(
            "SELECT raw_output FROM agent_run_outputs WHERE id='output-pulse-a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let directory = fixture.database_path().parent().unwrap().to_owned();
    let service = PersistenceService::initialize(&directory).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name IN ('brownfield_symbols','brownfield_edges','brownfield_resolution_state')",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        3
    );
    let edge_columns = db
        .prepare("PRAGMA table_info(brownfield_edges)")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    for required in [
        "reference_key",
        "normalized_reference_json",
        "destination_symbol_key",
        "destination_revision_sha256",
        "resolution_context_sha256",
    ] {
        assert!(edge_columns.iter().any(|column| column == required));
    }
    assert_eq!(
        db.query_row(
            "SELECT raw_output FROM agent_run_outputs WHERE id='output-pulse-a'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        original
    );
    assert_eq!(
        service
            .read_artifact_content("pulse-a", "artifact-pulse-a")
            .unwrap(),
        "# Legacy specification"
    );
    assert_eq!(
        db.query_row(
            "SELECT content_sha256 FROM artifacts WHERE id='artifact-pulse-a'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        ContentSha256::of(b"# Legacy specification").as_str()
    );
    assert_eq!(
        db.query_row(
            "SELECT active_pulsation_id FROM project_pipeline_state WHERE project_id='project-a'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "pulse-a"
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM stage_acceptances", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let backups = fs::read_dir(&directory)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|p| {
            p.file_name()
                .to_string_lossy()
                .starts_with(&ikore_test_support::upgrade_backup_prefix())
        })
        .collect::<Vec<_>>();
    assert_eq!(backups.len(), 1);
    let backup = Connection::open(backups[0].path()).unwrap();
    assert_eq!(
        backup
            .query_row(
                "SELECT MAX(version) FROM refinery_schema_history",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        9
    );
    assert_eq!(
        backup
            .query_row("SELECT message FROM logs WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
        "WAL backup proof"
    );
    assert_eq!(
        backup
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    let c = service.get_hitl_checkpoint("pulse-a").unwrap();
    let updated = service
        .apply_hitl_decision(ApplyHitlDecisionRequest {
            pulsation_id: c.pulsation_id,
            checkpoint_id: c.checkpoint_id,
            expected_state_version: c.state_version,
            decision: HitlDecision::Approve,
            feedback: None,
        })
        .unwrap();
    assert_eq!(updated.pulsation.stage, PulsationStage::Contract);
    assert_eq!(
        db.query_row(
            "SELECT pipeline_version FROM pulsations WHERE id='pulse-a'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    service.recover_interrupted_jobs().unwrap();
    PersistenceService::initialize(&directory).unwrap();
    assert_eq!(
        fs::read_dir(&directory)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|p| p
                .file_name()
                .to_string_lossy()
                .starts_with(&ikore_test_support::upgrade_backup_prefix()))
            .count(),
        1
    );
}

#[test]
fn fifo_is_project_scoped_immutable_and_legacy_multi_owner_is_diagnosed() {
    let fixture = PulsationFixture::new(LegacyPulseLayout::MultipleActive);
    let service =
        PersistenceService::initialize(fixture.database_path().parent().unwrap()).unwrap();
    let db = fixture.connection();
    let rows=db.prepare("SELECT id,queue_sequence FROM pulsations WHERE project_id='project-a' ORDER BY queue_sequence").unwrap().query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?))).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
    assert_eq!(
        rows,
        vec![
            ("pulse-a".into(), 1),
            ("pulse-b".into(), 2),
            ("pulse-c".into(), 3)
        ]
    );
    assert_eq!(
        db.query_row(
            "SELECT queue_sequence FROM pulsations WHERE id='pulse-other'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert!(
        db.execute(
            "UPDATE pulsations SET queue_sequence=20 WHERE id='pulse-a'",
            []
        )
        .is_err()
    );
    let (owner,reason):(Option<String>,String)=db.query_row("SELECT active_pulsation_id,blocking_reason FROM project_pipeline_state WHERE project_id='project-a'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(owner, None);
    assert_eq!(reason, "multiple_legacy_owners");
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM checkpoints WHERE status='waiting'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
    let created = service
        .create_pulsation(CreatePulsationRequest {
            project_id: "project-a".into(),
            feature_name: "New v2 task".into(),
        })
        .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT queue_sequence,pipeline_version FROM pulsations WHERE id=?1",
            [created.pulsation.id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        )
        .unwrap(),
        (4, 2)
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM jobs WHERE kind LIKE '%Learn%'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn ambiguous_legacy_content_is_not_invented_and_missing_checkpoint_is_repaired_once() {
    let fixture = PulsationFixture::new(LegacyPulseLayout::OneActive);
    let db = fixture.connection();
    db.execute(
        "UPDATE artifacts SET content_sha256=?1 WHERE id='artifact-pulse-a'",
        [ContentSha256::of(b"unknown bytes").as_str()],
    )
    .unwrap();
    db.execute("DELETE FROM checkpoints WHERE pulsation_id='pulse-a'", [])
        .unwrap();
    let service =
        PersistenceService::initialize(fixture.database_path().parent().unwrap()).unwrap();
    assert!(
        service
            .read_artifact_content("pulse-a", "artifact-pulse-a")
            .is_err()
    );
    assert_eq!(
        db.query_row(
            "SELECT legacy_adaptation FROM artifacts WHERE id='artifact-pulse-a'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "unavailable_or_ambiguous"
    );
    service.get_hitl_checkpoint("pulse-a").unwrap();
    PersistenceService::initialize(fixture.database_path().parent().unwrap()).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM checkpoints WHERE pulsation_id='pulse-a'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn migration_preserves_conflicting_bindings_until_explicit_versioned_save() {
    use ikore_core::llm::{
        AgentRole, LlmErrorKind, LlmRepository, SqliteLlmRepository,
        UpsertProviderRouteBindingRequest,
    };
    let fixture = PulsationFixture::new(LegacyPulseLayout::TwoQueued);
    let db = fixture.connection();
    for route in ["route-a", "route-b"] {
        db.execute(
            "INSERT INTO provider_routes(id,name,created_at,updated_at) VALUES(?1,?1,'now','now')",
            [route],
        )
        .unwrap();
    }
    for (stage, route) in [("Specification", "route-a"), ("SPECIFICATION", "route-b")] {
        db.execute("INSERT INTO provider_route_bindings(project_id,agent_role,stage,route_id,created_at,updated_at) VALUES('project-a','task_specifier',?1,?2,'now','now')",params![stage,route]).unwrap();
    }
    let service =
        PersistenceService::initialize(fixture.database_path().parent().unwrap()).unwrap();
    let repo = SqliteLlmRepository::new(fixture.database_path());
    assert_eq!(
        repo.resolve_route("project-a", AgentRole::TaskSpecifier, "Specification")
            .unwrap_err()
            .kind,
        LlmErrorKind::RouteConflict
    );
    assert_eq!(
        service
            .list_provider_route_bindings()
            .unwrap()
            .bindings
            .len(),
        2
    );
    service
        .upsert_provider_route_binding(UpsertProviderRouteBindingRequest {
            project_id: "project-a".into(),
            agent_role: "task_specifier".into(),
            stage: "SPECIFICATION".into(),
            route_id: "route-b".into(),
            enabled: Some(true),
            version: Some(1),
        })
        .unwrap();
    assert_eq!(
        service
            .list_provider_route_bindings()
            .unwrap()
            .bindings
            .len(),
        1
    );
    assert_eq!(
        repo.resolve_route("project-a", AgentRole::TaskSpecifier, "Specification")
            .unwrap()
            .id,
        "route-b"
    );
}

#[test]
fn v12_upgrade_backs_up_and_never_replays_historical_learning_intents() {
    use ikore_test_support::{DatabaseVersion, IsolatedTestEnvironment};
    let env = IsolatedTestEnvironment::new();
    env.prepare_database(DatabaseVersion::new(12));
    let db = Connection::open(env.data_dir().join("ikore.db")).unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('old-project','old',?1,'now','now')",[env.workspace_dir().to_str().unwrap()]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version,queue_sequence) VALUES('old-pulse','old-project','done','Integrator','done','now','now',2,1)",[]).unwrap();
    db.execute("INSERT INTO integration_learning_intents(pulsation_id,integration_epoch,report_version,state,created_at) VALUES('old-pulse',1,1,'unavailable','now')",[]).unwrap();
    let service = PersistenceService::initialize(env.data_dir()).unwrap();
    service.recover_interrupted_jobs().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM learning_runs", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT state FROM integration_learning_intents", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "unavailable"
    );
    let backups = fs::read_dir(env.data_dir())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|p| {
            p.file_name()
                .to_string_lossy()
                .starts_with(&ikore_test_support::upgrade_backup_prefix())
        })
        .collect::<Vec<_>>();
    assert_eq!(backups.len(), 1);
    let backup = Connection::open(backups[0].path()).unwrap();
    assert_eq!(
        backup
            .query_row(
                "SELECT MAX(version) FROM refinery_schema_history",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        12
    );
    assert_eq!(
        backup
            .query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
}

#[test]
fn v23_upgrade_preserves_populated_agent_slots_and_legacy_pulsations() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(23))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','Upgrade fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version) VALUES('legacy','p','Legacy work','Code','failed','now','now',2)",[]).unwrap();
    db.execute("INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,thinking_level,custom_args_json,version,created_at,updated_at) VALUES('p','backend_agent','api_direct','codex','high','[]',8,'now','now')",[]).unwrap();
    db.execute("INSERT INTO terminal_slots(id,project_id,kind,agent_role,label,position,archived,created_at,updated_at) VALUES('slot','p','canonical','backend_agent','Code',0,0,'now','now')",[]).unwrap();
    db.execute("INSERT INTO terminal_runs(id,project_id,slot_kind,slot_id,agent_role,origin,execution_mode,status,created_at,updated_at) VALUES('run','p','canonical','slot','backend_agent','manual','api_direct','completed','now','now')",[]).unwrap();
    db.execute("INSERT INTO terminal_events(id,run_id,sequence,kind,content,created_at) VALUES('e','run',1,'message','Existing history','now')",[]).unwrap();
    drop(db);
    PersistenceService::initialize(root.path()).unwrap();
    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(path).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
    assert_eq!(db.query_row("SELECT version FROM cli_agent_configs WHERE project_id='p' AND agent_role='backend_agent'",[],|r|r.get::<_,u32>(0)).unwrap(),8);
    assert_eq!(
        db.query_row(
            "SELECT pipeline_version FROM pulsations WHERE id='legacy'",
            [],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        2
    );
    assert_eq!(
        db.query_row(
            "SELECT content FROM terminal_events WHERE id='e'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "Existing history"
    );
    db.execute("INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,thinking_level,custom_args_json,version,created_at,updated_at) VALUES('p','feature_agent','api_direct','codex','default','[]',1,'now','now')",[]).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM forge_features", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        0,
        "Legacy pulses must never become features implicitly"
    );
}

#[test]
fn line_ending_drift_in_an_applied_migration_is_reconciled() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).unwrap();
    let runner = cli_migrations::migrations::runner();
    runner.run(&mut db).unwrap();

    // Simulate the exact Windows CRLF-checkout bug: the checksum recorded for an
    // applied migration reflects the opposite line-ending convention of the sql
    // currently embedded in the binary.
    let migration = runner
        .get_migrations()
        .iter()
        .find(|m| m.version() == 1)
        .unwrap()
        .clone();
    let sql = migration.sql().unwrap();
    let alt_sql = if sql.contains("\r\n") {
        sql.replace("\r\n", "\n")
    } else {
        sql.replace('\n', "\r\n")
    };
    let alt_checksum = refinery::Migration::unapplied(&migration.to_string(), &alt_sql)
        .unwrap()
        .checksum()
        .to_string();
    db.execute(
        "UPDATE refinery_schema_history SET checksum=?1 WHERE version=1",
        params![alt_checksum],
    )
    .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();

    let db = Connection::open(&db_path).unwrap();
    let stored: String = db
        .query_row(
            "SELECT checksum FROM refinery_schema_history WHERE version=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored, migration.checksum().to_string());
}

#[test]
fn genuinely_altered_migration_checksum_is_never_silently_reconciled() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).unwrap();
    let runner = cli_migrations::migrations::runner();
    runner.run(&mut db).unwrap();

    // A checksum that still parses (refinery requires the stored value to be a valid u64)
    // but matches neither the real content nor either EOL variant of it: a genuine
    // edit/corruption, not a Windows checkout artifact. Reconciliation must leave this
    // untouched so refinery's own tamper detection still fires.
    let real_checksum = runner
        .get_migrations()
        .iter()
        .find(|m| m.version() == 1)
        .unwrap()
        .checksum();
    let bogus_checksum = real_checksum.wrapping_add(1).to_string();
    db.execute(
        "UPDATE refinery_schema_history SET checksum=?1 WHERE version=1",
        params![bogus_checksum],
    )
    .unwrap();
    drop(db);

    match PersistenceService::initialize(root.path()) {
        Err(error) => assert!(matches!(error, PersistenceServiceError::Migration(_))),
        Ok(_) => panic!("expected the genuinely altered checksum to fail initialization"),
    }
}

/// SC-T019: V32 rebuilds `pulsations` and `stage_failure_requests` to admit
/// pipeline v4 and the composed failure classes. A populated V31 database
/// with legacy pulsations in every state must migrate without losing rows,
/// indexes, the FIFO trigger or foreign keys, and the widened CHECKs must
/// admit exactly the new values.
#[test]
fn v31_to_v32_admits_pipeline_v4_and_keeps_legacy_rows_and_constraints() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(31))
        .run(&mut db)
        .unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V31 fixture','C:/fixture','now','now')",[]).unwrap();
    for (id, status, version, sequence) in [
        ("queued", "planning", 2, 1),
        ("running", "running", 3, 2),
        ("parked", "checkpoint", 3, 3),
        ("finished", "done", 2, 4),
    ] {
        db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,queue_sequence,pipeline_version,state_version) VALUES(?1,'p','Legacy','Code',?2,?4,?4,?5,?3,3)",params![id,status,version,now,sequence]).unwrap();
    }
    db.execute("INSERT INTO jobs(id,pulsation_id,kind,status,created_at,updated_at,project_id,input_revision,generation,state_version,idempotency_key) VALUES('job','parked','run_stage::Code','interrupted',?1,?1,'p',1,2,3,'job')",[&now]).unwrap();
    db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,input_revision,state_version,producer_job_id,generation,purpose) VALUES('failure','parked','Code','waiting',?1,?1,'stage_failure',1,3,'job',2,'stage_failure')",[&now]).unwrap();
    db.execute("INSERT INTO stage_failure_requests(checkpoint_id,pulsation_id,job_id,stage,failure_class,allow_retry,allow_revision,revision_stage,error_code,diagnostic,created_at,updated_at) VALUES('failure','parked','job','Code','output_truncated',0,1,'Code','truncated','boom',?1,?1)",[&now]).unwrap();
    let legacy_indexes: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type='index' AND tbl_name IN ('pulsations','stage_failure_requests') AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
    let states: Vec<(String, String, u8, i64)> = db
        .prepare("SELECT id,status,pipeline_version,queue_sequence FROM pulsations ORDER BY queue_sequence")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        states,
        vec![
            ("queued".into(), "planning".into(), 2, 1),
            ("running".into(), "running".into(), 3, 2),
            ("parked".into(), "checkpoint".into(), 3, 3),
            ("finished".into(), "done".into(), 2, 4),
        ]
    );
    let migrated_indexes: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type='index' AND tbl_name IN ('pulsations','stage_failure_requests') AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for index in &legacy_indexes {
        assert!(
            migrated_indexes.contains(index),
            "{index} did not survive the rebuild"
        );
    }
    // The FIFO sequence stays immutable after the rebuild.
    db.execute(
        "UPDATE pulsations SET queue_sequence=9 WHERE id='queued'",
        [],
    )
    .expect_err("pulse_sequence_immutable trigger must survive V32");
    // The legacy failure row is intact and its new columns are empty.
    let legacy: (String, Option<String>, Option<String>) = db
        .query_row(
            "SELECT failure_class,stage_execution_id,allowed_revision_targets_json FROM stage_failure_requests WHERE checkpoint_id='failure'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(legacy, ("output_truncated".into(), None, None));
    // The widened CHECKs admit exactly the new values.
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,queue_sequence,pipeline_version) VALUES('v4','p','Composed','Intake','idle',?1,?1,5,4)",[&now]).expect("pipeline_version 4 is admitted");
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,queue_sequence,pipeline_version) VALUES('v5','p','Unknown','Intake','idle',?1,?1,6,5)",[&now]).expect_err("pipeline_version 5 is refused");
    db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,input_revision,state_version,producer_job_id,generation,purpose) VALUES('composed','parked','Code','waiting',?1,?1,'stage_failure',1,3,'job',3,'stage_failure')",[&now]).unwrap();
    db.execute(r#"INSERT INTO stage_failure_requests(checkpoint_id,pulsation_id,job_id,stage,failure_class,allow_retry,allow_revision,revision_stage,error_code,diagnostic,created_at,updated_at,allowed_revision_targets_json,remaining_budget_json) VALUES('composed','parked','job','Code','contract_conflict',0,1,'Code','contract_conflict','boom',?1,?1,'["Code","SPECIFICATION"]','{"extraInvocations":1}')"#,[&now]).expect("composed failure classes are admitted");
    db.execute(
        "UPDATE stage_failure_requests SET failure_class='made_up' WHERE checkpoint_id='composed'",
        [],
    )
    .expect_err("unknown failure classes stay refused");
    db.execute("UPDATE stage_failure_requests SET allowed_revision_targets_json='not json' WHERE checkpoint_id='composed'", [])
        .expect_err("revision targets must be JSON");
    for table in [
        "composition_policy_snapshots",
        "stage_budget_accounts",
        "stage_executions",
        "stage_work_units",
        "stage_unit_dependencies",
        "stage_unit_ownership",
        "stage_invocation_reservations",
        "stage_work_unit_attempts",
        "host_validation_runs",
        "project_composition_settings",
        "composition_specialty_overrides",
        "project_validation_profiles",
    ] {
        assert!(
            db.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |r| r.get::<_, bool>(0)
            )
            .unwrap(),
            "V32 table {table} is missing"
        );
    }
    for column in [
        "stage_execution_id",
        "work_unit_id",
        "attempt_id",
        "executor_kind",
    ] {
        assert!(
            db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('token_usage_records') WHERE name=?1)", [column], |r| r.get::<_, bool>(0)).unwrap(),
            "token_usage_records.{column} is missing"
        );
    }
    assert!(
        db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('stage_acceptances') WHERE name='stage_execution_id')", [], |r| r.get::<_, bool>(0)).unwrap()
    );
}

/// V35 widens `checkpoints.kind`/`purpose` to admit `path_confirmation` (the
/// ADR-022 clarification-loop preventive HITL gate, P5) via the same
/// `legacy_alter_table` rebuild V27 used; V36 adds
/// `specification_resolution_conversations` (P4). A populated V34 database
/// with one checkpoint of every pre-existing purpose, plus a clarification
/// question set, must migrate without losing rows, indexes or foreign keys,
/// and the widened CHECKs must admit exactly the new value.
#[test]
fn v34_to_v36_admits_path_confirmation_and_keeps_legacy_checkpoints_and_question_sets() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(34))
        .run(&mut db)
        .unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V34 fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,queue_sequence,pipeline_version,state_version) VALUES('parked','p','Legacy','Specification','checkpoint',?1,?1,1,3,3)",[&now]).unwrap();
    for (id, purpose) in [
        ("review", "artifact_review"),
        ("clarify", "clarification"),
        ("fallback", "cli_fallback"),
        ("failure", "stage_failure"),
    ] {
        db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,input_revision,state_version,generation,purpose) VALUES(?1,'parked','Specification','waiting',?2,?2,?3,1,3,1,?3)",params![id,now,purpose]).unwrap();
    }
    db.execute("INSERT INTO chat_conversations(id,project_id,provider_id_snapshot,model_id_snapshot,title,created_at,updated_at) VALUES('conv-legacy','p','specification','host-presented','Specification','now','now')",[]).unwrap();
    db.execute("INSERT INTO specification_question_sets(id,checkpoint_id,pulsation_id,input_revision,generation,state_version,conversation_id,questions_json) VALUES('set-legacy','clarify','parked',1,1,3,'conv-legacy','[]')",[]).unwrap();
    let legacy_indexes: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='checkpoints' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
    let purposes: Vec<String> = db
        .prepare("SELECT purpose FROM checkpoints ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        purposes,
        vec![
            "clarification".to_string(),
            "stage_failure".to_string(),
            "cli_fallback".to_string(),
            "artifact_review".to_string(),
        ]
    );
    let migrated_indexes: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='checkpoints' AND name NOT LIKE 'sqlite_%' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    for index in &legacy_indexes {
        assert!(
            migrated_indexes.contains(index),
            "{index} did not survive the V35 rebuild"
        );
    }
    // The widened CHECK admits exactly the new value, and only that one.
    db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,input_revision,state_version,generation,purpose) VALUES('advisory','parked','Intake','waiting',?1,?1,'path_confirmation',1,3,2,'path_confirmation')",[&now]).expect("path_confirmation is admitted");
    db.execute(
        "UPDATE checkpoints SET purpose='made_up' WHERE id='advisory'",
        [],
    )
    .expect_err("unknown purposes stay refused");
    // The pre-existing question set survived and can now anchor a resolution conversation (P4/M5).
    db.execute("INSERT INTO chat_conversations(id,project_id,provider_id_snapshot,model_id_snapshot,title,created_at,updated_at) VALUES('conv-resolution','p','openai','gpt-fixture','Resolution','now','now')",[]).unwrap();
    db.execute("INSERT INTO specification_resolution_conversations(question_set_id,conversation_id,created_at) VALUES('set-legacy','conv-resolution','now')",[]).expect("resolution conversation links to the surviving question set");
    db.execute("INSERT INTO specification_resolution_conversations(question_set_id,conversation_id,created_at) VALUES('set-legacy','conv-resolution','now')",[]).expect_err("question_set_id is unique per resolution conversation");
    db.execute(
        "DELETE FROM specification_question_sets WHERE id='set-legacy'",
        [],
    )
    .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM specification_resolution_conversations WHERE question_set_id='set-legacy'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0,
        "ON DELETE CASCADE must remove the resolution conversation link with its question set"
    );
}

/// V45 adds the typed failure and repair-note columns to `forge_turns`. A
/// populated V44 database with a turn that failed under the old raw-string
/// scheme must migrate with that turn intact, both columns empty, and the
/// JSON checks in force.
#[test]
fn v44_to_v45_keeps_forge_turns_and_adds_failure_columns() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(44))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V44 fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO forge_features(id,project_id,title,original_idea,brief_json,evaluation_json,created_at,updated_at) VALUES('f','p','UI update','Improve the interface','{}','{}','now','now')",[]).unwrap();
    db.execute("INSERT INTO forge_turns(id,feature_id,feature_revision,ordinal,request_id,status,user_message,error,created_at,updated_at) VALUES('t','f',1,1,'r','failed','Answers','Suggested dependency was not supplied by the host','now','now')",[]).unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    let (error, failure, notices): (String, Option<String>, Option<String>) = db
        .query_row(
            "SELECT error,failure_json,notices_json FROM forge_turns WHERE id='t'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(error, "Suggested dependency was not supplied by the host");
    assert!(
        failure.is_none() && notices.is_none(),
        "old rows stay untyped"
    );
    db.execute(
        "UPDATE forge_turns SET failure_json='{\"kind\":\"reply_unreadable\",\"technical\":\"x\"}',notices_json='[\"note\"]' WHERE id='t'",
        [],
    )
    .expect("well-formed JSON is stored");
    db.execute(
        "UPDATE forge_turns SET failure_json='not json' WHERE id='t'",
        [],
    )
    .expect_err("failure_json must be valid JSON");
    db.execute(
        "UPDATE forge_turns SET notices_json='not json' WHERE id='t'",
        [],
    )
    .expect_err("notices_json must be valid JSON");
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V46 widens every backend CHECK to admit Antigravity's CLI. The rebuilt
/// tables must keep their rows, still reject an unknown backend, and leave
/// no dangling reference behind - a pulsation's history hangs off two of them.
#[test]
fn v45_to_v46_keeps_backend_rows_and_admits_antigravity() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(45))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V45 fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version) VALUES('pulse','p','Work','Code','running','now','now',2)",[]).unwrap();
    db.execute("INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,thinking_level,custom_args_json,version,created_at,updated_at) VALUES('p','backend_agent','cli_process','opencode','high','[]',3,'now','now')",[]).unwrap();
    db.execute("INSERT INTO cli_backend_attempts(pulsation_id,agent_role,backend,error_code,diagnostic,created_at) VALUES('pulse','backend_agent','gemini','cli_rate_limited','503','now')",[]).unwrap();
    db.execute("INSERT INTO cli_model_catalog_snapshots(id,project_id,backend,adapter_contract_version,state,source,refreshed_at,created_at) VALUES('s','p','opencode',2,'ready','cli','now','now')",[]).unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    let (backend, version): (String, u32) = db
        .query_row(
            "SELECT backend,version FROM cli_agent_configs WHERE project_id='p' AND agent_role='backend_agent'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((backend.as_str(), version), ("opencode", 3));
    assert_eq!(
        db.query_row(
            "SELECT backend FROM cli_backend_attempts WHERE pulsation_id='pulse'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "gemini"
    );
    db.execute(
        "UPDATE cli_agent_configs SET backend='antigravity' WHERE project_id='p'",
        [],
    )
    .expect("Antigravity is a valid CLI backend");
    db.execute("INSERT INTO cli_backend_attempts(pulsation_id,agent_role,backend,error_code,diagnostic,created_at) VALUES('pulse','backend_agent','antigravity','cli_rate_limited','quota','now')",[])
        .expect("an Antigravity attempt can be recorded");
    db.execute("INSERT INTO cli_model_catalog_snapshots(id,project_id,backend,adapter_contract_version,state,source,refreshed_at,created_at) VALUES('a','p','antigravity',2,'ready','cli','now','now')",[])
        .expect("an Antigravity catalog snapshot can be stored");
    db.execute(
        "UPDATE cli_agent_configs SET backend='grok' WHERE project_id='p'",
        [],
    )
    .expect_err("an unknown backend is still rejected");
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V47 rebuilds the role-constrained configuration, slot and run tables to
/// admit the Visualizer and the `review` run origin, and adds the storage for
/// its notes. Existing rows and the events hanging off a run must survive, an
/// unknown role must still be rejected, and no reference may dangle.
#[test]
fn v46_to_v47_keeps_terminal_rows_and_admits_the_visualizer() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(46))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V46 fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version) VALUES('pulse','p','Work','Code','running','now','now',4)",[]).unwrap();
    db.execute("INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,thinking_level,custom_args_json,version,created_at,updated_at) VALUES('p','backend_agent','cli_process','claude','high','[]',2,'now','now')",[]).unwrap();
    db.execute("INSERT INTO terminal_slots(id,project_id,kind,agent_role,label,created_at,updated_at) VALUES('slot','p','canonical','backend_agent','Backend','now','now')",[]).unwrap();
    db.execute("INSERT INTO terminal_runs(id,project_id,slot_kind,agent_role,origin,execution_mode,backend,pulsation_id,status,created_at,updated_at,slot_id) VALUES('run','p','canonical','backend_agent','pipeline','cli_process','claude','pulse','completed','now','now','slot')",[]).unwrap();
    db.execute("INSERT INTO terminal_events(id,run_id,sequence,kind,stream,content,created_at) VALUES('event','run',1,'stdout','stdout','done','now')",[]).unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    let (backend, version): (String, u32) = db
        .query_row(
            "SELECT backend,version FROM cli_agent_configs WHERE project_id='p' AND agent_role='backend_agent'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((backend.as_str(), version), ("claude", 2));
    let (slot, pulsation, events): (String, String, u32) = db
        .query_row(
            "SELECT r.slot_id,r.pulsation_id,(SELECT count(*) FROM terminal_events WHERE run_id=r.id) FROM terminal_runs r WHERE r.id='run'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (slot.as_str(), pulsation.as_str(), events),
        ("slot", "pulse", 1)
    );

    db.execute("INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,thinking_level,custom_args_json,version,created_at,updated_at) VALUES('p','visualizer','api_direct','codex','default','[]',1,'now','now')",[])
        .expect("the Visualizer can be configured");
    db.execute("INSERT INTO terminal_slots(id,project_id,kind,agent_role,label,created_at,updated_at) VALUES('visualizer-slot','p','canonical','visualizer','Visualizer','now','now')",[])
        .expect("the Visualizer has a canonical slot");
    db.execute("INSERT INTO terminal_runs(id,project_id,slot_kind,agent_role,origin,execution_mode,backend,pulsation_id,status,created_at,updated_at,slot_id) VALUES('review-run','p','canonical','visualizer','review','cli_process','codex','pulse','queued','now','now','visualizer-slot')",[])
        .expect("a Visualizer run carries the review origin");
    db.execute(
        "UPDATE cli_agent_configs SET agent_role='narrator' WHERE agent_role='visualizer'",
        [],
    )
    .expect_err("an unknown role is still rejected");
    db.execute(
        "UPDATE terminal_runs SET origin='narration' WHERE id='review-run'",
        [],
    )
    .expect_err("an unknown origin is still rejected");

    let columns = |table: &str| -> Vec<String> {
        db.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert!(columns("checkpoints").contains(&"visualizer_brief_json".to_string()));
    assert_eq!(
        columns("checkpoint_visualizations"),
        [
            "checkpoint_id",
            "pulsation_id",
            "job_id",
            "state",
            "calls",
            "input_json",
            "brief_json",
            "diagnostic",
            "created_at",
            "updated_at"
        ]
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V48 adds the plan-quota history (ADR-028). Its constraints reject values a collector should
/// never produce, and a periodic sample cannot carry a run id.
#[test]
fn v47_to_v48_adds_quota_history_with_validated_columns() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(47))
        .run(&mut db)
        .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    let insert = |values: &str| {
        db.execute(
            &format!(
                "INSERT INTO quota_snapshots(backend,scope,window_minutes,used_percent,resets_at,source,plan,observed_at,kind,run_id,pulsation_id) VALUES({values})"
            ),
            [],
        )
    };
    insert("'codex',NULL,300,42.5,'2026-10-21T15:00:00.000Z','codex_app_server','plus','2026-10-21T12:00:00.000Z','sample',NULL,NULL")
        .expect("a periodic sample");
    insert("'claude',NULL,10080,0,NULL,'claude_endpoint',NULL,'2026-10-21T12:00:00.000Z','run_start','run','pulse'")
        .expect("a run-boundary sample");
    for rejected in [
        "'codex',NULL,300,100.5,NULL,'codex_app_server',NULL,'now','sample',NULL,NULL",
        "'codex',NULL,0,10,NULL,'codex_app_server',NULL,'now','sample',NULL,NULL",
        "'custom',NULL,300,10,NULL,'codex_app_server',NULL,'now','sample',NULL,NULL",
        "'codex',NULL,300,10,NULL,'web_scrape',NULL,'now','sample',NULL,NULL",
        "'codex',NULL,300,10,NULL,'codex_app_server',NULL,'now','sample','run',NULL",
        "'codex',NULL,300,10,NULL,'codex_app_server',NULL,'now','run_end',NULL,NULL",
    ] {
        insert(rejected).expect_err(rejected);
    }
}

#[test]
fn v48_to_v49_preserves_history_and_requires_new_sanitization_evidence() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("repo");
    fs::create_dir(&workspace).unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(48))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','Legacy',?1,'now','now')",[workspace.to_str().unwrap()]).unwrap();
    db.execute("INSERT INTO workspace_note_embeddings(id,workspace_path,relative_path,revision_hash,embedding_model,embedding_vector_json,updated_at) VALUES('vector',?1,'note.md','original-revision','fixture-model','[0.25,0.75]','now')",[workspace.to_str().unwrap()]).unwrap();
    db.execute("INSERT INTO embedding_sync_state(workspace_path,next_reconcile_at,embedding_model) VALUES(?1,'now','fixture-model')",[workspace.to_str().unwrap()]).unwrap();
    let original = "legacy password = synthetic-original-value";
    db.execute_batch("INSERT INTO provider_routes(id,name,created_at,updated_at) VALUES('legacy-route','Legacy route','now','now');").unwrap();
    db.execute("INSERT INTO llm_route_executions(id,generation_id,project_id,route_id,agent_role,stage,strategy,mode,status,decision_json,visible_output,visible_output_complete,started_at) VALUES('legacy-api','g','p','legacy-route','backend_agent','Code','priority','off','completed','{}',?1,1,'now')",[original]).unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    for table in [
        "project_secret_redaction_exceptions",
        "secret_sanitization_receipts",
        "secret_sanitization_source_maps",
        "secret_publication_guards",
    ] {
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
            1
        );
    }
    for retired in ["workspace_note_embeddings", "embedding_sync_state"] {
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [retired],
                |r| r.get::<_, u32>(0)
            )
            .unwrap(),
            0,
            "{retired} is retired by V85"
        );
    }
    let legacy: (String,u64,String) = db.query_row("SELECT visible_output,output_redaction_count,output_redaction_categories_json FROM llm_route_executions WHERE id='legacy-api'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(legacy, (original.into(), 0, "[]".into()));
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM secret_sanitization_receipts",
            [],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        0
    );

    let store = ikore_core::sanitization::SanitizationStore::new(&path);
    assert_eq!(store.summary("p", None).unwrap().output_redaction_count, 0);
    for _ in 0..2 {
        store
            .record_input(
                "p",
                None,
                "new-call",
                ikore_core::secret_redactor::SANITIZATION_POLICY_VERSION,
                1,
                &["sensitive_variable".into()],
                40,
                1,
            )
            .unwrap();
    }
    let receipt: (u32, u64) = db
        .query_row(
            "SELECT COUNT(*),SUM(exception_count) FROM secret_sanitization_receipts",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(receipt, (1, 0));
    drop(db);
    PersistenceService::initialize(root.path()).unwrap();
    let summary = store.summary("p", None).unwrap();
    assert_eq!(
        (
            summary.entries_examined,
            summary.input_redaction_count,
            summary.output_redaction_count
        ),
        (1, 1, 0)
    );
}

/// V50 rebuilds the role-constrained configuration, slot and run tables again
/// to admit the Notes Scribe and the `notes` run origin (ADR-029), and adds the
/// Companion notes and their Scribe turns. Existing rows and the events hanging
/// off a run must survive, unknown roles and origins must still be rejected, a
/// ready note must carry its text and a note may run only one turn at a time.
#[test]
fn v49_to_v50_admits_the_notes_scribe_and_adds_companion_notes() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(49))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V49 fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version) VALUES('pulse','p','Work','Code','running','now','now',4)",[]).unwrap();
    db.execute("INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,thinking_level,custom_args_json,version,created_at,updated_at) VALUES('p','visualizer','cli_process','claude','high','[]',2,'now','now')",[]).unwrap();
    db.execute("INSERT INTO terminal_slots(id,project_id,kind,agent_role,label,created_at,updated_at) VALUES('slot','p','canonical','visualizer','Visualizer','now','now')",[]).unwrap();
    db.execute("INSERT INTO terminal_runs(id,project_id,slot_kind,agent_role,origin,execution_mode,backend,pulsation_id,status,created_at,updated_at,slot_id) VALUES('run','p','canonical','visualizer','review','cli_process','claude','pulse','completed','now','now','slot')",[]).unwrap();
    db.execute("INSERT INTO terminal_events(id,run_id,sequence,kind,stream,content,created_at) VALUES('event','run',1,'stdout','stdout','done','now')",[]).unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    let (backend, version): (String, u32) = db
        .query_row(
            "SELECT backend,version FROM cli_agent_configs WHERE project_id='p' AND agent_role='visualizer'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((backend.as_str(), version), ("claude", 2));
    let (slot, origin, events): (String, String, u32) = db
        .query_row(
            "SELECT r.slot_id,r.origin,(SELECT count(*) FROM terminal_events WHERE run_id=r.id) FROM terminal_runs r WHERE r.id='run'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (slot.as_str(), origin.as_str(), events),
        ("slot", "review", 1)
    );

    db.execute("INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,thinking_level,custom_args_json,version,created_at,updated_at) VALUES('p','notes_scribe','api_direct','codex','default','[]',1,'now','now')",[])
        .expect("the Notes Scribe can be configured");
    db.execute("INSERT INTO terminal_slots(id,project_id,kind,agent_role,label,created_at,updated_at) VALUES('scribe-slot','p','canonical','notes_scribe','NotesScribe','now','now')",[])
        .expect("the Notes Scribe has a canonical slot");
    db.execute("INSERT INTO terminal_runs(id,project_id,slot_kind,agent_role,origin,execution_mode,backend,status,created_at,updated_at,slot_id) VALUES('notes-run','p','canonical','notes_scribe','notes','cli_process','codex','queued','now','now','scribe-slot')",[])
        .expect("a Scribe run carries the notes origin and no pulsation");
    db.execute(
        "UPDATE cli_agent_configs SET agent_role='narrator' WHERE agent_role='notes_scribe'",
        [],
    )
    .expect_err("an unknown role is still rejected");
    db.execute(
        "UPDATE terminal_runs SET origin='narration' WHERE id='notes-run'",
        [],
    )
    .expect_err("an unknown origin is still rejected");

    db.execute("INSERT INTO companion_notes(id,project_id,capture_request_id,raw_input,created_at,updated_at) VALUES('note','p','capture-1','Save button vanishes in dark mode','now','now')",[])
        .expect("a capture is stored before the Scribe answers");
    db.execute("INSERT INTO companion_notes(id,project_id,capture_request_id,raw_input,created_at,updated_at) VALUES('again','p','capture-1','Other text','now','now')",[])
        .expect_err("a capture request id is used once per project");
    db.execute(
        "UPDATE companion_notes SET status='ready' WHERE id='note'",
        [],
    )
    .expect_err("a ready note carries its text");
    db.execute("UPDATE companion_notes SET status='ready',title='Save button in dark mode',summary='The button disappears.',content_markdown='- Contrast',output_language='en',tags_json='[\"ui_ux\"]' WHERE id='note'", [])
        .expect("a structured note becomes ready");
    db.execute(
        "UPDATE companion_notes SET tags_json='{}' WHERE id='note'",
        [],
    )
    .expect_err("tags are a JSON array");
    db.execute("INSERT INTO companion_note_turns(id,note_id,note_revision,ordinal,request_id,kind,status,created_at,updated_at) VALUES('t1','note',1,1,'r1','structure','running','now','now')",[])
        .expect("a structuring turn");
    db.execute("INSERT INTO companion_note_turns(id,note_id,note_revision,ordinal,request_id,kind,status,user_message,created_at,updated_at) VALUES('t2','note',1,2,'r2','refine','running','Shorter','now','now')",[])
        .expect_err("a note runs one turn at a time");
    db.execute("INSERT INTO companion_note_turns(id,note_id,note_revision,ordinal,request_id,kind,status,created_at,updated_at) VALUES('t3','note',1,3,'r3','refine','failed','now','now')",[])
        .expect_err("a refinement carries the developer's message");
    db.execute(
        "UPDATE companion_note_turns SET status='completed' WHERE id='t1'",
        [],
    )
    .expect_err("a completed turn carries the reply");

    let columns = |table: &str| -> Vec<String> {
        db.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        columns("companion_notes"),
        [
            "id",
            "project_id",
            "capture_request_id",
            "revision",
            "status",
            "source_type",
            "raw_input",
            "raw_redactions",
            "title",
            "summary",
            "content_markdown",
            "tags_json",
            "output_language",
            "created_at",
            "updated_at"
        ]
    );
    assert_eq!(
        columns("companion_note_turns"),
        [
            "id",
            "note_id",
            "note_revision",
            "ordinal",
            "request_id",
            "kind",
            "status",
            "user_message",
            "user_redactions",
            "assistant_message",
            "response_json",
            "failure_json",
            "notices_json",
            "calls",
            "created_at",
            "updated_at"
        ]
    );
    db.execute("DELETE FROM companion_notes WHERE id='note'", [])
        .unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM companion_note_turns", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        0,
        "turns go with their note"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V51 adds the Integrator's evidence boundary (ADR-032): the base each path
/// held before a pulsation first published it, the classified review inputs
/// of an Integrator execution and the decisions taken beyond the human
/// revision-round threshold. Nothing existing is rebuilt; every new row goes
/// with its pulsation, and the states are closed sets.
#[test]
fn v50_to_v51_adds_the_review_boundary_tables_without_rebuilding_existing_ones() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(50))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V50 fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version) VALUES('pulse','p','Work','Integrator','checkpoint','now','now',4)",[]).unwrap();
    db.execute("INSERT INTO artifacts(id,pulsation_id,name,kind,relative_path,content_sha256,created_at,updated_at,content,producer_stage,input_revision) VALUES('artifact','pulse','src/lib.rs','code','src/lib.rs','a','now','now','fn a() {}\n','Code',1)",[]).unwrap();
    db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,input_revision,state_version,generation,purpose) VALUES('review','pulse','Integrator','waiting','now','now','artifact_review',1,1,1,'artifact_review')",[]).unwrap();
    let before: Vec<String> = db
        .prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    // Later migrations add their own tables; every table V50 had keeps its
    // exact definition.
    let after: Vec<String> = db
        .prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for table in before.iter().filter(|sql| {
        !rebuilt_by_v54(sql)
            && !rebuilt_by_v70(sql)
            && !rebuilt_by_v75(sql)
            && !rebuilt_by_v79(sql)
            && !rebuilt_by_v91(sql)
            && !dropped_by_v85(sql)
    }) {
        assert!(
            after.iter().any(|sql| without_later_columns(sql) == *table),
            "no existing table was rebuilt: {table}"
        );
    }
    for table in [
        "pulsation_file_bases",
        "integrator_review_inputs",
        "pulsation_convergence_decisions",
    ] {
        assert!(
            after
                .iter()
                .any(|sql| sql.starts_with(&format!("CREATE TABLE {table} "))),
            "{table} was added"
        );
    }

    db.execute("INSERT INTO pulsation_file_bases(pulsation_id,path_key,relative_path,state,content_sha256,content,byte_len,first_artifact_id,captured_at) VALUES('pulse','src/lib.rs','src/lib.rs','present','b','fn b() {}\n',10,'artifact','now')",[])
        .expect("a stored base");
    db.execute("INSERT INTO pulsation_file_bases(pulsation_id,path_key,relative_path,state,first_artifact_id,captured_at) VALUES('pulse','src/new.rs','src/new.rs','absent','artifact','now')",[])
        .expect("an absent base has no hash");
    db.execute("INSERT INTO pulsation_file_bases(pulsation_id,path_key,relative_path,state,first_artifact_id,captured_at) VALUES('pulse','src/x.rs','src/x.rs','present','artifact','now')",[])
        .expect_err("a present base has a hash");
    db.execute("INSERT INTO pulsation_file_bases(pulsation_id,path_key,relative_path,state,content_sha256,content,reason,first_artifact_id,captured_at) VALUES('pulse','src/y.rs','src/y.rs','present_unstored','c','bytes','too_large','artifact','now')",[])
        .expect_err("an unstored base keeps no bytes");
    db.execute("INSERT INTO pulsation_file_bases(pulsation_id,path_key,relative_path,state,content_sha256,reason,first_artifact_id,captured_at) VALUES('pulse','src/z.rs','src/z.rs','present_unstored','c','guessed','artifact','now')",[])
        .expect_err("the reasons are a closed set");
    db.execute("INSERT INTO integrator_review_inputs(stage_execution_id,pulsation_id,input_revision,manifest_json,manifest_sha256,review_policy_state,gap_count,created_at) VALUES('missing','pulse',1,'{}','d','absent',0,'now')",[])
        .expect_err("review inputs belong to an existing execution");
    db.execute("INSERT INTO pulsation_convergence_decisions(id,pulsation_id,checkpoint_id,input_revision,stage,decision,rounds_at_decision,threshold,reason,created_at) VALUES('d1','pulse','review',1,'Integrator','replan',3,3,'The approach is wrong.','now')",[])
        .expect("a decision beyond the threshold");
    db.execute("INSERT INTO pulsation_convergence_decisions(id,pulsation_id,checkpoint_id,input_revision,stage,decision,rounds_at_decision,threshold,reason,created_at) VALUES('d2','pulse','review',1,'Integrator','continue_beyond_threshold',4,3,'Again.','now')",[])
        .expect_err("one decision per checkpoint");
    db.execute("DELETE FROM pulsation_convergence_decisions", [])
        .unwrap();
    for (decision, threshold, reason) in [
        ("skip_threshold", 3, "Why."),
        ("replan", 0, "Why."),
        ("replan", 11, "Why."),
        ("replan", 3, ""),
    ] {
        db.execute("INSERT INTO pulsation_convergence_decisions(id,pulsation_id,checkpoint_id,input_revision,stage,decision,rounds_at_decision,threshold,reason,created_at) VALUES('bad','pulse','review',1,'Integrator',?1,3,?2,?3,'now')",params![decision, threshold, reason])
            .expect_err("decisions, thresholds and reasons are bounded");
    }
    db.execute("INSERT INTO pulsation_convergence_decisions(id,pulsation_id,checkpoint_id,input_revision,stage,decision,rounds_at_decision,threshold,reason,created_at) VALUES('d1','pulse','review',1,'Integrator','replan',3,3,'The approach is wrong.','now')",[])
        .unwrap();
    db.execute("DELETE FROM pulsations WHERE id='pulse'", [])
        .unwrap();
    for table in ["pulsation_file_bases", "pulsation_convergence_decisions"] {
        assert_eq!(
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            0,
            "{table} goes with its pulsation"
        );
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V52 adds risk-driven scrutiny (ADR-034 M3): the assessed level per
/// composed stage, the Intake capture of `REVIEW.md`, the Integrator's
/// coverage and the acknowledgements of high-risk approvals. Nothing
/// existing is rebuilt; every new row goes with its pulsation, and the
/// states and reasons are closed or bounded sets.
#[test]
fn v51_to_v52_adds_the_risk_scrutiny_tables_without_rebuilding_existing_ones() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(51))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V51 fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version) VALUES('pulse','p','Work','Integrator','checkpoint','now','now',4)",[]).unwrap();
    db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,input_revision,state_version,generation,purpose) VALUES('review','pulse','Integrator','waiting','now','now','artifact_review',1,1,1,'artifact_review')",[]).unwrap();
    let before: Vec<String> = db
        .prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, u32>(0)
        )
        .unwrap()
            >= 52
    );
    let after: Vec<String> = db
        .prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for table in before.iter().filter(|sql| {
        !rebuilt_by_v54(sql)
            && !rebuilt_by_v70(sql)
            && !rebuilt_by_v75(sql)
            && !rebuilt_by_v79(sql)
            && !rebuilt_by_v91(sql)
            && !dropped_by_v85(sql)
    }) {
        assert!(
            after.iter().any(|sql| without_later_columns(sql) == *table),
            "no existing table was rebuilt: {table}"
        );
    }

    let assessment = |stage: &str, level: &str| {
        db.execute("INSERT INTO pulsation_risk_assessments(pulsation_id,stage,input_revision,level,policy_version,policy_sha256,assessment_json,selection_json,created_at) VALUES('pulse',?1,1,?2,1,'sha','{}','{}','now')",params![stage, level])
    };
    assessment("Code", "high").expect("a Code assessment");
    assessment("Integrator", "unknown").expect("an unknown level is recorded as such");
    assessment("Code", "low").expect_err("one row per stage and input revision");
    assessment("Intake", "low").expect_err("only Code, Test and the Integrator are assessed");
    assessment("Test", "severe").expect_err("levels are a closed set");
    db.execute("INSERT INTO pulsation_review_policy_snapshots(pulsation_id,state,files_json,omitted_json,content_json,snapshot_sha256,captured_at) VALUES('pulse','captured','[]','[]','{}','sha','now')",[])
        .expect("an Intake capture");
    db.execute("INSERT INTO pulsation_review_policy_snapshots(pulsation_id,state,files_json,omitted_json,snapshot_sha256,captured_at) VALUES('pulse','partial','[]','[]','sha','now')",[])
        .expect_err("one capture per pulsation");
    db.execute("INSERT INTO integrator_coverage(stage_execution_id,pulsation_id,input_revision,level,matrix_json,pending,created_at) VALUES('missing','pulse',1,'high','{}',2,'now')",[])
        .expect_err("coverage belongs to an existing execution");
    db.execute("INSERT INTO pulsation_risk_acknowledgements(id,pulsation_id,checkpoint_id,input_revision,level,pending,reason,created_at) VALUES('a1','pulse','review',1,'high',2,'The lint profile comes next.','now')",[])
        .expect("an acknowledgement");
    db.execute("INSERT INTO pulsation_risk_acknowledgements(id,pulsation_id,checkpoint_id,input_revision,level,pending,reason,created_at) VALUES('a2','pulse','review',1,'high',2,'Again.','now')",[])
        .expect_err("one acknowledgement per checkpoint");
    db.execute("DELETE FROM pulsation_risk_acknowledgements", [])
        .unwrap();
    for (level, pending, reason) in [("medium", 2, "Why."), ("high", 0, "Why."), ("high", 2, "")] {
        db.execute("INSERT INTO pulsation_risk_acknowledgements(id,pulsation_id,checkpoint_id,input_revision,level,pending,reason,created_at) VALUES('bad','pulse','review',1,?1,?2,?3,'now')",params![level, pending, reason])
            .expect_err("only a high level with pending items and a reason");
    }
    db.execute("INSERT INTO pulsation_risk_acknowledgements(id,pulsation_id,checkpoint_id,input_revision,level,pending,reason,created_at) VALUES('bad','pulse','review',1,'high',2,?1,'now')",[ "x".repeat(401) ])
        .expect_err("the reason is bounded");
    db.execute("INSERT INTO pulsation_risk_acknowledgements(id,pulsation_id,checkpoint_id,input_revision,level,pending,reason,created_at) VALUES('a1','pulse','review',1,'high',2,'The lint profile comes next.','now')",[])
        .unwrap();
    db.execute("DELETE FROM pulsations WHERE id='pulse'", [])
        .unwrap();
    for table in [
        "pulsation_risk_assessments",
        "pulsation_review_policy_snapshots",
        "pulsation_risk_acknowledgements",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            0,
            "{table} goes with its pulsation"
        );
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V53 adds the Forge pre-flight findings (ADR-034 M6): what one triage
/// found against the project's accepted decisions and how the developer
/// resolved a blocking conflict. Nothing existing is rebuilt; findings go
/// with their feature, and a resolution, its reason and the blocking count
/// stay consistent.
#[test]
fn v52_to_v53_adds_the_forge_preflight_findings_without_rebuilding_existing_ones() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(52))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V52 fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO forge_features(id,project_id,title,original_idea,brief_json,evaluation_json,created_at,updated_at) VALUES('f','p','Export','Export documents','{}','{}','now','now')",[]).unwrap();
    let before: Vec<String> = db
        .prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get::<_, u32>(0)
        )
        .unwrap()
            >= 53
    );
    let after: Vec<String> = db
        .prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for table in before.iter().filter(|sql| {
        !rebuilt_by_v54(sql)
            && !rebuilt_by_v70(sql)
            && !rebuilt_by_v75(sql)
            && !rebuilt_by_v79(sql)
            && !rebuilt_by_v91(sql)
            && !dropped_by_v85(sql)
    }) {
        assert!(
            after.iter().any(|sql| without_later_columns(sql) == *table),
            "no existing table was rebuilt: {table}"
        );
    }

    let finding = |id: &str, state: &str, blocking: u32, resolution: &str, reason: Option<&str>| {
        db.execute("INSERT INTO forge_preflight_findings(id,project_id,feature_id,feature_revision,inputs_state,inputs_json,inputs_sha256,conflicts_json,blocking,resolution,reason,created_at) VALUES(?1,'p','f',1,?2,'{}','sha','[]',?3,?4,?5,'now')",params![id, state, blocking, resolution, reason])
    };
    finding("clean", "absent", 0, "none", None).expect("a finding without conflicts");
    finding("blocked", "loaded", 1, "pending", None).expect("a pending blocking conflict");
    finding(
        "dismissed",
        "partial",
        2,
        "dismissed",
        Some("The helper is release-only."),
    )
    .expect("a dismissal with its reason");
    finding("bad", "loaded", 1, "none", None).expect_err("a blocking conflict is never 'none'");
    finding("bad", "loaded", 0, "pending", None)
        .expect_err("nothing to resolve without a conflict");
    finding("bad", "loaded", 1, "dismissed", None).expect_err("a dismissal needs its reason");
    finding("bad", "loaded", 1, "adjusted", Some("Why."))
        .expect_err("only a dismissal keeps a reason");
    finding("bad", "guessed", 0, "none", None).expect_err("input states are a closed set");
    finding("bad", "loaded", 1, "dismissed", Some(&"x".repeat(401)))
        .expect_err("the reason is bounded");
    db.execute("INSERT INTO forge_preflight_findings(id,project_id,feature_id,feature_revision,inputs_state,inputs_json,inputs_sha256,conflicts_json,blocking,resolution,created_at) VALUES('bad','p','f',1,'loaded','not json','sha','[]',0,'none','now')",[])
        .expect_err("the inputs are JSON");
    db.execute("DELETE FROM forge_features WHERE id='f'", [])
        .unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM forge_preflight_findings", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0,
        "findings go with their feature"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V55 adds qualified Cargo policy, receipt details and admission snapshots.
/// Upgrading preserves the old command verbatim and does not approve its
/// new execution/input contract on the developer's behalf.
#[test]
fn v54_to_v55_adds_cargo_evidence_without_rewriting_or_enabling_legacy_profiles() {
    use ikore_core::orchestration::composition::validation::profile::detect_presets;

    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(54))
        .run(&mut db)
        .unwrap();
    fs::write(root.path().join("Cargo.toml"), "[workspace]\n").unwrap();
    let mut legacy = detect_presets(root.path()).remove(0);
    legacy.profile_version = 7;
    legacy.argv = [
        "check",
        "--offline",
        "--message-format=json",
        "--color=never",
    ]
    .map(str::to_owned)
    .into();
    legacy.input_globs = vec!["**/*.rs".into()];
    let profile_json = serde_json::to_string(&legacy).unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V54 Cargo fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute(
        "INSERT INTO project_validation_profiles(project_id,check_ref,profile_version,enabled,profile_json,created_at,updated_at)
         VALUES('p','cargo_check',7,0,?1,'now','now')",
        [&profile_json],
    )
    .unwrap();
    let before: Vec<(String, String)> = db
        .prepare("SELECT name,sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    let preserved: (u32, bool, String) = db
        .query_row(
            "SELECT profile_version,enabled,profile_json FROM project_validation_profiles WHERE project_id='p' AND check_ref='cargo_check'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(preserved, (7, false, profile_json));
    for (name, definition) in before.into_iter().filter(|(name, _)| {
        !REBUILT_BY_V70.contains(&name.as_str())
            && !REBUILT_BY_V75.contains(&name.as_str())
            && !REBUILT_BY_V79.contains(&name.as_str())
            && !REBUILT_BY_V91.contains(&name.as_str())
            && !DROPPED_BY_V85.contains(&name.as_str())
    }) {
        let after: String = db
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name=?1",
                [&name],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            without_later_columns(&after),
            definition,
            "V55 is additive: {name}"
        );
    }
    for table in [
        "project_cargo_validation_policies",
        "host_validation_run_details",
        "stage_cargo_validation_contexts",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            0,
            "no new approval, receipt details or frozen context is invented: {table}"
        );
    }
    db.execute("INSERT INTO project_cargo_validation_policies(project_id,check_ref,profile_version,policy_json,updated_at) VALUES('p','missing',1,'{}','now')", [])
        .expect_err("an approved policy must reference an existing project profile");
    db.execute("INSERT INTO project_cargo_validation_policies(project_id,check_ref,profile_version,policy_json,updated_at) VALUES('p','cargo_check',0,'{}','now')", [])
        .expect_err("profile versions stay positive");
    db.execute("INSERT INTO project_cargo_validation_policies(project_id,check_ref,profile_version,policy_json,updated_at) VALUES('p','cargo_check',7,'not json','now')", [])
        .expect_err("policy JSON is validated");
    db.execute(
        "INSERT INTO host_validation_run_details(receipt_id,details_json) VALUES('missing','{}')",
        [],
    )
    .expect_err("execution details cannot create a receipt");
    db.execute("INSERT INTO stage_cargo_validation_contexts(execution_id,baseline_sha256,profiles_json,created_at) VALUES('missing','sha','[]','now')", [])
        .expect_err("a frozen context must reference an admitted execution");
    db.execute("INSERT INTO project_cargo_validation_policies(project_id,check_ref,profile_version,policy_json,updated_at) VALUES('p','cargo_check',7,'{}','now')", [])
        .expect("host-only policy storage accepts JSON bound to a saved profile");
    db.execute(
        "DELETE FROM project_validation_profiles WHERE project_id='p' AND check_ref='cargo_check'",
        [],
    )
    .unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM project_cargo_validation_policies",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        0,
        "deleting the command also deletes its approval"
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap(),
        0
    );
}

/// V57 only adds drawing documents and replay intents. Existing project data
/// and V55 policy storage remain unchanged, and reopening applies V57 once.
/// Reconcile parallel versions before deployment; V56 cannot follow applied V57.
#[test]
fn v55_to_v57_adds_canvas_tables_without_rewriting_legacy_data() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(55))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('canvas-project','V55 preserved project','C:/canvas-v55-fixture','before','before')", [])
        .unwrap();
    db.execute("INSERT INTO companion_notes(id,project_id,capture_request_id,revision,status,raw_input,title,summary,content_markdown,output_language,created_at,updated_at) VALUES('legacy-note','canvas-project','legacy-capture',7,'ready','Keep this capture','Existing note','Keep this summary','Keep this content','en','before','before')", [])
        .unwrap();
    db.execute("INSERT INTO logs(id,level,message,created_at) VALUES(901,'info','Canvas upgrade sentinel','before')", [])
        .unwrap();
    db.execute("INSERT INTO project_validation_profiles(project_id,check_ref,profile_version,enabled,profile_json,created_at,updated_at) VALUES('canvas-project','legacy-check',3,0,'{}','before','before')", [])
        .unwrap();
    db.execute(r#"INSERT INTO project_cargo_validation_policies(project_id,check_ref,profile_version,policy_json,updated_at) VALUES('canvas-project','legacy-check',3,'{"marker":"preserved"}','before')"#, [])
        .unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('companion_drawings','companion_drawing_sync_jobs')", [], |row| row.get::<_, u32>(0)).unwrap(),
        0,
        "the fixture actually starts before Canvas"
    );
    let definitions: Vec<(String, String)> = db
        .prepare("SELECT name,sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert_eq!(
        db.query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        latest_migration_version()
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM refinery_schema_history WHERE version=57",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        1,
        "the migration is applied exactly once"
    );
    for (name, before) in definitions.into_iter().filter(|(name, _)| {
        !REBUILT_BY_V70.contains(&name.as_str())
            && !REBUILT_BY_V75.contains(&name.as_str())
            && !REBUILT_BY_V79.contains(&name.as_str())
            && !REBUILT_BY_V91.contains(&name.as_str())
            && !DROPPED_BY_V85.contains(&name.as_str())
    }) {
        let after: String = db
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name=?1",
                [&name],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            without_later_columns(&after),
            before,
            "Canvas does not rebuild an existing table: {name}"
        );
    }
    let project: (String, String, String) = db
        .query_row(
            "SELECT name,workspace_path,updated_at FROM projects WHERE id='canvas-project'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        project,
        (
            "V55 preserved project".into(),
            "C:/canvas-v55-fixture".into(),
            "before".into()
        )
    );
    let note: (u64, String, String, String) = db.query_row("SELECT revision,raw_input,summary,content_markdown FROM companion_notes WHERE id='legacy-note'", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))).unwrap();
    assert_eq!(
        note,
        (
            7,
            "Keep this capture".into(),
            "Keep this summary".into(),
            "Keep this content".into()
        )
    );
    assert_eq!(
        db.query_row("SELECT message FROM logs WHERE id=901", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "Canvas upgrade sentinel"
    );
    let policy: (u32, bool, String) = db.query_row("SELECT p.profile_version,p.enabled,c.policy_json FROM project_validation_profiles p JOIN project_cargo_validation_policies c USING(project_id,check_ref) WHERE p.project_id='canvas-project'", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?))).unwrap();
    assert_eq!(policy, (3, false, r#"{"marker":"preserved"}"#.into()));

    for table in ["companion_drawings", "companion_drawing_sync_jobs"] {
        assert_eq!(
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            0,
            "upgrade invents no drawing or pending operation"
        );
        assert_eq!(db.query_row(&format!("SELECT COUNT(*) FROM pragma_foreign_key_list('{table}') WHERE \"table\"='projects' AND \"from\"='project_id' AND \"to\"='id' AND on_delete='CASCADE'"), [], |row| row.get::<_, u32>(0)).unwrap(), 1, "{table} is project-scoped");
    }
    assert_eq!(db.query_row("SELECT COUNT(*) FROM pragma_foreign_key_list('companion_drawing_sync_jobs') WHERE \"table\"='companion_drawings'", [], |row| row.get::<_, u32>(0)).unwrap(), 0, "a cleanup intent can outlive its document");
    let insert = |id: &str,
                  project: &str,
                  title: &str,
                  scene_json: &str,
                  viewport_json: &str,
                  revision: i64,
                  mirrored: i64,
                  basename: &str| {
        db.execute("INSERT INTO companion_drawings(id,project_id,title,scene_json,viewport_json,revision,mirrored_revision,basename,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'now','now')", params![id, project, title, scene_json, viewport_json, revision, mirrored, basename])
    };
    insert(
        "valid",
        "canvas-project",
        "Canvas",
        "{}",
        "{}",
        1,
        0,
        "managed-basename",
    )
    .expect("valid schema row");
    insert("bad", "missing", "Canvas", "{}", "{}", 1, 0, "other")
        .expect_err("a project is required");
    insert("bad", "canvas-project", "", "{}", "{}", 1, 0, "other")
        .expect_err("empty titles are rejected");
    insert(
        "bad",
        "canvas-project",
        &"x".repeat(121),
        "{}",
        "{}",
        1,
        0,
        "other",
    )
    .expect_err("titles are bounded");
    insert(
        "bad",
        "canvas-project",
        "Canvas",
        "invalid",
        "{}",
        1,
        0,
        "other",
    )
    .expect_err("scene JSON syntax is checked");
    insert(
        "bad",
        "canvas-project",
        "Canvas",
        "{}",
        "invalid",
        1,
        0,
        "other",
    )
    .expect_err("viewport JSON syntax is checked");
    insert("bad", "canvas-project", "Canvas", "{}", "{}", 0, 0, "other")
        .expect_err("revision zero is rejected");
    insert(
        "bad",
        "canvas-project",
        "Canvas",
        "{}",
        "{}",
        -1,
        0,
        "other",
    )
    .expect_err("negative revisions are rejected");
    insert(
        "bad",
        "canvas-project",
        "Canvas",
        "{}",
        "{}",
        1,
        -1,
        "other",
    )
    .expect_err("mirror revision is nonnegative");
    insert(
        "bad",
        "canvas-project",
        "Canvas",
        "{}",
        "{}",
        1,
        0,
        "managed-basename",
    )
    .expect_err("mirror paths are unique within a project");
    db.execute("INSERT INTO companion_drawing_sync_jobs(project_id,drawing_id,revision,operation,basename) VALUES('canvas-project','already-deleted',1,'delete','retained-cleanup')", [])
        .expect("deletion intents do not require a surviving document");
    db.execute("INSERT INTO companion_drawing_sync_jobs(project_id,drawing_id,revision,operation,basename) VALUES('missing','orphan',1,'delete','invalid')", [])
        .expect_err("an intent still requires its project");
    db.execute("INSERT INTO companion_drawing_sync_jobs(project_id,drawing_id,revision,operation,basename) VALUES('canvas-project','valid',0,'delete','invalid')", [])
        .expect_err("intent revisions stay positive");
    db.execute("INSERT INTO companion_drawing_sync_jobs(project_id,drawing_id,revision,operation,basename) VALUES('canvas-project','valid',1,'upload','invalid')", [])
        .expect_err("operation names form a closed set");
    db.execute("INSERT INTO companion_drawing_sync_jobs(project_id,drawing_id,revision,operation,basename) VALUES('canvas-project','valid',1,'write','invalid')", [])
        .expect_err("a write intent requires its content and desired hashes");
    for (column, value) in [("status", "'unknown'"), ("started", "2")] {
        db.execute(
            &format!("UPDATE companion_drawing_sync_jobs SET {column}={value}"),
            [],
        )
        .expect_err("intent states are closed sets");
    }
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get::<_, u32>(0)
        })
        .unwrap(),
        0
    );
}

/// V59 adds execution mandates and approval receipts (ADR-035 M1). Purely
/// additive: every earlier table keeps its definition, a pulsation that was
/// already running gets no mandate, revisions and receipts refuse updates,
/// causes, enforcements and decisions are closed sets, and every row goes
/// with its pulsation.
#[test]
fn v58_to_v59_adds_mandates_and_receipts_without_touching_running_pulsations() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(58))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V58 fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version) VALUES('pulse','p','Work','Code','running','now','now',4)",[]).unwrap();
    db.execute("INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at) VALUES('cp','pulse','SPECIFICATION','approved','now','now')",[]).unwrap();
    let tables = |db: &Connection| -> Vec<String> {
        db.prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    let before = tables(&db);
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    let after = tables(&db);
    for table in before.iter().filter(|sql| {
        !rebuilt_by_v70(sql)
            && !rebuilt_by_v75(sql)
            && !rebuilt_by_v79(sql)
            && !rebuilt_by_v91(sql)
            && !dropped_by_v85(sql)
    }) {
        assert!(
            after.iter().any(|sql| without_later_columns(sql) == *table),
            "V59 rebuilds nothing: {table}"
        );
    }
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM execution_mandates", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        0,
        "a pulsation past its Specification gets no retroactive mandate"
    );
    let sha = "a".repeat(64);
    let mandate = |id: &str,
                   revision: u32,
                   cause: &str,
                   enforcement: &str,
                   previous: Option<&str>| {
        db.execute(
            "INSERT INTO execution_mandates(id,pulsation_id,revision,cause,enforcement,mandate_json,mandate_sha256,previous_sha256,checkpoint_id,created_at) VALUES(?1,'pulse',?2,?3,?4,'{}',?5,?6,'cp','now')",
            params![id, revision, cause, enforcement, sha, previous],
        )
    };
    mandate("m1", 1, "issued", "enforced_v4", None).expect("a first revision");
    mandate("m1b", 1, "issued", "enforced_v4", None).expect_err("one row per revision");
    mandate("m2", 2, "scope_grant", "enforced_v4", None)
        .expect_err("a later revision names its predecessor");
    mandate("m2", 2, "guessed", "enforced_v4", Some(&sha)).expect_err("causes are a closed set");
    mandate("m2", 2, "reissued", "sometimes", Some(&sha))
        .expect_err("enforcements are a closed set");
    mandate("m2", 2, "transport_fallback", "enforced_v4", Some(&sha)).expect("a chained revision");
    db.execute(
        "UPDATE execution_mandates SET cause='reissued' WHERE id='m1'",
        [],
    )
    .expect_err("revisions are append-only");
    let receipt = |checkpoint: &str, purpose: &str, decision: &str| {
        db.execute(
            "INSERT INTO checkpoint_approval_receipts(checkpoint_id,pulsation_id,purpose,decision,receipt_json,receipt_sha256,mandate_revision,created_at) VALUES(?1,'pulse',?2,?3,'{}',?4,1,'now')",
            params![checkpoint, purpose, decision, sha],
        )
    };
    receipt("cp", "artifact_review", "approved").expect("a receipt");
    receipt("cp", "artifact_review", "approved").expect_err("one receipt per checkpoint");
    receipt("cp2", "artifact_review", "maybe").expect_err("decisions are a closed set");
    receipt("cp3", "stage_failure", "grant_scope").expect("the M4 decision is admitted already");
    db.execute(
        "UPDATE checkpoint_approval_receipts SET decision='rejected'",
        [],
    )
    .expect_err("receipts are append-only");
    db.execute("INSERT INTO mandate_enforcement_events(id,pulsation_id,stage,rule,relative_path,detail,mandate_revision,created_at,updated_at) VALUES('e','pulse','Code','scope_violation','x.rs','refused',1,'now','now')",[])
        .expect("an event");
    db.execute("INSERT INTO mandate_enforcement_events(id,pulsation_id,stage,rule,relative_path,detail,mandate_revision,created_at,updated_at) VALUES('e2','pulse','Code','guessed',NULL,'refused',1,'now','now')",[])
        .expect_err("rules are a closed set");

    db.execute("DELETE FROM projects WHERE id='p'", []).unwrap();
    for table in [
        "execution_mandates",
        "checkpoint_approval_receipts",
        "mandate_enforcement_events",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            0,
            "{table} goes with its pulsation"
        );
    }
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V60 adds signed local attestations (ADR-036 M3). Purely additive: every
/// earlier table keeps its definition, a pulsation that ended before the
/// upgrade is never sealed retroactively, keys are global and can never be
/// deleted while an attestation names them, an attestation changes only from
/// unsigned to signed, and intents, attestations and checks go with their
/// pulsation.
#[test]
fn v59_to_v60_adds_attestations_without_sealing_pulsations_that_already_ended() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(59))
        .run(&mut db)
        .unwrap();
    db.execute("INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V59 fixture','C:/fixture','now','now')",[]).unwrap();
    db.execute("INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version) VALUES('pulse','p','Work','Integrator','done','now','now',4)",[]).unwrap();
    let tables = |db: &Connection| -> Vec<String> {
        db.prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    let before = tables(&db);
    drop(db);

    // Read-only: this service's credential store is the real keyring.
    let service = PersistenceService::initialize(root.path()).unwrap();
    assert_eq!(
        service.attestation_status("pulse").unwrap().state,
        ikore_core::persistence_service::AttestationState::NotSealed,
        "a pulsation that ended before V60 is not sealed"
    );
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    let after = tables(&db);
    for table in before.iter().filter(|sql| {
        !rebuilt_by_v70(sql)
            && !rebuilt_by_v75(sql)
            && !rebuilt_by_v79(sql)
            && !rebuilt_by_v91(sql)
            && !dropped_by_v85(sql)
    }) {
        assert!(
            after.iter().any(|sql| without_later_columns(sql) == *table),
            "V60 rebuilds nothing: {table}"
        );
    }
    for table in ["attestation_seal_intents", "pulsation_attestations"] {
        assert_eq!(
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            0,
            "{table}: nothing retroactive"
        );
    }

    let key = |id: &str, state: &str, retired: Option<&str>| {
        db.execute(
            "INSERT INTO attestation_keys(key_id,algorithm,public_key,state,created_at,retired_at) VALUES(?1,'ed25519','AAAA',?2,'now',?3)",
            params![id, state, retired],
        )
    };
    let id = |c: char| format!("hvc-ed25519:{}", c.to_string().repeat(64));
    key(&id('a'), "active", None).expect("a key");
    key(&id('b'), "active", None).expect_err("one active key at most");
    key(&id('b'), "retired", None).expect_err("a retired key says when");
    key(&id('b'), "retired", Some("now")).expect("a retired key");
    key("rsa:abc", "retired", Some("now")).expect_err("key ids are Ed25519 ones");

    let intent = |state: &str, diagnostic: Option<&str>| {
        db.execute(
            "INSERT OR REPLACE INTO attestation_seal_intents(pulsation_id,state,diagnostic,created_at,updated_at) VALUES('pulse',?1,?2,'now','now')",
            params![state, diagnostic],
        )
    };
    intent("failed", None).expect_err("a failed seal keeps its diagnostic");
    intent("guessed", None).expect_err("intent states are a closed set");
    intent("sealed", None).expect("a sealed intent");

    let sha = "c".repeat(64);
    let attestation = |state: &str, envelope: Option<&str>, key: Option<&str>| {
        db.execute(
            "INSERT INTO pulsation_attestations(pulsation_id,schema_version,predicate_type,deriver_version,statement_json,statement_sha256,envelope_json,key_id,signature_state,outcome,subject_count,sealed_at,signed_at)
             VALUES('pulse',1,'urn:hvc:pulsation-attestation:v1',1,'{}',?1,?2,?3,?4,'done',0,'now',CASE WHEN ?2 IS NULL THEN NULL ELSE 'now' END)",
            params![sha, envelope, key, state],
        )
    };
    attestation("signed", None, None).expect_err("a signed attestation has its envelope");
    attestation("signed", Some("{}"), Some(&id('z'))).expect_err("the key must be known");
    attestation("unsigned", None, None).expect("an unsigned attestation");
    db.execute("UPDATE pulsation_attestations SET outcome='failed'", [])
        .expect_err("attestations are immutable");
    db.execute(
        "UPDATE pulsation_attestations SET signature_state='signed',envelope_json='{}',key_id=?1,signed_at='now'",
        [id('a')],
    )
    .expect("an unsigned attestation can be signed");
    db.execute(
        "UPDATE pulsation_attestations SET signature_state='unsigned',envelope_json=NULL,key_id=NULL,signed_at=NULL",
        [],
    )
    .expect_err("a signature is never removed");
    db.execute("DELETE FROM attestation_keys WHERE key_id=?1", [id('a')])
        .expect_err("a key an attestation names stays");
    db.execute("INSERT INTO attestation_verifications(pulsation_id,checked_at,signature,rederivation,workspace_json) VALUES('pulse','now','valid','matches','[]')",[])
        .expect("a check");

    db.execute("DELETE FROM projects WHERE id='p'", []).unwrap();
    for table in [
        "attestation_seal_intents",
        "pulsation_attestations",
        "attestation_verifications",
    ] {
        assert_eq!(
            db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            0,
            "{table} goes with its pulsation"
        );
    }
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM attestation_keys", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        2,
        "keys are global"
    );
}

/// V61 adds just-in-time scope requests (ADR-035 M4). Purely additive: every
/// earlier table keeps its definition (the failure rows included), a failure
/// parked before the upgrade has no request, a request is decided once (only
/// a granted one may later be superseded), its states and decisions are
/// closed sets, and it goes with its pulsation.
#[test]
fn v60_to_v61_adds_scope_requests_without_touching_parked_failures() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(60))
        .run(&mut db)
        .unwrap();
    db.execute_batch(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V60 fixture','C:/fixture','now','now');
         INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version,state_version) VALUES('pulse','p','Work','Code','checkpoint','now','now',4,3);
         INSERT INTO jobs(id,pulsation_id,kind,status,created_at,updated_at,project_id,input_revision,generation,state_version,idempotency_key) VALUES('job','pulse','run_stage::Code','interrupted','now','now','p',1,1,3,'job');
         INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,input_revision,state_version,producer_job_id,generation,purpose) VALUES('cp','pulse','Code','waiting','now','now','stage_failure',1,3,'job',1,'stage_failure');
         INSERT INTO stage_failure_requests(checkpoint_id,pulsation_id,job_id,stage,failure_class,allow_retry,allow_revision,revision_stage,error_code,diagnostic,created_at,updated_at) VALUES('cp','pulse','job','Code','model_reported_failure',0,1,'Contract','scope_insufficient','boom','now','now');
         INSERT INTO composition_policy_snapshots(id,kind,project_id,sha256,snapshot_json,created_at) VALUES('policy','recipe','p','aaaa','{}','now');
         INSERT INTO stage_budget_accounts(id,pulsation_id,stage,logical_stage_key,policy_sha256,initial_invocation_limit,extra_invocation_limit,initial_output_token_limit,extra_output_token_limit,initial_prompt_char_limit,extra_prompt_char_limit,created_at,updated_at) VALUES('account','pulse','Code','pulse:Code:1','aaaa',1,2,100,100,100,100,'now','now');
         INSERT INTO stage_executions(id,pulsation_id,job_id,parent_generation,parent_input_revision,parent_state_version,stage,budget_account_id,recipe_version,policy_snapshot_id,plan_json,plan_sha256,status,created_at,updated_at) VALUES('exec','pulse','job',1,1,3,'Code','account',1,'policy','{}','bbbb','parked','now','now');",
    )
    .unwrap();
    let tables = |db: &Connection| -> Vec<String> {
        db.prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    let before = tables(&db);
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    let after = tables(&db);
    for table in before.iter().filter(|sql| {
        !rebuilt_by_v70(sql)
            && !rebuilt_by_v75(sql)
            && !rebuilt_by_v79(sql)
            && !rebuilt_by_v91(sql)
            && !dropped_by_v85(sql)
    }) {
        assert!(
            after.iter().any(|sql| without_later_columns(sql) == *table),
            "V61 rebuilds nothing: {table}"
        );
    }
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM mandate_scope_requests", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        0,
        "a failure parked before V61 has no request"
    );

    let sha = "c".repeat(64);
    let request = |id: &str, checkpoint: &str, stage: &str, state: &str, decided: Option<&str>| {
        db.execute(
            "INSERT INTO mandate_scope_requests(id,pulsation_id,stage_execution_id,budget_account_id,unit_id,unit_key,checkpoint_id,stage,related_refs_json,accepted_json,refused_json,derivation_json,derivation_sha256,risk_before,risk_after,state,decided_at,created_at)
             VALUES(?1,'pulse','exec','account','unit','implement',?2,?3,'[]','[]','[]','{}',?4,'low','high',?5,?6,'now')",
            params![id, checkpoint, stage, sha, state, decided],
        )
    };
    request("r1", "cp", "Code", "pending", None).expect("a pending request");
    request("r2", "cp", "Code", "pending", None).expect_err("one request per checkpoint");
    request("r2", "cp-other", "Code", "pending", None).expect_err("the checkpoint must exist");
    request("r2", "cp", "Integrator", "pending", None).expect_err("only Code and Test ask");
    request("r2", "cp", "Code", "guessed", Some("now")).expect_err("states are a closed set");
    db.execute(
        "UPDATE mandate_scope_requests SET state='granted',decision='grant_scope',decided_at='now' WHERE id='r1'",
        [],
    )
    .expect_err("a grant names the mandate revision it issued");
    db.execute(
        "UPDATE mandate_scope_requests SET state='declined',decision='grant_scope',mandate_revision=2,decided_at='now' WHERE id='r1'",
        [],
    )
    .expect_err("a decline names another action");
    db.execute(
        "UPDATE mandate_scope_requests SET accepted_json='[1]',state='granted',decision='grant_scope',mandate_revision=2,decided_at='now' WHERE id='r1'",
        [],
    )
    .expect_err("what was requested never changes");
    db.execute(
        "UPDATE mandate_scope_requests SET state='granted',decision='grant_scope',mandate_revision=2,decided_at='now' WHERE id='r1'",
        [],
    )
    .expect("a grant");
    db.execute(
        "UPDATE mandate_scope_requests SET state='declined',decision='abort' WHERE id='r1'",
        [],
    )
    .expect_err("a request is decided once");
    db.execute(
        "UPDATE mandate_scope_requests SET state='superseded' WHERE id='r1'",
        [],
    )
    .expect("a revision supersedes a grant");
    db.execute("DELETE FROM projects WHERE id='p'", []).unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM mandate_scope_requests", [], |r| r
            .get::<_, u32>(0))
            .unwrap(),
        0,
        "requests go with their pulsation"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V62 adds the durable exchange log (ADR-037 M2). Purely additive: every
/// earlier table keeps its definition, history from before the upgrade has
/// no item, items are append-only with one sequence per stream and one key
/// per stream, a stream kind is a closed set, and the log goes with its
/// project.
#[test]
fn v61_to_v62_adds_the_exchange_log_without_backfilling_history() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(61))
        .run(&mut db)
        .unwrap();
    db.execute_batch(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V61 fixture','C:/fixture','now','now');
         INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version,state_version) VALUES('pulse','p','Work','Code','running','now','now',4,3);
         INSERT INTO pulse_events(id,pulsation_id,event_type,from_status,to_status,message,created_at) VALUES('event','pulse','stage_started','planning','running','Started','now');",
    )
    .unwrap();
    let tables = |db: &Connection| -> Vec<String> {
        db.prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    let before = tables(&db);
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    let after = tables(&db);
    for table in before.iter().filter(|sql| {
        !rebuilt_by_v70(sql)
            && !rebuilt_by_v75(sql)
            && !rebuilt_by_v79(sql)
            && !rebuilt_by_v91(sql)
            && !dropped_by_v85(sql)
    }) {
        assert!(
            after.iter().any(|sql| without_later_columns(sql) == *table),
            "V62 rebuilds nothing: {table}"
        );
    }
    let count = |table: &str| -> u32 {
        db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        (count("exchange_streams"), count("exchange_items")),
        (0, 0),
        "history from before V62 is not backfilled"
    );

    db.execute(
        "INSERT INTO exchange_streams(id,project_id,kind,subject_id,next_seq,created_at) VALUES('s','p','pulsation','pulse',1,'now')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO exchange_streams(id,project_id,kind,subject_id,next_seq,created_at) VALUES('s2','p','guessed','pulse',1,'now')",
        [],
    )
    .expect_err("stream kinds are a closed set");
    let item = |seq: i64, key: &str| {
        db.execute(
            "INSERT INTO exchange_items(project_id,stream_id,seq,kind,producer_kind,producer_ref,trust,payload_table,payload_id,idempotency_key,created_at)
             VALUES('p','s',?1,'pulsation_transition','host','pipeline/state','host','pulse_events','event',?2,'now')",
            params![seq, key],
        )
    };
    item(1, "pulsation:pulse:state:3").expect("an item");
    item(1, "pulsation:pulse:state:4").expect_err("one item per sequence");
    item(2, "pulsation:pulse:state:3").expect_err("one item per key");
    db.execute(
        "INSERT INTO exchange_items(project_id,stream_id,seq,kind,producer_kind,trust,payload_table,idempotency_key,created_at)
         VALUES('p','s',2,'pulsation_transition','host','host','pulse_events','k','now')",
        [],
    )
    .expect_err("a payload names both its table and its row");
    db.execute(
        "INSERT INTO exchange_items(project_id,stream_id,seq,kind,producer_kind,trust,idempotency_key,created_at)
         VALUES('p','s',2,'pulsation_transition','host','trusted','k','now')",
        [],
    )
    .expect_err("trust classes are a closed set");
    db.execute("UPDATE exchange_items SET kind='forged'", [])
        .expect_err("items are append-only");
    db.execute("DELETE FROM pulse_events", []).unwrap();
    db.execute("DELETE FROM pulsations", []).unwrap();
    db.execute("DELETE FROM projects WHERE id='p'", []).unwrap();
    assert_eq!(
        (count("exchange_streams"), count("exchange_items")),
        (0, 0),
        "the log goes with its project"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V63 adds the manifest a resumable CLI run keeps, its resume state and the
/// Companion's read observations (ADR-037 M3). Purely additive: every
/// earlier table keeps its definition, and a run from before the upgrade has
/// no resume state, so its sessions keep the strict rule. Manifests and
/// resume state go with their run, blobs with their project, observations
/// with their tool call.
#[test]
fn v62_to_v63_keeps_earlier_runs_strict_and_adds_the_resume_manifest() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(62))
        .run(&mut db)
        .unwrap();
    db.execute_batch(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V62 fixture','C:/fixture','now','now');
         INSERT INTO terminal_runs(id,project_id,agent_role,origin,execution_mode,status,created_at,updated_at) VALUES('run','p','backend_agent','manual','cli_process','completed','now','now');",
    )
    .unwrap();
    let tables = |db: &Connection| -> Vec<String> {
        db.prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    let before = tables(&db);
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    let after = tables(&db);
    for table in before.iter().filter(|sql| {
        !rebuilt_by_v70(sql)
            && !rebuilt_by_v75(sql)
            && !rebuilt_by_v79(sql)
            && !rebuilt_by_v91(sql)
            && !dropped_by_v85(sql)
    }) {
        assert!(
            after.iter().any(|sql| without_later_columns(sql) == *table),
            "V63 rebuilds nothing: {table}"
        );
    }
    let count = |table: &str| -> u32 {
        db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        count("terminal_run_resume_state"),
        0,
        "an earlier run keeps the strict rule"
    );
    db.execute(
        "INSERT INTO terminal_run_resume_state(run_id,session_fingerprint_version) VALUES('run',3)",
        [],
    )
    .expect_err("versions are 1 or 2");
    db.execute(
        "INSERT INTO terminal_run_resume_state(run_id,session_fingerprint_version,external_changes_sha256) VALUES('run',2,'short')",
        [],
    )
    .expect_err("a change digest is a full SHA-256");
    db.execute(
        "INSERT INTO terminal_run_resume_state(run_id,session_fingerprint_version) VALUES('run',2)",
        [],
    )
    .unwrap();

    let sha = "d".repeat(64);
    db.execute(
        "INSERT INTO terminal_snapshot_blobs(project_id,sha256,content,byte_len,created_at) VALUES('p',?1,'fn a() {}',9,'now')",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO terminal_snapshot_blobs(project_id,sha256,content,byte_len,created_at) VALUES('p',?1,'big',40000,'now')",
        [&"e".repeat(64)],
    )
    .expect_err("a blob is at most 32 KiB");
    db.execute(
        "INSERT INTO terminal_run_snapshot_files(run_id,relative_path,original_sha256,projected_sha256,byte_len,blob_sha256) VALUES('run','src/a.rs',?1,?1,9,?1)",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO terminal_run_snapshot_files(run_id,relative_path,original_sha256,projected_sha256,byte_len) VALUES('run','src/b.rs','short',?1,1)",
        [&sha],
    )
    .expect_err("digests are full SHA-256");
    db.execute("DELETE FROM terminal_runs WHERE id='run'", [])
        .unwrap();
    assert_eq!(
        (
            count("terminal_run_snapshot_files"),
            count("terminal_run_resume_state")
        ),
        (0, 0),
        "a manifest and its resume state go with their run"
    );
    let blob_parent: String = db
        .query_row(
            "SELECT \"table\" || ':' || on_delete FROM pragma_foreign_key_list('terminal_snapshot_blobs')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        blob_parent, "projects:CASCADE",
        "blobs go with their project"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V64 adds the Companion's pulsation digests (ADR-037 M4). Purely additive:
/// every earlier table keeps its definition and no digest is backfilled by
/// the migration (the host derives them later). A digest is one per
/// pulsation and at most 64 KiB, its index follows it, and digests and
/// paths go with their pulsation.
#[test]
fn v63_to_v64_adds_pulsation_digests_without_backfilling_them() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(63))
        .run(&mut db)
        .unwrap();
    db.execute_batch(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','V63 fixture','C:/fixture','now','now');
         INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,pipeline_version,state_version) VALUES('pulse','p','Work','Integrator','done','now','now',4,9);",
    )
    .unwrap();
    let tables = |db: &Connection| -> Vec<String> {
        db.prepare(
            "SELECT sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    let before = tables(&db);
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    let after = tables(&db);
    for table in before.iter().filter(|sql| {
        !rebuilt_by_v70(sql)
            && !rebuilt_by_v75(sql)
            && !rebuilt_by_v79(sql)
            && !rebuilt_by_v91(sql)
            && !dropped_by_v85(sql)
    }) {
        assert!(
            after.iter().any(|sql| without_later_columns(sql) == *table),
            "V64 rebuilds nothing: {table}"
        );
    }
    let count = |table: &str| -> u32 {
        db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        count("companion_pulsation_digests"),
        0,
        "the migration derives nothing"
    );

    let sha = "f".repeat(64);
    let digest = |pulsation: &str, content: &str| {
        db.execute(
            "INSERT INTO companion_pulsation_digests(project_id,pulsation_id,digest_version,title,content,outcome,ended_at,content_sha256,created_at,updated_at)
             VALUES('p',?1,1,'Work',?2,'done','now',?3,'now','now')",
            params![pulsation, content, sha],
        )
    };
    digest("pulse", "## Decisions\nUse a sliding window.").expect("a digest");
    digest("pulse", "again").expect_err("one digest per pulsation");
    digest("other", "x").expect_err("the pulsation must exist");
    db.execute(
        "UPDATE companion_pulsation_digests SET content=?1 WHERE pulsation_id='pulse'",
        ["x".repeat(65_537)],
    )
    .expect_err("a digest is at most 64 KiB");
    db.execute(
        "UPDATE companion_pulsation_digests SET outcome='running' WHERE pulsation_id='pulse'",
        [],
    )
    .expect_err("only finished pulsations have digests");
    let indexed: u32 = db
        .query_row(
            "SELECT COUNT(*) FROM companion_pulsation_digest_fts WHERE companion_pulsation_digest_fts MATCH 'sliding'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(indexed, 1, "the index follows the digest");
    db.execute(
        "INSERT INTO companion_pulsation_paths(pulsation_id,relative_path,effect) VALUES('pulse','src/a.rs','modified')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO companion_pulsation_paths(pulsation_id,relative_path,effect) VALUES('pulse','src/b.rs','renamed')",
        [],
    )
    .expect_err("effects are modified, created or deleted");
    db.execute("DELETE FROM pulsations WHERE id='pulse'", [])
        .unwrap();
    assert_eq!(
        (
            count("companion_pulsation_digests"),
            count("companion_pulsation_paths")
        ),
        (0, 0),
        "digests and paths go with their pulsation"
    );
    let still_indexed: u32 = db
        .query_row(
            "SELECT COUNT(*) FROM companion_pulsation_digest_fts WHERE companion_pulsation_digest_fts MATCH 'sliding'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(still_indexed, 0, "the index forgets a deleted digest");
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

/// V67 adds the structured detail of an action event and when its frame
/// reached the host (ADR-040 M1). Purely additive, from V64 (`main`) and from
/// V65 (the Companion dock): older events keep their content and both new
/// columns stay NULL; only `terminal_events` gains columns.
#[test]
fn v64_and_v65_to_v67_add_event_details_without_touching_old_events() {
    for from in [64, 65] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("ikore.db");
        let mut db = Connection::open(&path).unwrap();
        db.pragma_update(None, "foreign_keys", "ON").unwrap();
        cli_migrations::migrations::runner()
            .set_target(refinery::Target::Version(from))
            .run(&mut db)
            .unwrap();
        db.execute_batch(
            "INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p','Fixture','C:/fixture','now','now');
             INSERT INTO terminal_runs(id,project_id,agent_role,origin,execution_mode,backend,status,created_at,updated_at) VALUES('run','p','backend_agent','manual','cli_process','claude','completed','now','now');
             INSERT INTO terminal_events(id,run_id,sequence,kind,stream,content,created_at) VALUES('old','run',1,'tool_use','stdout','CLI tool_use received.','now');",
        )
        .unwrap();
        let tables = |db: &Connection| -> Vec<(String, String)> {
            db.prepare(
                "SELECT name,sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
        };
        let before = tables(&db);
        drop(db);

        PersistenceService::initialize(root.path()).unwrap();
        let db = Connection::open(&path).unwrap();
        db.pragma_update(None, "foreign_keys", "ON").unwrap();
        let after = tables(&db);
        for table in before.iter().filter(|(name, _)| {
            name != "terminal_events"
                && !REBUILT_BY_V70.contains(&name.as_str())
                && !REBUILT_BY_V75.contains(&name.as_str())
                && !REBUILT_BY_V79.contains(&name.as_str())
                && !REBUILT_BY_V91.contains(&name.as_str())
                && !DROPPED_BY_V85.contains(&name.as_str())
        }) {
            assert!(
                after
                    .iter()
                    .any(|(name, sql)| name == &table.0 && without_later_columns(sql) == table.1),
                "V67 from V{from} rebuilds nothing: {table:?}"
            );
        }
        // The one table V67 changes gains only its two columns.
        let events = |tables: &[(String, String)]| {
            tables
                .iter()
                .find(|(name, _)| name == "terminal_events")
                .map(|(_, sql)| sql.clone())
                .unwrap()
        };
        assert_eq!(without_later_columns(&events(&after)), events(&before));
        let old: (String, Option<String>, Option<String>) = db
            .query_row(
                "SELECT content,detail_json,observed_at FROM terminal_events WHERE id='old'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(old, ("CLI tool_use received.".into(), None, None));
        db.execute(
            "INSERT INTO terminal_events(id,run_id,sequence,kind,stream,content,created_at,detail_json,observed_at)
             VALUES('new','run',2,'tool_use',NULL,'Read · src/a.rs','now',?1,'2026-11-15T00:00:00.000Z')",
            [r#"{"type":"action_call","v":1,"ordinal":1,"kind":"read","name":"Read"}"#],
        )
        .expect("an action event");
        db.execute(
            "INSERT INTO terminal_events(id,run_id,sequence,kind,content,created_at,detail_json)
             VALUES('bad','run',3,'system','x','now','not json')",
            [],
        )
        .expect_err("the detail is JSON");
    }
}

/// Feature 25, M4: upgrading a populated V74 database to V75 rebuilds
/// `checkpoints`, `stage_failure_requests` and `checkpoint_approval_receipts`
/// without rebuilding `terminal_runs`, preserves all columns/indexes/triggers/
/// child foreign keys, matches a fresh V75 database schema verbatim, and
/// enforces all new verifier constraints and cascades.
#[test]
fn v74_to_v75_rebuilds_checkpoint_tables_and_adds_stage_verifiers() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(74))
        .run(&mut db)
        .unwrap();

    let sha_a = "a".repeat(64);
    let sha_b = "b".repeat(64);
    db.execute_batch(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
           VALUES('p72','V72 Fixture','/tmp/v72','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z');
         INSERT INTO pulsations(id,project_id,feature_name,stage,status,pipeline_version,input_revision,state_version,created_at,updated_at)
           VALUES('pulse72','p72','M4 upgrade','Code','running',4,2,5,'2026-11-24T00:00:00Z','2026-11-24T00:00:00Z');
         INSERT INTO jobs(id,pulsation_id,project_id,kind,status,input_revision,generation,state_version,idempotency_key,created_at,updated_at)
           VALUES('job72','pulse72','p72','run_stage::Code','done',2,3,5,'job72','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z');
         INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,input_revision,state_version,producer_job_id,generation,purpose,visualizer_brief_json)
           VALUES('cp-review','pulse72','Code','approved','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z','artifact_review',2,5,'job72',3,'artifact_review','{\"summary\":\"preserved\"}');
         INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,input_revision,state_version,producer_job_id,generation,purpose)
           VALUES('cp-fail','pulse72','Code','pending','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z','stage_failure',2,5,'job72',3,'stage_failure');
         INSERT INTO checkpoint_visualizations(checkpoint_id,pulsation_id,job_id,state,calls,brief_json,created_at,updated_at)
           VALUES('cp-review','pulse72','job72','validated',1,'{\"summary\":\"preserved\"}','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z');
         UPDATE pulsations SET integration_checkpoint_id='cp-review' WHERE id='pulse72';
         INSERT INTO stage_failure_requests(checkpoint_id,pulsation_id,job_id,stage,failure_class,allow_retry,allow_revision,revision_stage,error_code,diagnostic,created_at,updated_at,stage_execution_id,allowed_revision_targets_json,remaining_budget_json)
           VALUES('cp-fail','pulse72','job72','Code','validation_failed',1,1,'Code','E_VAL','failed checks','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z','exec72','[\"Code\",\"SPECIFICATION\"]','{\"extraInvocations\":1}');",
    )
    .unwrap();
    db.execute(
        "INSERT INTO checkpoint_approval_receipts(checkpoint_id,pulsation_id,purpose,decision,receipt_json,receipt_sha256,mandate_revision,created_at)
           VALUES('cp-review','pulse72','artifact_review','approved','{\"stage\":\"SPECIFICATION\"}',?1,1,'2026-11-24T00:00:00Z')",
        [&sha_a],
    )
    .unwrap();

    let table_sqls = |conn: &Connection| -> Vec<(String, String)> {
        conn.prepare(
            "SELECT name, sql FROM sqlite_master WHERE type='table' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    let before = table_sqls(&db);
    drop(db);

    // Double initialize verifies idempotency and checksum stability on reopen.
    PersistenceService::initialize(root.path()).unwrap();
    PersistenceService::initialize(root.path()).unwrap();

    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();

    // 1. Migration version, integrity, and foreign keys.
    let max_version: i64 = db
        .query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(max_version, latest_migration_version());
    assert!(max_version >= 75);
    let v75_count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM refinery_schema_history WHERE version=75",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(v75_count, 1);
    let integrity: String = db
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let fk_errors: i64 = db
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_errors, 0);

    // 2. Non-rebuilt tables untouched (including terminal_runs).
    let after = table_sqls(&db);
    for table in before.iter().filter(|(name, _)| {
        !REBUILT_BY_V75.contains(&name.as_str())
            && !REBUILT_BY_V79.contains(&name.as_str())
            && !REBUILT_BY_V91.contains(&name.as_str())
            && !DROPPED_BY_V85.contains(&name.as_str())
    }) {
        let expected_sql = without_later_columns(&table.1);
        assert!(
            after
                .iter()
                .any(|(name, sql)| name == &table.0 && without_later_columns(sql) == expected_sql),
            "V75 must not rebuild table: {:?}",
            table.0
        );
    }
    assert!(before.iter().any(|(name, _)| name == "terminal_runs"));

    // 3. Upgraded vs fresh V75 sqlite_master exact parity (tables, indexes, triggers).
    let fresh_root = tempfile::tempdir().unwrap();
    PersistenceService::initialize(fresh_root.path()).unwrap();
    let fresh_db = Connection::open(fresh_root.path().join("ikore.db")).unwrap();
    let schema_objects = |conn: &Connection| -> Vec<(String, String, String, Option<String>)> {
        conn.prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    assert_eq!(schema_objects(&db), schema_objects(&fresh_db));

    // 4. Populated data preservation + zero _v75 FK rewrites + zero implicit FK targets.
    let vis_brief: Option<String> = db
        .query_row(
            "SELECT visualizer_brief_json FROM checkpoints WHERE id='cp-review'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(vis_brief.as_deref(), Some(r#"{"summary":"preserved"}"#));
    let cp_count: i64 = db
        .query_row("SELECT count(*) FROM checkpoints", [], |r| r.get(0))
        .unwrap();
    assert_eq!(cp_count, 2);
    let integration_cp: Option<String> = db
        .query_row(
            "SELECT integration_checkpoint_id FROM pulsations WHERE id='pulse72'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(integration_cp.as_deref(), Some("cp-review"));
    let vis_row_count: i64 = db
        .query_row(
            "SELECT count(*) FROM checkpoint_visualizations WHERE checkpoint_id='cp-review'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(vis_row_count, 1);

    for (table_name, _) in &after {
        let mut stmt = db
            .prepare(&format!("PRAGMA foreign_key_list(\"{table_name}\")"))
            .unwrap();
        let fks: Vec<(String, Option<String>)> = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(2)?, r.get::<_, Option<String>>(4)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (target_table, target_col) in fks {
            assert!(
                !target_table.contains("_v75"),
                "FK in {table_name} was rewritten to temporary table {target_table}"
            );
            assert!(
                target_col.is_some(),
                "FK in {table_name} -> {target_table} must specify explicit parent column"
            );
        }
    }

    let preserved_failure: (
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
        Option<String>,
    ) = db
        .query_row(
            "SELECT stage_execution_id, allowed_revision_targets_json, remaining_budget_json, allow_continue_anyway, justification
             FROM stage_failure_requests WHERE checkpoint_id='cp-fail'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        preserved_failure,
        (
            Some("exec72".into()),
            Some(r#"["Code","SPECIFICATION"]"#.into()),
            Some(r#"{"extraInvocations":1}"#.into()),
            0,
            None,
        )
    );
    let receipt_row: (String, String, String, String, Option<i64>) = db
        .query_row(
            "SELECT purpose, decision, receipt_json, receipt_sha256, mandate_revision
             FROM checkpoint_approval_receipts WHERE checkpoint_id='cp-review'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        receipt_row,
        (
            "artifact_review".into(),
            "approved".into(),
            r#"{"stage":"SPECIFICATION"}"#.into(),
            sha_a.clone(),
            Some(1),
        )
    );

    // 5. Partial unique index idx_checkpoint_producer + widened kind/purpose CHECKs.
    for id in ["ve-1", "ve-2"] {
        db.execute(
            "INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,producer_job_id,generation,purpose)
               VALUES(?1,'pulse72','Code','pending','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z','verification_error','job72',3,'verification_error')",
            [id],
        )
        .expect("multiple verification_error checkpoints on same producer_job_id+generation must succeed");
    }
    db.execute(
        "INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,producer_job_id,generation,purpose)
           VALUES('dup-review','pulse72','Code','pending','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z','artifact_review','job72',3,'artifact_review')",
        [],
    )
    .expect_err("duplicate non-verification_error producer checkpoint must still fail");
    db.execute(
        "INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,purpose)
           VALUES('bad-kind','pulse72','Code','pending','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z','made_up','artifact_review')",
        [],
    )
    .expect_err("unknown kind must fail");
    db.execute(
        "INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,purpose)
           VALUES('bad-purpose','pulse72','Code','pending','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z','artifact_review','made_up')",
        [],
    )
    .expect_err("unknown purpose must fail");

    // 6. Widened stage_failure_requests CHECKs.
    db.execute(
        "INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,producer_job_id,generation,purpose)
           VALUES('cp-ver-rej','pulse72','Code','pending','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z','stage_failure','job72',4,'stage_failure')",
        [],
    )
    .unwrap();
    let max_justification = "x".repeat(500);
    db.execute(
        "INSERT INTO stage_failure_requests(checkpoint_id,pulsation_id,job_id,stage,failure_class,allow_retry,allow_revision,error_code,diagnostic,decision,allow_continue_anyway,justification,created_at,updated_at)
           VALUES('cp-ver-rej','pulse72','job72','Code','verification_rejected',0,0,'E_VER','verifier rejected','continue_anyway',1,?1,'2026-11-24T00:00:00Z','2026-11-24T00:00:00Z')",
        [&max_justification],
    )
    .expect("verification_rejected + continue_anyway + 500-char justification must succeed");

    db.execute(
        "INSERT INTO checkpoints(id,pulsation_id,stage,status,created_at,updated_at,kind,producer_job_id,generation,purpose)
           VALUES('cp-bad-fail','pulse72','Code','pending','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z','stage_failure','job72',5,'stage_failure')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO stage_failure_requests(checkpoint_id,pulsation_id,job_id,stage,failure_class,allow_retry,allow_revision,allow_continue_anyway,error_code,diagnostic,created_at,updated_at)
           VALUES('cp-bad-fail','pulse72','job72','Code','verification_rejected',0,0,0,'E_VER','abort-only','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z')",
        [],
    )
    .expect_err("abort-only stage_failure_requests must fail");
    let too_long_justification = "x".repeat(501);
    db.execute(
        "INSERT INTO stage_failure_requests(checkpoint_id,pulsation_id,job_id,stage,failure_class,allow_retry,allow_revision,allow_continue_anyway,error_code,diagnostic,justification,created_at,updated_at)
           VALUES('cp-bad-fail','pulse72','job72','Code','verification_rejected',0,0,1,'E_VER','too long',?1,'2026-11-24T00:00:00Z','2026-11-24T00:00:00Z')",
        [&too_long_justification],
    )
    .expect_err("justification > 500 chars must fail");
    db.execute(
        "INSERT INTO stage_failure_requests(checkpoint_id,pulsation_id,job_id,stage,failure_class,allow_retry,allow_revision,error_code,diagnostic,created_at,updated_at)
           VALUES('cp-bad-fail','pulse72','job72','Code','unknown_class',1,0,'E_VER','bad class','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z')",
        [],
    )
    .expect_err("unknown failure_class must fail");
    db.execute(
        "INSERT INTO stage_failure_requests(checkpoint_id,pulsation_id,job_id,stage,failure_class,allow_retry,allow_revision,error_code,diagnostic,decision,created_at,updated_at)
           VALUES('cp-bad-fail','pulse72','job72','Code','verification_rejected',1,0,'E_VER','bad decision','made_up','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z')",
        [],
    )
    .expect_err("unknown decision must fail");

    // 7. checkpoint_approval_receipts widened CHECKs + append-only trigger survival.
    for (cp_id, purpose, decision) in [
        ("rc-1", "stage_failure", "continue_anyway"),
        ("rc-2", "verification_error", "retry_verifier"),
        ("rc-3", "verification_error", "skip_verifier"),
        ("rc-4", "verification_error", "abort"),
    ] {
        db.execute(
            "INSERT INTO checkpoint_approval_receipts(checkpoint_id,pulsation_id,purpose,decision,receipt_json,receipt_sha256,created_at)
               VALUES(?1,'pulse72',?2,?3,'{}',?4,'2026-11-24T00:00:00Z')",
            rusqlite::params![cp_id, purpose, decision, sha_b],
        )
        .expect("M4 approval receipt purpose/decision must succeed");
    }
    db.execute(
        "INSERT INTO checkpoint_approval_receipts(checkpoint_id,pulsation_id,purpose,decision,receipt_json,receipt_sha256,created_at)
           VALUES('rc-bad-p','pulse72','made_up','abort','{}',?1,'2026-11-24T00:00:00Z')",
        [&sha_b],
    )
    .expect_err("unknown receipt purpose must fail");
    db.execute(
        "INSERT INTO checkpoint_approval_receipts(checkpoint_id,pulsation_id,purpose,decision,receipt_json,receipt_sha256,created_at)
           VALUES('rc-bad-d','pulse72','verification_error','made_up','{}',?1,'2026-11-24T00:00:00Z')",
        [&sha_b],
    )
    .expect_err("unknown receipt decision must fail");
    db.execute(
        "UPDATE checkpoint_approval_receipts SET decision='rejected' WHERE checkpoint_id='cp-review'",
        [],
    )
    .expect_err("checkpoint_approval_receipts_append_only trigger must survive rebuild");

    // 8. All 4 new verifier tables: constraints, uniqueness, ON DELETE RESTRICT, and cascades.
    db.execute(
        "INSERT INTO stage_verifiers(id,project_id,stage,label,position,enabled,reject_limit,agent_json,instructions,version,created_at,updated_at)
           VALUES('v1','p72','SPECIFICATION','Spec check',0,1,2,'{\"transport\":\"cli\"}','Check spec.',1,'2026-11-24T00:00:00Z','2026-11-24T00:00:00Z')",
        [],
    )
    .expect("valid stage_verifier must insert");
    db.execute(
        "INSERT INTO stage_verifiers(id,project_id,stage,label,position,enabled,reject_limit,agent_json,instructions,version,created_at,updated_at)
           VALUES('v-unused','p72','Code','Advisory',1,1,0,'{\"transport\":\"cli\"}','Advise.',1,'2026-11-24T00:00:00Z','2026-11-24T00:00:00Z')",
        [],
    )
    .expect("advisory verifier (reject_limit=0) must insert");
    // Invalid stage_verifiers rows
    for (bad_id, stage, label, limit, agent_json, instructions) in [
        ("b1", "Specification", "Bad case", 2, "{}", "inst"),
        ("b2", "Unknown", "Bad stage", 2, "{}", "inst"),
        ("b3", "Code", "   ", 2, "{}", "inst"),
        ("b4", "Code", &"l".repeat(61), 2, "{}", "inst"),
        ("b5", "SPECIFICATION", "Spec check", 2, "{}", "dup label"),
        ("b6", "Code", "Neg limit", -1, "{}", "inst"),
        ("b7", "Code", "High limit", 6, "{}", "inst"),
        ("b8", "Code", "Bad json", 2, "not-json", "inst"),
        ("b9", "Code", "Too long", 2, "{}", &"x".repeat(16385)),
    ] {
        db.execute(
            "INSERT INTO stage_verifiers(id,project_id,stage,label,position,enabled,reject_limit,agent_json,instructions,version,created_at,updated_at)
               VALUES(?1,'p72',?2,?3,0,1,?4,?5,?6,1,'2026-11-24T00:00:00Z','2026-11-24T00:00:00Z')",
            rusqlite::params![bad_id, stage, label, limit, agent_json, instructions],
        )
        .expect_err(&format!("invalid stage_verifier {bad_id} must fail"));
    }

    // stage_verifier_runs: attempt=1 & attempt=2 + nullable started_at/llm_execution_id + cancelled status
    db.execute(
        "INSERT INTO stage_verifier_runs(id,verifier_id,config_json,pulsation_id,stage,stage_job_id,stage_generation,attempt,recovery_count,status,llm_execution_id,created_at,started_at)
           VALUES('vr1','v1','{}','pulse72','SPECIFICATION','job72',3,1,0,'error','llm-1','2026-11-24T00:00:00Z','2026-11-24T00:00:01Z')",
        [],
    )
    .expect("attempt 1 must insert");
    db.execute(
        "INSERT INTO stage_verifier_runs(id,verifier_id,config_json,pulsation_id,stage,stage_job_id,stage_generation,attempt,recovery_count,status,created_at)
           VALUES('vr2','v1','{}','pulse72','SPECIFICATION','job72',3,2,1,'cancelled','2026-11-24T00:00:02Z')",
        [],
    )
    .expect("attempt 2 with recovery_count=1 and status=cancelled must insert");
    db.execute(
        "INSERT INTO stage_verifier_runs(id,verifier_id,config_json,pulsation_id,stage,stage_job_id,stage_generation,attempt,recovery_count,status,created_at)
           VALUES('vr-dup','v1','{}','pulse72','SPECIFICATION','job72',3,1,0,'pending','2026-11-24T00:00:03Z')",
        [],
    )
    .expect_err("duplicate (verifier_id, stage_job_id, stage_generation, attempt) must fail");
    db.execute(
        "INSERT INTO stage_verifier_runs(id,verifier_id,config_json,pulsation_id,stage,stage_job_id,stage_generation,attempt,recovery_count,status,created_at)
           VALUES('vr-a0','v1','{}','pulse72','SPECIFICATION','job72',3,0,0,'pending','2026-11-24T00:00:03Z')",
        [],
    )
    .expect_err("attempt=0 must fail");
    db.execute(
        "INSERT INTO stage_verifier_runs(id,verifier_id,config_json,pulsation_id,stage,stage_job_id,stage_generation,attempt,recovery_count,status,created_at)
           VALUES('vr-rneg','v1','{}','pulse72','SPECIFICATION','job72',3,3,-1,'pending','2026-11-24T00:00:03Z')",
        [],
    )
    .expect_err("recovery_count=-1 must fail");
    db.execute(
        "INSERT INTO stage_verifier_runs(id,verifier_id,config_json,pulsation_id,stage,stage_job_id,stage_generation,attempt,recovery_count,status,created_at)
           VALUES('vr-stat','v1','{}','pulse72','SPECIFICATION','job72',3,3,0,'made_up','2026-11-24T00:00:03Z')",
        [],
    )
    .expect_err("invalid status must fail");
    db.execute(
        "INSERT INTO stage_verifier_runs(id,verifier_id,config_json,pulsation_id,stage,stage_job_id,stage_generation,attempt,recovery_count,status,verdict_json,created_at)
           VALUES('vr-vjson','v1','{}','pulse72','SPECIFICATION','job72',3,3,0,'passed','not-json','2026-11-24T00:00:03Z')",
        [],
    )
    .expect_err("invalid verdict_json must fail");

    // ON DELETE RESTRICT protects historical verifier runs, while unused verifier deletes cleanly.
    db.execute("DELETE FROM stage_verifiers WHERE id='v1'", [])
        .expect_err("ON DELETE RESTRICT must refuse deleting a verifier with runs");
    db.execute("DELETE FROM stage_verifiers WHERE id='v-unused'", [])
        .expect("deleting a verifier with zero runs must succeed");

    // pulsation_stage_verification
    db.execute(
        "INSERT INTO pulsation_stage_verification(pulsation_id,stage,stage_generation,stage_job_id,input_revision,state,deferred_disposition,updated_at)
           VALUES('pulse72','Code',3,'job72',2,'running','advance:Test','2026-11-24T00:00:00Z')",
        [],
    )
    .expect("valid advance disposition must insert");
    db.execute(
        "INSERT INTO pulsation_stage_verification(pulsation_id,stage,stage_generation,stage_job_id,input_revision,state,deferred_disposition,updated_at)
           VALUES('pulse72','SPECIFICATION',1,'job72',2,'passed','await_review','2026-11-24T00:00:00Z')",
        [],
    )
    .expect("valid await_review disposition must insert");
    db.execute(
        "INSERT INTO pulsation_stage_verification(pulsation_id,stage,stage_generation,stage_job_id,input_revision,state,deferred_disposition,updated_at)
           VALUES('pulse72','Code',3,'job72',2,'running','await_review','2026-11-24T00:00:00Z')",
        [],
    )
    .expect_err("duplicate primary key must fail");
    db.execute(
        "INSERT INTO pulsation_stage_verification(pulsation_id,stage,stage_generation,stage_job_id,input_revision,state,deferred_disposition,updated_at)
           VALUES('pulse72','Test',1,'job72',2,'made_up','await_review','2026-11-24T00:00:00Z')",
        [],
    )
    .expect_err("invalid state must fail");
    db.execute(
        "INSERT INTO pulsation_stage_verification(pulsation_id,stage,stage_generation,stage_job_id,input_revision,state,deferred_disposition,updated_at)
           VALUES('pulse72','Test',1,'job72',2,'running','advance:Intake','2026-11-24T00:00:00Z')",
        [],
    )
    .expect_err("invalid deferred_disposition must fail");

    // verification_error_requests + checkpoint cascade
    db.execute(
        "INSERT INTO verification_error_requests(checkpoint_id,pulsation_id,verifier_run_id,stage,error_message,decision,created_at,updated_at)
           VALUES('ve-1','pulse72','vr1','SPECIFICATION','CLI crashed','retry_verifier','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z')",
        [],
    )
    .expect("valid verification_error_requests must insert");
    db.execute(
        "INSERT INTO verification_error_requests(checkpoint_id,pulsation_id,verifier_run_id,stage,error_message,decision,created_at,updated_at)
           VALUES('ve-2','pulse72','vr1','SPECIFICATION','CLI crashed','made_up','2026-11-24T00:00:00Z','2026-11-24T00:00:00Z')",
        [],
    )
    .expect_err("invalid verification_error decision must fail");
    db.execute("DELETE FROM checkpoints WHERE id='ve-1'", [])
        .unwrap();
    let remaining_verr: i64 = db
        .query_row(
            "SELECT count(*) FROM verification_error_requests WHERE checkpoint_id='ve-1'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remaining_verr, 0);

    // Deleting the pulsation cascades all run/checkpoint/verification tables, unblocking verifier deletion.
    db.execute(
        "UPDATE pulsations SET integration_checkpoint_id=NULL WHERE id='pulse72'",
        [],
    )
    .unwrap();
    db.execute("DELETE FROM pulsations WHERE id='pulse72'", [])
        .unwrap();
    for table in [
        "stage_verifier_runs",
        "pulsation_stage_verification",
        "verification_error_requests",
        "checkpoints",
        "stage_failure_requests",
        "checkpoint_approval_receipts",
    ] {
        let count: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "{table} must cascade to 0 rows");
    }
    db.execute("DELETE FROM stage_verifiers WHERE id='v1'", [])
        .expect("verifier deletes cleanly once its runs are gone");
    let final_fk_errors: i64 = db
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(final_fk_errors, 0);
}

#[test]
fn v75_to_v76_adds_project_git_rules() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(75))
        .run(&mut db)
        .unwrap();

    db.execute(
        "INSERT INTO projects(id,name,workspace_path,is_archived,created_at,updated_at)
         VALUES('proj75','Repo','/tmp/repo',0,'2026-11-25T00:00:00Z','2026-11-25T00:00:00Z')",
        [],
    )
    .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&db_path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    let max_version: i64 = db
        .query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(max_version, latest_migration_version());
    assert!(max_version >= 76);

    let sha = "a".repeat(64);
    db.execute(
        "INSERT INTO project_git_rules(project_id,version,enabled,rules_json,rules_sha256,created_at)
         VALUES('proj75',1,0,'{}',?1,'2026-11-25T00:00:00Z')",
        [&sha],
    )
    .expect("valid project_git_rules row inserts after V76");

    db.execute(
        "INSERT INTO project_git_rules(project_id,version,enabled,rules_json,rules_sha256,created_at)
         VALUES('proj75',0,0,'{}',?1,'2026-11-25T00:00:00Z')",
        [&sha],
    )
    .expect_err("version 0 must fail CHECK");

    db.execute("DELETE FROM projects WHERE id='proj75'", [])
        .unwrap();
    let remaining: i64 = db
        .query_row(
            "SELECT count(*) FROM project_git_rules WHERE project_id='proj75'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remaining, 0);
    let fk_errors: i64 = db
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_errors, 0);
}

#[test]
fn v76_to_v77_adds_git_operations_and_commit_state() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(76))
        .run(&mut db)
        .unwrap();

    db.execute(
        "INSERT INTO projects(id,name,workspace_path,is_archived,created_at,updated_at)
         VALUES('proj76','Repo','/tmp/repo76',0,'2026-11-25T00:00:00Z','2026-11-25T00:00:00Z')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO pulsations(id,project_id,feature_name,status,stage,queue_sequence,created_at,updated_at)
         VALUES('pulse76','proj76','Feature 76','done','Integrator',1,'2026-11-25T00:00:00Z','2026-11-25T00:00:00Z')",
        [],
    )
    .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&db_path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    let max_version: i64 = db
        .query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(max_version, latest_migration_version());
    assert!(max_version >= 77);

    let sha = "b".repeat(64);
    db.execute(
        "INSERT INTO git_operations(id,project_id,kind,pulsation_id,rules_version,rules_sha256,status,started_at)
         VALUES('op77','proj76','commit','pulse76',1,?1,'succeeded','2026-11-25T00:00:00Z')",
        [&sha],
    )
    .expect("valid git_operations row inserts after V77");

    db.execute(
        "INSERT INTO pulsation_commit_state(pulsation_id,project_id,completed_at,state,skip_reason,updated_at)
         VALUES('pulse76','proj76','2026-11-25T00:00:00Z','skipped','already_in_head','2026-11-25T00:00:00Z')",
        [],
    )
    .expect("valid skipped pulsation_commit_state row inserts");

    db.execute(
        "INSERT INTO pulsation_commit_state(pulsation_id,project_id,completed_at,state,skip_reason,updated_at)
         VALUES('pulse76_bad','proj76','2026-11-25T00:00:00Z','skipped','', '2026-11-25T00:00:00Z')",
        [],
    )
    .expect_err("empty skip_reason must fail CHECK");

    db.execute("DELETE FROM projects WHERE id='proj76'", [])
        .unwrap();
    let remaining_ops: i64 = db
        .query_row("SELECT count(*) FROM git_operations", [], |r| r.get(0))
        .unwrap();
    let remaining_state: i64 = db
        .query_row("SELECT count(*) FROM pulsation_commit_state", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(remaining_ops, 0);
    assert_eq!(remaining_state, 0);
}

#[test]
fn v77_to_v78_adds_step_run_git_operation_id() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(77))
        .run(&mut db)
        .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    let db = Connection::open(&db_path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    let max_version: i64 = db
        .query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(max_version, latest_migration_version());
    assert!(max_version >= 78);

    let has_col: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('custom_pipeline_step_runs') WHERE name='git_operation_id')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        has_col,
        "custom_pipeline_step_runs.git_operation_id must exist after V78"
    );
}

#[test]
fn v78_to_v79_adds_default_agent_pipelines_and_domain_outbox() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(78))
        .run(&mut db)
        .unwrap();

    let sha = "a".repeat(64);
    let def = r#"{"schemaVersion":1,"trigger":{"kind":"manual"},"steps":[{"id":"git-c","kind":"host_tool","label":"Commit","tool":"git.commit"}]}"#;
    let payload = r#"{"kind":"manual"}"#;
    db.execute(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
         VALUES('proj78','Project 78','C:/fixture-78','2026-11-26T00:00:00Z','2026-11-26T00:00:00Z')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO pulsations(id,project_id,feature_name,status,stage,queue_sequence,created_at,updated_at)
         VALUES('pulse78','proj78','Feature 78','done','Integrator',1,'2026-11-26T00:00:00Z','2026-11-26T00:00:00Z')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO git_operations(id,project_id,kind,pulsation_id,rules_version,rules_sha256,status,started_at)
         VALUES('op78','proj78','commit','pulse78',1,?1,'succeeded','2026-11-26T00:00:00Z')",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipelines(id,scope,project_id,name,description,current_version,archived,created_at,updated_at)
         VALUES('pipe78','project','proj78','User Flow','',1,0,'2026-11-26T00:00:00Z','2026-11-26T00:00:00Z')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipeline_versions(pipeline_id,version,definition_json,definition_sha256,created_at)
         VALUES('pipe78',1,?1,?2,'2026-11-26T00:00:00Z')",
        params![def, sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipeline_runs(id,pipeline_id,version,project_id,trigger_kind,trigger_payload_json,resolved_definition_json,resolved_sha256,status,current_step,created_at,updated_at)
         VALUES('run78','pipe78',1,'proj78','manual',?1,?2,?3,'done',0,'2026-11-26T00:00:00Z','2026-11-26T00:00:00Z')",
        params![payload, def, sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipeline_step_runs(run_id,step_index,attempt,step_id,kind,status,git_operation_id)
         VALUES('run78',0,1,'git-c','host_tool','done','op78')",
        [],
    )
    .unwrap();
    drop(db);

    PersistenceService::initialize(root.path()).unwrap();
    PersistenceService::initialize(root.path()).unwrap();

    let db = Connection::open(&db_path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    let max_version: i64 = db
        .query_row(
            "SELECT MAX(version) FROM refinery_schema_history",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(max_version, latest_migration_version());
    assert!(max_version >= 79);

    let integrity: String = db
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    let fk_errors: i64 = db
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_errors, 0);

    // Populated rows survived rebuilds intact.
    let preserved_git_op: Option<String> = db
        .query_row(
            "SELECT git_operation_id FROM custom_pipeline_step_runs WHERE run_id='run78' AND step_index=0 AND attempt=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(preserved_git_op.as_deref(), Some("op78"));

    // Upgraded vs fresh V79 sqlite_master exact parity.
    let fresh_root = tempfile::tempdir().unwrap();
    PersistenceService::initialize(fresh_root.path()).unwrap();
    let fresh_db = Connection::open(fresh_root.path().join("ikore.db")).unwrap();
    let schema_objects = |conn: &Connection| -> Vec<(String, String, String, Option<String>)> {
        conn.prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    assert_eq!(schema_objects(&db), schema_objects(&fresh_db));

    // New domain_event and canonical constraints work as expected.
    db.execute(
        "INSERT INTO domain_trigger_outbox(id,project_id,event,stage,subject_id,payload_json,created_at)
         VALUES('ev79','proj78','checkpoint_ready','Integrator','cp1','{\"event\":\"checkpoint_ready\"}','2026-11-26T00:00:00Z')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipeline_runs(id,pipeline_id,version,project_id,trigger_kind,trigger_payload_json,resolved_definition_json,resolved_sha256,status,current_step,created_at,updated_at,domain_event_id)
         VALUES('run79','pipe78',1,'proj78','domain_event',?1,?2,?3,'queued',0,'2026-11-26T00:00:00Z','2026-11-26T00:00:00Z','ev79')",
        params![payload, def, sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO custom_pipeline_step_runs(run_id,step_index,attempt,step_id,kind,status)
         VALUES('run79',0,1,'canon','canonical','queued')",
        [],
    )
    .unwrap();
}

#[test]
fn v79_to_v80_adds_project_scoped_search_traces_and_preserves_projects() {
    let root = tempfile::tempdir().expect("database root");
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).expect("open fixture");
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(79))
        .run(&mut db)
        .expect("migrate fixture to V79");
    db.execute(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
         VALUES('executor','Executing project','C:/v79-fixture','now','now')",
        [],
    )
    .expect("seed project");
    drop(db);

    PersistenceService::initialize(root.path()).expect("upgrade existing database");
    let conn = Connection::open(&db_path).expect("open upgraded database");
    conn.pragma_update(None, "foreign_keys", "ON")
        .expect("enable foreign keys");
    let version = conn
        .query_row(
            "SELECT max(version) FROM refinery_schema_history",
            [],
            |row| row.get::<_, i64>(0),
        )
        .expect("schema version");
    assert_eq!(version, latest_migration_version());
    assert!(version >= 80);
    let name = conn
        .query_row(
            "SELECT name FROM projects WHERE id = 'executor'",
            [],
            |row| row.get::<_, String>(0),
        )
        .expect("original project survived");
    assert_eq!(name, "Executing project");

    let foreign_key: (String, String, String) = conn
        .query_row(
            "SELECT \"table\", \"to\", on_delete FROM pragma_foreign_key_list('sky_search_traces')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("trace ownership foreign key");
    assert_eq!(
        foreign_key,
        ("projects".to_owned(), "id".to_owned(), "CASCADE".to_owned())
    );
    conn.execute(
        "INSERT INTO sky_search_traces(project_id,execution_id,query_index,query_type,head_oid,model_digest)
         VALUES('executor','exec-1',0,'project','head','digest')", [],
    ).expect("insert trace from upgraded database");
    let metadata: (Option<String>, bool, String) = conn
        .query_row(
            "SELECT sources_json,truncated,created_at FROM sky_search_traces",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("trace defaults");
    assert!(metadata.0.is_none());
    assert!(!metadata.1);
    assert!(!metadata.2.is_empty());
    conn.execute("DELETE FROM projects WHERE id = 'executor'", [])
        .expect("remove executing project");
    let traces: i64 = conn
        .query_row("SELECT count(*) FROM sky_search_traces", [], |row| {
            row.get(0)
        })
        .expect("trace count after cascading deletion");
    assert_eq!(traces, 0);
}

#[test]
fn v82_to_v83_adds_sky_git_state_preserving_populated_v82_rows() {
    let root = tempfile::tempdir().expect("database root");
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).expect("open fixture");
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(82))
        .run(&mut db)
        .expect("migrate fixture to V82");
    db.pragma_update(None, "foreign_keys", "ON")
        .expect("enable foreign keys");
    db.execute(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
         VALUES('proj-v82','Project V82','C:/v82-fixture','2026-12-05T00:00:00Z','2026-12-05T00:00:00Z')",
        [],
    )
    .expect("seed v82 project");
    db.execute(
        "INSERT INTO sky_events(project_id,branch_ref,generation_seq,event,head_oid,envelope_json)
         VALUES('proj-v82','main',1,'stars.stale','aaaa1111','{\"event\":\"stars.stale\"}')",
        [],
    )
    .expect("seed v82 sky_events row");
    drop(db);

    PersistenceService::initialize(root.path()).expect("upgrade V82 database to latest");
    let conn = Connection::open(&db_path).expect("open upgraded database");
    conn.pragma_update(None, "foreign_keys", "ON")
        .expect("enable foreign keys");
    let version: i64 = conn
        .query_row(
            "SELECT max(version) FROM refinery_schema_history",
            [],
            |row| row.get(0),
        )
        .expect("schema version");
    assert_eq!(version, latest_migration_version());
    assert!(version >= 83);

    // Populated V82 rows survive untouched.
    let preserved_events: i64 = conn
        .query_row(
            "SELECT count(*) FROM sky_events WHERE project_id = 'proj-v82'",
            [],
            |r| r.get(0),
        )
        .expect("preserved v82 sky_events");
    assert_eq!(preserved_events, 1);

    // New V83 tables enforce JSON validity, PKs, Nebula `-` head_oid marker, and FK cascade.
    conn.execute(
        "INSERT INTO sky_publication_receipts(publication_id,project_id,branch_ref,base_oid,path_blobs_json)
         VALUES('pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A','proj-v82','main','aaaa1111','[[\"observatory/a.md\",\"blob1\"]]')",
        [],
    )
    .expect("insert publication receipt");
    assert!(
        conn.execute(
            "INSERT INTO sky_publication_receipts(publication_id,project_id,branch_ref,base_oid,path_blobs_json)
             VALUES('pub_bad','proj-v82','main','aaaa1111','not-json')",
            [],
        )
        .is_err(),
        "path_blobs_json CHECK(json_valid) must reject invalid JSON"
    );

    conn.execute(
        "INSERT INTO sky_human_edit_state(project_id,checkout_key,head_oid,state_json)
         VALUES('proj-v82','main','aaaa1111','{\"constellations\":[]}')",
        [],
    )
    .expect("insert branch human edit state");
    conn.execute(
        "INSERT INTO sky_human_edit_state(project_id,checkout_key,head_oid,state_json)
         VALUES('proj-v82','nebula:docs','-','{\"constellations\":[]}')",
        [],
    )
    .expect("insert Nebula '-' human edit state");
    assert!(
        conn.execute(
            "INSERT INTO sky_human_edit_state(project_id,checkout_key,head_oid,state_json)
             VALUES('proj-v82','feat/x','bbbb2222','{bad')",
            [],
        )
        .is_err(),
        "state_json CHECK(json_valid) must reject invalid JSON"
    );

    let index_exists: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master
             WHERE type = 'index' AND name = 'idx_sky_publication_receipts_project_branch'",
            [],
            |r| r.get(0),
        )
        .expect("check receipt index");
    assert_eq!(index_exists, 1);

    // Project deletion cascades cleanly to both V83 tables.
    conn.execute("DELETE FROM projects WHERE id = 'proj-v82'", [])
        .expect("delete project");
    let remaining_receipts: i64 = conn
        .query_row("SELECT count(*) FROM sky_publication_receipts", [], |r| {
            r.get(0)
        })
        .unwrap();
    let remaining_human: i64 = conn
        .query_row("SELECT count(*) FROM sky_human_edit_state", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(remaining_receipts, 0);
    assert_eq!(remaining_human, 0);

    // Upgraded vs fresh schema parity check.
    let fresh_root = tempfile::tempdir().unwrap();
    PersistenceService::initialize(fresh_root.path()).unwrap();
    let fresh_db = Connection::open(fresh_root.path().join("ikore.db")).unwrap();
    let schema_objects = |c: &Connection| -> Vec<(String, String, String, Option<String>)> {
        c.prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    assert_eq!(schema_objects(&conn), schema_objects(&fresh_db));
}

#[test]
fn v83_to_v84_adds_sky_ui_state_preserving_populated_v83_rows() {
    let root = tempfile::tempdir().expect("database root");
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).expect("open fixture");
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(83))
        .run(&mut db)
        .expect("migrate fixture to V83");
    db.pragma_update(None, "foreign_keys", "ON")
        .expect("enable foreign keys");
    for (id, name, path) in [
        ("proj-a", "Project A", "C:/v83-a"),
        ("proj-b", "Project B", "C:/v83-b"),
    ] {
        db.execute(
            "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
             VALUES(?1,?2,?3,'2026-12-06T00:00:00Z','2026-12-06T00:00:00Z')",
            [id, name, path],
        )
        .expect("seed v83 project");
    }
    db.execute(
        "INSERT INTO sky_human_edit_state(project_id,checkout_key,head_oid,state_json)
         VALUES('proj-a','main','aaaa1111','{\"constellations\":[]}')",
        [],
    )
    .expect("seed v83 human edit state");
    drop(db);

    PersistenceService::initialize(root.path()).expect("upgrade V83 database to latest");
    let conn = Connection::open(&db_path).expect("open upgraded database");
    conn.pragma_update(None, "foreign_keys", "ON")
        .expect("enable foreign keys");
    let version: i64 = conn
        .query_row(
            "SELECT max(version) FROM refinery_schema_history",
            [],
            |row| row.get(0),
        )
        .expect("schema version");
    assert_eq!(version, latest_migration_version());
    assert!(version >= 84);

    // Populated V83 row survives untouched.
    let preserved: i64 = conn
        .query_row(
            "SELECT count(*) FROM sky_human_edit_state WHERE project_id = 'proj-a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(preserved, 1);

    // User-scoped flag (project_id IS NULL) enforces uniqueness across NULLs.
    let first_user = conn
        .execute(
            "INSERT OR IGNORE INTO sky_ui_flags(project_id, flag) VALUES(NULL, 'observatory_english_notice_seen')",
            [],
        )
        .unwrap();
    let dup_user = conn
        .execute(
            "INSERT OR IGNORE INTO sky_ui_flags(project_id, flag) VALUES(NULL, 'observatory_english_notice_seen')",
            [],
        )
        .unwrap();
    assert_eq!(first_user, 1);
    assert_eq!(dup_user, 0);
    assert!(
        conn.execute(
            "INSERT INTO sky_ui_flags(project_id, flag) VALUES(NULL, 'observatory_english_notice_seen')",
            [],
        )
        .is_err(),
        "partial unique index must reject duplicate user-scoped flags with NULL project_id"
    );

    // Per-project flag is isolated per project and rejects duplicates within the same project.
    assert_eq!(
        conn.execute(
            "INSERT OR IGNORE INTO sky_ui_flags(project_id, flag) VALUES('proj-a', 'human_edit_orientation_card')",
            [],
        )
        .unwrap(),
        1
    );
    assert_eq!(
        conn.execute(
            "INSERT OR IGNORE INTO sky_ui_flags(project_id, flag) VALUES('proj-a', 'human_edit_orientation_card')",
            [],
        )
        .unwrap(),
        0
    );
    assert_eq!(
        conn.execute(
            "INSERT OR IGNORE INTO sky_ui_flags(project_id, flag) VALUES('proj-b', 'human_edit_orientation_card')",
            [],
        )
        .unwrap(),
        1
    );

    // Dismissed Git imports enforce PK (project_id, branch_ref, generation_seq).
    assert_eq!(
        conn.execute(
            "INSERT OR IGNORE INTO sky_dismissed_git_imports(project_id, branch_ref, generation_seq)
             VALUES('proj-a', 'main', 7)",
            [],
        )
        .unwrap(),
        1
    );
    assert_eq!(
        conn.execute(
            "INSERT OR IGNORE INTO sky_dismissed_git_imports(project_id, branch_ref, generation_seq)
             VALUES('proj-a', 'main', 7)",
            [],
        )
        .unwrap(),
        0
    );
    assert_eq!(
        conn.execute(
            "INSERT OR IGNORE INTO sky_dismissed_git_imports(project_id, branch_ref, generation_seq)
             VALUES('proj-a', 'feat/x', 7)",
            [],
        )
        .unwrap(),
        1
    );

    // Deleting proj-a cascades to its per-project flags and dismissed imports, leaving proj-b
    // and user-scoped NULL flags untouched.
    conn.execute("DELETE FROM projects WHERE id = 'proj-a'", [])
        .expect("delete proj-a");
    let proj_a_flags: i64 = conn
        .query_row(
            "SELECT count(*) FROM sky_ui_flags WHERE project_id = 'proj-a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let proj_b_flags: i64 = conn
        .query_row(
            "SELECT count(*) FROM sky_ui_flags WHERE project_id = 'proj-b'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let user_flags: i64 = conn
        .query_row(
            "SELECT count(*) FROM sky_ui_flags WHERE project_id IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let remaining_dismissed: i64 = conn
        .query_row(
            "SELECT count(*) FROM sky_dismissed_git_imports WHERE project_id = 'proj-a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(proj_a_flags, 0);
    assert_eq!(proj_b_flags, 1);
    assert_eq!(user_flags, 1);
    assert_eq!(remaining_dismissed, 0);

    // Upgraded vs fresh schema parity check.
    let fresh_root = tempfile::tempdir().unwrap();
    PersistenceService::initialize(fresh_root.path()).unwrap();
    let fresh_db = Connection::open(fresh_root.path().join("ikore.db")).unwrap();
    let schema_objects = |c: &Connection| -> Vec<(String, String, String, Option<String>)> {
        c.prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    assert_eq!(schema_objects(&conn), schema_objects(&fresh_db));
}

#[test]
fn v84_to_v85_retires_legacy_knowledge_tables_and_settings_preserving_live_rows() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("repo");
    fs::create_dir(&workspace).unwrap();
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).unwrap();
    db.pragma_update(None, "foreign_keys", "ON").unwrap();
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(84))
        .run(&mut db)
        .unwrap();

    let sha = "a".repeat(64);
    let sha_b = "b".repeat(64);
    let ws = workspace.to_string_lossy().to_string();

    // Seed live tables that MUST survive V85 intact.
    db.execute(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at) VALUES('p85','Project 85',?1,'now','now')",
        [&ws],
    )
    .unwrap();
    db.execute(
        "INSERT INTO pulsations(id,project_id,feature_name,stage,status,created_at,updated_at,queue_sequence,pipeline_version) VALUES('pulse85','p85','Keep me','Integrator','done','now','now',1,2)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO jobs(id,pulsation_id,project_id,kind,status,created_at,updated_at,idempotency_key) VALUES('job-stage','pulse85','p85','run_stage::Integrator','done','now','now','job-stage')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO jobs(id,pulsation_id,project_id,kind,status,created_at,updated_at,idempotency_key) VALUES('job-learn','pulse85','p85','learning_report','done','now','now','job-learn')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO jobs(id,pulsation_id,project_id,kind,status,created_at,updated_at,idempotency_key) VALUES('job-embed','pulse85','p85','index_embedding','done','now','now','job-embed')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO jobs(id,pulsation_id,project_id,kind,status,created_at,updated_at,idempotency_key) VALUES('job-enrich','pulse85','p85','brownfield_enrich','done','now','now','job-enrich')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO agent_runs(id,job_id,agent_name,status,created_at,updated_at) VALUES('run85','job-stage','Integrator','done','now','now')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO artifacts(id,pulsation_id,name,kind,relative_path,content_sha256,created_at,updated_at,content,producer_stage,input_revision) VALUES('art-prop','pulse85','proposal','component_proposal',NULL,?1,'now','now','{}','SPECIFICATION',1)",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO artifacts(id,pulsation_id,name,kind,relative_path,content_sha256,created_at,updated_at,content,producer_stage,input_revision) VALUES('art-learn','pulse85','report','learning_report',NULL,?1,'now','now','# Report','Integrator',1)",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO learning_runs(job_id,pulsation_id,integration_epoch,report_version,state,artifact_id,report_json,created_at,updated_at) VALUES('job-learn','pulse85',1,2,'published','art-learn','{}','now','now')",
        [],
    )
    .unwrap();
    // Live code-structure brownfield tables (R2).
    db.execute(
        "INSERT INTO brownfield_source_cache(project_id,relative_path,content_sha256,language,parser_version,query_version,status,symbols_json,references_json,updated_at) VALUES('p85','src/lib.rs',?1,'rust','1','1','mapped','[]','[]','now')",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO brownfield_frontier(project_id,relative_path,status,content_sha256,priority_since,created_at,updated_at) VALUES('p85','src/lib.rs','mapped',?1,'now','now','now')",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO brownfield_frontier_state(project_id,initialized,initialized_at,updated_at) VALUES('p85',1,'now','now')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO brownfield_refresh_queue(project_id,relative_path,content_revision_key,content_sha256,event_kind,state,created_at,updated_at) VALUES('p85','src/lib.rs',?1,?1,'modified','done','now','now')",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO brownfield_edges(project_id,source_path,reference_key,relation,observed_text,line,resolution,source_revision_sha256,updated_at) VALUES('p85','src/lib.rs','ref:1','import','crate::a',1,'unresolved',?1,'now')",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO brownfield_symbols(project_id,source_path,symbol_key,language,kind,name,qualified_name,visibility,signature,start_line,end_line,source_revision_sha256,updated_at) VALUES('p85','src/lib.rs','sym:1','rust','function','foo','crate::foo','public','pub fn foo()',1,1,?1,'now')",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO brownfield_resolution_state(project_id,resolver_version,resolution_context_sha256,state,created_at,updated_at) VALUES('p85','1',?1,'complete','now','now')",
        [&sha],
    )
    .unwrap();
    // Historical rows using the retired `documentation_reconciler` role MUST stay readable (4-Q122).
    db.execute(
        "INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,created_at,updated_at) VALUES('p85','documentation_reconciler','api_direct','codex','now','now')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO terminal_slots(id,project_id,kind,agent_role,label,created_at,updated_at) VALUES('slot-rec','p85','canonical','documentation_reconciler','Retired reconciler','now','now')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO terminal_runs(id,project_id,agent_role,origin,execution_mode,status,created_at,updated_at,slot_id) VALUES('trun-rec','p85','documentation_reconciler','reconciliation','cli_process','completed','now','now','slot-rec')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO sky_ui_flags(project_id,flag) VALUES('p85','human_edit_orientation_card')",
        [],
    )
    .unwrap();

    // Seed rows in ALL 16 legacy tables dropped by V85.
    db.execute(
        "INSERT INTO workspace_note_embeddings(id,workspace_path,relative_path,revision_hash,embedding_model,embedding_vector_json,updated_at) VALUES('e1',?1,'n.md','rev','m','[0.1]','now')",
        [&ws],
    )
    .unwrap();
    db.execute(
        "INSERT INTO embedding_deltas(workspace_path,relative_path,embedding_model,desired_hash,job_id) VALUES(?1,'n.md','m','rev','job-embed')",
        [&ws],
    )
    .unwrap();
    db.execute(
        "INSERT INTO embedding_sync_state(workspace_path,next_reconcile_at,embedding_model) VALUES(?1,'now','m')",
        [&ws],
    )
    .unwrap();
    db.execute(
        "INSERT INTO brownfield_component_notes(id,project_id,pulsation_id,proposal_artifact_id,component_id,title,relative_path,mapping_status,publication_state,generator,generator_version,confidence,created_at,updated_at) VALUES('cn1','p85','pulse85','art-prop','core','Core','knowledge/obsidian/components/core.md','proposed','not_scheduled','spec','1',80,'now','now')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO brownfield_component_sources(note_id,project_id,relative_path,observed_revision_sha256) VALUES('cn1','p85','src/lib.rs',?1)",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO brownfield_enrichment_runs(job_id,project_id,pulsation_id,state,expansion_radius,budget_limit,seed_paths_json,created_at,updated_at) VALUES('job-enrich','p85','pulse85','completed',1,1,'[]','now','now')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO context_retrieval_runs(id,project_id,pulsation_id,job_id,agent_run_id,stage_name,requested_strategy,strategy_used,adaptive_mode,created_at,updated_at) VALUES('cr1','p85','pulse85','job-stage','run85','Integrator','yaml_graph_rag','yaml_graph_rag','shadow','now','now')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO context_retrieval_items(id,retrieval_run_id,relative_path,rank) VALUES('cri1','cr1','n.md',1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO learning_context_assessments(id,learning_job_id,report_version,retrieval_run_id,verdict,rationale,created_at) VALUES('lca1','job-learn',2,'cr1','indeterminate','legacy','now')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO learning_graph_proposals(id,learning_job_id,project_id,pulsation_id,candidate_id,source_path,target_path,relation,source_expected_sha256,target_expected_sha256,preview_diff,rationale,created_at,updated_at) VALUES('lgp1','job-learn','p85','pulse85','cand1','a.md','b.md','affects',?1,?2,'+ affects','legacy','now','now')",
        params![&sha, &sha_b],
    )
    .unwrap();
    db.execute(
        "INSERT INTO doc_reconciliation_blobs(project_id,content_sha256,content,byte_len,created_at) VALUES('p85',?1,'fn foo() {}',11,'now')",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO doc_reconciliation_baselines(project_id,note_path,code_path,link_kind,code_sha256,base_state,state,updated_at) VALUES('p85','n.md','src/lib.rs','source',?1,'stored','tracking','now')",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO doc_drift_signals(id,project_id,note_path,code_path,base_sha256,current_sha256,origin,state,created_at,updated_at) VALUES('ds1','p85','n.md','src/lib.rs',?1,?2,'watcher','open','now','now')",
        params![&sha, &sha_b],
    )
    .unwrap();
    db.execute(
        "INSERT INTO doc_reconciliation_proposals(id,project_id,note_path,state,expected_note_sha256,expected_code_json,request_sha256,summary_json,edits_json,unresolved_json,code_diffs_json,proposed_content,preview_diff,created_at,updated_at) VALUES('drp1','p85','n.md','pending',?1,'[]',?2,'[]','[]','[]','[]','# N','','now','now')",
        params![&sha, &sha_b],
    )
    .unwrap();
    db.execute(
        "INSERT INTO doc_reconciliation_scans(project_id,state,scanned,total,scanned_at) VALUES('p85','complete',1,1,'now')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO doc_reconciliation_pulsations(pulsation_id,project_id,processed_at) VALUES('pulse85','p85','now')",
        [],
    )
    .unwrap();

    // Seed ALL 11 retired runtime_settings keys plus live keys that must survive.
    let retired_keys = [
        "runtime.max_context_files",
        "runtime.context_strategy",
        "runtime.embedding_enabled",
        "runtime.embedding_provider",
        "runtime.embedding_model",
        "runtime.embedding_top_k",
        "runtime.adaptive_context_mode",
        "runtime.dynamic_context_policy_v1",
        "orchestration.learning_refinement_mode",
        "brownfield_llm_budget",
        "brownfield_expansion_radius",
    ];
    for key in retired_keys {
        db.execute(
            "INSERT INTO runtime_settings(key,value,updated_at) VALUES(?1,'legacy','now') ON CONFLICT(key) DO UPDATE SET value='legacy'",
            [key],
        )
        .unwrap();
    }
    let kept_settings = [
        ("runtime.context_chars_limit", "24000"),
        ("orchestration.learning_enabled", "true"),
        ("orchestration.preparation_enabled", "false"),
        ("orchestration.vagueness_threshold", "40"),
        ("brownfield.onboarding_consent.p85", "true"),
    ];
    for (key, value) in kept_settings {
        db.execute(
            "INSERT INTO runtime_settings(key,value,updated_at) VALUES(?1,?2,'now') ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )
        .unwrap();
    }
    drop(db);

    PersistenceService::initialize(root.path()).expect("upgrade V84 database to V85");
    let conn = Connection::open(&db_path).unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();

    let version: i64 = conn
        .query_row(
            "SELECT max(version) FROM refinery_schema_history",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(version >= 85);
    assert_eq!(version, latest_migration_version());

    for table in DROPPED_BY_V85 {
        let exists: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                [table],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(exists, 0, "V85 must drop legacy table {table}");
    }

    for key in retired_keys {
        let exists: i64 = conn
            .query_row(
                "SELECT count(*) FROM runtime_settings WHERE key=?1",
                [key],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(exists, 0, "V85 must delete retired setting {key}");
    }

    for (key, expected) in kept_settings {
        let actual: String = conn
            .query_row(
                "SELECT value FROM runtime_settings WHERE key=?1",
                [key],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(actual, expected, "V85 must preserve live setting {key}");
    }

    for (table, expected) in [
        ("projects", 1_i64),
        ("pulsations", 1),
        ("jobs", 4),
        ("agent_runs", 1),
        ("artifacts", 2),
        ("learning_runs", 1),
        ("brownfield_source_cache", 1),
        ("brownfield_frontier", 1),
        ("brownfield_frontier_state", 1),
        ("brownfield_refresh_queue", 1),
        ("brownfield_edges", 1),
        ("brownfield_symbols", 1),
        ("brownfield_resolution_state", 1),
        ("cli_agent_configs", 1),
        ("terminal_slots", 1),
        ("terminal_runs", 1),
        ("sky_ui_flags", 1),
    ] {
        let count: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, expected, "V85 must keep rows in {table}");
    }

    let retired_role_run: (String, String) = conn
        .query_row(
            "SELECT agent_role, origin FROM terminal_runs WHERE id='trun-rec'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        retired_role_run,
        ("documentation_reconciler".into(), "reconciliation".into())
    );

    let fk_errors: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_errors, 0);
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");

    let fresh_root = tempfile::tempdir().unwrap();
    PersistenceService::initialize(fresh_root.path()).unwrap();
    let fresh_db = Connection::open(fresh_root.path().join("ikore.db")).unwrap();
    let schema_objects = |c: &Connection| -> Vec<(String, String, String, Option<String>)> {
        c.prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    assert_eq!(schema_objects(&conn), schema_objects(&fresh_db));
}

#[test]
fn v85_to_v86_adds_sky_layer5_state_preserving_populated_v85_rows() {
    let root = tempfile::tempdir().expect("database root");
    let db_path = root.path().join("ikore.db");
    let mut db = Connection::open(&db_path).expect("open fixture");
    cli_migrations::migrations::runner()
        .set_target(refinery::Target::Version(85))
        .run(&mut db)
        .expect("migrate fixture to V85");
    db.pragma_update(None, "foreign_keys", "ON")
        .expect("enable foreign keys");
    for (id, name, path) in [
        ("proj-a", "Project A", "C:/v85-a"),
        ("proj-b", "Project B", "C:/v85-b"),
    ] {
        db.execute(
            "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
             VALUES(?1,?2,?3,'2026-12-06T00:00:00Z','2026-12-06T00:00:00Z')",
            [id, name, path],
        )
        .expect("seed v85 project");
    }
    db.execute(
        "INSERT INTO sky_step_state(execution_id,project_id,state_json,paused_at)
         VALUES('step-v85','proj-a','{\"execution_id\":\"step-v85\"}','2026-12-06T00:00:00Z')",
        [],
    )
    .expect("seed v85 step state");
    db.execute(
        "INSERT INTO sky_ui_flags(project_id,flag) VALUES('proj-a','human_edit_orientation_card')",
        [],
    )
    .expect("seed v85 ui flag");
    drop(db);

    PersistenceService::initialize(root.path()).expect("upgrade V85 database to latest");
    let conn = Connection::open(&db_path).expect("open upgraded database");
    conn.pragma_update(None, "foreign_keys", "ON")
        .expect("enable foreign keys");
    let version: i64 = conn
        .query_row(
            "SELECT max(version) FROM refinery_schema_history",
            [],
            |row| row.get(0),
        )
        .expect("schema version");
    assert_eq!(version, latest_migration_version());
    assert!(version >= 86);

    // Populated V85 rows survive untouched, with new pause_reason defaulting to NULL.
    let existing_reason: Option<String> = conn
        .query_row(
            "SELECT pause_reason FROM sky_step_state WHERE execution_id = 'step-v85'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(existing_reason, None);
    let flag_count: i64 = conn
        .query_row(
            "SELECT count(*) FROM sky_ui_flags WHERE project_id = 'proj-a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(flag_count, 1);

    // New V86 tables enforce PK, CHECK constraints, and project CASCADE deletion.
    conn.execute(
        "INSERT INTO sky_pending_base_changed_pauses(target_kind,target_id,project_id,reason,diagnostic)
         VALUES('job','job-1','proj-a','base_changed','base_changed: moved'),
               ('pipeline_run','run-1','proj-b','base_changed','base_changed: moved')",
        [],
    )
    .expect("insert pending base_changed pauses");
    assert!(
        conn.execute(
            "INSERT INTO sky_pending_base_changed_pauses(target_kind,target_id,project_id,reason,diagnostic)
             VALUES('invalid','x','proj-a','base_changed','bad')",
            [],
        )
        .is_err(),
        "CHECK constraint must reject unknown target_kind"
    );
    conn.execute(
        "INSERT INTO sky_persistent_red_banners(
             project_id,constellation_path,notification_json,incident_revision_hash,recorded_at_ms
         ) VALUES(
             'proj-a','billing/order.md','{\"constellation_path\":\"billing/order.md\"}','hash-a',1000
         ), (
             'proj-b','billing/order.md','{\"constellation_path\":\"billing/order.md\"}','hash-b',2000
         )",
        [],
    )
    .expect("insert persistent red banners");
    assert!(
        conn.execute(
            "INSERT INTO sky_persistent_red_banners(
                 project_id,constellation_path,notification_json,incident_revision_hash,recorded_at_ms
             ) VALUES('proj-a','billing/order.md','not-json','hash-a',1000)",
            [],
        )
        .is_err(),
        "CHECK(json_valid) must reject invalid notification_json"
    );

    // Deleting proj-a cascades to its V86 rows without touching proj-b.
    conn.execute("DELETE FROM projects WHERE id = 'proj-a'", [])
        .expect("delete proj-a");
    let remaining_pauses: Vec<String> = conn
        .prepare("SELECT project_id FROM sky_pending_base_changed_pauses")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(remaining_pauses, vec!["proj-b".to_owned()]);
    let remaining_banners: Vec<String> = conn
        .prepare("SELECT project_id FROM sky_persistent_red_banners")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(remaining_banners, vec!["proj-b".to_owned()]);

    let fk_errors: i64 = conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(fk_errors, 0);
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");

    let fresh_root = tempfile::tempdir().unwrap();
    PersistenceService::initialize(fresh_root.path()).unwrap();
    let fresh_db = Connection::open(fresh_root.path().join("ikore.db")).unwrap();
    let schema_objects = |c: &Connection| -> Vec<(String, String, String, Option<String>)> {
        c.prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    };
    assert_eq!(schema_objects(&conn), schema_objects(&fresh_db));
}
