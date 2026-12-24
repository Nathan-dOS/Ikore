//! What the Forge shows of a project (`I77`, `I98`): its features, its tasks and every creation
//! that is still open, with the conversation, the answers already given and what each agent of the
//! journey did. A child of `create_feature`, beside the commands that change a creation.
//!
//! Read-only: it starts nothing, calls no model and answers no question.

use std::collections::{BTreeMap, BTreeSet};

use ikore_contracts::architecture::{ArchitectureRuleV1, FactCitationV1, GraphScope, RuleChecker};
use ikore_contracts::forge::{ApproveRuptureV1, IceV1, RuptureAnalysisV1, TaskFitV1};

use super::{
    AcceptanceCriterion, CardDecision, Connection, CreationRow, CreationView, Error,
    FeatureAssessmentV1, FeaturePlanV1, LoopFailureDigestV1, OptionalExtension, PersistenceService,
    Serialize, agent_cli_in, architecture, creation_row, creation_time_in, params,
    parse_json_answer, stories,
};
use crate::feature_forge::{FeatureForgeService, ForgeSnapshot};
use crate::persistence_service::RunHistory;
use crate::persistence_service::architecture_graph::ProjectGraph;
use crate::persistence_service::pipeline_checkpoints::{CheckpointQuestion, SKIPPED_ANSWER};

/// Runs read at most, of each engine: the newest ones.
const MOST_RUNS: usize = 400;
/// Arrows drawn for one break: past this the drawing says nothing.
const ARROWS: usize = 24;

/// One exchange of the conversation. Without an answer it is the question that waits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationTurn {
    pub prompt: String,
    pub answer: Option<String>,
    pub skipped: bool,
}

/// The question that waits for the developer, one at a time (`R70`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationQuestion {
    pub checkpoint_id: String,
    pub question: CheckpointQuestion,
    /// From zero, of how many were asked at once.
    pub position: usize,
    pub total: usize,
}

/// The automatic rounds are over: one more, go on with the warnings, or stop (`N218`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationPause {
    pub checkpoint_id: String,
    pub agent_id: String,
    pub reason: Option<String>,
    pub lines: Vec<String>,
}

/// What the developer said about one card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationCard {
    pub decision: CardDecision,
    pub note: Option<String>,
}

/// A search one agent made in Sky (`N253`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationSkySearch {
    pub kind: String,
    pub found: u32,
}

/// One of the agents of the journey (`N248`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationAgent {
    pub id: String,
    pub name: String,
    pub backend: String,
    pub model: String,
    /// The state of its last run: `waiting`, `running`, `completed`, `failed`…
    pub status: String,
    pub runs: u32,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub error: Option<String>,
    pub tokens: i64,
    pub searches: Vec<CreationSkySearch>,
}

/// What was decided about a break.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuptureAnswer {
    pub reason: Option<String>,
    pub request: Option<ApproveRuptureV1>,
}

/// An arrow between two units of the break's reach.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReachArrow {
    pub from: String,
    pub to: String,
    /// The plan would add it: it is not in the code today.
    pub new: bool,
}

/// What the developer can choose for a break, worked out by the host from the plan and the graph:
/// the screen never guesses a path or an expression.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuptureChoices {
    /// The exact files or modules an exception would cover. Empty when a task that breaks the rule
    /// names no file: the plan has to say it first.
    pub paths: Vec<String>,
    /// The rule rewritten so that the plan fits it. `None` when the host cannot word it.
    pub replacement: Option<ArchitectureRuleV1>,
    pub arrows: Vec<ReachArrow>,
    /// Cases the rule holds for today, and those that already break it.
    pub cases: Option<(u32, u32)>,
}

/// A creation that is still open.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationReading {
    pub view: CreationView,
    /// The number of its run, as everywhere else (`#18`).
    pub number: u64,
    /// `running`, `paused`, `completed`…
    pub status: String,
    pub seed: String,
    /// It corrects a feature that was delivered (ADR-041).
    pub correction: Option<Vec<AcceptanceCriterion>>,
    pub started_at: String,
    pub branch: String,
    pub greenfield: bool,
    /// The principles files the agents read.
    pub principles: Vec<String>,
    pub talk: Vec<CreationTurn>,
    pub question: Option<CreationQuestion>,
    pub pause: Option<CreationPause>,
    /// The plan, or the assessment, waits for the developer's answer.
    pub waits_for_review: bool,
    /// The answers to the cards of the plan on screen.
    pub plan_cards: BTreeMap<String, CreationCard>,
    /// `waits:<feature>` and `frees:<feature>`.
    pub dependency_cards: BTreeMap<String, CreationCard>,
    pub flagged_assumptions: BTreeSet<String>,
    pub agents: Vec<CreationAgent>,
    pub ruptures: BTreeMap<String, RuptureAnswer>,
    pub choices: BTreeMap<String, RuptureChoices>,
    /// The grades as the Assessor gave them, when the developer changed one.
    pub assessed_ice: Option<IceV1>,
    pub budget_ms: i64,
    pub spent_ms: i64,
}

/// A feature that was delivered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub at: String,
    /// Why it was closed with a criterion still without evidence (`R65`).
    pub reason: Option<String>,
}

/// Everything the Forge shows of one project.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReading {
    pub snapshot: ForgeSnapshot,
    /// The open ones, the oldest first.
    pub creations: Vec<CreationReading>,
    /// By feature.
    pub delivered: BTreeMap<String, Delivery>,
    /// Which feature each finished creation made: its run belongs to the feature.
    pub created_by: BTreeMap<String, String>,
    /// The runs that worked on a task or made a feature, the oldest first.
    pub runs: Vec<RunHistory>,
    /// The tasks each of those runs took.
    pub run_tasks: BTreeMap<String, Vec<String>>,
    /// Without the CLI and the model of the Integrator no creation starts.
    pub can_create: bool,
}

fn talk_of(db: &Connection, execution: &str) -> Result<Vec<CreationTurn>, Error> {
    type Row = (
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<Row> = db
        .prepare(
            "SELECT c.question_json, c.state, c.decision_text, b.questions_json, b.answers_json
               FROM pipeline_checkpoints c
               LEFT JOIN pipeline_question_batches b ON b.checkpoint_id=c.id
              WHERE c.execution_id=?1 AND c.kind='question'
              ORDER BY c.created_at, c.rowid",
        )?
        .query_map([execution], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    let turn = |prompt: String, answer: Option<String>| CreationTurn {
        skipped: answer.as_deref() == Some(SKIPPED_ANSWER),
        prompt,
        answer,
    };
    let mut talk = Vec::new();
    for (question, state, decision, questions, answers) in rows {
        let batch: Option<Vec<CheckpointQuestion>> =
            questions.and_then(|text| serde_json::from_str(&text).ok());
        if let Some(batch) = batch {
            let answers: Vec<String> = answers
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default();
            let shown = answers.len() + usize::from(state == "pending");
            for (index, question) in batch.into_iter().enumerate().take(shown) {
                talk.push(turn(question.prompt, answers.get(index).cloned()));
            }
        } else if let Some(question) =
            question.and_then(|text| serde_json::from_str::<CheckpointQuestion>(&text).ok())
            && (state == "pending" || decision.is_some())
        {
            let answer = decision.filter(|_| state != "pending");
            talk.push(turn(question.prompt, answer));
        }
    }
    Ok(talk)
}

fn question_of(db: &Connection, execution: &str) -> Result<Option<CreationQuestion>, Error> {
    type Asked = (String, Option<String>, Option<String>, Option<usize>);
    let row: Option<Asked> = db
        .query_row(
            "SELECT c.id, c.question_json, b.questions_json, b.position
               FROM pipeline_checkpoints c
               LEFT JOIN pipeline_question_batches b ON b.checkpoint_id=c.id
              WHERE c.execution_id=?1 AND c.kind='question' AND c.state='pending'
              ORDER BY c.created_at DESC LIMIT 1",
            [execution],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    Ok(row.and_then(|(checkpoint_id, question, batch, position)| {
        let total = batch
            .and_then(|text| serde_json::from_str::<Vec<CheckpointQuestion>>(&text).ok())
            .map_or(1, |batch| batch.len());
        Some(CreationQuestion {
            checkpoint_id,
            question: serde_json::from_str(&question?).ok()?,
            position: position.unwrap_or_default(),
            total,
        })
    }))
}

fn pause_of(db: &Connection, execution: &str) -> Result<Option<CreationPause>, Error> {
    let row: Option<(String, String, Option<String>, Option<String>)> = db
        .query_row(
            "SELECT c.id, c.agent_id, l.exhausted_reason, l.last_digest_json
               FROM pipeline_checkpoints c
               LEFT JOIN pipeline_node_loops l
                 ON l.execution_id=c.execution_id AND l.agent_id=c.agent_id
              WHERE c.execution_id=?1 AND c.kind='loop_exhausted' AND c.state='pending'
              ORDER BY c.created_at DESC LIMIT 1",
            [execution],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    Ok(row.map(|(checkpoint_id, agent_id, reason, digest)| {
        let digest =
            digest.and_then(|text| serde_json::from_str::<LoopFailureDigestV1>(&text).ok());
        let mut lines = Vec::new();
        if let Some(digest) = digest {
            for failed in digest.failed_tests {
                lines.push(format!("{}: {}", failed.name, failed.message));
            }
            for text in [digest.build_error, digest.reviewer_opinion]
                .into_iter()
                .flatten()
            {
                lines.extend(
                    text.lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty())
                        .map(str::to_owned),
                );
            }
        }
        lines.truncate(12);
        CreationPause {
            checkpoint_id,
            agent_id,
            reason,
            lines,
        }
    }))
}

fn cards_of(
    db: &Connection,
    creation: &str,
    step: &str,
    version: u32,
) -> Result<BTreeMap<String, CreationCard>, Error> {
    let rows: Vec<(String, String, Option<String>)> = db
        .prepare(
            "SELECT card, decision, note FROM forge_creation_cards
              WHERE creation_id=?1 AND step=?2 AND version=?3",
        )?
        .query_map(params![creation, step, version], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows
        .into_iter()
        .map(|(card, decision, note)| {
            let decision = match decision.as_str() {
                "adjust" => CardDecision::Adjust,
                "refuse" => CardDecision::Refuse,
                _ => CardDecision::Accept,
            };
            (card, CreationCard { decision, note })
        })
        .collect())
}

fn agents_of(db: &Connection, execution: &str) -> Result<Vec<CreationAgent>, Error> {
    let definition: String = db.query_row(
        "SELECT definition_json FROM pipeline_executions WHERE id=?1",
        [execution],
        |row| row.get(0),
    )?;
    let file: ikore_contracts::pipeline_file::PipelineFileV1 =
        serde_json::from_str(&definition).map_err(|error| Error::Runtime(error.to_string()))?;
    let mut agents = Vec::new();
    for block in &file.agents {
        let id = block.id.as_str();
        type Last = (String, u32, Option<String>, Option<String>, Option<String>);
        let last: Option<Last> = db
            .query_row(
                "SELECT status, run_index, started_at, finished_at, error FROM pipeline_node_runs
                  WHERE execution_id=?1 AND agent_id=?2 ORDER BY run_index DESC LIMIT 1",
                params![execution, id],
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
        // A run that never started is not one more round yet.
        let runs: u32 = db.query_row(
            "SELECT count(*) FROM pipeline_node_runs
              WHERE execution_id=?1 AND agent_id=?2 AND started_at IS NOT NULL",
            params![execution, id],
            |row| row.get(0),
        )?;
        let tokens: i64 = db.query_row(
            "SELECT COALESCE(SUM(u.total_tokens), 0) FROM token_usage_records u
               JOIN pipeline_node_runs r ON r.terminal_run_id=u.source_id
              WHERE r.execution_id=?1 AND r.agent_id=?2 AND u.source_kind='terminal_run'",
            params![execution, id],
            |row| row.get(0),
        )?;
        let searches = db
            .prepare(
                "SELECT query_type, COALESCE(after_cuts, 0) FROM sky_search_traces
                  WHERE execution_id=?1 ORDER BY id LIMIT 24",
            )?
            .query_map(
                [crate::persistence_service::pipeline_engine::agent_sky_key(execution, id).0],
                |row| {
                    Ok(CreationSkySearch {
                        kind: row.get(0)?,
                        found: row.get(1)?,
                    })
                },
            )?
            .collect::<Result<_, _>>()?;
        let (status, _, started_at, finished_at, error) =
            last.unwrap_or_else(|| ("waiting".into(), 0, None, None, None));
        agents.push(CreationAgent {
            id: id.to_owned(),
            name: block.display_name.clone().unwrap_or_else(|| id.to_owned()),
            backend: block.agent.backend.clone().unwrap_or_default(),
            model: block.agent.model.clone().unwrap_or_default(),
            status,
            runs,
            started_at,
            finished_at,
            error,
            tokens,
            searches,
        });
    }
    Ok(agents)
}

/// The grades the Assessor's own answer had, from the run that delivered it.
fn assessed_ice(db: &Connection, creation: &CreationRow) -> Result<Option<IceV1>, Error> {
    let answer: Option<String> = db
        .query_row(
            "SELECT r.output_text FROM forge_creation_artifacts a
               JOIN pipeline_node_runs r ON r.id=a.execution_run
              WHERE a.creation_id=?1 AND a.kind='assessment' ORDER BY a.version DESC LIMIT 1",
            [&creation.id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let value = answer.and_then(|text| parse_json_answer::<serde_json::Value>(&text).ok());
    Ok(value.and_then(|value| {
        [
            &value["message"]["assessment"]["ice"],
            &value["assessment"]["ice"],
            &value["ice"],
        ]
        .into_iter()
        .find_map(|ice| serde_json::from_value(ice.clone()).ok())
        // The engine keeps the delivery wrapped, as the text the agent wrote.
        .or_else(|| {
            let text = value["message"]["assessment"].as_str()?;
            Some(serde_json::from_str::<FeatureAssessmentV1>(text).ok()?.ice)
        })
    }))
}

fn unit_of(graph: &ProjectGraph, path: &str, scope: GraphScope) -> Option<String> {
    let file = graph.files.get(path)?;
    Some(match scope {
        GraphScope::Parts => file.part.clone(),
        GraphScope::Regions => file.region.clone(),
    })
}

/// The units `from` imports from today.
fn imported_by(graph: &ProjectGraph, scope: GraphScope, from: &str) -> BTreeSet<String> {
    graph
        .edges
        .iter()
        .filter(|(source, _)| unit_of(graph, source, scope).as_deref() == Some(from))
        .filter_map(|(_, target)| unit_of(graph, target, scope))
        .filter(|unit| unit != from)
        .collect()
}

fn listed(names: &[String]) -> String {
    match names {
        [] => "nothing else".to_owned(),
        [only] => format!("`{only}`"),
        [first @ .., last] => format!(
            "{} and `{last}`",
            first
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The rule reworded, with an expression the app can check, so that these tasks fit it. It says
/// only what the plan needs: everything else the rule kept out stays out.
fn reworded(
    graph: &ProjectGraph,
    rule: &ArchitectureRuleV1,
    broken: &[&TaskFitV1],
) -> Option<ArchitectureRuleV1> {
    let added = |scope: GraphScope, from: Option<&str>| -> BTreeSet<String> {
        broken
            .iter()
            .flat_map(|fit| &fit.dependencies)
            .filter(|new| new.scope == scope && from.is_none_or(|from| new.from == from))
            .map(|new| new.to.clone())
            .collect()
    };
    let (statement, expression) = match &rule.expression {
        FactCitationV1::NoDependency { scope, from, to } => {
            let mut allowed = imported_by(graph, *scope, from);
            allowed.extend(added(*scope, Some(from)));
            allowed.insert(to.clone());
            let allowed: Vec<String> = allowed.into_iter().collect();
            (
                format!("`{from}` may import {}.", listed(&allowed)),
                FactCitationV1::AllowedDependencies {
                    scope: *scope,
                    from: from.clone(),
                    allowed,
                },
            )
        }
        FactCitationV1::AllowedDependencies {
            scope,
            from,
            allowed,
        } => {
            let mut wider: BTreeSet<String> = allowed.iter().cloned().collect();
            wider.extend(added(*scope, Some(from)));
            if wider.len() == allowed.len() {
                return None;
            }
            let allowed: Vec<String> = wider.into_iter().collect();
            (
                format!("`{from}` may import {}.", listed(&allowed)),
                FactCitationV1::AllowedDependencies {
                    scope: *scope,
                    from: from.clone(),
                    allowed,
                },
            )
        }
        FactCitationV1::DependencyOnlyIn { dependency, parts } => {
            let mut wider: BTreeSet<String> = parts.iter().cloned().collect();
            wider.extend(
                broken
                    .iter()
                    .flat_map(|fit| &fit.dependencies)
                    .filter(|new| {
                        new.to
                            .replace('-', "_")
                            .eq_ignore_ascii_case(&dependency.replace('-', "_"))
                    })
                    .map(|new| new.from.clone()),
            );
            if wider.len() == parts.len() {
                return None;
            }
            let parts: Vec<String> = wider.into_iter().collect();
            (
                format!("Only {} declare `{dependency}`.", listed(&parts)),
                FactCitationV1::DependencyOnlyIn {
                    dependency: dependency.clone(),
                    parts,
                },
            )
        }
        // A circle allowed is no rule at all, and a place is worth a decision of its own.
        FactCitationV1::NoCycle { .. } | FactCitationV1::Location { .. } => return None,
    };
    Some(ArchitectureRuleV1 {
        statement,
        expression,
        ..rule.clone()
    })
}

fn choices_for(
    graph: &ProjectGraph,
    rule: &ArchitectureRuleV1,
    analysis: &RuptureAnalysisV1,
    fits: &[TaskFitV1],
    plan: Option<&FeaturePlanV1>,
) -> RuptureChoices {
    let broken: Vec<&TaskFitV1> = fits
        .iter()
        .filter(|fit| fit.broken_rules.contains(&rule.id))
        .collect();
    let by_unit = matches!(
        rule.expression,
        FactCitationV1::NoCycle { .. } | FactCitationV1::DependencyOnlyIn { .. }
    );
    // What the commands accept: the units a rule counts, or the file each task names.
    let touching: Vec<&TaskFitV1> = if broken.is_empty() {
        fits.iter()
            .filter(|fit| fit.touched_rules.contains(&rule.id) || fit.to_check.contains(&rule.id))
            .collect()
    } else {
        broken.clone()
    };
    let mut paths = BTreeSet::new();
    let mut named = true;
    for fit in &touching {
        if by_unit {
            paths.extend(fit.modules.iter().map(|unit| unit.name.clone()));
            continue;
        }
        let hint = plan
            .and_then(|plan| plan.tasks.iter().find(|task| task.id == fit.task_id))
            .and_then(|task| task.destination_hint.clone())
            .filter(|hint| !hint.trim().is_empty());
        match hint {
            Some(hint) => {
                paths.insert(hint);
            }
            None => named = false,
        }
    }
    if !named {
        paths.clear();
    }

    let scope = match &rule.expression {
        FactCitationV1::NoDependency { scope, .. }
        | FactCitationV1::AllowedDependencies { scope, .. }
        | FactCitationV1::NoCycle { scope } => *scope,
        _ => GraphScope::Parts,
    };
    let near: BTreeSet<&String> = analysis.reach.modules.iter().collect();
    let mut arrows: Vec<ReachArrow> = Vec::new();
    let mut push = |arrow: ReachArrow| {
        let known = |other: &ReachArrow| other.from == arrow.from && other.to == arrow.to;
        if arrows.len() < ARROWS && !arrows.iter().any(known) {
            arrows.push(arrow);
        }
    };
    for (source, target) in &graph.edges {
        let (Some(from), Some(to)) = (unit_of(graph, source, scope), unit_of(graph, target, scope))
        else {
            continue;
        };
        if from != to && near.contains(&from) && near.contains(&to) {
            push(ReachArrow {
                from,
                to,
                new: false,
            });
        }
    }
    for new in touching.iter().flat_map(|fit| &fit.dependencies) {
        push(ReachArrow {
            from: new.from.clone(),
            to: new.to.clone(),
            new: true,
        });
    }
    RuptureChoices {
        paths: paths.into_iter().collect(),
        replacement: (rule.checker == RuleChecker::App)
            .then(|| reworded(graph, rule, &broken))
            .flatten(),
        arrows,
        cases: graph
            .evaluate(&rule.expression)
            .ok()
            .map(|count| (count.cases, count.exceptions.len() as u32)),
    }
}

impl PersistenceService {
    /// Everything the Forge shows of a project, in one consistent look.
    pub fn forge_reading(&self, project_id: &str) -> Result<ForgeReading, Error> {
        let snapshot = FeatureForgeService::new(self.clone()).snapshot(project_id)?;
        let ids: Vec<String> = self
            .connection()?
            .prepare(
                "SELECT id FROM forge_creations
                  WHERE project_id=?1 AND step NOT IN ('done', 'archived')
                  ORDER BY created_at, id",
            )?
            .query_map([project_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut creations = Vec::new();
        for id in ids {
            if let Some(read) = self.creation_reading(&id)?
                // A feature archived by hand takes its stopped creation with it.
                && snapshot.features.iter().any(|feature| {
                    feature.id == read.view.feature_id
                        && feature.state != crate::feature_forge::FeatureState::Archived
                })
            {
                creations.push(read);
            }
        }
        let db = self.connection()?;
        let delivered = db
            .prepare(
                "SELECT f.id, f.updated_at,
                        (SELECT json_extract(c.result_json, '$.reason') FROM forge_commands c
                          WHERE c.project_id=f.project_id AND c.kind='complete_feature'
                            AND c.request_id='complete:' || f.id || ':' || f.revision)
                   FROM forge_features f WHERE f.project_id=?1 AND f.state='done'",
            )?
            .query_map([project_id], |row| {
                Ok((
                    row.get(0)?,
                    Delivery {
                        at: row.get(1)?,
                        reason: row.get(2)?,
                    },
                ))
            })?
            .collect::<Result<_, _>>()?;
        let created_by = db
            .prepare(
                "SELECT c.execution_id, COALESCE(r.feature_id, c.feature_id)
                   FROM forge_creations c
                   LEFT JOIN forge_corrective_revisions r ON r.creation_id=c.id
                  WHERE c.project_id=?1",
            )?
            .query_map([project_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let can_create = agent_cli_in(&db, project_id)?.is_some();
        let mut run_tasks: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (run, task) in db
            .prepare(
                "SELECT t.pulsation_id, t.task_id FROM pulsation_tasks t
                   JOIN pulsations p ON p.id=t.pulsation_id
                  WHERE p.project_id=?1 ORDER BY t.pulsation_id, t.position",
            )?
            .query_map([project_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
        {
            run_tasks.entry(run).or_default().push(task);
        }
        drop(db);
        let created_by: BTreeMap<String, String> = created_by;
        let mut runs = self
            .pulse_history(project_id, "1970-01-01T00:00:00Z", MOST_RUNS)?
            .runs;
        runs.retain(|run| run_tasks.contains_key(&run.id) || created_by.contains_key(&run.id));
        run_tasks.retain(|id, _| runs.iter().any(|run| run.id == *id));
        Ok(ForgeReading {
            can_create,
            runs,
            run_tasks,
            snapshot,
            creations,
            delivered,
            created_by,
        })
    }

    /// One creation, with everything the journey shows.
    pub fn creation_reading(&self, creation_id: &str) -> Result<Option<CreationReading>, Error> {
        let Some(view) = self.feature_creation(creation_id)? else {
            return Ok(None);
        };
        let db = self.connection()?;
        let Some(row) = creation_row(&db, "id", creation_id)? else {
            return Ok(None);
        };
        let (number, status, started_at): (u64, String, String) = db.query_row(
            "SELECT e.rowid, e.status, c.created_at FROM pipeline_executions e
               JOIN forge_creations c ON c.execution_id=e.id WHERE c.id=?1",
            [creation_id],
            |found| Ok((found.get(0)?, found.get(1)?, found.get(2)?)),
        )?;
        let (budget_ms, spent_ms) = creation_time_in(&db, creation_id)?;
        let waits_for_review: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_checkpoints
                WHERE execution_id=?1 AND kind='agent_review' AND state='pending')",
            [&row.execution_id],
            |found| found.get(0),
        )?;
        let plan_version = view.plan.as_ref().map_or(0, |(version, _)| *version);
        let assessment_version = view.assessment.as_ref().map_or(0, |(version, _)| *version);
        let flagged_assumptions = db
            .prepare(
                "SELECT assumption_id FROM forge_creation_assumption_flags WHERE creation_id=?1",
            )?
            .query_map([creation_id], |found| found.get(0))?
            .collect::<Result<_, _>>()?;

        let mut ruptures = BTreeMap::new();
        let mut choices = BTreeMap::new();
        let analyses = view
            .architecture
            .as_ref()
            .map(|architecture| architecture.ruptures.as_slice())
            .unwrap_or_default();
        if !analyses.is_empty() {
            let answers: Vec<(String, Option<String>, Option<String>)> = db
                .prepare(
                    "SELECT rule_id, reason, decision_json FROM forge_ruptures
                      WHERE creation_id=?1 AND assessment_version=?2",
                )?
                .query_map(params![creation_id, assessment_version], |found| {
                    Ok((found.get(0)?, found.get(1)?, found.get(2)?))
                })?
                .collect::<Result<_, _>>()?;
            for (rule, reason, request) in answers {
                let request = request.and_then(|text| serde_json::from_str(&text).ok());
                ruptures.insert(rule, RuptureAnswer { reason, request });
            }
            if let Some(context) = architecture::context(&db, creation_id)? {
                let graph = architecture::graph(&db, &row, &context)?;
                let fits = architecture::fits(&db, creation_id, plan_version)?;
                let plan = view.plan.as_ref().map(|(_, plan)| plan);
                for analysis in analyses {
                    if let Some(rule) = context.rules.iter().find(|r| r.id == analysis.rule_id) {
                        choices.insert(
                            rule.id.clone(),
                            choices_for(&graph, rule, analysis, &fits, plan),
                        );
                    }
                }
            }
        }
        let current_ice = view.assessment.as_ref().map(|(_, read)| read.ice.clone());
        let assessed_ice = assessed_ice(&db, &row)?.filter(|ice| Some(ice) != current_ice.as_ref());
        let correction = (row.seed_kind == "revision")
            .then(|| stories::missing(&db, &row))
            .transpose()?;
        Ok(Some(CreationReading {
            number,
            status,
            seed: row.seed_text.clone(),
            correction,
            started_at,
            branch: row.frozen.branch.clone(),
            greenfield: row.frozen.greenfield,
            principles: row
                .frozen
                .principles
                .iter()
                .map(|file| file.path.clone())
                .collect(),
            talk: talk_of(&db, &row.execution_id)?,
            question: question_of(&db, &row.execution_id)?,
            pause: pause_of(&db, &row.execution_id)?,
            waits_for_review,
            plan_cards: cards_of(&db, creation_id, "plan", plan_version)?,
            dependency_cards: cards_of(
                &db,
                creation_id,
                "dependencies",
                assessment_version.max(1),
            )?,
            flagged_assumptions,
            agents: agents_of(&db, &row.execution_id)?,
            ruptures,
            choices,
            assessed_ice,
            budget_ms,
            spent_ms,
            view,
        }))
    }
}
