//! Notes written straight into the database of a harness, and roles set to a command line the host
//! refuses before starting any process: what the Notes screen reads, with no model called.

use rusqlite::{Connection, params};

use crate::CoreTestHarness;

fn database(harness: &CoreTestHarness) -> Connection {
    Connection::open(harness.data_dir().join("ikore.db")).expect("fixture database")
}

/// Sets the roles of a project to a custom command line, which the Notes Scribe and the pipeline
/// agents refuse: a turn they start fails without running anything.
pub fn refuse_models(harness: &CoreTestHarness, project: &str) {
    let db = database(harness);
    for role in ["notes_scribe", "feature_agent", "integrator"] {
        db.execute(
            "INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,model,created_at,updated_at)
             VALUES(?1,?2,'cli_process','custom','none','2026-12-25T00:00:00Z','2026-12-25T00:00:00Z')",
            params![project, role],
        )
        .expect("fixture route");
    }
}

/// Takes the notes out of reach, so a reading of them fails, or puts them back.
pub fn readable(harness: &CoreTestHarness, readable: bool) {
    let (from, to) = if readable {
        ("marks_away", "companion_note_marks")
    } else {
        ("companion_note_marks", "marks_away")
    };
    database(harness)
        .execute_batch(&format!("ALTER TABLE {from} RENAME TO {to}"))
        .expect("fixture table");
}

/// A new, organized note.
pub fn ready_note(harness: &CoreTestHarness, project: &str, id: &str, title: &str) {
    let db = database(harness);
    db.execute(
        "INSERT INTO companion_notes(id,project_id,capture_request_id,revision,status,source_type,
             raw_input,title,summary,content_markdown,tags_json,output_language,created_at,updated_at)
         VALUES(?1,?2,?1,2,'ready','text','the checkout calls v1',?3,'Two calls use v1.',
                '- Change them first','[\"bug\"]','en','2026-12-24T18:00:00Z','2026-12-24T18:00:00Z')",
        params![id, project, title],
    )
    .expect("fixture note");
    db.execute(
        "INSERT INTO companion_note_marks(note_id,is_new) VALUES(?1,1)",
        [id],
    )
    .expect("fixture mark");
}
