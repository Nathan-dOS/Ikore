//! Reading and deleting notes. Everything that starts a Scribe turn lives in
//! the runtime, which owns admission and cancellation.
use super::{
    CompanionNote, LIST_LIMIT, NoteFeature, NoteSource, NoteStatus, NoteTag, NoteTurn,
    NoteTurnKind, NoteVersion, NotesSnapshot,
};
use crate::feature_forge::service::{check_project, decode, invalid};
use crate::llm::AgentRole;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

#[derive(Clone)]
pub struct CompanionNotesService {
    pub(crate) persistence: PersistenceService,
}

/// A note and its marks. A note without marks is seen, unpinned and not archived.
const NOTE_SELECT: &str = "SELECT n.id,n.project_id,n.revision,n.status,n.source_type,n.raw_input,
    n.raw_redactions,n.title,n.summary,n.content_markdown,n.tags_json,n.output_language,
    n.created_at,n.updated_at,COALESCE(m.is_new,0),COALESCE(m.pinned,0),COALESCE(m.archived,0)
    FROM companion_notes n LEFT JOIN companion_note_marks m ON m.note_id=n.id";

impl CompanionNotesService {
    pub fn new(persistence: PersistenceService) -> Self {
        Self { persistence }
    }

    /// The project's newest notes and which of them the Scribe is working on.
    pub fn snapshot(&self, project: &str) -> Result<NotesSnapshot, Error> {
        let db = self.persistence.connection()?;
        check_project(&db, project)?;
        read(&db, Some(project))
    }

    /// The same, for every project: the wall of the Notes screen (`N244`).
    pub fn all(&self) -> Result<NotesSnapshot, Error> {
        read(&*self.persistence.connection()?, None)
    }

    /// The model the Scribe runs on this project at a command line: its own, or the Feature
    /// Agent's, which it inherits until one is chosen (ADR-029 decision 3). `None` in API mode,
    /// where the route is resolved on each call.
    pub fn scribe_model(&self, project: &str) -> Result<Option<String>, Error> {
        let db = self.persistence.connection()?;
        for role in [AgentRole::NotesScribe, AgentRole::FeatureAgent] {
            let found: Option<(String, Option<String>)> = db
                .query_row(
                    "SELECT execution_mode, COALESCE(model, backend) FROM cli_agent_configs
                      WHERE project_id=?1 AND agent_role=?2",
                    params![project, role.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if let Some((mode, model)) = found {
                return Ok((mode == "cli_process").then_some(model).flatten());
            }
        }
        Ok(None)
    }

    pub fn get(&self, project: &str, note_id: &str) -> Result<CompanionNote, Error> {
        note(&*self.persistence.connection()?, project, note_id)
    }

    /// Every Scribe turn on the note, oldest first.
    pub fn history(&self, project: &str, note_id: &str) -> Result<Vec<NoteTurn>, Error> {
        let db = self.persistence.connection()?;
        note(&db, project, note_id)?;
        history(&db, note_id)
    }

    /// Deletes a note and its turns. Refused while the Scribe is working on
    /// it: cancel first, so no answer can arrive for a note that is gone.
    pub fn delete(
        &self,
        project: &str,
        note_id: &str,
        expected_revision: u64,
    ) -> Result<(), Error> {
        let mut db = self.persistence.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = note(&tx, project, note_id)?;
        if current.revision != expected_revision {
            return Err(invalid("The note changed; reload it and try again"));
        }
        if running_turn(&tx, note_id)?.is_some() {
            return Err(invalid(
                "The Notes Scribe is working on this note; cancel it before deleting",
            ));
        }
        tx.execute("DELETE FROM companion_notes WHERE id=?1", [note_id])?;
        tx.execute(
            "DELETE FROM companion_note_feature_links WHERE note_id=?1",
            [note_id],
        )?;
        tx.commit()?;
        Ok(())
    }
}

/// The newest notes of one project, or of all of them.
fn read(db: &Connection, project: Option<&str>) -> Result<NotesSnapshot, Error> {
    let mut notes = db
        .prepare(&format!(
            "{NOTE_SELECT} WHERE ?1 IS NULL OR n.project_id=?1
             ORDER BY n.created_at DESC, n.id DESC LIMIT ?2"
        ))?
        .query_map(params![project, LIST_LIMIT as i64 + 1], map_note)?
        .collect::<Result<Vec<_>, _>>()?;
    let truncated = notes.len() > LIST_LIMIT;
    notes.truncate(LIST_LIMIT);
    if truncated && let Some(last) = notes.last() {
        // A pinned note stays on top however old it is: the ones past the limit come too.
        let older = db
            .prepare(&format!(
                "{NOTE_SELECT} WHERE m.pinned=1 AND (?1 IS NULL OR n.project_id=?1)
                 AND (n.created_at,n.id)<(?2,?3) ORDER BY n.created_at DESC, n.id DESC LIMIT ?4"
            ))?
            .query_map(
                params![project, last.created_at, last.id, LIST_LIMIT as i64],
                map_note,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        notes.extend(older);
    }
    let running = db
        .prepare(
            "SELECT t.note_id,t.id FROM companion_note_turns t
             JOIN companion_notes n ON n.id=t.note_id
             WHERE (?1 IS NULL OR n.project_id=?1) AND t.status='running'",
        )?
        .query_map([project], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut features = std::collections::HashMap::new();
    let mut links = db.prepare(
        "SELECT l.note_id,l.feature_id,f.title FROM companion_note_feature_links l
         JOIN forge_features f ON f.id=l.feature_id AND f.project_id=l.project_id
         WHERE ?1 IS NULL OR l.project_id=?1 ORDER BY l.linked_at, l.feature_id",
    )?;
    let mut rows = links.query([project])?;
    while let Some(row) = rows.next()? {
        features
            .entry(row.get::<_, String>(0)?)
            .or_insert(NoteFeature {
                feature_id: row.get(1)?,
                title: row.get(2)?,
            });
    }
    Ok(NotesSnapshot {
        notes,
        running,
        truncated,
        features,
    })
}

pub(crate) fn note(db: &Connection, project: &str, note_id: &str) -> Result<CompanionNote, Error> {
    db.query_row(
        &format!("{NOTE_SELECT} WHERE n.id=?1 AND n.project_id=?2"),
        params![note_id, project],
        map_note,
    )
    .optional()?
    .ok_or_else(|| Error::NotFound("Note".into()))
}

pub(crate) fn running_turn(db: &Connection, note_id: &str) -> Result<Option<String>, Error> {
    Ok(db
        .query_row(
            "SELECT id FROM companion_note_turns WHERE note_id=?1 AND status='running'",
            [note_id],
            |r| r.get(0),
        )
        .optional()?)
}

pub(crate) fn history(db: &Connection, note_id: &str) -> Result<Vec<NoteTurn>, Error> {
    Ok(db
        .prepare(
            "SELECT t.id,t.note_id,t.note_revision,t.ordinal,t.kind,t.status,t.user_message,
                    t.user_redactions,t.assistant_message,t.failure_json,t.notices_json,t.calls,
                    t.created_at,v.previous_json,v.undone_at,
                    (SELECT e.id FROM pipeline_executions e
                       JOIN companion_notes n ON n.id=t.note_id
                      WHERE e.project_id=n.project_id AND e.pipeline_id=?2
                        AND e.trigger_key='note-turn:'||t.id)
             FROM companion_note_turns t
             LEFT JOIN companion_note_versions v ON v.turn_id=t.id
             WHERE t.note_id=?1 ORDER BY t.ordinal",
        )?
        .query_map(
            params![
                note_id,
                crate::persistence_service::pipeline_defaults::NOTES
            ],
            |r| {
                let failure: Option<String> = r.get(9)?;
                let notices: Option<String> = r.get(10)?;
                Ok(NoteTurn {
                    id: r.get(0)?,
                    note_id: r.get(1)?,
                    note_revision: r.get(2)?,
                    ordinal: r.get(3)?,
                    kind: NoteTurnKind::from_db(&r.get::<_, String>(4)?),
                    status: r.get(5)?,
                    user_message: r.get(6)?,
                    user_redactions: r.get(7)?,
                    assistant_message: r.get(8)?,
                    failure: failure.and_then(|raw| serde_json::from_str(&raw).ok()),
                    notices: notices
                        .and_then(|raw| serde_json::from_str(&raw).ok())
                        .unwrap_or_default(),
                    calls: r.get(11)?,
                    created_at: r.get(12)?,
                    previous: r
                        .get::<_, Option<String>>(13)?
                        .and_then(|raw| serde_json::from_str::<NoteVersion>(&raw).ok()),
                    undone: r.get::<_, Option<String>>(14)?.is_some(),
                    execution_id: r.get(15)?,
                })
            },
        )?
        .collect::<Result<_, _>>()?)
}

fn map_note(r: &Row<'_>) -> rusqlite::Result<CompanionNote> {
    let tags: String = r.get(10)?;
    Ok(CompanionNote {
        id: r.get(0)?,
        project_id: r.get(1)?,
        revision: r.get(2)?,
        status: NoteStatus::from_db(&r.get::<_, String>(3)?),
        source_type: NoteSource::from_db(&r.get::<_, String>(4)?),
        raw_input: r.get(5)?,
        raw_redactions: r.get(6)?,
        title: r.get(7)?,
        summary: r.get(8)?,
        content_markdown: r.get(9)?,
        // Stored by the host from validated ids; an unknown id is dropped
        // rather than failing the whole list.
        tags: decode::<Vec<String>>(&tags)
            .unwrap_or_default()
            .iter()
            .filter_map(|id| NoteTag::parse(id))
            .collect(),
        output_language: r.get(11)?,
        created_at: r.get(12)?,
        updated_at: r.get(13)?,
        is_new: r.get(14)?,
        pinned: r.get(15)?,
        archived: r.get(16)?,
    })
}
