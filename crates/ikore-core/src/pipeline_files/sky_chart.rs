//! The default `sky-chart` pipeline, the gradual brownfield chart (`N225`, `R4`, `ADR-033`;
//! `I56`). A module of `persistence_service`, beside the graph engine.
//!
//! Before any model call the host decides, at zero tokens, whether there is anything to do: the
//! project must hold the revocable onboarding consent, Sky must have an index, and some public
//! symbol (`tags.scm` definitions the index keeps) must lack a verified Star. After a pulsation
//! (the greedy mode) only the Regions the pulsation touched and their neighbours one Line away
//! count, touched first; on the developer's request from the Observatory, every Region does. Up
//! to `K` symbols are chosen and the choice is recorded with its origin and why that many.
//!
//! The Sky Charter describes only those symbols through Sky's own tools, which validate each
//! proposal. The host judges every answer: a symbol left undescribed goes back alone through the
//! return loop (`N213`), and the consent is read again at each boundary between rounds and
//! before publishing: a revoked consent publishes nothing. The chart never starts the full load
//! (`N292` belongs to 3G).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use ikore_contracts::loop_contract::{FailedCheckV1, LoopFailureDigestV1, LoopTrigger};
use ikore_sky::coordinates::{CoordinateSpec, CoordinateState, StarState};
use ikore_sky::index::{
    GenerationRows, PublicSymbolTable, active_generation_for_branch, open_sky_index,
    read_generation_rows, sky_index_artifact_paths,
};
use ikore_sky::tools::{PreparedProposal, ProposalTool, ProposeStarItem};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::pipeline_defaults::{
    DEFAULT_LOOP_ROUNDS, DefaultEventOutcome, SKY_CHART, agent_cli_in, checkout_branch, enabled_in,
    model_allowed_in, publication_blocked, pulsing_in, record_default_event_in,
    start_default_in_tx,
};
use super::pipeline_engine::{NodeAnswer, NodeClaim, agent_sky_key, now_text};
use super::{PersistenceService, PersistenceServiceError as Error, brownfield_consent_key};
use crate::pipeline_files::execution::{ExecutionTrigger, StartPipelineOutcome};

/// The setting that edits how many symbols one chart takes.
pub const MAX_SYMBOLS_SETTING: &str = "sky_chart.max_symbols";
/// Symbols per chart until the consumption request measures a better size (`F28-Q49`).
pub const DEFAULT_MAX_SYMBOLS: u32 = 12;
/// Charts that may fail on a symbol at one commit before it waits for the code to change.
pub const MAX_MISSES_PER_SYMBOL: u32 = 2;
const MAX_CODE_BYTES_PER_SYMBOL: usize = 4 * 1024;

/// Where a chart comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "origin")]
pub enum ChartOrigin {
    /// The greedy mode after a pulsation: its Regions and their neighbours only.
    Pulsation {
        pulsation_id: String,
        /// The pipeline trigger event, the key of the execution.
        event_id: String,
        touched_paths: Vec<String>,
    },
    /// The developer asked from the Observatory: every Region.
    Observatory,
    /// One batch of the charge of the whole project the developer chose (`N260`, 3G): every
    /// Region, background work even though a person started it (`N263`).
    Charge {
        charge_id: String,
        may_exceed_quota: bool,
        /// The CLI and model the charge pinned when it started.
        choice: super::pipeline_defaults::DefaultAgentChoice,
    },
}

/// What a request to chart did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum ChartStart {
    Started {
        execution_id: String,
        symbols: u32,
    },
    /// Ended before any model call, with the reason.
    Skipped {
        reason: String,
    },
}

/// One public symbol a chart describes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartSymbol {
    pub path: String,
    pub locator: String,
    pub region: String,
    pub start_line: u32,
    pub end_line: u32,
}

/// The host's choice, before the execution exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    pub(crate) eligible: usize,
    pub(crate) symbols: Vec<ChartSymbol>,
    pub(crate) k: u32,
    pub(crate) justification: String,
}

/// The chart recorded for one execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartSelectionView {
    pub execution_id: String,
    pub branch_ref: String,
    pub head_oid: String,
    pub origin: String,
    pub pulsation_id: Option<String>,
    pub k: u32,
    pub eligible: u32,
    pub justification: String,
    pub symbols: Vec<ChartSymbol>,
}

fn max_symbols_in(db: &Connection) -> Result<u32, Error> {
    let raw = PersistenceService::read_runtime_setting(db, MAX_SYMBOLS_SETTING)?;
    Ok(raw
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|value| (1..=64).contains(value))
        .unwrap_or(DEFAULT_MAX_SYMBOLS))
}

pub(crate) fn consented_in(db: &Connection, project_id: &str) -> Result<bool, Error> {
    Ok(
        PersistenceService::read_runtime_setting(db, &brownfield_consent_key(project_id))?
            .as_deref()
            == Some("true"),
    )
}

/// Whether the chart listens to a finished pulsation of the project: on, and consented.
pub(crate) fn listens_in(db: &Connection, project_id: &str) -> Result<bool, Error> {
    Ok(enabled_in(db, project_id, SKY_CHART)? && consented_in(db, project_id)?)
}

/// A symbol is documented when a verified Star holds a verified Coordinate on its path whose
/// resolved symbol is the symbol's locator, as Sky's coverage counts it (`SS-R15`).
fn documented(rows: &GenerationRows) -> HashSet<(String, String)> {
    let mut verified = HashSet::new();
    for star in rows
        .stars
        .iter()
        .filter(|star| star.state == StarState::Verified)
    {
        for coordinate in &star.coordinates {
            if coordinate.state == CoordinateState::Verified
                && let (Some(path), Some(symbol)) = (
                    coordinate.path.as_deref(),
                    coordinate.resolved_symbol.as_deref(),
                )
            {
                verified.insert((path.to_owned(), symbol.to_owned()));
            }
        }
    }
    verified
}

/// The Regions the touched paths hold and the Regions one Line away from them.
fn regions_near(rows: &GenerationRows, touched: &[String]) -> (BTreeSet<String>, BTreeSet<String>) {
    let PublicSymbolTable::Ready(symbols) = &rows.public_symbols else {
        return (BTreeSet::new(), BTreeSet::new());
    };
    let normalized: HashSet<String> = touched
        .iter()
        .map(|path| path.replace('\\', "/").to_lowercase())
        .collect();
    let own: BTreeSet<String> = symbols
        .iter()
        .filter(|row| normalized.contains(&row.path.replace('\\', "/").to_lowercase()))
        .map(|row| row.region.clone())
        .collect();
    let region_of: BTreeMap<&str, &str> = rows
        .constellations
        .iter()
        .filter_map(|constellation| {
            constellation
                .region
                .as_deref()
                .map(|region| (constellation.id.0.as_str(), region))
        })
        .collect();
    let mut neighbours = BTreeSet::new();
    for line in &rows.lines {
        let (Some(source), Some(target)) = (
            region_of.get(line.source.0.as_str()),
            region_of.get(line.target.0.as_str()),
        ) else {
            continue;
        };
        if own.contains(*source) && !own.contains(*target) {
            neighbours.insert((*target).to_owned());
        }
        if own.contains(*target) && !own.contains(*source) {
            neighbours.insert((*source).to_owned());
        }
    }
    (own, neighbours)
}

/// Chooses up to `k` public symbols without a Star (`N225`). `touched` restricts the choice to
/// the pulsation's Regions, then their neighbours; `None` takes every Region. Symbols the chart
/// already failed at this commit wait for the code to change.
pub(crate) fn select_symbols(
    rows: &GenerationRows,
    touched: Option<&[String]>,
    misses: &HashSet<(String, String)>,
    k: u32,
) -> Option<Selection> {
    let PublicSymbolTable::Ready(symbols) = &rows.public_symbols else {
        return None;
    };
    let documented = documented(rows);
    let eligible: Vec<ChartSymbol> = symbols
        .iter()
        .filter(|row| !documented.contains(&(row.path.clone(), row.locator.clone())))
        .filter(|row| !misses.contains(&(row.path.clone(), row.locator.clone())))
        .map(|row| ChartSymbol {
            path: row.path.clone(),
            locator: row.locator.clone(),
            region: row.region.clone(),
            start_line: row.start_line,
            end_line: row.end_line,
        })
        .collect();
    let (ranked, source): (Vec<(u8, ChartSymbol)>, String) = match touched {
        Some(paths) => {
            let (own, neighbours) = regions_near(rows, paths);
            (
                eligible
                    .into_iter()
                    .filter_map(|symbol| {
                        if own.contains(&symbol.region) {
                            Some((0, symbol))
                        } else if neighbours.contains(&symbol.region) {
                            Some((1, symbol))
                        } else {
                            None
                        }
                    })
                    .collect(),
                format!(
                    "the pulsation's Region(s) {} first, then their neighbour(s) {}",
                    own.iter().cloned().collect::<Vec<_>>().join(", "),
                    if neighbours.is_empty() {
                        "(none)".to_owned()
                    } else {
                        neighbours.iter().cloned().collect::<Vec<_>>().join(", ")
                    }
                ),
            )
        }
        None => (
            eligible.into_iter().map(|symbol| (0, symbol)).collect(),
            "every Region, on request from the Observatory".to_owned(),
        ),
    };
    let mut ranked = ranked;
    ranked.sort();
    let total = ranked.len();
    let chosen: Vec<ChartSymbol> = ranked
        .into_iter()
        .take(k as usize)
        .map(|(_, symbol)| symbol)
        .collect();
    let taken = u32::try_from(chosen.len()).unwrap_or(k);
    Some(Selection {
        eligible: total,
        justification: format!(
            "K = {taken} of {total} eligible symbol(s): the setting `{MAX_SYMBOLS_SETTING}` allows {k} (provisional until the consumption request measures it, F28-Q49); chosen from {source}."
        ),
        k: taken.max(1),
        symbols: chosen,
    })
}

fn missed_at(misses: Vec<(String, String, String, u32)>, head: &str) -> HashSet<(String, String)> {
    misses
        .into_iter()
        .filter(|(_, _, at, attempts)| at == head && *attempts >= MAX_MISSES_PER_SYMBOL)
        .map(|(path, locator, _, _)| (path, locator))
        .collect()
}

/// The public symbols of the rows and those without a verified Star, with their Regions.
pub(crate) fn symbol_counts(rows: &GenerationRows) -> Option<(usize, Vec<ChartSymbol>)> {
    let PublicSymbolTable::Ready(symbols) = &rows.public_symbols else {
        return None;
    };
    let documented = documented(rows);
    Some((
        symbols.len(),
        symbols
            .iter()
            .filter(|row| !documented.contains(&(row.path.clone(), row.locator.clone())))
            .map(|row| ChartSymbol {
                path: row.path.clone(),
                locator: row.locator.clone(),
                region: row.region.clone(),
                start_line: row.start_line,
                end_line: row.end_line,
            })
            .collect(),
    ))
}

fn same_path(symbol: &ChartSymbol, path: &str) -> bool {
    symbol
        .path
        .replace('\\', "/")
        .eq_ignore_ascii_case(&path.replace('\\', "/"))
}

fn last_name(locator: &str) -> &str {
    locator.rsplit(['.', ':']).next().unwrap_or(locator)
}

/// The selected symbol an upsert describes, if any.
fn described<'a>(symbols: &'a [ChartSymbol], item: &ProposeStarItem) -> Option<&'a ChartSymbol> {
    let ProposeStarItem::Upsert {
        coordinates:
            Some(CoordinateSpec::Concrete {
                path,
                symbol: Some(name),
                ..
            }),
        id: None,
        ..
    } = item
    else {
        return None;
    };
    // The locator itself, or its last name when no other chosen symbol of the file shares it.
    if let Some(exact) = symbols
        .iter()
        .find(|symbol| same_path(symbol, path) && symbol.locator == *name)
    {
        return Some(exact);
    }
    let mut by_name = symbols
        .iter()
        .filter(|symbol| same_path(symbol, path) && last_name(&symbol.locator) == last_name(name));
    let first = by_name.next()?;
    by_name.next().is_none().then_some(first)
}

/// `<path>#<symbol>: skipped: <reason>` lines of the Charter's answer.
fn skipped(raw: &str) -> BTreeMap<String, String> {
    raw.lines()
        .filter_map(|line| {
            let line = line
                .trim()
                .trim_start_matches(['-', '*', ' '])
                .trim_matches('`');
            let (key, rest) = line.split_once(": skipped")?;
            Some((
                key.trim().trim_matches('`').to_owned(),
                rest.trim_start_matches(':').trim().to_owned(),
            ))
        })
        .collect()
}

fn selection_of(
    db: &Connection,
    execution_id: &str,
) -> Result<Option<(String, Vec<ChartSymbol>)>, Error> {
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT head_oid, symbols_json FROM sky_chart_selections WHERE execution_id=?1",
            [execution_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    row.map(|(head, json)| {
        serde_json::from_str(&json)
            .map(|symbols| (head, symbols))
            .map_err(|error| Error::Runtime(format!("The chart selection is unreadable: {error}")))
    })
    .transpose()
}

impl PersistenceService {
    /// The developer asks for a chart from the Observatory.
    pub fn request_sky_chart(&self, project_id: &str) -> Result<ChartStart, Error> {
        self.start_sky_chart(project_id, ChartOrigin::Observatory)
    }

    /// Decides at zero tokens whether to chart, chooses the symbols and starts the execution.
    pub(crate) fn start_sky_chart(
        &self,
        project_id: &str,
        origin: ChartOrigin,
    ) -> Result<ChartStart, Error> {
        let now = now_text(self);
        // A charge keeps its own reason; it does not fill the default's history while it waits.
        let recorded = !matches!(origin, ChartOrigin::Charge { .. });
        let skip = |reason: &str| -> Result<ChartStart, Error> {
            if recorded {
                let db = self.connection()?;
                record_default_event_in(
                    &db,
                    project_id,
                    SKY_CHART,
                    DefaultEventOutcome::Skipped,
                    reason,
                    None,
                    &now,
                )?;
            }
            Ok(ChartStart::Skipped {
                reason: reason.to_owned(),
            })
        };
        let (consented, enabled, k, misses) = {
            let db = self.connection()?;
            let misses: Vec<(String, String, String, u32)> = db
                .prepare(
                    "SELECT path, locator, head_oid, attempts FROM sky_chart_misses WHERE project_id=?1",
                )?
                .query_map([project_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<Result<_, _>>()?;
            (
                consented_in(&db, project_id)?,
                enabled_in(&db, project_id, SKY_CHART)?,
                max_symbols_in(&db)?,
                misses,
            )
        };
        if !enabled {
            return skip("The Sky chart is turned off in this project.");
        }
        if !consented {
            return skip("No onboarding consent: the chart reads nothing without it.");
        }
        let Some(rows) = self.checkout_generation_rows(project_id)? else {
            return skip("Sky has no index of this branch yet.");
        };
        let head = rows.generation.head_oid.clone();
        let branch = rows.generation.branch_ref.clone();
        let missed = missed_at(misses, &head);
        let touched = match &origin {
            ChartOrigin::Pulsation { touched_paths, .. } => Some(touched_paths.as_slice()),
            ChartOrigin::Observatory | ChartOrigin::Charge { .. } => None,
        };
        let Some(selection) = select_symbols(&rows, touched, &missed, k) else {
            return skip("Sky's index predates the public symbol table; it needs a rebuild.");
        };
        if selection.symbols.is_empty() {
            return skip(match origin {
                ChartOrigin::Pulsation { .. } => {
                    "Every public symbol of the pulsation's Regions already has a Star."
                }
                ChartOrigin::Observatory | ChartOrigin::Charge { .. } => {
                    "Every public symbol already has a Star."
                }
            });
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Read again inside the transaction: the consent may have changed meanwhile.
        if !consented_in(&tx, project_id)? || !enabled_in(&tx, project_id, SKY_CHART)? {
            drop(tx);
            return skip("No onboarding consent: the chart reads nothing without it.");
        }
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_executions
                WHERE project_id=?1 AND pipeline_id=?2
                  AND status IN ('queued', 'running', 'paused', 'interrupted'))",
            params![project_id, SKY_CHART],
            |row| row.get(0),
        )?;
        if active {
            drop(tx);
            return skip("A chart is already running in this project.");
        }
        if pulsing_in(&tx, project_id)? {
            drop(tx);
            return skip(
                "A pulsation is using the checkout; the chart waits for the next request.",
            );
        }
        let choice = match &origin {
            ChartOrigin::Charge { choice, .. } => Some(choice.clone()),
            _ => agent_cli_in(&tx, project_id)?,
        };
        let Some(choice) = choice else {
            drop(tx);
            return skip("Set a CLI and a model for the Integrator to let the Sky chart run.");
        };
        if !model_allowed_in(&tx, project_id, SKY_CHART, &choice)? {
            drop(tx);
            return skip(
                "This project does not allow the Integrator's model, so the Sky chart cannot run.",
            );
        }
        let input = serde_json::to_string(&serde_json::json!({
            "branch": branch,
            "head": head,
            "symbols": selection.symbols,
        }))
        .map_err(|error| Error::Runtime(error.to_string()))?;
        let (trigger, pulsation_id) = match &origin {
            ChartOrigin::Pulsation {
                pulsation_id,
                event_id,
                ..
            } => (
                ExecutionTrigger::DefaultEvent {
                    key: format!("sky-chart:{event_id}"),
                    payload: serde_json::json!({
                        "kind": "default_event",
                        "event": "pulsation_done",
                        "pulsation": { "id": pulsation_id },
                    })
                    .to_string(),
                },
                Some(pulsation_id.clone()),
            ),
            ChartOrigin::Observatory | ChartOrigin::Charge { .. } => {
                (ExecutionTrigger::Manual, None)
            }
        };
        let started = start_default_in_tx(
            &tx,
            project_id,
            SKY_CHART,
            Some(&choice),
            Some(&branch),
            matches!(
                origin,
                ChartOrigin::Charge {
                    may_exceed_quota: true,
                    ..
                }
            ),
            trigger,
            Some(&input),
            &now,
        )?;
        let execution_id = match started.outcome {
            StartPipelineOutcome::Started { execution_id, .. } => execution_id,
            StartPipelineOutcome::Duplicate { .. } => {
                drop(tx);
                return skip("This pulsation was already charted.");
            }
            StartPipelineOutcome::Refused { .. } => {
                drop(tx);
                return skip("The Sky chart is turned off in this project.");
            }
        };
        // A charge's batch exists only while the charge runs, and is recorded with its start:
        // a stop that lands first leaves no batch, and a crash leaves no batch unseen.
        if let ChartOrigin::Charge { charge_id, .. } = &origin {
            let phase: Option<String> = tx
                .query_row(
                    "SELECT CASE state WHEN 'sampling' THEN 'sample' ELSE 'layer_2' END
                       FROM project_charges
                      WHERE id=?1 AND paused=0 AND state IN ('sampling', 'layer_2')",
                    [charge_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(phase) = phase else {
                drop(tx);
                return skip("The charge is not running.");
            };
            tx.execute(
                "INSERT INTO project_charge_batches(charge_id, seq, phase, execution_id, symbols,
                     state, created_at)
                 VALUES(?1, (SELECT COALESCE(MAX(seq), 0) + 1 FROM project_charge_batches
                              WHERE charge_id=?1), ?2, ?3, ?4, 'running', ?5)",
                params![
                    charge_id,
                    phase,
                    execution_id,
                    u32::try_from(selection.symbols.len()).unwrap_or(u32::MAX),
                    now
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO sky_chart_selections(execution_id, project_id, branch_ref, head_oid, origin,
                 pulsation_id, k, eligible, justification, symbols_json, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                execution_id,
                project_id,
                branch,
                head,
                match origin {
                    ChartOrigin::Pulsation { .. } => "pulsation",
                    // A charge is the developer's own request from the Observatory.
                    ChartOrigin::Observatory | ChartOrigin::Charge { .. } => "observatory",
                },
                pulsation_id,
                selection.k,
                i64::try_from(selection.eligible).unwrap_or(i64::MAX),
                selection.justification,
                serde_json::to_string(&selection.symbols)
                    .map_err(|error| Error::Runtime(error.to_string()))?,
                now
            ],
        )?;
        record_default_event_in(
            &tx,
            project_id,
            SKY_CHART,
            DefaultEventOutcome::Started,
            &selection.justification,
            Some(&execution_id),
            &now,
        )?;
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(ChartStart::Started {
            execution_id,
            symbols: u32::try_from(selection.symbols.len()).unwrap_or(u32::MAX),
        })
    }

    /// The rows of Sky's index for the branch the checkout is on, when Sky has indexed it.
    /// Another branch's generation describes code that is not on disk.
    pub(crate) fn checkout_generation_rows(
        &self,
        project_id: &str,
    ) -> Result<Option<GenerationRows>, Error> {
        let root = self.project_workspace_path(project_id)?;
        let sky_dir = self
            .database_path()
            .parent()
            .map(|dir| dir.join("sky"))
            .unwrap_or_default();
        if !sky_index_artifact_paths(&sky_dir, project_id).is_ok_and(|paths| paths[0].is_file()) {
            return Ok(None);
        }
        Ok(open_sky_index(&sky_dir, project_id)
            .ok()
            .and_then(|handle| {
                let generation = active_generation_for_branch(&handle, &checkout_branch(&root))
                    .ok()
                    .flatten()?;
                read_generation_rows(&handle, &generation).ok()
            }))
    }

    /// The symbols the chart already failed at `head` enough times to wait for the code.
    pub(crate) fn missed_symbols(
        &self,
        project_id: &str,
        head: &str,
    ) -> Result<HashSet<(String, String)>, Error> {
        let db = self.connection()?;
        let misses: Vec<(String, String, String, u32)> = db
            .prepare(
                "SELECT path, locator, head_oid, attempts FROM sky_chart_misses WHERE project_id=?1",
            )?
            .query_map([project_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(missed_at(misses, head))
    }

    /// The chart a project's execution recorded.
    pub fn sky_chart_selection(
        &self,
        execution_id: &str,
    ) -> Result<Option<ChartSelectionView>, Error> {
        let db = self.connection()?;
        let row = db
            .query_row(
                "SELECT execution_id, branch_ref, head_oid, origin, pulsation_id, k, eligible,
                        justification, symbols_json
                   FROM sky_chart_selections WHERE execution_id=?1",
                [execution_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, u32>(5)?,
                        row.get::<_, u32>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, String>(8)?,
                    ))
                },
            )
            .optional()?;
        row.map(
            |(
                execution_id,
                branch_ref,
                head_oid,
                origin,
                pulsation_id,
                k,
                eligible,
                justification,
                symbols,
            )| {
                Ok(ChartSelectionView {
                    execution_id,
                    branch_ref,
                    head_oid,
                    origin,
                    pulsation_id,
                    k,
                    eligible,
                    justification,
                    symbols: serde_json::from_str(&symbols)
                        .map_err(|error| Error::Runtime(error.to_string()))?,
                })
            },
        )
        .transpose()
    }

    /// The section of the Sky Charter's prompt the host prepares: each chosen symbol with its
    /// code, and the Constellations its Region already has.
    pub(crate) fn sky_chart_context(&self, claim: &NodeClaim) -> Result<Option<String>, Error> {
        let Some((_, symbols)) = selection_of(&*self.connection()?, &claim.execution_id)? else {
            return Ok(None);
        };
        let root = self.project_workspace_path(&claim.project_id)?;
        let snapshot = ikore_sky::observatory::load_observatory_snapshot(&root).ok();
        let mut text = String::new();
        for symbol in &symbols {
            text.push_str(&format!(
                "### `{}#{}`\n- Region: `{}`\n- Lines {}-{}\n",
                symbol.path, symbol.locator, symbol.region, symbol.start_line, symbol.end_line
            ));
            let notes: Vec<String> = snapshot
                .iter()
                .flat_map(|snapshot| snapshot.constellations.iter())
                .filter(|constellation| constellation.region.as_deref() == Some(&symbol.region))
                .map(|constellation| {
                    format!(
                        "`{}` (`observatory/{}`)",
                        constellation.id.0, constellation.relative_path
                    )
                })
                .collect();
            if !notes.is_empty() {
                text.push_str(&format!(
                    "- Constellations of this Region: {}\n",
                    notes.join(", ")
                ));
            }
            text.push_str("```\n");
            text.push_str(&super::star_repair::code_excerpt(
                &root,
                &symbol.path,
                Some(
                    symbol
                        .locator
                        .rsplit("::")
                        .next()
                        .unwrap_or(&symbol.locator),
                ),
                MAX_CODE_BYTES_PER_SYMBOL,
            ));
            text.push_str("```\n\n");
        }
        Ok(Some(text))
    }

    /// The host's verdict on one answer of the Sky Charter.
    pub(crate) fn sky_chart_settle(
        &self,
        claim: &NodeClaim,
        raw: String,
        terminal_run_id: Option<String>,
    ) -> NodeAnswer {
        let key = agent_sky_key(&claim.execution_id, claim.agent.id.as_str());
        let app = crate::sky_host::app::existing_sky_app(self.database_path());
        let discard = || {
            if let Some(app) = &app {
                app.transport().tools().states().discard(&key);
            }
        };
        let consented = self
            .connection()
            .and_then(|db| consented_in(&db, &claim.project_id));
        if !matches!(consented, Ok(true)) {
            discard();
            return NodeAnswer::Failed {
                error: "The onboarding consent was revoked: nothing was published.".into(),
                terminal_run_id,
            };
        }
        let selection = self.connection().and_then(|db| {
            db.query_row(
                "SELECT branch_ref, published_at FROM sky_chart_selections WHERE execution_id=?1",
                [&claim.execution_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .map_err(Error::from)
        });
        let branch = match selection {
            // A chart resumed after it already published publishes nothing twice.
            Ok((_, Some(_))) => {
                discard();
                return NodeAnswer::Answered {
                    raw,
                    terminal_run_id,
                };
            }
            Ok((branch, None)) => branch,
            Err(error) => {
                return NodeAnswer::Failed {
                    error: format!("The chart has no selection: {error}"),
                    terminal_run_id,
                };
            }
        };
        match publication_blocked(self, &claim.execution_id, &claim.project_id, &branch) {
            Ok(None) => {}
            Ok(Some(error)) => {
                discard();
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
        match self.sky_chart_judge(claim, &raw) {
            Ok(Some(digest)) => NodeAnswer::Rejected {
                trigger: LoopTrigger::HostCheckFailed,
                digest,
                terminal_run_id,
            },
            Ok(None) => match self.publish_sky_chart(claim, &raw) {
                Ok(()) => NodeAnswer::Answered {
                    raw,
                    terminal_run_id,
                },
                Err(error) => NodeAnswer::Failed {
                    error: format!("The charted Stars could not be published: {error}"),
                    terminal_run_id,
                },
            },
            Err(error) => NodeAnswer::Failed {
                error: format!("The host could not judge the chart: {error}"),
                terminal_run_id,
            },
        }
    }

    fn charted_symbols(&self, claim: &NodeClaim, symbols: &[ChartSymbol]) -> BTreeSet<ChartSymbol> {
        let key = agent_sky_key(&claim.execution_id, claim.agent.id.as_str());
        crate::sky_host::app::existing_sky_app(self.database_path())
            .and_then(|app| app.transport().tools().states().prepared(&key).ok())
            .unwrap_or_default()
            .iter()
            .filter_map(|proposal| match proposal {
                PreparedProposal::ProposeStars { item, .. } => described(symbols, item).cloned(),
                PreparedProposal::ProposeConstellation { .. } => None,
            })
            .collect()
    }

    fn sky_chart_judge(
        &self,
        claim: &NodeClaim,
        raw: &str,
    ) -> Result<Option<LoopFailureDigestV1>, Error> {
        let db = self.connection()?;
        let Some((_, symbols)) = selection_of(&db, &claim.execution_id)? else {
            return Ok(None);
        };
        let used: u32 = db
            .query_row(
                "SELECT auto_rounds_used FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
                params![claim.execution_id, claim.agent.id.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        drop(db);
        if used >= u32::from(DEFAULT_LOOP_ROUNDS) {
            return Ok(None);
        }
        let charted = self.charted_symbols(claim, &symbols);
        let skipped = skipped(raw);
        let back: Vec<FailedCheckV1> = symbols
            .iter()
            .filter(|symbol| !charted.contains(*symbol))
            .filter(|symbol| !skipped.contains_key(&format!("{}#{}", symbol.path, symbol.locator)))
            .map(|symbol| FailedCheckV1 {
                name: format!("{}#{}", symbol.path, symbol.locator),
                message: "No valid Star with a Coordinate on this symbol reached the host. Propose an upsert whose Coordinate names this path and symbol, or end with `<path>#<symbol>: skipped: <reason>`; Sky's answer to your earlier call says what it refused.".to_owned(),
            })
            .collect();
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

    /// Publishes the new Stars of the chosen symbols and the Constellations they need, nothing
    /// else, and remembers the symbols the chart could not describe at this commit.
    fn publish_sky_chart(&self, claim: &NodeClaim, raw: &str) -> Result<(), Error> {
        let key = agent_sky_key(&claim.execution_id, claim.agent.id.as_str());
        let (head, symbols) = selection_of(&*self.connection()?, &claim.execution_id)?
            .ok_or_else(|| Error::Runtime("The chart has no selection.".into()))?;
        let root = self.project_workspace_path(&claim.project_id)?;
        let charted = self.charted_symbols(claim, &symbols);
        let skipped = skipped(raw);
        if let Some(app) = crate::sky_host::app::existing_sky_app(self.database_path()) {
            let states = app.transport().tools().states();
            let prepared = states.prepared(&key).unwrap_or_default();
            // One Star per chosen symbol, and only the Constellations those Stars go into.
            let mut kept: BTreeSet<ChartSymbol> = BTreeSet::new();
            let mut used: BTreeSet<String> = BTreeSet::new();
            for proposal in &prepared {
                if let PreparedProposal::ProposeStars {
                    key: proposal_key,
                    item,
                    ..
                } = proposal
                {
                    match described(&symbols, item) {
                        Some(symbol) if kept.insert(symbol.clone()) => {
                            if let ProposeStarItem::Upsert { constellation, .. } = item {
                                used.insert(constellation.0.clone());
                            }
                        }
                        _ => states
                            .remove_prepared(&key, ProposalTool::ProposeStars, proposal_key)
                            .map_err(|error| Error::Runtime(error.error.message.clone()))?,
                    }
                }
            }
            for proposal in &prepared {
                if let PreparedProposal::ProposeConstellation {
                    key: proposal_key,
                    constellation,
                    ..
                } = proposal
                    && !used.contains(&constellation.0)
                {
                    states
                        .remove_prepared(&key, ProposalTool::ProposeConstellation, proposal_key)
                        .map_err(|error| Error::Runtime(error.error.message.clone()))?;
                }
            }
            if !charted.is_empty() {
                // The last boundary: a consent revoked while the agent answered publishes nothing.
                if !consented_in(&*self.connection()?, &claim.project_id)? {
                    states.discard(&key);
                    return Err(Error::Validation(
                        "The onboarding consent was revoked: nothing was published.".into(),
                    ));
                }
                let report = app
                    .publish_stage(&claim.project_id, &root, &key)
                    .map_err(|error| Error::Runtime(error.error.message.clone()))?
                    .1;
                // A batch of a charge: its layer commits exactly what it published.
                let db = self.connection()?;
                let charge: Option<String> = db
                    .query_row(
                        "SELECT charge_id FROM project_charge_batches WHERE execution_id=?1",
                        [&claim.execution_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(charge) = charge {
                    for path in &report.published_paths {
                        db.execute(
                            "INSERT OR IGNORE INTO project_charge_paths(charge_id, layer, path)
                             VALUES(?1, 2, ?2)",
                            params![charge, path],
                        )?;
                    }
                }
            }
            app.writer().flush();
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        for symbol in symbols.iter().filter(|symbol| !charted.contains(*symbol)) {
            tx.execute(
                "INSERT INTO sky_chart_misses(project_id, path, locator, head_oid, attempts, reason,
                     updated_at)
                 VALUES(?1, ?2, ?3, ?4, 1, ?5, ?6)
                 ON CONFLICT(project_id, path, locator) DO UPDATE SET
                   attempts=CASE WHEN sky_chart_misses.head_oid=excluded.head_oid
                                 THEN sky_chart_misses.attempts+1 ELSE 1 END,
                   head_oid=excluded.head_oid, reason=excluded.reason,
                   updated_at=excluded.updated_at",
                params![
                    claim.project_id,
                    symbol.path,
                    symbol.locator,
                    head,
                    skipped
                        .get(&format!("{}#{}", symbol.path, symbol.locator))
                        .filter(|reason| !reason.is_empty())
                        .map_or("The chart could not describe this symbol.", String::as_str),
                    now
                ],
            )?;
        }
        tx.execute(
            "UPDATE sky_chart_selections SET published_at=?2 WHERE execution_id=?1",
            params![claim.execution_id, now],
        )?;
        for symbol in &charted {
            tx.execute(
                "DELETE FROM sky_chart_misses WHERE project_id=?1 AND path=?2 AND locator=?3",
                params![claim.project_id, symbol.path, symbol.locator],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// A finished pulsation's chart request, kept until the dispatcher's transaction commits.
pub(crate) struct PendingChart {
    pub(crate) project_id: String,
    pub(crate) pulsation_id: String,
    pub(crate) event_id: String,
    pub(crate) touched_paths: Vec<String>,
}

impl PendingChart {
    /// The paths the trigger payload lists, the files the pulsation published.
    pub(crate) fn from_payload(
        project_id: &str,
        pulsation_id: &str,
        event_id: &str,
        payload: &str,
    ) -> Self {
        let touched_paths = serde_json::from_str::<serde_json::Value>(payload)
            .ok()
            .and_then(|value| {
                value
                    .get("files")
                    .and_then(|files| files.as_array())
                    .map(|files| {
                        files
                            .iter()
                            .filter_map(|file| file.get("path")?.as_str().map(str::to_owned))
                            .collect()
                    })
            })
            .unwrap_or_default();
        Self {
            project_id: project_id.to_owned(),
            pulsation_id: pulsation_id.to_owned(),
            event_id: event_id.to_owned(),
            touched_paths,
        }
    }
}

impl PersistenceService {
    /// Runs the charts finished pulsations asked for, after the dispatcher committed.
    pub(crate) fn run_pending_charts(&self, charts: Vec<PendingChart>) {
        for chart in charts {
            let origin = ChartOrigin::Pulsation {
                pulsation_id: chart.pulsation_id,
                event_id: chart.event_id,
                touched_paths: chart.touched_paths,
            };
            if let Err(error) = self.start_sky_chart(&chart.project_id, origin) {
                eprintln!("The Sky chart could not start: {error}");
            }
        }
    }
}

#[cfg(test)]
#[path = "sky_chart_tests.rs"]
mod tests;
