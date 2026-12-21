//! Editing an agent while its pipeline runs, and running it again (`N8`, `N9`, `N65`, `N66`).
//! A module of `persistence_service`, beside the graph engine.
//!
//! - An agent that has not run yet (`N8`): while the developer edits it, it does not start even
//!   when the agents before it deliver; saving makes this execution run the edited version,
//!   cancelling runs the original.
//! - An agent that is running or already ran (`N9`): the current execution never changes and is
//!   never paused by the edit; the edit is kept for a re-run, and the caller offers "Pause" and
//!   "Re-run".
//! - Links, inputs and new agents are structure: they reach the next execution only (`N66`),
//!   so an edit may change one agent block and nothing else.
//! - A re-run (`N65`) is a new execution linked to the old one. From an agent, it runs that
//!   agent and everything after it again and reuses the earlier outputs of the others with the
//!   version that produced them; the whole re-run starts every agent again.

use std::collections::{BTreeSet, HashMap};

use ikore_contracts::pipeline_file::{AgentBlockV1, PipelineFileV1};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::pipeline_engine::{execution_status, json, latest_nodes, now_text};
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::pipeline_files::PipelineFileProblem;
use crate::pipeline_files::execution::{ExecutionStatus, NodeStatus, agent_version};
use crate::pipeline_files::graph::{PipelineGraph, validate_graph};

/// What opening an agent for editing means for the running execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum NodeEditStart {
    /// The agent has not run: this execution waits for the edit and then uses it (`N8`).
    ThisExecution,
    /// The agent runs or ran: the edit only reaches a re-run (`N9`). `running` tells the caller
    /// to offer pausing.
    OnlyOnRerun { running: bool },
    /// Another edit of this agent is open, or the execution is over.
    Refused { reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum NodeEditSaved {
    /// The edited version is what this execution runs.
    ThisExecution { agent_version: String },
    /// Kept for a re-run; this execution is unchanged.
    OnlyOnRerun { agent_version: String },
    /// The edit would break the pipeline; nothing changed.
    Invalid { problems: Vec<PipelineFileProblem> },
}

fn open_edit(
    db: &Connection,
    execution_id: &str,
    agent_id: &str,
) -> Result<Option<(i64, String)>, Error> {
    Ok(db
        .query_row(
            "SELECT id, applies_to FROM pipeline_node_edits
              WHERE execution_id=?1 AND agent_id=?2 AND state='editing'",
            params![execution_id, agent_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

fn definition_of(db: &Connection, execution_id: &str) -> Result<PipelineFileV1, Error> {
    let text: String = db.query_row(
        "SELECT definition_json FROM pipeline_executions WHERE id=?1",
        [execution_id],
        |row| row.get(0),
    )?;
    serde_json::from_str(&text)
        .map_err(|error| Error::Runtime(format!("Stored definition unreadable: {error}")))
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

/// The definition with one agent replaced, checked like a saved file. Structure never changes.
fn with_edited_agent(
    file: &PipelineFileV1,
    block: &AgentBlockV1,
) -> Result<PipelineFileV1, Vec<PipelineFileProblem>> {
    let Some(index) = file.agents.iter().position(|agent| agent.id == block.id) else {
        return Err(vec![problem(
            "pipeline_file.edit_unknown_agent",
            format!(
                "`{}` is not an agent of this execution; new agents reach the next execution.",
                block.id
            ),
        )]);
    };
    let mut edited = file.clone();
    edited.agents[index] = block.clone();
    let mut problems: Vec<PipelineFileProblem> = edited
        .validate()
        .into_iter()
        .chain(validate_graph(&edited))
        .map(|violation| PipelineFileProblem {
            code: violation.code,
            path: violation.path,
            line: None,
            column: None,
            message: violation.message,
        })
        .collect();
    problems.dedup();
    if problems.is_empty() {
        Ok(edited)
    } else {
        Err(problems)
    }
}

/// Project, pipeline, storage, path, branch, revision, origin, input and trigger payload of
/// the execution a re-run copies.
type ExecutionSource = (
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
);

impl PersistenceService {
    /// The developer opens an agent of a live execution for editing.
    pub fn begin_node_edit(
        &self,
        execution_id: &str,
        agent_id: &str,
    ) -> Result<NodeEditStart, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if super::pipeline_calls::consultation_recipient(&tx, execution_id)?.is_some() {
            return Ok(NodeEditStart::Refused {
                reason: "Edit the original pipeline to change a consultation.".into(),
            });
        }
        let status = execution_status(&tx, execution_id)?;
        if !(status.is_active() || status == ExecutionStatus::Interrupted) {
            return Ok(NodeEditStart::Refused {
                reason: "The execution is over; edit the pipeline and run it again.".into(),
            });
        }
        if open_edit(&tx, execution_id, agent_id)?.is_some() {
            return Ok(NodeEditStart::Refused {
                reason: "This agent is already being edited.".into(),
            });
        }
        let nodes = latest_nodes(&tx, execution_id)?;
        let Some(node) = nodes.get(agent_id) else {
            return Ok(NodeEditStart::Refused {
                reason: format!("`{agent_id}` is not an agent of this execution."),
            });
        };
        let (applies_to, start) = match node.status {
            NodeStatus::Waiting => ("this_execution", NodeEditStart::ThisExecution),
            NodeStatus::Running => ("rerun", NodeEditStart::OnlyOnRerun { running: true }),
            _ => ("rerun", NodeEditStart::OnlyOnRerun { running: false }),
        };
        tx.execute(
            "INSERT INTO pipeline_node_edits(execution_id, agent_id, state, applies_to, started_at)
             VALUES(?1, ?2, 'editing', ?3, ?4)",
            params![execution_id, agent_id, applies_to, now_text(self)],
        )?;
        tx.commit()?;
        Ok(start)
    }

    /// Saves the open edit. An agent still waiting runs the edited version in this execution;
    /// otherwise the edit waits for a re-run (`N8`, `N9`).
    pub fn save_node_edit(
        &self,
        execution_id: &str,
        block: AgentBlockV1,
    ) -> Result<NodeEditSaved, Error> {
        let agent_id = block.id.as_str().to_owned();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some((edit_id, applies_to)) = open_edit(&tx, execution_id, &agent_id)? else {
            return Err(Error::Validation(format!(
                "No edit of `{agent_id}` is open."
            )));
        };
        let file = definition_of(&tx, execution_id)?;
        let edited = match with_edited_agent(&file, &block) {
            Ok(edited) => edited,
            Err(problems) => return Ok(NodeEditSaved::Invalid { problems }),
        };
        let version = agent_version(&block);
        let now = now_text(self);
        let node = latest_nodes(&tx, execution_id)?.remove(&agent_id);
        let this_execution = applies_to == "this_execution"
            && node
                .as_ref()
                .is_some_and(|node| node.status == NodeStatus::Waiting);
        if this_execution {
            let node = node.ok_or_else(|| Error::Runtime("The edited agent vanished.".into()))?;
            tx.execute(
                "UPDATE pipeline_node_runs SET agent_json=?2, agent_version=?3 WHERE id=?1 AND status='waiting'",
                params![node.id, json(&block)?, version],
            )?;
            tx.execute(
                "UPDATE pipeline_executions SET definition_json=?2, updated_at=?3 WHERE id=?1",
                params![execution_id, json(&edited)?, now],
            )?;
        }
        tx.execute(
            "UPDATE pipeline_node_edits
                SET state='saved', applies_to=?2, agent_json=?3, agent_version=?4, finished_at=?5
              WHERE id=?1",
            params![
                edit_id,
                if this_execution {
                    "this_execution"
                } else {
                    "rerun"
                },
                json(&block)?,
                version,
                now
            ],
        )?;
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(if this_execution {
            NodeEditSaved::ThisExecution {
                agent_version: version,
            }
        } else {
            NodeEditSaved::OnlyOnRerun {
                agent_version: version,
            }
        })
    }

    /// Discards the open edit; the agent runs as it was.
    pub fn cancel_node_edit(&self, execution_id: &str, agent_id: &str) -> Result<(), Error> {
        self.connection()?.execute(
            "UPDATE pipeline_node_edits SET state='cancelled', finished_at=?3
              WHERE execution_id=?1 AND agent_id=?2 AND state='editing'",
            params![execution_id, agent_id, now_text(self)],
        )?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(())
    }

    /// Runs a finished execution again (`N65`): from `from_agent`, that agent and everything
    /// after it run again with the saved edits and the rest is reused; without it, every agent
    /// runs again. The new execution queues behind an active one of the same pipeline.
    pub fn rerun_pipeline_execution(
        &self,
        execution_id: &str,
        from_agent: Option<&str>,
    ) -> Result<String, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if super::pipeline_calls::consultation_recipient(&tx, execution_id)?.is_some() {
            return Err(Error::Validation(
                "Retry the consultation from the original call.".into(),
            ));
        }
        let status = execution_status(&tx, execution_id)?;
        if status.is_active() {
            return Err(Error::Validation(
                "Pause or stop the execution before running it again.".into(),
            ));
        }
        let mut file = definition_of(&tx, execution_id)?;
        // Saved edits, newest last, become the versions of the re-run.
        let edits: Vec<(String, String)> = tx
            .prepare(
                "SELECT agent_id, agent_json FROM pipeline_node_edits
                  WHERE execution_id=?1 AND state='saved' ORDER BY id",
            )?
            .query_map([execution_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (agent_id, text) in edits {
            let block: AgentBlockV1 = serde_json::from_str(&text)
                .map_err(|error| Error::Runtime(format!("Saved edit unreadable: {error}")))?;
            if let Some(slot) = file
                .agents
                .iter_mut()
                .find(|agent| agent.id.as_str() == agent_id)
            {
                *slot = block;
            }
        }
        let graph = PipelineGraph::new(&file);
        let old_nodes = latest_nodes(&tx, execution_id)?;
        let mut rerun: BTreeSet<usize> = match from_agent {
            Some(agent) => {
                let index = graph.index_of(agent).ok_or_else(|| {
                    Error::Validation(format!("`{agent}` is not an agent of this pipeline."))
                })?;
                graph.with_downstream(index)
            }
            None => (0..graph.len()).collect(),
        };
        // An agent whose earlier run delivered nothing has nothing to reuse.
        for index in 0..graph.len() {
            // A run that asked a question, or whose checkpoint was stopped or still waits,
            // delivered nothing the developer approved.
            let delivered = match old_nodes.get(graph.id(index).as_str()) {
                Some(node) if node.status.delivered() => !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pipeline_checkpoints
                                    WHERE node_run_id=?1 AND state <> 'approved')",
                    [&node.id],
                    |row| row.get::<_, bool>(0),
                )?,
                _ => false,
            };
            if !delivered {
                rerun.extend(graph.with_downstream(index));
            }
        }
        let (project_id, pipeline_id, storage, relative_path, branch, sha, origin, input, payload): ExecutionSource = tx.query_row(
            "SELECT project_id, pipeline_id, storage, relative_path, branch, content_sha256, origin,
                    input_text, trigger_payload
               FROM pipeline_executions WHERE id=?1",
            [execution_id],
            |row| {
                Ok((
                    row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?,
                    row.get(6)?, row.get(7)?, row.get(8)?,
                ))
            },
        )?;
        // A disabled or removed pipeline starts neither automatically nor by hand (`N51`).
        let activated: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_activations
                WHERE project_id=?1 AND pipeline_id=?2 AND state='active')",
            params![project_id, pipeline_id],
            |row| row.get(0),
        )?;
        if !activated {
            return Err(Error::Validation(
                "This pipeline is not active; activate it before running it again.".into(),
            ));
        }
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_executions
                WHERE project_id=?1 AND pipeline_id=?2
                  AND status IN ('queued','running','paused','interrupted'))",
            params![project_id, pipeline_id],
            |row| row.get(0),
        )?;
        let now = now_text(self);
        let new_id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO pipeline_executions(id, project_id, pipeline_id, storage, relative_path,
                 branch, content_sha256, definition_json, trigger_kind, origin, input_text, status,
                 rerun_of, rerun_from_agent, created_at, updated_at, trigger_payload)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'rerun', ?9, ?10, ?11, ?12, ?13, ?14, ?14, ?15)",
            params![
                new_id,
                project_id,
                pipeline_id,
                storage,
                relative_path,
                branch,
                sha,
                json(&file)?,
                origin,
                input,
                if active { "queued" } else { "running" },
                execution_id,
                from_agent,
                now,
                payload
            ],
        )?;
        // A rerun retains the message's provenance and hop count. It is not a new
        // delivery and must not answer the original caller a second time.
        tx.execute(
            "INSERT INTO pipeline_execution_servers(execution_id,agent_id,server_id,config_hash)
             SELECT ?1,agent_id,server_id,config_hash FROM pipeline_execution_servers WHERE execution_id=?2",
            params![new_id,execution_id],
        )?;
        tx.execute(
            "INSERT INTO pipeline_execution_links(execution_id,parent_execution_id,parent_node_run_id,
                 kind,source_pipeline_id,hop_count,created_at)
             SELECT ?1,parent_execution_id,parent_node_run_id,kind,source_pipeline_id,hop_count,created_at
               FROM pipeline_execution_links WHERE execution_id=?2",
            params![new_id,execution_id],
        )?;
        let mut reused_ids: HashMap<String, String> = HashMap::new();
        for (index, block) in crate::pipeline_files::execution::node_blocks(&file)
            .into_iter()
            .enumerate()
        {
            let agent_id = block.id.as_str();
            let node_id = Uuid::new_v4().to_string();
            if rerun.contains(&index) {
                tx.execute(
                    "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index,
                         agent_version, agent_json, status, created_at)
                     VALUES(?1, ?2, ?3, 1, ?4, ?5, 'waiting', ?6)",
                    params![node_id, new_id, agent_id, block.version, block.json, now],
                )?;
            } else {
                let old = old_nodes
                    .get(agent_id)
                    .ok_or_else(|| Error::Runtime("A reused agent has no earlier run.".into()))?;
                // The reused output keeps the version that produced it (`N65`).
                tx.execute(
                    "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index,
                         agent_version, agent_json, status, reused_from, output_text,
                         terminal_run_id, created_at, started_at, finished_at)
                     SELECT ?1, ?2, agent_id, 1, agent_version, agent_json, 'reused', id,
                            output_text, terminal_run_id, ?3, started_at, finished_at
                       FROM pipeline_node_runs WHERE id=?4",
                    params![node_id, new_id, now, old.id],
                )?;
                reused_ids.insert(old.id.clone(), node_id);
            }
        }
        // What reused agents handed on is handed on again, to the same recipients only.
        for (old_node, new_node) in &reused_ids {
            tx.execute(
                "INSERT INTO pipeline_artifacts(id, execution_id, node_run_id, producer_agent,
                     recipient_agent, artifact_type, format, content, created_at)
                 SELECT lower(hex(randomblob(16))), ?1, ?2, producer_agent, recipient_agent,
                        artifact_type, format, content, ?3
                   FROM pipeline_artifacts WHERE node_run_id=?4",
                params![new_id, new_node, now, old_node],
            )?;
        }
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(new_id)
    }
}

#[cfg(test)]
#[path = "edits_tests.rs"]
mod tests;
