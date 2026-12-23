//! The Companion's reach over every project (Feature 28, 4E; `N128`–`N141`, `I48`–`I50`).
//!
//! The Companion keeps conversations of all projects in one list, has its own model and reserve
//! (`N136`), reads every project except the ones the developer takes out (`N141`), and cites what
//! it reads. Nothing here grants or records a decision: the tools of [`tools`] only read, and the
//! records are what a conversation is about, what a reply cites and what nobody has seen.

pub mod notice;
pub mod scope;
pub mod tools;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::chat_service::ChatExecutionTargetRequest;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

use scope::{NameIndex, NamedAgent, NamedBranch, NamedPipeline, NamedProject, NamedRun};

/// `runtime_settings` key of the Companion's own choices.
pub const SETTINGS_KEY: &str = "companion.settings.v1";
/// Conversations a search answers with, at most.
const MAX_MATCHES: usize = 50;
/// Runs whose numbers the app recognises by itself, the newest first.
const MAX_INDEXED_RUNS: usize = 400;

/// The Companion's own choices (`N136`, `N141`, `N135`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CompanionSettings {
    /// Where a new conversation answers from. `None` follows the panel.
    pub model: Option<ChatExecutionTargetRequest>,
    /// What answers when the quota of the model's account is over (`N133`).
    pub fallback: Option<ChatExecutionTargetRequest>,
    /// Projects the Companion does not read.
    pub excluded_projects: Vec<String>,
    /// The developer has seen that what it reads goes to the provider.
    pub disclosed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReachProject {
    pub id: String,
    pub name: String,
    pub excluded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Run,
    Agent,
    Checkpoint,
    Question,
    /// A quota or failure alert.
    Alert,
}

impl AttachmentKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Agent => "agent",
            Self::Checkpoint => "checkpoint",
            Self::Question => "question",
            Self::Alert => "alert",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "agent" => Self::Agent,
            "checkpoint" => Self::Checkpoint,
            "question" => Self::Question,
            "alert" => Self::Alert,
            _ => Self::Run,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub kind: AttachmentKind,
    pub subject_id: String,
    pub project_id: String,
    pub label: String,
    /// The "needs you" entry whose buttons are the shortcuts (`N129`).
    pub need_id: Option<String>,
    pub attached_at: String,
    /// When the developer answered that entry (`N129`).
    pub resolved_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Logs,
    Pulsation,
    File,
    Pipeline,
}

impl EvidenceKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Logs => "logs",
            Self::Pulsation => "pulsation",
            Self::File => "file",
            Self::Pipeline => "pipeline",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "pulsation" => Self::Pulsation,
            "file" => Self::File,
            "pipeline" => Self::Pipeline,
            _ => Self::Logs,
        }
    }
}

/// One verifiable place of the history a reply was read from (`N132`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    pub kind: EvidenceKind,
    pub project_id: String,
    /// The execution, the file path or the pipeline.
    pub subject_id: String,
    /// `Logs · run #4 of Ferro · 10:03`
    pub label: String,
    pub at: Option<String>,
}

/// A conversation as the Companion lists it, of any project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationSummary {
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub pinned: bool,
    pub archived: bool,
    pub attachments: Vec<Attachment>,
    /// The projects it read, by name.
    pub read_projects: Vec<String>,
    pub unread: bool,
    pub replying: bool,
    pub messages: u64,
}

/// A message, or a title, that holds what was searched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageMatch {
    pub conversation_id: String,
    pub message_id: Option<String>,
    pub title: String,
    pub excerpt: Option<String>,
    pub project_name: String,
    pub updated_at: String,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Validation(message.into())
}

fn settings_in(db: &Connection) -> rusqlite::Result<CompanionSettings> {
    let stored: Option<String> = db
        .query_row(
            "SELECT value FROM runtime_settings WHERE key = ?1",
            [SETTINGS_KEY],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default())
}

fn projects_in(db: &Connection) -> rusqlite::Result<Vec<ReachProject>> {
    let excluded = settings_in(db)?
        .excluded_projects
        .into_iter()
        .collect::<HashSet<_>>();
    db.prepare(
        "SELECT id, name FROM projects WHERE is_archived = 0
         ORDER BY CASE WHEN last_opened_at IS NULL THEN 1 ELSE 0 END, last_opened_at DESC, name",
    )?
    .query_map([], |row| {
        let id: String = row.get(0)?;
        Ok(ReachProject {
            excluded: excluded.contains(&id),
            name: row.get(1)?,
            id,
        })
    })?
    .collect()
}

fn attachment_of(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, Attachment)> {
    Ok((
        row.get(0)?,
        Attachment {
            kind: AttachmentKind::parse(&row.get::<_, String>(1)?),
            subject_id: row.get(2)?,
            project_id: row.get(3)?,
            label: row.get(4)?,
            need_id: row.get(5)?,
            attached_at: row.get(6)?,
            resolved_at: row.get(7)?,
        },
    ))
}

const ATTACHMENT_COLUMNS: &str = "conversation_id, kind, subject_id, source_project_id, label, need_id, attached_at, resolved_at";

fn attachments_in(
    db: &Connection,
    conversation: Option<&str>,
) -> rusqlite::Result<HashMap<String, Vec<Attachment>>> {
    let mut statement = db.prepare(&format!(
        "SELECT {ATTACHMENT_COLUMNS} FROM companion_attachments
         WHERE ?1 IS NULL OR conversation_id = ?1
         ORDER BY attached_at, kind, subject_id"
    ))?;
    let mut all: HashMap<String, Vec<Attachment>> = HashMap::new();
    for row in statement.query_map(params![conversation], attachment_of)? {
        let (conversation, attachment) = row?;
        all.entry(conversation).or_default().push(attachment);
    }
    Ok(all)
}

impl PersistenceService {
    pub fn companion_settings(&self) -> Result<CompanionSettings, Error> {
        Ok(settings_in(&*self.connection()?)?)
    }

    pub fn save_companion_settings(&self, settings: &CompanionSettings) -> Result<(), Error> {
        if settings.excluded_projects.len() > 1_000 {
            return Err(invalid("Too many excluded projects."));
        }
        let value = serde_json::to_string(settings).map_err(|error| invalid(error.to_string()))?;
        self.connection()?.execute(
            "INSERT INTO runtime_settings(key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![SETTINGS_KEY, value, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Every project that is not archived, and whether the Companion reads it (`N141`).
    pub fn reach_projects(&self) -> Result<Vec<ReachProject>, Error> {
        Ok(projects_in(&*self.connection()?)?)
    }

    /// The names the app recognises without a model (`N137`, layer 2).
    pub fn companion_name_index(&self) -> Result<NameIndex, Error> {
        let db = self.connection()?;
        let projects = projects_in(&db)?;
        let mut index = NameIndex::default();
        let readable = projects
            .iter()
            .filter(|project| !project.excluded)
            .map(|project| project.id.clone())
            .collect::<HashSet<_>>();
        for project in projects {
            let named = NamedProject::new(&project.id, &project.name);
            if project.excluded {
                index.excluded.push(named);
            } else {
                index.projects.push(named);
            }
        }
        let mut former: HashMap<String, Vec<String>> = HashMap::new();
        for row in db
            .prepare("SELECT agent_id, previous_label FROM agent_label_history ORDER BY id DESC")?
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
        {
            let (agent, label) = row?;
            former.entry(agent).or_default().push(label);
        }
        for row in db
            .prepare(
                "SELECT project_id, agent_id, current_label FROM agent_identities
                 ORDER BY project_id, current_label",
            )?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
        {
            let (project_id, agent_id, label) = row?;
            if readable.contains(&project_id) {
                index.agents.push(NamedAgent {
                    former: former.remove(&agent_id).unwrap_or_default(),
                    project_id,
                    agent_id,
                    label,
                });
            }
        }
        for row in db
            .prepare(
                "SELECT project_id, pipeline_id, name FROM pipeline_definitions
                 WHERE name IS NOT NULL ORDER BY project_id, name",
            )?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?
        {
            let (project_id, pipeline_id, name) = row?;
            if readable.contains(&project_id) {
                index
                    .pipelines
                    .push(NamedPipeline::new(&project_id, &pipeline_id, &name));
            }
        }
        for row in db
            .prepare(
                "SELECT e.rowid, e.id, e.project_id, e.pipeline_id, e.branch, e.definition_json
                 FROM pipeline_executions e ORDER BY e.rowid DESC LIMIT ?1",
            )?
            .query_map([MAX_INDEXED_RUNS as i64], |row| {
                Ok((
                    row.get::<_, u64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })?
        {
            let (number, id, project_id, pipeline_id, branch, definition) = row?;
            if !readable.contains(&project_id) {
                continue;
            }
            index.runs.push(NamedRun::new(
                &project_id,
                &id,
                number,
                &definition_name(&definition, &pipeline_id),
            ));
            if let Some(branch) = branch
                && !index
                    .branches
                    .iter()
                    .any(|known| known.project_id == project_id && known.branch == branch)
            {
                index.branches.push(NamedBranch::new(&project_id, &branch));
            }
        }
        Ok(index)
    }

    /// Every conversation of every project that is not archived, the most recent first.
    pub fn companion_conversations(&self) -> Result<Vec<ConversationSummary>, Error> {
        let db = self.connection()?;
        let names = projects_in(&db)?
            .into_iter()
            .map(|project| (project.id, project.name))
            .collect::<HashMap<_, _>>();
        let mut attachments = attachments_in(&db, None)?;
        let mut read: HashMap<String, BTreeSet<String>> = HashMap::new();
        for row in db
            .prepare(
                "SELECT DISTINCT m.conversation_id, e.source_project_id
                 FROM companion_reply_evidence e JOIN chat_messages m ON m.id = e.message_id",
            )?
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
        {
            let (conversation, project) = row?;
            read.entry(conversation).or_default().insert(project);
        }
        let unread = db
            .prepare("SELECT conversation_id FROM companion_unread")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        let mut marks: HashMap<String, crate::chat_service::ConversationMarks> = HashMap::new();
        for project in names.keys() {
            marks.insert(
                project.clone(),
                crate::chat_service::sessions::read_marks(&db, project)?,
            );
        }
        let mut statement = db.prepare(
            "SELECT c.id, c.project_id, c.title, c.created_at, c.updated_at,
                    (SELECT count(*) FROM chat_messages m WHERE m.conversation_id = c.id),
                    EXISTS(SELECT 1 FROM chat_messages m WHERE m.conversation_id = c.id
                           AND m.status IN ('pending', 'streaming'))
             FROM chat_conversations c
             JOIN projects p ON p.id = c.project_id AND p.is_archived = 0
             ORDER BY c.updated_at DESC, c.id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, u64>(5)?,
                row.get::<_, bool>(6)?,
            ))
        })?;
        let mut conversations = Vec::new();
        for row in rows {
            let (id, project_id, title, created_at, updated_at, messages, replying) = row?;
            let attached = attachments.remove(&id).unwrap_or_default();
            let mut read_ids = read.remove(&id).unwrap_or_default();
            read_ids.extend(
                attached
                    .iter()
                    .map(|attachment| attachment.project_id.clone()),
            );
            if messages > 0 {
                read_ids.insert(project_id.clone());
            }
            let marked = marks.get(&project_id);
            let has = |mark| marked.is_some_and(|marks| marks.has(mark, &id));
            conversations.push(ConversationSummary {
                pinned: has(crate::chat_service::ConversationMark::Pinned),
                archived: has(crate::chat_service::ConversationMark::Archived),
                project_name: names.get(&project_id).cloned().unwrap_or_default(),
                read_projects: read_ids
                    .iter()
                    .filter_map(|id| names.get(id).cloned())
                    .collect(),
                unread: unread.contains(&id),
                attachments: attached,
                id,
                project_id,
                title,
                created_at,
                updated_at,
                replying,
                messages,
            });
        }
        Ok(conversations)
    }

    /// The conversations of every project whose messages or title hold `query`, ignoring case
    /// and accents, the most recent first, each with the first message that matches (`QC2`).
    pub fn search_companion(&self, query: &str) -> Result<Vec<MessageMatch>, Error> {
        let needle = crate::chat_service::sessions::folded(query.trim());
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let db = self.connection()?;
        let conversations = db
            .prepare(
                "SELECT c.id, c.title, c.updated_at, p.name FROM chat_conversations c
                 JOIN projects p ON p.id = c.project_id AND p.is_archived = 0
                 ORDER BY c.updated_at DESC, c.id",
            )?
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut messages = db.prepare(
            "SELECT id, content FROM chat_messages WHERE conversation_id = ?1 ORDER BY ordinal",
        )?;
        let mut matches = Vec::new();
        for (conversation_id, title, updated_at, project_name) in conversations {
            if matches.len() == MAX_MATCHES {
                break;
            }
            let mut quoted = None;
            let mut rows = messages.query([&conversation_id])?;
            while let Some(row) = rows.next()? {
                let content: String = row.get(1)?;
                if crate::chat_service::sessions::folded(&content).contains(needle.as_str()) {
                    quoted = Some((
                        row.get::<_, String>(0)?,
                        crate::chat_service::sessions::excerpt(&content, &needle),
                    ));
                    break;
                }
            }
            if quoted.is_none()
                && !crate::chat_service::sessions::folded(&title).contains(needle.as_str())
            {
                continue;
            }
            let (message_id, excerpt) =
                quoted.map_or((None, None), |(id, text)| (Some(id), Some(text)));
            matches.push(MessageMatch {
                conversation_id,
                message_id,
                title,
                excerpt,
                project_name,
                updated_at,
            });
        }
        Ok(matches)
    }

    /// Adds what a conversation is about. Saying the same thing again only refreshes its words.
    pub fn attach_to_conversation(
        &self,
        conversation_id: &str,
        attachment: &Attachment,
    ) -> Result<(), Error> {
        let label = attachment.label.chars().take(200).collect::<String>();
        if label.trim().is_empty() || attachment.subject_id.is_empty() {
            return Err(invalid("An attachment needs a subject and a name."));
        }
        self.connection()?.execute(
            "INSERT INTO companion_attachments(conversation_id, kind, subject_id, source_project_id,
                                               label, need_id, attached_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(conversation_id, kind, subject_id)
             DO UPDATE SET label = excluded.label, need_id = excluded.need_id",
            params![
                conversation_id,
                attachment.kind.as_str(),
                attachment.subject_id,
                attachment.project_id,
                label,
                attachment.need_id,
                attachment.attached_at,
            ],
        )?;
        Ok(())
    }

    /// The developer answered a waiting entry: every conversation that shows it as a shortcut
    /// says when (`N129`).
    pub fn resolve_companion_shortcut(&self, need_id: &str, at: &str) -> Result<(), Error> {
        self.connection()?.execute(
            "UPDATE companion_attachments SET resolved_at = ?2
             WHERE need_id = ?1 AND resolved_at IS NULL",
            params![need_id, at],
        )?;
        Ok(())
    }

    pub fn conversation_attachments(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<Attachment>, Error> {
        Ok(attachments_in(&*self.connection()?, Some(conversation_id))?
            .remove(conversation_id)
            .unwrap_or_default())
    }

    /// The conversations about an execution or agent: the link its history carries (`N134`).
    pub fn conversations_about(&self, subject_id: &str) -> Result<Vec<String>, Error> {
        Ok(self
            .connection()?
            .prepare(
                "SELECT DISTINCT a.conversation_id FROM companion_attachments a
                 JOIN chat_conversations c ON c.id = a.conversation_id
                 WHERE a.subject_id = ?1 ORDER BY c.updated_at DESC, c.id",
            )?
            .query_map([subject_id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Today's conversation about the same execution or agent, which "Ask Companion" goes back
    /// to instead of starting another (`N242`).
    pub fn todays_conversation_about(
        &self,
        subjects: &[&str],
        since: DateTime<Utc>,
    ) -> Result<Option<String>, Error> {
        let db = self.connection()?;
        for subject in subjects {
            let found: Option<String> = db
                .query_row(
                    "SELECT c.id FROM companion_attachments a
                     JOIN chat_conversations c ON c.id = a.conversation_id
                     WHERE a.subject_id = ?1
                       AND julianday(c.updated_at) >= julianday(?2)
                     ORDER BY c.updated_at DESC, c.id LIMIT 1",
                    params![subject, since.to_rfc3339()],
                    |row| row.get(0),
                )
                .optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    /// Keeps what a reply cites, in the order it was read, once each (`N132`).
    pub fn record_reply_evidence(
        &self,
        message_id: &str,
        evidence: &[Evidence],
    ) -> Result<(), Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut ordinal: i64 = tx.query_row(
            "SELECT COALESCE(MAX(ordinal), -1) + 1 FROM companion_reply_evidence
             WHERE message_id = ?1",
            [message_id],
            |row| row.get(0),
        )?;
        let mut known = tx
            .prepare(
                "SELECT kind, subject_id, occurred_at FROM companion_reply_evidence
                 WHERE message_id = ?1",
            )?
            .query_map([message_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        for item in evidence.iter().take(40) {
            let key = (
                item.kind.as_str().to_owned(),
                item.subject_id.clone(),
                item.at.clone(),
            );
            if item.label.trim().is_empty() || !known.insert(key) {
                continue;
            }
            tx.execute(
                "INSERT INTO companion_reply_evidence(message_id, ordinal, kind, source_project_id,
                                                      subject_id, label, occurred_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    message_id,
                    ordinal,
                    item.kind.as_str(),
                    item.project_id,
                    item.subject_id,
                    item.label.chars().take(200).collect::<String>(),
                    item.at,
                ],
            )?;
            ordinal += 1;
        }
        tx.commit()?;
        Ok(())
    }

    /// The evidence of each reply of a conversation.
    pub fn conversation_evidence(
        &self,
        conversation_id: &str,
    ) -> Result<BTreeMap<String, Vec<Evidence>>, Error> {
        let db = self.connection()?;
        let mut statement = db.prepare(
            "SELECT e.message_id, e.kind, e.source_project_id, e.subject_id, e.label, e.occurred_at
             FROM companion_reply_evidence e
             JOIN chat_messages m ON m.id = e.message_id
             WHERE m.conversation_id = ?1
             ORDER BY m.ordinal, e.ordinal",
        )?;
        let mut all: BTreeMap<String, Vec<Evidence>> = BTreeMap::new();
        for row in statement.query_map([conversation_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                Evidence {
                    kind: EvidenceKind::parse(&row.get::<_, String>(1)?),
                    project_id: row.get(2)?,
                    subject_id: row.get(3)?,
                    label: row.get(4)?,
                    at: row.get(5)?,
                },
            ))
        })? {
            let (message, evidence) = row?;
            all.entry(message).or_default().push(evidence);
        }
        Ok(all)
    }

    /// A reply that nobody was looking at waits to be seen (`R110`).
    pub fn set_conversation_unread(
        &self,
        conversation_id: &str,
        unread: bool,
    ) -> Result<(), Error> {
        let db = self.connection()?;
        if unread {
            db.execute(
                "INSERT OR IGNORE INTO companion_unread(conversation_id, since)
                 SELECT id, ?2 FROM chat_conversations WHERE id = ?1",
                params![conversation_id, Utc::now().to_rfc3339()],
            )?;
        } else {
            db.execute(
                "DELETE FROM companion_unread WHERE conversation_id = ?1",
                [conversation_id],
            )?;
        }
        Ok(())
    }
}

impl PersistenceService {
    /// Where a conversation's turn reads its repository, and the open project, where the search
    /// for an unnamed question starts (`N137`).
    pub fn companion_turn_place(
        &self,
        conversation_id: &str,
        open_root: Option<&std::path::Path>,
    ) -> Result<(std::path::PathBuf, Option<String>), Error> {
        let db = self.connection()?;
        let root: String = db
            .query_row(
                "SELECT p.workspace_path FROM chat_conversations c
                 JOIN projects p ON p.id = c.project_id AND p.is_archived = 0
                 WHERE c.id = ?1",
                [conversation_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| invalid("The conversation's project is no longer available."))?;
        let open = open_root.and_then(|root| root.canonicalize().ok());
        let current = match open {
            None => None,
            Some(open) => db
                .prepare("SELECT id, workspace_path FROM projects WHERE is_archived = 0")?
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .find(|(_, path)| {
                    std::path::Path::new(path)
                        .canonicalize()
                        .is_ok_and(|path| path == open)
                })
                .map(|(id, _)| id),
        };
        Ok((std::path::PathBuf::from(root), current))
    }

    /// Whether the account a CLI of this project answers from is over the app's quota limit
    /// (`N106`, `N133`).
    pub fn companion_quota_exhausted(
        &self,
        project_id: &str,
        backend: crate::terminals::CliBackend,
    ) -> bool {
        let Some(provider) = self.quota_usage_provider() else {
            return false;
        };
        let account = self
            .resolve_project_cli_account(project_id, backend)
            .map_or_else(
                |_| crate::host::accounts::PRIMARY_ACCOUNT_ID.to_owned(),
                |account| account.account_id,
            );
        matches!(
            provider.reading(backend, &account),
            crate::host::quota_runtime::AccountQuotaReading::Known { used_percent, .. }
                if used_percent >= f64::from(self.host().limits().quota_limit_percent)
        )
    }
}

/// The name a pipeline run pinned, or its id.
pub(crate) fn definition_name(definition: &str, pipeline_id: &str) -> String {
    serde_json::from_str::<serde_json::Value>(definition)
        .ok()
        .and_then(|value| value["name"].as_str().map(str::to_owned))
        .unwrap_or_else(|| pipeline_id.to_owned())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
