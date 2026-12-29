//! What waits for the developer, in every project (`N163`, `N234`, `I97`). A module of
//! `persistence_service`, beside the project sessions.
//!
//! Read-only and typed: each waiting thing says what it is, what it holds and since when, and the
//! screen answers it through the command that already guards it. What holds more executions comes
//! first, then the oldest. A silent pipeline never appears here (`N227`).

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::architecture_rules::ArchitectureCardView;
use super::pipeline_checkpoints::{CheckpointKind, PipelineCheckpointView};
use super::project_portrait::ProposalView;
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::orchestration::decisions::{PendingDecision, list_pending_decisions_on};

/// Files a review shows on the card before it is worth a page of its own (`N163`).
pub const SMALL_REVIEW_FILES: usize = 5;
/// Changed lines a review shows on the card before it is worth a page of its own.
pub const SMALL_REVIEW_LINES: usize = 200;

/// What the waiting thing keeps from others (`N35`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    pub files: usize,
    /// Numbers of the executions that wait for those files (`#45`).
    pub runs: Vec<u64>,
}

/// The execution that waits, as the developer knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingRun {
    pub execution_id: String,
    pub number: u64,
    pub pipeline_id: Option<String>,
    pub name: String,
    pub branch: Option<String>,
}

/// One file of an execution's diff, counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    /// Too large for a line diff: its counts are unknown.
    pub uncounted: bool,
}

/// How big the change under review is. It is counted once per checkpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSize {
    /// The largest changes first.
    pub files: Vec<ChangedFile>,
    pub added: usize,
    pub removed: usize,
}

impl ReviewSize {
    /// A review this size opens as a page, never as a one-click approval on a card (`N163`).
    pub fn is_big(&self) -> bool {
        self.files.len() > SMALL_REVIEW_FILES
            || self.added + self.removed > SMALL_REVIEW_LINES
            || self.files.iter().any(|file| file.uncounted)
    }
}

/// The last failure of an exhausted loop, as the card shows it (`N218`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoopFailure {
    pub reason: Option<String>,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaWait {
    pub account: String,
    pub backend: String,
    /// When the quota is back, if the provider said it.
    pub until: Option<String>,
    /// The host tried by itself and stopped trying: only the developer goes on.
    pub gave_up: bool,
    pub detail: Option<String>,
}

/// A question the Forge asks about an architecture that already happened (`N286`, `N290`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureAsk {
    /// A feature planned under a rule that changed (`N290`).
    ReviewPlan,
    /// The full comparison a "Break now" left for later (`N286`).
    FullAnalysis,
    /// Patterns of a first feature that could become rules.
    SavePatterns,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Need {
    /// An agent asks (`N47`). `position` counts from zero.
    Question {
        checkpoint: Box<PipelineCheckpointView>,
        position: usize,
        total: usize,
    },
    /// An agent's result waits for the developer (`N48`).
    Review {
        checkpoint: Box<PipelineCheckpointView>,
        size: ReviewSize,
    },
    /// The automatic rounds are over (`N218`).
    LoopExhausted {
        checkpoint: Box<PipelineCheckpointView>,
        failure: LoopFailure,
        /// The agent's last result, the start of an edited one.
        output: String,
    },
    Quota(QuotaWait),
    /// A decision of `Implementation` or of the Forge.
    Decision(Box<PendingDecision>),
    /// A decision the app saw in the code; `left` counts it and the ones after it (`N266`).
    ObservedDecision {
        portrait_id: String,
        proposal: Box<ProposalView>,
        left: usize,
    },
    /// A broken rule, an exception that ended or a portrait that got old (`N274`, `N286`).
    Architecture {
        card: Box<ArchitectureCardView>,
        rule: Option<String>,
    },
    Feature {
        ask: FeatureAsk,
        feature_id: String,
        title: String,
        subject: String,
    },
    /// A creation of the Forge that stopped by itself.
    CreationStopped {
        creation_id: String,
        feature_id: String,
        title: String,
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedsYouItem {
    /// Stable while the same thing waits.
    pub id: String,
    pub project_id: String,
    pub project_name: String,
    pub run: Option<WaitingRun>,
    /// The agent that waits, by its name.
    pub agent: Option<String>,
    pub since: Option<String>,
    pub held: Held,
    /// The feature a run of "Create feature" is about. Its checkpoints are answered in the
    /// Forge, whose own checks a plain approval would skip.
    pub creation_of: Option<String>,
    pub need: Need,
}

/// One reading of everything that waits.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedsYou {
    pub items: Vec<NeedsYouItem>,
    /// Projects that could not be read now. What waits in them is unknown, not answered.
    pub unread: Vec<String>,
}

impl NeedsYouItem {
    /// The checkpoint behind the item, when a repository pipeline waits on one.
    pub fn checkpoint(&self) -> Option<&PipelineCheckpointView> {
        match &self.need {
            Need::Question { checkpoint, .. }
            | Need::Review { checkpoint, .. }
            | Need::LoopExhausted { checkpoint, .. } => Some(checkpoint),
            _ => None,
        }
    }
}

/// What holds more executions first, then the oldest, then a stable order.
fn rank(items: &mut [NeedsYouItem]) {
    items.sort_by(|a, b| {
        b.held
            .runs
            .len()
            .cmp(&a.held.runs.len())
            .then_with(|| match (&a.since, &b.since) {
                (Some(a), Some(b)) => a.cmp(b),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// The number the developer sees for an execution of either kind.
fn run_number(db: &Connection, execution_id: &str) -> Result<Option<u64>, Error> {
    Ok(db
        .query_row(
            "SELECT rowid FROM pipeline_executions WHERE id=?1
             UNION ALL SELECT COALESCE(queue_sequence, 0) FROM pulsations WHERE id=?1 LIMIT 1",
            [execution_id],
            |row| row.get(0),
        )
        .optional()?)
}

fn held_by(
    db: &Connection,
    project_id: &str,
    execution_id: &str,
    files: usize,
) -> Result<Held, Error> {
    let waiting: Vec<String> = db
        .prepare(
            "SELECT DISTINCT execution FROM write_waiters
              WHERE project=?1 AND execution<>?2 AND instr(blockers, ?2) > 0 ORDER BY ticket",
        )?
        .query_map(params![project_id, execution_id], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut runs = Vec::new();
    for execution in waiting {
        runs.extend(run_number(db, &execution)?);
    }
    Ok(Held { files, runs })
}

/// The run of a repository pipeline and the name of one of its agents.
fn pipeline_run(
    db: &Connection,
    execution_id: &str,
    agent_id: Option<&str>,
) -> Result<Option<(WaitingRun, Option<String>)>, Error> {
    let row: Option<(u64, String, String, Option<String>)> = db
        .query_row(
            "SELECT rowid, pipeline_id, definition_json, branch FROM pipeline_executions WHERE id=?1",
            [execution_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    Ok(row.map(|(number, pipeline_id, definition, branch)| {
        let definition: serde_json::Value = serde_json::from_str(&definition).unwrap_or_default();
        let agent = agent_id.map(|id| {
            definition["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|agent| agent["id"] == id)
                .and_then(|agent| agent["displayName"].as_str())
                .unwrap_or(id)
                .to_owned()
        });
        (
            WaitingRun {
                execution_id: execution_id.to_owned(),
                number,
                name: definition["name"]
                    .as_str()
                    .unwrap_or(&pipeline_id)
                    .to_owned(),
                pipeline_id: Some(pipeline_id),
                branch,
            },
            agent,
        )
    }))
}

fn pulsation_run(db: &Connection, id: &str) -> Result<Option<WaitingRun>, Error> {
    Ok(db
        .query_row(
            "SELECT COALESCE(queue_sequence, 0), feature_name FROM pulsations WHERE id=?1",
            [id],
            |row| {
                Ok(WaitingRun {
                    execution_id: id.to_owned(),
                    number: row.get(0)?,
                    pipeline_id: None,
                    name: row.get(1)?,
                    branch: None,
                })
            },
        )
        .optional()?)
}

/// The failure the exhausted loop stopped on, in the few lines that decide (`N215`).
fn loop_failure(db: &Connection, execution_id: &str, agent_id: &str) -> Result<LoopFailure, Error> {
    use ikore_contracts::loop_contract::LoopFailureDigestV1;
    const LINES: usize = 6;
    let row: Option<(Option<String>, Option<String>)> = db
        .query_row(
            "SELECT exhausted_reason, last_digest_json FROM pipeline_node_loops
              WHERE execution_id=?1 AND agent_id=?2",
            params![execution_id, agent_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((reason, digest)) = row else {
        return Ok(LoopFailure::default());
    };
    let mut lines = Vec::new();
    if let Some(digest) =
        digest.and_then(|text| serde_json::from_str::<LoopFailureDigestV1>(&text).ok())
    {
        for check in &digest.failed_tests {
            lines.push(format!("FAIL {}", check.name));
            lines.extend(
                check
                    .message
                    .lines()
                    .take(1)
                    .map(|line| format!("  {line}")),
            );
        }
        for text in [&digest.build_error, &digest.reviewer_opinion]
            .into_iter()
            .flatten()
        {
            lines.extend(text.lines().map(str::to_owned));
        }
        if let Some(types) = &digest.artifact_type_diff {
            lines.push(format!("Expected: {}", types.expected));
            lines.push(format!("Found: {}", types.found));
        }
    }
    lines.retain(|line| !line.trim().is_empty());
    lines.truncate(LINES);
    Ok(LoopFailure { reason, lines })
}

/// The agent's last text in the run a checkpoint belongs to.
fn checkpoint_output(db: &Connection, checkpoint_id: &str) -> Result<String, Error> {
    Ok(db
        .query_row(
            "SELECT COALESCE(r.output_text, '') FROM pipeline_checkpoints c
               JOIN pipeline_node_runs r ON r.id=c.node_run_id WHERE c.id=?1",
            [checkpoint_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default())
}

fn question_place(db: &Connection, checkpoint_id: &str) -> Result<(usize, usize), Error> {
    Ok(db
        .query_row(
            "SELECT position, json_array_length(questions_json) FROM pipeline_question_batches
              WHERE checkpoint_id=?1",
            [checkpoint_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .unwrap_or((0, 1)))
}

impl PersistenceService {
    /// Everything that waits for the developer. `known` are the sizes already counted, by
    /// checkpoint: counting a diff is the only expensive part, and a waiting diff only changes
    /// when the developer edits it.
    pub fn needs_you(&self, known: &HashMap<String, ReviewSize>) -> Result<NeedsYou, Error> {
        let projects: Vec<(String, String)> = self
            .connection()?
            .prepare("SELECT id, name FROM projects WHERE is_archived=0")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut read = NeedsYou::default();
        for (project_id, project_name) in projects {
            // One project that cannot be read never hides the others.
            match self.project_needs(&project_id, &project_name, known) {
                Ok(mut found) => read.items.append(&mut found),
                Err(error) => {
                    eprintln!("needs you: {project_id}: {error}");
                    read.unread.push(project_id);
                }
            }
        }
        rank(&mut read.items);
        Ok(read)
    }

    fn project_needs(
        &self,
        project_id: &str,
        project_name: &str,
        known: &HashMap<String, ReviewSize>,
    ) -> Result<Vec<NeedsYouItem>, Error> {
        let mut items = Vec::new();
        let item = |id: String, need: Need| NeedsYouItem {
            id,
            project_id: project_id.to_owned(),
            project_name: project_name.to_owned(),
            run: None,
            agent: None,
            since: None,
            held: Held::default(),
            creation_of: None,
            need,
        };

        for checkpoint in self.pending_pipeline_checkpoints(project_id)? {
            if checkpoint.silent {
                continue;
            }
            let db = self.connection()?;
            let (execution, agent) = (checkpoint.execution_id.clone(), checkpoint.agent_id.clone());
            let (run, name) = pipeline_run(&db, &execution, Some(&agent))?
                .map_or((None, None), |(run, name)| (Some(run), name));
            let held = held_by(&db, project_id, &execution, checkpoint.files_held.len())?;
            let creation_of = db
                .query_row(
                    "SELECT feature_id FROM forge_creations WHERE execution_id=?1",
                    [&execution],
                    |row| row.get(0),
                )
                .optional()?;
            let (id, since) = (
                format!("checkpoint:{}", checkpoint.id),
                checkpoint.created_at.clone(),
            );
            let need = match checkpoint.kind {
                CheckpointKind::Question => {
                    let (position, total) = question_place(&db, &checkpoint.id)?;
                    Need::Question {
                        checkpoint: Box::new(checkpoint),
                        position,
                        total,
                    }
                }
                CheckpointKind::LoopExhausted => Need::LoopExhausted {
                    failure: loop_failure(&db, &execution, &agent)?,
                    output: checkpoint_output(&db, &checkpoint.id)?,
                    checkpoint: Box::new(checkpoint),
                },
                CheckpointKind::AgentReview => {
                    drop(db);
                    let size = match known.get(&checkpoint.id) {
                        Some(size) => size.clone(),
                        None => self.execution_size(project_id, &execution)?,
                    };
                    Need::Review {
                        checkpoint: Box::new(checkpoint),
                        size,
                    }
                }
            };
            items.push(NeedsYouItem {
                run,
                agent: name,
                since: Some(since),
                held,
                creation_of,
                ..item(id, need)
            });
        }

        let db = self.connection()?;
        for decision in list_pending_decisions_on(&db, project_id)? {
            let run = match &decision.pulsation_id {
                Some(id) => pulsation_run(&db, id)?,
                None => None,
            };
            let held = match &decision.pulsation_id {
                Some(id) => {
                    let files = super::pipeline_checkpoints::files_held(&db, project_id, id)?;
                    held_by(&db, project_id, id, files.len())?
                }
                None => Held::default(),
            };
            let since: Option<String> = match (&decision.checkpoint_id, &decision.feature_id) {
                (Some(id), _) => db
                    .query_row(
                        "SELECT created_at FROM checkpoints WHERE id=?1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?,
                (None, Some(id)) => db
                    .query_row(
                        "SELECT updated_at FROM forge_features WHERE id=?1",
                        [id],
                        |r| r.get(0),
                    )
                    .optional()?,
                _ => None,
            };
            items.push(NeedsYouItem {
                run,
                agent: decision.stage.clone(),
                since,
                held,
                ..item(
                    format!("decision:{}", decision.id),
                    Need::Decision(Box::new(decision)),
                )
            });
        }

        for wait in self.list_quota_wait_states(Some(project_id))? {
            use crate::host::quota_runtime::QuotaWaitStatus;
            let gave_up = match wait.status {
                QuotaWaitStatus::Waiting => false,
                QuotaWaitStatus::NeedsHuman | QuotaWaitStatus::Poisoned => true,
                QuotaWaitStatus::Resumed | QuotaWaitStatus::Cancelled => continue,
            };
            // A run that ended by another way left its wait behind.
            let ended: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pipeline_executions WHERE id=?1
                                  AND status IN ('completed', 'failed', 'cancelled'))
                     OR EXISTS(SELECT 1 FROM pulsations WHERE id=?1
                                  AND status IN ('done', 'failed'))",
                [&wait.execution_id],
                |row| row.get(0),
            )?;
            if ended {
                continue;
            }
            let run = match pipeline_run(&db, &wait.execution_id, None)? {
                Some((run, _)) => Some(run),
                None => pulsation_run(&db, &wait.execution_id)?,
            };
            let files =
                super::pipeline_checkpoints::files_held(&db, project_id, &wait.execution_id)?;
            items.push(NeedsYouItem {
                run,
                since: Some(wait.created_at.clone()),
                held: held_by(&db, project_id, &wait.execution_id, files.len())?,
                ..item(
                    // The time it is back is part of what was said: a new one asks again.
                    format!(
                        "quota:{}:{}",
                        wait.execution_id,
                        if gave_up {
                            "stopped"
                        } else {
                            wait.waiting_quota_until.as_deref().unwrap_or("unknown")
                        }
                    ),
                    Need::Quota(QuotaWait {
                        account: wait.account_id,
                        backend: wait.backend.as_str().to_owned(),
                        until: wait.waiting_quota_until,
                        gave_up,
                        detail: wait.last_error,
                    }),
                )
            });
        }

        for (creation_id, feature_id, title, reason, since) in db
            .prepare(
                "SELECT c.id, c.feature_id, COALESCE(f.title, 'New feature'), c.pause_reason, c.updated_at
                   FROM forge_creations c LEFT JOIN forge_features f ON f.id=c.feature_id
                  WHERE c.project_id=?1 AND c.pause_reason IN ('budget', 'publication_conflict')
                    AND c.step NOT IN ('stopped', 'archived', 'done')",
            )?
            .query_map([project_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        {
            items.push(NeedsYouItem {
                since: Some(since),
                ..item(
                    format!("creation:{creation_id}:{reason}"),
                    Need::CreationStopped {
                        creation_id,
                        feature_id,
                        title,
                        reason,
                    },
                )
            });
        }

        for offer in self.forge_architecture_offers(project_id)? {
            let ask = match offer.kind.as_str() {
                "review_plan" => FeatureAsk::ReviewPlan,
                "full_analysis" => FeatureAsk::FullAnalysis,
                _ => FeatureAsk::SavePatterns,
            };
            let title: String = db.query_row(
                "SELECT title FROM forge_features WHERE id=?1",
                [&offer.feature_id],
                |row| row.get(0),
            )?;
            items.push(item(
                format!(
                    "feature:{}:{}:{}",
                    offer.kind, offer.feature_id, offer.subject
                ),
                Need::Feature {
                    ask,
                    feature_id: offer.feature_id,
                    title,
                    subject: offer.subject,
                },
            ));
        }
        drop(db);

        let cards: Vec<_> = self
            .architecture_cards(project_id)?
            .into_iter()
            .filter(|card| card.state == "open")
            .collect();
        if !cards.is_empty() {
            let rules = self.architecture_rules(project_id)?;
            for card in cards {
                let rule = card
                    .rule_id
                    .as_ref()
                    .and_then(|id| rules.iter().find(|rule| &rule.id == id))
                    .map(|rule| rule.statement.clone());
                items.push(item(
                    format!("architecture:{}", card.id),
                    Need::Architecture {
                        card: Box::new(card),
                        rule,
                    },
                ));
            }
        }

        // The decisions the app saw in the code come one at a time (`N266`).
        if let Some(review) = self.architecture_review(project_id)? {
            let mut waiting: Vec<ProposalView> = review
                .proposals
                .into_iter()
                .filter(|proposal| proposal.queue == "queue" && proposal.state == "pending")
                .collect();
            waiting.sort_by_key(|proposal| proposal.rank);
            let left = waiting.len();
            if let Some(proposal) = waiting.into_iter().next() {
                items.push(item(
                    format!("observed:{}", proposal.id),
                    Need::ObservedDecision {
                        portrait_id: review.portrait_id,
                        proposal: Box::new(proposal),
                        left,
                    },
                ));
            }
        }
        Ok(items)
    }

    /// The change an execution made, counted file by file, the largest first.
    pub fn execution_size(
        &self,
        project_id: &str,
        execution_id: &str,
    ) -> Result<ReviewSize, Error> {
        let mut size = ReviewSize::default();
        for file in self.execution_changes(project_id, execution_id)? {
            let counts = ikore_contracts::line_diff::line_counts(
                file.before.as_deref().unwrap_or(""),
                file.after.as_deref().unwrap_or(""),
            );
            let (added, removed) = counts.unwrap_or_default();
            size.added += added;
            size.removed += removed;
            size.files.push(ChangedFile {
                path: file.path,
                added,
                removed,
                uncounted: counts.is_none(),
            });
        }
        size.files
            .sort_by_key(|file| std::cmp::Reverse((file.uncounted, file.added + file.removed)));
        Ok(size)
    }

    /// The text the agent of a checkpoint delivered: where an edited result starts from (`N48`).
    pub fn pipeline_checkpoint_output(&self, checkpoint_id: &str) -> Result<String, Error> {
        checkpoint_output(&*self.connection()?, checkpoint_id)
    }

    /// The developer decided to leave a question about an architecture as it is.
    pub fn dismiss_architecture_offer(
        &self,
        project_id: &str,
        feature_id: &str,
        ask: FeatureAsk,
        subject: &str,
    ) -> Result<(), Error> {
        let kind = match ask {
            FeatureAsk::ReviewPlan => "review_plan",
            FeatureAsk::FullAnalysis => "full_analysis",
            FeatureAsk::SavePatterns => "save_patterns",
        };
        let changed = self.connection()?.execute(
            "UPDATE forge_architecture_cards SET state='answered'
              WHERE project_id=?1 AND feature_id=?2 AND kind=?3 AND subject=?4
                AND state<>'answered'",
            params![project_id, feature_id, kind, subject],
        )?;
        if changed == 0 {
            return Err(Error::Validation("This was already answered.".into()));
        }
        Ok(())
    }

    /// The developer asks a run that waits for quota to try again now (`N42`).
    pub fn retry_quota_wait(&self, execution_id: &str) -> Result<(), Error> {
        let now = self.clock.now().to_rfc3339();
        let changed = self.connection()?.execute(
            "UPDATE quota_wait_states
                SET status='waiting', auto_resume=1, consecutive_failed_resumes=0,
                    next_attempt_at=?2, last_error=NULL, updated_at=?2
              WHERE execution_id=?1 AND status IN ('waiting', 'needs_human', 'poisoned')",
            params![execution_id, now],
        )?;
        if changed == 0 {
            return Err(Error::Validation(
                "This run no longer waits for quota.".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "needs_you_tests.rs"]
mod tests;
