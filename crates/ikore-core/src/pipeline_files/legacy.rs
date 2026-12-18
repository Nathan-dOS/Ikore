//! Explicit conversion of a database pipeline (Feature 25) into a repository file (`F28-Q41`).
//! A module of `persistence_service`.
//!
//! Database pipelines keep running as they are; nothing converts on its own. The developer sees
//! a sanitized preview first: the YAML that would be written, what each agent may reach, and
//! the steps that have no safe file form yet (gates, host tools, built-in roles, verdict steps),
//! which refuse the conversion. Converting records a durable intent holding a copy of the
//! database definition, writes the file without overwriting anything, activates exactly the
//! previewed revision and retires the database box in this project, so one source answers each
//! trigger. A crash between those steps is finished or undone on the next start, and the copy
//! brings the database box back on request.

use ikore_contracts::custom_pipeline::{
    CustomPipelineDefinitionV1, PipelineStep, PipelineTrigger, StepOutput,
};
use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{
    AgentBlockV1, AgentLinkV1, AgentPermissionsV1, LinkKind, PIPELINE_FILE_SCHEMA_VERSION,
    PipelineFileV1, PipelineInputPort, PortTrigger,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::custom_pipeline_store::resolved_for;
use super::pipeline_engine::{json, now_text};
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::orchestration::ContentSha256;
use crate::pipeline_files::parse_pipeline_file;
use crate::pipeline_files::registry::{
    DefinitionChangeOutcome, PipelineDefinitionView, definition_relative_path, validate_pipeline_id,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyExportPreview {
    pub legacy_pipeline_id: String,
    /// The stable id the file would take (`.ikore/pipelines/<id>.yaml`).
    pub pipeline_id: String,
    /// Exactly the bytes that would be written, secrets already redacted.
    pub yaml: String,
    pub yaml_sha256: String,
    /// What the converted pipeline may reach: models, Sky, trigger.
    pub reaches: Vec<String>,
    /// Steps with no safe file form yet; any of them refuses the conversion.
    pub unrepresentable: Vec<String>,
    /// Secrets the preview removed from the instructions.
    pub redactions: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "outcome")]
pub enum LegacyExportOutcome {
    Exported {
        definition: Box<PipelineDefinitionView>,
    },
    /// This project already converted it; nothing new was written.
    AlreadyExported {
        pipeline_id: String,
    },
    Refused {
        reasons: Vec<String>,
    },
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(56).collect();
    let out = out.trim_matches('-').to_owned();
    if out.is_empty() {
        "pipeline".to_owned()
    } else {
        out
    }
}

fn port_trigger(trigger: &PipelineTrigger) -> PortTrigger {
    match trigger {
        PipelineTrigger::Manual => PortTrigger::Manual,
        PipelineTrigger::DefaultEvent { event, stage } => PortTrigger::DefaultEvent {
            event: *event,
            stage: stage.clone(),
        },
        PipelineTrigger::DomainEvent { event, stage } => PortTrigger::DomainEvent {
            event: *event,
            stage: stage.clone(),
        },
    }
}

/// The file form of a database definition, or why it has none yet.
fn convert(
    name: &str,
    definition: &CustomPipelineDefinitionV1,
    trigger: &PipelineTrigger,
) -> (PipelineFileV1, Vec<String>, Vec<String>) {
    let mut agents = Vec::new();
    let mut unrepresentable = Vec::new();
    let mut reaches = Vec::new();
    for step in &definition.steps {
        match step {
            PipelineStep::Agent(agent) => {
                if agent.output == StepOutput::Verdict {
                    unrepresentable.push(format!(
                        "Step `{}` returns a verdict that stops the run on reject; files express that with the return loop of the next release.",
                        agent.id
                    ));
                }
                reaches.push(format!(
                    "Agent `{}` sends its prompt to {} {}.",
                    agent.id,
                    agent.agent.backend.as_deref().unwrap_or("the API route"),
                    agent.agent.model.as_deref().unwrap_or_default()
                ));
                if let Some(sky) = &agent.sky {
                    reaches.push(format!(
                        "Agent `{}` may search Sky: {}.",
                        agent.id,
                        serde_json::to_string(sky).unwrap_or_default()
                    ));
                }
                match AgentId::try_from(agent.id.clone()) {
                    Ok(id) => agents.push(AgentBlockV1 {
                        id,
                        display_name: Some(agent.label.clone()),
                        instructions: agent.instructions.clone(),
                        agent: agent.agent.clone(),
                        permissions: AgentPermissionsV1 {
                            sky: agent.sky.as_deref().cloned(),
                            ..AgentPermissionsV1::default()
                        },
                        limits: Default::default(),
                        loop_config: None,
                        fallback: Default::default(),
                        produces_summary: false,
                        allow_cli_subagents: false,
                        checkpoint: None,
                        calls: Vec::new(),
                    }),
                    Err(_) => unrepresentable.push(format!(
                        "Step id `{}` is not a valid agent id.",
                        agent.id
                    )),
                }
            }
            PipelineStep::Gate(gate) => unrepresentable.push(format!(
                "Gate `{}` waits for a human approval; files express that with checkpoints of the next release.",
                gate.id
            )),
            PipelineStep::HostTool(tool) => unrepresentable.push(format!(
                "Host step `{}` runs a Git action; files express that with app actions of a later release.",
                tool.id
            )),
            PipelineStep::Canonical(canonical) => unrepresentable.push(format!(
                "Step `{}` is a built-in role and stays with the app's own pipelines.",
                canonical.id
            )),
        }
    }
    let links = agents
        .windows(2)
        .map(|pair| AgentLinkV1 {
            from: pair[0].id.clone(),
            to: pair[1].id.clone(),
            kind: LinkKind::Forward,
            artifact: None,
        })
        .collect();
    reaches.push(format!(
        "Trigger: {}.",
        crate::custom_pipelines::trigger_label(trigger)
    ));
    let delivery = agents
        .first()
        .map(|agent| vec![agent.id.clone()])
        .unwrap_or_default();
    let file = PipelineFileV1 {
        schema_version: PIPELINE_FILE_SCHEMA_VERSION,
        name: name.to_owned(),
        description: None,
        retrigger: Default::default(),
        always_foreground: false,
        may_exceed_quota: false,
        silent: false,
        max_tokens_per_execution: None,
        artifact_types: Vec::new(),
        agents,
        links,
        input: PipelineInputPort {
            delivery,
            hidden_from: Vec::new(),
            trigger: port_trigger(trigger),
            inputs: Vec::new(),
        },
        output: None,
        actions: Vec::new(),
        max_hops: None,
    };
    (file, reaches, unrepresentable)
}

/// Name, adopted version, parent, adopted parent version and trigger override of a box.
type LegacyRow = (String, u32, Option<String>, Option<u32>, Option<String>);

struct LegacyBox {
    name: String,
    version: u32,
    definition: CustomPipelineDefinitionV1,
    trigger: PipelineTrigger,
}

fn legacy_box(db: &Connection, project_id: &str, legacy_id: &str) -> Result<LegacyBox, Error> {
    let row: Option<LegacyRow> = db
        .query_row(
            "SELECT p.name, a.adopted_version, p.parent_pipeline_id, a.adopted_parent_version,
                    a.trigger_override_json
               FROM custom_pipeline_activations a JOIN custom_pipelines p ON p.id=a.pipeline_id
              WHERE a.project_id=?1 AND a.pipeline_id=?2",
            params![project_id, legacy_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((name, version, parent, parent_version, trigger_override)) = row else {
        return Err(Error::NotFound(format!(
            "Pipeline {legacy_id} is not shown in this project."
        )));
    };
    let (definition, _) = resolved_for(
        db,
        legacy_id,
        version,
        parent.as_deref().zip(parent_version),
    )?;
    let trigger = match trigger_override.as_deref() {
        Some(text) => serde_json::from_str(text)
            .map_err(|error| Error::Runtime(format!("Trigger override unreadable: {error}")))?,
        None => definition.trigger.clone(),
    };
    Ok(LegacyBox {
        name,
        version,
        definition,
        trigger,
    })
}

/// The reason a converted box shows; it also marks a box this conversion retired.
fn converted_reason(pipeline_id: &str) -> String {
    format!("Converted to {}", definition_relative_path(pipeline_id))
}

impl PersistenceService {
    /// What converting a database pipeline would write and reach (`F28-Q41`). Nothing changes.
    pub fn preview_legacy_export(
        &self,
        project_id: &str,
        legacy_pipeline_id: &str,
    ) -> Result<LegacyExportPreview, Error> {
        let legacy = legacy_box(&*self.connection()?, project_id, legacy_pipeline_id)?;
        let (file, reaches, unrepresentable) =
            convert(&legacy.name, &legacy.definition, &legacy.trigger);
        let raw = serde_yaml::to_string(&file).map_err(|error| {
            Error::Runtime(format!("The pipeline could not be written: {error}"))
        })?;
        let redacted = crate::secret_redactor::redact_secrets(&raw)
            .map_err(|error| Error::Runtime(error.to_string()))?;
        let mut pipeline_id = slug(&legacy.name);
        let root: String = self.connection()?.query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [project_id],
            |row| row.get(0),
        )?;
        let base = pipeline_id.clone();
        for suffix in 2..100 {
            let taken = std::path::Path::new(&root)
                .join(definition_relative_path(&pipeline_id))
                .exists();
            if !taken && validate_pipeline_id(&pipeline_id).is_ok() {
                break;
            }
            pipeline_id = format!("{base}-{suffix}");
        }
        Ok(LegacyExportPreview {
            legacy_pipeline_id: legacy_pipeline_id.to_owned(),
            pipeline_id,
            yaml_sha256: ContentSha256::of(redacted.text.as_bytes())
                .as_str()
                .to_owned(),
            yaml: redacted.text,
            reaches,
            unrepresentable,
            redactions: usize::try_from(redacted.count).unwrap_or(usize::MAX),
        })
    }

    /// Converts after the developer saw `preview`: the file holds exactly the previewed bytes,
    /// its access is approved, and the database box stops answering triggers in this project.
    pub fn export_legacy_pipeline(
        &self,
        project_id: &str,
        preview: &LegacyExportPreview,
    ) -> Result<LegacyExportOutcome, Error> {
        let fresh = self.preview_legacy_export(project_id, &preview.legacy_pipeline_id)?;
        if let Some(existing) = self.legacy_export_state(project_id, &preview.legacy_pipeline_id)?
            && existing.1 == "switched"
        {
            return Ok(LegacyExportOutcome::AlreadyExported {
                pipeline_id: existing.0,
            });
        }
        if fresh.yaml_sha256 != preview.yaml_sha256 || fresh.pipeline_id != preview.pipeline_id {
            return Ok(LegacyExportOutcome::Refused {
                reasons: vec!["The pipeline changed since the preview; look at it again.".into()],
            });
        }
        if !fresh.unrepresentable.is_empty() {
            return Ok(LegacyExportOutcome::Refused {
                reasons: fresh.unrepresentable,
            });
        }
        if let Err(problems) = parse_pipeline_file(fresh.yaml.as_bytes()) {
            return Ok(LegacyExportOutcome::Refused {
                reasons: problems.iter().map(|problem| problem.display()).collect(),
            });
        }
        let legacy = legacy_box(
            &*self.connection()?,
            project_id,
            &preview.legacy_pipeline_id,
        )?;
        {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let now = now_text(self);
            // The durable intent, with the copy that brings the database box back.
            // The box's own state, given back if the switch is abandoned or undone.
            let (box_state, box_reason): (String, Option<String>) = tx.query_row(
                "SELECT state, needs_edit_reason FROM custom_pipeline_activations
                  WHERE project_id=?1 AND pipeline_id=?2",
                params![project_id, preview.legacy_pipeline_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            tx.execute(
                "INSERT INTO legacy_pipeline_exports(project_id, legacy_pipeline_id, pipeline_id,
                     legacy_version, legacy_definition_json, yaml_sha256, state, created_at, updated_at,
                     legacy_activation_state, legacy_needs_edit_reason)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'planned', ?7, ?7, ?8, ?9)
                 ON CONFLICT(project_id, legacy_pipeline_id) DO UPDATE SET
                     pipeline_id=excluded.pipeline_id, legacy_version=excluded.legacy_version,
                     legacy_definition_json=excluded.legacy_definition_json,
                     yaml_sha256=excluded.yaml_sha256, state='planned', updated_at=excluded.updated_at,
                     legacy_activation_state=excluded.legacy_activation_state,
                     legacy_needs_edit_reason=excluded.legacy_needs_edit_reason",
                params![
                    project_id,
                    preview.legacy_pipeline_id,
                    fresh.pipeline_id,
                    legacy.version,
                    json(&legacy.definition)?,
                    fresh.yaml_sha256,
                    now,
                    box_state,
                    box_reason
                ],
            )?;
            tx.commit()?;
        }
        // A new file only: never over a file the developer may have written.
        if let Err(error) = self.write_developer_file(
            project_id,
            &definition_relative_path(&fresh.pipeline_id),
            None,
            Some(&fresh.yaml),
        ) {
            self.set_export_state(project_id, &preview.legacy_pipeline_id, "abandoned")?;
            return Ok(LegacyExportOutcome::Refused {
                reasons: vec![format!("The file could not be written: {error}")],
            });
        }
        self.finish_legacy_export(project_id, &preview.legacy_pipeline_id)
    }

    fn legacy_export_state(
        &self,
        project_id: &str,
        legacy_id: &str,
    ) -> Result<Option<(String, String, String)>, Error> {
        Ok(self
            .connection()?
            .query_row(
                "SELECT pipeline_id, state, yaml_sha256 FROM legacy_pipeline_exports
                  WHERE project_id=?1 AND legacy_pipeline_id=?2",
                params![project_id, legacy_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?)
    }

    /// Gives the box its own state back, if the conversion had retired it, and records the
    /// conversion as abandoned.
    fn abandon_legacy_export(
        &self,
        project_id: &str,
        legacy_id: &str,
        pipeline_id: &str,
    ) -> Result<(), Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        tx.execute(
            "UPDATE custom_pipeline_activations
                SET state=(SELECT legacy_activation_state FROM legacy_pipeline_exports
                            WHERE project_id=?1 AND legacy_pipeline_id=?2),
                    needs_edit_reason=(SELECT legacy_needs_edit_reason FROM legacy_pipeline_exports
                            WHERE project_id=?1 AND legacy_pipeline_id=?2),
                    updated_at=?4
              WHERE project_id=?1 AND pipeline_id=?2 AND needs_edit_reason=?3",
            params![project_id, legacy_id, converted_reason(pipeline_id), now],
        )?;
        tx.execute(
            "UPDATE legacy_pipeline_exports SET state='abandoned', updated_at=?3
              WHERE project_id=?1 AND legacy_pipeline_id=?2",
            params![project_id, legacy_id, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn set_export_state(
        &self,
        project_id: &str,
        legacy_id: &str,
        state: &str,
    ) -> Result<(), Error> {
        self.connection()?.execute(
            "UPDATE legacy_pipeline_exports SET state=?3, updated_at=?4
              WHERE project_id=?1 AND legacy_pipeline_id=?2",
            params![project_id, legacy_id, state, now_text(self)],
        )?;
        Ok(())
    }

    /// The switch after the file is on disk: retire the database box first, then activate
    /// exactly the planned revision. Between the two, no source answers a trigger; never both.
    /// If the activation is refused, the box gets its own state back.
    fn finish_legacy_export(
        &self,
        project_id: &str,
        legacy_id: &str,
    ) -> Result<LegacyExportOutcome, Error> {
        let Some((pipeline_id, _, sha)) = self.legacy_export_state(project_id, legacy_id)? else {
            return Err(Error::NotFound("No conversion is recorded.".into()));
        };
        {
            let db = self.connection()?;
            db.execute(
                "UPDATE custom_pipeline_activations
                    SET state='needs_edit', needs_edit_reason=?3, updated_at=?4
                  WHERE project_id=?1 AND pipeline_id=?2",
                params![
                    project_id,
                    legacy_id,
                    converted_reason(&pipeline_id),
                    now_text(self)
                ],
            )?;
        }
        match self.activate_pipeline(project_id, &pipeline_id, &sha)? {
            DefinitionChangeOutcome::Applied => {}
            DefinitionChangeOutcome::Conflict { .. } | DefinitionChangeOutcome::Refused { .. } => {
                // The file is not what was planned: the developer's bytes win; the box answers
                // again as it did before.
                self.abandon_legacy_export(project_id, legacy_id, &pipeline_id)?;
                return Ok(LegacyExportOutcome::Refused {
                    reasons: vec![format!(
                        "`{}` no longer holds the previewed revision; the database pipeline keeps running.",
                        definition_relative_path(&pipeline_id)
                    )],
                });
            }
        }
        self.set_export_state(project_id, legacy_id, "switched")?;
        let definition = self
            .pipeline_definition(project_id, &pipeline_id)?
            .ok_or_else(|| Error::Runtime("The converted definition vanished.".into()))?;
        Ok(LegacyExportOutcome::Exported {
            definition: Box::new(definition),
        })
    }

    /// Finishes or undoes conversions a closed app left half done.
    pub(crate) fn reconcile_legacy_exports(&self) -> Result<(), Error> {
        let planned: Vec<(String, String)> = self
            .connection()?
            .prepare("SELECT project_id, legacy_pipeline_id FROM legacy_pipeline_exports WHERE state='planned'")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (project_id, legacy_id) in planned {
            let Some((pipeline_id, _, sha)) = self.legacy_export_state(&project_id, &legacy_id)?
            else {
                continue;
            };
            let on_disk = self
                .pipeline_definition(&project_id, &pipeline_id)?
                .and_then(|view| view.content_sha256);
            if on_disk.as_deref() == Some(sha.as_str()) {
                self.finish_legacy_export(&project_id, &legacy_id)?;
            } else {
                // The file never landed, or someone else's file is there: keep the database box.
                self.abandon_legacy_export(&project_id, &legacy_id, &pipeline_id)?;
            }
        }
        Ok(())
    }

    /// Brings the database box back from the conversion's copy and stops the file's automatic
    /// starts, so again one source answers each trigger.
    pub fn restore_legacy_pipeline(&self, project_id: &str, legacy_id: &str) -> Result<(), Error> {
        let Some((pipeline_id, state, _)) = self.legacy_export_state(project_id, legacy_id)? else {
            return Err(Error::NotFound("No conversion is recorded.".into()));
        };
        if state != "switched" {
            return Err(Error::Validation(
                "Only a finished conversion can be undone.".into(),
            ));
        }
        // The box comes back as it was: the version it had adopted, in its own state. A box
        // removed or archived since cannot answer again; the file stays active then.
        let usable: bool = self.connection()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM custom_pipeline_activations a
                JOIN custom_pipelines p ON p.id=a.pipeline_id
                JOIN legacy_pipeline_exports x
                  ON x.project_id=a.project_id AND x.legacy_pipeline_id=a.pipeline_id
                JOIN custom_pipeline_versions v
                  ON v.pipeline_id=a.pipeline_id AND v.version=x.legacy_version
               WHERE a.project_id=?1 AND a.pipeline_id=?2 AND p.archived=0)",
            params![project_id, legacy_id],
            |row| row.get(0),
        )?;
        if !usable {
            return Err(Error::Validation(
                "The database pipeline was removed or archived since the conversion; the file stays active.".into(),
            ));
        }
        self.disable_pipeline(project_id, &pipeline_id)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        tx.execute(
            "UPDATE custom_pipeline_activations
                SET state=(SELECT legacy_activation_state FROM legacy_pipeline_exports
                            WHERE project_id=?1 AND legacy_pipeline_id=?2),
                    needs_edit_reason=(SELECT legacy_needs_edit_reason FROM legacy_pipeline_exports
                            WHERE project_id=?1 AND legacy_pipeline_id=?2),
                    adopted_version=(SELECT legacy_version FROM legacy_pipeline_exports
                            WHERE project_id=?1 AND legacy_pipeline_id=?2),
                    updated_at=?3
              WHERE project_id=?1 AND pipeline_id=?2",
            params![project_id, legacy_id, now],
        )?;
        tx.execute(
            "UPDATE legacy_pipeline_exports SET state='restored', updated_at=?3
              WHERE project_id=?1 AND legacy_pipeline_id=?2",
            params![project_id, legacy_id, now],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "legacy_tests.rs"]
mod tests;
