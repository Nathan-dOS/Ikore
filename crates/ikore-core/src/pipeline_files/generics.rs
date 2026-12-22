//! Generic agents of the app (`N12`, `N32`, `N40`, `N68`, `N77`). A module of
//! `persistence_service`.
//!
//! A generic agent belongs to the app and serves every project. Adding it to a pipeline writes
//! its block into the pipeline file, reduced to the project's ceiling with a warning (`N40`),
//! and links the block to it. Editing the generic lists the pipelines it reaches before saving
//! and then rewrites only the blocks that are still what it wrote: a block edited in its
//! pipeline became that pipeline's own agent (`N12`, `N68`). A rewrite that widens access waits
//! for the developer's confirmation like any external change (`F28-Q47`). An agent whose model
//! the project does not allow is kept, but never starts until a permitted model is chosen; the
//! app suggests one (`N77`).

use ikore_contracts::pipeline_file::{
    AgentBlockV1, PipelineFileV1, PipelineInputPort, PortTrigger,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::pipeline_engine::{apply_ceiling, json, now_text};
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::pipeline_files::execution::agent_version;
use crate::pipeline_files::registry::{
    DefinitionStorage, PipelineDefinitionView, SavePipelineDefinitionOutcome,
    SavePipelineDefinitionRequest, definition_relative_path,
};
use crate::pipeline_files::{PipelineFileProblem, parse_pipeline_file};
use crate::terminals::CliBackend;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenericAgentView {
    pub id: String,
    pub label: String,
    pub version: u32,
    pub block: AgentBlockV1,
    pub updated_at: String,
}

/// A pipeline block made from a generic agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenericUse {
    pub project_id: String,
    pub pipeline_id: String,
    pub agent_id: String,
    /// False once the block was edited in its pipeline: it no longer follows the generic.
    pub linked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum GenericAgentSaved {
    Saved {
        generic: Box<GenericAgentView>,
        /// Pipelines whose block was rewritten.
        updated: Vec<GenericUse>,
        /// Pipelines that kept their own version.
        kept: Vec<GenericUse>,
    },
    Invalid {
        problems: Vec<PipelineFileProblem>,
    },
    /// Someone saved the generic meanwhile.
    Conflict {
        actual_version: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddGenericRequest {
    pub project_id: String,
    pub pipeline_id: String,
    pub generic_id: String,
    /// The id the block takes in this pipeline.
    pub agent_id: String,
    /// The revision of the pipeline the canvas shows.
    pub expected_sha256: Option<String>,
    /// The developer accepted that the file is written again in the app's layout, losing its
    /// comments and own formatting. Without it such a file is not rewritten.
    #[serde(default)]
    pub allow_reformat: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum AddGenericOutcome {
    Added {
        definition: Box<PipelineDefinitionView>,
        /// What the project's ceiling removed (`N40`).
        reduced: Vec<String>,
        /// Set when the project does not allow the agent's model (`N77`).
        model: ModelGate,
    },
    Invalid {
        problems: Vec<PipelineFileProblem>,
    },
    Conflict {
        actual_sha256: Option<String>,
    },
    /// Adding the block would rewrite the file in the app's layout and lose its comments or
    /// formatting: nothing was written; `yaml` is the text that would be saved.
    WouldReformat {
        yaml: String,
    },
}

/// Whether an agent's model may run in a project (`N38`, `N77`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "verdict")]
pub enum ModelGate {
    Allowed,
    /// The developer chose this permitted model here instead of the written one.
    Chosen {
        backend: String,
        model: String,
    },
    /// Waits for a choice; `suggested` is the first permitted model of the same CLI, or the
    /// first permitted one.
    NeedsChoice {
        backend: Option<String>,
        model: Option<String>,
        suggested: Option<(String, String)>,
    },
}

fn invalid_block(block: &AgentBlockV1) -> Vec<PipelineFileProblem> {
    let wrapper = PipelineFileV1 {
        schema_version: ikore_contracts::pipeline_file::PIPELINE_FILE_SCHEMA_VERSION,
        name: "Generic".into(),
        description: None,
        retrigger: Default::default(),
        always_foreground: false,
        may_exceed_quota: false,
        silent: false,
        max_tokens_per_execution: None,
        artifact_types: Vec::new(),
        agents: vec![block.clone()],
        links: Vec::new(),
        input: PipelineInputPort {
            delivery: vec![block.id.clone()],
            hidden_from: Vec::new(),
            trigger: PortTrigger::Manual,
            inputs: Vec::new(),
        },
        output: None,
        actions: Vec::new(),
        max_hops: None,
    };
    wrapper
        .validate()
        .into_iter()
        .map(|violation| PipelineFileProblem {
            code: violation.code,
            path: violation.path.replacen("agents[0]", "agent", 1),
            line: None,
            column: None,
            message: violation.message,
        })
        .collect()
}

fn generic_in(db: &Connection, id: &str) -> Result<Option<GenericAgentView>, Error> {
    let row = db
        .query_row(
            "SELECT label, version, block_json, updated_at FROM generic_agents WHERE id=?1",
            [id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((label, version, block, updated_at)) = row else {
        return Ok(None);
    };
    Ok(Some(GenericAgentView {
        id: id.to_owned(),
        label,
        version,
        block: serde_json::from_str(&block)
            .map_err(|error| Error::Runtime(format!("Generic agent unreadable: {error}")))?,
        updated_at,
    }))
}

/// The model gate of one agent in one project.
pub(crate) fn model_gate_in(
    db: &Connection,
    project_id: &str,
    pipeline_id: &str,
    block: &AgentBlockV1,
) -> Result<ModelGate, Error> {
    let allowed: Vec<(String, String)> = db
        .prepare("SELECT backend, model FROM project_allowed_models WHERE project_id=?1 ORDER BY backend, model")?
        .query_map([project_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let backend = block.agent.backend.clone();
    let model = block.agent.model.clone();
    let permitted = |backend: &str, model: &str| {
        allowed
            .iter()
            .any(|(b, m)| b.eq_ignore_ascii_case(backend) && m == model)
    };
    if allowed.is_empty()
        || block.agent.transport == ikore_contracts::custom_pipeline::StepTransport::Api
        || backend
            .as_deref()
            .zip(model.as_deref())
            .is_some_and(|(backend, model)| permitted(backend, model))
    {
        return Ok(ModelGate::Allowed);
    }
    let choice: Option<(String, String)> = db
        .query_row(
            "SELECT backend, model FROM pipeline_agent_model_choices
              WHERE project_id=?1 AND pipeline_id=?2 AND agent_id=?3",
            params![project_id, pipeline_id, block.id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((backend, model)) = choice
        && permitted(&backend, &model)
    {
        return Ok(ModelGate::Chosen { backend, model });
    }
    let suggested = allowed
        .iter()
        .find(|(b, _)| {
            backend
                .as_deref()
                .is_some_and(|wanted| b.eq_ignore_ascii_case(wanted))
        })
        .or_else(|| allowed.first())
        .cloned();
    Ok(ModelGate::NeedsChoice {
        backend,
        model,
        suggested,
    })
}

fn yaml_of(file: &PipelineFileV1) -> Result<String, Error> {
    serde_yaml::to_string(file)
        .map_err(|error| Error::Runtime(format!("The pipeline could not be written: {error}")))
}

/// True when writing the definition again in the app's layout keeps its text: the file holds
/// no comment, formatting or key order of its own that a rewrite would drop.
fn rewrite_keeps_text(current: &str) -> bool {
    crate::pipeline_files::parse_pipeline_file(current.as_bytes())
        .ok()
        .and_then(|parsed| yaml_of(&parsed.file).ok())
        .is_some_and(|canonical| canonical == current)
}

impl PersistenceService {
    pub fn generic_agents(&self) -> Result<Vec<GenericAgentView>, Error> {
        let db = self.connection()?;
        let ids: Vec<String> = db
            .prepare("SELECT id FROM generic_agents ORDER BY label, id")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut views = Vec::new();
        for id in ids {
            if let Some(view) = generic_in(&db, &id)? {
                views.push(view);
            }
        }
        Ok(views)
    }

    /// Marks an agent as generic: it now belongs to the app (`N12`, `N32`).
    pub fn create_generic_agent(
        &self,
        label: &str,
        block: AgentBlockV1,
    ) -> Result<Result<GenericAgentView, Vec<PipelineFileProblem>>, Error> {
        let label = label.trim();
        if label.is_empty()
            || label.chars().count() > crate::pipeline_files::registry::MAX_PIPELINE_LABEL_CHARS
        {
            return Err(Error::Validation(
                "A generic agent needs a short label.".into(),
            ));
        }
        let problems = invalid_block(&block);
        if !problems.is_empty() {
            return Ok(Err(problems));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_text(self);
        let db = self.connection()?;
        db.execute(
            "INSERT INTO generic_agents(id, label, version, block_json, created_at, updated_at)
             VALUES(?1, ?2, 1, ?3, ?4, ?4)",
            params![id, label, json(&block)?, now],
        )?;
        Ok(Ok(generic_in(&db, &id)?.ok_or_else(|| {
            Error::Runtime("Generic agent lost.".into())
        })?))
    }

    /// The pipelines an edit of the generic would reach, shown before saving (`N68`). A block
    /// edited in its pipeline is listed as not linked: it keeps its own version.
    pub fn generic_agent_uses(&self, generic_id: &str) -> Result<Vec<GenericUse>, Error> {
        let links: Vec<(String, String, String, String)> = self
            .connection()?
            .prepare(
                "SELECT project_id, pipeline_id, agent_id, block_sha256 FROM generic_agent_links
                  WHERE generic_id=?1 ORDER BY project_id, pipeline_id, agent_id",
            )?
            .query_map([generic_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut uses = Vec::new();
        for (project_id, pipeline_id, agent_id, sha) in links {
            let block = self
                .pipeline_definition(&project_id, &pipeline_id)?
                .and_then(|view| view.file)
                .and_then(|file| {
                    file.agents
                        .into_iter()
                        .find(|agent| agent.id.as_str() == agent_id)
                });
            let linked = block.is_some_and(|block| agent_version(&block) == sha);
            uses.push(GenericUse {
                project_id,
                pipeline_id,
                agent_id,
                linked,
            });
        }
        Ok(uses)
    }

    /// Adds a generic agent to a pipeline as a block linked to it, reduced to the project's
    /// ceiling (`N40`). The model gate tells the caller whether a model must be chosen (`N77`).
    pub fn add_generic_agent_to_pipeline(
        &self,
        request: AddGenericRequest,
    ) -> Result<AddGenericOutcome, Error> {
        let generic = generic_in(&*self.connection()?, &request.generic_id)?
            .ok_or_else(|| Error::NotFound("Generic agent not found.".into()))?;
        let view = self
            .pipeline_definition(&request.project_id, &request.pipeline_id)?
            .ok_or_else(|| Error::NotFound("Pipeline not found.".into()))?;
        if view.content_sha256 != request.expected_sha256 {
            return Ok(AddGenericOutcome::Conflict {
                actual_sha256: view.content_sha256,
            });
        }
        let mut file = view
            .file
            .ok_or_else(|| Error::Validation("An invalid pipeline cannot take agents.".into()))?;
        let mut block = generic.block.clone();
        block.id = ikore_contracts::identity::AgentId::try_from(request.agent_id.clone())
            .map_err(|error| Error::Validation(error.to_string()))?;
        let ceiling = self.project_access_ceiling(&request.project_id)?;
        let (permissions, reduced) = apply_ceiling(&block.permissions, ceiling);
        block.permissions = permissions;
        file.agents.push(block.clone());
        let yaml = yaml_of(&file)?;
        if !request.allow_reformat
            && let Some(current) =
                self.definition_text(&request.project_id, &request.pipeline_id, view.storage)?
            && !rewrite_keeps_text(&current)
        {
            return Ok(AddGenericOutcome::WouldReformat { yaml });
        }
        let saved = self.save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: request.project_id.clone(),
            pipeline_id: request.pipeline_id.clone(),
            yaml,
            expected_sha256: request.expected_sha256.clone(),
        })?;
        let definition = match saved {
            SavePipelineDefinitionOutcome::Saved { definition } => definition,
            SavePipelineDefinitionOutcome::Invalid { problems } => {
                return Ok(AddGenericOutcome::Invalid { problems });
            }
            SavePipelineDefinitionOutcome::Conflict { actual_sha256 } => {
                return Ok(AddGenericOutcome::Conflict { actual_sha256 });
            }
        };
        let db = self.connection()?;
        db.execute(
            "INSERT INTO generic_agent_links(project_id, pipeline_id, agent_id, generic_id,
                 linked_version, block_sha256, linked_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(project_id, pipeline_id, agent_id) DO UPDATE SET
                 generic_id=excluded.generic_id, linked_version=excluded.linked_version,
                 block_sha256=excluded.block_sha256, linked_at=excluded.linked_at",
            params![
                request.project_id,
                request.pipeline_id,
                request.agent_id,
                generic.id,
                generic.version,
                agent_version(&block),
                now_text(self)
            ],
        )?;
        let model = model_gate_in(&db, &request.project_id, &request.pipeline_id, &block)?;
        Ok(AddGenericOutcome::Added {
            definition,
            reduced,
            model,
        })
    }

    /// Saves an edit of a generic agent and rewrites the blocks still linked to it (`N68`).
    /// A rewrite that widens a pipeline's access suspends that pipeline until the developer
    /// confirms it there (`F28-Q47`).
    pub fn update_generic_agent(
        &self,
        generic_id: &str,
        expected_version: u32,
        block: AgentBlockV1,
    ) -> Result<GenericAgentSaved, Error> {
        let problems = invalid_block(&block);
        if !problems.is_empty() {
            return Ok(GenericAgentSaved::Invalid { problems });
        }
        let uses = self.generic_agent_uses(generic_id)?;
        let version = {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let current = generic_in(&tx, generic_id)?
                .ok_or_else(|| Error::NotFound("Generic agent not found.".into()))?;
            if current.version != expected_version {
                return Ok(GenericAgentSaved::Conflict {
                    actual_version: current.version,
                });
            }
            tx.execute(
                "UPDATE generic_agents SET block_json=?2, version=version+1, updated_at=?3 WHERE id=?1",
                params![generic_id, json(&block)?, now_text(self)],
            )?;
            tx.commit()?;
            expected_version + 1
        };
        let (mut updated, mut kept) = (Vec::new(), Vec::new());
        for usage in uses {
            if !usage.linked {
                // Edited in its pipeline: it is that pipeline's agent now (`N12`).
                self.connection()?.execute(
                    "DELETE FROM generic_agent_links WHERE project_id=?1 AND pipeline_id=?2 AND agent_id=?3",
                    params![usage.project_id, usage.pipeline_id, usage.agent_id],
                )?;
                kept.push(usage);
                continue;
            }
            match self.rewrite_linked_block(&usage, &block, version)? {
                true => updated.push(usage),
                false => kept.push(GenericUse {
                    linked: false,
                    ..usage
                }),
            }
        }
        let generic = generic_in(&*self.connection()?, generic_id)?
            .ok_or_else(|| Error::Runtime("Generic agent lost.".into()))?;
        Ok(GenericAgentSaved::Saved {
            generic: Box::new(generic),
            updated,
            kept,
        })
    }

    /// The definition's text as its source holds it now.
    fn definition_text(
        &self,
        project_id: &str,
        pipeline_id: &str,
        storage: DefinitionStorage,
    ) -> Result<Option<String>, Error> {
        let db = self.connection()?;
        match storage {
            DefinitionStorage::Repository => {
                let root: String = db.query_row(
                    "SELECT workspace_path FROM projects WHERE id=?1",
                    [project_id],
                    |row| row.get(0),
                )?;
                drop(db);
                crate::mediated_writes::current(
                    std::path::Path::new(&root),
                    &definition_relative_path(pipeline_id),
                )
                .map_err(|error| Error::Runtime(error.to_string()))
            }
            DefinitionStorage::App => Ok(db
                .query_row(
                    "SELECT yaml_text FROM pipeline_app_definitions
                      WHERE project_id=?1 AND pipeline_id=?2",
                    params![project_id, pipeline_id],
                    |row| row.get(0),
                )
                .optional()?),
        }
    }

    /// Writes the generic's new block into one pipeline, without approving its access.
    fn rewrite_linked_block(
        &self,
        usage: &GenericUse,
        block: &AgentBlockV1,
        version: u32,
    ) -> Result<bool, Error> {
        let Some(view) = self.pipeline_definition(&usage.project_id, &usage.pipeline_id)? else {
            return Ok(false);
        };
        let (Some(mut file), Some(sha)) = (view.file, view.content_sha256) else {
            return Ok(false);
        };
        let Some(slot) = file
            .agents
            .iter_mut()
            .find(|agent| agent.id.as_str() == usage.agent_id)
        else {
            return Ok(false);
        };
        let mut next = block.clone();
        next.id = slot.id.clone();
        let (permissions, _) = apply_ceiling(
            &next.permissions,
            self.project_access_ceiling(&usage.project_id)?,
        );
        next.permissions = permissions;
        *slot = next.clone();
        let yaml = yaml_of(&file)?;
        if parse_pipeline_file(yaml.as_bytes()).is_err() {
            return Ok(false);
        }
        // An automatic update never drops the developer's comments or formatting: such a
        // pipeline keeps its block and is listed as kept.
        if !self
            .definition_text(&usage.project_id, &usage.pipeline_id, view.storage)?
            .is_some_and(|current| rewrite_keeps_text(&current))
        {
            return Ok(false);
        }
        let relative = definition_relative_path(&usage.pipeline_id);
        match view.storage {
            DefinitionStorage::Repository => {
                let root: String = self.connection()?.query_row(
                    "SELECT workspace_path FROM projects WHERE id=?1",
                    [&usage.project_id],
                    |row| row.get(0),
                )?;
                let current =
                    crate::mediated_writes::current(std::path::Path::new(&root), &relative)?;
                if current.as_deref().map(|text| {
                    crate::orchestration::ContentSha256::of(text.as_bytes())
                        .as_str()
                        .to_owned()
                }) != Some(sha)
                {
                    return Ok(false);
                }
                self.write_developer_file(
                    &usage.project_id,
                    &relative,
                    current.as_deref(),
                    Some(&yaml),
                )?;
            }
            DefinitionStorage::App => {
                let changed = self.connection()?.execute(
                    "UPDATE pipeline_app_definitions SET yaml_text=?3, content_sha256=?4, updated_at=?5
                      WHERE project_id=?1 AND pipeline_id=?2 AND content_sha256=?6",
                    params![
                        usage.project_id,
                        usage.pipeline_id,
                        yaml,
                        crate::orchestration::ContentSha256::of(yaml.as_bytes()).as_str(),
                        now_text(self),
                        sha
                    ],
                )?;
                if changed == 0 {
                    return Ok(false);
                }
            }
        }
        // Read back: the registry judges the new access against the approved one.
        self.pipeline_definition(&usage.project_id, &usage.pipeline_id)?;
        self.connection()?.execute(
            "UPDATE generic_agent_links SET linked_version=?4, block_sha256=?5, linked_at=?6
              WHERE project_id=?1 AND pipeline_id=?2 AND agent_id=?3",
            params![
                usage.project_id,
                usage.pipeline_id,
                usage.agent_id,
                version,
                agent_version(&next),
                now_text(self)
            ],
        )?;
        Ok(true)
    }

    /// Whether an agent's model may run here, with the suggestion when it may not (`N77`).
    pub fn agent_model_gate(
        &self,
        project_id: &str,
        pipeline_id: &str,
        block: &AgentBlockV1,
    ) -> Result<ModelGate, Error> {
        model_gate_in(&*self.connection()?, project_id, pipeline_id, block)
    }

    /// The developer picks a permitted model for an agent written with another one (`N77`).
    /// The choice stays in the app; the pipeline file keeps its model.
    pub fn choose_agent_model(
        &self,
        project_id: &str,
        pipeline_id: &str,
        agent_id: &str,
        backend: &str,
        model: &str,
    ) -> Result<(), Error> {
        let backend = CliBackend::parse(backend)
            .ok_or_else(|| Error::Validation(format!("`{backend}` is not a known CLI.")))?;
        let permitted = self
            .list_project_allowed_models(project_id)?
            .iter()
            .any(|(b, m)| *b == backend && m == model);
        if !permitted {
            return Err(Error::Validation(format!(
                "`{model}` is not allowed in this project."
            )));
        }
        self.connection()?.execute(
            "INSERT INTO pipeline_agent_model_choices(project_id, pipeline_id, agent_id, backend, model, chosen_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(project_id, pipeline_id, agent_id) DO UPDATE SET
                 backend=excluded.backend, model=excluded.model, chosen_at=excluded.chosen_at",
            params![project_id, pipeline_id, agent_id, backend.as_str(), model, now_text(self)],
        )?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(())
    }
}

#[cfg(test)]
#[path = "generics_tests.rs"]
mod tests;
