//! The Claude measurement series (`F28-Q39` amendment, `F28-Q117`): 54 cells on one
//! profile, `claude-haiku-5-5` at `medium` for every role.
//!
//! One invocation runs one cell and stops. Before it, the last plan windows the CLI
//! reported must have room, and the full reservation is committed to the allowance, so
//! an interrupted cell keeps it. `f28_bench::claude_shim` watches every call. The Codex
//! diaries in the same folder are never written.
//!
//! Never invoked by default tests.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ikore_contracts::architecture::{
    ArchitectureMapV1, CHARGE_ESTIMATE_SCHEMA_VERSION, ChargeCountsV1, ChargeEstimateV1,
};
use ikore_contracts::forge::ArchitectureBaseV1;
use ikore_core::persistence_service::{ChargeStartOutcome, ChargeState};
use ikore_core::terminals::{CliBackend, SAFE_ENVIRONMENT};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::bb1;
use super::claude_shim::{self, CLAUDE_EFFORT, CLAUDE_MODEL, ClaudeShim, Summary};
use super::consumption::{Budget, CellStatus, FailureKind, Ledger, Next};
use super::forge::{self, Measured, Mode, Reach, Settings, Trial};
use super::live_codex::{
    Bb1PollStop, LiveIkoreHarness, bb1_stars_poll_decision, check_db_terminal_failure,
    copy_dir_recursive, git_cmd, prepare_bb1_repo, read_db_provenance_summary,
};
use super::live_forge::{
    BenchAgent, DeliveryInput, ForgeTrialHarness, TrialProbe, materialize_trial_workspace,
    run_i0_trial, run_r4_trial, verify_all_pinned_corpus_blobs,
};

/// The profile recorded in the plan, the allowance and every receipt.
pub const CLAUDE_PROFILE: &str = "claude-haiku-5-5@medium";
pub const CLAUDE_DRIVER_ID: &str = "claude-code-haiku55-medium-v1";
/// Cells plus the reserve for redone ones.
pub const AUTHORIZED_TOTAL_TOKENS: u64 = 25_000_000;
pub const PER_ATTEMPT_TOKENS: u64 = 400_000;
pub const FORGE_GROUP_TOKENS: u64 = 7_200_000;
pub const BB2_GROUP_TOKENS: u64 = 10_800_000;
pub const BB3_GROUP_TOKENS: u64 = 2_400_000;
pub const BB1_GROUP_TOKENS: u64 = 1_900_000;
const STARS_CEILING: u64 = 1_600_000;
const PORTRAIT_CEILING: u64 = 150_000;
/// The probe is one short call; this covers it.
const PROBE_CEILING: u64 = 100_000;
const STARS_TARGET_SYMBOLS: u32 = 1_000;
/// A new cell does not start at or above these shares of the plan windows.
const FIVE_HOUR_STOP: f64 = 0.80;
const WEEKLY_STOP: f64 = 0.90;
/// The token ceiling stops a cell; these only catch a hung one.
const TRIAL_DEADLINE: Duration = Duration::from_secs(90 * 60);
const STARS_DEADLINE: Duration = Duration::from_secs(6 * 60 * 60);
const PORTRAIT_DEADLINE: Duration = Duration::from_secs(90 * 60);
const DELIVERY_DEADLINE: Duration = Duration::from_secs(30 * 60);

const AGENT: BenchAgent = BenchAgent {
    backend: CliBackend::Claude,
    model: CLAUDE_MODEL,
    thinking_level: Some(CLAUDE_EFFORT),
    offline_quota: true,
};

/// Where and with what a run happens.
#[derive(Debug, Clone)]
pub struct ClaudeRun {
    pub repo_root: PathBuf,
    pub state_dir: PathBuf,
    /// The commit under measurement; `HEAD` must be it.
    pub candidate: String,
    /// The `f28_bench` binary copied as `claude`.
    pub wrapper: PathBuf,
    /// The CLI behind the wrapper: the installed `claude`, or a fixture in a rehearsal.
    pub claude: PathBuf,
    pub mode: Mode,
    /// The candidate was named by the caller, so a new one is intended.
    pub explicit_candidate: bool,
}

impl ClaudeRun {
    fn path(&self, name: &str) -> PathBuf {
        self.state_dir.join(name)
    }

    fn quota_path(&self) -> PathBuf {
        self.path("claude-quota.json")
    }

    /// A diary belongs to one candidate; a corrected candidate starts its own.
    fn ledger_path(&self, battery: &str) -> PathBuf {
        ledger_path(&self.state_dir, battery, &self.candidate)
    }
}

fn ledger_path(state_dir: &Path, battery: &str, candidate: &str) -> PathBuf {
    let short = candidate.get(..12).unwrap_or(candidate);
    state_dir.join(format!("claude-{battery}-ledger-{short}.json"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Allowance {
    pub schema_version: u32,
    pub authorized_total_tokens: u64,
    pub profile: String,
    /// Every candidate that spent from this allowance.
    pub candidates: BTreeSet<String>,
    pub cli_version: String,
    pub mode: Mode,
    /// Per cell: the reservation of each unfinished or lost attempt, the use of the rest.
    pub committed: BTreeMap<String, u64>,
    pub observed: BTreeMap<String, u64>,
    /// The attempt that reserved and has not settled. Found at the next start, it was
    /// interrupted.
    #[serde(default)]
    pub pending: Option<Pending>,
    /// Why no cell may start until the cause is fixed and a `redo` releases the series.
    #[serde(default)]
    pub halted: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub cell: String,
    pub ceiling: u64,
    pub telemetry: PathBuf,
}

impl Allowance {
    fn open(run: &ClaudeRun, cli_version: &str) -> Result<Self, String> {
        let path = run.path("claude-allowance.json");
        if path.exists() {
            let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
            let mut state: Self = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            if state.authorized_total_tokens != AUTHORIZED_TOTAL_TOKENS
                || state.profile != CLAUDE_PROFILE
                || state.mode != run.mode
            {
                return Err(format!(
                    "The allowance is of a {:?} series of {}; this run is {:?}.",
                    state.mode, state.profile, run.mode
                ));
            }
            // A commit between cells must not silently start paid cells again.
            if !state.candidates.contains(&run.candidate) && !run.explicit_candidate {
                return Err(format!(
                    "{} is a new candidate. Name it with --candidate to start its diaries.",
                    run.candidate
                ));
            }
            state.candidates.insert(run.candidate.clone());
            state.cli_version = cli_version.to_owned();
            return Ok(state);
        }
        Ok(Self {
            schema_version: 1,
            authorized_total_tokens: AUTHORIZED_TOTAL_TOKENS,
            profile: CLAUDE_PROFILE.to_owned(),
            candidates: [run.candidate.clone()].into(),
            cli_version: cli_version.to_owned(),
            mode: run.mode,
            committed: BTreeMap::new(),
            observed: BTreeMap::new(),
            pending: None,
            halted: None,
        })
    }

    fn save(&self, run: &ClaudeRun) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let mut tmp = tempfile::NamedTempFile::new_in(&run.state_dir).map_err(|e| e.to_string())?;
        tmp.write_all(text.as_bytes())
            .and_then(|()| tmp.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        tmp.persist(run.path("claude-allowance.json"))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn total_committed(&self) -> u64 {
        self.committed
            .values()
            .copied()
            .fold(0, u64::saturating_add)
    }

    pub fn total_observed(&self) -> u64 {
        self.observed.values().copied().fold(0, u64::saturating_add)
    }

    /// Commits a whole reservation before the first provider call of an attempt.
    pub fn reserve(&mut self, cell: &str, tokens: u64) -> Result<(), String> {
        if self.total_committed().saturating_add(tokens) > self.authorized_total_tokens {
            return Err(format!(
                "`{cell}` needs {tokens} tokens; {} of {} are committed.",
                self.total_committed(),
                self.authorized_total_tokens
            ));
        }
        *self.committed.entry(cell.to_owned()).or_insert(0) += tokens;
        Ok(())
    }

    /// Replaces the reservation by the use of a finished attempt. A lost one keeps the
    /// reservation, or its use if that went past it.
    pub fn settle(&mut self, cell: &str, reserved: u64, used: u64, finished: bool) {
        *self.observed.entry(cell.to_owned()).or_insert(0) += used;
        let charged = if finished && used > 0 {
            used
        } else {
            used.max(reserved)
        };
        let committed = self.committed.entry(cell.to_owned()).or_insert(reserved);
        *committed = committed.saturating_sub(reserved).saturating_add(charged);
    }
}

/// Why a cell may not start now, from the last windows the CLI reported.
pub fn quota_block(observed: &Value, now_epoch: i64) -> Option<String> {
    let info = &observed["info"];
    if info["isUsingOverage"] == true {
        return Some("The account is on paid extra usage: warn Nathan and do not start.".into());
    }
    for (window, stop) in [("five_hour", FIVE_HOUR_STOP), ("seven_day", WEEKLY_STOP)] {
        let reading = &info["unifiedWindows"][window];
        let used = reading["utilization"].as_f64();
        let resets = reading["resetsAt"].as_i64();
        if let (Some(used), Some(resets)) = (used, resets)
            && used >= stop
            && resets > now_epoch
        {
            return Some(format!(
                "The {window} window is at {:.0}% and resets at epoch {resets}.",
                used * 100.0
            ));
        }
    }
    None
}

fn read_json(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or(Value::Null)
}

fn journal(run: &ClaudeRun, record: &Value) {
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(run.path("claude-attempts.jsonl"))
    {
        let _ = file.write_all(format!("{record}\n").as_bytes());
    }
}

/// The installed CLI, skipping any wrapper of an earlier cell.
pub fn find_real_claude() -> Result<PathBuf, String> {
    let name = format!("claude{}", std::env::consts::EXE_SUFFIX);
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .chain(std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".local/bin")))
        .find(|dir| dir.join(&name).is_file() && !dir.join("claude-shim.json").exists())
        .map(|dir| dir.join(&name))
        .ok_or_else(|| "The claude CLI is not on PATH.".to_owned())
}

fn cli_version(claude: &Path) -> Result<String, String> {
    let out = Command::new(claude)
        .arg("--version")
        .output()
        .map_err(|e| e.to_string())?;
    let version = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !out.status.success() || version.is_empty() {
        return Err("`claude --version` failed.".into());
    }
    Ok(version)
}

/// A measured run records the commit it runs, so the sources must be that commit.
fn check_candidate(run: &ClaudeRun) -> Result<(), String> {
    let head = git_cmd(&run.repo_root, &["rev-parse", "HEAD"])?;
    if head != run.candidate {
        return Err(format!(
            "HEAD is {head}, not the candidate {}.",
            run.candidate
        ));
    }
    if run.mode == Mode::Measured {
        let dirty = git_cmd(
            &run.repo_root,
            &[
                "status",
                "--porcelain",
                "--",
                "crates",
                "Cargo.toml",
                "Cargo.lock",
            ],
        )?;
        if !dirty.is_empty() {
            return Err(format!("Uncommitted source changes:\n{dirty}"));
        }
    }
    Ok(())
}

/// One runner at a time per state folder: the allowance and the diaries are whole files.
fn lock_series(state_dir: &Path) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(state_dir).map_err(|e| e.to_string())?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(state_dir.join("claude-series.lock"))
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|_| "Another run of the series holds this state folder.".to_owned())?;
    Ok(lock)
}

/// Writes the receipt of an attempt whose process ended before settling it.
fn recover(run: &ClaudeRun, allowance: &mut Allowance) -> Result<(), String> {
    let Some(pending) = allowance.pending.take() else {
        return Ok(());
    };
    let summary =
        claude_shim::summarize(&std::fs::read_to_string(&pending.telemetry).unwrap_or_default());
    allowance.settle(
        &pending.cell,
        pending.ceiling,
        summary.tokens.total(),
        false,
    );
    journal(
        run,
        &json!({
            "cell": pending.cell,
            "at": chrono::Utc::now().to_rfc3339(),
            "profile": CLAUDE_PROFILE,
            "candidate": run.candidate,
            "mode": run.mode,
            "durationMs": 0,
            "finished": false,
            "quotaHit": false,
            "divergence": summary.divergence(),
            "usage": summary,
            "detail": {"failure": "interrupted before it settled"},
        }),
    );
    allowance.save(run)
}

/// Checks everything a cell needs without calling a model. The lock lives as long as
/// the returned file.
fn prepare(run: &ClaudeRun) -> Result<(Allowance, std::fs::File), String> {
    if !cfg!(feature = "bench-overrides") {
        return Err("Rebuild the single-profile runner with --features bench-overrides.".into());
    }
    let lock = lock_series(&run.state_dir)?;
    check_candidate(run)?;
    let version = cli_version(&run.claude)?;
    let mut allowance = Allowance::open(run, &version)?;
    recover(run, &mut allowance)?;
    if let Some(reason) = &allowance.halted {
        return Err(format!("The series is halted: {reason}"));
    }
    if let Some(reason) = quota_block(
        &read_json(&run.quota_path()),
        chrono::Utc::now().timestamp(),
    ) {
        return Err(reason);
    }
    // Every role: the default pipelines fix their effort and offer no setting.
    #[cfg(feature = "bench-overrides")]
    ikore_core::terminals::set_bench_claude_effort(ikore_core::terminals::ThinkingLevel::Medium);
    Ok((allowance, lock))
}

/// Reserves the cell and installs the wrapper over a telemetry file of its own.
fn open_cell(
    run: &ClaudeRun,
    allowance: &mut Allowance,
    cell: &str,
    ceiling: u64,
) -> Result<(Value, ClaudeShim), String> {
    let folder = run.path("claude-telemetry");
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let telemetry = folder.join(format!(
        "{}-{}.jsonl",
        cell.replace(['/', ':', ' '], "_"),
        chrono::Utc::now().timestamp_millis()
    ));
    let shim = ClaudeShim::install(
        &run.state_dir,
        &run.wrapper,
        &run.claude,
        &run.quota_path(),
        &telemetry,
    )?;
    allowance.reserve(cell, ceiling)?;
    allowance.pending = Some(Pending {
        cell: cell.to_owned(),
        ceiling,
        telemetry,
    });
    allowance.save(run)?;
    Ok((read_json(&run.quota_path()), shim))
}

/// Settles the reservation and writes the receipt of one attempt.
#[allow(clippy::too_many_arguments)]
fn close_cell(
    run: &ClaudeRun,
    allowance: &mut Allowance,
    cell: &str,
    ceiling: u64,
    summary: &Summary,
    quota_hit: bool,
    finished: bool,
    started: Instant,
    quota_before: &Value,
    detail: Value,
) -> Result<(), String> {
    allowance.settle(cell, ceiling, summary.tokens.total(), finished);
    allowance.pending = None;
    if let Some(model) = summary.divergence() {
        allowance.halted = Some(format!("{cell}: model divergence, {model}."));
    }
    allowance.save(run)?;
    let receipt = json!({
        "cell": cell,
        "at": chrono::Utc::now().to_rfc3339(),
        "profile": CLAUDE_PROFILE,
        "candidate": run.candidate,
        "mode": run.mode,
        "cliVersion": allowance.cli_version,
        "durationMs": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        "finished": finished,
        "quotaHit": quota_hit,
        "divergence": summary.divergence(),
        "usage": summary,
        "quotaBefore": quota_before,
        "quotaAfter": read_json(&run.quota_path()),
        "detail": detail,
    });
    journal(run, &receipt);
    eprintln!(
        "[live-claude] {cell}: finished={finished} tokens={} calls={}/{} models={:?} efforts={:?} allowance={}/{}",
        summary.tokens.total(),
        summary.completed_calls,
        summary.calls,
        summary.models,
        summary.efforts,
        allowance.total_committed(),
        allowance.authorized_total_tokens,
    );
    Ok(())
}

/// The arguments of a call the bench makes itself: the adapter's and the host's
/// isolation flags, with the given tools.
fn direct_args(tools: &str, permission: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-mode",
        permission,
        "--tools",
        tools,
        "--disallowedTools",
        "mcp__*",
        "--model",
        CLAUDE_MODEL,
        "--effort",
        CLAUDE_EFFORT,
        "--no-session-persistence",
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--no-chrome",
        "--disable-slash-commands",
    ]
    .map(str::to_owned)
    .to_vec();
    args.extend([
        "--settings".to_owned(),
        json!({"availableModels":[CLAUDE_MODEL],"enforceAvailableModels":true,"fallbackModel":[]})
            .to_string(),
    ]);
    args
}

/// One call outside the product, through the wrapper, with the product's environment.
fn direct_call(
    claude: &Path,
    cwd: &Path,
    args: &[String],
    prompt: &str,
    limit: Duration,
    stop: impl Fn() -> bool,
) -> Result<bool, String> {
    let mut command = Command::new(claude);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());
    for name in SAFE_ENVIRONMENT
        .into_iter()
        .chain(["HOME", "HOMEPATH", "CLAUDE_CONFIG_DIR"])
    {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
        .env("MAX_THINKING_TOKENS", "12000")
        .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(prompt.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(status.success());
        }
        if started.elapsed() > limit || stop() {
            // Only the process this call started, with its children: on Windows killing
            // the wrapper alone leaves the real CLI calling the provider.
            #[cfg(windows)]
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &child.id().to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = child.kill();
            let _ = child.wait();
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The unit that owns a changed path: the crate, or else the folder.
pub fn owning_unit(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    match parts.as_slice() {
        ["crates", name, _, ..] => (*name).to_owned(),
        [_] => ".".to_owned(),
        [folders @ .., _] => folders.join("/"),
        [] => ".".to_owned(),
    }
}

/// Every path the delivery changed against the baseline commit, new files included.
fn changed_paths(repo: &Path) -> Result<BTreeSet<String>, String> {
    let mut paths = BTreeSet::new();
    let tracked = git_cmd(repo, &["diff", "--name-only", "--no-renames", "HEAD"])?;
    let untracked = git_cmd(repo, &["ls-files", "--others", "--exclude-standard"])?;
    paths.extend(
        tracked
            .lines()
            .chain(untracked.lines())
            .filter(|line| !line.is_empty())
            .map(str::to_owned),
    );
    Ok(paths)
}

/// BB3: implements the approved plan in a fresh clone of the frozen tree and lists what
/// changed. An unchanged tree is a missing delivery.
pub fn deliver(shim: &ClaudeShim, ceiling: u64, input: &DeliveryInput<'_>) -> Option<Reach> {
    let copy = input.workspace.with_extension("delivery");
    if copy.exists() {
        std::fs::remove_dir_all(&copy).ok()?;
    }
    let source = input.workspace.to_string_lossy().into_owned();
    let target = copy.to_string_lossy().into_owned();
    git_cmd(
        input.workspace,
        &["clone", "-q", "--no-hardlinks", &source, &target],
    )
    .ok()?;
    let prompt = format!(
        "Implement the approved plan in this repository.\n\nRequest: {}\n\nTasks:\n{}\n\nDecision: {}\nThe decision covers only these paths: {}.\n\nEdit the files the tasks need and nothing else. Do not run commands. Finish with one line naming the files you changed.",
        input.request,
        input.tasks.join("\n"),
        input.decision,
        input.allowed_paths.join(", ")
    );
    let ran = direct_call(
        &shim.executable(),
        &copy,
        &direct_args("Read,Glob,Grep,Edit,Write", "acceptEdits"),
        &prompt,
        DELIVERY_DEADLINE,
        || shim.quota_hit() || shim.summary().tokens.total() >= ceiling,
    );
    if !matches!(ran, Ok(true)) {
        eprintln!("[live-claude] delivery did not complete: {ran:?}");
        return None;
    }
    let files = changed_paths(&copy).ok()?;
    if files.is_empty() {
        eprintln!("[live-claude] delivery changed nothing");
        return None;
    }
    Some(Reach {
        modules: files.iter().map(|path| owning_unit(path)).collect(),
        files,
        features: BTreeSet::new(),
    })
}

struct ClaudeProbe<'a> {
    shim: &'a ClaudeShim,
}

impl TrialProbe for ClaudeProbe<'_> {
    fn quota_hit(&self) -> bool {
        self.shim.quota_hit()
    }

    fn spent(&self) -> (u64, usize) {
        let summary = self.shim.summary();
        (summary.tokens.total(), summary.calls)
    }

    fn deadline(&self) -> Duration {
        TRIAL_DEADLINE
    }

    fn divergence(&self) -> Option<String> {
        self.shim.summary().divergence()
    }

    fn deliver(&self, input: &DeliveryInput<'_>) -> Option<Reach> {
        deliver(self.shim, PER_ATTEMPT_TOKENS, input)
    }
}

/// One short call in an empty folder: model, effort, usage and plan windows.
pub fn probe(run: &ClaudeRun) -> Result<Value, String> {
    let (mut allowance, _lock) = prepare(run)?;
    let started = Instant::now();
    let (before, shim) = open_cell(run, &mut allowance, "probe", PROBE_CEILING)?;
    let empty = tempfile::tempdir_in(&run.state_dir).map_err(|e| e.to_string())?;
    let ran = direct_call(
        &shim.executable(),
        empty.path(),
        &direct_args("", "dontAsk"),
        "Reply with the single word ready.",
        Duration::from_secs(300),
        || false,
    )?;
    let summary = shim.summary();
    let finished = ran && summary.completed_calls == 1 && summary.divergence().is_none();
    close_cell(
        run,
        &mut allowance,
        "probe",
        PROBE_CEILING,
        &summary,
        shim.quota_hit(),
        finished,
        started,
        &before,
        Value::Null,
    )?;
    if !finished {
        return Err("The probe did not finish on the authorized model.".into());
    }
    Ok(json!({"usage": summary, "quota": read_json(&run.quota_path())}))
}

/// The plan settings of the 51 Forge, BB2 and BB3 cells.
pub fn medium_settings(candidate: &str, mode: Mode) -> Settings {
    Settings {
        candidate: candidate.to_owned(),
        driver: CLAUDE_DRIVER_ID.to_owned(),
        strong: CLAUDE_PROFILE.to_owned(),
        light: CLAUDE_PROFILE.to_owned(),
        mode,
        per_attempt: PER_ATTEMPT_TOKENS,
        budget: Budget {
            total_tokens: FORGE_GROUP_TOKENS + BB2_GROUP_TOKENS + BB3_GROUP_TOKENS,
            per_group_tokens: [
                ("forge".to_owned(), FORGE_GROUP_TOKENS),
                ("bb2".to_owned(), BB2_GROUP_TOKENS),
                ("bb3".to_owned(), BB3_GROUP_TOKENS),
            ]
            .into(),
        },
    }
}

fn forge_trial(
    run: &ClaudeRun,
    shim: &ClaudeShim,
    trial: &Trial,
    limit: u64,
) -> (Result<Measured, FailureKind>, Value) {
    let safe_id = trial.id.replace(['/', ':', ' '], "_");
    let work = run.path("claude-work").join(&safe_id);
    if let Err(error) = materialize_trial_workspace(&run.repo_root, trial, &work) {
        eprintln!("[live-claude] {}: workspace: {error}", trial.id);
        return (Err(FailureKind::Other), json!({"setupError": error}));
    }
    let is_i0 = trial.id.contains("/I0/");
    let mut harness = match ForgeTrialHarness::start(&run.state_dir, &work, trial, !is_i0, AGENT) {
        Ok(harness) => harness,
        Err(error) => {
            eprintln!("[live-claude] {}: harness: {error}", trial.id);
            return (Err(FailureKind::Other), json!({"setupError": error}));
        }
    };
    let probe = ClaudeProbe { shim };
    let result = if is_i0 {
        run_i0_trial(&mut harness, &probe, trial, limit)
    } else {
        run_r4_trial(&mut harness, &probe, &work, trial, limit)
    };
    let detail =
        json!({"provenance": read_db_provenance_summary(harness.service().database_path())});
    harness.shut_down();
    (result, detail)
}

/// Runs the next pending cell of the 51 that `only` matches (a prefix of its id).
pub fn run_forge_cell(run: &ClaudeRun, only: &str) -> Result<Ledger, String> {
    // A rehearsal may run without the pinned corpus clones, as CI does.
    if run.mode == Mode::Measured {
        verify_all_pinned_corpus_blobs(&run.repo_root)?;
    }
    let (mut allowance, _lock) = prepare(run)?;
    let settings = medium_settings(&run.candidate, run.mode);
    let trials = forge::medium_plan(&settings)?;
    let path = run.ledger_path("forge");
    if allowance
        .total_committed()
        .saturating_add(PER_ATTEMPT_TOKENS)
        > allowance.authorized_total_tokens
    {
        return Err("The allowance cannot fit another attempt. Ask Nathan.".into());
    }
    let mut failure = None;
    let ledger = forge::execute_plan(
        &path,
        &settings,
        trials,
        Some(1),
        |trial| trial.id.starts_with(only),
        |trial, limit| {
            let started = Instant::now();
            let (before, shim) = match open_cell(run, &mut allowance, &trial.id, limit) {
                Ok(opened) => opened,
                Err(error) => {
                    failure = Some(error);
                    return Err(FailureKind::CliDown);
                }
            };
            let (result, detail) = forge_trial(run, &shim, trial, limit);
            let summary = shim.summary();
            // Bases A and B have a Sky. On the CLI it travels over MCP; a turn without it
            // took the text route and does not measure the product.
            let no_sky = matches!(
                trial.base,
                Some(ArchitectureBaseV1::A | ArchitectureBaseV1::B)
            ) && result.is_ok()
                && summary.sky_calls == 0;
            let result = match summary.divergence() {
                Some(model) => {
                    failure = Some(format!("Model divergence: {model}."));
                    Err(FailureKind::Other)
                }
                None if shim.quota_hit() => Err(FailureKind::Quota),
                None if no_sky => {
                    failure = Some(format!("{}: no call reached the Sky over MCP.", trial.id));
                    Err(FailureKind::Other)
                }
                None => result,
            };
            let stop = match &result {
                Ok(_) => Value::Null,
                Err(kind) => json!(format!("{kind:?}")),
            };
            if no_sky {
                allowance.halted = failure.clone();
            }
            if let Err(error) = close_cell(
                run,
                &mut allowance,
                &trial.id,
                limit,
                &summary,
                shim.quota_hit(),
                result.is_ok(),
                started,
                &before,
                json!({"failure": stop, "trial": detail}),
            ) {
                failure = Some(error);
            }
            result
        },
    )?;
    match failure {
        Some(error) => Err(error),
        None => Ok(ledger),
    }
}

fn bb1_cells() -> Vec<(String, String)> {
    ["stars", "portrait-1", "portrait-2"]
        .map(|id| (format!("medium-bb1/{id}"), "bb1".to_owned()))
        .to_vec()
}

fn bb1_ledger(run: &ClaudeRun) -> Result<Ledger, String> {
    let plan = format!("claude-bb1-v1-{}-{CLAUDE_DRIVER_ID}", run.candidate);
    let path = run.ledger_path("bb1");
    if path.exists() {
        Ledger::resume_frozen(&path, &plan, &bb1_cells())
    } else {
        Ok(Ledger::new(
            &plan,
            Budget {
                total_tokens: BB1_GROUP_TOKENS,
                per_group_tokens: [("bb1".to_owned(), BB1_GROUP_TOKENS)].into(),
            },
            &bb1_cells(),
        ))
    }
}

/// Runs the next pending BB1 cell: the Stars charge, then the two portraits.
pub fn run_bb1_cell(run: &ClaudeRun) -> Result<Ledger, String> {
    let (mut allowance, _lock) = prepare(run)?;
    let path = run.ledger_path("bb1");
    let mut ledger = bb1_ledger(run)?;
    let id = match ledger.next_cell() {
        Next::Run(id) | Next::Repeat(id) => id,
        Next::Stop(_) | Next::Finished => return Ok(ledger),
    };
    let stars = id.ends_with("/stars");
    let ceiling = if stars {
        STARS_CEILING
    } else {
        PORTRAIT_CEILING
    };
    let observatory = run
        .path("claude-bb1-observatory")
        .join(run.candidate.get(..12).unwrap_or(run.candidate.as_str()));
    let stars_done = ledger
        .cells
        .iter()
        .any(|c| c.id.ends_with("/stars") && matches!(c.status, CellStatus::Done { .. }));
    if !stars && !(stars_done && observatory.is_dir()) {
        return Err("The portraits need a finished Stars cell first; redo it.".into());
    }
    let started = Instant::now();
    let (before, shim) = open_cell(run, &mut allowance, &id, ceiling)?;
    ledger.save(&path)?;
    let work = run.path("claude-work").join(id.replace('/', "_"));
    let outcome = prepare_bb1_repo(
        &run.repo_root,
        &work,
        (!stars).then_some(observatory.as_path()),
        &run.candidate,
    )
    .and_then(|head| {
        let mut harness = LiveIkoreHarness::start(&run.state_dir, &work, !stars, AGENT)?;
        let result = if stars {
            stars_cell(&mut harness, &shim)
        } else {
            portrait_cell(&mut harness, &shim, &id, &head)
        };
        if stars && result.is_ok() && work.join("observatory").is_dir() {
            let _ = std::fs::remove_dir_all(&observatory);
            copy_dir_recursive(&work.join("observatory"), &observatory)?;
        }
        let provenance = read_db_provenance_summary(harness.service().database_path());
        harness.shut_down();
        result.map(|value| (value, provenance, head))
    });
    let summary = shim.summary();
    let quota_hit = shim.quota_hit();
    let (status, detail) = match outcome {
        _ if summary.divergence().is_some() => (
            CellStatus::Failed {
                kind: FailureKind::Other,
                detail: "Model divergence.".into(),
            },
            json!({"failure": "model divergence"}),
        ),
        _ if quota_hit => (
            CellStatus::Failed {
                kind: FailureKind::Quota,
                detail: "The CLI reported the plan quota.".into(),
            },
            json!({"failure": "quota"}),
        ),
        Ok((mut result, provenance, head)) => {
            result["mode"] = json!(run.mode);
            result["cell"] = json!(id);
            result["headOid"] = json!(head);
            result["tokens"] = json!(summary.tokens);
            (
                CellStatus::Done {
                    tokens: Some(summary.tokens.total()),
                    duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    result: result.clone(),
                },
                json!({"result": result, "provenance": provenance}),
            )
        }
        Err(error) => (
            CellStatus::Failed {
                kind: FailureKind::Other,
                detail: error.clone(),
            },
            json!({"failure": error}),
        ),
    };
    let finished = matches!(status, CellStatus::Done { .. });
    close_cell(
        run,
        &mut allowance,
        &id,
        ceiling,
        &summary,
        quota_hit,
        finished,
        started,
        &before,
        detail,
    )?;
    ledger.record(&id, status)?;
    ledger.save(&path)?;
    Ok(ledger)
}

/// Charges Stars until 1,000 symbols or the token ceiling.
fn stars_cell(harness: &mut LiveIkoreHarness, shim: &ClaudeShim) -> Result<Value, String> {
    let service = harness.service().clone();
    let project = harness.project().to_owned();
    let outcome = service
        .load_the_rest(&project, true)
        .map_err(|e| e.to_string())?;
    let ChargeStartOutcome::Started {
        charge_id,
        estimate,
    } = outcome
    else {
        return Err(format!("The charge did not start: {outcome:?}"));
    };
    // The one authorized exception to the background quota lock: this charge, with a
    // ceiling, restored when it stops.
    let prior = service
        .project_charge(&project)
        .map_err(|e| e.to_string())?
        .is_some_and(|c| c.may_exceed_quota);
    service
        .set_project_charge_limits(&charge_id, true, Some(STARS_CEILING))
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + STARS_DEADLINE;
    let mut confirmed = false;
    let mut last_log = Instant::now();
    let stop = loop {
        let Some(charge) = service
            .project_charge(&project)
            .map_err(|e| e.to_string())?
        else {
            break Bb1PollStop::TerminalFailure("charge_missing".into());
        };
        let done = charge
            .batches
            .iter()
            .filter(|b| b.state == "completed" && matches!(b.phase.as_str(), "sample" | "layer_2"));
        let (batches, symbols) = done.fold((0usize, 0u32), |(n, s), b| (n + 1, s + b.symbols));
        let failed = charge
            .batches
            .iter()
            .filter(|b| b.state == "failed")
            .count();
        let tokens = shim.summary().tokens.total().max(harness.db_tokens());
        if last_log.elapsed() >= Duration::from_secs(60) {
            eprintln!(
                "[live-claude] stars: state={:?} batches={batches} failed={failed} symbols={symbols} tokens={tokens}",
                charge.state
            );
            last_log = Instant::now();
        }
        if charge.state == ChargeState::AwaitingConfirmation && !confirmed {
            let _ = service.confirm_project_charge(&charge_id);
            confirmed = true;
        }
        if let Some(decision) = bb1_stars_poll_decision(
            shim.quota_hit() || shim.summary().divergence().is_some(),
            check_db_terminal_failure(service.database_path()).as_deref(),
            charge.state,
            charge.paused,
            charge.pause_reason.as_deref(),
            batches,
            failed,
            symbols,
            STARS_TARGET_SYMBOLS,
            tokens,
            STARS_CEILING,
            Instant::now() > deadline,
        ) {
            break decision;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let restored = service.set_project_charge_limits(&charge_id, prior, Some(STARS_CEILING));
    let _ = service.stop_project_charge(&charge_id);
    std::thread::sleep(Duration::from_secs(2));
    restored.map_err(|e| e.to_string())?;
    let charge = service
        .project_charge(&project)
        .map_err(|e| e.to_string())?
        .ok_or("The charge disappeared.")?;
    let done = charge
        .batches
        .iter()
        .filter(|b| b.state == "completed" && matches!(b.phase.as_str(), "sample" | "layer_2"));
    let (batches, symbols) = done.fold((0usize, 0u32), |(n, s), b| (n + 1, s + b.symbols));
    if symbols == 0 {
        return Err(format!("The charge charted no symbol (stop={stop:?})."));
    }
    let active_ms: u64 = charge.batches.iter().filter_map(|b| b.duration_ms).sum();
    let tokens = shim.summary().tokens.total();
    Ok(json!({
        "eligibleFiles": estimate.counts.eligible_files,
        "publicSymbols": estimate.counts.public_symbols,
        "symbolsWithoutStar": estimate.counts.symbols_without_star,
        "batchesCompleted": batches,
        "batchesFailed": charge.batches.iter().filter(|b| b.state == "failed").count(),
        "symbolsCharted": symbols,
        "targetSymbols": STARS_TARGET_SYMBOLS,
        "activeMs": active_ms,
        "stopReason": format!("{stop:?}"),
        // Per 1,000 is calculated by scaling when the charge stopped before 1,000.
        "per1000Calculated": symbols < STARS_TARGET_SYMBOLS,
        "tokensPer1000Symbols": tokens as f64 * 1000.0 / f64::from(symbols),
        "activeSecondsPer1000Symbols": active_ms as f64 / f64::from(symbols),
        "exceptionRestoredTo": prior,
    }))
}

/// One portrait of the complete map, over the Stars of the first cell.
fn portrait_cell(
    harness: &mut LiveIkoreHarness,
    shim: &ClaudeShim,
    id: &str,
    head: &str,
) -> Result<Value, String> {
    let service = harness.service().clone();
    let project = harness.project().to_owned();
    let charge_id = format!(
        "bb1-{}-{}",
        id.replace('/', "-"),
        chrono::Utc::now().timestamp_millis()
    );
    let estimate = ChargeEstimateV1 {
        schema_version: CHARGE_ESTIMATE_SCHEMA_VERSION,
        counts: ChargeCountsV1 {
            eligible_files: 0,
            public_symbols: 0,
            symbols_without_star: 0,
            regions: 0,
            batches: 0,
            passes: 1,
            symbols_per_batch: 12,
            excluded: Vec::new(),
        },
        sample: None,
        estimate: None,
    };
    let estimate = serde_json::to_string(&estimate).map_err(|e| e.to_string())?;
    let now = chrono::Utc::now().to_rfc3339();
    {
        let db = Connection::open(service.database_path()).map_err(|e| e.to_string())?;
        db.busy_timeout(Duration::from_secs(5))
            .map_err(|e| e.to_string())?;
        db.execute(
            "INSERT INTO project_charges(id, project_id, branch_ref, head_oid, state, paused,
                 may_exceed_quota, token_ceiling, started_from, backend, model, estimate_json,
                 created_at, updated_at)
             VALUES(?1, ?2, 'main', ?3, 'layer_4', 0, 0, ?4, 'load_the_rest', 'claude', ?5, ?6, ?7, ?7)",
            rusqlite::params![
                charge_id,
                project,
                head,
                PORTRAIT_CEILING as i64,
                CLAUDE_MODEL,
                estimate,
                now
            ],
        )
        .map_err(|e| e.to_string())?;
        db.execute(
            "INSERT INTO project_charge_portrait_models(charge_id, backend, model, light, created_at)
             VALUES(?1, 'claude', ?2, 0, ?3)",
            rusqlite::params![charge_id, CLAUDE_MODEL, now],
        )
        .map_err(|e| e.to_string())?;
    }
    service
        .set_project_charge_limits(&charge_id, true, Some(PORTRAIT_CEILING))
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + PORTRAIT_DEADLINE;
    let mut last_log = Instant::now();
    let stop = loop {
        if shim.quota_hit() || shim.summary().divergence().is_some() {
            break Bb1PollStop::Quota;
        }
        if let Some(error) = check_db_terminal_failure(service.database_path()) {
            break Bb1PollStop::TerminalFailure(error);
        }
        if let Ok(Some(charge)) = service.project_charge(&project) {
            if last_log.elapsed() >= Duration::from_secs(60) {
                eprintln!(
                    "[live-claude] {id}: state={:?} tokens={}",
                    charge.state,
                    shim.summary().tokens.total()
                );
                last_log = Instant::now();
            }
            if charge.state == ChargeState::Done {
                break Bb1PollStop::ChargeDone;
            }
            if charge.paused || charge.state == ChargeState::Stopped {
                break Bb1PollStop::PausedOrStopped(
                    charge
                        .pause_reason
                        .clone()
                        .unwrap_or_else(|| format!("{:?}", charge.state)),
                );
            }
        }
        if shim.summary().tokens.total() >= PORTRAIT_CEILING {
            break Bb1PollStop::TokenCeiling;
        }
        if Instant::now() > deadline {
            break Bb1PollStop::WallTimeout;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let restored = service.set_project_charge_limits(&charge_id, false, Some(PORTRAIT_CEILING));
    if !matches!(stop, Bb1PollStop::ChargeDone) {
        let _ = service.stop_project_charge(&charge_id);
    }
    if let Err(error) = restored {
        eprintln!("[live-claude] {id}: limits not restored: {error}");
    }
    let Ok(Some(review)) = service.architecture_review(&project) else {
        return Err(format!("The portrait produced no review (stop={stop:?})."));
    };
    if review.partial {
        return Err("The portrait is partial: the map was not complete.".into());
    }
    let decisions: Vec<_> = review
        .proposals
        .iter()
        .map(|p| p.decision.clone())
        .collect();
    let score = bb1::score(&decisions, &bb1::ikore_reference());
    let proposals: Vec<Value> = review
        .proposals
        .iter()
        .map(|p| {
            json!({"key": p.decision.key, "level": p.level, "band": format!("{:?}", p.band),
                "queue": p.queue, "origin": p.decision.origin, "cases": p.decision.cases,
                "exceptions": p.decision.exceptions.len()})
        })
        .collect();
    Ok(json!({
        "stopReason": format!("{stop:?}"),
        "mapPresent": review.map.as_ref().is_some_and(|m: &ArchitectureMapV1| {
            !m.system.trim().is_empty() && !m.parts.trim().is_empty()
        }),
        "gaps": review.gaps,
        "proposalsTotal": review.proposals.len(),
        "proposals": proposals,
        "score": score,
    }))
}

/// Puts a failed cell back to run again. Its spent reservation stays committed.
pub fn redo(run: &ClaudeRun, cell: &str, reason: &str) -> Result<(), String> {
    let _lock = lock_series(&run.state_dir)?;
    let allowance = run.path("claude-allowance.json");
    if allowance.exists() {
        let raw = std::fs::read_to_string(&allowance).map_err(|e| e.to_string())?;
        let mut state: Allowance = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        if let Some(halted) = state.halted.take() {
            state.save(run)?;
            journal(
                run,
                &json!({"released": halted, "at": chrono::Utc::now().to_rfc3339(), "reason": reason}),
            );
        }
    }
    // The probe has no diary; releasing the series is all it needs.
    if cell == "probe" {
        return Ok(());
    }
    let path = run.ledger_path(if cell.starts_with("medium-bb1/") {
        "bb1"
    } else {
        "forge"
    });
    let raw = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut ledger: Ledger = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if let Some(other) = ledger.cells.iter().find(|c| {
        c.id != cell
            && matches!(
                c.status,
                CellStatus::Failed {
                    kind: FailureKind::Quota,
                    ..
                }
            )
    }) {
        return Err(format!("Redo `{}` first: the quota stopped it.", other.id));
    }
    let entry = ledger
        .cells
        .iter_mut()
        .find(|c| c.id == cell)
        .ok_or("No such cell in the diary.")?;
    let CellStatus::Failed { kind, detail } = entry.status.clone() else {
        return Err("Only a failed cell is redone.".into());
    };
    entry.status = CellStatus::Pending;
    entry.attempts = 0;
    ledger.stopped = None;
    journal(
        run,
        &json!({"redo": cell, "at": chrono::Utc::now().to_rfc3339(), "reason": reason,
            "lostKind": format!("{kind:?}"), "lostDetail": detail}),
    );
    ledger.save(&path)
}

/// The diaries of one candidate and the allowance, without calling anything.
pub fn status(state_dir: &Path, candidate: &str) -> Value {
    let cells = |battery: &str| -> Value {
        let ledger = read_json(&ledger_path(state_dir, battery, candidate));
        json!({
            "stopped": ledger["stopped"],
            "cells": ledger["cells"].as_array().map(|cells| cells.iter()
                .filter(|c| c["attempts"].as_u64().unwrap_or(0) > 0)
                .map(|c| json!({"id": c["id"], "status": c["status"]}))
                .collect::<Vec<_>>()),
        })
    };
    let allowance = read_json(&state_dir.join("claude-allowance.json"));
    let sum = |key: &str| -> u64 {
        allowance[key]
            .as_object()
            .map(|m| m.values().filter_map(Value::as_u64).sum())
            .unwrap_or(0)
    };
    json!({
        "committed": sum("committed"),
        "observed": sum("observed"),
        "candidates": allowance["candidates"],
        "forge": cells("forge"),
        "bb1": cells("bb1"),
        "quota": read_json(&state_dir.join("claude-quota.json")),
    })
}

#[cfg(test)]
#[path = "live_claude_tests.rs"]
mod tests;
