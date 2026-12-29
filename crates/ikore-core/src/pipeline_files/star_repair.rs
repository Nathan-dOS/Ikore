//! The default `star-repair` pipeline (`N2`, `N154`, `N221`, `N222`; `I55`). A module of
//! `persistence_service`, beside the graph engine.
//!
//! Sky reports the Stars a generation made stale (`stars.stale`, one envelope per generation).
//! In the same transaction the host queues them per project and branch; an older generation
//! never requeues a Star a newer one already settled, and a failure of the queue never undoes
//! Sky's events. The lane starts the rounds: one at a time per project, with at most the
//! configured number of Stars (`N154`), only while the checkout is on the queued branch, and
//! never while a pulsation of the project runs, since the checkout and its Git queue belong to
//! it (`N222`). What arrives during a round waits for the next, without any time window.
//!
//! The host hands the Star Repairer the ids, why each Star went stale and the code as it is
//! now; the agent proposes through Sky's own tools, which validate format, Coordinates and
//! fingerprints per item (fail-closed). After each answer the host judges every Star of the
//! round: one the agent did not settle goes back alone, with its reason, through the return
//! loop (`N213`); one still unsettled after its attempts is quarantined with the reason, and
//! never holds the others. At the end the host publishes by itself only what `N222` allows:
//! a Star written by an agent, of a descriptive kind, updated in place. A Star a person wrote,
//! a decision, a deletion or a conflict of meaning waits for the developer's approval.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ikore_contracts::loop_contract::{FailedCheckV1, LoopFailureDigestV1, LoopTrigger};
use ikore_sky::coordinates::{
    CoordinateSpec, StarState, StarStateTransition, default_coordinates_config,
    suggest_replacement_fp,
};
use ikore_sky::events::{SkyEventCause, SkyEventEnvelope, SkyEventKind};
use ikore_sky::observatory::{
    ConstellationId, StarAuthor, StarId, StarKind, StarMetadataRecord, load_observatory_snapshot,
};
use ikore_sky::tools::{PreparedProposal, ProposalTool, ProposeStarItem};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::pipeline_defaults::{
    DEFAULT_LOOP_ROUNDS, DefaultEventOutcome, STAR_REPAIR, agent_cli_in, checkout_branch,
    enabled_in, model_allowed_in, publication_blocked, pulsing_in, record_default_event_in,
    skip_once_in, start_default_in_tx,
};
use super::pipeline_engine::{NodeAnswer, NodeClaim, agent_sky_key, now_text};
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::pipeline_files::execution::{ExecutionStatus, ExecutionTrigger};

/// The setting that edits how many Stars one round takes (`N154`).
pub const MAX_STARS_SETTING: &str = "star_repair.max_stars_per_round";
/// Stars per round until the consumption request measures the editable batch (`F28-Q49`): the
/// M5 measurement timed the host's work only, never what a model does with a batch.
pub const DEFAULT_MAX_STARS_PER_ROUND: u32 = 8;
/// Tries a Star gets: the first answer and the loop's automatic rounds (`N221`).
pub const MAX_ATTEMPTS_PER_STAR: u32 = 1 + DEFAULT_LOOP_ROUNDS as u32;
/// Code shown per Star; a longer file is cut around the symbol.
const MAX_CODE_BYTES_PER_STAR: usize = 6 * 1024;
const CODE_WINDOW_LINES: usize = 40;

const MODEL_NOT_ALLOWED_REASON: &str = "Stale Stars are waiting: this project does not allow the Integrator's model, so the Star repair cannot run.";
const NO_CLI_REASON: &str =
    "Stale Stars are waiting: set a CLI and a model for the Integrator to let the Star repair run.";

/// Why one Star was not published by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalReason {
    /// The Star was written or edited by a person.
    HumanAuthor,
    /// A decision Star.
    Decision,
    /// A deletion.
    Delete,
    /// The agent found a change of meaning only a person can settle.
    Conflict,
}

impl ApprovalReason {
    const fn as_db(self) -> &'static str {
        match self {
            Self::HumanAuthor => "human_author",
            Self::Decision => "decision",
            Self::Delete => "delete",
            Self::Conflict => "conflict",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "human_author" => Self::HumanAuthor,
            "decision" => Self::Decision,
            "delete" => Self::Delete,
            _ => Self::Conflict,
        }
    }
}

/// One queued Star of a project and branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarRepairItemView {
    pub branch_ref: String,
    pub star_id: String,
    pub constellation_id: String,
    pub state: String,
    pub attempts: u32,
    pub execution_id: Option<String>,
    pub reason: Option<String>,
}

/// A proposal that waits for the developer (`N222`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StarRepairApprovalView {
    pub id: String,
    pub branch_ref: String,
    pub star_id: String,
    pub execution_id: String,
    pub reason: ApprovalReason,
    /// The proposal as the agent wrote it, or `{"conflict": ...}` for a conflict.
    pub item: serde_json::Value,
    pub state: String,
    pub outcome: Option<String>,
}

/// What the developer decided about a waiting proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum ApprovalOutcome {
    Published,
    /// A conflict of meaning the developer took over: nothing to publish, the Star stays stale.
    Acknowledged,
    Rejected,
    /// Sky refused the proposal against the checkout as it is now.
    Failed {
        reason: String,
    },
    /// Already decided.
    AlreadyDecided {
        state: String,
    },
}

/// The batch of one round as the execution input carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RoundInput {
    branch: String,
    stars: Vec<String>,
}

fn json<T: Serialize>(value: &T) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|error| Error::Runtime(error.to_string()))
}

fn max_stars_in(db: &Connection) -> Result<u32, Error> {
    let raw = PersistenceService::read_runtime_setting(db, MAX_STARS_SETTING)?;
    Ok(raw
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|value| (1..=64).contains(value))
        .unwrap_or(DEFAULT_MAX_STARS_PER_ROUND))
}

/// In the Sky writer's transaction: queues the Stars a `stars.stale` envelope reports. The lane
/// starts the round, after reading which branch the checkout is on.
pub(crate) fn enqueue_stale_in_tx(
    db: &Connection,
    envelope: &SkyEventEnvelope,
) -> Result<(), Error> {
    if envelope.event != SkyEventKind::StarsStale
        || !enabled_in(db, &envelope.project_id, STAR_REPAIR)?
    {
        return Ok(());
    }
    let known: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
        [&envelope.project_id],
        |row| row.get(0),
    )?;
    if !known {
        return Ok(());
    }
    let now = chrono::Utc::now().to_rfc3339();
    let cause = json(&envelope.cause)?;
    let generation = i64::try_from(envelope.generation_seq).unwrap_or(i64::MAX);
    for star in envelope
        .stars
        .iter()
        .filter(|star| star.state == StarState::Stale)
    {
        // A Star in a round gets marked to come back after it; a settled one starts over; a
        // replay of an older generation changes nothing.
        db.execute(
            "INSERT INTO star_repair_items(project_id, branch_ref, star_id, constellation_id, state,
                 cause_json, generation_seq, head_oid, stale_again, attempts, execution_id, reason,
                 created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, 'pending', ?5, ?6, ?7, 0, 0, NULL, NULL, ?8, ?8)
             ON CONFLICT(project_id, branch_ref, star_id) DO UPDATE SET
               constellation_id=excluded.constellation_id,
               cause_json=excluded.cause_json,
               generation_seq=excluded.generation_seq,
               head_oid=excluded.head_oid,
               stale_again=CASE WHEN star_repair_items.state='in_round' THEN 1 ELSE 0 END,
               state=CASE WHEN star_repair_items.state='in_round' THEN 'in_round' ELSE 'pending' END,
               attempts=CASE WHEN star_repair_items.state='in_round'
                             THEN star_repair_items.attempts ELSE 0 END,
               reason=CASE WHEN star_repair_items.state='in_round'
                           THEN star_repair_items.reason ELSE NULL END,
               execution_id=CASE WHEN star_repair_items.state='in_round'
                                 THEN star_repair_items.execution_id ELSE NULL END,
               updated_at=excluded.updated_at
             WHERE excluded.generation_seq > star_repair_items.generation_seq",
            params![
                envelope.project_id,
                envelope.branch_ref,
                star.star_id.0,
                star.constellation_id.0,
                cause,
                generation,
                envelope.head_oid,
                now
            ],
        )?;
    }
    Ok(())
}

/// Starts the next round of a project and branch when none of the project runs and Stars wait.
/// The caller checked that the checkout is on `branch_ref`. Returns the execution it started.
pub(crate) fn kick_in_tx(
    db: &Connection,
    project_id: &str,
    branch_ref: &str,
    now: &str,
) -> Result<Option<String>, Error> {
    if !enabled_in(db, project_id, STAR_REPAIR)? {
        return Ok(None);
    }
    let active: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pipeline_executions
            WHERE project_id=?1 AND pipeline_id=?2
              AND status IN ('queued', 'running', 'paused', 'interrupted'))",
        params![project_id, STAR_REPAIR],
        |row| row.get(0),
    )?;
    // The checkout and its Git queue belong to a running pulsation (`N222`).
    if active || pulsing_in(db, project_id)? {
        return Ok(None);
    }
    let limit = max_stars_in(db)?;
    let stars: Vec<String> = db
        .prepare(
            "SELECT star_id FROM star_repair_items
              WHERE project_id=?1 AND branch_ref=?2 AND state='pending'
              ORDER BY generation_seq, created_at, star_id LIMIT ?3",
        )?
        .query_map(params![project_id, branch_ref, limit], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if stars.is_empty() {
        return Ok(None);
    }
    let Some(choice) = agent_cli_in(db, project_id)? else {
        skip_once_in(db, project_id, STAR_REPAIR, NO_CLI_REASON, now)?;
        return Ok(None);
    };
    if !model_allowed_in(db, project_id, STAR_REPAIR, &choice)? {
        skip_once_in(db, project_id, STAR_REPAIR, MODEL_NOT_ALLOWED_REASON, now)?;
        return Ok(None);
    }
    let input = json(&RoundInput {
        branch: branch_ref.to_owned(),
        stars: stars.clone(),
    })?;
    let started = start_default_in_tx(
        db,
        project_id,
        STAR_REPAIR,
        Some(&choice),
        Some(branch_ref),
        false,
        ExecutionTrigger::DomainEvent {
            key: format!("star-repair:{}", Uuid::new_v4()),
            payload: serde_json::json!({
                "kind": "domain_event",
                "event": "docs_stale",
                "branch": branch_ref,
                "stars": stars.len(),
            })
            .to_string(),
        },
        Some(&input),
        now,
    )?;
    let crate::pipeline_files::execution::StartPipelineOutcome::Started {
        execution_id,
        status,
        ..
    } = started.outcome
    else {
        return Ok(None);
    };
    for star in &stars {
        db.execute(
            "UPDATE star_repair_items SET state='in_round', execution_id=?4, updated_at=?5
              WHERE project_id=?1 AND branch_ref=?2 AND star_id=?3",
            params![project_id, branch_ref, star, execution_id, now],
        )?;
    }
    record_default_event_in(
        db,
        project_id,
        STAR_REPAIR,
        if status == ExecutionStatus::Queued {
            DefaultEventOutcome::Queued
        } else {
            DefaultEventOutcome::Started
        },
        &format!("{} stale Star(s) on `{branch_ref}`.", stars.len()),
        Some(&execution_id),
        now,
    )?;
    Ok(Some(execution_id))
}

/// The Stars of one execution still waiting for a verdict.
fn round_items(
    db: &Connection,
    execution_id: &str,
) -> Result<Vec<(String, String, u32, String)>, Error> {
    let rows = db
        .prepare(
            "SELECT star_id, constellation_id, attempts, cause_json FROM star_repair_items
              WHERE execution_id=?1 AND state='in_round' ORDER BY star_id",
        )?
        .query_map([execution_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// `<star id>: conflict: <reason>` lines of the agent's answer.
fn conflicts(raw: &str) -> BTreeMap<String, String> {
    raw.lines()
        .filter_map(|line| {
            let line = line
                .trim()
                .trim_start_matches(['-', '*', ' '])
                .trim_matches('`');
            let (id, rest) = line.split_once(':')?;
            let reason = rest.trim().strip_prefix("conflict")?;
            let reason = reason.trim_start_matches(':').trim();
            Some((
                id.trim().trim_matches('`').to_owned(),
                if reason.is_empty() {
                    "The agent found a conflict of meaning.".to_owned()
                } else {
                    reason.to_owned()
                },
            ))
        })
        .collect()
}

fn stored_conflicts(db: &Connection, execution: &str) -> Result<BTreeMap<String, String>, Error> {
    Ok(db
        .prepare("SELECT star_id,reason FROM star_repair_conflicts WHERE execution_id=?1")?
        .query_map([execution], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?)
}

/// The Star each prepared proposal touches.
fn proposal_targets(prepared: &[PreparedProposal]) -> BTreeSet<String> {
    prepared
        .iter()
        .filter_map(|proposal| match proposal {
            PreparedProposal::ProposeStars { item, star_id, .. } => match item {
                ProposeStarItem::Upsert { id: Some(_), .. } | ProposeStarItem::Delete { .. } => {
                    Some(star_id.0.clone())
                }
                ProposeStarItem::Upsert { id: None, .. } => None,
            },
            PreparedProposal::ProposeConstellation { .. } => None,
        })
        .collect()
}

fn prepared_of(key: &ikore_sky::tools::ExecutionId, db_path: &Path) -> Vec<PreparedProposal> {
    crate::sky_host::app::existing_sky_app(db_path)
        .and_then(|app| app.transport().tools().states().prepared(key).ok())
        .unwrap_or_default()
}

fn rounds_used(db: &Connection, execution_id: &str, agent_id: &str) -> Result<u32, Error> {
    Ok(db
        .query_row(
            "SELECT auto_rounds_used FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
            params![execution_id, agent_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

/// Reads why each Star went stale, for the agent.
fn cause_text(cause_json: &str) -> String {
    serde_json::from_str::<SkyEventCause>(cause_json)
        .map(|cause| {
            let kind = serde_json::to_value(cause.kind)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_else(|| "change".to_owned());
            if cause.paths.is_empty() {
                kind
            } else {
                format!("{kind} of {}", cause.paths.join(", "))
            }
        })
        .unwrap_or_else(|_| "the code changed".to_owned())
}

/// Cap the working input independently of the much smaller per-Star excerpt.
const MAX_EXCERPT_SOURCE_BYTES: u64 = 2 * 1024 * 1024;

fn excerpt_source(root: &Path, path: &str) -> Option<std::path::PathBuf> {
    ikore_sky::coordinates::check_f5_forbidden_file(root, path).ok()?;
    let file = root.join(path);
    let meta = std::fs::symlink_metadata(&file).ok()?;
    (meta.is_file() && meta.len() <= MAX_EXCERPT_SOURCE_BYTES).then_some(file)
}

/// The code a Coordinate points at, cut around its symbol.
pub(crate) fn code_excerpt(root: &Path, path: &str, symbol: Option<&str>, limit: usize) -> String {
    use std::io::Read;
    let unavailable = || {
        let notice = "(Source unavailable or outside the allowed limits.)";
        notice[..limit.min(notice.len())].to_owned()
    };
    let Some(file) = excerpt_source(root, path).and_then(|full| std::fs::File::open(full).ok())
    else {
        return unavailable();
    };
    let mut text = String::new();
    if file
        .take(MAX_EXCERPT_SOURCE_BYTES + 1)
        .read_to_string(&mut text)
        .is_err()
        || text.len() as u64 > MAX_EXCERPT_SOURCE_BYTES
        || text.contains('\0')
    {
        return unavailable();
    }
    let at = symbol
        .and_then(|s| text.lines().position(|line| line.contains(s)))
        .unwrap_or(0);
    let start = at.saturating_sub(CODE_WINDOW_LINES / 4);
    let mut excerpt = String::new();
    for (index, line) in text.lines().skip(start).take(CODE_WINDOW_LINES).enumerate() {
        let prefix = format!("{:>5} | ", start + index + 1);
        if excerpt.len() + prefix.len() + line.len() >= limit {
            const CUT: &str = "      | (cut)\n";
            let marker = &CUT[..CUT.len().min(limit)];
            excerpt.truncate(excerpt.floor_char_boundary(limit - marker.len()));
            excerpt.push_str(marker);
            break;
        }
        excerpt.push_str(&prefix);
        excerpt.push_str(line);
        excerpt.push('\n');
    }
    excerpt
}

/// Whether a Star was written by an agent and never edited by a person since: the metadata
/// says so and its revision is still the one the agent wrote (`OF-R11`).
fn written_by_agent(
    metadata: &[StarMetadataRecord],
    star: &StarId,
    base: &ikore_sky::observatory::StarRevisionBase,
) -> bool {
    metadata.iter().any(|record| {
        matches!(
            record,
            StarMetadataRecord::Live { star_id, base: written, author: StarAuthor::Agent, .. }
                if star_id == star && written == base
        )
    })
}

impl PersistenceService {
    /// The section of the Star Repairer's prompt the host prepares: each Star of the round,
    /// why it went stale, its text, and the code its Coordinates point at now.
    pub(crate) fn star_repair_context(&self, claim: &NodeClaim) -> Result<Option<String>, Error> {
        let key = agent_sky_key(&claim.execution_id, claim.agent.id.as_str());
        let prepared = proposal_targets(&prepared_of(&key, self.database_path()));
        let items = {
            let db = self.connection()?;
            let conflicts = stored_conflicts(&db, &claim.execution_id)?;
            let mut items = round_items(&db, &claim.execution_id)?;
            items.retain(|(id, _, attempts, _)| {
                !prepared.contains(id)
                    && !conflicts.contains_key(id)
                    && *attempts < MAX_ATTEMPTS_PER_STAR
            });
            items
        };
        if items.is_empty() {
            return Ok(None);
        }
        let root = self.project_workspace_path(&claim.project_id)?;
        let snapshot = load_observatory_snapshot(&root).ok();
        let config = default_coordinates_config();
        let mut text = String::new();
        for (star_id, constellation_id, _, cause) in &items {
            text.push_str(&format!("### Star `{star_id}`\n"));
            text.push_str(&format!("- Constellation: `{constellation_id}`\n"));
            text.push_str(&format!("- Stale because of: {}\n", cause_text(cause)));
            let found = snapshot.as_ref().and_then(|snapshot| {
                snapshot.constellations.iter().find_map(|constellation| {
                    constellation
                        .stars
                        .iter()
                        .find(|star| star.id.0 == *star_id)
                        .map(|star| (constellation, star))
                })
            });
            let Some((constellation, star)) = found else {
                text.push_str("- The Star is no longer in the Observatory.\n\n");
                continue;
            };
            text.push_str(&format!(
                "- Note: `observatory/{}`\n- Heading: {}\n- Kind: {}\n- Base: `{}`\n- Text: {}\n",
                constellation.relative_path,
                star.heading,
                star.kind.as_str(),
                serde_json::to_value(&star.base)
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_owned))
                    .unwrap_or_default(),
                star.text.trim()
            ));
            let mut remaining = MAX_CODE_BYTES_PER_STAR;
            for spec in star.primary_coordinate.iter().chain(star.also.iter()) {
                let CoordinateSpec::Concrete { path, symbol, fp } = spec else {
                    continue;
                };
                text.push_str(&format!(
                    "- Coordinate: `{path}`{} with fp `{fp}`\n",
                    symbol
                        .as_deref()
                        .map(|symbol| format!(" symbol `{symbol}`"))
                        .unwrap_or_default()
                ));
                if let Some(symbol) = symbol.as_deref()
                    && excerpt_source(&root, path).is_some()
                    && let Some(suggested) =
                        suggest_replacement_fp(&root, path, symbol, fp, &config)
                {
                    text.push_str(&format!("- Suggested new fp: `{suggested}`\n"));
                }
                text.push_str("```\n");
                let excerpt = code_excerpt(&root, path, symbol.as_deref(), remaining);
                let kept = excerpt.floor_char_boundary(remaining.min(excerpt.len()));
                text.push_str(&excerpt[..kept]);
                remaining -= kept;
                text.push_str("```\n");
                if remaining == 0 {
                    break;
                }
            }
            text.push('\n');
        }
        Ok(Some(text))
    }

    /// The host's verdict on one answer of the Star Repairer: Stars the agent did not settle go
    /// back alone while they have tries left; the rest of the round goes on to publication.
    pub(crate) fn star_repair_settle(
        &self,
        claim: &NodeClaim,
        raw: String,
        terminal_run_id: Option<String>,
    ) -> NodeAnswer {
        match self.star_repair_blocked(claim) {
            Ok(None) => {}
            Ok(Some(error)) => {
                return NodeAnswer::Failed {
                    error,
                    terminal_run_id,
                };
            }
            Err(error) => {
                return NodeAnswer::Failed {
                    error: error.to_string(),
                    terminal_run_id,
                };
            }
        }
        match self.star_repair_judge(claim, &raw) {
            Ok(Some(digest)) => NodeAnswer::Rejected {
                trigger: LoopTrigger::HostCheckFailed,
                digest,
                terminal_run_id,
            },
            Ok(None) => match self.publish_star_repair(claim) {
                Ok(()) => NodeAnswer::Answered {
                    raw,
                    terminal_run_id,
                },
                Err(error) => NodeAnswer::Failed {
                    error: format!("The repaired Stars could not be published: {error}"),
                    terminal_run_id,
                },
            },
            Err(error) => NodeAnswer::Failed {
                error: format!("The host could not judge the repair: {error}"),
                terminal_run_id,
            },
        }
    }

    /// A round that may not publish now: a stopped execution publishes nothing; a moved
    /// checkout or a pulsation puts the round's Stars back in the queue without costing a try.
    fn star_repair_blocked(&self, claim: &NodeClaim) -> Result<Option<String>, Error> {
        let branch: String = self.connection()?.query_row(
            "SELECT COALESCE(branch, '') FROM pipeline_executions WHERE id=?1",
            [&claim.execution_id],
            |row| row.get(0),
        )?;
        let Some(reason) =
            publication_blocked(self, &claim.execution_id, &claim.project_id, &branch)?
        else {
            return Ok(None);
        };
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE star_repair_items SET state='pending', execution_id=NULL, updated_at=?2
              WHERE execution_id=?1 AND state='in_round'",
            params![claim.execution_id, now_text(self)],
        )?;
        tx.commit()?;
        Ok(Some(reason))
    }

    fn star_repair_judge(
        &self,
        claim: &NodeClaim,
        raw: &str,
    ) -> Result<Option<LoopFailureDigestV1>, Error> {
        let key = agent_sky_key(&claim.execution_id, claim.agent.id.as_str());
        let settled = proposal_targets(&prepared_of(&key, self.database_path()));
        let conflicted = conflicts(raw);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        let items = round_items(&tx, &claim.execution_id)?;
        // A later round only speaks for unresolved Stars. Keep the original decision even
        // after a restart or a later proposal for the same Star.
        for (id, _, _, _) in &items {
            if let Some(reason) = conflicted.get(id) {
                tx.execute(
                    "INSERT OR IGNORE INTO star_repair_conflicts(execution_id,star_id,reason)
                   VALUES(?1,?2,?3)",
                    params![claim.execution_id, id, reason],
                )?;
            }
        }
        let conflicted = stored_conflicts(&tx, &claim.execution_id)?;
        let rounds_left = rounds_used(&tx, &claim.execution_id, claim.agent.id.as_str())?
            < u32::from(DEFAULT_LOOP_ROUNDS);
        let mut back = Vec::new();
        for (star_id, constellation_id, attempts, cause) in items {
            if settled.contains(&star_id) || conflicted.contains_key(&star_id) {
                continue;
            }
            let attempts = attempts + 1;
            tx.execute(
                "UPDATE star_repair_items SET attempts=?2, updated_at=?3
                  WHERE execution_id=?1 AND star_id=?4",
                params![claim.execution_id, attempts, now, star_id],
            )?;
            if attempts < MAX_ATTEMPTS_PER_STAR && rounds_left {
                back.push(FailedCheckV1 {
                    name: star_id.clone(),
                    message: format!(
                        "No valid proposal reached the host for this Star (constellation `{constellation_id}`, stale because of {}). Propose an upsert with its id and base, a delete, or end with `{star_id}: conflict: <reason>`. Sky's answer to your earlier call says what it refused.",
                        cause_text(&cause)
                    ),
                });
            }
        }
        tx.commit()?;
        if back.is_empty() {
            return Ok(None);
        }
        Ok(Some(LoopFailureDigestV1 {
            trigger: LoopTrigger::HostCheckFailed,
            failed_tests: back,
            build_error: None,
            artifact_type_diff: None,
            reviewer_opinion: None,
            truncated: false,
        }))
    }

    /// Publishes what the host may publish alone and parks the rest (`N222`), then records each
    /// Star's outcome. A Star left unsettled is quarantined with its reason.
    fn publish_star_repair(&self, claim: &NodeClaim) -> Result<(), Error> {
        let key = agent_sky_key(&claim.execution_id, claim.agent.id.as_str());
        let root = self.project_workspace_path(&claim.project_id)?;
        let snapshot = load_observatory_snapshot(&root)
            .map_err(|error| Error::Runtime(format!("The Observatory is unreadable: {error:?}")))?;
        let items: BTreeMap<String, (String, u32, String)> = {
            let db = self.connection()?;
            round_items(&db, &claim.execution_id)?
                .into_iter()
                .map(|(star, constellation, attempts, cause)| {
                    (star, (constellation, attempts, cause))
                })
                .collect()
        };
        let conflicted = {
            let db = self.connection()?;
            stored_conflicts(&db, &claim.execution_id)?
        };
        let app = crate::sky_host::app::existing_sky_app(self.database_path());
        let prepared = app
            .as_ref()
            .and_then(|app| app.transport().tools().states().prepared(&key).ok())
            .unwrap_or_default();
        let mut parked: Vec<(String, ApprovalReason, serde_json::Value)> = Vec::new();
        let mut kept: BTreeSet<String> = BTreeSet::new();
        let mut removed: Vec<(ProposalTool, String)> = Vec::new();
        for proposal in &prepared {
            let PreparedProposal::ProposeStars {
                key: proposal_key,
                item,
                star_id,
                ..
            } = proposal
            else {
                // The repair never creates Constellations.
                removed.push((proposal.tool(), proposal.key().to_owned()));
                continue;
            };
            let in_round = items.contains_key(&star_id.0);
            let existing = snapshot.constellations.iter().find_map(|constellation| {
                constellation.stars.iter().find(|star| star.id == *star_id)
            });
            let verdict = match (item, existing) {
                // Only the round's own Stars; when in doubt, do not publish.
                _ if !in_round || conflicted.contains_key(&star_id.0) => None,
                (ProposeStarItem::Upsert { id: None, .. }, _) | (_, None) => None,
                (ProposeStarItem::Delete { .. }, Some(_)) => Some(Some(ApprovalReason::Delete)),
                (ProposeStarItem::Upsert { kind, .. }, Some(star))
                    if star.kind == StarKind::Decision || *kind == StarKind::Decision =>
                {
                    Some(Some(ApprovalReason::Decision))
                }
                (ProposeStarItem::Upsert { .. }, Some(star))
                    if !written_by_agent(&snapshot.metadata, &star.id, &star.base) =>
                {
                    Some(Some(ApprovalReason::HumanAuthor))
                }
                (ProposeStarItem::Upsert { .. }, Some(_)) => Some(None),
            };
            match verdict {
                Some(None) => {
                    kept.insert(star_id.0.clone());
                }
                Some(Some(reason)) => {
                    parked.push((
                        star_id.0.clone(),
                        reason,
                        serde_json::to_value(item)
                            .map_err(|error| Error::Runtime(error.to_string()))?,
                    ));
                    removed.push((ProposalTool::ProposeStars, proposal_key.clone()));
                }
                None => removed.push((ProposalTool::ProposeStars, proposal_key.clone())),
            }
        }
        if let Some(app) = &app {
            let states = app.transport().tools().states();
            for (tool, proposal_key) in &removed {
                states
                    .remove_prepared(&key, *tool, proposal_key)
                    .map_err(|error| Error::Runtime(error.error.message.clone()))?;
            }
            if !kept.is_empty() {
                let report = app
                    .publish_stage(&claim.project_id, &root, &key)
                    .map_err(|error| Error::Runtime(error.error.message.clone()))?
                    .1;
                // A Star Sky refused at publication is not published.
                for (proposal_key, _) in &report.rejected {
                    if let Some(star) = prepared.iter().find_map(|proposal| match proposal {
                        PreparedProposal::ProposeStars { key, star_id, .. }
                            if key == proposal_key =>
                        {
                            Some(star_id.0.clone())
                        }
                        _ => None,
                    }) {
                        kept.remove(&star);
                    }
                }
            }
            app.writer().flush();
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        let mut quarantined = Vec::new();
        for (star_id, (constellation_id, attempts, _)) in &items {
            let (state, reason): (&str, Option<String>) = if kept.contains(star_id) {
                ("published", None)
            } else if let Some(reason) = conflicted.get(star_id) {
                ("parked", Some(format!("Conflict of meaning: {reason}")))
            } else if parked.iter().any(|(star, _, _)| star == star_id) {
                (
                    "parked",
                    Some("Waits for the developer's approval.".to_owned()),
                )
            } else {
                quarantined.push(StarStateTransition {
                    star_id: StarId(star_id.clone()),
                    constellation_id: ConstellationId(constellation_id.clone()),
                    previous_state: StarState::Stale,
                    state: StarState::Quarantined,
                });
                (
                    "quarantined",
                    Some(format!(
                        "No valid repair reached the host after {attempts} attempt(s)."
                    )),
                )
            };
            tx.execute(
                "UPDATE star_repair_items SET state=?3, reason=?4, updated_at=?5
                  WHERE execution_id=?1 AND star_id=?2 AND state='in_round'",
                params![claim.execution_id, star_id, state, reason, now],
            )?;
        }
        for (star_id, reason) in &conflicted {
            if items.contains_key(star_id) {
                parked.push((
                    star_id.clone(),
                    ApprovalReason::Conflict,
                    serde_json::json!({ "conflict": reason }),
                ));
            }
        }
        let branch: String = tx.query_row(
            "SELECT COALESCE(branch, '') FROM pipeline_executions WHERE id=?1",
            [&claim.execution_id],
            |row| row.get(0),
        )?;
        for (star_id, reason, item) in &parked {
            tx.execute(
                "INSERT INTO star_repair_approvals(id, project_id, branch_ref, star_id, execution_id,
                     reason, item_json, state, created_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, 'waiting', ?8)",
                params![
                    Uuid::new_v4().to_string(),
                    claim.project_id,
                    branch,
                    star_id,
                    claim.execution_id,
                    reason.as_db(),
                    json(item)?,
                    now
                ],
            )?;
        }
        if !parked.is_empty() {
            super::pipeline_checkpoints::notify_in(
                &tx,
                &claim.project_id,
                Some(&claim.execution_id),
                None,
                "checkpoint_created",
                false,
                &format!(
                    "Star repair: {} for your approval.",
                    if parked.len() == 1 {
                        "1 proposal waits".to_owned()
                    } else {
                        format!("{} proposals wait", parked.len())
                    }
                ),
                &now,
            )?;
        }
        let quarantined: Vec<String> = quarantined
            .into_iter()
            .map(|transition| transition.star_id.0)
            .collect();
        record_quarantine_in(&tx, &claim.project_id, &branch, &quarantined)?;
        tx.commit()?;
        Ok(())
    }

    /// The queue of a project: what waits, what each round did, and why a Star was set aside.
    pub fn star_repair_items(&self, project_id: &str) -> Result<Vec<StarRepairItemView>, Error> {
        let db = self.connection()?;
        let rows = db
            .prepare(
                "SELECT branch_ref, star_id, constellation_id, state, attempts, execution_id, reason
                   FROM star_repair_items WHERE project_id=?1 ORDER BY branch_ref, star_id",
            )?
            .query_map([project_id], |row| {
                Ok(StarRepairItemView {
                    branch_ref: row.get(0)?,
                    star_id: row.get(1)?,
                    constellation_id: row.get(2)?,
                    state: row.get(3)?,
                    attempts: row.get(4)?,
                    execution_id: row.get(5)?,
                    reason: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The proposals that wait for the developer, oldest first.
    pub fn star_repair_approvals(
        &self,
        project_id: &str,
    ) -> Result<Vec<StarRepairApprovalView>, Error> {
        let db = self.connection()?;
        let rows = db
            .prepare(
                "SELECT id, branch_ref, star_id, execution_id, reason, item_json, state, outcome
                   FROM star_repair_approvals WHERE project_id=?1 ORDER BY created_at, id",
            )?
            .query_map([project_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, Option<String>>(7)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows
            .into_iter()
            .map(
                |(id, branch_ref, star_id, execution_id, reason, item, state, outcome)| {
                    StarRepairApprovalView {
                        id,
                        branch_ref,
                        star_id,
                        execution_id,
                        reason: ApprovalReason::parse(&reason),
                        item: serde_json::from_str(&item).unwrap_or(serde_json::Value::Null),
                        state,
                        outcome,
                    }
                },
            )
            .collect())
    }

    /// The developer's answer to a waiting proposal. Approving runs the proposal through Sky
    /// again against the checkout as it is now and publishes it; a refusal publishes nothing.
    /// A conflict of meaning has nothing to publish: approving it hands the Star to the
    /// developer. The proposal is taken in one transaction, so a second answer finds it decided;
    /// while the checkout is on another branch or a pulsation runs, it keeps waiting.
    pub fn decide_star_repair_approval(
        &self,
        project_id: &str,
        approval_id: &str,
        approve: bool,
    ) -> Result<ApprovalOutcome, Error> {
        let row: Option<(String, String, String, String, String)> = {
            let db = self.connection()?;
            db.query_row(
                "SELECT state, reason, item_json, star_id, branch_ref FROM star_repair_approvals
                  WHERE id=?1 AND project_id=?2",
                params![approval_id, project_id],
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
            .optional()?
        };
        let Some((state, reason, item_json, star_id, branch)) = row else {
            return Err(Error::NotFound(format!(
                "No waiting proposal {approval_id} in this project."
            )));
        };
        if state != "waiting" {
            return Ok(ApprovalOutcome::AlreadyDecided { state });
        }
        let publishes = approve && ApprovalReason::parse(&reason) != ApprovalReason::Conflict;
        if publishes {
            let checkout = checkout_branch(&self.project_workspace_path(project_id)?);
            if checkout != branch {
                return Ok(ApprovalOutcome::Failed {
                    reason: format!(
                        "Check out `{branch}` to publish this proposal; the checkout is on `{checkout}`."
                    ),
                });
            }
            if pulsing_in(&*self.connection()?, project_id)? {
                return Ok(ApprovalOutcome::Failed {
                    reason: "A pulsation is using the checkout; approve it when it ends.".into(),
                });
            }
        }
        {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let taken = tx.execute(
                "UPDATE star_repair_approvals SET state='deciding' WHERE id=?1 AND state='waiting'",
                [approval_id],
            )?;
            tx.commit()?;
            if taken == 0 {
                let state: String = self.connection()?.query_row(
                    "SELECT state FROM star_repair_approvals WHERE id=?1",
                    [approval_id],
                    |row| row.get(0),
                )?;
                return Ok(ApprovalOutcome::AlreadyDecided { state });
            }
        }
        let outcome = if !approve {
            ApprovalOutcome::Rejected
        } else if !publishes {
            ApprovalOutcome::Acknowledged
        } else {
            match serde_json::from_str::<ProposeStarItem>(&item_json) {
                Ok(item) => match self.publish_approved_star(project_id, approval_id, item) {
                    Ok(()) => ApprovalOutcome::Published,
                    Err(reason) => ApprovalOutcome::Failed { reason },
                },
                Err(error) => ApprovalOutcome::Failed {
                    reason: format!("The proposal is unreadable: {error}"),
                },
            }
        };
        let (new_state, text, item_state, item_reason) = match &outcome {
            ApprovalOutcome::Published => ("approved", None, "published", None),
            ApprovalOutcome::Acknowledged => (
                "approved",
                None,
                "dropped",
                Some("The developer took over the conflict of meaning."),
            ),
            ApprovalOutcome::Rejected => (
                "rejected",
                None,
                "dropped",
                Some("The developer refused the proposal."),
            ),
            ApprovalOutcome::Failed { reason } => (
                "failed",
                Some(reason.clone()),
                "dropped",
                Some("Sky refused the approved proposal."),
            ),
            ApprovalOutcome::AlreadyDecided { .. } => return Ok(outcome),
        };
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        tx.execute(
            "UPDATE star_repair_approvals SET state=?2, outcome=?3, decided_at=?4
              WHERE id=?1 AND state='deciding'",
            params![approval_id, new_state, text, now],
        )?;
        tx.execute(
            "UPDATE star_repair_items SET state=?4, reason=?5, updated_at=?6
              WHERE project_id=?1 AND branch_ref=?2 AND star_id=?3 AND state='parked'",
            params![project_id, branch, star_id, item_state, item_reason, now],
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// Stages one approved proposal in a Sky step of its own and publishes it. Sky validates it
    /// again; a refusal publishes nothing.
    fn publish_approved_star(
        &self,
        project_id: &str,
        approval_id: &str,
        item: ProposeStarItem,
    ) -> Result<(), String> {
        use crate::pipeline_files::sky_matrix::{DefaultAgentRole, InitialSkyAccess};
        let root = self
            .project_workspace_path(project_id)
            .map_err(|error| error.to_string())?;
        let InitialSkyAccess::Grant(grant) =
            crate::pipeline_files::sky_matrix::initial_sky_access(DefaultAgentRole::StarRepair)
        else {
            return Err("The repair has no Sky access.".into());
        };
        let key = ikore_sky::tools::ExecutionId(format!("star-repair-approval:{approval_id}"));
        let app = crate::sky_host::app::sky_app(self.database_path());
        app.attach_persistence(self.clone());
        let step = app
            .prepare_pipeline_context(project_id, &root, &key, &grant, None)
            .map_err(|error| error.error.message)?;
        app.open_pipeline_step(&step, None)
            .map_err(|error| error.error.message)?;
        let request = serde_json::json!({ "items": [item] });
        let answer = match ikore_sky::tools::dispatch_api_tool_call(
            app.transport().tools(),
            &step.transport.context,
            &step.transport.policy,
            "approved",
            "propose_stars",
            &request,
        ) {
            Ok(answer) => answer,
            Err(error) => {
                app.transport().tools().states().discard(&key);
                return Err(error.error.message);
            }
        };
        let rejected = answer
            .get("rejected")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|items| !items.is_empty());
        if rejected {
            app.transport().tools().states().discard(&key);
            return Err(format!("Sky refused the proposal now: {answer}"));
        }
        let result = app
            .publish_stage(project_id, &root, &key)
            .map_err(|error| error.error.message);
        app.writer().flush();
        app.transport().tools().states().discard(&key);
        let (_, report) = result?;
        if report.rejected.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Sky refused the publication: {:?}",
                report.rejected
            ))
        }
    }

    /// Runs the quarantined (or set-aside) Stars of a branch again, on the developer's request:
    /// a quarantine only re-enters on demand (`N222`). The round starts once the checkout is
    /// on that branch.
    pub fn request_star_repair(
        &self,
        project_id: &str,
        branch_ref: &str,
    ) -> Result<Option<String>, Error> {
        {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "UPDATE star_repair_items SET state='pending', attempts=0, reason=NULL,
                     execution_id=NULL, updated_at=?3
                  WHERE project_id=?1 AND branch_ref=?2 AND state IN ('quarantined', 'dropped')",
                params![project_id, branch_ref, now_text(self)],
            )?;
            tx.commit()?;
        }
        let started = self.kick_star_repair(project_id, branch_ref)?;
        if started.is_some() {
            self.runtime_control.wakeup.notify_waiters();
        }
        Ok(started)
    }

    /// Starts the round of one project and branch, when the checkout is on that branch.
    fn kick_star_repair(
        &self,
        project_id: &str,
        branch_ref: &str,
    ) -> Result<Option<String>, Error> {
        // Read the checkout's branch only when a round could start at all.
        {
            let db = self.connection()?;
            let active: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pipeline_executions
                    WHERE project_id=?1 AND pipeline_id=?2
                      AND status IN ('queued', 'running', 'paused', 'interrupted'))",
                params![project_id, STAR_REPAIR],
                |row| row.get(0),
            )?;
            if active || pulsing_in(&db, project_id)? || !enabled_in(&db, project_id, STAR_REPAIR)?
            {
                return Ok(None);
            }
        }
        let root = self.project_workspace_path(project_id)?;
        if checkout_branch(&root) != branch_ref {
            return Ok(None);
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let started = kick_in_tx(&tx, project_id, branch_ref, &now_text(self))?;
        tx.commit()?;
        Ok(started)
    }

    /// Each pass of the lane: the defaults that stopped half-way move on, and the rounds that may
    /// start now start (after a pulsation, a checkout back on the branch, a CLI set, a restart).
    /// One project's failure never holds the others.
    pub(crate) fn kick_star_repairs(&self) -> Result<bool, Error> {
        let mut started = self.tend_default_executions()?;
        let waiting: Vec<(String, String)> = {
            let db = self.connection()?;
            db.prepare(
                "SELECT DISTINCT project_id, branch_ref FROM star_repair_items WHERE state='pending'",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?
        };
        for (project, branch) in waiting {
            match self.kick_star_repair(&project, &branch) {
                Ok(round) => started |= round.is_some(),
                Err(error) => eprintln!("star repair of {project} on {branch}: {error}"),
            }
        }
        Ok(started)
    }
}

/// Merges quarantined Stars into the generation's `stars.quarantined` event of Sky, which holds
/// one row per generation: a later batch of the same generation adds its Stars to that row.
pub(crate) fn record_quarantine_in(
    db: &Connection,
    project_id: &str,
    branch_ref: &str,
    stars: &[String],
) -> Result<(), Error> {
    let mut by_generation: BTreeMap<(i64, String), Vec<StarStateTransition>> = BTreeMap::new();
    for star in stars {
        let row: Option<(String, i64, String)> = db
            .query_row(
                "SELECT constellation_id, generation_seq, head_oid FROM star_repair_items
                  WHERE project_id=?1 AND branch_ref=?2 AND star_id=?3",
                params![project_id, branch_ref, star],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((constellation, generation, head)) = row else {
            continue;
        };
        by_generation
            .entry((generation, head))
            .or_default()
            .push(StarStateTransition {
                star_id: StarId(star.clone()),
                constellation_id: ConstellationId(constellation),
                previous_state: StarState::Stale,
                state: StarState::Quarantined,
            });
    }
    for ((generation, head), transitions) in by_generation {
        let existing: Option<String> = db
            .query_row(
                "SELECT envelope_json FROM sky_events
                  WHERE project_id=?1 AND branch_ref=?2 AND generation_seq=?3
                    AND event='stars.quarantined'",
                params![project_id, branch_ref, generation],
                |row| row.get(0),
            )
            .optional()?;
        let mut envelope = existing
            .as_deref()
            .and_then(|text| serde_json::from_str::<SkyEventEnvelope>(text).ok())
            .unwrap_or_else(|| SkyEventEnvelope {
                event: SkyEventKind::StarsQuarantined,
                project_id: project_id.to_owned(),
                branch_ref: branch_ref.to_owned(),
                head_oid: head.clone(),
                generation_seq: u64::try_from(generation).unwrap_or_default(),
                cause: SkyEventCause {
                    kind: ikore_sky::events::SkyEventCauseKind::Publication,
                    paths: Vec::new(),
                },
                stars: Vec::new(),
            });
        for transition in transitions {
            if !envelope
                .stars
                .iter()
                .any(|known| known.star_id == transition.star_id)
            {
                envelope.stars.push(transition);
            }
        }
        let text = json(&envelope)?;
        if existing.is_some() {
            db.execute(
                "UPDATE sky_events SET envelope_json=?5
                  WHERE project_id=?1 AND branch_ref=?2 AND generation_seq=?3 AND event=?4",
                params![
                    project_id,
                    branch_ref,
                    generation,
                    "stars.quarantined",
                    text
                ],
            )?;
        } else {
            db.execute(
                "INSERT INTO sky_events(project_id, branch_ref, generation_seq, event, head_oid,
                     envelope_json)
                 VALUES(?1, ?2, ?3, 'stars.quarantined', ?4, ?5)",
                params![project_id, branch_ref, generation, head, text],
            )?;
        }
    }
    Ok(())
}

/// When a repair execution ends by any path: its Stars still in the round return to the queue
/// (a failed run costs a try, and the last try quarantines; a stop by the developer sets them
/// aside), and Stars that went stale again during the round start over. The lane starts the
/// next round on its next pass.
pub(crate) fn execution_ended_in(
    db: &Connection,
    execution_id: &str,
    status: ExecutionStatus,
    now: &str,
) -> Result<(), Error> {
    let row: Option<(String, String, Option<String>)> = db
        .query_row(
            "SELECT project_id, pipeline_id, branch FROM pipeline_executions WHERE id=?1",
            [execution_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((project_id, pipeline_id, Some(branch))) = row else {
        return Ok(());
    };
    if pipeline_id != STAR_REPAIR
        || !matches!(
            status,
            ExecutionStatus::Completed | ExecutionStatus::Failed | ExecutionStatus::Cancelled
        )
    {
        return Ok(());
    }
    match status {
        ExecutionStatus::Cancelled => {
            db.execute(
                "UPDATE star_repair_items SET state='dropped', reason='Stopped by the developer.',
                     updated_at=?2
                  WHERE execution_id=?1 AND state='in_round' AND stale_again=0",
                params![execution_id, now],
            )?;
        }
        _ => {
            let quarantining: Vec<String> = db
                .prepare(
                    "SELECT star_id FROM star_repair_items
                      WHERE execution_id=?1 AND state='in_round' AND stale_again=0
                        AND attempts+1 >= ?2",
                )?
                .query_map(params![execution_id, MAX_ATTEMPTS_PER_STAR], |row| {
                    row.get(0)
                })?
                .collect::<Result<_, _>>()?;
            db.execute(
                "UPDATE star_repair_items
                    SET attempts=attempts+1,
                        state=CASE WHEN attempts+1 >= ?3 THEN 'quarantined' ELSE 'pending' END,
                        reason=CASE WHEN attempts+1 >= ?3
                                    THEN 'The repair failed before settling this Star.'
                                    ELSE reason END,
                        execution_id=CASE WHEN attempts+1 >= ?3 THEN execution_id ELSE NULL END,
                        updated_at=?2
                  WHERE execution_id=?1 AND state='in_round' AND stale_again=0",
                params![execution_id, now, MAX_ATTEMPTS_PER_STAR],
            )?;
            record_quarantine_in(db, &project_id, &branch, &quarantining)?;
        }
    }
    db.execute(
        "UPDATE star_repair_items
            SET state='pending', attempts=0, stale_again=0, reason=NULL, execution_id=NULL,
                updated_at=?2
          WHERE execution_id=?1 AND stale_again=1",
        params![execution_id, now],
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "star_repair_tests.rs"]
mod tests;
