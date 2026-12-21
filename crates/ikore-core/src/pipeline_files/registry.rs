//! A project's own pipeline definitions: discovery, activation, saves and removal (`F28 3A`).
//!
//! The file `.ikore/pipelines/<id>.yaml` on the active branch is the source of truth (`N49`,
//! `F28-Q40`); a project the developer may not edit keeps its definitions in the app instead
//! (`N22`). `pipeline_definitions` caches the last verdict, never replaces the file: every
//! decision to run reads the file again ([`PersistenceService::resolve_runnable_pipeline`]).
//!
//! Discovery never activates (`F28-Q47`). Activation records the access the developer approved
//! for one revision. A later revision that reaches further (permissions, data destinations or
//! triggers) suspends the pipeline until the developer confirms the change, whether it came
//! from a pull, an external edit or a generic agent; a narrowing is accepted on its own. An
//! invalid revision never runs, even when an earlier revision was valid (`N98`).
//!
//! File and Git work happens before each transaction opens; a transaction only compares and
//! records what was read.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use ikore_contracts::pipeline_file::PipelineFileV1;
use ikore_contracts::validation::MAX_PIPELINE_FILE_BYTES;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::access::{AccessChange, ApprovedAccessV1, access_changes, widens};
use super::{PIPELINES_DIR, ParsedPipelineFile, PipelineFileProblem, parse_pipeline_file};
use crate::orchestration::ContentSha256;
use crate::persistence_service::{PersistenceService, PersistenceServiceError as Error};

/// Longest stable pipeline id (the file stem).
pub const MAX_PIPELINE_ID_CHARS: usize = 64;
/// Longest personal label (`F28-Q40`), like a pipeline name.
pub const MAX_PIPELINE_LABEL_CHARS: usize = ikore_contracts::custom_pipeline::MAX_NAME_CHARS;

/// A stable id is lower-case letters, digits and inner hyphens, and never a Windows device name.
pub fn validate_pipeline_id(id: &str) -> Result<(), String> {
    let valid_chars = id
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if id.is_empty()
        || id.len() > MAX_PIPELINE_ID_CHARS
        || !valid_chars
        || id.starts_with('-')
        || id.ends_with('-')
    {
        return Err(format!(
            "A pipeline id has 1 to {MAX_PIPELINE_ID_CHARS} lower-case letters, digits or inner hyphens."
        ));
    }
    let reserved = matches!(id, "con" | "prn" | "aux" | "nul")
        || (id.len() == 4
            && (id.starts_with("com") || id.starts_with("lpt"))
            && id.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Err(format!("`{id}` is a reserved Windows device name."));
    }
    Ok(())
}

/// `.ikore/pipelines/<id>.yaml`.
/// The problem of a definition that would close a cycle of pipelines (`§11.2`).
fn cycle_problem(cycle: &[String]) -> PipelineFileProblem {
    PipelineFileProblem {
        code: "pipeline_file.pipeline_cycle".into(),
        path: "input.trigger".into(),
        line: None,
        column: None,
        message: format!(
            "These pipelines would start one another in a cycle: {}.",
            cycle
                .iter()
                .map(|id| format!("`{id}`"))
                .collect::<Vec<_>>()
                .join(" -> ")
        ),
    }
}

pub fn definition_relative_path(id: &str) -> String {
    format!("{PIPELINES_DIR}/{id}.yaml")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefinitionStorage {
    /// `.ikore/pipelines/` on the active branch.
    Repository,
    /// Kept by the app for a project without edit permission (`N22`).
    App,
}

impl DefinitionStorage {
    fn as_db(self) -> &'static str {
        match self {
            Self::Repository => "repository",
            Self::App => "app",
        }
    }

    fn parse(value: &str) -> Self {
        if value == "app" {
            Self::App
        } else {
            Self::Repository
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefinitionState {
    Valid,
    Invalid,
    /// The file disappeared without the app removing it (another branch, an external delete).
    Missing,
    /// The developer removed it in the app; its activation is gone.
    Removed,
}

impl DefinitionState {
    fn as_db(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Invalid => "invalid",
            Self::Missing => "missing",
            Self::Removed => "removed",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "valid" => Self::Valid,
            "missing" => Self::Missing,
            "removed" => Self::Removed,
            _ => Self::Invalid,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivationState {
    /// Discovered, never activated here: inspection only.
    Inactive,
    Active,
    /// A revision reaches further than what was approved; it waits for confirmation.
    NeedsConfirmation,
    Disabled,
}

/// One definition as the Pipelines screen lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineDefinitionView {
    pub pipeline_id: String,
    pub storage: DefinitionStorage,
    pub relative_path: String,
    pub branch: Option<String>,
    pub state: DefinitionState,
    pub content_sha256: Option<String>,
    /// The `name` written in the definition.
    pub name: Option<String>,
    /// The developer's own label for it (`F28-Q40`); never written to the repository.
    pub label: Option<String>,
    pub problems: Vec<PipelineFileProblem>,
    pub activation: ActivationState,
    pub approved_sha256: Option<String>,
    /// What the waiting revision adds or removes, when `activation` is `NeedsConfirmation`.
    pub pending_changes: Vec<AccessChange>,
    pub file: Option<PipelineFileV1>,
}

/// A definition that may start now, with the revision every execution pins.
#[derive(Debug, Clone)]
pub struct RunnableDefinition {
    pub pipeline_id: String,
    pub file: PipelineFileV1,
    pub content_sha256: String,
    pub storage: DefinitionStorage,
    pub relative_path: String,
    pub branch: Option<String>,
    /// The file on disk for a repository definition: command approvals show its commit (`N100`).
    pub absolute_path: Option<PathBuf>,
}

/// Why a definition may not start now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "reason")]
pub enum NotRunnable {
    Missing,
    Invalid {
        problems: Vec<PipelineFileProblem>,
    },
    NotActivated,
    Disabled,
    NeedsConfirmation {
        changes: Vec<AccessChange>,
    },
    /// Another branch's definitions are read-only (`N49`).
    ReadOnlyBranch {
        branch: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavePipelineDefinitionRequest {
    pub project_id: String,
    pub pipeline_id: String,
    pub yaml: String,
    /// The revision the editor opened; `None` creates a new definition.
    pub expected_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum SavePipelineDefinitionOutcome {
    Saved {
        definition: Box<PipelineDefinitionView>,
    },
    /// Every problem at once, each with its line (`N98`). Nothing was written.
    Invalid { problems: Vec<PipelineFileProblem> },
    /// The source changed since it was opened; reload and reconcile. Nothing was written.
    Conflict { actual_sha256: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum DefinitionChangeOutcome {
    Applied,
    /// The developer looked at another revision than the one on disk now.
    Conflict {
        actual_sha256: Option<String>,
    },
    Refused {
        reason: String,
    },
}

/// A definition read from another branch: shown, never run (`N49`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchDefinitionView {
    pub pipeline_id: String,
    pub branch: String,
    pub relative_path: String,
    pub content_sha256: Option<String>,
    pub problems: Vec<PipelineFileProblem>,
    pub file: Option<PipelineFileV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineLabelMatch {
    pub pipeline_id: String,
    pub label: String,
    /// True when the query matched a name the pipeline no longer has.
    pub previous: bool,
}

/// What any agent of a project may do at most (`N40`); `repository_edit = false` also keeps
/// the project's definitions in the app (`N22`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAccessCeiling {
    pub repository_edit: bool,
    pub run_commands: bool,
    pub internet: bool,
    pub external_mcp: bool,
}

impl Default for ProjectAccessCeiling {
    fn default() -> Self {
        Self {
            repository_edit: true,
            run_commands: true,
            internet: true,
            external_mcp: true,
        }
    }
}

/// What one read of a source found.
enum Found {
    Parsed(Box<ParsedPipelineFile>),
    Refused {
        problems: Vec<PipelineFileProblem>,
        sha: Option<String>,
    },
    Missing,
}

struct Reading {
    pipeline_id: String,
    relative_path: String,
    found: Found,
}

struct Source {
    storage: DefinitionStorage,
    root: PathBuf,
    branch: Option<String>,
}

fn problem(code: &str, message: impl Into<String>) -> PipelineFileProblem {
    PipelineFileProblem {
        code: code.to_owned(),
        path: String::new(),
        line: None,
        column: None,
        message: message.into(),
    }
}

fn sha_of(bytes: &[u8]) -> String {
    ContentSha256::of(bytes).as_str().to_owned()
}

fn found_from_bytes(bytes: &[u8]) -> Found {
    match parse_pipeline_file(bytes) {
        Ok(parsed) => Found::Parsed(Box::new(parsed)),
        Err(problems) => Found::Refused {
            problems,
            sha: Some(sha_of(bytes)),
        },
    }
}

/// Reads at most one byte past the ceiling, so an oversized file is refused unread.
fn read_bounded(root: &Path, relative: &str) -> Result<Option<Vec<u8>>, PipelineFileProblem> {
    let target = crate::orchestration::publication::safe_target(root, relative, false)
        .map_err(|error| problem("pipeline_file.unsafe_path", error.to_string()))?;
    let file = match fs::File::open(&target) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(problem("pipeline_file.unreadable", error.to_string())),
    };
    let is_file = file
        .metadata()
        .map_err(|error| problem("pipeline_file.unreadable", error.to_string()))?
        .is_file();
    if !is_file {
        return Err(problem(
            "pipeline_file.not_a_file",
            "A pipeline definition must be a regular file.",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_PIPELINE_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| problem("pipeline_file.unreadable", error.to_string()))?;
    Ok(Some(bytes))
}

fn read_repository_one(root: &Path, pipeline_id: &str) -> Reading {
    let relative_path = definition_relative_path(pipeline_id);
    let found = match validate_pipeline_id(pipeline_id) {
        Err(message) => Found::Refused {
            problems: vec![problem("pipeline_file.id_invalid", message)],
            sha: None,
        },
        Ok(()) => match read_bounded(root, &relative_path) {
            Ok(Some(bytes)) => found_from_bytes(&bytes),
            Ok(None) => Found::Missing,
            Err(problem) => Found::Refused {
                problems: vec![problem],
                sha: None,
            },
        },
    };
    Reading {
        pipeline_id: pipeline_id.to_owned(),
        relative_path,
        found,
    }
}

/// Reads one repository definition again inside the caller's transaction (an event dispatcher)
/// and records the verdict, so the start that follows judges the file as it is now: a revision
/// that became invalid, widened or vanished since the last read never starts (`N98`, `F28-Q47`).
/// Definitions the app stores are already current in the database.
pub(crate) fn resync_repository_one_in(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
    branch: Option<String>,
    now: &str,
) -> Result<(), Error> {
    let root: String = db.query_row(
        "SELECT workspace_path FROM projects WHERE id=?1",
        [project_id],
        |row| row.get(0),
    )?;
    if !ceiling_in(db, project_id)?.repository_edit {
        return Ok(());
    }
    let source = Source {
        storage: DefinitionStorage::Repository,
        root: PathBuf::from(root),
        branch,
    };
    let read = read_repository_one(&source.root, pipeline_id);
    sync_in(db, project_id, &source, &read, now)
}

/// Every `*.yaml` (and misnamed `*.yml`) directly in `.ikore/pipelines/`.
fn read_repository_all(root: &Path) -> Result<Vec<Reading>, Error> {
    let directory = match crate::orchestration::publication::safe_target(root, PIPELINES_DIR, false)
    {
        Ok(directory) => directory,
        // A linked `.ikore` or `pipelines` folder is never followed.
        Err(error) => {
            return Ok(vec![Reading {
                pipeline_id: String::new(),
                relative_path: PIPELINES_DIR.to_owned(),
                found: Found::Refused {
                    problems: vec![problem("pipeline_file.unsafe_path", error.to_string())],
                    sha: None,
                },
            }]);
        }
    };
    let entries = match fs::read_dir(&directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut reads = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Some(stem) = name.strip_suffix(".yaml") {
            reads.push(read_repository_one(root, stem));
        } else if let Some(stem) = name.strip_suffix(".yml") {
            reads.push(Reading {
                pipeline_id: stem.to_owned(),
                relative_path: format!("{PIPELINES_DIR}/{name}"),
                found: Found::Refused {
                    problems: vec![problem(
                        "pipeline_file.extension_invalid",
                        format!("Name pipeline files `<id>.yaml`; rename `{name}`."),
                    )],
                    sha: None,
                },
            });
        }
    }
    reads.sort_by(|a, b| a.pipeline_id.cmp(&b.pipeline_id));
    Ok(reads)
}

fn read_app(
    db: &Connection,
    project_id: &str,
    pipeline_id: Option<&str>,
) -> Result<Vec<Reading>, Error> {
    let mut statement = db.prepare(
        "SELECT pipeline_id, yaml_text FROM pipeline_app_definitions
          WHERE project_id=?1 AND (?2 IS NULL OR pipeline_id=?2) ORDER BY pipeline_id",
    )?;
    let rows = statement
        .query_map(params![project_id, pipeline_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut reads: Vec<Reading> = rows
        .into_iter()
        .map(|(id, yaml)| Reading {
            relative_path: definition_relative_path(&id),
            pipeline_id: id,
            found: found_from_bytes(yaml.as_bytes()),
        })
        .collect();
    if let Some(id) = pipeline_id
        && reads.is_empty()
    {
        reads.push(Reading {
            pipeline_id: id.to_owned(),
            relative_path: definition_relative_path(id),
            found: Found::Missing,
        });
    }
    Ok(reads)
}

pub(crate) fn ceiling_in(db: &Connection, project_id: &str) -> Result<ProjectAccessCeiling, Error> {
    Ok(db
        .query_row(
            "SELECT repository_edit, run_commands, internet, external_mcp
               FROM project_access_ceilings WHERE project_id=?1",
            [project_id],
            |row| {
                Ok(ProjectAccessCeiling {
                    repository_edit: row.get(0)?,
                    run_commands: row.get(1)?,
                    internet: row.get(2)?,
                    external_mcp: row.get(3)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

pub(crate) fn current_branch(root: &Path) -> Option<String> {
    let git = crate::sky_host::git_runner::CoreGitRunner::from_system_path().ok()?;
    ikore_sky::git_branch::read_current_branch_name(&git, root)
        .ok()
        .filter(|name| !name.is_empty())
}

struct Activation {
    state: String,
    approved_sha: String,
    approved_access: String,
    pending_changes: Option<String>,
}

fn activation_in(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
) -> Result<Option<Activation>, Error> {
    Ok(db
        .query_row(
            "SELECT state, approved_sha256, approved_access_json, pending_changes_json
               FROM pipeline_activations WHERE project_id=?1 AND pipeline_id=?2",
            params![project_id, pipeline_id],
            |row| {
                Ok(Activation {
                    state: row.get(0)?,
                    approved_sha: row.get(1)?,
                    approved_access: row.get(2)?,
                    pending_changes: row.get(3)?,
                })
            },
        )
        .optional()?)
}

fn json<T: Serialize>(value: &T) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|error| Error::Runtime(error.to_string()))
}

/// Records what one read found and re-judges the activation against it.
fn sync_in(
    db: &Connection,
    project_id: &str,
    source: &Source,
    read: &Reading,
    now: &str,
) -> Result<(), Error> {
    let existing: Option<String> = db
        .query_row(
            "SELECT state FROM pipeline_definitions WHERE project_id=?1 AND pipeline_id=?2",
            params![project_id, read.pipeline_id],
            |row| row.get(0),
        )
        .optional()?;
    let (state, sha, name, definition, problems) = match &read.found {
        Found::Parsed(parsed) => (
            DefinitionState::Valid,
            Some(parsed.content_sha256.clone()),
            Some(parsed.file.name.clone()),
            Some(json(&parsed.file)?),
            "[]".to_owned(),
        ),
        Found::Refused { problems, sha } => (
            DefinitionState::Invalid,
            sha.clone(),
            None,
            None,
            json(problems)?,
        ),
        Found::Missing => {
            match existing.as_deref() {
                None | Some("removed") => return Ok(()),
                _ => {}
            }
            (DefinitionState::Missing, None, None, None, "[]".to_owned())
        }
    };
    db.execute(
        "INSERT INTO pipeline_definitions(project_id, pipeline_id, storage, relative_path, branch,
             state, content_sha256, name, definition_json, problems_json, discovered_at, updated_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)
         ON CONFLICT(project_id, pipeline_id) DO UPDATE SET
             storage=excluded.storage, relative_path=excluded.relative_path, branch=excluded.branch,
             state=excluded.state, content_sha256=excluded.content_sha256, name=excluded.name,
             definition_json=excluded.definition_json, problems_json=excluded.problems_json,
             updated_at=excluded.updated_at",
        params![
            project_id,
            read.pipeline_id,
            source.storage.as_db(),
            read.relative_path,
            source.branch,
            state.as_db(),
            sha,
            name,
            definition,
            problems,
            now,
        ],
    )?;
    if let Found::Parsed(parsed) = &read.found {
        rejudge_activation(db, project_id, &read.pipeline_id, parsed, now)?;
    }
    Ok(())
}

fn access_in(db: &Connection, file: &PipelineFileV1) -> Result<ApprovedAccessV1, Error> {
    let mut access = ApprovedAccessV1::of(file);
    for id in access.agents.values().flat_map(|agent| &agent.external_mcp) {
        if !access.external_servers.contains_key(id) {
            let hash = crate::mcp::pool::external_server_in(db, id)?
                .filter(|config| config.validate().is_ok())
                .map(|config| config.config_hash())
                .unwrap_or_default();
            access.external_servers.insert(id.clone(), hash);
        }
    }
    Ok(access)
}

fn approved_access(activation: &Activation) -> Result<ApprovedAccessV1, Error> {
    serde_json::from_str(&activation.approved_access)
        .map_err(|error| Error::Runtime(format!("Approved access is unreadable: {error}")))
}

/// Check again inside the execution transaction, including for linked and queued work.
pub(crate) fn approved_in(
    db: &Connection,
    project: &str,
    definition: &RunnableDefinition,
) -> Result<bool, Error> {
    let Some(activation) = activation_in(db, project, &definition.pipeline_id)? else {
        return Ok(false);
    };
    Ok(activation.state == "active"
        && activation.approved_sha == definition.content_sha256
        && approved_access(&activation)?.external_servers
            == access_in(db, &definition.file)?.external_servers)
}

pub(crate) fn pin_servers_in(
    db: &Connection,
    execution: &str,
    file: &PipelineFileV1,
) -> Result<(), Error> {
    for agent in &file.agents {
        for id in &agent.permissions.external_mcp {
            if let Some(config) = crate::mcp::pool::external_server_in(db, id)? {
                db.execute("INSERT OR IGNORE INTO pipeline_execution_servers(execution_id,agent_id,server_id,config_hash)
                     VALUES(?1,?2,?3,?4)",params![execution,agent.id.as_str(),id,config.config_hash()])?;
            }
        }
    }
    Ok(())
}

pub(crate) fn servers_match_in(
    db: &Connection,
    execution: &str,
    agent: &str,
    ids: &[String],
) -> Result<bool, Error> {
    for id in ids {
        let Some(config) = crate::mcp::pool::external_server_in(db, id)? else {
            return Ok(false);
        };
        let pinned: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_execution_servers
             WHERE execution_id=?1 AND agent_id=?2 AND server_id=?3 AND config_hash=?4)",
            params![execution, agent, id, config.config_hash()],
            |r| r.get(0),
        )?;
        if !pinned {
            return Ok(false);
        }
    }
    Ok(true)
}

fn rejudge_activation(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
    parsed: &ParsedPipelineFile,
    now: &str,
) -> Result<(), Error> {
    let Some(activation) = activation_in(db, project_id, pipeline_id)? else {
        return Ok(());
    };
    if activation.state == "disabled" {
        return Ok(());
    }
    let approved = approved_access(&activation)?;
    let current = access_in(db, &parsed.file)?;
    if parsed.content_sha256 == activation.approved_sha
        && current.external_servers == approved.external_servers
    {
        db.execute(
            "UPDATE pipeline_activations
                SET state='active', pending_sha256=NULL, pending_changes_json=NULL, updated_at=?3
              WHERE project_id=?1 AND pipeline_id=?2",
            params![project_id, pipeline_id, now],
        )?;
        return Ok(());
    }
    let mut changes = access_changes(&approved, &current);
    for (id, hash) in &current.external_servers {
        if approved.external_servers.get(id) != Some(hash) {
            changes.push(AccessChange {
                agent: None,
                what: format!("externalMcp registration: {id}"),
                before: approved
                    .external_servers
                    .get(id)
                    .cloned()
                    .unwrap_or_default(),
                after: hash.clone(),
                widening: true,
            });
        }
    }
    // A revision that would close a cycle of pipelines never runs unconfirmed (`§11.2`); the
    // confirmation itself refuses it until the cycle is gone.
    if let Some(cycle) = crate::persistence_service::pipeline_calls::pipeline_cycle_in(
        db,
        project_id,
        pipeline_id,
        &parsed.file,
    )? {
        changes.push(crate::pipeline_files::access::AccessChange {
            agent: None,
            what: "cycle".into(),
            before: String::new(),
            after: cycle_problem(&cycle).message,
            widening: true,
        });
    }
    if widens(&changes) {
        db.execute(
            "UPDATE pipeline_activations
                SET state='needs_confirmation', pending_sha256=?3, pending_changes_json=?4,
                    updated_at=?5
              WHERE project_id=?1 AND pipeline_id=?2",
            params![
                project_id,
                pipeline_id,
                parsed.content_sha256,
                json(&changes)?,
                now
            ],
        )?;
    } else {
        // A narrowing needs nothing from the developer; the narrower access becomes the bar.
        db.execute(
            "UPDATE pipeline_activations
                SET state='active', approved_sha256=?3, approved_access_json=?4,
                    pending_sha256=NULL, pending_changes_json=NULL, updated_at=?5
              WHERE project_id=?1 AND pipeline_id=?2",
            params![
                project_id,
                pipeline_id,
                parsed.content_sha256,
                json(&current)?,
                now
            ],
        )?;
    }
    Ok(())
}

fn approve_in(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
    parsed: &ParsedPipelineFile,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "INSERT INTO pipeline_activations(project_id, pipeline_id, state, approved_sha256,
             approved_access_json, activated_at, updated_at)
         VALUES(?1, ?2, 'active', ?3, ?4, ?5, ?5)
         ON CONFLICT(project_id, pipeline_id) DO UPDATE SET
             state='active', approved_sha256=excluded.approved_sha256,
             approved_access_json=excluded.approved_access_json, pending_sha256=NULL,
             pending_changes_json=NULL, updated_at=excluded.updated_at",
        params![
            project_id,
            pipeline_id,
            parsed.content_sha256,
            json(&access_in(db, &parsed.file)?)?,
            now
        ],
    )?;
    Ok(())
}

fn label_in(db: &Connection, project_id: &str, pipeline_id: &str) -> Result<Option<String>, Error> {
    Ok(db
        .query_row(
            "SELECT label FROM pipeline_label_history
              WHERE project_id=?1 AND pipeline_id=?2 ORDER BY id DESC LIMIT 1",
            params![project_id, pipeline_id],
            |row| row.get(0),
        )
        .optional()?)
}

fn view_in(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
) -> Result<Option<PipelineDefinitionView>, Error> {
    let row = db
        .query_row(
            "SELECT storage, relative_path, branch, state, content_sha256, name, definition_json,
                    problems_json
               FROM pipeline_definitions WHERE project_id=?1 AND pipeline_id=?2",
            params![project_id, pipeline_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, String>(7)?,
                ))
            },
        )
        .optional()?;
    let Some((storage, relative_path, branch, state, sha, name, definition, problems)) = row else {
        return Ok(None);
    };
    let activation = activation_in(db, project_id, pipeline_id)?;
    let (activation_state, approved, pending) = match &activation {
        None => (ActivationState::Inactive, None, Vec::new()),
        Some(activation) => (
            match activation.state.as_str() {
                "active" => ActivationState::Active,
                "needs_confirmation" => ActivationState::NeedsConfirmation,
                _ => ActivationState::Disabled,
            },
            Some(activation.approved_sha.clone()),
            activation
                .pending_changes
                .as_deref()
                .and_then(|text| serde_json::from_str(text).ok())
                .unwrap_or_default(),
        ),
    };
    Ok(Some(PipelineDefinitionView {
        pipeline_id: pipeline_id.to_owned(),
        storage: DefinitionStorage::parse(&storage),
        relative_path,
        branch,
        state: DefinitionState::parse(&state),
        content_sha256: sha,
        name,
        label: label_in(db, project_id, pipeline_id)?,
        problems: serde_json::from_str(&problems).unwrap_or_default(),
        activation: activation_state,
        approved_sha256: approved,
        pending_changes: pending,
        file: definition.and_then(|text| serde_json::from_str(&text).ok()),
    }))
}

impl PersistenceService {
    fn pipeline_source(&self, project_id: &str) -> Result<Source, Error> {
        let (root, ceiling) = {
            let db = self.connection()?;
            let root: String = db
                .query_row(
                    "SELECT workspace_path FROM projects WHERE id=?1 AND is_archived=0",
                    [project_id],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or_else(|| Error::NotFound(format!("Project {project_id} was not found.")))?;
            (PathBuf::from(root), ceiling_in(&db, project_id)?)
        };
        if ceiling.repository_edit {
            let branch = current_branch(&root);
            Ok(Source {
                storage: DefinitionStorage::Repository,
                root,
                branch,
            })
        } else {
            Ok(Source {
                storage: DefinitionStorage::App,
                root,
                branch: None,
            })
        }
    }

    /// Reads one definition from its source (no transaction open) and records the verdict.
    fn refresh_pipeline_definition(
        &self,
        project_id: &str,
        pipeline_id: &str,
    ) -> Result<Source, Error> {
        let source = self.pipeline_source(project_id)?;
        let read = match source.storage {
            DefinitionStorage::Repository => Some(read_repository_one(&source.root, pipeline_id)),
            DefinitionStorage::App => None,
        };
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let reads = match read {
            Some(read) => vec![read],
            None => read_app(&tx, project_id, Some(pipeline_id))?,
        };
        let now = self.clock.now().to_rfc3339();
        for read in &reads {
            sync_in(&tx, project_id, &source, read, &now)?;
        }
        tx.commit()?;
        Ok(source)
    }

    /// Lists every definition of the project as the active branch (or the app copy) holds it
    /// now, re-judging each activation. Discovery activates nothing (`F28-Q47`).
    pub fn scan_pipeline_definitions(
        &self,
        project_id: &str,
    ) -> Result<Vec<PipelineDefinitionView>, Error> {
        let source = self.pipeline_source(project_id)?;
        let repository_reads = match source.storage {
            DefinitionStorage::Repository => Some(read_repository_all(&source.root)?),
            DefinitionStorage::App => None,
        };
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let reads = match repository_reads {
            Some(reads) => reads,
            None => read_app(&tx, project_id, None)?,
        };
        let now = self.clock.now().to_rfc3339();
        for read in reads.iter().filter(|read| !read.pipeline_id.is_empty()) {
            sync_in(&tx, project_id, &source, read, &now)?;
        }
        // A definition the source no longer holds is missing until it comes back.
        let seen: Vec<&str> = reads.iter().map(|read| read.pipeline_id.as_str()).collect();
        let known: Vec<String> = tx
            .prepare(
                "SELECT pipeline_id FROM pipeline_definitions
                  WHERE project_id=?1 AND state NOT IN ('missing', 'removed')",
            )?
            .query_map([project_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for pipeline_id in known.iter().filter(|id| !seen.contains(&id.as_str())) {
            sync_in(
                &tx,
                project_id,
                &source,
                &Reading {
                    pipeline_id: pipeline_id.clone(),
                    relative_path: definition_relative_path(pipeline_id),
                    found: Found::Missing,
                },
                &now,
            )?;
        }
        let ids: Vec<String> = tx
            .prepare(
                "SELECT pipeline_id FROM pipeline_definitions
                  WHERE project_id=?1 AND state <> 'removed' ORDER BY pipeline_id",
            )?
            .query_map([project_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut views = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(view) = view_in(&tx, project_id, &id)? {
                views.push(view);
            }
        }
        tx.commit()?;
        Ok(views)
    }

    /// One definition, read again from its source.
    pub fn pipeline_definition(
        &self,
        project_id: &str,
        pipeline_id: &str,
    ) -> Result<Option<PipelineDefinitionView>, Error> {
        self.refresh_pipeline_definition(project_id, pipeline_id)?;
        let db = self.connection()?;
        view_in(&db, project_id, pipeline_id)
    }

    /// Decides, from the file as it is now, whether the definition may start. Every automatic
    /// and manual start goes through here, so an unconfirmed widening never launches.
    pub fn resolve_runnable_pipeline(
        &self,
        project_id: &str,
        pipeline_id: &str,
    ) -> Result<Result<RunnableDefinition, NotRunnable>, Error> {
        let source = self.pipeline_source(project_id)?;
        let repository_read = match source.storage {
            DefinitionStorage::Repository => Some(read_repository_one(&source.root, pipeline_id)),
            DefinitionStorage::App => None,
        };
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let read = match repository_read {
            Some(read) => read,
            None => read_app(&tx, project_id, Some(pipeline_id))?
                .into_iter()
                .next()
                .ok_or_else(|| Error::Runtime("The app copy could not be read.".into()))?,
        };
        let now = self.clock.now().to_rfc3339();
        sync_in(&tx, project_id, &source, &read, &now)?;
        let parsed = match read.found {
            Found::Missing => {
                tx.commit()?;
                return Ok(Err(NotRunnable::Missing));
            }
            Found::Refused { problems, .. } => {
                tx.commit()?;
                return Ok(Err(NotRunnable::Invalid { problems }));
            }
            Found::Parsed(parsed) => parsed,
        };
        let verdict = match activation_in(&tx, project_id, pipeline_id)? {
            None => Err(NotRunnable::NotActivated),
            Some(activation) => match activation.state.as_str() {
                "active" if activation.approved_sha == parsed.content_sha256 => {
                    Ok(RunnableDefinition {
                        pipeline_id: pipeline_id.to_owned(),
                        absolute_path: (source.storage == DefinitionStorage::Repository)
                            .then(|| source.root.join(&read.relative_path)),
                        file: parsed.file,
                        content_sha256: parsed.content_sha256,
                        storage: source.storage,
                        relative_path: read.relative_path,
                        branch: source.branch,
                    })
                }
                "disabled" => Err(NotRunnable::Disabled),
                _ => Err(NotRunnable::NeedsConfirmation {
                    changes: activation
                        .pending_changes
                        .as_deref()
                        .and_then(|text| serde_json::from_str(text).ok())
                        .unwrap_or_default(),
                }),
            },
        };
        tx.commit()?;
        Ok(verdict)
    }

    /// Saves a definition the developer wrote in the app: strict validation first, then an
    /// atomic write over the revision the editor opened (`N98`, `F28-Q40`). Saving an active
    /// pipeline approves its new access: the developer authored it (`F28-Q53`).
    pub fn save_pipeline_definition(
        &self,
        request: SavePipelineDefinitionRequest,
    ) -> Result<SavePipelineDefinitionOutcome, Error> {
        validate_pipeline_id(&request.pipeline_id).map_err(Error::Validation)?;
        let parsed = match parse_pipeline_file(request.yaml.as_bytes()) {
            Ok(parsed) => parsed,
            Err(problems) => return Ok(SavePipelineDefinitionOutcome::Invalid { problems }),
        };
        // Pipelines that call or listen to one another never close a cycle (`§11.2`).
        let db = self.connection()?;
        let cycle = crate::persistence_service::pipeline_calls::pipeline_cycle_in(
            &db,
            &request.project_id,
            &request.pipeline_id,
            &parsed.file,
        )?;
        drop(db);
        if let Some(cycle) = cycle {
            return Ok(SavePipelineDefinitionOutcome::Invalid {
                problems: vec![cycle_problem(&cycle)],
            });
        }
        let source = self.pipeline_source(&request.project_id)?;
        let relative = definition_relative_path(&request.pipeline_id);
        match source.storage {
            DefinitionStorage::Repository => {
                let current = crate::mediated_writes::current(&source.root, &relative)?;
                let actual = current.as_deref().map(|text| sha_of(text.as_bytes()));
                if actual != request.expected_sha256 {
                    return Ok(SavePipelineDefinitionOutcome::Conflict {
                        actual_sha256: actual,
                    });
                }
                if let Err(error) = self.write_developer_file(
                    &request.project_id,
                    &relative,
                    current.as_deref(),
                    Some(&request.yaml),
                ) {
                    let now = crate::mediated_writes::current(&source.root, &relative)
                        .ok()
                        .flatten()
                        .map(|text| sha_of(text.as_bytes()));
                    if now != actual {
                        return Ok(SavePipelineDefinitionOutcome::Conflict { actual_sha256: now });
                    }
                    return Err(error);
                }
            }
            DefinitionStorage::App => {
                let mut db = self.connection()?;
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let actual: Option<String> = tx
                    .query_row(
                        "SELECT content_sha256 FROM pipeline_app_definitions
                          WHERE project_id=?1 AND pipeline_id=?2",
                        params![request.project_id, request.pipeline_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if actual != request.expected_sha256 {
                    return Ok(SavePipelineDefinitionOutcome::Conflict {
                        actual_sha256: actual,
                    });
                }
                tx.execute(
                    "INSERT INTO pipeline_app_definitions(project_id, pipeline_id, yaml_text,
                         content_sha256, updated_at)
                     VALUES(?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(project_id, pipeline_id) DO UPDATE SET
                         yaml_text=excluded.yaml_text, content_sha256=excluded.content_sha256,
                         updated_at=excluded.updated_at",
                    params![
                        request.project_id,
                        request.pipeline_id,
                        request.yaml,
                        parsed.content_sha256,
                        self.clock.now().to_rfc3339()
                    ],
                )?;
                tx.commit()?;
            }
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = self.clock.now().to_rfc3339();
        let pipeline_id = request.pipeline_id.clone();
        // Only an approved pipeline takes the developer's own save as approval (`F28-Q53`). A
        // revision still waiting for confirmation keeps waiting: an unrelated save must not
        // approve a widening the developer never saw as a diff (`F28-Q47`).
        let was_active = match activation_in(&tx, &request.project_id, &pipeline_id)? {
            Some(a) if a.state == "active" => {
                let old = approved_access(&a)?;
                access_in(&tx, &parsed.file)?
                    .external_servers
                    .iter()
                    .all(|(id, hash)| old.external_servers.get(id) == Some(hash))
            }
            _ => false,
        };
        sync_in(
            &tx,
            &request.project_id,
            &source,
            &Reading {
                pipeline_id: pipeline_id.clone(),
                relative_path: relative,
                found: Found::Parsed(Box::new(parsed.clone())),
            },
            &now,
        )?;
        if was_active {
            approve_in(&tx, &request.project_id, &pipeline_id, &parsed, &now)?;
        }
        let view = view_in(&tx, &request.project_id, &pipeline_id)?
            .ok_or_else(|| Error::Runtime("The saved definition was not recorded.".into()))?;
        tx.commit()?;
        Ok(SavePipelineDefinitionOutcome::Saved {
            definition: Box::new(view),
        })
    }

    /// Activates the revision the developer inspected, or confirms the changes of a waiting
    /// revision (`F28-Q47`). The developer must have looked at the revision on disk now.
    pub fn activate_pipeline(
        &self,
        project_id: &str,
        pipeline_id: &str,
        inspected_sha256: &str,
    ) -> Result<DefinitionChangeOutcome, Error> {
        let source = self.pipeline_source(project_id)?;
        let repository_read = match source.storage {
            DefinitionStorage::Repository => Some(read_repository_one(&source.root, pipeline_id)),
            DefinitionStorage::App => None,
        };
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let read = match repository_read {
            Some(read) => read,
            None => read_app(&tx, project_id, Some(pipeline_id))?
                .into_iter()
                .next()
                .ok_or_else(|| Error::Runtime("The app copy could not be read.".into()))?,
        };
        let now = self.clock.now().to_rfc3339();
        sync_in(&tx, project_id, &source, &read, &now)?;
        let outcome = match &read.found {
            Found::Parsed(parsed) if parsed.content_sha256 == inspected_sha256 => {
                match crate::persistence_service::pipeline_calls::pipeline_cycle_in(
                    &tx,
                    project_id,
                    pipeline_id,
                    &parsed.file,
                )? {
                    Some(cycle) => DefinitionChangeOutcome::Refused {
                        reason: cycle_problem(&cycle).message,
                    },
                    None => {
                        approve_in(&tx, project_id, pipeline_id, parsed, &now)?;
                        DefinitionChangeOutcome::Applied
                    }
                }
            }
            Found::Parsed(parsed) => DefinitionChangeOutcome::Conflict {
                actual_sha256: Some(parsed.content_sha256.clone()),
            },
            Found::Refused { .. } => DefinitionChangeOutcome::Refused {
                reason: "An invalid definition cannot be activated.".into(),
            },
            Found::Missing => DefinitionChangeOutcome::Refused {
                reason: "The definition no longer exists.".into(),
            },
        };
        tx.commit()?;
        Ok(outcome)
    }

    /// Stops automatic and manual starts until the developer activates it again.
    pub fn disable_pipeline(&self, project_id: &str, pipeline_id: &str) -> Result<(), Error> {
        self.connection()?.execute(
            "UPDATE pipeline_activations SET state='disabled', updated_at=?3
              WHERE project_id=?1 AND pipeline_id=?2",
            params![project_id, pipeline_id, self.clock.now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Removes the definition the developer inspected. Its executions and labels stay in the
    /// history; its activation goes, so a file that comes back later must be activated again.
    pub fn remove_pipeline_definition(
        &self,
        project_id: &str,
        pipeline_id: &str,
        inspected_sha256: &str,
    ) -> Result<DefinitionChangeOutcome, Error> {
        validate_pipeline_id(pipeline_id).map_err(Error::Validation)?;
        let source = self.pipeline_source(project_id)?;
        let relative = definition_relative_path(pipeline_id);
        match source.storage {
            DefinitionStorage::Repository => {
                let current = crate::mediated_writes::current(&source.root, &relative)?;
                let actual = current.as_deref().map(|text| sha_of(text.as_bytes()));
                if actual.as_deref() != Some(inspected_sha256) {
                    return Ok(DefinitionChangeOutcome::Conflict {
                        actual_sha256: actual,
                    });
                }
                self.write_developer_file(project_id, &relative, current.as_deref(), None)?;
            }
            DefinitionStorage::App => {
                let removed = self.connection()?.execute(
                    "DELETE FROM pipeline_app_definitions
                      WHERE project_id=?1 AND pipeline_id=?2 AND content_sha256=?3",
                    params![project_id, pipeline_id, inspected_sha256],
                )?;
                if removed == 0 {
                    let actual = self
                        .connection()?
                        .query_row(
                            "SELECT content_sha256 FROM pipeline_app_definitions
                              WHERE project_id=?1 AND pipeline_id=?2",
                            params![project_id, pipeline_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    return Ok(DefinitionChangeOutcome::Conflict {
                        actual_sha256: actual,
                    });
                }
            }
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM pipeline_activations WHERE project_id=?1 AND pipeline_id=?2",
            params![project_id, pipeline_id],
        )?;
        tx.execute(
            "UPDATE pipeline_definitions
                SET state='removed', content_sha256=NULL, definition_json=NULL,
                    problems_json='[]', updated_at=?3
              WHERE project_id=?1 AND pipeline_id=?2",
            params![project_id, pipeline_id, self.clock.now().to_rfc3339()],
        )?;
        tx.commit()?;
        Ok(DefinitionChangeOutcome::Applied)
    }

    /// Gives the pipeline a personal label (`F28-Q40`): nothing changes in the repository, and
    /// the previous label stays searchable.
    pub fn rename_pipeline(
        &self,
        project_id: &str,
        pipeline_id: &str,
        label: &str,
    ) -> Result<(), Error> {
        let label = label.trim();
        if label.is_empty() || label.chars().count() > MAX_PIPELINE_LABEL_CHARS {
            return Err(Error::Validation(format!(
                "A pipeline label has 1 to {MAX_PIPELINE_LABEL_CHARS} characters."
            )));
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let known: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_definitions WHERE project_id=?1 AND pipeline_id=?2)",
            params![project_id, pipeline_id],
            |row| row.get(0),
        )?;
        if !known {
            return Err(Error::NotFound(format!(
                "Pipeline {pipeline_id} was not found."
            )));
        }
        let previous = label_in(&tx, project_id, pipeline_id)?;
        if previous.as_deref() == Some(label) {
            return Ok(());
        }
        tx.execute(
            "INSERT INTO pipeline_label_history(project_id, pipeline_id, label, previous_label, set_at)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![
                project_id,
                pipeline_id,
                label,
                previous,
                self.clock.now().to_rfc3339()
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Finds pipelines by their current or any earlier personal label, or by their written name.
    pub fn search_pipelines_by_label(
        &self,
        project_id: &str,
        query: &str,
    ) -> Result<Vec<PipelineLabelMatch>, Error> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let db = self.connection()?;
        let mut matches: Vec<PipelineLabelMatch> = Vec::new();
        let mut statement = db.prepare(
            "SELECT pipeline_id, label FROM pipeline_label_history
              WHERE project_id=?1 ORDER BY id DESC",
        )?;
        let rows = statement
            .query_map([project_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut current: std::collections::HashMap<String, String> = Default::default();
        for (pipeline_id, label) in &rows {
            current
                .entry(pipeline_id.clone())
                .or_insert_with(|| label.clone());
        }
        for (pipeline_id, label) in rows {
            if !label.to_lowercase().contains(&query)
                || matches.iter().any(|found| found.pipeline_id == pipeline_id)
            {
                continue;
            }
            let previous = current.get(&pipeline_id) != Some(&label);
            matches.push(PipelineLabelMatch {
                label: current.get(&pipeline_id).cloned().unwrap_or(label),
                pipeline_id,
                previous,
            });
        }
        let mut statement = db.prepare(
            "SELECT pipeline_id, name FROM pipeline_definitions
              WHERE project_id=?1 AND name IS NOT NULL",
        )?;
        let named = statement
            .query_map([project_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        for (pipeline_id, name) in named {
            if name.to_lowercase().contains(&query)
                && !matches.iter().any(|found| found.pipeline_id == pipeline_id)
            {
                matches.push(PipelineLabelMatch {
                    label: current.get(&pipeline_id).cloned().unwrap_or(name),
                    pipeline_id,
                    previous: false,
                });
            }
        }
        Ok(matches)
    }

    /// The definitions another branch holds, read through Git and never run (`N49`).
    pub fn branch_pipeline_definitions(
        &self,
        project_id: &str,
        branch: &str,
    ) -> Result<Vec<BranchDefinitionView>, Error> {
        if branch.is_empty()
            || branch.starts_with('-')
            || branch.contains("..")
            || branch
                .chars()
                .any(|c| c.is_control() || c == ':' || c == ' ')
        {
            return Err(Error::Validation("Invalid branch name.".into()));
        }
        let source = self.pipeline_source(project_id)?;
        let git = crate::sky_host::git_runner::CoreGitRunner::from_system_path()
            .map_err(|error| Error::Runtime(error.message))?;
        let run = |args: &[&str]| -> Result<Option<Vec<u8>>, Error> {
            let output =
                ikore_sky::git_branch::GitRunner::run(&git, &source.root, args, None, true)
                    .map_err(|error| Error::Runtime(error.message))?;
            Ok(output.success.then_some(output.stdout))
        };
        let tree = format!("{branch}:{PIPELINES_DIR}");
        let Some(listing) = run(&["ls-tree", "--name-only", "-z", &tree])? else {
            return Ok(Vec::new());
        };
        let mut views = Vec::new();
        for name in listing
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
        {
            let Ok(name) = std::str::from_utf8(name) else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".yaml") else {
                continue;
            };
            let relative_path = definition_relative_path(stem);
            let object = format!("{branch}:{relative_path}");
            let mut problems = Vec::new();
            let (mut sha, mut file) = (None, None);
            if let Err(message) = validate_pipeline_id(stem) {
                problems.push(problem("pipeline_file.id_invalid", message));
            } else {
                let size = run(&["cat-file", "-s", &object])?
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .and_then(|text| text.trim().parse::<usize>().ok())
                    .unwrap_or(usize::MAX);
                if size > MAX_PIPELINE_FILE_BYTES {
                    problems.push(problem(
                        "pipeline_file.raw_too_large",
                        format!(
                            "Pipeline file size exceeds the limit of {MAX_PIPELINE_FILE_BYTES} bytes."
                        ),
                    ));
                } else if let Some(bytes) = run(&["cat-file", "blob", &object])? {
                    sha = Some(sha_of(&bytes));
                    match parse_pipeline_file(&bytes) {
                        Ok(parsed) => file = Some(parsed.file),
                        Err(found) => problems = found,
                    }
                }
            }
            views.push(BranchDefinitionView {
                pipeline_id: stem.to_owned(),
                branch: branch.to_owned(),
                relative_path,
                content_sha256: sha,
                problems,
                file,
            });
        }
        Ok(views)
    }

    pub fn project_access_ceiling(&self, project_id: &str) -> Result<ProjectAccessCeiling, Error> {
        let db = self.connection()?;
        ceiling_in(&db, project_id)
    }

    /// Sets what any agent of the project may do at most (`N40`, `N22`).
    pub fn set_project_access_ceiling(
        &self,
        project_id: &str,
        ceiling: ProjectAccessCeiling,
    ) -> Result<(), Error> {
        self.connection()?.execute(
            "INSERT INTO project_access_ceilings(project_id, repository_edit, run_commands,
                 internet, external_mcp, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(project_id) DO UPDATE SET
                 repository_edit=excluded.repository_edit, run_commands=excluded.run_commands,
                 internet=excluded.internet, external_mcp=excluded.external_mcp,
                 updated_at=excluded.updated_at",
            params![
                project_id,
                ceiling.repository_edit,
                ceiling.run_commands,
                ceiling.internet,
                ceiling.external_mcp,
                self.clock.now().to_rfc3339()
            ],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
