//! The charge of the whole project, cut 1 of 3G (`N260`–`N265`, `N267`; `I78`–`I80`). A module
//! of `persistence_service`, beside the graph engine.
//!
//! The charge only starts on the developer's choice: "Load the whole project now" in the
//! onboarding consent, or "Load the rest" later (`N260`, `N267`). It pins the project, the branch
//! the checkout is on and its revision; on a branch other than the main one it first shows the
//! warning of `N264`, and it never switches branches itself. The app counts what it will read at
//! zero tokens, runs two batches of the Sky Charter as a sample and estimates the rest from what
//! the sample measured; the developer confirms in the product before the rest. Stopping after the
//! sample keeps what it charted in `observatory/`, uncommitted (`F28-Q50`).
//!
//! The rest runs as layers, each usable alone and each with one commit of its `observatory/`
//! files on the chosen branch, in the developer's name, without push (`N261`): layer 1 is the
//! skeleton (a Constellation for each Region), layer 2 the Stars until every public symbol Sky
//! maps has one. Between batches the charge yields to a pulsation, waits at the quota cap unless
//! the developer let this charge pass it, stops at its own token ceiling, and follows pause and
//! stop; it is background work even though a person started it (`N263`). It survives the app
//! closing: the lane takes it up again at the next valid batch, and symbols already charted are
//! never selected again.

use std::collections::BTreeSet;
use std::path::Path;

use ikore_contracts::architecture::{
    CHARGE_ESTIMATE_SCHEMA_VERSION, ChargeCountsV1, ChargeEstimateV1, ChargeExclusionV1,
    ChargeSampleV1, ExclusionReason, MAX_FILES_PER_PASS, SAMPLE_BATCHES,
};
use ikore_sky::git_branch::GitRunner;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::pipeline_actions::PathCommit;
use super::pipeline_defaults::{
    DefaultAgentChoice, SKY_CHART, agent_cli_in, checkout_branch, enabled_in, model_allowed_in,
    pulsing_in,
};
use super::pipeline_engine::now_text;
use super::project_portrait::StepStart;
use super::sky_chart::{ChartOrigin, ChartStart, consented_in, symbol_counts};
use super::{PersistenceService, PersistenceServiceError as Error};

/// Example files listed per reason a file is left out.
const EXCLUSION_EXAMPLES: usize = 5;
/// Failed commits of a layer in a row before the charge pauses for the developer.
const COMMIT_FAILURES_BEFORE_PAUSE: u32 = 3;
/// Batches of the Sky Charter that may fail in a row before the charge pauses.
const FAILED_BATCHES_IN_A_ROW: u32 = 2;

/// The onboarding choice of a project that already has code (`N260`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnboardingChoice {
    /// "Do not map": no consent, nothing is read.
    DoNotMap,
    /// "Little by little": the gradual chart after pulsations or on request.
    Gradual,
    /// "Load the whole project now": the consent and the charge.
    WholeProjectNow,
}

/// What asking for a charge did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum ChargeStartOutcome {
    Started {
        charge_id: String,
        estimate: ChargeEstimateV1,
    },
    /// Nothing to chart: every public symbol Sky maps already has a Star.
    NothingToChart {
        estimate: ChargeEstimateV1,
    },
    /// The checkout is not on the main branch: the layers would be committed there (`N264`).
    NeedsBranchConfirmation {
        branch: String,
        main: String,
    },
    Refused {
        reason: String,
    },
}

/// Where a charge stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChargeState {
    Sampling,
    AwaitingConfirmation,
    Layer1,
    Layer2,
    Layer3,
    Layer4,
    Review,
    Done,
    Stopped,
}

impl ChargeState {
    const fn as_db(self) -> &'static str {
        match self {
            Self::Sampling => "sampling",
            Self::AwaitingConfirmation => "awaiting_confirmation",
            Self::Layer1 => "layer_1",
            Self::Layer2 => "layer_2",
            Self::Layer3 => "layer_3",
            Self::Layer4 => "layer_4",
            Self::Review => "review",
            Self::Done => "done",
            Self::Stopped => "stopped",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "sampling" => Self::Sampling,
            "awaiting_confirmation" => Self::AwaitingConfirmation,
            "layer_1" => Self::Layer1,
            "layer_2" => Self::Layer2,
            "layer_3" => Self::Layer3,
            "layer_4" => Self::Layer4,
            "review" => Self::Review,
            "done" => Self::Done,
            _ => Self::Stopped,
        }
    }
}

/// One batch the charge ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChargeBatchView {
    pub seq: u32,
    pub phase: String,
    pub execution_id: String,
    pub symbols: u32,
    pub state: String,
    pub tokens: Option<u64>,
    pub duration_ms: Option<u64>,
}

/// The commit of one finished layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChargeCommitView {
    pub layer: u8,
    pub commit_sha: Option<String>,
    pub branch_ref: String,
    pub files: u32,
}

/// A charge as the Observatory shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectChargeView {
    pub id: String,
    pub branch_ref: String,
    pub head_oid: String,
    pub state: ChargeState,
    pub paused: bool,
    pub pause_reason: Option<String>,
    pub may_exceed_quota: bool,
    pub token_ceiling: Option<u64>,
    pub estimate: ChargeEstimateV1,
    pub note: Option<String>,
    pub batches: Vec<ChargeBatchView>,
    pub commits: Vec<ChargeCommitView>,
}

fn json<T: Serialize>(value: &T) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|error| Error::Runtime(error.to_string()))
}

/// Counts what the charge reads, the way Sky's index walks the checkout: sensitive folders and
/// files, links and the root `observatory/` are never read; a file in a language outside the six
/// is listed as left out, and so is one that is not text.
pub(crate) fn count_files(root: &Path) -> (u32, Vec<ChargeExclusionV1>) {
    use ikore_text_policy::sensitive_paths::{is_sensitive_directory_name, is_sensitive_file_name};
    let mut eligible = 0u32;
    let mut excluded: std::collections::BTreeMap<ExclusionReason, (u32, Vec<String>)> =
        std::collections::BTreeMap::new();
    let mut note = |reason: ExclusionReason, path: &str| {
        let entry = excluded.entry(reason).or_default();
        entry.0 += 1;
        if entry.1.len() < EXCLUSION_EXAMPLES {
            entry.1.push(path.to_owned());
        }
    };
    let mut directories = vec![root.to_path_buf()];
    while let Some(directory) = directories.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(relative) = path
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .map(|relative| relative.replace('\\', "/"))
            else {
                continue;
            };
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                if name == ".git" {
                    continue;
                }
                if is_sensitive_directory_name(name) {
                    note(ExclusionReason::Ignored, &format!("{relative}/"));
                    continue;
                }
                if directory != root || !name.eq_ignore_ascii_case("observatory") {
                    directories.push(path);
                }
                continue;
            }
            if !metadata.is_file() {
                continue;
            }
            if is_sensitive_file_name(name)
                || ikore_sky::coordinates::check_f5_forbidden_file(root, &relative).is_err()
            {
                note(ExclusionReason::Ignored, &relative);
                continue;
            }
            if ikore_sky::coordinates::profile_for_path(&relative).is_none() {
                note(ExclusionReason::UnsupportedLanguage, &relative);
                continue;
            }
            match std::fs::read(&path) {
                Ok(bytes) if !bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok() => {
                    eligible += 1;
                }
                _ => note(ExclusionReason::Binary, &relative),
            }
        }
    }
    (
        eligible,
        excluded
            .into_iter()
            .map(|(reason, (files, mut examples))| {
                examples.sort();
                ChargeExclusionV1 {
                    reason,
                    files,
                    examples,
                }
            })
            .collect(),
    )
}

/// The repository's main branch: the remote's default, else `main` or `master` when it exists.
/// Read from the repository's files first, then from `git`.
fn main_branch(root: &Path) -> Option<String> {
    if let Some(git_dir) = crate::sky_ui::git_dir_of(root) {
        // A worktree keeps its refs in the common directory.
        let common = std::fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map(|raw| git_dir.join(raw.trim()))
            .unwrap_or_else(|| git_dir.clone());
        if let Ok(head) = std::fs::read_to_string(common.join("refs/remotes/origin/HEAD"))
            && let Some(name) = head.trim().strip_prefix("ref: refs/remotes/origin/")
        {
            return Some(name.to_owned());
        }
        let packed = std::fs::read_to_string(common.join("packed-refs")).unwrap_or_default();
        if let Some(name) = ["main", "master"].into_iter().find(|name| {
            common.join("refs/heads").join(name).is_file()
                || packed
                    .lines()
                    .any(|line| line.ends_with(&format!(" refs/heads/{name}")))
        }) {
            return Some(name.to_owned());
        }
    }
    main_branch_by_git(root)
}

fn main_branch_by_git(root: &Path) -> Option<String> {
    let git = crate::sky_host::git_runner::CoreGitRunner::from_system_path().ok()?;
    let text = |args: &[&str]| -> Option<String> {
        let output = git.run(root, args, None, true).ok()?;
        output
            .success
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    if let Some(remote) = text(&["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]) {
        return Some(remote.trim_start_matches("origin/").to_owned());
    }
    ["main", "master"].into_iter().find_map(|name| {
        text(&["rev-parse", "--verify", "-q", &format!("refs/heads/{name}")])
            .map(|_| name.to_owned())
    })
}

struct ChargeRow {
    id: String,
    project_id: String,
    branch_ref: String,
    head_oid: String,
    state: ChargeState,
    paused: bool,
    may_exceed_quota: bool,
    token_ceiling: Option<u64>,
    choice: DefaultAgentChoice,
    resume_seq: u32,
    estimate: ChargeEstimateV1,
}

fn charge_row(db: &Connection, charge_id: &str) -> Result<Option<ChargeRow>, Error> {
    let row: Option<ChargeRecord> = db
        .query_row(
            "SELECT id, project_id, branch_ref, head_oid, state, paused, may_exceed_quota,
                    token_ceiling, backend, model, resume_seq, estimate_json
               FROM project_charges WHERE id=?1",
            [charge_id],
            |row| {
                Ok((
                    (
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ),
                    (row.get(5)?, row.get(6)?, row.get(7)?),
                    (row.get(8)?, row.get(9)?, row.get(10)?, row.get(11)?),
                ))
            },
        )
        .optional()?;
    row.map(
        |(
            (id, project_id, branch_ref, head_oid, state),
            (paused, may_exceed_quota, ceiling),
            (backend, model, resume_seq, estimate),
        )| {
            Ok(ChargeRow {
                id,
                project_id,
                branch_ref,
                head_oid,
                state: ChargeState::parse(&state),
                paused,
                may_exceed_quota,
                token_ceiling: ceiling.and_then(|value: i64| u64::try_from(value).ok()),
                choice: DefaultAgentChoice { backend, model },
                resume_seq,
                estimate: serde_json::from_str(&estimate).map_err(|error| {
                    Error::Runtime(format!("Charge estimate unreadable: {error}"))
                })?,
            })
        },
    )
    .transpose()
}

/// Moves a running charge from `from` to `to`. Nothing moves a charge that was stopped, paused or
/// moved on meanwhile: `false` then, and the caller drops what it was doing.
fn transition(
    db: &Connection,
    charge_id: &str,
    from: ChargeState,
    to: ChargeState,
    now: &str,
) -> Result<bool, Error> {
    let finished = matches!(to, ChargeState::Done | ChargeState::Stopped);
    Ok(db.execute(
        "UPDATE project_charges SET state=?3, updated_at=?4,
             finished_at=CASE WHEN ?5 THEN ?4 ELSE finished_at END
          WHERE id=?1 AND state=?2 AND paused=0",
        params![charge_id, from.as_db(), to.as_db(), now, finished],
    )? == 1)
}

/// Whether the charge is still in `state` and running.
fn still(db: &Connection, charge_id: &str, state: ChargeState) -> Result<bool, Error> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_charges WHERE id=?1 AND state=?2 AND paused=0)",
        params![charge_id, state.as_db()],
        |row| row.get(0),
    )?)
}

fn set_note(db: &Connection, charge_id: &str, note: &str, now: &str) -> Result<(), Error> {
    db.execute(
        "UPDATE project_charges SET note=?2, updated_at=?3 WHERE id=?1",
        params![charge_id, note, now],
    )?;
    Ok(())
}

fn pause(db: &Connection, charge_id: &str, reason: &str, now: &str) -> Result<(), Error> {
    db.execute(
        "UPDATE project_charges SET paused=1, pause_reason=?2, updated_at=?3
          WHERE id=?1 AND state NOT IN ('done', 'stopped')",
        params![charge_id, reason, now],
    )?;
    Ok(())
}

/// Tokens the CLI reported for an execution's agent runs; `None` when it reported none.
fn execution_tokens(db: &Connection, execution_id: &str) -> Result<Option<u64>, Error> {
    let total: Option<i64> = db.query_row(
        "SELECT SUM(total_tokens) FROM token_usage_records
          WHERE source_kind='terminal_run'
            AND source_id IN (SELECT terminal_run_id FROM pipeline_node_runs
                               WHERE execution_id=?1 AND terminal_run_id IS NOT NULL)",
        [execution_id],
        |row| row.get(0),
    )?;
    Ok(total.and_then(|value| u64::try_from(value).ok()))
}

/// Time the agent's runs took, never the time a batch waited for a slot or the quota.
fn execution_run_ms(db: &Connection, execution_id: &str) -> Result<Option<i64>, Error> {
    Ok(db.query_row(
        "SELECT CAST(SUM((julianday(finished_at) - julianday(started_at)) * 86400000) AS INTEGER)
           FROM pipeline_node_runs
          WHERE execution_id=?1 AND started_at IS NOT NULL AND finished_at IS NOT NULL",
        [execution_id],
        |row| row.get(0),
    )?)
}

/// What only the developer can clear: the charge pauses with it.
const BRANCH_PAUSE_PREFIX: &str = "Check out `";
/// The commit trailer that ties a layer's commit to its charge, so a restart finds it.
/// Whether the tokens the charge spent reached its own ceiling, checked only before a step that
/// spends tokens.
fn ceiling_reached(db: &Connection, charge: &ChargeRow) -> Result<bool, Error> {
    let Some(ceiling) = charge.token_ceiling else {
        return Ok(false);
    };
    let spent: i64 = db.query_row(
        "SELECT (SELECT COALESCE(SUM(tokens), 0) FROM project_charge_batches WHERE charge_id=?1)
              + (SELECT COALESCE(SUM(tokens), 0) FROM project_charge_steps WHERE charge_id=?1)",
        [&charge.id],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(spent).unwrap_or_default() >= ceiling)
}

fn layer_trailer(charge_id: &str, layer: u8) -> String {
    format!("Ikore-Charge: {charge_id} layer {layer}")
}

impl PersistenceService {
    /// The developer's choice for a project that already has code (`N260`): "Do not map" revokes
    /// the consent and stops a charge; "Little by little" grants it; "Load the whole project now"
    /// shows the branch warning first when it applies, then grants it and starts the charge.
    pub fn set_brownfield_onboarding_choice(
        &self,
        project_id: &str,
        choice: OnboardingChoice,
        accept_branch: bool,
    ) -> Result<Option<ChargeStartOutcome>, Error> {
        match choice {
            OnboardingChoice::DoNotMap => {
                self.set_brownfield_onboarding_consent(project_id, false)?;
                if let Some(charge) = self.project_charge(project_id)?
                    && !matches!(charge.state, ChargeState::Done | ChargeState::Stopped)
                {
                    self.stop_project_charge(&charge.id)?;
                }
                Ok(None)
            }
            OnboardingChoice::Gradual => {
                self.set_brownfield_onboarding_consent(project_id, true)?;
                Ok(None)
            }
            OnboardingChoice::WholeProjectNow => {
                // A warning the developer did not accept grants nothing.
                if !accept_branch && let Some(warning) = self.branch_warning(project_id)? {
                    return Ok(Some(warning));
                }
                self.set_brownfield_onboarding_consent(project_id, true)?;
                self.start_project_charge(project_id, "consent", true)
                    .map(Some)
            }
        }
    }

    /// "Load the rest" next to "Sky: N% charted" (`N267`): the charge of what the gradual mode
    /// has not charted yet. Needs the consent.
    pub fn load_the_rest(
        &self,
        project_id: &str,
        accept_branch: bool,
    ) -> Result<ChargeStartOutcome, Error> {
        self.start_project_charge(project_id, "load_the_rest", accept_branch)
    }

    /// What a charge would read and leave out, before any (`N262`): nothing is started and no
    /// token is spent. `None` while Sky has no index of the branch, or without the consent.
    pub fn count_project_charge(
        &self,
        project_id: &str,
    ) -> Result<Option<ChargeEstimateV1>, Error> {
        if !consented_in(&*self.connection()?, project_id)? {
            return Ok(None);
        }
        Ok(self.count_charge(project_id)?.map(|(estimate, _)| estimate))
    }

    /// The warning of `N264` when the checkout is not on the main branch.
    fn branch_warning(&self, project_id: &str) -> Result<Option<ChargeStartOutcome>, Error> {
        let root = self.project_workspace_path(project_id)?;
        let branch = checkout_branch(&root);
        Ok(main_branch(&root)
            .filter(|main| *main != branch)
            .map(|main| ChargeStartOutcome::NeedsBranchConfirmation { branch, main }))
    }

    fn start_project_charge(
        &self,
        project_id: &str,
        started_from: &str,
        accept_branch: bool,
    ) -> Result<ChargeStartOutcome, Error> {
        let refuse = |reason: &str| {
            Ok(ChargeStartOutcome::Refused {
                reason: reason.to_owned(),
            })
        };
        if !consented_in(&*self.connection()?, project_id)? {
            return refuse("No onboarding consent: the charge reads nothing without it.");
        }
        if let Some(live) = self.project_charge(project_id)?
            && !matches!(live.state, ChargeState::Done | ChargeState::Stopped)
        {
            return refuse("A charge of this project is already under way.");
        }
        let root = self.project_workspace_path(project_id)?;
        let branch = checkout_branch(&root);
        let in_git = root.ancestors().any(|dir| dir.join(".git").exists());
        if in_git && branch == "HEAD" {
            return refuse("Check out a branch first: the charge commits each layer on it.");
        }
        if !accept_branch && let Some(warning) = self.branch_warning(project_id)? {
            return Ok(warning);
        }
        let Some(choice) = agent_cli_in(&*self.connection()?, project_id)? else {
            return refuse("Set a CLI and a model for the Integrator to run the charge.");
        };
        if !model_allowed_in(&*self.connection()?, project_id, SKY_CHART, &choice)? {
            return refuse("This project does not allow the Integrator's model.");
        }
        let Some((estimate, head)) = self.count_charge(project_id)? else {
            return refuse("Sky has no index of this branch yet.");
        };
        if estimate.counts.symbols_without_star == 0 {
            return Ok(ChargeStartOutcome::NothingToChart { estimate });
        }
        let id = Uuid::new_v4().to_string();
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        let inserted = tx.execute(
            "INSERT INTO project_charges(id, project_id, branch_ref, head_oid, state, started_from,
                 backend, model, estimate_json, created_at, updated_at)
             SELECT ?1, ?2, ?3, ?4, 'sampling', ?5, ?6, ?7, ?8, ?9, ?9
              WHERE NOT EXISTS(SELECT 1 FROM project_charges
                                WHERE project_id=?2 AND state NOT IN ('done', 'stopped'))",
            params![
                id,
                project_id,
                branch,
                head,
                started_from,
                choice.backend,
                choice.model,
                json(&estimate)?,
                now
            ],
        )?;
        if inserted == 1 {
            // The Teodolito's model is fixed with the charge (`N265`).
            let (portrait, light) =
                super::project_portrait::strongest_model_in(&tx, project_id, &choice)?;
            tx.execute(
                "INSERT INTO project_charge_portrait_models(charge_id, backend, model, light,
                     created_at)
                 VALUES(?1, ?2, ?3, ?4, ?5)",
                params![id, portrait.backend, portrait.model, light, now],
            )?;
        }
        tx.commit()?;
        if inserted == 0 {
            return refuse("A charge of this project is already under way.");
        }
        self.runtime_control.wakeup.notify_waiters();
        Ok(ChargeStartOutcome::Started {
            charge_id: id,
            estimate,
        })
    }

    /// The count at zero tokens from Sky's index of the checkout's branch, and the revision it
    /// describes. `None` without an index.
    fn count_charge(&self, project_id: &str) -> Result<Option<(ChargeEstimateV1, String)>, Error> {
        let Some(rows) = self.checkout_generation_rows(project_id)? else {
            return Ok(None);
        };
        let Some((public, unstarred)) = symbol_counts(&rows) else {
            return Ok(None);
        };
        let head = rows.generation.head_oid.clone();
        let missed = self.missed_symbols(project_id, &head)?;
        let open: Vec<_> = unstarred
            .iter()
            .filter(|symbol| !missed.contains(&(symbol.path.clone(), symbol.locator.clone())))
            .collect();
        let k = {
            let db = self.connection()?;
            Self::read_runtime_setting(&db, super::sky_chart::MAX_SYMBOLS_SETTING)?
                .and_then(|value| value.trim().parse::<u32>().ok())
                .filter(|value| (1..=64).contains(value))
                .unwrap_or(super::sky_chart::DEFAULT_MAX_SYMBOLS)
        };
        let root = self.project_workspace_path(project_id)?;
        let (eligible_files, excluded) = count_files(&root);
        let regions: BTreeSet<&str> = open.iter().map(|symbol| symbol.region.as_str()).collect();
        let without_star = u32::try_from(open.len()).unwrap_or(u32::MAX);
        Ok(Some((
            ChargeEstimateV1 {
                schema_version: CHARGE_ESTIMATE_SCHEMA_VERSION,
                counts: ChargeCountsV1 {
                    eligible_files,
                    public_symbols: u32::try_from(public).unwrap_or(u32::MAX),
                    symbols_without_star: without_star,
                    regions: u32::try_from(regions.len()).unwrap_or(u32::MAX),
                    batches: without_star.div_ceil(k),
                    passes: eligible_files.div_ceil(MAX_FILES_PER_PASS).max(1),
                    symbols_per_batch: k,
                    excluded,
                },
                sample: None,
                estimate: None,
            },
            head,
        )))
    }

    /// The developer saw the estimate and goes on with the rest (`N262`).
    pub fn confirm_project_charge(&self, charge_id: &str) -> Result<(), Error> {
        let db = self.connection()?;
        if !transition(
            &db,
            charge_id,
            ChargeState::AwaitingConfirmation,
            ChargeState::Layer1,
            &now_text(self),
        )? {
            return Err(Error::Validation(
                "Only a charge waiting after its sample can go on.".into(),
            ));
        }
        self.runtime_control.wakeup.notify_waiters();
        Ok(())
    }

    /// Stops a charge: what it already charted stays in `observatory/`; a layer it had not
    /// finished gets no commit (`F28-Q50`). The state changes first, so no new batch starts.
    pub fn stop_project_charge(&self, charge_id: &str) -> Result<(), Error> {
        let running: Vec<String> = {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let now = now_text(self);
            tx.execute(
                "UPDATE project_charges SET state='stopped', updated_at=?2, finished_at=?2
                  WHERE id=?1 AND state NOT IN ('done', 'stopped')",
                params![charge_id, now],
            )?;
            let running = tx
                .prepare(
                    "SELECT execution_id FROM project_charge_batches
                      WHERE charge_id=?1 AND state='running'",
                )?
                .query_map([charge_id], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            tx.execute(
                "UPDATE project_charge_batches SET state='failed', finished_at=?2
                  WHERE charge_id=?1 AND state='running'",
                params![charge_id, now],
            )?;
            let mut running = running;
            running.extend(
                tx.prepare(
                    "SELECT execution_id FROM project_charge_steps
                      WHERE charge_id=?1 AND state='running'",
                )?
                .query_map([charge_id], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?,
            );
            tx.execute(
                "UPDATE project_charge_steps SET state='failed', finished_at=?2
                  WHERE charge_id=?1 AND state='running'",
                params![charge_id, now],
            )?;
            tx.commit()?;
            running
        };
        for execution in running {
            let _ = self.stop_pipeline_execution(&execution);
        }
        Ok(())
    }

    /// Pauses a charge between batches; the batch running now finishes.
    pub fn pause_project_charge(&self, charge_id: &str) -> Result<(), Error> {
        let db = self.connection()?;
        pause(&db, charge_id, "Paused by the developer.", &now_text(self))
    }

    /// Takes a paused charge up again at its next batch. Failures before the pause no longer
    /// count toward the two in a row.
    pub fn resume_project_charge(&self, charge_id: &str) -> Result<(), Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let resumed = tx.execute(
            "UPDATE project_charges SET paused=0, pause_reason=NULL, updated_at=?2,
                 resume_seq=(SELECT COALESCE(MAX(seq), 0) FROM project_charge_batches
                              WHERE charge_id=?1)
              WHERE id=?1 AND state NOT IN ('done', 'stopped')",
            params![charge_id, now_text(self)],
        )?;
        // The failed steps of layers 3 and 4 count again from here too.
        if resumed == 1 {
            tx.execute(
                "INSERT INTO project_charge_resume_points(charge_id, step_seq)
                 VALUES(?1, (SELECT COALESCE(MAX(seq), 0) FROM project_charge_steps
                              WHERE charge_id=?1))
                 ON CONFLICT(charge_id) DO UPDATE SET step_seq=excluded.step_seq",
                [charge_id],
            )?;
        }
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(())
    }

    /// Lets this charge pass the quota cap (`N106`) and sets its own token ceiling (`N263`).
    pub fn set_project_charge_limits(
        &self,
        charge_id: &str,
        may_exceed_quota: bool,
        token_ceiling: Option<u64>,
    ) -> Result<(), Error> {
        if token_ceiling == Some(0) {
            return Err(Error::Validation(
                "A token ceiling is a positive number of tokens.".into(),
            ));
        }
        let db = self.connection()?;
        let changed = db.execute(
            "UPDATE project_charges SET may_exceed_quota=?2, token_ceiling=?3, updated_at=?4
              WHERE id=?1 AND state NOT IN ('done', 'stopped')",
            params![
                charge_id,
                may_exceed_quota,
                token_ceiling.and_then(|value| i64::try_from(value).ok()),
                now_text(self)
            ],
        )?;
        if changed == 0 {
            return Err(Error::Validation(
                "Only a charge under way takes new limits.".into(),
            ));
        }
        Ok(())
    }

    /// The project's latest charge.
    pub fn project_charge(&self, project_id: &str) -> Result<Option<ProjectChargeView>, Error> {
        let db = self.connection()?;
        let id: Option<String> = db
            .query_row(
                "SELECT id FROM project_charges WHERE project_id=?1
                  ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [project_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(id) = id else {
            return Ok(None);
        };
        let Some(charge) = charge_row(&db, &id)? else {
            return Ok(None);
        };
        let (pause_reason, note): (Option<String>, Option<String>) = db.query_row(
            "SELECT pause_reason, note FROM project_charges WHERE id=?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let batches = db
            .prepare(
                "SELECT seq, phase, execution_id, symbols, state, tokens, duration_ms FROM (
                     SELECT seq, phase, execution_id, symbols, state, tokens, duration_ms
                       FROM project_charge_batches WHERE charge_id=?1
                     UNION ALL
                     SELECT seq, phase, execution_id, json_array_length(items_json), state,
                            tokens, duration_ms
                       FROM project_charge_steps WHERE charge_id=?1)
                  ORDER BY CASE phase WHEN 'layer_3' THEN 1 WHEN 'layer_4' THEN 2 ELSE 0 END, seq",
            )?
            .query_map([&id], |row| {
                Ok(ChargeBatchView {
                    seq: row.get(0)?,
                    phase: row.get(1)?,
                    execution_id: row.get(2)?,
                    symbols: row.get(3)?,
                    state: row.get(4)?,
                    tokens: row
                        .get::<_, Option<i64>>(5)?
                        .and_then(|value| u64::try_from(value).ok()),
                    duration_ms: row
                        .get::<_, Option<i64>>(6)?
                        .and_then(|value| u64::try_from(value).ok()),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let commits = db
            .prepare(
                "SELECT layer, commit_sha, branch_ref, files FROM project_charge_commits
                  WHERE charge_id=?1 ORDER BY layer",
            )?
            .query_map([&id], |row| {
                Ok(ChargeCommitView {
                    layer: row.get(0)?,
                    commit_sha: row.get(1)?,
                    branch_ref: row.get(2)?,
                    files: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(ProjectChargeView {
            id,
            branch_ref: charge.branch_ref,
            head_oid: charge.head_oid,
            state: charge.state,
            paused: charge.paused,
            pause_reason,
            may_exceed_quota: charge.may_exceed_quota,
            token_ceiling: charge.token_ceiling,
            estimate: charge.estimate,
            note,
            batches,
            commits,
        }))
    }

    /// The lane's pass over the live charges: one step of each, between batches. A charge paused
    /// only because the checkout was elsewhere goes on by itself once it is back.
    pub(crate) async fn advance_project_charges(&self) -> Result<bool, Error> {
        let live: Vec<(String, bool, Option<String>)> = {
            let db = self.connection()?;
            db.prepare(
                "SELECT id, paused, pause_reason FROM project_charges
                  WHERE state NOT IN ('done', 'stopped') ORDER BY created_at",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?
        };
        let mut moved = false;
        for (charge_id, paused, reason) in live {
            if paused {
                let back = reason
                    .as_deref()
                    .is_some_and(|reason| reason.starts_with(BRANCH_PAUSE_PREFIX))
                    && self.checkout_is_back(&charge_id)?;
                if !back {
                    continue;
                }
                self.resume_project_charge(&charge_id)?;
            }
            match self.advance_project_charge(&charge_id).await {
                Ok(step) => moved |= step,
                Err(error) => eprintln!("project charge {charge_id}: {error}"),
            }
        }
        Ok(moved)
    }

    fn checkout_is_back(&self, charge_id: &str) -> Result<bool, Error> {
        let Some(charge) = charge_row(&*self.connection()?, charge_id)? else {
            return Ok(false);
        };
        let root = self.project_workspace_path(&charge.project_id)?;
        Ok(checkout_branch(&root) == charge.branch_ref)
    }

    /// One step of a charge. `true` when it started or finished something.
    pub(crate) async fn advance_project_charge(&self, charge_id: &str) -> Result<bool, Error> {
        let Some(charge) = charge_row(&*self.connection()?, charge_id)? else {
            return Ok(false);
        };
        if charge.paused || matches!(charge.state, ChargeState::Done | ChargeState::Stopped) {
            return Ok(false);
        }
        let now = now_text(self);
        let root = self.project_workspace_path(&charge.project_id)?;
        if !consented_in(&*self.connection()?, &charge.project_id)? {
            self.stop_project_charge(charge_id)?;
            return Ok(true);
        }
        // The charge never switches branches; it waits for the checkout (`N264`).
        let checkout = checkout_branch(&root);
        if checkout != charge.branch_ref {
            pause(
                &*self.connection()?,
                charge_id,
                &format!(
                    "{BRANCH_PAUSE_PREFIX}{}` to go on with the charge; the checkout is on `{checkout}`.",
                    charge.branch_ref
                ),
                &now,
            )?;
            return Ok(false);
        }
        // The batch that ended is recorded first; the next one may start in the same step.
        let settled = self.settle_charge_batches(&charge)? | self.settle_charge_steps(&charge)?;
        let Some(charge) = charge_row(&*self.connection()?, charge_id)? else {
            return Ok(settled);
        };
        if charge.paused {
            return Ok(settled);
        }
        let running: bool = self.connection()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_charge_batches WHERE charge_id=?1 AND state='running')
                 OR EXISTS(SELECT 1 FROM project_charge_steps WHERE charge_id=?1 AND state='running')",
            [charge_id],
            |row| row.get(0),
        )?;
        // A pulsation gets the checkout between batches (`N263`).
        if running || pulsing_in(&*self.connection()?, &charge.project_id)? {
            return Ok(settled);
        }
        self.revalidate_revision(&charge)?;
        let stepped = match charge.state {
            ChargeState::Sampling => self.sample_step(&charge)?,
            ChargeState::AwaitingConfirmation => false,
            ChargeState::Layer1 => self.skeleton_step(&charge, &root).await?,
            ChargeState::Layer2 => self.stars_step(&charge, &root).await?,
            ChargeState::Layer3 => self.summaries_step(&charge, &root).await?,
            ChargeState::Layer4 => self.portrait_step(&charge, &root).await?,
            // The review never holds the charge (`N266`): it ends after layer 4.
            ChargeState::Review | ChargeState::Done | ChargeState::Stopped => false,
        };
        Ok(settled || stepped)
    }

    /// When the code moved since the charge counted, the count follows Sky's index of the code as
    /// it is now; what the charge already charted stays charted (`F28-Q50`).
    fn revalidate_revision(&self, charge: &ChargeRow) -> Result<(), Error> {
        let Some(rows) = self.checkout_generation_rows(&charge.project_id)? else {
            return Ok(());
        };
        if rows.generation.head_oid == charge.head_oid {
            return Ok(());
        }
        let Some((fresh, head)) = self.count_charge(&charge.project_id)? else {
            return Ok(());
        };
        let mut estimate = charge.estimate.clone();
        estimate.counts = fresh.counts;
        let db = self.connection()?;
        db.execute(
            "UPDATE project_charges SET head_oid=?2, estimate_json=?3, note=?4, updated_at=?5
              WHERE id=?1",
            params![
                charge.id,
                head,
                json(&estimate)?,
                "The code changed since the charge counted; the count follows the code as it is now.",
                now_text(self)
            ],
        )?;
        Ok(())
    }

    /// Records the batches whose execution ended: what each measured. Two failed batches in a
    /// row since the last resume pause the charge. `true` when one ended.
    fn settle_charge_batches(&self, charge: &ChargeRow) -> Result<bool, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        let ended: Vec<(u32, String, String)> = tx
            .prepare(
                "SELECT b.seq, b.execution_id, e.status FROM project_charge_batches b
                   JOIN pipeline_executions e ON e.id=b.execution_id
                  WHERE b.charge_id=?1 AND b.state='running'
                    AND e.status IN ('completed', 'failed', 'cancelled')",
            )?
            .query_map([&charge.id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<_, _>>()?;
        let any = !ended.is_empty();
        for (seq, execution, status) in ended {
            let tokens = execution_tokens(&tx, &execution)?;
            let duration = execution_run_ms(&tx, &execution)?;
            tx.execute(
                "UPDATE project_charge_batches SET state=?3, tokens=?4, duration_ms=?5, finished_at=?6
                  WHERE charge_id=?1 AND seq=?2",
                params![
                    charge.id,
                    seq,
                    if status == "completed" {
                        "completed"
                    } else {
                        "failed"
                    },
                    tokens.and_then(|value| i64::try_from(value).ok()),
                    duration.map(|value| value.max(0)),
                    now
                ],
            )?;
        }
        if any {
            let last: Vec<String> = tx
                .prepare(
                    "SELECT state FROM project_charge_batches WHERE charge_id=?1 AND seq>?3
                      ORDER BY seq DESC LIMIT ?2",
                )?
                .query_map(
                    params![charge.id, FAILED_BATCHES_IN_A_ROW, charge.resume_seq],
                    |row| row.get(0),
                )?
                .collect::<Result<_, _>>()?;
            if last.len() == FAILED_BATCHES_IN_A_ROW as usize
                && last.iter().all(|state| state == "failed")
            {
                pause(
                    &tx,
                    &charge.id,
                    "The Sky Charter failed twice in a row; resume the charge to try again.",
                    &now,
                )?;
            }
        }
        tx.commit()?;
        Ok(any)
    }

    /// Symbols the charge may still chart now, from Sky's index of the checkout.
    fn symbols_left(&self, charge: &ChargeRow) -> Result<Option<usize>, Error> {
        let Some(rows) = self.checkout_generation_rows(&charge.project_id)? else {
            return Ok(None);
        };
        let Some((_, unstarred)) = symbol_counts(&rows) else {
            return Ok(None);
        };
        let missed = self.missed_symbols(&charge.project_id, &rows.generation.head_oid)?;
        Ok(Some(
            unstarred
                .iter()
                .filter(|symbol| !missed.contains(&(symbol.path.clone(), symbol.locator.clone())))
                .count(),
        ))
    }

    /// Starts the next batch of the Sky Charter for the charge, or says why it could not. The
    /// ceiling and the conditions that never clear by themselves are checked here, before any
    /// token is spent.
    fn start_charge_batch(&self, charge: &ChargeRow) -> Result<BatchStart, Error> {
        let now = now_text(self);
        let Some(left) = self.symbols_left(charge)? else {
            pause(
                &*self.connection()?,
                &charge.id,
                "Sky has no index of this branch; the charge waits for it.",
                &now,
            )?;
            return Ok(BatchStart::Waiting);
        };
        if left == 0 {
            return Ok(BatchStart::NothingLeft);
        }
        {
            let db = self.connection()?;
            if !enabled_in(&db, &charge.project_id, SKY_CHART)? {
                pause(
                    &db,
                    &charge.id,
                    "The Sky chart is turned off in this project.",
                    &now,
                )?;
                return Ok(BatchStart::Waiting);
            }
            if !model_allowed_in(&db, &charge.project_id, SKY_CHART, &charge.choice)? {
                pause(
                    &db,
                    &charge.id,
                    "This project no longer allows the model the charge started with.",
                    &now,
                )?;
                return Ok(BatchStart::Waiting);
            }
            if ceiling_reached(&db, charge)? {
                pause(
                    &db,
                    &charge.id,
                    "The charge reached its own token ceiling.",
                    &now,
                )?;
                return Ok(BatchStart::Waiting);
            }
        }
        match self.start_sky_chart(
            &charge.project_id,
            ChartOrigin::Charge {
                charge_id: charge.id.clone(),
                may_exceed_quota: charge.may_exceed_quota,
                choice: charge.choice.clone(),
            },
        )? {
            ChartStart::Started { .. } => Ok(BatchStart::Started),
            // Another chart runs, or a pulsation began: the next pass tries again.
            ChartStart::Skipped { reason } => {
                set_note(&*self.connection()?, &charge.id, &reason, &now)?;
                Ok(BatchStart::Waiting)
            }
        }
    }

    /// The sample: two completed batches (fewer when the project is smaller), then the estimate
    /// and the developer's confirmation. A failed batch is retried; two in a row pause.
    fn sample_step(&self, charge: &ChargeRow) -> Result<bool, Error> {
        let completed: Vec<SampleBatch> = {
            let db = self.connection()?;
            db.prepare(
                "SELECT symbols, tokens, duration_ms FROM project_charge_batches
                  WHERE charge_id=?1 AND phase='sample' AND state='completed'",
            )?
            .query_map([&charge.id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<_, _>>()?
        };
        let planned = SAMPLE_BATCHES.min(charge.estimate.counts.batches.max(1)) as usize;
        if completed.len() < planned {
            match self.start_charge_batch(charge)? {
                BatchStart::Started => return Ok(true),
                BatchStart::Waiting => return Ok(false),
                BatchStart::NothingLeft if completed.is_empty() => {
                    // Everything got charted elsewhere meanwhile: nothing to estimate.
                    return self.finish_without_layers(charge);
                }
                BatchStart::NothingLeft => {}
            }
        }
        // The estimate from what the sample measured (`N102`).
        let tokens: Vec<i64> = completed
            .iter()
            .filter_map(|(_, tokens, _)| *tokens)
            .collect();
        let sample = ChargeSampleV1 {
            batches: u32::try_from(completed.len()).unwrap_or(u32::MAX),
            symbols: completed.iter().map(|(symbols, _, _)| symbols).sum(),
            duration_ms: completed
                .iter()
                .filter_map(|(_, _, duration)| *duration)
                .map(|value| u64::try_from(value).unwrap_or_default())
                .sum(),
            tokens: (!tokens.is_empty() && tokens.len() == completed.len()).then(|| {
                tokens
                    .iter()
                    .map(|value| u64::try_from(*value).unwrap_or_default())
                    .sum()
            }),
        };
        let mut estimate = charge.estimate.clone();
        let mut counts = estimate.counts.clone();
        counts.symbols_without_star = counts.symbols_without_star.saturating_sub(sample.symbols);
        estimate.estimate = Some(ChargeEstimateV1::project(&counts, &sample));
        estimate.sample = Some(sample);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        if !transition(
            &tx,
            &charge.id,
            ChargeState::Sampling,
            ChargeState::AwaitingConfirmation,
            &now,
        )? {
            return Ok(false);
        }
        tx.execute(
            "UPDATE project_charges SET estimate_json=?2 WHERE id=?1",
            params![charge.id, json(&estimate)?],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Ends a charge that has nothing left to chart before any layer.
    fn finish_without_layers(&self, charge: &ChargeRow) -> Result<bool, Error> {
        let db = self.connection()?;
        let moved = transition(
            &db,
            &charge.id,
            charge.state,
            ChargeState::Done,
            &now_text(self),
        )?;
        if moved {
            set_note(
                &db,
                &charge.id,
                "Every public symbol already has a Star.",
                &now_text(self),
            )?;
        }
        Ok(moved)
    }

    /// Waits while a chart or a repair of the project runs: their files are not the charge's.
    /// The charge's own summaries and portrait are its steps, never "others".
    fn others_writing(&self, charge: &ChargeRow) -> Result<bool, Error> {
        Ok(self.connection()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_executions
                WHERE project_id=?1 AND pipeline_id IN (?2, ?3)
                  AND status IN ('queued', 'running', 'paused', 'interrupted'))",
            params![
                charge.project_id,
                SKY_CHART,
                super::pipeline_defaults::STAR_REPAIR
            ],
            |row| row.get(0),
        )?)
    }

    /// Layer 1: a Constellation for each Region that has none, then its commit.
    async fn skeleton_step(&self, charge: &ChargeRow, root: &Path) -> Result<bool, Error> {
        if self.others_writing(charge)? {
            return Ok(false);
        }
        let failures = self.ensure_region_constellations(charge, root)?;
        if !failures.is_empty() {
            pause(
                &*self.connection()?,
                &charge.id,
                &format!("Layer 1 is incomplete: {}", failures.join("; ")),
                &now_text(self),
            )?;
            return Ok(false);
        }
        self.finish_layer(
            charge,
            root,
            1,
            "the skeleton",
            ChargeState::Layer1,
            ChargeState::Layer2,
        )
        .await
    }

    /// Layer 2: batches of the Sky Charter until every public symbol has a Star, then the commit.
    async fn stars_step(&self, charge: &ChargeRow, root: &Path) -> Result<bool, Error> {
        match self.start_charge_batch(charge)? {
            BatchStart::Started => Ok(true),
            BatchStart::Waiting => Ok(false),
            BatchStart::NothingLeft => {
                if self.others_writing(charge)? {
                    return Ok(false);
                }
                self.finish_layer(
                    charge,
                    root,
                    2,
                    "the Stars",
                    ChargeState::Layer2,
                    ChargeState::Layer3,
                )
                .await
            }
        }
    }

    /// Records the steps of layers 3 and 4 whose execution ended. Two failed steps in a row pause
    /// the charge. `true` when one ended.
    fn settle_charge_steps(&self, charge: &ChargeRow) -> Result<bool, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        let ended: Vec<(u32, String, String)> = tx
            .prepare(
                "SELECT s.seq, s.execution_id, e.status FROM project_charge_steps s
                   JOIN pipeline_executions e ON e.id=s.execution_id
                  WHERE s.charge_id=?1 AND s.state='running'
                    AND e.status IN ('completed', 'failed', 'cancelled')",
            )?
            .query_map([&charge.id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<_, _>>()?;
        let any = !ended.is_empty();
        for (seq, execution, status) in ended {
            let tokens = execution_tokens(&tx, &execution)?;
            let duration = execution_run_ms(&tx, &execution)?;
            tx.execute(
                "UPDATE project_charge_steps SET state=?3, tokens=?4, duration_ms=?5, finished_at=?6
                  WHERE charge_id=?1 AND seq=?2",
                params![
                    charge.id,
                    seq,
                    if status == "completed" {
                        "completed"
                    } else {
                        "failed"
                    },
                    tokens.and_then(|value| i64::try_from(value).ok()),
                    duration.map(|value| value.max(0)),
                    now
                ],
            )?;
        }
        if any {
            let last: Vec<String> = tx
                .prepare(
                    "SELECT state FROM project_charge_steps
                      WHERE charge_id=?1
                        AND seq > COALESCE((SELECT step_seq FROM project_charge_resume_points
                                             WHERE charge_id=?1), 0)
                      ORDER BY seq DESC LIMIT ?2",
                )?
                .query_map(params![charge.id, FAILED_BATCHES_IN_A_ROW], |row| {
                    row.get(0)
                })?
                .collect::<Result<_, _>>()?;
            if last.len() == FAILED_BATCHES_IN_A_ROW as usize
                && last.iter().all(|state| state == "failed")
            {
                pause(
                    &tx,
                    &charge.id,
                    "A step of the charge failed twice in a row; resume the charge to try again.",
                    &now,
                )?;
            }
        }
        tx.commit()?;
        Ok(any)
    }

    fn step_started(&self, charge: &ChargeRow, start: StepStart) -> Result<bool, Error> {
        let now = now_text(self);
        match start {
            StepStart::Started(_) => Ok(true),
            StepStart::Pause(reason) => {
                pause(&*self.connection()?, &charge.id, &reason, &now)?;
                Ok(false)
            }
            StepStart::Wait(reason) => {
                set_note(&*self.connection()?, &charge.id, &reason, &now)?;
                Ok(false)
            }
        }
    }

    /// Layer 3: the `Purpose` of each module from its Stars, a batch at a time, then the commit.
    async fn summaries_step(&self, charge: &ChargeRow, root: &Path) -> Result<bool, Error> {
        if self.others_writing(charge)? {
            return Ok(false);
        }
        let Some(items) = self.summary_items(&charge.id, root)? else {
            pause(
                &*self.connection()?,
                &charge.id,
                "The Observatory could not be read; layer 3 waits for it to be fixed.",
                &now_text(self),
            )?;
            return Ok(false);
        };
        if items.is_empty() {
            return self
                .finish_layer(
                    charge,
                    root,
                    3,
                    "the module summaries",
                    ChargeState::Layer3,
                    ChargeState::Layer4,
                )
                .await;
        }
        if ceiling_reached(&*self.connection()?, charge)? {
            pause(
                &*self.connection()?,
                &charge.id,
                "The charge reached its own token ceiling.",
                &now_text(self),
            )?;
            return Ok(false);
        }
        let take = self.summary_batch_size()?.min(items.len());
        let start = self.start_summary_step(
            &charge.id,
            &charge.project_id,
            &charge.branch_ref,
            &charge.choice,
            charge.may_exceed_quota,
            &items[..take],
        )?;
        self.step_started(charge, start)
    }

    /// Layer 4: the facts at zero tokens, the Teodolito's portrait in the `hub`, then the commit.
    /// The proposals wait for the developer; they are never in this commit (`N264`).
    async fn portrait_step(&self, charge: &ChargeRow, root: &Path) -> Result<bool, Error> {
        let written: bool = self.connection()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM architecture_portraits
                WHERE charge_id=?1 AND map_json IS NOT NULL)",
            [&charge.id],
            |row| row.get(0),
        )?;
        if written {
            if self.others_writing(charge)? {
                return Ok(false);
            }
            return self
                .finish_layer(
                    charge,
                    root,
                    4,
                    "the portrait",
                    ChargeState::Layer4,
                    ChargeState::Done,
                )
                .await;
        }
        // The import graph being read now would make the facts partial: wait for it.
        let reading: bool = self.connection()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE project_id=?1
                AND kind IN ('brownfield_map', 'brownfield_resolve') AND status='running')",
            [&charge.project_id],
            |row| row.get(0),
        )?;
        if reading {
            set_note(
                &*self.connection()?,
                &charge.id,
                "The import graph is being read; the portrait waits for it.",
                &now_text(self),
            )?;
            return Ok(false);
        }
        if ceiling_reached(&*self.connection()?, charge)? {
            pause(
                &*self.connection()?,
                &charge.id,
                "The charge reached its own token ceiling.",
                &now_text(self),
            )?;
            return Ok(false);
        }
        let pinned: Option<(String, String, bool)> = self
            .connection()?
            .query_row(
                "SELECT backend, model, light FROM project_charge_portrait_models WHERE charge_id=?1",
                [&charge.id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (choice, light) = match pinned {
            Some((backend, model, light)) => (DefaultAgentChoice { backend, model }, light),
            None => super::project_portrait::strongest_model_in(
                &*self.connection()?,
                &charge.project_id,
                &charge.choice,
            )?,
        };
        let start = self.start_portrait_step(
            &charge.id,
            &charge.project_id,
            &charge.branch_ref,
            &choice,
            light,
            charge.may_exceed_quota,
        )?;
        self.step_started(charge, start)
    }

    /// Ensures a Constellation per Region of the public symbols that has none, through Sky's own
    /// tools so the notes are validated and indexed like any proposal, and records the files it
    /// wrote for the layer's commit. Returns what failed; nothing failed is the only success.
    fn ensure_region_constellations(
        &self,
        charge: &ChargeRow,
        root: &Path,
    ) -> Result<Vec<String>, Error> {
        use crate::pipeline_files::sky_matrix::{DefaultAgentRole, InitialSkyAccess};
        let Some(rows) = self.checkout_generation_rows(&charge.project_id)? else {
            return Ok(vec!["Sky has no index of this branch.".to_owned()]);
        };
        let Some((_, unstarred)) = symbol_counts(&rows) else {
            return Ok(vec!["Sky's index needs a rebuild.".to_owned()]);
        };
        let covered: BTreeSet<String> = rows
            .constellations
            .iter()
            .filter_map(|constellation| constellation.region.clone())
            .collect();
        let regions: BTreeSet<String> = unstarred
            .iter()
            .map(|symbol| symbol.region.clone())
            .filter(|region| !covered.contains(region))
            .collect();
        if regions.is_empty() {
            return Ok(Vec::new());
        }
        let InitialSkyAccess::Grant(grant) =
            crate::pipeline_files::sky_matrix::initial_sky_access(DefaultAgentRole::SkyChart)
        else {
            return Ok(vec!["The chart has no Sky access.".to_owned()]);
        };
        let key = ikore_sky::tools::ExecutionId(format!("charge-skeleton:{}", charge.id));
        let app = crate::sky_host::app::sky_app(self.database_path());
        app.attach_persistence(self.clone());
        let mut step =
            match app.prepare_pipeline_context(&charge.project_id, root, &key, &grant, None) {
                Ok(step) => step,
                Err(error) => return Ok(vec![error.error.message]),
            };
        // The app writes this layer itself, one Constellation per Region: the limit that
        // bounds what an agent proposes in one step does not apply to it.
        step.transport.policy.proposal_limit = u32::try_from(regions.len()).unwrap_or(u32::MAX);
        if let Err(error) = app.open_pipeline_step(&step, None) {
            return Ok(vec![error.error.message]);
        }
        let mut failures = Vec::new();
        let mut used: BTreeSet<String> = BTreeSet::new();
        for (index, region) in regions.iter().enumerate() {
            let base: String = region
                .chars()
                .map(|character| {
                    if character.is_ascii_alphanumeric() {
                        character.to_ascii_lowercase()
                    } else {
                        '-'
                    }
                })
                .collect::<String>()
                .trim_matches('-')
                .to_owned();
            let base = if base.is_empty() {
                "root".to_owned()
            } else {
                base
            };
            let mut slug = base.clone();
            let mut suffix = 2;
            while !used.insert(slug.clone()) {
                slug = format!("{base}-{suffix}");
                suffix += 1;
            }
            let request = serde_json::json!({
                "op": "ensure",
                "key": format!("region-{index}"),
                "path": format!("components/{slug}.md"),
                "type": "component",
                "title": if region == "." { "Project root" } else { region.as_str() },
                "region": region,
            });
            if let Err(error) = ikore_sky::tools::dispatch_api_tool_call(
                app.transport().tools(),
                &step.transport.context,
                &step.transport.policy,
                &format!("skeleton-{index}"),
                "propose_constellation",
                &request,
            ) {
                failures.push(format!("`{region}`: {}", error.error.message));
            }
        }
        if !failures.is_empty() {
            app.transport().tools().states().discard(&key);
            return Ok(failures);
        }
        let published = app.publish_stage(&charge.project_id, root, &key);
        app.writer().flush();
        app.transport().tools().states().discard(&key);
        match published {
            Ok((_, report)) => {
                let db = self.connection()?;
                for path in &report.published_paths {
                    db.execute(
                        "INSERT OR IGNORE INTO project_charge_paths(charge_id, layer, path)
                         VALUES(?1, 1, ?2)",
                        params![charge.id, path],
                    )?;
                }
                Ok(Vec::new())
            }
            Err(error) => Ok(vec![error.error.message]),
        }
    }

    /// Commits the files the layer wrote, on the charge's branch, in the developer's name,
    /// without push (`N261`), in the project's Git queue; then records the commit and moves the
    /// charge on, both only while it is still in `from`. Outside Git, the layer is recorded
    /// without a commit. A restart after the commit finds it by its trailer.
    async fn finish_layer(
        &self,
        charge: &ChargeRow,
        root: &Path,
        layer: u8,
        name: &str,
        from: ChargeState,
        to: ChargeState,
    ) -> Result<bool, Error> {
        let files: Vec<String> = {
            let db = self.connection()?;
            db.prepare(
                "SELECT path FROM project_charge_paths WHERE charge_id=?1 AND layer=?2
                  ORDER BY path",
            )?
            .query_map(params![charge.id, layer], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?
            .into_iter()
            .filter(|path| path.starts_with("observatory/"))
            .collect()
        };
        let in_git = root.ancestors().any(|dir| dir.join(".git").exists());
        let trailer = layer_trailer(&charge.id, layer);
        let sha = if !in_git || files.is_empty() {
            None
        } else {
            let lock = self.git_locks().lock_for(&charge.project_id);
            let _guard = lock
                .acquire(crate::git_tool::admission::Priority::Background)
                .await;
            // A stop or pause that landed meanwhile commits nothing.
            if !still(&*self.connection()?, &charge.id, from)? {
                return Ok(false);
            }
            if let Some(sha) = self.find_commit_with(root, &trailer).await {
                Some(sha)
            } else {
                let message =
                    format!("Sky: chart the project, layer {layer} of 4 ({name})\n\n{trailer}\n");
                match self
                    .commit_paths(
                        &charge.project_id,
                        root,
                        Some(&charge.branch_ref),
                        &files,
                        &message,
                        &format!("ikore-charge-{}-{layer}", charge.id),
                    )
                    .await
                {
                    Ok(PathCommit::Committed { sha, .. }) => Some(sha),
                    Ok(PathCommit::Nothing) => None,
                    Ok(PathCommit::Hook(output)) => {
                        pause(
                            &*self.connection()?,
                            &charge.id,
                            &format!("A commit hook refused layer {layer}: {output}"),
                            &now_text(self),
                        )?;
                        return Ok(false);
                    }
                    Err(error) => {
                        // Git may fail for a moment (a process that could not start): the next
                        // pass tries again; only a failure that keeps coming back pauses.
                        let db = self.connection()?;
                        let failures: u32 = db.query_row(
                            "UPDATE project_charges SET commit_failures=commit_failures+1,
                                 note=?2, updated_at=?3
                              WHERE id=?1 RETURNING commit_failures",
                            params![
                                charge.id,
                                format!("Layer {layer} could not be committed yet: {error}"),
                                now_text(self)
                            ],
                            |row| row.get(0),
                        )?;
                        if failures >= COMMIT_FAILURES_BEFORE_PAUSE {
                            pause(
                                &db,
                                &charge.id,
                                &format!("Layer {layer} could not be committed: {error}"),
                                &now_text(self),
                            )?;
                        }
                        return Ok(false);
                    }
                }
            }
        };
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_text(self);
        if !transition(&tx, &charge.id, from, to, &now)? {
            return Ok(false);
        }
        tx.execute(
            "UPDATE project_charges SET commit_failures=0 WHERE id=?1",
            [&charge.id],
        )?;
        tx.execute(
            "INSERT INTO project_charge_commits(charge_id, layer, commit_sha, branch_ref, files,
                 created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(charge_id, layer) DO NOTHING",
            params![
                charge.id,
                layer,
                sha,
                charge.branch_ref,
                u32::try_from(files.len()).unwrap_or(u32::MAX),
                now
            ],
        )?;
        if to == ChargeState::Done {
            set_note(
                &tx,
                &charge.id,
                "The four layers are committed; the proposals wait for your review.",
                &now,
            )?;
        }
        tx.commit()?;
        Ok(true)
    }
}

/// The columns of a charge row, grouped to keep the tuple readable.
type ChargeRecord = (
    (String, String, String, String, String),
    (bool, bool, Option<i64>),
    (String, String, u32, String),
);

/// Symbols, tokens and duration of one sample batch.
type SampleBatch = (u32, Option<i64>, Option<i64>);

enum BatchStart {
    Started,
    /// Not now: the reason is on the charge.
    Waiting,
    /// Every public symbol the charge may chart has a Star.
    NothingLeft,
}

#[cfg(test)]
#[path = "charge_tests.rs"]
mod tests;
