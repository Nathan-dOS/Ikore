//! Feature 28 4D6 schema upgrade (`V115 -> V116`): starts from a populated V115 database holding
//! real Companion notes and Scribe turns, upgrades additively while every existing row keeps its
//! words and reads as seen, survives a second open, and rolls back cleanly if it is interrupted
//! halfway before applying again on the next start.

#![allow(
    clippy::unwrap_used,
    reason = "Upgrade fixtures build fixed databases and assert exact rows."
)]

use ikore_core::companion_notes::{CompanionNotesService, NoteStatus, NoteTag};
use ikore_core::persistence_service::PersistenceService;
use rusqlite::Connection;
use std::fs;

mod all_migrations {
    use refinery::embed_migrations;
    embed_migrations!("../ikore-core/migrations");
}

const AT: &str = "2026-12-24T09:00:00Z";

fn populated_v115_database() -> (tempfile::TempDir, std::path::PathBuf) {
    let data = tempfile::tempdir().unwrap();
    let workspace = data.path().join("repo");
    fs::create_dir_all(&workspace).unwrap();
    let path = data.path().join("ikore.db");
    let mut db = Connection::open(&path).unwrap();
    all_migrations::migrations::runner()
        .set_target(refinery::Target::Version(115))
        .run(&mut db)
        .unwrap();
    db.execute(
        "INSERT INTO projects(id,name,workspace_path,created_at,updated_at)
         VALUES('p1','UpgradeShop',?1,?2,?2)",
        [workspace.to_string_lossy().as_ref(), AT],
    )
    .unwrap();
    db.execute(
        "INSERT INTO companion_notes(id,project_id,capture_request_id,revision,status,source_type,
             raw_input,raw_redactions,title,summary,content_markdown,tags_json,output_language,
             created_at,updated_at)
         VALUES('ready-note','p1','r1',3,'ready','voice','o zoom pula [redacted]',1,
                'O zoom pula','Ao soltar o Ctrl, o canvas salta.','- Com trackpad','[\"ui_ux\"]','pt',?1,?1),
               ('failed-note','p1','r2',1,'failed','text','olhar o token',0,
                NULL,NULL,NULL,'[]',NULL,?1,?1)",
        [AT],
    )
    .unwrap();
    db.execute(
        "INSERT INTO companion_note_turns(id,note_id,note_revision,ordinal,request_id,kind,status,
             user_message,assistant_message,response_json,created_at,updated_at)
         VALUES('t1','ready-note',1,1,'r1','structure','completed',NULL,'Organizei.','{}',?1,?1),
               ('t2','ready-note',2,2,'r3','refine','completed','mais curta','Encurtei.','{}',?1,?1)",
        [AT],
    )
    .unwrap();
    (data, path)
}

fn tables(path: &std::path::Path) -> Vec<(String, String)> {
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

fn columns(path: &std::path::Path, table: &str) -> Vec<String> {
    Connection::open(path)
        .unwrap()
        .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn assert_upgraded(service: &PersistenceService) {
    let notes = CompanionNotesService::new(service.clone());
    let all = notes.all().unwrap();
    assert_eq!(all.notes.len(), 2);
    for note in &all.notes {
        assert!(
            !note.is_new && !note.pinned && !note.archived,
            "{}",
            note.id
        );
    }
    let ready = notes.get("p1", "ready-note").unwrap();
    assert_eq!(ready.status, NoteStatus::Ready);
    assert_eq!(ready.revision, 3);
    assert_eq!(ready.raw_input, "o zoom pula [redacted]");
    assert_eq!(ready.raw_redactions, 1);
    assert_eq!(ready.title.as_deref(), Some("O zoom pula"));
    assert_eq!(ready.tags, [NoteTag::UiUx]);
    let failed = notes.get("p1", "failed-note").unwrap();
    assert_eq!(failed.status, NoteStatus::Failed);
    // An adjustment made before the upgrade has no version to go back to.
    let turns = notes.history("p1", "ready-note").unwrap();
    assert_eq!(turns.len(), 2);
    assert!(turns.iter().all(|t| t.previous.is_none() && !t.undone));
}

#[test]
fn v115_to_v116_adds_the_notes_marks_and_keeps_every_row() {
    let (data, path) = populated_v115_database();
    let before = tables(&path);

    let service = PersistenceService::initialize(data.path()).unwrap();
    assert_upgraded(&service);
    drop(service);

    // A second open applies nothing again.
    let service = PersistenceService::initialize(data.path()).unwrap();
    assert_upgraded(&service);
    let applied: i64 = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM refinery_schema_history WHERE version=116",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(applied, 1);

    // Only the two Notes tables changed, and only by gaining columns.
    let after = tables(&path);
    for (table, sql) in &before {
        if table == "companion_notes" || table == "companion_note_turns" {
            continue;
        }
        let kept = after.iter().find(|(name, _)| name == table);
        assert_eq!(kept.map(|(_, sql)| sql), Some(sql), "V116 keeps {table}");
    }
    let note_columns = columns(&path, "companion_notes");
    for column in ["raw_input", "title", "is_new", "pinned", "archived"] {
        assert!(note_columns.iter().any(|c| c == column), "{column}");
    }
    let turn_columns = columns(&path, "companion_note_turns");
    for column in ["user_message", "previous_json", "undone_at"] {
        assert!(turn_columns.iter().any(|c| c == column), "{column}");
    }
}

#[test]
fn an_interrupted_v116_rolls_back_cleanly_and_applies_on_reopen() {
    let (data, path) = populated_v115_database();
    {
        // A crash halfway through the migration: part of its DDL in a transaction never committed.
        let mut db = Connection::open(&path).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute_batch(
            "ALTER TABLE companion_notes ADD COLUMN is_new INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE companion_notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;",
        )
        .unwrap();
        drop(tx);
    }
    assert!(
        !columns(&path, "companion_notes")
            .iter()
            .any(|c| c == "is_new")
    );

    let service = PersistenceService::initialize(data.path()).unwrap();
    assert_upgraded(&service);
}
