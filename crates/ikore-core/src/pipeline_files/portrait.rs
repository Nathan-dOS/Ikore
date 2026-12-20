//! Layers 3 and 4 of the charge of the whole project, and the review of the portrait (`N261`,
//! `N265`, `N266`, `N268`–`N275`; F28 3G cut 2). A module of `persistence_service`.
//!
//! Layer 3 asks the Sky Charter, in another role, for the `Purpose` of each module from its
//! Stars, never from the code. Layer 4 gives the Teodolito the facts the app computed at zero
//! tokens, the summaries and the repository's documents; it answers with the portrait in three
//! levels and its proposals. The app counts every cited fact again and sends a wrong count back
//! through the return loop (`N213`). The portrait goes to the `Map` of the `hub` and is committed
//! with the layer; the proposals stay in the app, in bands and in order, until the developer
//! answers each one. Only an accepted proposal becomes a `decision` Constellation with a Star of
//! evidence, its own commit and an `ArchitectureRuleV1`; nothing pending or refused reaches the
//! Forge's M6 or the rule engine. The repository's documents are read, never written.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ikore_contracts::architecture::{
    ARCHITECTURE_SCHEMA_VERSION, ArchitectureFactsV1, ArchitectureLevel, ArchitectureMapV1,
    ArchitecturePortraitV1, ArchitectureRuleV1, DEFAULT_PROPOSAL_LIMIT, DecisionOrigin,
    FactCitationV1, LIGHT_MODEL_MARK, NEAR_RULE_MIN_CASES, NEAR_RULE_MIN_PERCENT,
    ObservedDecisionV1, RULE_MIN_CASES, RuleBand, RuleChecker, RuleExceptionV1, UnmeasuredV1,
};
use ikore_contracts::loop_contract::{FailedCheckV1, LoopFailureDigestV1, LoopTrigger};
use ikore_sky::observatory::{ConstellationId, ConstellationType, StarKind, compute_section_base};
use ikore_sky::tools::{
    PreparedProposal, ProposalTool, ProposeConstellationRequest, ProposeStarItem,
    ProposeStarsRequest,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::architecture_graph::ProjectGraph;
use super::pipeline_defaults::{
    ARCHITECTURE_PORTRAIT, DEFAULT_LOOP_ROUNDS, DefaultAgentChoice, SKY_SUMMARY, enabled_in,
    model_allowed_in, publication_blocked, start_default_in_tx,
};
use super::pipeline_engine::{NodeAnswer, NodeClaim, agent_sky_key, now_text};
use super::sky_chart::consented_in;
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::pipeline_files::execution::{ExecutionTrigger, StartPipelineOutcome};

/// The setting that edits how many modules one batch of layer 3 summarizes.
pub const SUMMARY_BATCH_SETTING: &str = "sky_summary.max_modules";
/// Modules per batch of layer 3 until BB1 measures a better size.
pub const DEFAULT_SUMMARY_BATCH: u32 = 8;
/// The setting that edits how many proposals reach the developer's queue (`N275`).
pub const PROPOSAL_LIMIT_SETTING: &str = "architecture.proposal_limit";
/// A refused pattern comes back when its cases change by this share or its band changes
/// (`N275`). Provisional until BB1.
pub const REFUSAL_RELEVANT_CHANGE_PERCENT: u32 = 25;
/// Bytes of one document, and of all of them, the Teodolito reads.
const MAX_DOCUMENT_BYTES: usize = 16 * 1024;
const MAX_DOCUMENTS_BYTES: usize = 64 * 1024;
/// The portrait's Constellation (`N268`).
pub const HUB_PATH: &str = "hub/project-overview.md";
const HUB_TITLE: &str = "Project overview";
/// Batches that may leave a module out before layer 3 stops asking for it.
const MAX_SUMMARY_MISSES: u32 = 2;
/// Files of evidence an accepted decision names in its Context.
const MAX_EVIDENCE: usize = 3;

/// The developer's answer to one proposal (`N266`, `N270`, `N272`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalAnswer {
    /// A rule: it becomes a rule as it is.
    Accept,
    /// A near rule: a rule with its exceptions accepted.
    AcceptWithExceptions,
    /// A near rule: a rule whose exceptions are debt to fix.
    AcceptAsDebt,
    /// "This is chance, not a rule": it does not come back unless the evidence changes.
    Refuse,
    /// A divergence: the document is right, the code outside it is debt.
    DocumentWins,
    /// A divergence: the code is right; the decision records that it replaces the document.
    CodeWins,
    /// A divergence: neither becomes a rule.
    Neither,
}

impl ProposalAnswer {
    const fn as_db(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::AcceptWithExceptions => "accept_with_exceptions",
            Self::AcceptAsDebt => "accept_as_debt",
            Self::Refuse => "refuse",
            Self::DocumentWins => "document_wins",
            Self::CodeWins => "code_wins",
            Self::Neither => "neither",
        }
    }
}

/// The developer's answer to the portrait itself (`N266`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "answer")]
pub enum PortraitAnswer {
    Accept,
    /// The developer's own text replaces the map; it is written and committed like the layer.
    Adjust {
        map: ArchitectureMapV1,
    },
}

/// One proposal, as the review shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalView {
    pub id: String,
    pub rank: u32,
    pub level: ArchitectureLevel,
    pub band: RuleBand,
    pub divergence: bool,
    /// `queue` (the developer's queue), `more` (beyond the limit) or `fact` (stays a fact).
    pub queue: String,
    pub state: String,
    pub resolution: Option<String>,
    /// The Teodolito's decision with the app's own count.
    pub decision: ObservedDecisionV1,
    pub rule_id: Option<String>,
    pub commit_sha: Option<String>,
}

/// The latest portrait of a project and what waits for the developer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureReviewView {
    pub portrait_id: String,
    pub head_oid: String,
    pub map: Option<ArchitectureMapV1>,
    pub light_model: bool,
    pub review_state: String,
    pub hub_constellation: Option<String>,
    pub proposals: Vec<ProposalView>,
    /// What could not be measured, never shown as green (`N266`).
    pub gaps: Vec<UnmeasuredV1>,
    pub partial: bool,
}

/// What starting a step of layers 3 and 4 did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum StepStart {
    Started(String),
    /// A condition that never clears by itself: the charge pauses with the reason.
    Pause(String),
    /// Not now: the next pass tries again.
    Wait(String),
}

/// One module of layer 3: a component Constellation and its Stars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SummaryItem {
    pub id: String,
    pub path: String,
    pub region: String,
    pub title: String,
    pub stars: Vec<(String, String)>,
}

/// A host step that writes to Sky through its own tools.
pub(crate) struct HostWriter {
    app: std::sync::Arc<crate::sky_host::app::SkyApp>,
    step: crate::sky_host::app::PipelineSkyBinding,
    key: ikore_sky::tools::ExecutionId,
    calls: u32,
}

impl HostWriter {
    fn call(
        &mut self,
        tool: &str,
        arguments: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.calls += 1;
        ikore_sky::tools::dispatch_api_tool_call(
            self.app.transport().tools(),
            &self.step.transport.context,
            &self.step.transport.policy,
            &format!("host-{}", self.calls),
            tool,
            arguments,
        )
        .map_err(|error| error.error.message)
    }

    fn constellation(
        &mut self,
        request: ProposeConstellationRequest,
    ) -> Result<serde_json::Value, String> {
        let value = serde_json::to_value(request).map_err(|error| error.to_string())?;
        self.call("propose_constellation", &value)
    }

    /// Ensures a Constellation and returns its id and whether it already existed.
    pub(crate) fn ensure(
        &mut self,
        path: &str,
        constellation_type: ConstellationType,
        title: &str,
    ) -> Result<(ConstellationId, bool), String> {
        let response = self.constellation(ProposeConstellationRequest::Ensure {
            key: format!("ensure-{path}"),
            path: path.to_owned(),
            constellation_type,
            title: title.to_owned(),
            region: None,
        })?;
        let id = response
            .get("constellation")
            .and_then(serde_json::Value::as_str)
            .ok_or("Sky returned no Constellation.")?;
        let existed =
            response.get("status").and_then(serde_json::Value::as_str) != Some("prepared");
        Ok((ConstellationId(id.to_owned()), existed))
    }

    /// Replaces the prose of a section, from its current text when the file exists.
    pub(crate) fn set_prose(
        &mut self,
        id: &ConstellationId,
        path: &str,
        existed: bool,
        heading: &str,
        text: &str,
    ) -> Result<(), String> {
        let base = if existed {
            let response = self.constellation(ProposeConstellationRequest::Inspect {
                path: path.to_owned(),
                heading: Some(heading.to_owned()),
            })?;
            serde_json::from_value(
                response
                    .get("sectionBase")
                    .cloned()
                    .ok_or("Sky returned no section base.")?,
            )
            .map_err(|error| error.to_string())?
        } else {
            compute_section_base(id, heading, "")
        };
        self.constellation(ProposeConstellationRequest::SetProse {
            key: format!("{}-{heading}", id.0),
            constellation: id.clone(),
            heading: heading.to_owned(),
            section_base: base,
            text: text.to_owned(),
        })
        .map(|_| ())
    }

    pub(crate) fn discard(&self) {
        self.app.transport().tools().states().discard(&self.key);
    }

    /// Publishes what the step prepared and returns the files it wrote.
    pub(crate) fn publish(self, project_id: &str, root: &Path) -> Result<Vec<String>, String> {
        let published = self.app.publish_stage(project_id, root, &self.key);
        self.app.writer().flush();
        self.discard();
        published
            .map(|(_, report)| report.published_paths)
            .map_err(|error| error.error.message)
    }
}

/// The text of a section of a Constellation file, read without Sky (empty when absent).
pub(crate) fn section_text(root: &Path, relative_path: &str, heading: &str) -> String {
    let Ok(raw) = std::fs::read_to_string(root.join("observatory").join(relative_path)) else {
        return String::new();
    };
    let mut inside = false;
    let mut text = String::new();
    for line in raw.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            if inside {
                break;
            }
            inside = title.trim() == heading;
            continue;
        }
        if inside && !line.trim_start().starts_with("- [") && !line.starts_with("<!--") {
            text.push_str(line);
            text.push('\n');
        }
    }
    text.trim().to_owned()
}

/// One line of plain prose: list markers, headings, quotes and fences dropped, lines joined.
pub(crate) fn plain(text: &str) -> String {
    text.lines()
        .map(|line| {
            let line = line.trim();
            let line = line.trim_start_matches('#').trim_start_matches('>').trim();
            let line = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .or_else(|| line.strip_prefix("+ "))
                .unwrap_or(line);
            let digits = line.chars().take_while(char::is_ascii_digit).count();
            let line = if digits > 0 {
                line[digits..]
                    .strip_prefix(". ")
                    .or_else(|| line[digits..].strip_prefix(") "))
                    .unwrap_or(line)
            } else {
                line
            };
            line.trim_start_matches('|')
                .trim_end_matches('|')
                .trim()
                .to_owned()
        })
        .filter(|line| !line.is_empty() && !line.starts_with("```") && !line.starts_with("---"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The `Map` of the `hub`: the three levels and where to start, in paragraphs; the parts without
/// a graph and the light model are the app's own sentences, never left to the agent.
pub(crate) fn map_text(
    map: &ArchitectureMapV1,
    facts: &ArchitectureFactsV1,
    light: bool,
) -> String {
    let mut paragraphs = vec![
        format!("System. {}", plain(&map.system)),
        format!("Parts. {}", plain(&map.parts)),
    ];
    for unmeasured in &facts.unmeasured {
        paragraphs.push(format!("Part `{}`: {}", unmeasured.part, unmeasured.reason));
    }
    if facts.partial {
        paragraphs.push(
            "The import graph was still being resolved: the dependencies above may be incomplete."
                .to_owned(),
        );
    }
    paragraphs.push(format!("Modules. {}", plain(&map.modules)));
    paragraphs.push(format!(
        "Where to start reading. {}",
        plain(&map.start_here)
    ));
    if light {
        paragraphs.push(LIGHT_MODEL_MARK.to_owned());
    }
    paragraphs.join("\n\n")
}

/// The JSON object of an answer: the last fenced block, else the whole answer.
fn answer_json(raw: &str) -> &str {
    let mut found = None;
    let mut rest = raw;
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        let body_start = after.find('\n').map_or(after.len(), |line| line + 1);
        let body = &after[body_start..];
        let Some(end) = body.find("```") else {
            break;
        };
        found = Some(body[..end].trim());
        rest = &body[end + 3..];
    }
    found.unwrap_or_else(|| raw.trim())
}

fn kebab(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        })
}

fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A refused pattern is the same pattern when its fact is the same, whatever the order of its
/// lists.
pub(crate) fn fingerprint(citation: &FactCitationV1) -> String {
    let sorted = |list: &[String]| -> Vec<String> {
        let set: BTreeSet<String> = list.iter().map(|item| item.trim().to_owned()).collect();
        set.into_iter().collect()
    };
    let canonical = match citation {
        FactCitationV1::AllowedDependencies {
            scope,
            from,
            allowed,
        } => FactCitationV1::AllowedDependencies {
            scope: *scope,
            from: from.clone(),
            allowed: sorted(allowed),
        },
        FactCitationV1::Location { pattern, within } => FactCitationV1::Location {
            pattern: pattern.clone(),
            within: sorted(within)
                .into_iter()
                .map(|dir| dir.trim_end_matches('/').to_owned())
                .collect(),
        },
        FactCitationV1::DependencyOnlyIn { dependency, parts } => {
            FactCitationV1::DependencyOnlyIn {
                dependency: dependency.replace('-', "_").to_ascii_lowercase(),
                parts: sorted(parts),
            }
        }
        other => other.clone(),
    };
    let canonical = serde_json::to_vec(&canonical).unwrap_or_default();
    crate::orchestration::ContentSha256::of(&canonical)
        .as_str()
        .to_owned()
}

fn band_db(band: RuleBand) -> &'static str {
    match band {
        RuleBand::Rule => "rule",
        RuleBand::NearRule => "near_rule",
        RuleBand::Fact => "fact",
    }
}

fn band_of(value: &str) -> RuleBand {
    match value {
        "rule" => RuleBand::Rule,
        "near_rule" => RuleBand::NearRule,
        _ => RuleBand::Fact,
    }
}

fn level_db(level: ArchitectureLevel) -> &'static str {
    match level {
        ArchitectureLevel::System => "system",
        ArchitectureLevel::Parts => "parts",
        ArchitectureLevel::Modules => "modules",
    }
}

fn level_of(value: &str) -> ArchitectureLevel {
    match value {
        "system" => ArchitectureLevel::System,
        "parts" => ArchitectureLevel::Parts,
        _ => ArchitectureLevel::Modules,
    }
}

/// The proposal limit of a project: its setting, else the default (`N275`).
pub(crate) fn proposal_limit_in(db: &Connection, project_id: &str) -> Result<u32, Error> {
    Ok(PersistenceService::read_runtime_setting(
        db,
        &format!("{PROPOSAL_LIMIT_SETTING}.{project_id}"),
    )?
    .and_then(|value| value.trim().parse::<u32>().ok())
    .filter(|value| (1..=100).contains(value))
    .unwrap_or(DEFAULT_PROPOSAL_LIMIT))
}

/// How strong a model is, from its name: 3 strong, 2 middle, 1 light (`N265`).
pub(crate) fn tier(model: &str) -> u8 {
    let name = model.to_ascii_lowercase();
    let segments: Vec<&str> = name
        .split(|character: char| !character.is_ascii_alphanumeric())
        .collect();
    let has = |words: &[&str]| segments.iter().any(|segment| words.contains(segment));
    if has(&["haiku", "mini", "nano", "flash", "lite", "small"]) {
        1
    } else if has(&["opus", "pro", "ultra", "max"]) {
        3
    } else {
        2
    }
}

/// The strongest model the project allows on the Integrator's CLI, and whether it is light
/// (`N265`): the project's own list when it has one, else the CLI's catalog, else the
/// Integrator's model. By tier, then by output price when the catalog knows it.
pub(crate) fn strongest_model_in(
    db: &Connection,
    project_id: &str,
    choice: &DefaultAgentChoice,
) -> Result<(DefaultAgentChoice, bool), Error> {
    let allowed: Vec<String> = db
        .prepare(
            "SELECT model FROM project_allowed_models
              WHERE project_id=?1 AND lower(backend)=lower(?2) ORDER BY model",
        )?
        .query_map(params![project_id, choice.backend], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut candidates: Vec<(String, f64)> = if allowed.is_empty() {
        db.prepare(
            "SELECT e.model_id, COALESCE(e.output_cost_usd_per_million, 0)
               FROM cli_model_catalog_entries e
              WHERE e.snapshot_id=(SELECT id FROM cli_model_catalog_snapshots
                                    WHERE project_id=?1 AND lower(backend)=lower(?2)
                                    ORDER BY refreshed_at DESC, id DESC LIMIT 1)
                AND e.model_id<>''",
        )?
        .query_map(params![project_id, choice.backend], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<_, _>>()?
    } else {
        allowed.into_iter().map(|model| (model, 0.0)).collect()
    };
    let integrator_allowed =
        candidates.is_empty() || candidates.iter().any(|(model, _)| *model == choice.model);
    if integrator_allowed && !candidates.iter().any(|(model, _)| *model == choice.model) {
        candidates.push((choice.model.clone(), 0.0));
    }
    let best = candidates
        .into_iter()
        .max_by(|left, right| {
            tier(&left.0)
                .cmp(&tier(&right.0))
                .then(left.1.total_cmp(&right.1))
                .then((left.0 == choice.model).cmp(&(right.0 == choice.model)))
                .then(right.0.cmp(&left.0))
        })
        .map_or_else(|| choice.model.clone(), |(model, _)| model);
    let light = tier(&best) == 1;
    Ok((
        DefaultAgentChoice {
            backend: choice.backend.clone(),
            model: best,
        },
        light,
    ))
}

/// A decision of the Teodolito checked against the graph: the app's own numbers, or why not.
struct Checked {
    decision: ObservedDecisionV1,
    band: RuleBand,
    divergence: bool,
}

/// Whether the charge is still in `state`, paused or not: a stopped charge publishes nothing.
fn charge_in(db: &Connection, charge_id: &str, state: &str) -> Result<bool, Error> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_charges WHERE id=?1 AND state=?2)",
        params![charge_id, state],
        |row| row.get(0),
    )?)
}

fn rounds_used(db: &Connection, claim: &NodeClaim) -> Result<u32, Error> {
    Ok(db
        .query_row(
            "SELECT auto_rounds_used FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
            params![claim.execution_id, claim.agent.id.as_str()],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

fn digest(
    trigger: LoopTrigger,
    checks: Vec<FailedCheckV1>,
    error: Option<String>,
) -> LoopFailureDigestV1 {
    LoopFailureDigestV1 {
        trigger,
        failed_tests: checks,
        build_error: error,
        artifact_type_diff: None,
        reviewer_opinion: None,
        truncated: false,
    }
}

impl PersistenceService {
    pub(crate) fn host_writer(
        &self,
        project_id: &str,
        root: &Path,
        key: &str,
    ) -> Result<HostWriter, String> {
        let grant = crate::pipeline_files::sky_matrix::portrait_host_grant();
        let key = ikore_sky::tools::ExecutionId(key.to_owned());
        let app = crate::sky_host::app::sky_app(self.database_path());
        app.attach_persistence(self.clone());
        let step = app
            .prepare_pipeline_context(project_id, root, &key, &grant, None)
            .map_err(|error| error.error.message)?;
        app.open_pipeline_step(&step, None)
            .map_err(|error| error.error.message)?;
        Ok(HostWriter {
            app,
            step,
            key,
            calls: 0,
        })
    }

    // ---- Layer 3: the module summaries ------------------------------------------------------

    /// The modules layer 3 still has to summarize: component Constellations with Stars and an
    /// empty `Purpose`, neither summarized nor skipped by this charge, and left out by the
    /// summarizer fewer than twice. `None` when the Observatory cannot be read.
    pub(crate) fn summary_items(
        &self,
        charge_id: &str,
        root: &Path,
    ) -> Result<Option<Vec<SummaryItem>>, Error> {
        let done: BTreeSet<String> = self
            .connection()?
            .prepare(
                "SELECT constellation_id FROM project_charge_summaries
                  WHERE charge_id=?1 AND (state<>'missed' OR attempts>=?2)",
            )?
            .query_map(params![charge_id, MAX_SUMMARY_MISSES], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let Ok(snapshot) = ikore_sky::observatory::load_observatory_snapshot(root) else {
            return Ok(None);
        };
        let mut items: Vec<SummaryItem> = snapshot
            .constellations
            .iter()
            .filter(|constellation| {
                constellation.constellation_type == ConstellationType::Component
            })
            .filter(|constellation| !constellation.stars.is_empty())
            .filter(|constellation| !done.contains(&constellation.id.0))
            .filter(|constellation| {
                section_text(root, &constellation.relative_path, "Purpose").is_empty()
            })
            .map(|constellation| SummaryItem {
                id: constellation.id.0.clone(),
                path: constellation.relative_path.clone(),
                region: constellation.region.clone().unwrap_or_default(),
                title: constellation.title.clone(),
                stars: constellation
                    .stars
                    .iter()
                    .map(|star| {
                        (
                            serde_json::to_value(star.kind)
                                .ok()
                                .and_then(|value| value.as_str().map(str::to_owned))
                                .unwrap_or_default(),
                            star.text.clone(),
                        )
                    })
                    .collect(),
            })
            .collect();
        items.sort_by(|left, right| left.path.cmp(&right.path));
        Ok(Some(items))
    }

    /// Modules one batch of layer 3 takes.
    pub(crate) fn summary_batch_size(&self) -> Result<usize, Error> {
        Ok(
            Self::read_runtime_setting(&*self.connection()?, SUMMARY_BATCH_SETTING)?
                .and_then(|value| value.trim().parse::<u32>().ok())
                .filter(|value| (1..=32).contains(value))
                .unwrap_or(DEFAULT_SUMMARY_BATCH) as usize,
        )
    }

    /// Starts a batch of layer 3 while the charge runs in it; the reason when it cannot.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_summary_step(
        &self,
        charge_id: &str,
        project_id: &str,
        branch: &str,
        choice: &DefaultAgentChoice,
        may_exceed_quota: bool,
        items: &[SummaryItem],
    ) -> Result<StepStart, Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let running: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_charges
                WHERE id=?1 AND paused=0 AND state='layer_3')",
            [charge_id],
            |row| row.get(0),
        )?;
        if !running {
            return Ok(StepStart::Wait("The charge is not running.".into()));
        }
        if !enabled_in(&tx, project_id, SKY_SUMMARY)? {
            return Ok(StepStart::Pause(
                "The module summaries are turned off in this project.".into(),
            ));
        }
        if !model_allowed_in(&tx, project_id, SKY_SUMMARY, choice)? {
            return Ok(StepStart::Pause(
                "This project no longer allows the model the charge started with.".into(),
            ));
        }
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        let input = serde_json::json!({ "charge": charge_id, "constellations": ids }).to_string();
        let started = start_default_in_tx(
            &tx,
            project_id,
            SKY_SUMMARY,
            Some(choice),
            Some(branch),
            may_exceed_quota,
            ExecutionTrigger::Manual,
            Some(&input),
            &now,
        )?;
        let StartPipelineOutcome::Started { execution_id, .. } = started.outcome else {
            return Ok(StepStart::Wait(
                "The module summaries could not start.".into(),
            ));
        };
        tx.execute(
            "INSERT INTO project_charge_steps(charge_id, seq, phase, execution_id, items_json, state,
                 created_at)
             VALUES(?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM project_charge_steps
                          WHERE charge_id=?1), 'layer_3', ?2, ?3, 'running', ?4)",
            params![
                charge_id,
                execution_id,
                serde_json::to_string(&items).map_err(|error| Error::Runtime(error.to_string()))?,
                now
            ],
        )?;
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(StepStart::Started(execution_id))
    }

    fn step_items(&self, execution_id: &str) -> Result<Option<(String, Vec<SummaryItem>)>, Error> {
        let row: Option<(String, String)> = self
            .connection()?
            .query_row(
                "SELECT charge_id, items_json FROM project_charge_steps
                  WHERE execution_id=?1 AND phase='layer_3'",
                [execution_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        row.map(|(charge, json)| {
            serde_json::from_str(&json)
                .map(|items| (charge, items))
                .map_err(|error| Error::Runtime(error.to_string()))
        })
        .transpose()
    }

    /// The modules of a batch and their Stars, for the summarizer's prompt.
    pub(crate) fn sky_summary_context(&self, claim: &NodeClaim) -> Result<Option<String>, Error> {
        let Some((_, items)) = self.step_items(&claim.execution_id)? else {
            return Ok(None);
        };
        let mut text = String::new();
        for item in &items {
            // The Purpose is empty: its section base is known without spending a query.
            let base = compute_section_base(&ConstellationId(item.id.clone()), "Purpose", "");
            text.push_str(&format!(
                "### `{}` (`observatory/{}`)\n- Title: {}\n- Region: `{}`\n- Purpose sectionBase: `{}`\n- Stars:\n",
                item.id, item.path, item.title, item.region, base.0
            ));
            for (kind, star) in &item.stars {
                text.push_str(&format!("  - ({kind}) {star}\n"));
            }
            text.push('\n');
        }
        Ok(Some(text))
    }

    /// The host's verdict on a batch of summaries: each module got a `Purpose` or was skipped
    /// with a reason; the rest goes back through the loop. What is valid publishes.
    pub(crate) fn sky_summary_settle(
        &self,
        claim: &NodeClaim,
        raw: String,
        terminal_run_id: Option<String>,
    ) -> NodeAnswer {
        match self.settle_summary(claim, &raw) {
            Ok(None) => NodeAnswer::Answered {
                raw,
                terminal_run_id,
            },
            Ok(Some(back)) => NodeAnswer::Rejected {
                trigger: LoopTrigger::HostCheckFailed,
                digest: back,
                terminal_run_id,
            },
            Err(error) => NodeAnswer::Failed {
                error: format!("The module summaries could not be published: {error}"),
                terminal_run_id,
            },
        }
    }

    fn settle_summary(
        &self,
        claim: &NodeClaim,
        raw: &str,
    ) -> Result<Option<LoopFailureDigestV1>, Error> {
        let key = agent_sky_key(&claim.execution_id, claim.agent.id.as_str());
        let app = crate::sky_host::app::existing_sky_app(self.database_path());
        let discard = || {
            if let Some(app) = &app {
                app.transport().tools().states().discard(&key);
            }
        };
        if !consented_in(&*self.connection()?, &claim.project_id)? {
            discard();
            return Err(Error::Validation(
                "The onboarding consent was revoked: nothing was published.".into(),
            ));
        }
        let Some((charge, items)) = self.step_items(&claim.execution_id)? else {
            discard();
            return Ok(None);
        };
        // A stop that landed while the summarizer worked publishes nothing.
        if !charge_in(&*self.connection()?, &charge, "layer_3")? {
            discard();
            return Err(Error::Validation(
                "The charge stopped: nothing was published.".into(),
            ));
        }
        let branch: String = self.connection()?.query_row(
            "SELECT branch_ref FROM project_charges WHERE id=?1",
            [&charge],
            |row| row.get(0),
        )?;
        if let Some(error) =
            publication_blocked(self, &claim.execution_id, &claim.project_id, &branch)?
        {
            discard();
            return Err(Error::Validation(error));
        }
        let wanted: BTreeSet<&str> = items.iter().map(|item| item.id.as_str()).collect();
        let prepared = app
            .as_ref()
            .and_then(|app| app.transport().tools().states().prepared(&key).ok())
            .unwrap_or_default();
        let mut written: BTreeSet<String> = BTreeSet::new();
        for proposal in &prepared {
            if let PreparedProposal::ProposeConstellation {
                key: proposal_key,
                request: ProposeConstellationRequest::SetProse { heading, .. },
                constellation,
                ..
            } = proposal
            {
                if heading == "Purpose" && wanted.contains(constellation.0.as_str()) {
                    written.insert(constellation.0.clone());
                } else if let Some(app) = &app {
                    app.transport()
                        .tools()
                        .states()
                        .remove_prepared(&key, ProposalTool::ProposeConstellation, proposal_key)
                        .map_err(|error| Error::Runtime(error.error.message.clone()))?;
                }
            }
        }
        let skipped: BTreeSet<String> = raw
            .lines()
            .filter_map(|line| {
                let line = line
                    .trim()
                    .trim_start_matches(['-', '*', ' '])
                    .trim_matches('`');
                let (id, _) = line.split_once(": skipped")?;
                Some(id.trim().trim_matches('`').to_owned())
            })
            .collect();
        let missing: Vec<&SummaryItem> = items
            .iter()
            .filter(|item| !written.contains(&item.id) && !skipped.contains(&item.id))
            .collect();
        if !missing.is_empty()
            && rounds_used(&*self.connection()?, claim)? < u32::from(DEFAULT_LOOP_ROUNDS)
        {
            return Ok(Some(digest(
                LoopTrigger::HostCheckFailed,
                missing
                    .iter()
                    .map(|item| FailedCheckV1 {
                        name: item.id.clone(),
                        message: "No valid Purpose reached the host for this Constellation. Call propose_constellation with op set_prose on heading Purpose with the sectionBase the input gives, or end with `<id>: skipped: <reason>`; Sky's answer to your earlier call says what it refused.".to_owned(),
                    })
                    .collect(),
                None,
            )));
        }
        let mut paths = Vec::new();
        if let Some(app) = &app {
            if !written.is_empty() {
                if !consented_in(&*self.connection()?, &claim.project_id)? {
                    discard();
                    return Err(Error::Validation(
                        "The onboarding consent was revoked: nothing was published.".into(),
                    ));
                }
                let root = self.project_workspace_path(&claim.project_id)?;
                paths = app
                    .publish_stage(&claim.project_id, &root, &key)
                    .map_err(|error| Error::Runtime(error.error.message.clone()))?
                    .1
                    .published_paths;
            }
            app.writer().flush();
            discard();
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !charge_in(&tx, &charge, "layer_3")? {
            return Ok(None);
        }
        for path in &paths {
            tx.execute(
                "INSERT OR IGNORE INTO project_charge_paths(charge_id, layer, path) VALUES(?1, 3, ?2)",
                params![charge, path],
            )?;
        }
        // A summarized or skipped module is not asked again by this charge; one left out is
        // asked again, at most twice.
        for item in &items {
            let state = if written.contains(&item.id) {
                "summarized"
            } else if skipped.contains(&item.id) {
                "skipped"
            } else {
                "missed"
            };
            tx.execute(
                "INSERT INTO project_charge_summaries(charge_id, constellation_id, execution_id,
                     state)
                 VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(charge_id, constellation_id) DO UPDATE SET
                   execution_id=excluded.execution_id, state=excluded.state,
                   attempts=project_charge_summaries.attempts + 1",
                params![charge, item.id, claim.execution_id, state],
            )?;
        }
        tx.commit()?;
        Ok(None)
    }

    // ---- Layer 4: the facts and the Teodolito -----------------------------------------------

    /// The facts of the project as the app computes them now, without tokens.
    pub(crate) fn architecture_graph(
        &self,
        project_id: &str,
    ) -> Result<Option<ProjectGraph>, Error> {
        let Some(rows) = self.checkout_generation_rows(project_id)? else {
            return Ok(None);
        };
        let root = self.project_workspace_path(project_id)?;
        let db = self.connection()?;
        ProjectGraph::read(&db, project_id, &root, &rows).map(Some)
    }

    /// Starts the Teodolito for the charge, with the facts computed now; the reason when not.
    pub(crate) fn start_portrait_step(
        &self,
        charge_id: &str,
        project_id: &str,
        branch: &str,
        choice: &DefaultAgentChoice,
        light: bool,
        may_exceed_quota: bool,
    ) -> Result<StepStart, Error> {
        let Some(graph) = self.architecture_graph(project_id)? else {
            return Ok(StepStart::Pause(
                "Sky has no index of this branch; the charge waits for it.".into(),
            ));
        };
        let root = self.project_workspace_path(project_id)?;
        let facts = graph.facts(&root);
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let running: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_charges
                WHERE id=?1 AND paused=0 AND state='layer_4')",
            [charge_id],
            |row| row.get(0),
        )?;
        if !running {
            return Ok(StepStart::Wait("The charge is not running.".into()));
        }
        if !enabled_in(&tx, project_id, ARCHITECTURE_PORTRAIT)? {
            return Ok(StepStart::Pause(
                "The architecture portrait is turned off in this project.".into(),
            ));
        }
        if !model_allowed_in(&tx, project_id, ARCHITECTURE_PORTRAIT, choice)? {
            return Ok(StepStart::Pause(
                "This project no longer allows the model the charge pinned for the Teodolito."
                    .into(),
            ));
        }
        let portrait = Uuid::new_v4().to_string();
        let input = serde_json::json!({ "charge": charge_id, "portrait": portrait }).to_string();
        let started = start_default_in_tx(
            &tx,
            project_id,
            ARCHITECTURE_PORTRAIT,
            Some(choice),
            Some(branch),
            may_exceed_quota,
            ExecutionTrigger::Manual,
            Some(&input),
            &now,
        )?;
        let StartPipelineOutcome::Started { execution_id, .. } = started.outcome else {
            return Ok(StepStart::Wait(
                "The architecture portrait could not start.".into(),
            ));
        };
        tx.execute(
            "INSERT INTO project_charge_steps(charge_id, seq, phase, execution_id, items_json, state,
                 created_at)
             VALUES(?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM project_charge_steps
                          WHERE charge_id=?1), 'layer_4', ?2, '[]', 'running', ?3)",
            params![charge_id, execution_id, now],
        )?;
        tx.execute(
            "INSERT INTO architecture_portraits(id, project_id, charge_id, execution_id, branch_ref,
                 head_oid, facts_json, backend, model, light, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                portrait,
                project_id,
                charge_id,
                execution_id,
                branch,
                facts.head_oid,
                serde_json::to_string(&facts).map_err(|error| Error::Runtime(error.to_string()))?,
                choice.backend,
                choice.model,
                light,
                now
            ],
        )?;
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(StepStart::Started(execution_id))
    }

    fn portrait_of(&self, execution_id: &str) -> Result<Option<PortraitRow>, Error> {
        portrait_row(&*self.connection()?, "execution_id", execution_id)
    }

    /// The Teodolito's prompt: the facts, the summaries and the documents, read only.
    pub(crate) fn portrait_context(&self, claim: &NodeClaim) -> Result<Option<String>, Error> {
        let Some(portrait) = self.portrait_of(&claim.execution_id)? else {
            return Ok(None);
        };
        let root = self.project_workspace_path(&claim.project_id)?;
        let limit = proposal_limit_in(&*self.connection()?, &claim.project_id)?;
        let mut text = format!(
            "### Facts (computed by the app; counts are by source file)\n```json\n{}\n```\n\n",
            serde_json::to_string_pretty(&portrait.facts).unwrap_or_default()
        );
        text.push_str("### Module summaries\n");
        if let Ok(snapshot) = ikore_sky::observatory::load_observatory_snapshot(&root) {
            for constellation in snapshot.constellations.iter().filter(|constellation| {
                constellation.constellation_type == ConstellationType::Component
            }) {
                let purpose = section_text(&root, &constellation.relative_path, "Purpose");
                if !purpose.is_empty() {
                    text.push_str(&format!(
                        "- `{}` (Region `{}`): {}\n",
                        constellation.title,
                        constellation.region.as_deref().unwrap_or("-"),
                        plain(&purpose)
                    ));
                }
            }
        }
        text.push_str("\n### Documents of the repository (read only)\n");
        let mut budget = MAX_DOCUMENTS_BYTES;
        for document in &portrait.facts.documents {
            let Ok(raw) = std::fs::read_to_string(root.join(&document.path)) else {
                continue;
            };
            let mut body: String = raw.chars().take(MAX_DOCUMENT_BYTES.min(budget)).collect();
            if body.len() < raw.len() {
                body.push_str("\n[... truncated]");
            }
            budget = budget.saturating_sub(body.len());
            let body = ikore_text_policy::secret_redactor::redact_secrets(&body)
                .map(|result| result.text)
                .unwrap_or_default();
            text.push_str(&format!(
                "#### `{}`\n```text\n{}\n```\n",
                document.path, body
            ));
            if budget == 0 {
                break;
            }
        }
        text.push_str(&format!(
            "\n### Limits\nThe app keeps at most {limit} proposals in the developer's queue, by level (system, parts, modules), then by reach and evidence. A rule needs at least {RULE_MIN_CASES} cases and no exception; a near rule at least {NEAR_RULE_MIN_CASES} cases and {NEAR_RULE_MIN_PERCENT}% of them (provisional cuts); below that a pattern stays a fact in the portrait.\n"
        ));
        // A portrait outside a charge updates only what changed, or one part (`N274`, `N281`).
        let scope: Option<(Option<String>, String)> = self
            .connection()?
            .query_row(
                "SELECT part, changes_json FROM architecture_portrait_scopes WHERE portrait_id=?1",
                [&portrait.id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((part, changes)) = scope {
            let current = self
                .architecture_review(&claim.project_id)?
                .and_then(|review| review.map);
            text.push_str("\n### Scope\n");
            match part {
                Some(part) => text.push_str(&format!(
                    "Portray only the part `{part}`: rewrite what the map says about it, keep the rest as it is, and propose only decisions about it.\n"
                )),
                None => text.push_str(&format!(
                    "Update only what changed since the last portrait ({}); keep the rest of the map as it is.\n",
                    serde_json::from_str::<Vec<String>>(&changes)
                        .unwrap_or_default()
                        .join("; ")
                )),
            }
            if let Some(current) = current {
                text.push_str(&format!(
                    "The current map:\n```json\n{}\n```\n",
                    serde_json::to_string_pretty(&current).unwrap_or_default()
                ));
            }
        }
        Ok(Some(text))
    }

    /// The host's verdict on the Teodolito's answer (`N269`): a valid portrait, every cited fact
    /// counted again; what does not match goes back through the loop. Then the map goes to the
    /// `hub` and the proposals to the review.
    pub(crate) fn portrait_settle(
        &self,
        claim: &NodeClaim,
        raw: String,
        terminal_run_id: Option<String>,
    ) -> NodeAnswer {
        match self.settle_portrait(claim, &raw) {
            Ok(None) => NodeAnswer::Answered {
                raw,
                terminal_run_id,
            },
            Ok(Some(back)) => NodeAnswer::Rejected {
                trigger: back.trigger,
                digest: back,
                terminal_run_id,
            },
            Err(error) => NodeAnswer::Failed {
                error: format!("The portrait could not be published: {error}"),
                terminal_run_id,
            },
        }
    }

    fn settle_portrait(
        &self,
        claim: &NodeClaim,
        raw: &str,
    ) -> Result<Option<LoopFailureDigestV1>, Error> {
        if !consented_in(&*self.connection()?, &claim.project_id)? {
            return Err(Error::Validation(
                "The onboarding consent was revoked: nothing was published.".into(),
            ));
        }
        let Some(portrait) = self.portrait_of(&claim.execution_id)? else {
            return Ok(None);
        };
        // A portrait resumed after it was written publishes nothing twice.
        if portrait.map.is_some() {
            return Ok(None);
        }
        // A stop that landed while the Teodolito worked publishes nothing.
        let stopped = |db: &Connection| -> Result<bool, Error> {
            Ok(match &portrait.charge_id {
                Some(charge) => !charge_in(db, charge, "layer_4")?,
                None => false,
            })
        };
        if stopped(&*self.connection()?)? {
            return Err(Error::Validation(
                "The charge stopped: nothing was published.".into(),
            ));
        }
        if let Some(error) = publication_blocked(
            self,
            &claim.execution_id,
            &claim.project_id,
            &portrait.branch,
        )? {
            return Err(Error::Validation(error));
        }
        let more_rounds =
            rounds_used(&*self.connection()?, claim)? < u32::from(DEFAULT_LOOP_ROUNDS);
        let answer: ArchitecturePortraitV1 = match serde_json::from_str(answer_json(raw)) {
            Ok(answer) => answer,
            Err(error) if more_rounds => {
                return Ok(Some(digest(
                    LoopTrigger::InvalidArtifact,
                    Vec::new(),
                    Some(format!(
                        "The answer is not the portrait's JSON object: {error}. Answer with one ```json block holding {{\"map\": ..., \"decisions\": [...]}}."
                    )),
                )));
            }
            Err(error) => {
                return Err(Error::Validation(format!(
                    "The Teodolito's answer is not a portrait: {error}"
                )));
            }
        };
        let graph = self
            .architecture_graph(&claim.project_id)?
            .ok_or_else(|| Error::Validation("Sky has no index of this branch.".into()))?;
        let root = self.project_workspace_path(&claim.project_id)?;
        let (checked, failures) =
            check_decisions(&graph, &portrait.facts, &root, &answer.decisions);
        if !failures.is_empty() && more_rounds {
            return Ok(Some(digest(LoopTrigger::HostCheckFailed, failures, None)));
        }
        // The map, written by the app into the hub through Sky's own validation.
        let text = map_text(&answer.map, &portrait.facts, portrait.light);
        let mut writer = self
            .host_writer(
                &claim.project_id,
                &root,
                &format!("portrait:{}", portrait.id),
            )
            .map_err(Error::Runtime)?;
        let written = (|| -> Result<ConstellationId, String> {
            let (hub, existed) = writer.ensure(HUB_PATH, ConstellationType::Hub, HUB_TITLE)?;
            writer.set_prose(
                &hub,
                HUB_PATH,
                existed,
                "Purpose",
                &plain(&answer.map.system),
            )?;
            writer.set_prose(&hub, HUB_PATH, existed, "Map", &text)?;
            Ok(hub)
        })();
        let hub = match written {
            Ok(hub) => hub,
            Err(message) => {
                writer.discard();
                if more_rounds {
                    return Ok(Some(digest(
                        LoopTrigger::InvalidArtifact,
                        Vec::new(),
                        Some(format!(
                            "Sky refused the portrait's text: {message}. Write plain English sentences, without lists or headings."
                        )),
                    )));
                }
                return Err(Error::Validation(format!(
                    "Sky refused the portrait: {message}"
                )));
            }
        };
        if !consented_in(&*self.connection()?, &claim.project_id)? || stopped(&*self.connection()?)?
        {
            writer.discard();
            return Err(Error::Validation(
                "The consent was revoked or the charge stopped: nothing was published.".into(),
            ));
        }
        let paths = writer
            .publish(&claim.project_id, &root)
            .map_err(Error::Runtime)?;
        let limit = proposal_limit_in(&*self.connection()?, &claim.project_id)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if stopped(&tx)? {
            return Ok(None);
        }
        if let Some(charge) = &portrait.charge_id {
            for path in &paths {
                tx.execute(
                    "INSERT OR IGNORE INTO project_charge_paths(charge_id, layer, path) VALUES(?1, 4, ?2)",
                    params![charge, path],
                )?;
            }
        } else {
            // A portrait outside a charge commits its own files (the lane's pass).
            for path in &paths {
                tx.execute(
                    "INSERT OR IGNORE INTO architecture_portrait_paths(portrait_id, path) VALUES(?1, ?2)",
                    params![portrait.id, path],
                )?;
            }
        }
        tx.execute(
            "UPDATE architecture_portraits SET map_json=?2, hub_constellation=?3 WHERE id=?1",
            params![
                portrait.id,
                serde_json::to_string(&answer.map)
                    .map_err(|error| Error::Runtime(error.to_string()))?,
                hub.0
            ],
        )?;
        record_proposals(&tx, &portrait, checked, limit)?;
        tx.commit()?;
        Ok(None)
    }

    // ---- The review ---------------------------------------------------------------------------

    /// The latest portrait of the project, its proposals and its gaps.
    pub fn architecture_review(
        &self,
        project_id: &str,
    ) -> Result<Option<ArchitectureReviewView>, Error> {
        let db = self.connection()?;
        let id: Option<String> = db
            .query_row(
                "SELECT id FROM architecture_portraits WHERE project_id=?1 AND map_json IS NOT NULL
                  ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [project_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(id) = id else {
            return Ok(None);
        };
        let Some(portrait) = portrait_row(&db, "id", &id)? else {
            return Ok(None);
        };
        let proposals = proposals_of(&db, &portrait.id)?;
        Ok(Some(ArchitectureReviewView {
            portrait_id: portrait.id,
            head_oid: portrait.facts.head_oid.clone(),
            map: portrait.map,
            light_model: portrait.light,
            review_state: portrait.review_state,
            hub_constellation: portrait.hub,
            proposals,
            gaps: portrait.facts.unmeasured.clone(),
            partial: portrait.facts.partial,
        }))
    }

    /// The developer reviews the portrait itself (`N266`): accept it, or replace the map with
    /// their own text, written into the `hub` and committed in their name like the layer.
    pub async fn review_architecture_portrait(
        &self,
        portrait_id: &str,
        answer: PortraitAnswer,
    ) -> Result<(), Error> {
        let portrait = portrait_row(&*self.connection()?, "id", portrait_id)?
            .ok_or_else(|| Error::NotFound("No such portrait.".into()))?;
        if portrait.map.is_none() {
            return Err(Error::Validation("The portrait is not written yet.".into()));
        }
        if portrait.review_state != "pending" {
            return Err(Error::Validation(
                "This portrait was already reviewed.".into(),
            ));
        }
        let now = now_text(self);
        let PortraitAnswer::Adjust { map } = answer else {
            self.connection()?.execute(
                "UPDATE architecture_portraits SET review_state='accepted', reviewed_at=?2
                  WHERE id=?1 AND review_state='pending'",
                params![portrait_id, now],
            )?;
            return Ok(());
        };
        let root = self.project_workspace_path(&portrait.project_id)?;
        let in_git = root.ancestors().any(|dir| dir.join(".git").exists());
        if in_git && super::pipeline_defaults::checkout_branch(&root) != portrait.branch {
            return Err(Error::Validation(format!(
                "Check out `{}` to adjust the portrait; it was made there.",
                portrait.branch
            )));
        }
        let lock = self.git_locks().lock_for(&portrait.project_id);
        let _guard = lock
            .acquire(crate::git_tool::admission::Priority::Requested)
            .await;
        let text = map_text(&map, &portrait.facts, portrait.light);
        let mut writer = self
            .host_writer(
                &portrait.project_id,
                &root,
                &format!("portrait-review:{portrait_id}"),
            )
            .map_err(Error::Runtime)?;
        let written = (|| -> Result<(), String> {
            let (hub, existed) = writer.ensure(HUB_PATH, ConstellationType::Hub, HUB_TITLE)?;
            writer.set_prose(&hub, HUB_PATH, existed, "Purpose", &plain(&map.system))?;
            writer.set_prose(&hub, HUB_PATH, existed, "Map", &text)
        })();
        if let Err(message) = written {
            writer.discard();
            return Err(Error::Validation(format!(
                "Sky refused the portrait: {message}"
            )));
        }
        let files: Vec<String> = writer
            .publish(&portrait.project_id, &root)
            .map_err(Error::Runtime)?
            .into_iter()
            .filter(|path| path.starts_with("observatory/"))
            .collect();
        let trailer = format!("Ikore-Portrait: {portrait_id} review");
        let sha = if in_git && !files.is_empty() {
            match self
                .commit_paths(
                    &portrait.project_id,
                    &root,
                    Some(&portrait.branch),
                    &files,
                    &format!("Sky: adjust the architecture portrait\n\n{trailer}\n"),
                    &format!("ikore-portrait-{portrait_id}"),
                )
                .await
                .map_err(Error::Runtime)?
            {
                super::pipeline_actions::PathCommit::Committed { sha, .. } => Some(sha),
                super::pipeline_actions::PathCommit::Nothing => None,
                super::pipeline_actions::PathCommit::Hook(output) => {
                    return Err(Error::Validation(format!(
                        "A commit hook refused the portrait: {output}"
                    )));
                }
            }
        } else {
            None
        };
        self.connection()?.execute(
            "UPDATE architecture_portraits SET map_json=?2, review_state='adjusted', review_commit=?3,
                 reviewed_at=?4
              WHERE id=?1 AND review_state='pending'",
            params![
                portrait_id,
                serde_json::to_string(&map).map_err(|error| Error::Runtime(error.to_string()))?,
                sha,
                now
            ],
        )?;
        Ok(())
    }

    /// Edits the limit of proposals in the developer's queue (`N275`).
    pub fn set_architecture_proposal_limit(
        &self,
        project_id: &str,
        limit: u32,
    ) -> Result<(), Error> {
        if !(1..=100).contains(&limit) {
            return Err(Error::Validation(
                "The limit is between 1 and 100 proposals.".into(),
            ));
        }
        let db = self.connection()?;
        db.execute(
            "INSERT INTO runtime_settings(key, value, updated_at) VALUES(?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
            params![
                format!("{PROPOSAL_LIMIT_SETTING}.{project_id}"),
                limit.to_string(),
                now_text(self)
            ],
        )?;
        Ok(())
    }

    /// The accepted rules of a project, the only input of the rule engine and of the Forge's
    /// "Check the plan" (`N271`).
    pub fn architecture_rules(&self, project_id: &str) -> Result<Vec<ArchitectureRuleV1>, Error> {
        let db = self.connection()?;
        let rows: Vec<String> = db
            .prepare(
                "SELECT rule_json FROM architecture_rules WHERE project_id=?1 AND state='active'
                  ORDER BY created_at, id",
            )?
            .query_map([project_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|json| {
                serde_json::from_str(&json).map_err(|error| Error::Runtime(error.to_string()))
            })
            .collect()
    }

    /// The developer corrects the text of a pending proposal (`N266`): only its words change.
    pub fn adjust_architecture_proposal(
        &self,
        proposal_id: &str,
        title: &str,
        statement: &str,
    ) -> Result<(), Error> {
        if title.trim().is_empty() || statement.trim().is_empty() {
            return Err(Error::Validation(
                "A decision needs a title and a statement.".into(),
            ));
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let json: Option<String> = tx
            .query_row(
                "SELECT decision_json FROM architecture_proposals WHERE id=?1 AND state='pending'",
                [proposal_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(json) = json else {
            return Err(Error::Validation(
                "Only a pending proposal can be adjusted.".into(),
            ));
        };
        let mut decision: ObservedDecisionV1 =
            serde_json::from_str(&json).map_err(|error| Error::Runtime(error.to_string()))?;
        decision.title = title.trim().to_owned();
        decision.statement = statement.trim().to_owned();
        tx.execute(
            "UPDATE architecture_proposals SET decision_json=?2 WHERE id=?1",
            params![
                proposal_id,
                serde_json::to_string(&decision)
                    .map_err(|error| Error::Runtime(error.to_string()))?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The developer answers one proposal (`N266`). Accepting writes the `decision`
    /// Constellation and its Star of evidence, commits exactly those files on the portrait's
    /// branch in the developer's name, and records the rule (`N273`); refusing remembers the
    /// pattern with its evidence (`N275`).
    pub async fn answer_architecture_proposal(
        &self,
        proposal_id: &str,
        answer: ProposalAnswer,
    ) -> Result<(), Error> {
        let proposal = {
            let db = self.connection()?;
            proposal_row(&db, proposal_id)?
        }
        .ok_or_else(|| Error::NotFound("No such proposal.".into()))?;
        if proposal.state != "pending" {
            return Err(Error::Validation(
                "This proposal was already answered.".into(),
            ));
        }
        let allowed: &[ProposalAnswer] = if proposal.divergence {
            &[
                ProposalAnswer::DocumentWins,
                ProposalAnswer::CodeWins,
                ProposalAnswer::Neither,
            ]
        } else {
            match proposal.band {
                RuleBand::Rule => &[ProposalAnswer::Accept, ProposalAnswer::Refuse],
                RuleBand::NearRule => &[
                    ProposalAnswer::AcceptWithExceptions,
                    ProposalAnswer::AcceptAsDebt,
                    ProposalAnswer::Refuse,
                ],
                RuleBand::Fact => &[],
            }
        };
        if !allowed.contains(&answer) {
            return Err(Error::Validation(format!(
                "This proposal takes one of: {}.",
                allowed
                    .iter()
                    .map(|answer| answer.as_db())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        let now = now_text(self);
        // One answer at a time per project, in the project's Git queue: an accept and a refusal
        // never interleave.
        let lock = self.git_locks().lock_for(&proposal.project_id);
        let _guard = lock
            .acquire(crate::git_tool::admission::Priority::Requested)
            .await;
        if matches!(answer, ProposalAnswer::Refuse | ProposalAnswer::Neither) {
            let written: bool = self.connection()?.query_row(
                "SELECT EXISTS(SELECT 1 FROM architecture_decision_paths WHERE proposal_id=?1)",
                [proposal_id],
                |row| row.get(0),
            )?;
            if written {
                return Err(Error::Validation(
                    "This decision is already written in observatory/: finish accepting it first."
                        .into(),
                ));
            }
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = tx.execute(
                "UPDATE architecture_proposals SET state=?2, resolution=?3, decided_at=?4
                  WHERE id=?1 AND state='pending'",
                params![
                    proposal_id,
                    if answer == ProposalAnswer::Refuse {
                        "refused"
                    } else {
                        "neither"
                    },
                    answer.as_db(),
                    now
                ],
            )?;
            if changed == 1 {
                tx.execute(
                    "INSERT INTO architecture_refusals(project_id, fingerprint, band, cases, refused_at)
                     VALUES(?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(project_id, fingerprint) DO UPDATE SET band=excluded.band,
                       cases=excluded.cases, refused_at=excluded.refused_at",
                    params![
                        proposal.project_id,
                        proposal.fingerprint,
                        band_db(proposal.band),
                        proposal.decision.cases,
                        now
                    ],
                )?;
            }
            tx.commit()?;
            return Ok(());
        }
        let portrait = {
            let db = self.connection()?;
            portrait_row(&db, "id", &proposal.portrait_id)?
        }
        .ok_or_else(|| Error::NotFound("The proposal's portrait is gone.".into()))?;
        let root = self.project_workspace_path(&proposal.project_id)?;
        let checkout = super::pipeline_defaults::checkout_branch(&root);
        let in_git = root.ancestors().any(|dir| dir.join(".git").exists());
        if in_git && checkout != portrait.branch {
            return Err(Error::Validation(format!(
                "Check out `{}` to accept this decision; the portrait was made there.",
                portrait.branch
            )));
        }
        let trailer = format!("Ikore-Architecture: {proposal_id}");
        // Read again under the queue: an answer that landed meanwhile wins.
        let still_pending = proposal_row(&*self.connection()?, proposal_id)?
            .is_some_and(|row| row.state == "pending");
        if !still_pending {
            return Err(Error::Validation(
                "This proposal was already answered.".into(),
            ));
        }
        // The Constellation's path is recorded before it is written: a retry after a crash
        // writes the same file, never a second one.
        let recorded: Vec<String> = self
            .connection()?
            .prepare(
                "SELECT path FROM architecture_decision_paths WHERE proposal_id=?1 ORDER BY path",
            )?
            .query_map([proposal_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let note = recorded
            .iter()
            .find(|path| path.starts_with("observatory/decisions/"))
            .map(|path| path.trim_start_matches("observatory/").to_owned());
        let (constellation, paths) = match note {
            Some(note) if root.join("observatory").join(&note).is_file() => (None, recorded),
            note => {
                let note = note.unwrap_or_else(|| {
                    let mut path = format!("decisions/{}.md", proposal.decision.key);
                    let mut suffix = 2;
                    while root.join("observatory").join(&path).exists() {
                        path = format!("decisions/{}-{suffix}.md", proposal.decision.key);
                        suffix += 1;
                    }
                    path
                });
                self.connection()?.execute(
                    "INSERT OR IGNORE INTO architecture_decision_paths(proposal_id, path) VALUES(?1, ?2)",
                    params![proposal_id, format!("observatory/{note}")],
                )?;
                let (constellation, paths) = self
                    .publish_decision(&proposal, answer, &root, &note)
                    .map_err(Error::Validation)?;
                let db = self.connection()?;
                for path in &paths {
                    db.execute(
                        "INSERT OR IGNORE INTO architecture_decision_paths(proposal_id, path) VALUES(?1, ?2)",
                        params![proposal_id, path],
                    )?;
                }
                (Some(constellation), paths)
            }
        };
        let constellation = match constellation {
            Some(constellation) => constellation,
            None => self
                .decision_constellation_of(&root, &paths)
                .unwrap_or_default(),
        };
        let files: Vec<String> = paths
            .iter()
            .filter(|path| path.starts_with("observatory/"))
            .cloned()
            .collect();
        let sha = if in_git && !files.is_empty() {
            if let Some(sha) = self.find_commit_with(&root, &trailer).await {
                Some(sha)
            } else {
                let message = format!(
                    "Sky: accept the architecture decision \"{}\"\n\n{trailer}\n",
                    proposal.decision.title.replace('"', "'")
                );
                match self
                    .commit_paths(
                        &proposal.project_id,
                        &root,
                        Some(&portrait.branch),
                        &files,
                        &message,
                        &format!("ikore-architecture-{proposal_id}"),
                    )
                    .await
                    .map_err(Error::Runtime)?
                {
                    super::pipeline_actions::PathCommit::Committed { sha, .. } => Some(sha),
                    super::pipeline_actions::PathCommit::Nothing => None,
                    super::pipeline_actions::PathCommit::Hook(output) => {
                        // Not accepted: the written decision leaves observatory/ and Sky, so the
                        // Forge's M6 never reads a decision the developer did not get.
                        self.withdraw_decision(proposal_id, &proposal.project_id, &root, &files)?;
                        return Err(Error::Validation(format!(
                            "A commit hook refused the decision: {output}"
                        )));
                    }
                }
            }
        } else {
            None
        };
        let rule = (answer != ProposalAnswer::CodeWins).then(|| {
            let exceptions = proposal
                .decision
                .exceptions
                .iter()
                .map(|path| RuleExceptionV1 {
                    path: path.clone(),
                    debt: matches!(
                        answer,
                        ProposalAnswer::AcceptAsDebt | ProposalAnswer::DocumentWins
                    ),
                    expires_at: None,
                    condition: None,
                })
                .collect();
            ArchitectureRuleV1 {
                schema_version: ARCHITECTURE_SCHEMA_VERSION,
                id: Uuid::new_v4().to_string(),
                statement: proposal.decision.statement.clone(),
                checker: proposal.decision.checker,
                expression: proposal.decision.citation.clone(),
                exceptions,
                constellation: constellation.clone(),
            }
        });
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let accepted = tx.execute(
            "UPDATE architecture_proposals SET state='accepted', resolution=?2, decided_at=?3,
                 rule_id=?4, commit_sha=?5
              WHERE id=?1 AND state='pending'",
            params![
                proposal_id,
                answer.as_db(),
                now,
                rule.as_ref().map(|rule| rule.id.clone()),
                sha
            ],
        )?;
        // Only the answer that accepted the proposal records its rule.
        if let Some(rule) = rule.as_ref().filter(|_| accepted == 1) {
            tx.execute(
                "INSERT INTO architecture_rules(id, project_id, proposal_id, checker, rule_json, created_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT(proposal_id) DO NOTHING",
                params![
                    rule.id,
                    proposal.project_id,
                    proposal_id,
                    match rule.checker {
                        RuleChecker::App => "app",
                        RuleChecker::Agent => "agent",
                    },
                    serde_json::to_string(rule).map_err(|error| Error::Runtime(error.to_string()))?,
                    now
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes a decision written for an accept that did not happen, and lets Sky read the
    /// Observatory again without it.
    fn withdraw_decision(
        &self,
        proposal_id: &str,
        project_id: &str,
        root: &Path,
        files: &[String],
    ) -> Result<(), Error> {
        for file in files {
            let path = root.join(file);
            if path.is_file() {
                std::fs::remove_file(&path)?;
            }
        }
        self.connection()?.execute(
            "DELETE FROM architecture_decision_paths WHERE proposal_id=?1",
            [proposal_id],
        )?;
        if let (Some(app), Some(first)) = (
            crate::sky_host::app::existing_sky_app(self.database_path()),
            files.first(),
        ) {
            app.reindex_after_human_edit(project_id, root, first)
                .map_err(|error| Error::Runtime(error.error.message))?;
        }
        Ok(())
    }

    fn decision_constellation_of(&self, root: &Path, paths: &[String]) -> Option<String> {
        let snapshot = ikore_sky::observatory::load_observatory_snapshot(root).ok()?;
        snapshot
            .constellations
            .iter()
            .find(|constellation| {
                constellation.constellation_type == ConstellationType::Decision
                    && paths
                        .iter()
                        .any(|path| path == &format!("observatory/{}", constellation.relative_path))
            })
            .map(|constellation| constellation.id.0.clone())
    }

    /// Writes the accepted decision as a `decision` Constellation with a Star of evidence.
    fn publish_decision(
        &self,
        proposal: &ProposalRow,
        answer: ProposalAnswer,
        root: &Path,
        path: &str,
    ) -> Result<(String, Vec<String>), String> {
        let decision = &proposal.decision;
        let path = path.to_owned();
        let evidence = self.evidence_files(proposal, root);
        let mut writer = self.host_writer(
            &proposal.project_id,
            root,
            &format!("architecture-decision:{}", proposal.id),
        )?;
        let result = (|| -> Result<String, String> {
            let (id, existed) =
                writer.ensure(&path, ConstellationType::Decision, &decision.title)?;
            let source = match decision.origin {
                DecisionOrigin::Observed => "observed in the code".to_owned(),
                DecisionOrigin::Declared | DecisionOrigin::Both => format!(
                    "written in `{}`{}",
                    decision
                        .document
                        .as_ref()
                        .map_or("a document", |document| document.path.as_str()),
                    if decision.origin == DecisionOrigin::Both {
                        " and observed in the code"
                    } else {
                        ""
                    }
                ),
            };
            // The Observatory format gives a `decision` Star no Coordinate (`OF-R04`): the
            // evidence is named here, in the Context (F28-Q89).
            let shown: Vec<String> = evidence
                .iter()
                .take(MAX_EVIDENCE)
                .map(|path| format!("`{path}`"))
                .collect();
            let context = format!(
                "This decision was {source} during the portrait of the architecture at revision `{}`. The app counted {} case(s) and {} exception(s) for it.{}",
                proposal.head_oid.chars().take(12).collect::<String>(),
                decision.cases,
                decision.exceptions.len(),
                if shown.is_empty() {
                    String::new()
                } else {
                    format!(" Evidence: {}.", shown.join(", "))
                }
            );
            let statement = match answer {
                ProposalAnswer::CodeWins => format!(
                    "{} The code is right: this decision replaces what the document says.",
                    plain(&decision.statement)
                ),
                _ => plain(&decision.statement),
            };
            let listed = decision
                .exceptions
                .iter()
                .map(|path| format!("`{path}`"))
                .collect::<Vec<_>>()
                .join(", ");
            let consequences = if answer == ProposalAnswer::CodeWins {
                format!(
                    "The document should be updated{}. The app does not check this decision as a rule.",
                    if listed.is_empty() {
                        String::new()
                    } else {
                        format!(": the code already differs from it in {listed}")
                    }
                )
            } else if decision.exceptions.is_empty() {
                match decision.checker {
                    RuleChecker::App => {
                        "The app checks this rule at every commit, without tokens.".to_owned()
                    }
                    RuleChecker::Agent => "An agent checks this rule: the Forge before the plan and the Integrator at the close.".to_owned(),
                }
            } else {
                let kind = match answer {
                    ProposalAnswer::AcceptWithExceptions => "accepted exceptions",
                    _ => "debt to fix",
                };
                format!("The rule holds with these {kind}: {listed}.")
            };
            writer.set_prose(&id, &path, existed, "Context", &context)?;
            writer.set_prose(&id, &path, existed, "Decision", &statement)?;
            writer.set_prose(&id, &path, existed, "Consequences", &consequences)?;
            let text = if statement.chars().count() <= 400 && statement.matches(". ").count() < 3 {
                statement.clone()
            } else {
                plain(&decision.title)
            };
            let request = ProposeStarsRequest {
                items: vec![ProposeStarItem::Upsert {
                    key: format!("rule-{}", decision.key),
                    constellation: id.clone(),
                    heading: "Decision".to_owned(),
                    kind: StarKind::Decision,
                    text,
                    coordinates: None,
                    also: Vec::new(),
                    lines: Vec::new(),
                    id: None,
                    base: None,
                }],
            };
            let response = writer.call(
                "propose_stars",
                &serde_json::to_value(request).map_err(|error| error.to_string())?,
            )?;
            if response
                .get("rejected")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|rejected| !rejected.is_empty())
            {
                return Err(format!("Sky refused the decision's Star: {response}"));
            }
            Ok(id.0)
        })();
        match result {
            Ok(id) => {
                let paths = writer.publish(&proposal.project_id, root)?;
                Ok((id, paths))
            }
            Err(error) => {
                writer.discard();
                Err(error)
            }
        }
    }

    /// The files that show a decision: its cases, the exceptions first when there are any.
    fn evidence_files(&self, proposal: &ProposalRow, root: &Path) -> Vec<String> {
        let graph = self.architecture_graph(&proposal.project_id).ok().flatten();
        let mut files: Vec<String> = proposal
            .decision
            .exceptions
            .iter()
            .filter(|path| root.join(path).is_file())
            .cloned()
            .collect();
        if let Some(graph) = graph {
            let units: Vec<String> = match &proposal.decision.citation {
                FactCitationV1::NoDependency { from, .. }
                | FactCitationV1::AllowedDependencies { from, .. } => vec![from.clone()],
                FactCitationV1::DependencyOnlyIn { parts, .. } => parts.clone(),
                FactCitationV1::NoCycle { .. } | FactCitationV1::Location { .. } => Vec::new(),
            };
            for (path, file) in &graph.files {
                let wanted = match &proposal.decision.citation {
                    FactCitationV1::Location { pattern, .. } => {
                        super::architecture_graph::name_matches(path, pattern)
                    }
                    FactCitationV1::NoCycle { .. } => {
                        let name = path.rsplit('/').next().unwrap_or(path);
                        file.measured
                            && (name == "lib.rs" || name == "main.rs" || name.starts_with("index."))
                    }
                    _ => {
                        file.measured
                            && (units.contains(&file.part) || units.contains(&file.region))
                    }
                };
                if wanted && !files.contains(path) {
                    files.push(path.clone());
                }
                if files.len() >= MAX_EVIDENCE * 4 {
                    break;
                }
            }
        }
        files
    }
}

/// A stored portrait.
#[derive(Debug, Clone)]
pub(crate) struct PortraitRow {
    pub(crate) id: String,
    pub(crate) project_id: String,
    pub(crate) charge_id: Option<String>,
    pub(crate) branch: String,
    pub(crate) facts: ArchitectureFactsV1,
    pub(crate) map: Option<ArchitectureMapV1>,
    pub(crate) light: bool,
    pub(crate) hub: Option<String>,
    pub(crate) review_state: String,
}

fn portrait_row(db: &Connection, column: &str, value: &str) -> Result<Option<PortraitRow>, Error> {
    let sql = format!(
        "SELECT id, charge_id, branch_ref, facts_json, map_json, light, hub_constellation,
                review_state, project_id
           FROM architecture_portraits WHERE {column}=?1"
    );
    type Row = (
        String,
        Option<String>,
        String,
        String,
        Option<String>,
        bool,
        Option<String>,
        String,
        String,
    );
    let row: Option<Row> = db
        .query_row(&sql, [value], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
            ))
        })
        .optional()?;
    row.map(
        |(id, charge_id, branch, facts, map, light, hub, review_state, project_id)| {
            Ok(PortraitRow {
                id,
                project_id,
                charge_id,
                branch,
                facts: serde_json::from_str(&facts)
                    .map_err(|error| Error::Runtime(error.to_string()))?,
                map: map
                    .map(|map| serde_json::from_str(&map))
                    .transpose()
                    .map_err(|error| Error::Runtime(error.to_string()))?,
                light,
                hub,
                review_state,
            })
        },
    )
    .transpose()
}

/// The columns of a stored proposal: id, portrait, project, head, band, divergence,
/// fingerprint, state and decision.
type ProposalRecord = (
    String,
    String,
    String,
    String,
    String,
    bool,
    String,
    String,
    String,
);

/// A stored proposal.
#[derive(Debug, Clone)]
struct ProposalRow {
    id: String,
    portrait_id: String,
    project_id: String,
    head_oid: String,
    band: RuleBand,
    divergence: bool,
    fingerprint: String,
    state: String,
    decision: ObservedDecisionV1,
}

fn proposal_row(db: &Connection, proposal_id: &str) -> Result<Option<ProposalRow>, Error> {
    let row: Option<ProposalRecord> = db
        .query_row(
            "SELECT p.id, p.portrait_id, p.project_id, r.head_oid, p.band, p.divergence,
                    p.fingerprint, p.state, p.decision_json
               FROM architecture_proposals p JOIN architecture_portraits r ON r.id=p.portrait_id
              WHERE p.id=?1",
            [proposal_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                ))
            },
        )
        .optional()?;
    row.map(
        |(
            id,
            portrait_id,
            project_id,
            head_oid,
            band,
            divergence,
            fingerprint,
            state,
            decision,
        )| {
            Ok(ProposalRow {
                id,
                portrait_id,
                project_id,
                head_oid,
                band: band_of(&band),
                divergence,
                fingerprint,
                state,
                decision: serde_json::from_str(&decision)
                    .map_err(|error| Error::Runtime(error.to_string()))?,
            })
        },
    )
    .transpose()
}

fn proposals_of(db: &Connection, portrait_id: &str) -> Result<Vec<ProposalView>, Error> {
    type Row = (
        String,
        u32,
        String,
        String,
        bool,
        String,
        String,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<Row> = db
        .prepare(
            "SELECT id, rank, level, band, divergence, queue, state, resolution, decision_json,
                    rule_id, commit_sha
               FROM architecture_proposals WHERE portrait_id=?1 ORDER BY rank",
        )?
        .query_map([portrait_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(
            |(
                id,
                rank,
                level,
                band,
                divergence,
                queue,
                state,
                resolution,
                decision,
                rule_id,
                commit_sha,
            )| {
                Ok(ProposalView {
                    id,
                    rank,
                    level: level_of(&level),
                    band: band_of(&band),
                    divergence,
                    queue,
                    state,
                    resolution,
                    decision: serde_json::from_str(&decision)
                        .map_err(|error| Error::Runtime(error.to_string()))?,
                    rule_id,
                    commit_sha,
                })
            },
        )
        .collect()
}

/// Counts every decision again (`N269`): the cited fact, its cases and exceptions, and the quoted
/// document. Returns the decisions that hold, with the app's numbers, and what failed.
fn check_decisions(
    graph: &ProjectGraph,
    facts: &ArchitectureFactsV1,
    root: &Path,
    decisions: &[ObservedDecisionV1],
) -> (Vec<Checked>, Vec<FailedCheckV1>) {
    let mut checked = Vec::new();
    let mut failures = Vec::new();
    let mut keys = BTreeSet::new();
    for decision in decisions {
        let name = if decision.key.is_empty() {
            decision.title.clone()
        } else {
            decision.key.clone()
        };
        let mut fail = |message: String| {
            failures.push(FailedCheckV1 {
                name: name.clone(),
                message,
            });
        };
        if !kebab(&decision.key) || !keys.insert(decision.key.clone()) {
            fail("The key must be unique, short and kebab-case.".into());
            continue;
        }
        if decision.title.trim().is_empty() || decision.statement.trim().is_empty() {
            fail("A decision needs a title and a statement.".into());
            continue;
        }
        let count = match graph.evaluate(&decision.citation) {
            Ok(count) => count,
            Err(reason) => {
                fail(format!("The app cannot count the cited fact: {reason}"));
                continue;
            }
        };
        let stated: BTreeSet<String> = decision.exceptions.iter().cloned().collect();
        if decision.cases != count.cases || stated != count.exceptions {
            fail(format!(
                "The cited fact does not match the graph: you stated {} case(s) and {} exception(s); the app counts {} case(s) and these exceptions: [{}]. Correct the count or the fact.",
                decision.cases,
                stated.len(),
                count.cases,
                count
                    .exceptions
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            continue;
        }
        let declared = matches!(
            decision.origin,
            DecisionOrigin::Declared | DecisionOrigin::Both
        );
        if declared {
            let Some(quote) = &decision.document else {
                fail("A declared decision quotes its document: give document.path and document.excerpt.".into());
                continue;
            };
            if !facts
                .documents
                .iter()
                .any(|document| document.path == quote.path)
            {
                fail(format!(
                    "`{}` is not one of the documents the app found.",
                    quote.path
                ));
                continue;
            }
            let text = std::fs::read_to_string(root.join(&quote.path)).unwrap_or_default();
            if quote.excerpt.trim().is_empty() || !squeeze(&text).contains(&squeeze(&quote.excerpt))
            {
                fail(format!(
                    "The excerpt is not in `{}` word for word.",
                    quote.path
                ));
                continue;
            }
        }
        let exceptions = count.exceptions.len() as u32;
        // A graph still being resolved may hide imports: its patterns stay facts (`N269`).
        let band = if graph.partial {
            RuleBand::Fact
        } else {
            RuleBand::classify(count.cases, exceptions)
        };
        let mut decision = decision.clone();
        decision.cases = count.cases;
        decision.exceptions = count.exceptions.into_iter().collect();
        if !declared {
            decision.document = None;
        }
        checked.push(Checked {
            divergence: declared && exceptions > 0,
            band,
            decision,
        });
    }
    (checked, failures)
}

/// Stores the proposals in order (`N275`): by level, then reach (cases), then evidence (fewer
/// exceptions). Rules, near rules and divergences fill the queue up to the limit; the rest is
/// "more"; a weaker pattern stays a fact. A refused pattern whose evidence did not change
/// relevantly does not come back.
fn record_proposals(
    tx: &Connection,
    portrait: &PortraitRow,
    mut checked: Vec<Checked>,
    limit: u32,
) -> Result<(), Error> {
    let project: String = tx.query_row(
        "SELECT project_id FROM architecture_portraits WHERE id=?1",
        [&portrait.id],
        |row| row.get(0),
    )?;
    let refusals: BTreeMap<String, (String, u32)> = tx
        .prepare("SELECT fingerprint, band, cases FROM architecture_refusals WHERE project_id=?1")?
        .query_map([&project], |row| {
            Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
        })?
        .collect::<Result<_, _>>()?;
    // A newer portrait of the whole project replaces the pending proposals of the older ones; a
    // portrait of one part adds to them.
    let partial: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM architecture_portrait_scopes
            WHERE portrait_id=?1 AND part IS NOT NULL)",
        [&portrait.id],
        |row| row.get(0),
    )?;
    if !partial {
        tx.execute(
            "UPDATE architecture_proposals SET state='superseded'
              WHERE project_id=?1 AND state='pending' AND portrait_id<>?2",
            params![project, portrait.id],
        )?;
    }
    // A pattern already accepted as a rule is not proposed again.
    let ruled: BTreeSet<String> = tx
        .prepare(
            "SELECT p.fingerprint FROM architecture_rules r
               JOIN architecture_proposals p ON p.id=r.proposal_id
              WHERE r.project_id=?1 AND r.state='active'",
        )?
        .query_map([&project], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    checked.retain(|item| !ruled.contains(&fingerprint(&item.decision.citation)));
    checked.retain(|item| {
        let Some((band, cases)) = refusals.get(&fingerprint(&item.decision.citation)) else {
            return true;
        };
        let moved = item.decision.cases.abs_diff(*cases) * 100
            >= (*cases).max(1) * REFUSAL_RELEVANT_CHANGE_PERCENT;
        band_of(band) != item.band || moved
    });
    checked.sort_by(|left, right| {
        left.decision
            .citation
            .level()
            .cmp(&right.decision.citation.level())
            .then(right.decision.cases.cmp(&left.decision.cases))
            .then(
                left.decision
                    .exceptions
                    .len()
                    .cmp(&right.decision.exceptions.len()),
            )
            .then(left.decision.key.cmp(&right.decision.key))
    });
    let mut queued = 0u32;
    for (index, item) in checked.into_iter().enumerate() {
        let proposable = item.divergence || item.band != RuleBand::Fact;
        let queue = if !proposable {
            "fact"
        } else if queued < limit {
            queued += 1;
            "queue"
        } else {
            "more"
        };
        tx.execute(
            "INSERT INTO architecture_proposals(id, portrait_id, project_id, rank, key, level, band,
                 checker, origin, divergence, queue, decision_json, fingerprint, cases,
                 exceptions_json)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(portrait_id, key) DO NOTHING",
            params![
                Uuid::new_v4().to_string(),
                portrait.id,
                project,
                u32::try_from(index + 1).unwrap_or(u32::MAX),
                item.decision.key,
                level_db(item.decision.citation.level()),
                band_db(item.band),
                match item.decision.checker {
                    RuleChecker::App => "app",
                    RuleChecker::Agent => "agent",
                },
                match item.decision.origin {
                    DecisionOrigin::Observed => "observed",
                    DecisionOrigin::Declared => "declared",
                    DecisionOrigin::Both => "both",
                },
                item.divergence,
                queue,
                serde_json::to_string(&item.decision).map_err(|error| Error::Runtime(error.to_string()))?,
                fingerprint(&item.decision.citation),
                item.decision.cases,
                serde_json::to_string(&item.decision.exceptions)
                    .map_err(|error| Error::Runtime(error.to_string()))?
            ],
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "portrait_tests.rs"]
mod tests;

impl HostWriter {
    pub(crate) fn upsert_decision(
        &mut self,
        con: &ConstellationId,
        text: &str,
        existing: Option<&ikore_sky::observatory::Star>,
    ) -> Result<(), String> {
        let item = ProposeStarItem::Upsert {
            key: format!("decision-{}", self.calls),
            constellation: con.clone(),
            heading: "Decision".into(),
            kind: StarKind::Decision,
            text: text.to_owned(),
            coordinates: None,
            also: Vec::new(),
            lines: Vec::new(),
            id: existing.map(|s| s.id.clone()),
            base: existing.map(|s| s.base.clone()),
        };
        let response = self.call(
            "propose_stars",
            &serde_json::to_value(ProposeStarsRequest { items: vec![item] })
                .map_err(|e| e.to_string())?,
        )?;
        if response
            .get("rejected")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|r| !r.is_empty())
        {
            return Err(format!("Sky refused the proposed decision: {response}"));
        }
        Ok(())
    }
}
