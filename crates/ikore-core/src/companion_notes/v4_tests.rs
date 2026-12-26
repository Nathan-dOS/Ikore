//! The data the Notes v4 screen adds (`N244`, `N245`): the new, pinned and archived marks, the
//! version an adjustment replaced for Undo, the list of every project and the feature a note
//! became.

use super::tests::{Fixture, GatedGateway, ScriptedGateway, reply, until_running};
use super::*;
use crate::AppEvent;
use crate::persistence_service::{CreationSeed, EnsureProjectForWorkspaceRequest};
use rusqlite::params;
use std::sync::Arc;

fn changes(receiver: &mut tokio::sync::broadcast::Receiver<AppEvent>) -> usize {
    std::iter::from_fn(|| receiver.try_recv().ok())
        .filter(|event| matches!(event, AppEvent::Notes(_)))
        .count()
}

async fn ready(fixture: &Fixture, runtime: &Arc<NoteScribeRuntime>, raw: &str) -> CompanionNote {
    let note = fixture.capture(runtime, raw);
    runtime.wait_for_idle().await;
    fixture.note(&note.id)
}

#[tokio::test]
async fn a_capture_is_new_and_the_marks_do_not_move_its_revision() {
    let fixture = Fixture::new();
    let runtime = fixture.runtime(ScriptedGateway::new(vec![reply(
        "en",
        "Zoom jumps",
        &["ui_ux"],
    )]));
    let note = ready(&fixture, &runtime, "the zoom jumps").await;
    assert!(note.is_new, "a fresh capture has its dot");
    assert!(!note.pinned && !note.archived);
    let revision = note.revision;
    let mut told = fixture.events.subscribe();

    runtime.mark_seen(&fixture.project, &note.id).unwrap();
    assert!(!fixture.note(&note.id).is_new);
    runtime
        .set_pinned(&fixture.project, &note.id, true)
        .unwrap();
    assert!(fixture.note(&note.id).pinned);
    runtime
        .set_archived(&fixture.project, &note.id, true)
        .unwrap();
    let archived = fixture.note(&note.id);
    assert!(archived.archived && !archived.pinned, "archiving unpins");
    runtime
        .set_pinned(&fixture.project, &note.id, true)
        .unwrap();
    let pinned = fixture.note(&note.id);
    assert!(pinned.pinned && !pinned.archived, "pinning unarchives");
    assert_eq!(pinned.revision, revision, "a mark is not a new version");
    assert_eq!(changes(&mut told), 4, "each mark is an event (N157)");
    assert!(runtime.set_pinned("other", &note.id, true).is_err());
}

#[tokio::test]
async fn pinning_or_archiving_a_new_note_ends_its_dot() {
    let fixture = Fixture::new();
    let runtime = fixture.runtime(ScriptedGateway::new(vec![reply("en", "Title", &["bug"])]));
    let first = ready(&fixture, &runtime, "first").await;
    let second = ready(&fixture, &runtime, "second").await;
    runtime
        .set_pinned(&fixture.project, &first.id, true)
        .unwrap();
    runtime
        .set_archived(&fixture.project, &second.id, true)
        .unwrap();
    assert!(!fixture.note(&first.id).is_new);
    assert!(!fixture.note(&second.id).is_new);
}

#[tokio::test]
async fn a_mark_while_the_scribe_answers_does_not_lose_the_answer() {
    let fixture = Fixture::new();
    let gateway = GatedGateway::new(reply("en", "Kept answer", &["bug"]));
    let runtime = fixture.runtime(gateway.clone());
    let note = fixture.capture(&runtime, "pin me while you work");
    until_running(&fixture, &note.id).await;
    runtime
        .set_pinned(&fixture.project, &note.id, true)
        .unwrap();
    gateway.release.notify_one();
    runtime.wait_for_idle().await;
    let note = fixture.note(&note.id);
    assert_eq!(note.status, NoteStatus::Ready);
    assert_eq!(note.title.as_deref(), Some("Kept answer"));
    assert!(note.pinned);
}

#[tokio::test]
async fn the_list_of_every_project_is_newest_first_with_the_feature_each_note_became() {
    let fixture = Fixture::new();
    let workspace = tempfile::tempdir().unwrap();
    let other = fixture
        .persistence
        .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
            workspace_path: workspace.path().to_string_lossy().into(),
            preferred_name: None,
        })
        .unwrap()
        .project
        .id;
    let runtime = fixture.runtime(ScriptedGateway::new(vec![reply("en", "Title", &["bug"])]));
    let older = ready(&fixture, &runtime, "older").await;
    let newer = runtime
        .capture(CaptureNoteRequest {
            project_id: other.clone(),
            request_id: "newer".into(),
            raw_input: "newer".into(),
            source_type: NoteSource::Voice,
        })
        .unwrap();
    runtime.wait_for_idle().await;

    // The Forge creates features with agents only once the Integrator has a command line.
    fixture
        .persistence
        .connection()
        .unwrap()
        .execute(
            "INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,model,created_at,updated_at)
             VALUES(?1,'integrator','cli_process','claude','opus','2026-12-25T00:00:00Z','2026-12-25T00:00:00Z')",
            [&fixture.project],
        )
        .unwrap();
    let made = fixture
        .persistence
        .start_feature_creation(
            &fixture.project,
            CreationSeed::Note {
                note_id: older.id.clone(),
                text: "Ship the receipts.".into(),
            },
        )
        .unwrap();

    let all = fixture.notes().all().unwrap();
    assert_eq!(
        all.notes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
        [newer.id.as_str(), older.id.as_str()]
    );
    assert_eq!(all.notes[0].project_id, other);
    assert!(!all.truncated);
    let feature = all.features.get(&older.id).expect("the note has a feature");
    assert_eq!(feature.feature_id, made.feature_id);
    assert!(!feature.title.is_empty());
    assert!(!all.features.contains_key(&newer.id));

    // Deleting the note leaves no link to a note that is gone.
    let current = fixture.note(&older.id);
    fixture
        .notes()
        .delete(&fixture.project, &older.id, current.revision)
        .unwrap();
    assert!(
        fixture
            .persistence
            .feature_links_for_note(&fixture.project, &older.id)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn undo_brings_back_the_version_an_adjustment_replaced_once() {
    let fixture = Fixture::new();
    let gateway = ScriptedGateway::new(vec![
        reply("en", "First title", &["ui_ux"]),
        reply("en", "Second title", &["performance"]),
    ]);
    let runtime = fixture.runtime(gateway);
    let note = ready(&fixture, &runtime, "the list is slow").await;
    assert!(
        runtime
            .undo_refine(&fixture.project, &note.id, note.revision)
            .is_err(),
        "nothing was adjusted yet"
    );

    runtime
        .refine(
            &fixture.project,
            &note.id,
            note.revision,
            "adjust",
            "Say it is about speed",
        )
        .unwrap();
    runtime.wait_for_idle().await;
    let adjusted = fixture.note(&note.id);
    assert_eq!(adjusted.title.as_deref(), Some("Second title"));
    let turn = fixture.turns(&note.id).pop().unwrap();
    let previous = turn
        .previous
        .as_ref()
        .expect("the replaced version is kept");
    assert_eq!(previous.title, "First title");
    assert_eq!(previous.tags, [NoteTag::UiUx]);
    assert!(!turn.undone);

    assert!(
        runtime
            .undo_refine(&fixture.project, &note.id, adjusted.revision - 1)
            .is_err(),
        "a stale screen cannot undo"
    );
    runtime
        .undo_refine(&fixture.project, &note.id, adjusted.revision)
        .unwrap();
    let restored = fixture.note(&note.id);
    assert_eq!(restored.title.as_deref(), Some("First title"));
    assert_eq!(restored.tags, [NoteTag::UiUx]);
    assert_eq!(restored.revision, adjusted.revision + 1);
    assert_eq!(restored.status, NoteStatus::Ready);
    assert!(fixture.turns(&note.id).pop().unwrap().undone);
    assert!(
        runtime
            .undo_refine(&fixture.project, &note.id, restored.revision)
            .is_err(),
        "only the last adjustment is undone, once"
    );
    assert!(
        fixture
            .exchange_keys(&note.id)
            .iter()
            .any(|key| key.ends_with(":undone")),
    );
}

#[tokio::test]
async fn undo_waits_for_the_scribe() {
    let fixture = Fixture::new();
    let gateway = GatedGateway::new(reply("en", "Title", &["bug"]));
    let runtime = fixture.runtime(gateway.clone());
    let note = fixture.capture(&runtime, "first");
    until_running(&fixture, &note.id).await;
    gateway.release.notify_one();
    runtime.wait_for_idle().await;
    let note = fixture.note(&note.id);
    runtime
        .refine(
            &fixture.project,
            &note.id,
            note.revision,
            "one",
            "change it",
        )
        .unwrap();
    until_running(&fixture, &note.id).await;
    assert!(
        runtime
            .undo_refine(&fixture.project, &note.id, note.revision)
            .is_err()
    );
    gateway.release.notify_one();
    runtime.wait_for_idle().await;
}

#[tokio::test]
async fn the_scribe_contract_does_not_carry_the_new_marks() {
    let fixture = Fixture::new();
    let gateway = ScriptedGateway::new(vec![reply("en", "Title", &["bug"])]);
    let runtime = fixture.runtime(gateway.clone());
    let note = ready(&fixture, &runtime, "a private thought").await;
    runtime
        .set_pinned(&fixture.project, &note.id, true)
        .unwrap();
    runtime
        .refine(
            &fixture.project,
            &note.id,
            fixture.note(&note.id).revision,
            "two",
            "shorter",
        )
        .unwrap();
    runtime.wait_for_idle().await;
    for request in gateway.requests() {
        let prompt = format!("{}{}", request.system_prompt, request.user_prompt);
        for word in ["pinned", "archived", "isNew", "is_new"] {
            assert!(!prompt.contains(word), "{word} reached the Scribe");
        }
    }
}

#[tokio::test]
async fn the_model_of_the_scribe_is_the_one_configured_or_the_feature_agents() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.notes().scribe_model(&fixture.project).unwrap(),
        None
    );
    let db = fixture.persistence.connection().unwrap();
    let at = "2026-12-25T00:00:00Z";
    db.execute(
        "INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,model,created_at,updated_at)
         VALUES(?1,'feature_agent','cli_process','claude','sonnet',?2,?2)",
        params![fixture.project, at],
    )
    .unwrap();
    assert_eq!(
        fixture
            .notes()
            .scribe_model(&fixture.project)
            .unwrap()
            .as_deref(),
        Some("sonnet")
    );
    db.execute(
        "INSERT INTO cli_agent_configs(project_id,agent_role,execution_mode,backend,model,created_at,updated_at)
         VALUES(?1,'notes_scribe','cli_process','claude','haiku',?2,?2)",
        params![fixture.project, at],
    )
    .unwrap();
    assert_eq!(
        fixture
            .notes()
            .scribe_model(&fixture.project)
            .unwrap()
            .as_deref(),
        Some("haiku")
    );
}

#[tokio::test]
async fn a_pinned_note_stays_however_many_came_after_it() {
    let fixture = Fixture::new();
    let runtime = fixture.runtime(ScriptedGateway::new(vec![
        reply("en", "Kept on top", &["ui_ux"]),
        reply("en", "Left behind", &["ui_ux"]),
    ]));
    let pinned = ready(&fixture, &runtime, "keep this one").await;
    let old = ready(&fixture, &runtime, "this one is only old").await;
    runtime
        .set_pinned(&fixture.project, &pinned.id, true)
        .unwrap();
    {
        let mut db = fixture.persistence.connection().unwrap();
        let tx = db.transaction().unwrap();
        for at in 0..LIST_LIMIT {
            tx.execute(
                "INSERT INTO companion_notes(id,project_id,capture_request_id,status,raw_input,
                    title,summary,content_markdown,output_language,created_at,updated_at)
                 SELECT ?1,project_id,?1,status,raw_input,title,summary,content_markdown,
                    output_language,?2,?2 FROM companion_notes WHERE id=?3",
                params![
                    format!("later-{at:04}"),
                    format!("2099-01-01T00:{:02}:{:02}Z", at / 60, at % 60),
                    old.id
                ],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    let all = fixture.notes().all().unwrap();
    assert!(all.truncated);
    assert_eq!(all.notes.len(), LIST_LIMIT + 1);
    assert_eq!(
        all.notes.last().map(|note| note.id.as_str()),
        Some(pinned.id.as_str()),
        "newest first, and the pinned one after them"
    );
    assert!(!all.notes.iter().any(|note| note.id == old.id));
}
