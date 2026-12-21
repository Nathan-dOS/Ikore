//! The architecture rule engine (`N274`, `N281`, `N283`, `N290`; F28 3G cut 3). A module of
//! `persistence_service`.
//!
//! Only accepted rules the app checks by itself enter the engine: dependency direction and
//! prohibition, absence of cycles, file location and manifest dependencies. Between pulsations,
//! at every new revision of the checkout whose import graph is complete (and at least daily, for
//! exceptions that expire), without tokens, the engine counts each rule again. What a pulsation
//! broke was the Integrator's at its close; anything else new since the last count was made by
//! hand and becomes a card, never silence. An exception with a date ends with a card. When the
//! structure changes a lot the app offers "Update the portrait"; when a part reaches 100% of its
//! public symbols charted in the gradual mode it offers "Portrait this part", once. At the close
//! of a pulsation the engine compares what the delivery changed with the fit its task declared and
//! with the exceptions of an approved break: within the exception nothing is found, beyond it
//! there is a finding for the Integrator and the human checkpoint, never a block. A rule that
//! cannot be counted is a gap, never a pass.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Local, NaiveDate, TimeZone, Utc};
use ikore_contracts::architecture::{
    ArchitectureFactsV1, ArchitectureRuleV1, FitDeclarationV1, GraphScope, RuleChecker,
    RuleExceptionV1,
};
use ikore_sky::index::PublicSymbolTable;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::architecture_graph::ProjectGraph;
use super::pipeline_defaults::{
    ARCHITECTURE_PORTRAIT, agent_cli_in, checkout_branch, model_allowed_in, pulsing_in,
    start_default_in_tx,
};
use super::pipeline_engine::now_text;
use super::project_portrait::{StepStart, strongest_model_in};
use super::sky_chart::consented_in;
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::pipeline_files::execution::{ExecutionTrigger, StartPipelineOutcome};

/// A new Region at least this large is a relevant change of the structure (`N274`).
/// Provisional until BB1.
pub const LARGE_REGION_FILES: u32 = 10;
/// The engine checks again at least this often, for exceptions that expire without a commit.
const RECHECK_HOURS: i64 = 24;
/// Failed commits of a portrait outside a charge before the lane stops trying.
const PORTRAIT_COMMIT_ATTEMPTS: u32 = 3;

/// What a card asks the developer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    /// A change by hand broke a rule (`N274`).
    ManualException,
    /// An exception with a date reached it (`N286`).
    ExceptionExpired,
    /// The structure changed a lot: "Update the portrait" (`N274`).
    UpdatePortrait,
    /// A part reached 100% in the gradual mode: "Portrait this part" (`N281`).
    PortraitPart,
}

impl CardKind {
    const fn as_db(self) -> &'static str {
        match self {
            Self::ManualException => "manual_exception",
            Self::ExceptionExpired => "exception_expired",
            Self::UpdatePortrait => "update_portrait",
            Self::PortraitPart => "portrait_part",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "manual_exception" => Self::ManualException,
            "exception_expired" => Self::ExceptionExpired,
            "update_portrait" => Self::UpdatePortrait,
            "portrait_part" => Self::PortraitPart,
            _ => return None,
        })
    }
}

/// The developer's answer to a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "answer")]
pub enum CardAnswer {
    /// The code will be fixed; if it still breaks the rule at the next count, the card returns.
    FixCode,
    /// The path becomes an accepted exception of the rule, until a date or a condition.
    AcceptException {
        #[serde(default)]
        until: Option<String>,
        #[serde(default)]
        condition: Option<String>,
    },
    /// The rule no longer holds: it leaves the engine.
    ChangeRule,
    /// An expired exception gets a new date.
    RenewException {
        until: String,
    },
    /// An expired exception ends: the path is a violation again.
    RemoveException,
    /// Run the Teodolito on what changed, or on the part.
    Portrait,
    Dismiss,
}

/// A card, as the review shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureCardView {
    pub id: String,
    pub kind: CardKind,
    pub rule_id: Option<String>,
    pub path: Option<String>,
    pub part: Option<String>,
    pub detail: serde_json::Value,
    pub state: String,
    pub resolution: Option<String>,
}

/// What the close of a pulsation found: findings for the review, and what could not be checked.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct CloseFindings {
    pub(crate) findings: Vec<String>,
    pub(crate) gaps: Vec<String>,
}

/// One rule counted again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuleCheck {
    pub(crate) rule: ArchitectureRuleV1,
    /// Paths or units that break the rule, outside every accepted exception still valid.
    pub(crate) violations: BTreeSet<String>,
    /// Accepted exceptions whose date passed while the path still breaks the rule.
    pub(crate) expired: BTreeSet<String>,
    /// Why the rule could not be counted now (a part lost its graph, a unit is gone).
    pub(crate) uncounted: Option<String>,
}

/// A card's project, kind, rule, path, part and detail.
type CardRecord = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

/// A finding of the close: kind, rule, the subject the engine counts (a file or a unit), and the
/// message.
type Finding = (&'static str, Option<String>, String, String);

/// The end of an exception's validity: a date (`YYYY-MM-DD`) ends at the end of that day in the
/// developer's time zone; a time is taken as it is.
pub(crate) fn expiry(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .map(|time| time.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            let end = NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d")
                .ok()?
                .and_hms_opt(23, 59, 59)?;
            Local
                .from_local_datetime(&end)
                .earliest()
                .map(|time| time.with_timezone(&Utc))
        })
}

fn valid_until(value: Option<&String>) -> Result<(), Error> {
    match value {
        Some(value) if expiry(value).is_none() => Err(Error::Validation(format!(
            "`{value}` is not a date (YYYY-MM-DD) or a time."
        ))),
        _ => Ok(()),
    }
}

/// Counts every active rule the app checks, at the graph given, at `now`.
pub(crate) fn check_rules(
    rules: &[ArchitectureRuleV1],
    graph: &ProjectGraph,
    now: DateTime<Utc>,
) -> Vec<RuleCheck> {
    rules
        .iter()
        .filter(|rule| rule.checker == RuleChecker::App)
        .map(|rule| match graph.evaluate(&rule.expression) {
            Ok(count) => {
                let valid: BTreeSet<&str> = rule
                    .exceptions
                    .iter()
                    .filter(|exception| {
                        exception
                            .expires_at
                            .as_deref()
                            .and_then(expiry)
                            .is_none_or(|end| end > now)
                    })
                    .map(|exception| exception.path.as_str())
                    .collect();
                let expired = rule
                    .exceptions
                    .iter()
                    .filter(|exception| !valid.contains(exception.path.as_str()))
                    .filter(|exception| count.exceptions.contains(&exception.path))
                    .map(|exception| exception.path.clone())
                    .collect();
                RuleCheck {
                    rule: rule.clone(),
                    violations: count
                        .exceptions
                        .into_iter()
                        .filter(|path| !valid.contains(path.as_str()))
                        .collect(),
                    expired,
                    uncounted: None,
                }
            }
            Err(reason) => RuleCheck {
                rule: rule.clone(),
                violations: BTreeSet::new(),
                expired: BTreeSet::new(),
                uncounted: Some(reason),
            },
        })
        .collect()
}

/// What changed in the structure since the portrait (`N274`): a new part, a new large Region, a
/// new arrow between parts.
pub(crate) fn structural_changes(
    before: &ArchitectureFactsV1,
    now: &ArchitectureFactsV1,
) -> Vec<String> {
    let mut changes = Vec::new();
    let parts: BTreeSet<&str> = before.parts.iter().map(|part| part.name.as_str()).collect();
    for part in &now.parts {
        if !parts.contains(part.name.as_str()) {
            changes.push(format!("new part `{}`", part.name));
        }
    }
    let regions: BTreeSet<&str> = before
        .regions
        .iter()
        .map(|region| region.region.as_str())
        .collect();
    for region in &now.regions {
        if !regions.contains(region.region.as_str()) && region.files >= LARGE_REGION_FILES {
            changes.push(format!(
                "new Region `{}` with {} files",
                region.region, region.files
            ));
        }
    }
    let edges: BTreeSet<(&str, &str)> = before
        .part_edges
        .iter()
        .map(|edge| (edge.from.as_str(), edge.to.as_str()))
        .collect();
    for edge in &now.part_edges {
        if !edges.contains(&(edge.from.as_str(), edge.to.as_str())) {
            changes.push(format!("new arrow from `{}` to `{}`", edge.from, edge.to));
        }
    }
    changes.sort();
    changes
}

pub(crate) fn rules_in(
    db: &Connection,
    project_id: &str,
) -> Result<Vec<ArchitectureRuleV1>, Error> {
    let rows: Vec<String> = db
        .prepare(
            "SELECT rule_json FROM architecture_rules WHERE project_id=?1 AND state='active'
              ORDER BY created_at, id",
        )?
        .query_map([project_id], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    rows.into_iter()
        .map(|json| serde_json::from_str(&json).map_err(|error| Error::Runtime(error.to_string())))
        .collect()
}

fn baseline_of(db: &Connection, rule_id: &str) -> Result<Option<BTreeSet<String>>, Error> {
    Ok(db
        .query_row(
            "SELECT violations_json FROM architecture_rule_states WHERE rule_id=?1",
            [rule_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .and_then(|json| serde_json::from_str(&json).ok()))
}

fn json<T: Serialize>(value: &T) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|error| Error::Runtime(error.to_string()))
}

/// The latest portrait of the whole project: a portrait of one part is not the structure's
/// reference.
fn latest_full_facts(
    db: &Connection,
    project_id: &str,
) -> Result<Option<ArchitectureFactsV1>, Error> {
    Ok(db
        .query_row(
            "SELECT p.facts_json FROM architecture_portraits p
               LEFT JOIN architecture_portrait_scopes s ON s.portrait_id=p.id
              WHERE p.project_id=?1 AND p.map_json IS NOT NULL AND s.part IS NULL
              ORDER BY p.created_at DESC, p.rowid DESC LIMIT 1",
            [project_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .and_then(|json| serde_json::from_str(&json).ok()))
}

/// The state of the import graph the engine counted on: a remap in between changes it.
fn graph_key(db: &Connection, project_id: &str, head: &str) -> Result<String, Error> {
    let (cache, resolution): (String, String) = db.query_row(
        "SELECT (SELECT COALESCE(MAX(updated_at), '') FROM brownfield_source_cache
                  WHERE project_id=?1),
                (SELECT COALESCE(MAX(updated_at), '') FROM brownfield_resolution_state
                  WHERE project_id=?1)",
        [project_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(format!("{head}|{cache}|{resolution}"))
}

/// Opens a card unless an open one with the same subject exists; `once` also refuses a subject
/// that ever had a card.
#[allow(clippy::too_many_arguments)]
fn open_card(
    db: &Connection,
    project_id: &str,
    kind: CardKind,
    subject: &str,
    rule_id: Option<&str>,
    path: Option<&str>,
    part: Option<&str>,
    detail: &serde_json::Value,
    once: bool,
    now: &str,
) -> Result<bool, Error> {
    let exists: bool = db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM architecture_cards
                WHERE project_id=?1 AND kind=?2 AND subject=?3 {})",
            if once { "" } else { "AND state='open'" }
        ),
        params![project_id, kind.as_db(), subject],
        |row| row.get(0),
    )?;
    if exists {
        return Ok(false);
    }
    db.execute(
        "INSERT INTO architecture_cards(id, project_id, kind, subject, rule_id, path, part,
             detail_json, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            Uuid::new_v4().to_string(),
            project_id,
            kind.as_db(),
            subject,
            rule_id,
            path,
            part,
            json(detail)?,
            now
        ],
    )?;
    Ok(true)
}

impl PersistenceService {
    /// The lane's pass over the projects that have a portrait: one check of each that needs it.
    /// One project's error never stops the others.
    pub(crate) fn architecture_rules_pass(&self) -> Result<bool, Error> {
        let projects: Vec<String> = self
            .connection()?
            .prepare(
                "SELECT DISTINCT project_id FROM architecture_portraits WHERE map_json IS NOT NULL",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut moved = false;
        for project in projects {
            match self.check_architecture(&project) {
                Ok(checked) => moved |= checked,
                Err(error) => eprintln!("architecture rules of {project}: {error}"),
            }
        }
        Ok(moved)
    }

    /// Counts the project's rules again when the checkout or its import graph moved (or a day
    /// passed), and opens the cards a person has to see. `true` when it checked. It never counts
    /// during a pulsation nor on a graph still being read.
    pub(crate) fn check_architecture(&self, project_id: &str) -> Result<bool, Error> {
        {
            let mut db = self.connection()?;
            // A deadline is a property of an accepted decision, including
            // agent rules, even when no importer currently violates it.
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let now = now_text(self);
            for rule in rules_in(&tx, project_id)? {
                for ex in &rule.exceptions {
                    if let Some(until) = &ex.expires_at
                        && expiry(until).is_some_and(|date| date <= self.clock.now())
                    {
                        open_card(
                            &tx,
                            project_id,
                            CardKind::ExceptionExpired,
                            &format!("{}:{}:{until}", rule.id, ex.path),
                            Some(&rule.id),
                            Some(&ex.path),
                            None,
                            &serde_json::json!({"statement":rule.statement,"expiresAt":until,"condition":ex.condition}),
                            true,
                            &now,
                        )?;
                    }
                }
            }
            tx.commit()?;
            if !consented_in(&db, project_id)? || pulsing_in(&db, project_id)? {
                return Ok(false);
            }
            let reading: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM jobs WHERE project_id=?1
                    AND kind IN ('brownfield_map', 'brownfield_resolve')
                    AND status IN ('pending', 'running', 'interrupted'))",
                [project_id],
                |row| row.get(0),
            )?;
            if reading {
                return Ok(false);
            }
        }
        let Some(graph) = self.architecture_graph(project_id)? else {
            return Ok(false);
        };
        if graph.partial {
            return Ok(false);
        }
        let root = self.project_workspace_path(project_id)?;
        let branch = checkout_branch(&root);
        let facts = graph.facts(&root);
        let now_time = self.clock.now();
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !consented_in(&tx, project_id)? || pulsing_in(&tx, project_id)? {
            return Ok(false);
        }
        let reading_in_tx: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE project_id=?1
                AND kind IN ('brownfield_map', 'brownfield_resolve')
                AND status IN ('pending', 'running', 'interrupted'))",
            [project_id],
            |row| row.get(0),
        )?;
        if reading_in_tx {
            return Ok(false);
        }
        let key = graph_key(&tx, project_id, &graph.head)?;
        let last: Option<(String, String, String)> = tx
            .query_row(
                "SELECT branch_ref, graph_key, checked_at FROM architecture_engine_heads
                  WHERE project_id=?1",
                [project_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let stale = last.as_ref().is_none_or(|(last_branch, last_key, at)| {
            *last_branch != branch
                || *last_key != key
                || DateTime::parse_from_rfc3339(at).is_ok_and(|at| {
                    now_time.signed_duration_since(at.with_timezone(&Utc))
                        >= chrono::Duration::hours(RECHECK_HOURS)
                })
        });
        if !stale {
            return Ok(false);
        }
        // Pulsations that closed since the last count reported their own violations.
        let since = last
            .as_ref()
            .map(|(_, _, at)| at.clone())
            .unwrap_or_default();
        // The rules are read in the same transaction as the cards: an answer to a card that
        // landed meanwhile is either fully before or fully after this count.
        let rules = rules_in(&tx, project_id)?;
        let checks = check_rules(&rules, &graph, now_time);
        for check in &checks {
            if check.uncounted.is_some() {
                continue;
            }
            let before = baseline_of(&tx, &check.rule.id)?.unwrap_or_default();
            for subject in check
                .violations
                .difference(&before)
                .filter(|subject| !check.expired.contains(*subject))
            {
                let reported: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM architecture_close_findings f
                        WHERE f.project_id=?1 AND f.rule_id=?2 AND f.path=?3
                          AND (f.created_at>=?4
                               OR EXISTS(SELECT 1 FROM pulsations p
                                          WHERE p.id=f.pulsation_id AND p.updated_at>=?4)))",
                    params![project_id, check.rule.id, subject, since],
                    |row| row.get(0),
                )?;
                if reported {
                    continue;
                }
                open_card(
                    &tx,
                    project_id,
                    CardKind::ManualException,
                    &format!("{}:{subject}", check.rule.id),
                    Some(&check.rule.id),
                    Some(subject),
                    None,
                    &serde_json::json!({
                        "statement": check.rule.statement,
                        "message": format!(
                            "The rule \"{}\" gained an exception in `{subject}`: fix the code, accept the exception or change the rule.",
                            check.rule.statement
                        ),
                    }),
                    false,
                    &now,
                )?;
            }
            // A violation fixed in the code closes its card.
            for subject in before.difference(&check.violations) {
                tx.execute(
                    "UPDATE architecture_cards SET state='resolved', resolution='fixed',
                         resolved_at=?3
                      WHERE project_id=?1 AND kind='manual_exception' AND subject=?2
                        AND state='open'",
                    params![project_id, format!("{}:{subject}", check.rule.id), now],
                )?;
            }
            tx.execute(
                "INSERT INTO architecture_rule_states(rule_id, head_oid, violations_json,
                     checked_at)
                 VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(rule_id) DO UPDATE SET head_oid=excluded.head_oid,
                   violations_json=excluded.violations_json, checked_at=excluded.checked_at",
                params![check.rule.id, graph.head, json(&check.violations)?, now],
            )?;
        }
        // "Update the portrait" when the structure changed a lot since the latest full portrait.
        // A newer set of changes replaces the open offer.
        if let Some(before) = latest_full_facts(&tx, project_id)? {
            let changes = structural_changes(&before, &facts);
            if !changes.is_empty() {
                let subject =
                    crate::orchestration::ContentSha256::of(changes.join("\n").as_bytes())
                        .as_str()
                        .to_owned();
                tx.execute(
                    "UPDATE architecture_cards SET state='resolved', resolution='superseded',
                         resolved_at=?3
                      WHERE project_id=?1 AND kind='update_portrait' AND state='open'
                        AND subject<>?2",
                    params![project_id, subject, now],
                )?;
                open_card(
                    &tx,
                    project_id,
                    CardKind::UpdatePortrait,
                    &subject,
                    None,
                    None,
                    None,
                    &serde_json::json!({ "changes": changes }),
                    true,
                    &now,
                )?;
            }
        }
        // "Portrait this part" at exactly 100% in the gradual mode, once per part (`N281`).
        let charging: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_charges
                WHERE project_id=?1 AND state NOT IN ('done', 'stopped'))",
            [project_id],
            |row| row.get(0),
        )?;
        if !charging {
            for part in self.fully_charted_parts(project_id, &graph)? {
                let fresh = tx.execute(
                    "INSERT OR IGNORE INTO architecture_part_offers(project_id, part, offered_at)
                     VALUES(?1, ?2, ?3)",
                    params![project_id, part, now],
                )?;
                if fresh == 1 {
                    open_card(
                        &tx,
                        project_id,
                        CardKind::PortraitPart,
                        &part,
                        None,
                        None,
                        Some(&part),
                        &serde_json::json!({
                            "message": format!("Every public symbol of `{part}` has a Star: portrait this part?"),
                        }),
                        true,
                        &now,
                    )?;
                }
            }
        }
        tx.execute(
            "INSERT INTO architecture_engine_heads(project_id, branch_ref, head_oid, graph_key,
                 checked_at)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(project_id) DO UPDATE SET branch_ref=excluded.branch_ref,
               head_oid=excluded.head_oid, graph_key=excluded.graph_key,
               checked_at=excluded.checked_at",
            params![project_id, branch, graph.head, key, now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// The parts every public symbol of which has a verified Star, as Sky's coverage counts it.
    pub(crate) fn fully_charted_parts(
        &self,
        project_id: &str,
        graph: &ProjectGraph,
    ) -> Result<Vec<String>, Error> {
        let Some(rows) = self.checkout_generation_rows(project_id)? else {
            return Ok(Vec::new());
        };
        let PublicSymbolTable::Ready(symbols) = &rows.public_symbols else {
            return Ok(Vec::new());
        };
        let Some((_, unstarred)) = super::sky_chart::symbol_counts(&rows) else {
            return Ok(Vec::new());
        };
        let part_of = |path: &str| -> Option<String> {
            graph
                .files
                .get(&path.replace('\\', "/"))
                .map(|file| file.part.clone())
        };
        let mut totals: BTreeMap<String, (usize, usize)> = BTreeMap::new();
        for symbol in symbols {
            if let Some(part) = part_of(&symbol.path) {
                totals.entry(part).or_default().0 += 1;
            }
        }
        for symbol in &unstarred {
            if let Some(part) = part_of(&symbol.path) {
                totals.entry(part).or_default().1 += 1;
            }
        }
        Ok(totals
            .into_iter()
            .filter(|(_, (total, open))| *total > 0 && *open == 0)
            .map(|(part, _)| part)
            .collect())
    }

    /// The cards of a project, the open ones first.
    pub fn architecture_cards(&self, project_id: &str) -> Result<Vec<ArchitectureCardView>, Error> {
        type Row = (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
            String,
            Option<String>,
        );
        let rows: Vec<Row> = self
            .connection()?
            .prepare(
                "SELECT id, kind, rule_id, path, part, detail_json, state, resolution
                   FROM architecture_cards WHERE project_id=?1
                  ORDER BY state <> 'open', created_at, id",
            )?
            .query_map([project_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows
            .into_iter()
            .filter_map(
                |(id, kind, rule_id, path, part, detail, state, resolution)| {
                    Some(ArchitectureCardView {
                        id,
                        kind: CardKind::parse(&kind)?,
                        rule_id,
                        path,
                        part,
                        detail: serde_json::from_str(&detail).unwrap_or_default(),
                        state,
                        resolution,
                    })
                },
            )
            .collect())
    }

    /// The developer answers a card (`N274`, `N281`, `N286`).
    pub fn answer_architecture_card(&self, card_id: &str, answer: CardAnswer) -> Result<(), Error> {
        if let CardAnswer::AcceptException { until, .. } = &answer {
            valid_until(until.as_ref())?;
        }
        if let CardAnswer::RenewException { until } = &answer {
            valid_until(Some(until))?;
        }
        let resolution = match &answer {
            CardAnswer::FixCode => "fix_code",
            CardAnswer::AcceptException { .. } => "accept_exception",
            CardAnswer::ChangeRule => "change_rule",
            CardAnswer::RenewException { .. } => "renew_exception",
            CardAnswer::RemoveException => "remove_exception",
            CardAnswer::Portrait => "portrait",
            CardAnswer::Dismiss => "dismiss",
        };
        if matches!(answer, CardAnswer::Portrait) {
            let row: Option<(String, String, Option<String>, String)> = self
                .connection()?
                .query_row(
                    "SELECT project_id, kind, part, detail_json
                       FROM architecture_cards WHERE id=?1 AND state='open'",
                    [card_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((project_id, kind, part, detail)) = row else {
                return Err(Error::Validation("This card is not open.".into()));
            };
            let kind = CardKind::parse(&kind)
                .ok_or_else(|| Error::Runtime("The card has an unknown kind.".into()))?;
            if !matches!(kind, CardKind::UpdatePortrait | CardKind::PortraitPart) {
                return Err(Error::Validation(
                    "This card does not take that answer.".into(),
                ));
            }
            let changes: Vec<String> = serde_json::from_str::<serde_json::Value>(&detail)
                .ok()
                .and_then(|detail| detail.get("changes").cloned())
                .and_then(|changes| serde_json::from_value(changes).ok())
                .unwrap_or_default();
            match self.request_portrait_update_for_card(
                &project_id,
                part.as_deref(),
                &changes,
                card_id,
            )? {
                StepStart::Started(_) => return Ok(()),
                StepStart::Pause(reason) | StepStart::Wait(reason) => {
                    return Err(Error::Validation(reason));
                }
            }
        }
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row: Option<CardRecord> = tx
            .query_row(
                "SELECT project_id, kind, rule_id, path, part, detail_json
                   FROM architecture_cards WHERE id=?1 AND state='open'",
                [card_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((project_id, kind, rule_id, path, _part, _detail)) = row else {
            return Err(Error::Validation("This card is not open.".into()));
        };
        let kind = CardKind::parse(&kind)
            .ok_or_else(|| Error::Runtime("The card has an unknown kind.".into()))?;
        let allowed = match kind {
            CardKind::ManualException => matches!(
                answer,
                CardAnswer::FixCode | CardAnswer::AcceptException { .. } | CardAnswer::ChangeRule
            ),
            CardKind::ExceptionExpired => matches!(
                answer,
                CardAnswer::FixCode
                    | CardAnswer::RenewException { .. }
                    | CardAnswer::RemoveException
            ),
            CardKind::UpdatePortrait | CardKind::PortraitPart => {
                matches!(answer, CardAnswer::Dismiss)
            }
        };
        if !allowed {
            return Err(Error::Validation(
                "This card does not take that answer.".into(),
            ));
        }
        if let (Some(rule_id), Some(path)) = (&rule_id, &path) {
            let rule_json: Option<String> = tx
                .query_row(
                    "SELECT rule_json FROM architecture_rules WHERE id=?1 AND state='active'",
                    [rule_id],
                    |row| row.get(0),
                )
                .optional()?;
            let editing = matches!(
                answer,
                CardAnswer::AcceptException { .. }
                    | CardAnswer::RenewException { .. }
                    | CardAnswer::RemoveException
                    | CardAnswer::ChangeRule
            );
            if editing
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM forge_rupture_publications WHERE rule_id=?1 AND state='pending')",
                    [rule_id],
                    |row| row.get::<_, bool>(0),
                )?
            {
                return Err(Error::Validation(
                    "Finish publishing the approved architecture decision before editing this rule."
                        .into(),
                ));
            }
            let Some(rule_json) = rule_json else {
                if editing {
                    return Err(Error::Validation(
                        "This rule is no longer active: the card has nothing to change.".into(),
                    ));
                }
                let updated = tx.execute(
                    "UPDATE architecture_cards SET state='resolved', resolution=?2, resolved_at=?3
                      WHERE id=?1 AND state='open'",
                    params![card_id, resolution, now],
                )?;
                if updated != 1 {
                    return Err(Error::Validation("This card is not open.".into()));
                }
                tx.commit()?;
                return Ok(());
            };
            let mut rule: ArchitectureRuleV1 = serde_json::from_str(&rule_json)
                .map_err(|error| Error::Runtime(error.to_string()))?;
            let mut baseline = baseline_of(&tx, rule_id)?.unwrap_or_default();
            let changed = match &answer {
                CardAnswer::AcceptException { until, condition } => {
                    rule.exceptions.retain(|exception| &exception.path != path);
                    rule.exceptions.push(RuleExceptionV1 {
                        path: path.clone(),
                        debt: false,
                        expires_at: until.clone(),
                        condition: condition.clone(),
                    });
                    baseline.remove(path);
                    true
                }
                CardAnswer::RenewException { until } => {
                    for exception in &mut rule.exceptions {
                        if &exception.path == path {
                            exception.expires_at = Some(until.clone());
                        }
                    }
                    true
                }
                CardAnswer::RemoveException => {
                    rule.exceptions.retain(|exception| &exception.path != path);
                    true
                }
                // Not fixed by the next count: the card comes back, never silence.
                CardAnswer::FixCode => {
                    baseline.remove(path);
                    false
                }
                _ => false,
            };
            if changed {
                tx.execute(
                    "UPDATE architecture_rules SET rule_json=?2 WHERE id=?1",
                    params![rule_id, json(&rule)?],
                )?;
            }
            tx.execute(
                "UPDATE architecture_rule_states SET violations_json=?2 WHERE rule_id=?1",
                params![rule_id, json(&baseline)?],
            )?;
            if matches!(answer, CardAnswer::ChangeRule) {
                tx.execute(
                    "UPDATE architecture_rules SET state='retired' WHERE id=?1",
                    [rule_id],
                )?;
                tx.execute(
                    "DELETE FROM architecture_rule_states WHERE rule_id=?1",
                    [rule_id],
                )?;
                tx.execute(
                    "UPDATE architecture_cards SET state='resolved', resolution='rule_changed',
                         resolved_at=?3
                      WHERE project_id=?1 AND rule_id=?2 AND state='open' AND id<>?4",
                    params![project_id, rule_id, now, card_id],
                )?;
            }
            // The engine counts again at its next pass.
            tx.execute(
                "DELETE FROM architecture_engine_heads WHERE project_id=?1",
                [&project_id],
            )?;
        }
        let updated = tx.execute(
            "UPDATE architecture_cards SET state=?2, resolution=?3, resolved_at=?4
              WHERE id=?1 AND state='open'",
            params![
                card_id,
                if matches!(answer, CardAnswer::Dismiss) {
                    "dismissed"
                } else {
                    "resolved"
                },
                resolution,
                now
            ],
        )?;
        if updated != 1 {
            return Err(Error::Validation("This card is not open.".into()));
        }
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(())
    }

    /// Starts the Teodolito outside a charge, on what changed or on one part (`N274`, `N281`),
    /// in the background and within the quota rule (`N263`). Never during a charge. Resolves
    /// `card_id` atomically inside the same `Immediate` transaction as the execution launch.
    fn request_portrait_update_for_card(
        &self,
        project_id: &str,
        part: Option<&str>,
        changes: &[String],
        card_id: &str,
    ) -> Result<StepStart, Error> {
        let Some(graph) = self.architecture_graph(project_id)? else {
            return Ok(StepStart::Pause("Sky has no index of this branch.".into()));
        };
        let root = self.project_workspace_path(project_id)?;
        let branch = checkout_branch(&root);
        if root.ancestors().any(|dir| dir.join(".git").exists()) && branch == "HEAD" {
            return Ok(StepStart::Pause(
                "Check out a branch first: the portrait is committed on it.".into(),
            ));
        }
        let facts = graph.facts(&root);
        if let Some(part) = part
            && !facts.parts.iter().any(|known| known.name == part)
        {
            return Ok(StepStart::Pause(format!(
                "`{part}` is not a part of the project."
            )));
        }
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let still_open: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM architecture_cards WHERE id=?1 AND state='open')",
            [card_id],
            |row| row.get(0),
        )?;
        if !still_open {
            return Err(Error::Validation("This card is not open.".into()));
        }
        let charging: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_charges
                WHERE project_id=?1 AND state NOT IN ('done', 'stopped'))",
            [project_id],
            |row| row.get(0),
        )?;
        if charging {
            return Ok(StepStart::Wait(
                "A charge of the project is under way: its portrait comes with it.".into(),
            ));
        }
        let Some(integrator) = agent_cli_in(&tx, project_id)? else {
            return Ok(StepStart::Pause(
                "Set a CLI and a model for the Integrator to portray the project.".into(),
            ));
        };
        let (choice, light) = strongest_model_in(&tx, project_id, &integrator)?;
        if !model_allowed_in(&tx, project_id, ARCHITECTURE_PORTRAIT, &choice)? {
            return Ok(StepStart::Pause(
                "This project does not allow a model for the Teodolito.".into(),
            ));
        }
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_executions
                WHERE project_id=?1 AND pipeline_id=?2
                  AND status IN ('queued', 'running', 'paused', 'interrupted'))",
            params![project_id, ARCHITECTURE_PORTRAIT],
            |row| row.get(0),
        )?;
        if active {
            return Ok(StepStart::Wait("A portrait is already being made.".into()));
        }
        let portrait = Uuid::new_v4().to_string();
        let input = serde_json::json!({ "portrait": portrait, "part": part, "changes": changes })
            .to_string();
        let started = start_default_in_tx(
            &tx,
            project_id,
            ARCHITECTURE_PORTRAIT,
            Some(&choice),
            Some(&branch),
            false,
            ExecutionTrigger::Manual,
            Some(&input),
            &now,
        )?;
        let StartPipelineOutcome::Started { execution_id, .. } = started.outcome else {
            return Ok(StepStart::Wait("The portrait could not start.".into()));
        };
        tx.execute(
            "INSERT INTO architecture_portraits(id, project_id, execution_id, branch_ref, head_oid,
                 facts_json, backend, model, light, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                portrait,
                project_id,
                execution_id,
                branch,
                facts.head_oid,
                json(&facts)?,
                choice.backend,
                choice.model,
                light,
                now
            ],
        )?;
        tx.execute(
            "INSERT INTO architecture_portrait_scopes(portrait_id, part, changes_json)
             VALUES(?1, ?2, ?3)",
            params![portrait, part, json(&changes)?],
        )?;
        let updated = tx.execute(
            "UPDATE architecture_cards SET state='resolved', resolution='portrait', resolved_at=?2
              WHERE id=?1 AND state='open'",
            params![card_id, now],
        )?;
        if updated != 1 {
            return Err(Error::Validation("This card is not open.".into()));
        }
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(StepStart::Started(execution_id))
    }

    /// Commits the hub a portrait outside a charge wrote, on its branch, in the developer's name,
    /// once (`N274`). The lane's pass; a commit that keeps failing stops after a few attempts.
    pub(crate) async fn commit_portrait_updates(&self) -> Result<bool, Error> {
        let pending: Vec<(String, String, String)> = self
            .connection()?
            .prepare(
                "SELECT p.id, p.project_id, p.branch_ref FROM architecture_portrait_scopes s
                   JOIN architecture_portraits p ON p.id=s.portrait_id
                  WHERE s.committed=0 AND s.commit_failures<?1 AND p.map_json IS NOT NULL",
            )?
            .query_map([PORTRAIT_COMMIT_ATTEMPTS], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut moved = false;
        for (portrait, project_id, branch) in pending {
            match self
                .commit_portrait_update(&portrait, &project_id, &branch)
                .await
            {
                Ok(done) => moved |= done,
                Err(error) => {
                    eprintln!("architecture portrait {portrait}: {error}");
                    self.connection()?.execute(
                        "UPDATE architecture_portrait_scopes SET commit_failures=commit_failures+1
                          WHERE portrait_id=?1",
                        [&portrait],
                    )?;
                }
            }
        }
        Ok(moved)
    }

    async fn commit_portrait_update(
        &self,
        portrait: &str,
        project_id: &str,
        branch: &str,
    ) -> Result<bool, Error> {
        let root = self.project_workspace_path(project_id)?;
        let in_git = root.ancestors().any(|dir| dir.join(".git").exists());
        if in_git && checkout_branch(&root) != branch {
            return Ok(false);
        }
        let files: Vec<String> = self
            .connection()?
            .prepare(
                "SELECT path FROM architecture_portrait_paths WHERE portrait_id=?1 ORDER BY path",
            )?
            .query_map([portrait], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?
            .into_iter()
            .filter(|path| path.starts_with("observatory/"))
            .collect();
        let trailer = format!("Ikore-Portrait: {portrait}");
        let mut sha = None;
        if in_git && !files.is_empty() {
            let lock = self.git_locks().lock_for(project_id);
            let _guard = lock
                .acquire(crate::git_tool::admission::Priority::Background)
                .await;
            sha = match self.find_commit_with(&root, &trailer).await {
                Some(sha) => Some(sha),
                None => match self
                    .commit_paths(
                        project_id,
                        &root,
                        Some(branch),
                        &files,
                        &format!("Sky: update the architecture portrait\n\n{trailer}\n"),
                        &format!("ikore-portrait-{portrait}"),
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
                },
            };
        }
        self.connection()?.execute(
            "UPDATE architecture_portrait_scopes SET committed=1, commit_sha=?2
              WHERE portrait_id=?1",
            params![portrait, sha],
        )?;
        Ok(true)
    }

    /// The fit a task declared (`N283`), read at the close of its pulsation. The Forge records
    /// it when it dispatches the task (3F, cut 4).
    pub fn record_task_fit(
        &self,
        project_id: &str,
        pulsation_id: &str,
        fit: &FitDeclarationV1,
    ) -> Result<(), Error> {
        self.record_task_fit_in(&*self.connection()?, project_id, pulsation_id, fit)
    }

    pub(crate) fn record_task_fit_in(
        &self,
        db: &Connection,
        project_id: &str,
        pulsation_id: &str,
        fit: &FitDeclarationV1,
    ) -> Result<(), Error> {
        db.execute(
            "INSERT INTO architecture_task_fits(pulsation_id, project_id, fit_json, created_at)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(pulsation_id) DO UPDATE SET fit_json=excluded.fit_json",
            params![pulsation_id, project_id, json(fit)?, now_text(self)],
        )?;
        Ok(())
    }

    /// What the close of a pulsation finds (`N283`, `N290`): the violations of the accepted rules
    /// that are new since the engine's last count and reach the files the delivery changed,
    /// outside the exceptions an approved break grants; and, when the task declared a fit, the
    /// modules and arrows it touched beyond it. Recorded for the checkpoint and for the engine,
    /// returned for the Integrator; never a block. What cannot be counted comes back as a gap.
    pub(crate) fn architecture_close_findings(
        &self,
        project_id: &str,
        pulsation_id: &str,
        touched: &[String],
    ) -> Result<CloseFindings, Error> {
        let rules = rules_in(&*self.connection()?, project_id)?;
        let fit: Option<FitDeclarationV1> = self
            .connection()?
            .query_row(
                "SELECT fit_json FROM architecture_task_fits WHERE pulsation_id=?1 AND project_id=?2",
                params![pulsation_id,project_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .and_then(|json| serde_json::from_str(&json).ok());
        if rules.is_empty() && fit.is_none() {
            return Ok(CloseFindings::default());
        }
        // Rules to check and no graph: the review learns it, never a silent pass.
        let forge: Option<String> = self
            .connection()?
            .query_row(
                "SELECT base FROM forge_dispatched_fits WHERE pulsation_id=?1 AND project_id=?2",
                params![pulsation_id, project_id],
                |r| r.get(0),
            )
            .optional()?;
        let transient = forge.as_deref() == Some("C");
        let root = self.project_workspace_path(project_id)?;
        let use_observed = matches!(forge.as_deref(), Some("B" | "C")) && rules.is_empty();
        let graph = if use_observed {
            Some(super::brownfield_resolution::observed_graph(
                &root,
                project_id,
                crate::orchestration::CollectionBudget::default(),
            )?)
        } else {
            self.architecture_graph(project_id)?
        };
        let Some(mut graph) = graph else {
            return Ok(CloseFindings {
                findings: Vec::new(),
                gaps: vec![
                    "Sky has no index of the checkout's branch, so the accepted architecture rules were not checked."
                        .into(),
                ],
            });
        };
        let touched: BTreeSet<String> =
            touched.iter().map(|path| path.replace('\\', "/")).collect();
        if !use_observed {
            let cached_hashes: BTreeMap<String, String> = self
                .connection()?
                .prepare(
                    "SELECT relative_path, content_sha256 FROM brownfield_source_cache
                      WHERE project_id=?1",
                )?
                .query_map([project_id], |row| {
                    Ok((
                        row.get::<_, String>(0)?.replace('\\', "/"),
                        row.get::<_, String>(1)?,
                    ))
                })?
                .collect::<Result<_, _>>()?;
            graph.include_touched(&root, &touched, &cached_hashes);
        }
        let mut result = CloseFindings::default();
        if graph.partial {
            result.gaps.push(
                "The import graph is still being resolved: the architecture rules were checked on partial dependencies."
                    .into(),
            );
        }
        // The units a changed file belongs to; a manifest belongs to its package.
        let units_of = |path: &str| -> BTreeSet<String> {
            let mut units = BTreeSet::new();
            if let Some(file) = graph.files.get(path) {
                units.insert(file.part.clone());
                units.insert(file.region.clone());
            }
            for part in &graph.parts {
                if part.manifest.as_deref() == Some(path) {
                    units.insert(part.name.clone());
                }
            }
            units
        };
        let broken: BTreeSet<(&str, &str)> = fit
            .iter()
            .flat_map(|fit| {
                fit.break_exceptions
                    .iter()
                    .map(|exception| (exception.rule.as_str(), exception.path.as_str()))
            })
            .collect();
        let mut found: Vec<Finding> = Vec::new();
        let db = self.connection()?;
        for check in check_rules(&rules, &graph, self.clock.now()) {
            if let Some(reason) = &check.uncounted {
                result.gaps.push(format!(
                    "The rule \"{}\" could not be checked: {reason}",
                    check.rule.statement
                ));
                continue;
            }
            // Only what the delivery made: a violation already counted before the pulsation is
            // not the delivery's.
            let before = baseline_of(&db, &check.rule.id)?.unwrap_or_default();
            for subject in check.violations.difference(&before) {
                let reached = touched.contains(subject)
                    || touched
                        .iter()
                        .any(|path| units_of(path).contains(subject.as_str()));
                if !reached {
                    continue;
                }
                // Before Forge kept publication receipts the 3G fit was the
                // only record of a break. A Forge fit never outlives a rule edit.
                if forge.is_none()
                    && broken.contains(&(check.rule.id.as_str(), subject.as_str()))
                    && !check.expired.contains(subject)
                {
                    // Within the approved break: recorded, so it never becomes a card later.
                    found.push((
                        "within_exception",
                        Some(check.rule.id.clone()),
                        subject.clone(),
                        String::new(),
                    ));
                    continue;
                }
                let approved = fit.as_ref().is_some_and(|fit| {
                    fit.break_exceptions
                        .iter()
                        .any(|exception| exception.rule == check.rule.id)
                });
                found.push(if approved {
                    (
                        "beyond_exception",
                        Some(check.rule.id.clone()),
                        subject.clone(),
                        format!(
                            "`{subject}` goes beyond the exceptions of the approved break of the rule \"{}\".",
                            check.rule.statement
                        ),
                    )
                } else {
                    (
                        "rule_broken",
                        Some(check.rule.id.clone()),
                        subject.clone(),
                        format!(
                            "`{subject}` breaks the rule \"{}\", outside every accepted exception.",
                            check.rule.statement
                        ),
                    )
                });
            }
        }
        if let Some(fit) = &fit {
            let declared = |scope: GraphScope, name: &str| {
                fit.modules
                    .iter()
                    .any(|unit| unit.scope == scope && unit.name == name)
            };
            let mut modules: BTreeSet<&str> = BTreeSet::new();
            for path in &touched {
                if let Some(file) = graph.files.get(path.as_str())
                    && !declared(GraphScope::Regions, &file.region)
                    && !declared(GraphScope::Parts, &file.part)
                {
                    modules.insert(file.region.as_str());
                }
            }
            for module in modules {
                found.push((
                    "undeclared_module",
                    None,
                    module.to_owned(),
                    format!("The delivery touched `{module}`, which its task did not declare."),
                ));
            }
            let facts = latest_full_facts(&db, project_id)?;
            let mut arrows: BTreeSet<(String, String)> = BTreeSet::new();
            for (from, to) in &graph.edges {
                if !touched.contains(from) {
                    continue;
                }
                let (Some(source), Some(target)) = (graph.files.get(from), graph.files.get(to))
                else {
                    continue;
                };
                for (scope, src, dst) in [
                    (GraphScope::Parts, &source.part, &target.part),
                    (GraphScope::Regions, &source.region, &target.region),
                ] {
                    if src == dst || !declared(scope, src) {
                        continue;
                    }
                    let known = facts.as_ref().is_some_and(|facts| {
                        let edges = match scope {
                            GraphScope::Parts => &facts.part_edges,
                            GraphScope::Regions => &facts.region_edges,
                        };
                        edges.iter().any(|e| e.from == *src && e.to == *dst)
                    });
                    if !known
                        && !fit
                            .dependencies
                            .iter()
                            .any(|d| d.scope == scope && d.from == *src && d.to == *dst)
                    {
                        arrows.insert((src.clone(), dst.clone()));
                    }
                }
            }
            for (from, to) in arrows {
                found.push((
                    "undeclared_dependency",
                    None,
                    format!("{from}->{to}"),
                    format!(
                        "The delivery made `{from}` depend on `{to}`, which its task did not declare."
                    ),
                ));
            }
        }
        if transient {
            // Report the discrepancy to the Integrator without disclosing the
            // transient graph to the timeline or the persistent findings.
            if !found.is_empty() {
                result.findings.push("Architecture: delivery exceeded the task's declared modules or dependencies. Review the changed files.".into());
            }
            return Ok(result);
        }
        let now = now_text(self);
        for (kind, rule, subject, message) in &found {
            let path = rule.as_ref().map(|_| subject.clone());
            db.execute(
                "INSERT INTO architecture_close_findings(id, project_id, pulsation_id, kind,
                     subject, rule_id, path, message, created_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(pulsation_id, kind, subject) DO NOTHING",
                params![
                    Uuid::new_v4().to_string(),
                    project_id,
                    pulsation_id,
                    kind,
                    rule.as_ref()
                        .map_or_else(|| subject.clone(), |rule| format!("{rule}:{subject}")),
                    rule,
                    path,
                    message,
                    now
                ],
            )?;
        }
        result.findings = found
            .into_iter()
            .filter(|(kind, ..)| *kind != "within_exception")
            .map(|(_, _, _, message)| format!("Architecture: {message}"))
            .collect();
        Ok(result)
    }
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
