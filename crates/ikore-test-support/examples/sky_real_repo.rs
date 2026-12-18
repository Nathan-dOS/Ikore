//! Real repository validation & Git replay driver (`5-Q13`, `5-Q22`, `5-Q23`, `5-Q12(5)`, `C40`).
//!
//! Opt-in validation binary (outside default test tiers; consumes real Claude Code `haiku` quota).
//! Runs the exact `5-Q23` correction protocol on a disposable clone of `Nathan-dOS/ReservationSystem`:
//! 1. Selects `R0'` on `git rev-list --reverse --topo-order --no-merges main` at 0-based index
//!    `floor(0.6 * N)`, advancing if needed to the first commit containing both
//!    `Reservation/Repository/` and `Reservation/Models/`, and checks out local branch `l5-replay`.
//! 2. Creates the Observatory skeleton (`OF-R14`..`OF-R16`), measures `open_rebuild` latency
//!    (`5-Q12(5)`), records `SS-R11` metrics and C# `.csproj` profile / fallback rate (`5.5` item 4).
//! 3. Executes up to **3** real custom-pipeline `agent` steps (`claude --model haiku`) via real MCP
//!    (`ikore-mcp.exe`) with the fixed `5-Q23` prompt:
//!    - Run 1: `Reservation/Repository/ and Reservation/Interfaces/`
//!    - Run 2: `Reservation/Models/ and Reservation/Data/`
//!    - Run 3 (reserve): `Reservation/Controllers/ReserveController.cs` (default if 1 & 2 passed),
//!      or half of a failed region via `--run3-region <desc>`.
//! 4. Replays `git rev-list --reverse --topo-order --no-merges --ancestry-path R0'..main` one commit
//!    at a time on `l5-replay` via `git reset --keep <commit>` and `SkyApp::reconcile_external_head_change`
//!    (`4g` external HEAD change path), stopping cleanly if `git reset --keep` refuses. Compares
//!    each `R0'` verified Coordinate against `git blame --reverse` from its `R0'` line.
//! 5. At `HEAD` (after replay), reconciles real Ollama embeddings (`nomic-embed-text:137m-v1.5-fp16`,
//!    verified digest), computes coverage by Region (full, without `Migrations/`, and without both
//!    `Migrations/` and `wwwroot/lib/`), and evaluates the 20 frozen questions (`042d177`) in `project`
//!    scope overall and over documented regions only (marking missing files/symbols at `HEAD` as
//!    `invalid` without editing the frozen file).
//! 6. Evaluates acceptance via `evaluate_real_repo_acceptance` (`5-Q22`: `not_exercised` when below
//!    minimum sample, minimum 20 `R0'` verified anchors) and writes sanitized JSON (NO `fp`, NO code
//!    snippets, up to 5 text-only Star examples).
//!
//! Usage:
//!   `sky_real_repo <repo_dir> <data_dir> <questions_json> <output_json> [--phase all|runs12|run3-and-finalize|finalize-only] [--run3-region <desc>] [--run3-prefix <prefix>...]`

use ikore_core::custom_pipelines::{
    AgentSkyGrantV1, AgentSkySearchType, AgentSkyStarKind, AgentSkyStructureType, AgentStep,
    CustomPipelineDefinitionV1, PipelineRunStatus, PipelineStep, PipelineTrigger,
    SaveCustomPipelineOutcome, SaveCustomPipelineRequest, StepAgent, StepOutput, StepTransport,
};
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::sky_host::app::sky_app;
use ikore_core::sky_host::ollama::{OLLAMA_BASE_URL, OllamaEmbeddingProvider};
use ikore_core::terminals::TerminalService;
use ikore_sky::coordinates::{
    CoordinateState, CoordinatesEventSink, LanguageProfile, StarState, default_coordinates_config,
    extract_symbols, profile_for_path,
};
use ikore_sky::git_branch::{BranchNotifier, WatcherControl};
use ikore_sky::index::{
    EmbeddingProvider, GenerationRows, PublicSymbolTable, SnapshotStar, WordPieceTokenCounter,
    active_generation_for_branch, compute_scale_parameters, open_sky_index, pinned_embedding_model,
    read_generation_rows, read_quarantined_stars, rebuild_index, reconcile_pending_embeddings,
    verify_model_digest,
};
use ikore_sky::observatory::{StarId, StarKind, bootstrap_brownfield_component, init_manifest};
use ikore_sky::search::{
    HostSearchContext, PublicSymbolSpan, SearchAblations, SearchBudget, SearchInputs, SearchQuery,
    SearchRequest, SearchSource, compute_sky_coverage, default_search_config, embed_search_queries,
    execute_search,
};
use ikore_test_support::sky_bench::{
    Result,
    layer5::{RealRepoAcceptanceInput, evaluate_real_repo_acceptance},
    metrics::percentile,
};
use ikore_test_support::{FixedEmbeddingGateway, MemoryCredentialStore};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;

const MAX_CLAUDE_RUNS: usize = 3;
const REPLAY_BRANCH: &str = "l5-replay";
const DEFAULT_RUN3_REGION: &str = "Reservation/Controllers/ReserveController.cs";

struct SilentEvents;
impl ikore_core::llm::LlmEventSink for SilentEvents {
    fn emit(&self, _: &ikore_core::llm::LlmEventEnvelope) {}
}
impl ikore_core::terminals::TerminalEventSink for SilentEvents {
    fn emit(&self, _: &ikore_core::terminals::TerminalEventEnvelope) {}
}

struct NoopCoordSink;
impl CoordinatesEventSink for NoopCoordSink {
    fn emit_user_alert(&mut self, _: &str) {}
    fn emit_star_quarantined(&mut self, _: &StarId, _: &str) {}
}

struct NoopWatchers;
impl WatcherControl for NoopWatchers {
    fn pause_watchers(&mut self) {}
    fn resume_watchers(&mut self) {}
}

struct CollectingNotifier(Vec<String>);
impl BranchNotifier for CollectingNotifier {
    fn notify(&mut self, message: &str) {
        self.0.push(message.to_owned());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RunPhase {
    All,
    Runs12,
    Run3AndFinalize,
    FinalizeOnly,
}

struct CliArgs {
    repo_dir: PathBuf,
    data_dir: PathBuf,
    questions_path: PathBuf,
    output_path: PathBuf,
    phase: RunPhase,
    run3_region: String,
    run3_prefixes: Vec<String>,
}

fn parse_args() -> Result<CliArgs> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() < 4 {
        return Err(
            "usage: sky_real_repo <repo_dir> <data_dir> <questions_json> <output_json> [--phase all|runs12|run3-and-finalize|finalize-only] [--run3-region <desc>] [--run3-prefix <prefix>...]"
                .into(),
        );
    }
    let mut phase = RunPhase::All;
    let mut run3_region = DEFAULT_RUN3_REGION.to_owned();
    let mut run3_prefixes: Vec<String> = Vec::new();
    let mut i = 4;
    while i < args.len() {
        match args[i].as_str() {
            "--phase" => {
                i += 1;
                let val = args.get(i).ok_or("--phase requires a value")?;
                phase = match val.as_str() {
                    "all" => RunPhase::All,
                    "runs12" => RunPhase::Runs12,
                    "run3-and-finalize" => RunPhase::Run3AndFinalize,
                    "finalize-only" => RunPhase::FinalizeOnly,
                    other => return Err(format!("unknown --phase value: {other}").into()),
                };
            }
            "--run3-region" => {
                i += 1;
                run3_region = args
                    .get(i)
                    .ok_or("--run3-region requires a value")?
                    .to_owned();
            }
            "--run3-prefix" => {
                i += 1;
                run3_prefixes.push(
                    args.get(i)
                        .ok_or("--run3-prefix requires a value")?
                        .to_owned(),
                );
            }
            other => return Err(format!("unknown argument: {other}").into()),
        }
        i += 1;
    }
    if run3_prefixes.is_empty() && run3_region == DEFAULT_RUN3_REGION {
        run3_prefixes.push("Reservation/Controllers/ReserveController.cs".to_owned());
    }
    Ok(CliArgs {
        repo_dir: PathBuf::from(&args[0]),
        data_dir: PathBuf::from(&args[1]),
        questions_path: PathBuf::from(&args[2]),
        output_path: PathBuf::from(&args[3]),
        phase,
        run3_region,
        run3_prefixes,
    })
}

#[derive(Debug, Deserialize)]
struct QuestionsFile {
    repository: String,
    branch: String,
    questions: Vec<FrozenQuestion>,
}

#[derive(Debug, Deserialize)]
struct FrozenQuestion {
    id: String,
    region: String,
    answerable: bool,
    question: String,
    expected_path: Option<String>,
    expected_symbol: Option<String>,
}

/// Sanitized state persisted under `<data_dir>/l5c-state.json` between `--phase runs12` and
/// `--phase run3-and-finalize` / `--phase finalize-only`. Never stores `fp` or code snippets.
#[derive(Debug, Serialize, Deserialize)]
struct PersistedState {
    project_id: String,
    non_merge_total_commits: usize,
    r0_prime_initial_index: usize,
    r0_prime_index: usize,
    r0_prime_commit: String,
    r0_prime_subject: String,
    r0_prime_author_date: String,
    head_commit: String,
    model_ollama: String,
    model_digest: String,
    csharp_profile_at_r0_prime: Value,
    open_rebuild_at_r0_prime: Value,
    skeleton_of_r14_r16: Vec<Value>,
    ss_r11_at_r0_prime: Value,
    scale_parameters_at_r0_prime: Value,
    documented_path_prefixes: Vec<String>,
    runs_used: usize,
    quota_stopped: bool,
    runs: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StarCoordSummary {
    base: Option<String>,
    kind: StarKind,
    state: StarState,
    concrete_coords: usize,
    verified_coords: usize,
    pending_coords: usize,
    stale_coords: usize,
    unverified_coords: usize,
    has_primary_verified_concrete: bool,
}

fn summarize_stars(rows: &GenerationRows) -> BTreeMap<String, StarCoordSummary> {
    rows.stars
        .iter()
        .map(|s| {
            let concrete_coords = s.coordinates.iter().filter(|c| c.path.is_some()).count();
            let verified_coords = s
                .coordinates
                .iter()
                .filter(|c| c.state == CoordinateState::Verified)
                .count();
            let pending_coords = s
                .coordinates
                .iter()
                .filter(|c| c.state == CoordinateState::Pending)
                .count();
            let stale_coords = s
                .coordinates
                .iter()
                .filter(|c| c.state == CoordinateState::Stale)
                .count();
            let unverified_coords = s
                .coordinates
                .iter()
                .filter(|c| c.state == CoordinateState::Unverified)
                .count();
            let has_primary_verified_concrete = s.state == StarState::Verified
                && s.coordinates.iter().any(|c| {
                    c.is_primary && c.state == CoordinateState::Verified && c.path.is_some()
                });
            (
                s.id.0.clone(),
                StarCoordSummary {
                    base: s.base.as_ref().map(|b| b.0.clone()),
                    kind: s.kind,
                    state: s.state,
                    concrete_coords,
                    verified_coords,
                    pending_coords,
                    stale_coords,
                    unverified_coords,
                    has_primary_verified_concrete,
                },
            )
        })
        .collect()
}

fn is_code_star_kind(kind: StarKind) -> bool {
    !matches!(kind, StarKind::Decision | StarKind::Glossary)
}

fn is_coordinate_error_code(code: &str) -> bool {
    matches!(
        code,
        "invalid_coordinates"
            | "fp_forbidden_file"
            | "fp_shape"
            | "fp_not_found"
            | "fp_not_unique"
            | "symbol_not_found"
            | "fp_secret"
    ) || code.starts_with("fp_")
        || code.contains("coordinate")
}

fn diff_run_coordinates(
    before: &BTreeMap<String, StarCoordSummary>,
    after: &BTreeMap<String, StarCoordSummary>,
    refusals_by_code: &BTreeMap<String, usize>,
) -> Value {
    let mut new_stars = 0usize;
    let mut updated_stars = 0usize;
    let mut touched_code_stars = 0usize;
    let mut touched_non_code_stars = 0usize;
    let mut touched_code_stars_concrete_verified = 0usize;
    let mut concrete_coords = 0usize;
    let mut verified_coords = 0usize;
    let mut pending_coords = 0usize;
    let mut stale_coords = 0usize;
    let mut unverified_coords = 0usize;
    let mut no_coord_stars = 0usize;

    for (id, cur) in after {
        let changed = match before.get(id) {
            None => {
                new_stars += 1;
                true
            }
            Some(prev) if prev != cur => {
                updated_stars += 1;
                true
            }
            Some(_) => false,
        };
        if !changed {
            continue;
        }
        if is_code_star_kind(cur.kind) {
            touched_code_stars += 1;
            if cur.has_primary_verified_concrete {
                touched_code_stars_concrete_verified += 1;
            }
        } else {
            touched_non_code_stars += 1;
        }
        concrete_coords += cur.concrete_coords;
        verified_coords += cur.verified_coords;
        pending_coords += cur.pending_coords;
        stale_coords += cur.stale_coords;
        unverified_coords += cur.unverified_coords;
        if cur.concrete_coords == 0 && cur.pending_coords == 0 {
            no_coord_stars += 1;
        }
    }

    let mut refused_by_code: BTreeMap<String, usize> = BTreeMap::new();
    let mut coords_refused = 0usize;
    for (code, count) in refusals_by_code {
        if is_coordinate_error_code(code) {
            refused_by_code.insert(code.clone(), *count);
            coords_refused += *count;
        }
    }

    json!({
        "new_stars": new_stars,
        "updated_stars": updated_stars,
        "code_stars": touched_code_stars,
        "non_code_stars": touched_non_code_stars,
        "code_stars_concrete_verified": touched_code_stars_concrete_verified,
        "concrete": concrete_coords,
        "verified": verified_coords,
        "pending": pending_coords,
        "stale": stale_coords,
        "unverified": unverified_coords,
        "none_decision_or_glossary": no_coord_stars,
        "refused": coords_refused,
        "refused_by_code": refused_by_code,
    })
}

fn fixed_5_q23_prompt(region_desc: &str) -> String {
    format!(
        "Document the code in {region_desc} as Sky Stars: search first to avoid duplicates; write 1–3 sentence English Stars; every Star about existing code must carry concrete Coordinates (path, symbol, fp) copied from the current source, as the tool schema describes; use pending only for code that does not exist yet; propose at most 8 Stars per call and at most 25 in total; group them in Constellations of the right type."
    )
}

fn git_ok(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").args(args).current_dir(dir).output()?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    if dst.exists() {
        fs::remove_dir_all(dst)?;
    }
    fs::create_dir_all(dst)?;
    for entry in WalkDir::new(src).into_iter() {
        let entry = entry?;
        let rel = entry.path().strip_prefix(src)?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn select_r0_prime(repo_dir: &Path, branch: &str) -> Result<(usize, usize, usize, String)> {
    let raw = git_ok(
        repo_dir,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            "--no-merges",
            branch,
        ],
    )?;
    let commits: Vec<String> = raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let n = commits.len();
    if n == 0 {
        return Err(format!("no non-merge commits found on {branch}").into());
    }
    let initial_idx = ((0.6 * n as f64).floor() as usize).min(n - 1);
    let mut chosen_idx = initial_idx;
    while chosen_idx < n {
        let sha = &commits[chosen_idx];
        let has_repo = !git_ok(
            repo_dir,
            &[
                "ls-tree",
                "-d",
                "--name-only",
                sha,
                "Reservation/Repository",
            ],
        )?
        .is_empty();
        let has_models = !git_ok(
            repo_dir,
            &["ls-tree", "-d", "--name-only", sha, "Reservation/Models"],
        )?
        .is_empty();
        if has_repo && has_models {
            return Ok((n, initial_idx, chosen_idx, sha.clone()));
        }
        chosen_idx += 1;
    }
    Err(format!(
        "no commit from index {initial_idx}..{n} has both Reservation/Repository and Reservation/Models"
    )
    .into())
}

fn bridge_pids() -> BTreeSet<u32> {
    let Ok(out) = Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq ikore-mcp.exe", "/FO", "CSV", "/NH"])
        .output()
    else {
        return BTreeSet::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let row = line.trim_matches('"').split("\",\"").collect::<Vec<_>>();
            (row.first() == Some(&"ikore-mcp.exe"))
                .then(|| row.get(1)?.parse().ok())
                .flatten()
        })
        .collect()
}

fn claude_cli_version() -> String {
    Command::new("claude")
        .arg("--version")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

fn full_doc_grant() -> AgentSkyGrantV1 {
    AgentSkyGrantV1 {
        search_types: vec![
            AgentSkySearchType::Project,
            AgentSkySearchType::Kind,
            AgentSkySearchType::Language,
            AgentSkySearchType::Docs,
            AgentSkySearchType::Symbol,
            AgentSkySearchType::Path,
            AgentSkySearchType::Recent,
        ],
        read_star: true,
        propose_star_kinds: AgentSkyStarKind::ALL.to_vec(),
        delete_star_kinds: Vec::new(),
        structure_types: AgentSkyStructureType::ALL.to_vec(),
        structure_ops: Vec::new(),
        query_limit: Some(20),
        // `proposal_limit` counts distinct keys across both `propose_constellation` and
        // `propose_stars`; 35 accommodates up to 25 Stars (capped in prompt) + Constellations.
        proposal_limit: Some(35),
        stage: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_run_telemetry_from_db(
    db: &Connection,
    project_id: &str,
    term_run_id: &str,
    pipeline_run_id: &str,
    step_id: &str,
    pipeline_name: &str,
    region_desc: &str,
    status: &str,
    error: Option<&str>,
    duration_ms: f64,
    residual_bridges: &[u32],
    prev_cap_offset: Option<i64>,
) -> Result<(Value, BTreeMap<String, usize>, bool)> {
    let (cli_version, observed_model): (Option<String>, Option<String>) = db.query_row(
        "SELECT detected_cli_version, observed_model FROM terminal_runs WHERE id=?1",
        [term_run_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;

    let (input_tokens, output_tokens, total_tokens, cache_read_tokens, cache_write_tokens): (
        u64,
        u64,
        u64,
        u64,
        u64,
    ) = db
        .query_row(
            "SELECT COALESCE(input_tokens,0), COALESCE(output_tokens,0), COALESCE(total_tokens,0),
                    COALESCE(cache_read_tokens,0), COALESCE(cache_write_tokens,0)
             FROM token_usage_records WHERE source_kind='terminal_run' AND source_id=?1",
            [term_run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap_or((0, 0, 0, 0, 0));

    let mut ev_stmt = db.prepare(
        "SELECT kind, content FROM terminal_events WHERE run_id=?1 ORDER BY sequence ASC",
    )?;
    let events: Vec<(String, String)> = ev_stmt
        .query_map([term_run_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;

    let mut token_check_lines: Vec<String> = Vec::new();
    let mut path_c_warning_lines: Vec<String> = Vec::new();
    let mut observatory_block_lines: Vec<String> = Vec::new();
    let mut mcp_calls_by_tool: BTreeMap<String, usize> = BTreeMap::new();
    let mut stars_proposed: usize = 0;
    let mut stars_accepted: usize = 0;
    let mut stars_refused: usize = 0;
    let mut max_stars_in_single_call: usize = 0;
    let mut refusals_by_code: BTreeMap<String, usize> = BTreeMap::new();
    let mut constellations_proposed: usize = 0;
    let mut constellations_accepted: usize = 0;
    let mut quota_exhausted = false;
    let mut last_mcp_tool: Option<String> = None;

    for (kind, content) in events {
        if content.starts_with("Sky MCP token check:") {
            token_check_lines.push(content.clone());
            continue;
        }
        if content.starts_with("Host-mediated search:") {
            path_c_warning_lines.push(content.clone());
            continue;
        }
        if content.starts_with("Observatory files are excluded") {
            observatory_block_lines.push(content.clone());
            continue;
        }
        let lower = content.to_ascii_lowercase();
        if lower.contains("hit your limit")
            || lower.contains("usage limit")
            || lower.contains("rate limit")
            || lower.contains("quota exceeded")
        {
            quota_exhausted = true;
        }
        if kind == "tool_use" {
            if let Some(tool) = content.strip_prefix("mcp:ikore.") {
                *mcp_calls_by_tool.entry(tool.to_owned()).or_insert(0) += 1;
                if tool == "propose_constellation" {
                    constellations_proposed += 1;
                }
                last_mcp_tool = Some(tool.to_owned());
            } else {
                last_mcp_tool = None;
            }
        } else if kind == "tool_result"
            && let Some(tool) = last_mcp_tool.take()
            && let Ok(parsed) = serde_json::from_str::<Value>(&content)
        {
            if tool == "propose_stars" {
                let acc_len = parsed["accepted"].as_array().map_or(0, Vec::len);
                let rej_arr = parsed["rejected"].as_array();
                let rej_len = rej_arr.map_or(0, Vec::len);
                let batch_len = acc_len + rej_len;
                max_stars_in_single_call = max_stars_in_single_call.max(batch_len);
                stars_accepted += acc_len;
                stars_refused += rej_len;
                stars_proposed += batch_len;
                if let Some(rej) = rej_arr {
                    for r in rej {
                        if let Some(errs) = r["errors"].as_array() {
                            for e in errs {
                                let code = e["code"].as_str().unwrap_or("unknown").to_owned();
                                *refusals_by_code.entry(code).or_insert(0) += 1;
                            }
                        } else {
                            let code = r["code"]
                                .as_str()
                                .or_else(|| r.pointer("/error/code").and_then(Value::as_str))
                                .unwrap_or("unknown")
                                .to_owned();
                            *refusals_by_code.entry(code).or_insert(0) += 1;
                        }
                    }
                }
                if let Some(err_code) = parsed.pointer("/error/code").and_then(Value::as_str) {
                    *refusals_by_code.entry(err_code.to_owned()).or_insert(0) += 1;
                }
            } else if tool == "propose_constellation" {
                if parsed.get("error").is_none()
                    && (parsed.get("constellation").is_some() || parsed.get("id").is_some())
                {
                    constellations_accepted += 1;
                } else if let Some(err_code) = parsed.pointer("/error/code").and_then(Value::as_str)
                {
                    *refusals_by_code
                        .entry(format!("constellation:{err_code}"))
                        .or_insert(0) += 1;
                }
            }
        }
    }

    let mut cap_allowed: BTreeMap<String, usize> = BTreeMap::new();
    let mut cap_refused: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(offset) = prev_cap_offset {
        let mut cap_stmt = db.prepare(
            "SELECT capability, outcome, reason FROM capability_uses
             WHERE project_id=?1 ORDER BY rowid ASC LIMIT -1 OFFSET ?2",
        )?;
        for row in cap_stmt
            .query_map(rusqlite::params![project_id, offset], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?
            .flatten()
        {
            if row.1 == "allowed" {
                *cap_allowed.entry(row.0).or_insert(0) += 1;
            } else {
                let key = format!("{}:{}", row.0, row.2.unwrap_or_else(|| "unknown".into()));
                *cap_refused.entry(key).or_insert(0) += 1;
            }
        }
    }

    let token_check_ok = token_check_lines
        .iter()
        .any(|l| l == "Sky MCP token check: argv=false; process_output=false.");
    let is_path_c_fallback = !path_c_warning_lines.is_empty()
        && mcp_calls_by_tool.is_empty()
        && token_check_lines.is_empty();
    let transport = if is_path_c_fallback {
        "path_c_fallback"
    } else {
        "mcp"
    };
    let (token_check_status, token_exposed) = if token_check_ok {
        ("verified_clean", false)
    } else if is_path_c_fallback {
        ("not_applicable_no_mcp_token", false)
    } else {
        ("missing_or_exposed", true)
    };
    let cli_ver = cli_version.unwrap_or_else(claude_cli_version);

    let val = json!({
        "step_id": step_id,
        "region": region_desc,
        "transport": transport,
        "pipeline_name": pipeline_name,
        "pipeline_run_id": pipeline_run_id,
        "terminal_run_id": term_run_id,
        "status": status,
        "error": error,
        "quota_exhausted_signal": quota_exhausted,
        "cli_version": cli_ver,
        "reported_model": observed_model,
        "duration_ms": duration_ms,
        "mcp_calls_by_tool": mcp_calls_by_tool,
        "capability_uses_allowed": cap_allowed,
        "capability_uses_refused": cap_refused,
        "stars_proposed": stars_proposed,
        "stars_accepted": stars_accepted,
        "stars_refused": stars_refused,
        "max_stars_in_single_call": max_stars_in_single_call,
        "refusals_by_code": refusals_by_code,
        "constellations_proposed": constellations_proposed,
        "constellations_accepted": constellations_accepted,
        "tokens": {
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
            "total_tokens": total_tokens,
            "cache_read_tokens": cache_read_tokens,
            "cache_write_tokens": cache_write_tokens,
        },
        "residual_bridge_pids": residual_bridges,
        "token_check_lines": token_check_lines,
        "token_check_status": token_check_status,
        "token_exposed_in_argv_or_output": token_exposed,
        "observatory_block_lines": observatory_block_lines,
    });
    Ok((val, refusals_by_code, quota_exhausted))
}

#[allow(clippy::too_many_arguments)]
fn execute_claude_region(
    service: &PersistenceService,
    project_id: &str,
    sky_dir: &Path,
    repo_dir: &Path,
    r0_head: &str,
    step_id: &str,
    region_desc: &str,
    baseline_bridges: &BTreeSet<u32>,
    ollama: &mut OllamaEmbeddingProvider,
) -> Result<(Value, bool)> {
    let pin = pinned_embedding_model();
    let before_map = {
        let mut h = open_sky_index(sky_dir, project_id)
            .map_err(|e| format!("open index before {step_id}: {e:?}"))?;
        let g = match active_generation_for_branch(&h, REPLAY_BRANCH)
            .map_err(|e| format!("active gen before {step_id}: {e:?}"))?
        {
            Some(g) => g,
            None => rebuild_index(&mut h, repo_dir, REPLAY_BRANCH, r0_head)
                .map_err(|e| format!("rebuild before {step_id}: {e:?}"))?,
        };
        let rows =
            read_generation_rows(&h, &g).map_err(|e| format!("rows before {step_id}: {e:?}"))?;
        summarize_stars(&rows)
    };

    let pipeline_name = format!("Sky L5c {step_id}");
    let instructions = fixed_5_q23_prompt(region_desc);
    let step = PipelineStep::Agent(AgentStep {
        id: step_id.to_owned(),
        label: pipeline_name.clone(),
        agent: StepAgent {
            transport: StepTransport::Cli,
            backend: Some("claude".to_owned()),
            model: Some("haiku".to_owned()),
            model_profile: None,
            thinking_level: "default".to_owned(),
            api_route_id: None,
        },
        instructions,
        output: StepOutput::Text,
        sky: Some(Box::new(full_doc_grant())),
    });

    let pipeline = match service.save_custom_pipeline(SaveCustomPipelineRequest {
        project_id: project_id.to_owned(),
        pipeline_id: None,
        expected_version: None,
        scope: None,
        parent_pipeline_id: None,
        name: pipeline_name.clone(),
        description: "Layer 5 correction real repository validation step (5-Q23)".to_owned(),
        definition: CustomPipelineDefinitionV1 {
            schema_version: 1,
            trigger: PipelineTrigger::Manual,
            steps: vec![step],
        },
    })? {
        SaveCustomPipelineOutcome::Saved { pipeline } => *pipeline,
        SaveCustomPipelineOutcome::Invalid { errors } => {
            return Err(format!("invalid pipeline {pipeline_name}: {errors:?}").into());
        }
    };

    let db_before = Connection::open(service.database_path())?;
    let prev_terminal_run_count: i64 = db_before.query_row(
        "SELECT count(*) FROM terminal_runs WHERE project_id=?1",
        [project_id],
        |r| r.get(0),
    )?;
    let prev_cap_use_count: i64 = db_before.query_row(
        "SELECT count(*) FROM capability_uses WHERE project_id=?1",
        [project_id],
        |r| r.get(0),
    )?;
    drop(db_before);

    let started = Instant::now();
    let run_id = service.start_custom_pipeline_run(project_id, &pipeline.id)?;
    let view = loop {
        let v = service.custom_pipeline_run(project_id, &run_id)?;
        if matches!(
            v.status,
            PipelineRunStatus::Done | PipelineRunStatus::Failed | PipelineRunStatus::Cancelled
        ) || started.elapsed() >= Duration::from_secs(600)
        {
            break v;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    let duration_ms = started.elapsed().as_secs_f64() * 1_000.0;

    std::thread::sleep(Duration::from_millis(500));
    let residual_bridges: Vec<u32> = bridge_pids()
        .difference(baseline_bridges)
        .copied()
        .collect();

    let db = Connection::open(service.database_path())?;
    let term_run_id: String = db
        .query_row(
            "SELECT id FROM terminal_runs WHERE project_id=?1 ORDER BY rowid ASC LIMIT 1 OFFSET ?2",
            rusqlite::params![project_id, prev_terminal_run_count],
            |r| r.get(0),
        )
        .unwrap_or_default();
    let (mut run_obj, refusals_by_code, quota_exhausted) = collect_run_telemetry_from_db(
        &db,
        project_id,
        &term_run_id,
        &run_id,
        step_id,
        &pipeline_name,
        region_desc,
        view.status.as_str(),
        view.error.as_deref(),
        duration_ms,
        &residual_bridges,
        Some(prev_cap_use_count),
    )?;
    drop(db);

    // Rebuild index & reconcile embeddings so the next run can search all newly published Stars.
    let mut h = open_sky_index(sky_dir, project_id)
        .map_err(|e| format!("open index after {step_id}: {e:?}"))?;
    let g = rebuild_index(&mut h, repo_dir, REPLAY_BRANCH, r0_head)
        .map_err(|e| format!("rebuild after {step_id}: {e:?}"))?;
    let _ = reconcile_pending_embeddings(&h, &g, &pin, &mut WordPieceTokenCounter, ollama);
    let rows = read_generation_rows(&h, &g).map_err(|e| format!("rows after {step_id}: {e:?}"))?;
    let quarantined = read_quarantined_stars(&h, &g)
        .map_err(|e| format!("quarantined after {step_id}: {e:?}"))?;

    let after_map = summarize_stars(&rows);
    let coords_delta = diff_run_coordinates(&before_map, &after_map, &refusals_by_code);
    let verified_total = rows
        .stars
        .iter()
        .filter(|s| s.state == StarState::Verified)
        .count();
    let pending_total = rows
        .stars
        .iter()
        .filter(|s| s.state == StarState::Pending)
        .count();
    run_obj["coordinates"] = coords_delta;
    run_obj["live_stars_after_run"] = json!(rows.stars.len());
    run_obj["verified_stars_after_run"] = json!(verified_total);
    run_obj["pending_stars_after_run"] = json!(pending_total);
    run_obj["quarantined_stars_after_run"] = json!(quarantined.len());
    run_obj["constellations_after_run"] = json!(rows.constellations.len());

    eprintln!(
        "[sky_real_repo] Finished {step_id}: status={} accepted={} refused={} coords(concrete={} verified={} pending={} refused={}) total_live={} total_verified={} quarantined={}",
        run_obj["status"],
        run_obj["stars_accepted"],
        run_obj["stars_refused"],
        run_obj["coordinates"]["concrete"],
        run_obj["coordinates"]["verified"],
        run_obj["coordinates"]["pending"],
        run_obj["coordinates"]["refused"],
        rows.stars.len(),
        verified_total,
        quarantined.len(),
    );

    let hit_quota = quota_exhausted && run_obj["status"].as_str() != Some("done");
    Ok((run_obj, hit_quota))
}

fn measure_csharp_profile(repo_dir: &Path) -> Result<Value> {
    let coord_cfg = default_coordinates_config();
    let mut cs_eligible_files = 0usize;
    let mut cs_fallback_files = 0usize;
    let mut cs_detected_versions: BTreeSet<String> = BTreeSet::new();
    let mut cs_extracted_symbols = 0usize;
    for entry in WalkDir::new(repo_dir)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            name != ".git" && name != "observatory" && name != "bin" && name != "obj"
        })
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(repo_dir) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if profile_for_path(&rel_str) != Some(LanguageProfile::CSharp) {
            continue;
        }
        let source = fs::read_to_string(entry.path())?;
        let (syms, report) =
            extract_symbols(repo_dir, &rel_str, &source, &coord_cfg, &mut NoopCoordSink)
                .map_err(|e| format!("extract_symbols {rel_str}: {e:?}"))?;
        cs_eligible_files += report.eligible_files;
        cs_fallback_files += report.fallback_files;
        if let Some(v) = report.detected_version {
            cs_detected_versions.insert(v);
        }
        cs_extracted_symbols += syms.len();
    }
    let cs_fallback_rate = if cs_eligible_files == 0 {
        0.0
    } else {
        cs_fallback_files as f64 / cs_eligible_files as f64
    };
    Ok(json!({
        "csproj_target_framework": "net8.0",
        "detected_versions": cs_detected_versions,
        "in_supported_range": cs_detected_versions.contains("12"),
        "eligible_cs_files": cs_eligible_files,
        "fallback_files": cs_fallback_files,
        "fallback_rate": cs_fallback_rate,
        "extracted_symbols": cs_extracted_symbols,
    }))
}

fn compute_coverage_json(
    rows: &GenerationRows,
    exclude_migrations: bool,
    exclude_wwwroot_lib: bool,
) -> Value {
    let mut verified_symbols: BTreeSet<(String, String)> = BTreeSet::new();
    for star in &rows.stars {
        if star.state != StarState::Verified {
            continue;
        }
        for coord in &star.coordinates {
            if coord.state != CoordinateState::Verified {
                continue;
            }
            if let (Some(path), Some(sym)) = (
                coord.path.as_deref(),
                coord.resolved_symbol.as_deref().or(coord.symbol.as_deref()),
            ) {
                verified_symbols.insert((path.to_owned(), sym.to_owned()));
            }
        }
    }
    let PublicSymbolTable::Ready(symbols) = &rows.public_symbols else {
        return json!({"status": "missing_public_symbol_table"});
    };
    let mut spans = Vec::new();
    let mut total_lines: u64 = 0;
    let mut documented_lines: u64 = 0;
    let mut total_symbols: usize = 0;
    let mut documented_symbols: usize = 0;
    for sym in symbols {
        if exclude_migrations && sym.path.starts_with("Reservation/Migrations/") {
            continue;
        }
        if exclude_wwwroot_lib && sym.path.starts_with("Reservation/wwwroot/lib/") {
            continue;
        }
        let phys = (sym.end_line.saturating_sub(sym.start_line) + 1) as usize;
        let has_star = verified_symbols.contains(&(sym.path.clone(), sym.locator.clone()));
        total_lines += phys as u64;
        total_symbols += 1;
        if has_star {
            documented_lines += phys as u64;
            documented_symbols += 1;
        }
        spans.push(PublicSymbolSpan {
            region: sym.region.clone(),
            symbol_locator: sym.locator.clone(),
            physical_lines: phys,
            has_verified_star: has_star,
        });
    }
    let report = compute_sky_coverage(&spans);
    json!({
        "exclude_migrations": exclude_migrations,
        "exclude_wwwroot_lib": exclude_wwwroot_lib,
        "ui_label": report.ui_label,
        "overall_fraction": report.overall,
        "overall_pct": report.overall.map(|v| v * 100.0),
        "documented_lines": documented_lines,
        "total_lines": total_lines,
        "documented_symbols": documented_symbols,
        "total_symbols": total_symbols,
        "by_region": report.by_region,
    })
}

fn symbol_matches(got: &str, expected: &str) -> bool {
    let base = got.split('(').next().unwrap_or(got);
    base == expected
        || base.ends_with(&format!(".{expected}"))
        || base.starts_with(&format!("{expected}."))
        || base.contains(&format!(".{expected}."))
}

fn question_is_valid_at_head(repo_dir: &Path, q: &FrozenQuestion) -> (bool, Option<String>) {
    if !q.answerable {
        return (true, None);
    }
    let Some(exp_path) = q.expected_path.as_deref() else {
        return (false, Some("missing_expected_path".to_owned()));
    };
    let abs = repo_dir.join(exp_path);
    if !abs.is_file() {
        return (false, Some("expected_file_missing_at_head".to_owned()));
    }
    let Some(exp_sym) = q.expected_symbol.as_deref() else {
        return (true, None);
    };
    let Ok(source) = fs::read_to_string(&abs) else {
        return (false, Some("expected_file_unreadable_at_head".to_owned()));
    };
    let cfg = default_coordinates_config();
    match extract_symbols(repo_dir, exp_path, &source, &cfg, &mut NoopCoordSink) {
        Ok((syms, _)) if syms.iter().any(|s| symbol_matches(&s.locator, exp_sym)) => (true, None),
        Ok(_) => (false, Some("expected_symbol_missing_at_head".to_owned())),
        Err(_) => (false, Some("symbol_extraction_failed_at_head".to_owned())),
    }
}

fn path_in_documented_regions(path: &str, prefixes: &[String]) -> bool {
    prefixes.iter().any(|p| path == p || path.starts_with(p))
}

#[derive(Debug)]
enum BlameReverseOutcome {
    Survived {
        path: String,
        line: u32,
    },
    ModifiedOrDeleted {
        last_commit: String,
        last_path: String,
        last_line: u32,
    },
    Unavailable,
}

fn blame_reverse_expected(
    repo: &Path,
    r0: &str,
    target_commit: &str,
    path: &str,
    orig_line: u32,
) -> Result<BlameReverseOutcome> {
    let range = format!("{r0}..{target_commit}");
    let line_arg = format!("{orig_line},{orig_line}");
    let out = Command::new("git")
        .args([
            "blame",
            "--reverse",
            &range,
            "-L",
            &line_arg,
            "--porcelain",
            "--",
            path,
        ])
        .current_dir(repo)
        .output()?;
    if !out.status.success() {
        return Ok(BlameReverseOutcome::Unavailable);
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut lines = stdout.lines();
    let Some(first_line) = lines.next() else {
        return Ok(BlameReverseOutcome::Unavailable);
    };
    let mut parts = first_line.split_whitespace();
    let Some(last_commit) = parts.next() else {
        return Ok(BlameReverseOutcome::Unavailable);
    };
    let Some(line_in_last) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
        return Ok(BlameReverseOutcome::Unavailable);
    };
    let last_path = lines
        .find_map(|l| l.strip_prefix("filename "))
        .unwrap_or(path)
        .to_owned();
    if last_commit == target_commit {
        Ok(BlameReverseOutcome::Survived {
            path: last_path,
            line: line_in_last,
        })
    } else {
        Ok(BlameReverseOutcome::ModifiedOrDeleted {
            last_commit: last_commit.to_owned(),
            last_path,
            last_line: line_in_last,
        })
    }
}

fn boot_service(data_dir: &Path) -> Result<PersistenceService> {
    fs::create_dir_all(data_dir)?;
    let deps = ikore_core::AppCoreDependencies::default();
    Ok(PersistenceService::initialize_with_dependencies(
        data_dir,
        Arc::new(SilentEvents),
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(FixedEmbeddingGateway::default()),
        deps.clock,
        deps.jitter,
        deps.http_client,
    )?)
}

fn save_state(state_path: &Path, state: &PersistedState) -> Result<()> {
    fs::write(state_path, serde_json::to_string_pretty(state)?)?;
    Ok(())
}

fn load_state(state_path: &Path) -> Result<PersistedState> {
    Ok(serde_json::from_str(&fs::read_to_string(state_path)?)?)
}

fn r0_star_stats(rows: &GenerationRows) -> (usize, usize, usize, usize, usize) {
    let mut code_stars = 0usize;
    let mut code_stars_concrete_verified = 0usize;
    let mut verified_stars = 0usize;
    let mut pending_stars = 0usize;
    let mut non_code_stars = 0usize;
    for s in &rows.stars {
        if s.state == StarState::Verified {
            verified_stars += 1;
        }
        if s.state == StarState::Pending {
            pending_stars += 1;
        }
        if is_code_star_kind(s.kind) {
            code_stars += 1;
            if s.state == StarState::Verified
                && s.coordinates.iter().any(|c| {
                    c.is_primary && c.state == CoordinateState::Verified && c.path.is_some()
                })
            {
                code_stars_concrete_verified += 1;
            }
        } else {
            non_code_stars += 1;
        }
    }
    (
        code_stars,
        code_stars_concrete_verified,
        non_code_stars,
        verified_stars,
        pending_stars,
    )
}

fn run_with_worker<F>(service: &PersistenceService, f: F) -> Result<()>
where
    F: FnOnce() -> Result<()>,
{
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let terminals = TerminalService::new(
        service.database_path(),
        runtime.handle().clone(),
        Arc::new(SilentEvents),
    )?;
    service.attach_terminal_service(Arc::new(terminals));
    let stop = CancellationToken::new();
    let worker_service = service.clone();
    let worker_stop = stop.clone();
    let worker = runtime.spawn(async move {
        worker_service.run_job_worker_until(worker_stop).await;
    });

    let res = f();

    stop.cancel();
    service.cancel_all_active_jobs();
    runtime.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(30), worker).await;
    });
    runtime.shutdown_timeout(Duration::from_secs(10));
    res
}

fn main() -> Result<()> {
    let cli = parse_args()?;
    let questions_file: QuestionsFile =
        serde_json::from_str(&fs::read_to_string(&cli.questions_path)?)?;

    // Verify Ollama digest upfront (`5-Q2`, `5-Q23`).
    let pin = pinned_embedding_model();
    let mut ollama = OllamaEmbeddingProvider::new(OLLAMA_BASE_URL, pin.tag.clone())
        .map_err(|e| format!("Ollama unavailable: {e:?}"))?;
    let model_digest = ollama
        .check_model_digest()
        .map_err(|e| format!("Ollama digest failed: {e:?}"))?;
    verify_model_digest(&pin, &model_digest)
        .map_err(|e| format!("Ollama digest mismatch: {e:?}"))?;

    let state_path = cli.data_dir.join("l5c-state.json");
    let r0_backup_dir = cli.data_dir.join("observatory-r0-backup");
    let sky_dir = cli.data_dir.join("sky");
    let baseline_bridges = bridge_pids();

    if cli.phase != RunPhase::FinalizeOnly {
        let exe = env::current_exe()?;
        let exe_dir = exe
            .parent()
            .ok_or("cannot determine executable directory")?;
        let bridge_name = format!("ikore-mcp{}", env::consts::EXE_SUFFIX);
        let adjacent = exe_dir.join(&bridge_name);
        if !adjacent.is_file() {
            return Err(format!(
                "missing adjacent MCP bridge {}; copy target/<profile>/{bridge_name} next to {} before running Claude so MCP does not fall back to Path C",
                adjacent.display(),
                exe.display(),
            )
            .into());
        }
    }

    let (service, mut state) = match cli.phase {
        RunPhase::All | RunPhase::Runs12 => {
            if state_path.exists() {
                return Err(format!(
                    "{} already exists; use a clean data_dir for --phase all/runs12",
                    state_path.display()
                )
                .into());
            }
            let head_commit = git_ok(&cli.repo_dir, &["rev-parse", &questions_file.branch])?;
            let (n_commits, initial_idx, chosen_idx, r0_prime) =
                select_r0_prime(&cli.repo_dir, &questions_file.branch)?;
            let r0_subject = git_ok(&cli.repo_dir, &["show", "-s", "--format=%s", &r0_prime])?;
            let r0_date = git_ok(&cli.repo_dir, &["show", "-s", "--format=%ci", &r0_prime])?;
            eprintln!(
                "[sky_real_repo] Selected R0'={r0_prime} (N={n_commits}, initial_idx={initial_idx}, chosen_idx={chosen_idx}, HEAD={head_commit})"
            );

            // Check out disposable local branch `l5-replay` at `R0'`.
            git_ok(&cli.repo_dir, &["checkout", "-B", REPLAY_BRANCH, &r0_prime])?;
            let obs_dir = cli.repo_dir.join("observatory");
            if obs_dir.exists() {
                fs::remove_dir_all(&obs_dir)?;
            }

            let csharp_profile = measure_csharp_profile(&cli.repo_dir)?;

            // Create Observatory skeleton (`OF-R14`..`OF-R16`).
            init_manifest(&cli.repo_dir).map_err(|e| format!("init_manifest: {e:?}"))?;
            let skeleton_regions: &[(Option<&str>, &str)] = &[
                (None, "ReservationSystem Overview"),
                (Some("Reservation"), "Reservation Application"),
                (Some("Reservation/Models"), "Models"),
                (Some("Reservation/Data"), "Data"),
                (Some("Reservation/Repository"), "Repository"),
                (Some("Reservation/Interfaces"), "Interfaces"),
                (Some("Reservation/Controllers"), "Controllers"),
                (Some("Reservation/Services"), "Services"),
            ];
            let mut skeleton_notes = Vec::new();
            for (region, title) in skeleton_regions {
                let res = bootstrap_brownfield_component(&cli.repo_dir, *region, title)
                    .map_err(|e| format!("bootstrap {:?}: {e:?}", region))?;
                skeleton_notes.push(json!({
                    "region": region,
                    "path": res.relative_path,
                    "id": res.id.0,
                    "created": res.created,
                }));
            }

            let service = boot_service(&cli.data_dir)?;
            let project_id = service
                .create_project(CreateProjectRequest {
                    workspace_path: cli.repo_dir.to_string_lossy().into_owned(),
                    name: Some("ReservationSystem".to_owned()),
                })?
                .project
                .id;

            // Measure `open_rebuild_5_q12_5` latency at `R0'` (5 samples).
            let mut idx_handle = open_sky_index(&sky_dir, &project_id)
                .map_err(|e| format!("open_sky_index: {e:?}"))?;
            let mut open_rebuild_ms = Vec::with_capacity(5);
            let mut r0_gen = None;
            for _ in 0..5 {
                let t0 = Instant::now();
                let g = rebuild_index(&mut idx_handle, &cli.repo_dir, REPLAY_BRANCH, &r0_prime)
                    .map_err(|e| format!("rebuild_index: {e:?}"))?;
                open_rebuild_ms.push(t0.elapsed().as_secs_f64() * 1_000.0);
                r0_gen = Some(g);
            }
            let r0_gen = r0_gen.ok_or("rebuild_index produced no generation")?;
            let r0_rows = read_generation_rows(&idx_handle, &r0_gen)
                .map_err(|e| format!("read_generation_rows R0': {e:?}"))?;
            let ss_r11 = serde_json::to_value(&r0_rows.metrics)?;
            let scale_params = serde_json::to_value(compute_scale_parameters(&r0_rows.metrics))?;
            drop(idx_handle);

            let open_rebuild_json = json!({
                "samples_ms": open_rebuild_ms,
                "p50_ms": percentile(&open_rebuild_ms, 50),
                "p95_ms": percentile(&open_rebuild_ms, 95),
                "exceeds_2s": percentile(&open_rebuild_ms, 95).is_some_and(|v| v > 2_000.0),
            });

            let mut state = PersistedState {
                project_id,
                non_merge_total_commits: n_commits,
                r0_prime_initial_index: initial_idx,
                r0_prime_index: chosen_idx,
                r0_prime_commit: r0_prime,
                r0_prime_subject: r0_subject,
                r0_prime_author_date: r0_date,
                head_commit,
                model_ollama: pin.tag.clone(),
                model_digest: model_digest.clone(),
                csharp_profile_at_r0_prime: csharp_profile,
                open_rebuild_at_r0_prime: open_rebuild_json,
                skeleton_of_r14_r16: skeleton_notes,
                ss_r11_at_r0_prime: ss_r11,
                scale_parameters_at_r0_prime: scale_params,
                documented_path_prefixes: Vec::new(),
                runs_used: 0,
                quota_stopped: false,
                runs: Vec::new(),
            };
            save_state(&state_path, &state)?;

            let planned: &[(&str, &str, &[&str])] = &[
                (
                    "run1-repo-interfaces",
                    "Reservation/Repository/ and Reservation/Interfaces/",
                    &["Reservation/Repository/", "Reservation/Interfaces/"],
                ),
                (
                    "run2-models-data",
                    "Reservation/Models/ and Reservation/Data/",
                    &["Reservation/Models/", "Reservation/Data/"],
                ),
            ];

            run_with_worker(&service, || {
                for (step_id, region_desc, prefixes) in planned {
                    if state.runs_used >= MAX_CLAUDE_RUNS || state.quota_stopped {
                        break;
                    }
                    eprintln!(
                        "[sky_real_repo] Starting run {}/{MAX_CLAUDE_RUNS}: {step_id} ({region_desc})",
                        state.runs_used + 1
                    );
                    let (run_obj, hit_quota) = execute_claude_region(
                        &service,
                        &state.project_id,
                        &sky_dir,
                        &cli.repo_dir,
                        &state.r0_prime_commit,
                        step_id,
                        region_desc,
                        &baseline_bridges,
                        &mut ollama,
                    )?;
                    state.runs_used += 1;
                    for p in *prefixes {
                        if !state.documented_path_prefixes.iter().any(|x| x == p) {
                            state.documented_path_prefixes.push((*p).to_owned());
                        }
                    }
                    state.runs.push(run_obj);
                    if hit_quota {
                        state.quota_stopped = true;
                        eprintln!("[sky_real_repo] Quota exhausted; stopping per 5-Q23.");
                    }
                    save_state(&state_path, &state)?;
                }

                if cli.phase == RunPhase::All
                    && state.runs_used < MAX_CLAUDE_RUNS
                    && !state.quota_stopped
                {
                    eprintln!(
                        "[sky_real_repo] Starting run {}/{MAX_CLAUDE_RUNS}: run3-reserve ({})",
                        state.runs_used + 1,
                        cli.run3_region
                    );
                    let (run_obj, hit_quota) = execute_claude_region(
                        &service,
                        &state.project_id,
                        &sky_dir,
                        &cli.repo_dir,
                        &state.r0_prime_commit,
                        "run3-reserve",
                        &cli.run3_region,
                        &baseline_bridges,
                        &mut ollama,
                    )?;
                    state.runs_used += 1;
                    for p in &cli.run3_prefixes {
                        if !state.documented_path_prefixes.iter().any(|x| x == p) {
                            state.documented_path_prefixes.push(p.clone());
                        }
                    }
                    state.runs.push(run_obj);
                    if hit_quota {
                        state.quota_stopped = true;
                    }
                    save_state(&state_path, &state)?;
                }
                Ok(())
            })?;

            // Save a clean backup of `observatory/` at `R0'` before any replay mutates git HEAD.
            copy_dir_recursive(&cli.repo_dir.join("observatory"), &r0_backup_dir)?;

            if cli.phase == RunPhase::Runs12 {
                let mut h = open_sky_index(&sky_dir, &state.project_id)
                    .map_err(|e| format!("open interim index: {e:?}"))?;
                let g = rebuild_index(&mut h, &cli.repo_dir, REPLAY_BRANCH, &state.r0_prime_commit)
                    .map_err(|e| format!("rebuild interim: {e:?}"))?;
                let rows = read_generation_rows(&h, &g)
                    .map_err(|e| format!("read interim rows: {e:?}"))?;
                let q = read_quarantined_stars(&h, &g)
                    .map_err(|e| format!("read interim quarantined: {e:?}"))?;
                let (code_stars, code_verified, non_code, verified_stars, pending_stars) =
                    r0_star_stats(&rows);
                let interim = json!({
                    "phase": "runs12_interim",
                    "r0_prime_commit": state.r0_prime_commit,
                    "non_merge_total_commits": state.non_merge_total_commits,
                    "r0_prime_index": state.r0_prime_index,
                    "runs_used": state.runs_used,
                    "budget_max": MAX_CLAUDE_RUNS,
                    "quota_stopped": state.quota_stopped,
                    "live_stars": rows.stars.len(),
                    "code_stars": code_stars,
                    "code_stars_concrete_verified": code_verified,
                    "code_stars_verified_share": if code_stars > 0 { Some(code_verified as f64 / code_stars as f64) } else { None },
                    "non_code_stars": non_code,
                    "verified_stars": verified_stars,
                    "pending_stars": pending_stars,
                    "quarantined_stars": q.len(),
                    "constellations": rows.constellations.len(),
                    "runs": state.runs,
                });
                if let Some(parent) = cli.output_path.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::write(&cli.output_path, serde_json::to_string_pretty(&interim)?)?;
                println!(
                    "Wrote interim runs12 summary to {} (runs_used={}/{MAX_CLAUDE_RUNS}, code_verified={code_verified}/{code_stars})",
                    cli.output_path.display(),
                    state.runs_used
                );
                return Ok(());
            }

            (service, state)
        }
        RunPhase::Run3AndFinalize => {
            let mut state = load_state(&state_path)?;
            if state.runs_used >= MAX_CLAUDE_RUNS {
                return Err(format!(
                    "Claude run quota already reached ({}/{MAX_CLAUDE_RUNS}); refusing to run another execution",
                    state.runs_used
                )
                .into());
            }
            // Ensure repo is at `R0'` on `l5-replay` with `observatory/` intact.
            git_ok(
                &cli.repo_dir,
                &["checkout", "-B", REPLAY_BRANCH, &state.r0_prime_commit],
            )?;
            if r0_backup_dir.exists() && !cli.repo_dir.join("observatory").exists() {
                copy_dir_recursive(&r0_backup_dir, &cli.repo_dir.join("observatory"))?;
            }
            let service = boot_service(&cli.data_dir)?;
            if !state.quota_stopped {
                run_with_worker(&service, || {
                    eprintln!(
                        "[sky_real_repo] Starting reserve run {}/{MAX_CLAUDE_RUNS}: run3-reserve ({})",
                        state.runs_used + 1,
                        cli.run3_region
                    );
                    let (run_obj, hit_quota) = execute_claude_region(
                        &service,
                        &state.project_id,
                        &sky_dir,
                        &cli.repo_dir,
                        &state.r0_prime_commit,
                        "run3-reserve",
                        &cli.run3_region,
                        &baseline_bridges,
                        &mut ollama,
                    )?;
                    state.runs_used += 1;
                    for p in &cli.run3_prefixes {
                        if !state.documented_path_prefixes.iter().any(|x| x == p) {
                            state.documented_path_prefixes.push(p.clone());
                        }
                    }
                    state.runs.push(run_obj);
                    if hit_quota {
                        state.quota_stopped = true;
                    }
                    save_state(&state_path, &state)?;
                    Ok(())
                })?;
            }
            copy_dir_recursive(&cli.repo_dir.join("observatory"), &r0_backup_dir)?;
            (service, state)
        }
        RunPhase::FinalizeOnly => {
            let state = load_state(&state_path)?;
            git_ok(&cli.repo_dir, &["reset", "--hard", &state.r0_prime_commit])?;
            git_ok(
                &cli.repo_dir,
                &["checkout", "-B", REPLAY_BRANCH, &state.r0_prime_commit],
            )?;
            if r0_backup_dir.exists() {
                copy_dir_recursive(&r0_backup_dir, &cli.repo_dir.join("observatory"))?;
            }
            let service = boot_service(&cli.data_dir)?;
            (service, state)
        }
    };

    // Final `R0'` snapshot & anchor list right before replay.
    let mut handle = open_sky_index(&sky_dir, &state.project_id)
        .map_err(|e| format!("open final R0' index: {e:?}"))?;
    let final_r0_gen = rebuild_index(
        &mut handle,
        &cli.repo_dir,
        REPLAY_BRANCH,
        &state.r0_prime_commit,
    )
    .map_err(|e| format!("rebuild final R0': {e:?}"))?;
    reconcile_pending_embeddings(
        &handle,
        &final_r0_gen,
        &pin,
        &mut WordPieceTokenCounter,
        &mut ollama,
    )
    .map_err(|e| format!("reconcile R0' embeddings: {e:?}"))?;
    let final_r0_rows = read_generation_rows(&handle, &final_r0_gen)
        .map_err(|e| format!("read final R0' rows: {e:?}"))?;
    let final_r0_quarantined = read_quarantined_stars(&handle, &final_r0_gen)
        .map_err(|e| format!("read final R0' quarantined: {e:?}"))?;
    drop(handle);

    let (
        accepted_code_stars,
        accepted_code_stars_concrete_verified,
        accepted_non_code_stars,
        final_r0_verified_stars,
        final_r0_pending_stars,
    ) = r0_star_stats(&final_r0_rows);

    let coord_cfg = default_coordinates_config();

    // Capture every `R0'` verified primary Coordinate anchor (`5-Q23`).
    struct Anchor {
        star_id: String,
        path: String,
        orig_sym: Option<String>,
        orig_line: u32,
    }
    let mut r0_anchors: Vec<Anchor> = Vec::new();
    let mut r0_all_verified_coordinates = 0usize;
    let mut r0_all_concrete_coordinates = 0usize;
    let mut r0_all_pending_coordinates = 0usize;
    for star in &final_r0_rows.stars {
        for c in &star.coordinates {
            if c.path.is_some() {
                r0_all_concrete_coordinates += 1;
            }
            if c.state == CoordinateState::Verified {
                r0_all_verified_coordinates += 1;
            }
            if c.state == CoordinateState::Pending {
                r0_all_pending_coordinates += 1;
            }
        }
        if star.state != StarState::Verified {
            continue;
        }
        if let Some(primary) = star.coordinates.iter().find(|c| c.is_primary)
            && primary.state == CoordinateState::Verified
            && let (Some(path), Some(line)) = (primary.path.as_ref(), primary.line)
        {
            r0_anchors.push(Anchor {
                star_id: star.id.0.clone(),
                path: path.clone(),
                orig_sym: primary
                    .resolved_symbol
                    .clone()
                    .or_else(|| primary.symbol.clone()),
                orig_line: line,
            });
        }
    }

    // 4. Git replay `R0' -> HEAD` on `l5-replay` via `git reset --keep <commit>` + `4g` arrival (`5-Q23`).
    let app = sky_app(service.database_path());
    app.attach_persistence(service.clone());
    app.ensure_project(&state.project_id, &cli.repo_dir)
        .map_err(|e| format!("ensure_project before replay: {e:?}"))?;

    let commits_raw = git_ok(
        &cli.repo_dir,
        &[
            "rev-list",
            "--reverse",
            "--topo-order",
            "--no-merges",
            "--ancestry-path",
            &format!("{}..{}", state.r0_prime_commit, questions_file.branch),
        ],
    )?;
    let commits_to_replay: Vec<String> = commits_raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    let mut current_oid = state.r0_prime_commit.clone();
    let mut replay_steps = Vec::new();
    let mut replay_aborted = false;
    let mut replay_abort_commit: Option<String> = None;
    let mut replay_abort_error: Option<String> = None;
    let mut total_unchanged_verified = 0usize;
    let mut total_correct_relocations = 0usize;
    let mut total_wrong_relocations = 0usize;
    let mut total_justified_stale = 0usize;
    let mut total_unjustified_stale = 0usize;
    let mut total_renamed_file_events = 0usize;
    let mut stage2_recoverable_stale = 0usize;
    let mut unique_stars_relocated_correctly: BTreeSet<String> = BTreeSet::new();
    let mut unique_stars_justified_stale: BTreeSet<String> = BTreeSet::new();
    let mut unique_stars_unjustified_stale: BTreeSet<String> = BTreeSet::new();
    let mut unique_stars_wrong_relocation: BTreeSet<String> = BTreeSet::new();

    for (step_idx, target_commit) in commits_to_replay.iter().enumerate() {
        let reset_out = Command::new("git")
            .args(["reset", "--keep", target_commit])
            .current_dir(&cli.repo_dir)
            .output()?;
        if !reset_out.status.success() {
            replay_aborted = true;
            replay_abort_commit = Some(target_commit.clone());
            replay_abort_error = Some(String::from_utf8_lossy(&reset_out.stderr).trim().to_owned());
            eprintln!(
                "[sky_real_repo] git reset --keep refused at step {} ({target_commit}): {:?}",
                step_idx + 1,
                replay_abort_error
            );
            break;
        }

        let mut watchers = NoopWatchers;
        let mut notifier = CollectingNotifier(Vec::new());
        let arrival = app
            .reconcile_external_head_change(
                &state.project_id,
                &cli.repo_dir,
                REPLAY_BRANCH,
                &current_oid,
                &mut watchers,
                &mut notifier,
            )
            .map_err(|e| format!("reconcile_external_head_change {target_commit}: {e:?}"))?;

        let h = open_sky_index(&sky_dir, &state.project_id)
            .map_err(|e| format!("open index replay {target_commit}: {e:?}"))?;
        let g = active_generation_for_branch(&h, REPLAY_BRANCH)
            .map_err(|e| format!("active gen replay {target_commit}: {e:?}"))?
            .ok_or("no active gen after replay")?;
        let rows = read_generation_rows(&h, &g)
            .map_err(|e| format!("rows replay {target_commit}: {e:?}"))?;
        let star_map: BTreeMap<&str, &SnapshotStar> =
            rows.stars.iter().map(|s| (s.id.0.as_str(), s)).collect();

        let mut step_unchanged = 0usize;
        let mut step_correct_reloc = 0usize;
        let mut step_wrong_reloc = 0usize;
        let mut step_justified_stale = 0usize;
        let mut step_unjustified_stale = 0usize;
        let mut step_stage2_rec = 0usize;
        let mut step_notable = Vec::new();

        for anchor in &r0_anchors {
            let blame = blame_reverse_expected(
                &cli.repo_dir,
                &state.r0_prime_commit,
                target_commit,
                &anchor.path,
                anchor.orig_line,
            )?;
            let Some(star) = star_map.get(anchor.star_id.as_str()) else {
                continue;
            };
            let primary = star.coordinates.iter().find(|c| c.is_primary);
            let actual_state = primary.map(|c| c.state);
            let actual_line = primary.and_then(|c| c.line);
            let actual_path = primary.and_then(|c| c.path.as_deref());

            match (blame, actual_state, actual_line) {
                (
                    BlameReverseOutcome::Survived {
                        path: exp_path,
                        line: exp_ln,
                    },
                    Some(CoordinateState::Verified),
                    Some(act_ln),
                ) if actual_path == Some(exp_path.as_str()) && act_ln == exp_ln => {
                    if exp_ln != anchor.orig_line || exp_path != anchor.path {
                        step_correct_reloc += 1;
                        unique_stars_relocated_correctly.insert(anchor.star_id.clone());
                        step_notable.push(json!({
                            "star_id": anchor.star_id,
                            "path": anchor.path,
                            "resolved_path": exp_path,
                            "classification": "correct_relocation",
                            "orig_line": anchor.orig_line,
                            "expected_line": exp_ln,
                            "actual_line": act_ln,
                        }));
                    } else {
                        step_unchanged += 1;
                    }
                }
                (
                    BlameReverseOutcome::Survived {
                        path: exp_path,
                        line: exp_ln,
                    },
                    Some(CoordinateState::Verified),
                    Some(act_ln),
                ) => {
                    step_wrong_reloc += 1;
                    unique_stars_wrong_relocation.insert(anchor.star_id.clone());
                    step_notable.push(json!({
                        "star_id": anchor.star_id,
                        "path": anchor.path,
                        "expected_path": exp_path,
                        "actual_path": actual_path,
                        "classification": "wrong_relocation",
                        "orig_line": anchor.orig_line,
                        "expected_line": exp_ln,
                        "actual_line": act_ln,
                    }));
                }
                (
                    BlameReverseOutcome::ModifiedOrDeleted {
                        last_commit,
                        last_path,
                        last_line,
                    },
                    Some(CoordinateState::Verified),
                    Some(act_ln),
                ) => {
                    step_wrong_reloc += 1;
                    unique_stars_wrong_relocation.insert(anchor.star_id.clone());
                    step_notable.push(json!({
                        "star_id": anchor.star_id,
                        "path": anchor.path,
                        "symbol": anchor.orig_sym,
                        "classification": "wrong_relocation_on_deleted_or_modified_line",
                        "orig_line": anchor.orig_line,
                        "last_unmodified_commit": last_commit,
                        "last_unmodified_path": last_path,
                        "last_unmodified_line": last_line,
                        "actual_line": act_ln,
                    }));
                }
                (
                    BlameReverseOutcome::Unavailable,
                    Some(CoordinateState::Verified),
                    Some(act_ln),
                ) => {
                    step_wrong_reloc += 1;
                    unique_stars_wrong_relocation.insert(anchor.star_id.clone());
                    step_notable.push(json!({
                        "star_id": anchor.star_id,
                        "path": anchor.path,
                        "classification": "wrong_relocation_blame_unavailable",
                        "orig_line": anchor.orig_line,
                        "actual_line": act_ln,
                    }));
                }
                (
                    BlameReverseOutcome::ModifiedOrDeleted {
                        last_commit,
                        last_path,
                        last_line,
                    },
                    Some(CoordinateState::Stale),
                    _,
                ) => {
                    step_justified_stale += 1;
                    unique_stars_justified_stale.insert(anchor.star_id.clone());
                    let recoverable = if let Some(sym) = anchor.orig_sym.as_deref() {
                        fs::read_to_string(cli.repo_dir.join(&anchor.path))
                            .ok()
                            .and_then(|src| {
                                extract_symbols(
                                    &cli.repo_dir,
                                    &anchor.path,
                                    &src,
                                    &coord_cfg,
                                    &mut NoopCoordSink,
                                )
                                .ok()
                            })
                            .is_some_and(|(syms, _)| syms.iter().any(|s| s.locator == sym))
                    } else {
                        false
                    };
                    if recoverable {
                        step_stage2_rec += 1;
                    }
                    step_notable.push(json!({
                        "star_id": anchor.star_id,
                        "path": anchor.path,
                        "symbol": anchor.orig_sym,
                        "classification": "justified_stale",
                        "orig_line": anchor.orig_line,
                        "last_unmodified_commit": last_commit,
                        "last_unmodified_path": last_path,
                        "last_unmodified_line": last_line,
                        "stage2_recoverable_c40": recoverable,
                    }));
                }
                (BlameReverseOutcome::Unavailable, Some(CoordinateState::Stale), _) => {
                    step_justified_stale += 1;
                    unique_stars_justified_stale.insert(anchor.star_id.clone());
                    step_notable.push(json!({
                        "star_id": anchor.star_id,
                        "path": anchor.path,
                        "symbol": anchor.orig_sym,
                        "classification": "justified_stale_file_missing",
                        "orig_line": anchor.orig_line,
                        "stage2_recoverable_c40": false,
                    }));
                }
                (
                    BlameReverseOutcome::Survived {
                        path: exp_path,
                        line: exp_ln,
                    },
                    Some(CoordinateState::Stale),
                    _,
                ) => {
                    if exp_path != anchor.path {
                        total_renamed_file_events += 1;
                    }
                    step_unjustified_stale += 1;
                    step_stage2_rec += 1;
                    unique_stars_unjustified_stale.insert(anchor.star_id.clone());
                    step_notable.push(json!({
                        "star_id": anchor.star_id,
                        "path": anchor.path,
                        "expected_path": exp_path,
                        "symbol": anchor.orig_sym,
                        "classification": "unjustified_stale",
                        "orig_line": anchor.orig_line,
                        "expected_line": exp_ln,
                        "file_renamed": exp_path != anchor.path,
                        "stage2_recoverable_c40": true,
                    }));
                }
                _ => {}
            }
        }

        total_unchanged_verified += step_unchanged;
        total_correct_relocations += step_correct_reloc;
        total_wrong_relocations += step_wrong_reloc;
        total_justified_stale += step_justified_stale;
        total_unjustified_stale += step_unjustified_stale;
        stage2_recoverable_stale += step_stage2_rec;

        replay_steps.push(json!({
            "step": step_idx + 1,
            "from_oid": current_oid,
            "to_oid": target_commit,
            "diff_paths": arrival.outcome.diff_paths,
            "notices": notifier.0,
            "unchanged_verified": step_unchanged,
            "correct_relocations": step_correct_reloc,
            "wrong_relocations": step_wrong_reloc,
            "justified_stale": step_justified_stale,
            "unjustified_stale": step_unjustified_stale,
            "stage2_recoverable_stale": step_stage2_rec,
            "notable_events": step_notable,
        }));
        current_oid = target_commit.clone();
    }

    // Snapshot final `HEAD` state right after replay (if replay stopped before `HEAD`, record actual HEAD).
    let actual_end_oid = git_ok(&cli.repo_dir, &["rev-parse", "HEAD"])?;
    let mut head_handle = open_sky_index(&sky_dir, &state.project_id)
        .map_err(|e| format!("open HEAD index: {e:?}"))?;
    let head_gen = match active_generation_for_branch(&head_handle, REPLAY_BRANCH)
        .map_err(|e| format!("active gen HEAD: {e:?}"))?
    {
        Some(g) => g,
        None => rebuild_index(
            &mut head_handle,
            &cli.repo_dir,
            REPLAY_BRANCH,
            &actual_end_oid,
        )
        .map_err(|e| format!("rebuild HEAD: {e:?}"))?,
    };
    reconcile_pending_embeddings(
        &head_handle,
        &head_gen,
        &pin,
        &mut WordPieceTokenCounter,
        &mut ollama,
    )
    .map_err(|e| format!("reconcile HEAD embeddings: {e:?}"))?;
    let head_rows = read_generation_rows(&head_handle, &head_gen)
        .map_err(|e| format!("read HEAD rows: {e:?}"))?;
    let head_quarantined = read_quarantined_stars(&head_handle, &head_gen)
        .map_err(|e| format!("read HEAD quarantined: {e:?}"))?;

    let head_verified_stars = head_rows
        .stars
        .iter()
        .filter(|s| s.state == StarState::Verified)
        .count();
    let head_stale_stars = head_rows
        .stars
        .iter()
        .filter(|s| s.state == StarState::Stale)
        .count();
    let head_pending_stars = head_rows
        .stars
        .iter()
        .filter(|s| s.state == StarState::Pending)
        .count();

    // 5a. Coverage at `HEAD` (report-only, 3 variants per `5-Q23`).
    let coverage_full = compute_coverage_json(&head_rows, false, false);
    let coverage_no_migrations = compute_coverage_json(&head_rows, true, false);
    let coverage_no_migrations_no_vendor = compute_coverage_json(&head_rows, true, true);

    // Up to 5 sanitized text-only Star examples (NO fp, NO code snippets!).
    let star_examples_text_only: Vec<Value> = head_rows
        .stars
        .iter()
        .filter(|s| s.state == StarState::Verified)
        .take(5)
        .map(|s| {
            json!({
                "star_id": s.id.0,
                "kind": format!("{:?}", s.kind),
                "heading": s.heading,
                "text": s.text,
            })
        })
        .collect();

    // 5b. Evaluate the 20 frozen questions (`042d177`) at `HEAD` in `project` scope with real Ollama.
    let source = SearchSource::load(
        &head_handle,
        &head_gen,
        Some(cli.repo_dir.clone()),
        Vec::new(),
        Vec::new(),
    )
    .map_err(|e| format!("SearchSource::load HEAD: {e:?}"))?;
    let search_cfg = default_search_config();

    let mut q_results = Vec::new();
    let mut valid_answerable = 0usize;
    let mut invalid_questions = 0usize;
    let mut file_hit_5 = 0usize;
    let mut file_hit_10 = 0usize;
    let mut sym_eligible = 0usize;
    let mut sym_hit_5 = 0usize;
    let mut sym_hit_10 = 0usize;

    let mut doc_valid_answerable = 0usize;
    let mut doc_file_hit_5 = 0usize;
    let mut doc_file_hit_10 = 0usize;
    let mut doc_sym_eligible = 0usize;
    let mut doc_sym_hit_5 = 0usize;
    let mut doc_sym_hit_10 = 0usize;

    let mut unanswerable_count = 0usize;
    let mut unanswerable_refusals = 0usize;
    let mut unanswerable_max_sims = Vec::new();
    let mut q_latencies_ms = Vec::new();

    for q in &questions_file.questions {
        let (valid_at_head, invalid_reason) = question_is_valid_at_head(&cli.repo_dir, q);
        if !valid_at_head {
            invalid_questions += 1;
            q_results.push(json!({
                "id": q.id,
                "region": q.region,
                "answerable": q.answerable,
                "valid_at_head": false,
                "status": "invalid",
                "invalid_reason": invalid_reason,
                "expected_path": q.expected_path,
                "expected_symbol": q.expected_symbol,
            }));
            continue;
        }

        let t0 = Instant::now();
        let req = SearchRequest {
            queries: vec![SearchQuery::Project {
                query: q.question.clone(),
            }],
        };
        let q_embs = embed_search_queries(&req, Some(&mut ollama))
            .map_err(|e| format!("embed query {}: {e:?}", q.id))?;
        let host_ctx = HostSearchContext {
            project_id: state.project_id.clone(),
            branch_ref: REPLAY_BRANCH.to_owned(),
            head_oid: actual_end_oid.clone(),
            execution_id: format!("eval-head-{}", q.id),
            active_feature_constellation: None,
            required_context_paths: Vec::new(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        };
        let resp = execute_search(&SearchInputs {
            context: &host_ctx,
            request: &req,
            sources: std::slice::from_ref(&source),
            config: &search_cfg,
            ablations: SearchAblations::default(),
            query_vectors: &q_embs,
            budget: SearchBudget { used: 1, limit: 10 },
        })
        .map_err(|e| format!("search {}: {e:?}", q.id))?;
        let ms = t0.elapsed().as_secs_f64() * 1_000.0;
        q_latencies_ms.push(ms);

        let group = &resp.response.results[0];
        let delivered_paths: Vec<String> = group
            .stars
            .iter()
            .filter_map(|s| s.coordinates.as_ref().map(|c| c.path.clone()))
            .collect();
        let delivered_syms: Vec<Option<String>> = group
            .stars
            .iter()
            .map(|s| s.coordinates.as_ref().and_then(|c| c.symbol.clone()))
            .collect();

        if q.answerable {
            valid_answerable += 1;
            let exp_path = q.expected_path.as_deref().unwrap_or("");
            let in_doc = path_in_documented_regions(exp_path, &state.documented_path_prefixes);
            if in_doc {
                doc_valid_answerable += 1;
            }
            let fh5 = delivered_paths.iter().take(5).any(|p| p == exp_path);
            let fh10 = delivered_paths.iter().take(10).any(|p| p == exp_path);
            if fh5 {
                file_hit_5 += 1;
                if in_doc {
                    doc_file_hit_5 += 1;
                }
            }
            if fh10 {
                file_hit_10 += 1;
                if in_doc {
                    doc_file_hit_10 += 1;
                }
            }
            let (sh5, sh10) = if let Some(exp_sym) = q.expected_symbol.as_deref() {
                sym_eligible += 1;
                if in_doc {
                    doc_sym_eligible += 1;
                }
                let s5 = delivered_syms
                    .iter()
                    .take(5)
                    .any(|s| s.as_deref().is_some_and(|g| symbol_matches(g, exp_sym)));
                let s10 = delivered_syms
                    .iter()
                    .take(10)
                    .any(|s| s.as_deref().is_some_and(|g| symbol_matches(g, exp_sym)));
                if s5 {
                    sym_hit_5 += 1;
                    if in_doc {
                        doc_sym_hit_5 += 1;
                    }
                }
                if s10 {
                    sym_hit_10 += 1;
                    if in_doc {
                        doc_sym_hit_10 += 1;
                    }
                }
                (Some(s5), Some(s10))
            } else {
                (None, None)
            };
            q_results.push(json!({
                "id": q.id,
                "region": q.region,
                "in_documented_region": in_doc,
                "answerable": true,
                "valid_at_head": true,
                "status": "evaluated",
                "expected_path": q.expected_path,
                "expected_symbol": q.expected_symbol,
                "delivered_count": group.stars.len(),
                "delivered_paths": delivered_paths,
                "delivered_symbols": delivered_syms,
                "file_hit_at_5": fh5,
                "file_hit_at_10": fh10,
                "symbol_hit_at_5": sh5,
                "symbol_hit_at_10": sh10,
                "latency_ms": ms,
            }));
        } else {
            unanswerable_count += 1;
            let refused = group.stars.is_empty();
            if refused {
                unanswerable_refusals += 1;
            }
            let max_sim = group
                .stars
                .iter()
                .filter_map(|s| s.similarity)
                .fold(0.0_f64, f64::max);
            unanswerable_max_sims.push(max_sim);
            q_results.push(json!({
                "id": q.id,
                "region": q.region,
                "answerable": false,
                "valid_at_head": true,
                "status": "evaluated",
                "refused": refused,
                "delivered_count": group.stars.len(),
                "max_delivered_score": max_sim,
                "latency_ms": ms,
            }));
        }
    }
    drop(head_handle);

    // Refresh transport / MCP token check classification directly from `ikore.db` so
    // Path C fallback runs (where no MCP listener or token was ever injected) are
    // accurately distinguished from MCP runs, and list every `terminal_runs` row.
    let db_audit = Connection::open(service.database_path())?;
    for run in &mut state.runs {
        let Some(tid) = run["terminal_run_id"].as_str() else {
            continue;
        };
        let path_c_warn: i64 = db_audit.query_row(
            "SELECT count(*) FROM terminal_events WHERE run_id=?1 AND content LIKE 'Host-mediated search:%'",
            [tid],
            |r| r.get(0),
        )?;
        let token_ok = run["token_check_lines"].as_array().is_some_and(|arr| {
            arr.iter().any(|v| {
                v.as_str() == Some("Sky MCP token check: argv=false; process_output=false.")
            })
        });
        let no_mcp_calls = run["mcp_calls_by_tool"]
            .as_object()
            .is_none_or(serde_json::Map::is_empty);
        let no_token_lines = run["token_check_lines"]
            .as_array()
            .is_none_or(Vec::is_empty);
        let is_path_c = path_c_warn > 0 && no_mcp_calls && no_token_lines;
        let (transport, status_str, exposed) = if token_ok {
            ("mcp", "verified_clean", false)
        } else if is_path_c {
            ("path_c_fallback", "not_applicable_no_mcp_token", false)
        } else {
            ("mcp", "missing_or_exposed", true)
        };
        run["transport"] = json!(transport);
        run["token_check_status"] = json!(status_str);
        run["token_exposed_in_argv_or_output"] = json!(exposed);
    }
    let mut tr_stmt = db_audit.prepare(
        "SELECT r.id, r.free_form_label, r.status, r.exit_code, r.observed_model,
                COALESCE(t.input_tokens,0), COALESCE(t.output_tokens,0), COALESCE(t.total_tokens,0)
         FROM terminal_runs r
         LEFT JOIN token_usage_records t ON t.source_kind='terminal_run' AND t.source_id=r.id
         WHERE r.project_id=?1
         ORDER BY r.rowid ASC",
    )?;
    let all_terminal_runs: Vec<Value> = tr_stmt
        .query_map([&state.project_id], |r| {
            Ok(json!({
                "terminal_run_id": r.get::<_, String>(0)?,
                "label": r.get::<_, Option<String>>(1)?,
                "status": r.get::<_, String>(2)?,
                "exit_code": r.get::<_, Option<i32>>(3)?,
                "observed_model": r.get::<_, Option<String>>(4)?,
                "input_tokens": r.get::<_, u64>(5)?,
                "output_tokens": r.get::<_, u64>(6)?,
                "total_tokens": r.get::<_, u64>(7)?,
            }))
        })?
        .collect::<rusqlite::Result<_>>()?;
    drop(tr_stmt);
    drop(db_audit);

    let mcp_token_checked_runs = state
        .runs
        .iter()
        .filter(|r| r["token_check_status"].as_str() == Some("verified_clean"))
        .count();
    let any_token_exposed = mcp_token_checked_runs == 0
        || state.runs.iter().any(|r| {
            r["token_exposed_in_argv_or_output"]
                .as_bool()
                .unwrap_or(true)
        });
    let any_residual_bridge = state.runs.iter().any(|r| {
        !r["residual_bridge_pids"]
            .as_array()
            .is_some_and(Vec::is_empty)
    });
    let total_accepted_stars: usize = state
        .runs
        .iter()
        .map(|r| r["stars_accepted"].as_u64().unwrap_or(0) as usize)
        .sum();
    let total_proposed_stars: usize = state
        .runs
        .iter()
        .map(|r| r["stars_proposed"].as_u64().unwrap_or(0) as usize)
        .sum();
    let total_refused_stars: usize = state
        .runs
        .iter()
        .map(|r| r["stars_refused"].as_u64().unwrap_or(0) as usize)
        .sum();

    let acceptance = evaluate_real_repo_acceptance(&RealRepoAcceptanceInput {
        runs_executed: state.runs_used,
        total_accepted_stars,
        accepted_code_stars,
        accepted_code_stars_concrete_verified,
        r0_verified_anchors: r0_anchors.len(),
        commits_replayed: replay_steps.len(),
        replay_aborted,
        total_wrong_relocations,
        any_token_exposed,
        any_residual_bridge,
    });

    let rate =
        |num: usize, den: usize| -> Option<f64> { (den > 0).then(|| num as f64 / den as f64) };

    let claude_runs_json = json!({
        "budget_max": MAX_CLAUDE_RUNS,
        "runs_used": state.runs_used,
        "quota_stopped": state.quota_stopped,
        "total_stars_proposed": total_proposed_stars,
        "total_stars_accepted": total_accepted_stars,
        "total_stars_refused": total_refused_stars,
        "final_r0_prime_live_stars": final_r0_rows.stars.len(),
        "final_r0_prime_code_stars": accepted_code_stars,
        "final_r0_prime_code_stars_concrete_verified": accepted_code_stars_concrete_verified,
        "final_r0_prime_code_stars_verified_share": rate(accepted_code_stars_concrete_verified, accepted_code_stars),
        "final_r0_prime_non_code_stars": accepted_non_code_stars,
        "final_r0_prime_verified_stars": final_r0_verified_stars,
        "final_r0_prime_pending_stars": final_r0_pending_stars,
        "final_r0_prime_quarantined_stars": final_r0_quarantined.len(),
        "final_r0_prime_constellations": final_r0_rows.constellations.len(),
        "final_r0_prime_coordinates_concrete": r0_all_concrete_coordinates,
        "final_r0_prime_coordinates_verified": r0_all_verified_coordinates,
        "final_r0_prime_coordinates_pending": r0_all_pending_coordinates,
        "mcp_token_checked_runs": mcp_token_checked_runs,
        "any_token_exposed": any_token_exposed,
        "any_residual_bridge": any_residual_bridge,
        "all_terminal_runs": all_terminal_runs,
        "runs": state.runs,
    });
    let replay_json = json!({
        "command": "git rev-list --reverse --topo-order --no-merges --ancestry-path R0'..main",
        "advance_method": "git reset --keep <commit> + SkyApp::reconcile_external_head_change",
        "r0_verified_anchors": r0_anchors.len(),
        "commits_planned": commits_to_replay.len(),
        "commits_replayed": replay_steps.len(),
        "replay_aborted": replay_aborted,
        "replay_abort_commit": replay_abort_commit,
        "replay_abort_error": replay_abort_error,
        "total_unchanged_verified": total_unchanged_verified,
        "total_correct_relocations": total_correct_relocations,
        "total_correct_combined": total_unchanged_verified + total_correct_relocations,
        "total_wrong_relocations": total_wrong_relocations,
        "total_justified_stale": total_justified_stale,
        "total_unjustified_stale": total_unjustified_stale,
        "total_renamed_file_events": total_renamed_file_events,
        "stage2_recoverable_stale_c40": stage2_recoverable_stale,
        "unique_stars_relocated_correctly": unique_stars_relocated_correctly.len(),
        "unique_stars_wrong_relocation": unique_stars_wrong_relocation.len(),
        "unique_stars_justified_stale": unique_stars_justified_stale.len(),
        "unique_stars_unjustified_stale": unique_stars_unjustified_stale.len(),
        "head_stars_live": head_rows.stars.len(),
        "head_stars_verified": head_verified_stars,
        "head_stars_stale": head_stale_stars,
        "head_stars_pending": head_pending_stars,
        "head_stars_quarantined": head_quarantined.len(),
        "acceptance_zero_wrong_relocations_status": acceptance.zero_wrong_relocations_replay,
        "steps": replay_steps,
    });
    let questions_json = json!({
        "questions_source_commit": "042d177",
        "evaluated_at_commit": actual_end_oid,
        "total": questions_file.questions.len(),
        "invalid_at_head": invalid_questions,
        "overall": {
            "valid_answerable": valid_answerable,
            "file_hit_at_5": file_hit_5,
            "file_hit_at_5_rate": rate(file_hit_5, valid_answerable),
            "file_hit_at_10": file_hit_10,
            "file_hit_at_10_rate": rate(file_hit_10, valid_answerable),
            "symbol_eligible": sym_eligible,
            "symbol_hit_at_5": sym_hit_5,
            "symbol_hit_at_5_rate": rate(sym_hit_5, sym_eligible),
            "symbol_hit_at_10": sym_hit_10,
            "symbol_hit_at_10_rate": rate(sym_hit_10, sym_eligible),
        },
        "documented_regions_only": {
            "documented_path_prefixes": state.documented_path_prefixes,
            "valid_answerable": doc_valid_answerable,
            "file_hit_at_5": doc_file_hit_5,
            "file_hit_at_5_rate": rate(doc_file_hit_5, doc_valid_answerable),
            "file_hit_at_10": doc_file_hit_10,
            "file_hit_at_10_rate": rate(doc_file_hit_10, doc_valid_answerable),
            "symbol_eligible": doc_sym_eligible,
            "symbol_hit_at_5": doc_sym_hit_5,
            "symbol_hit_at_5_rate": rate(doc_sym_hit_5, doc_sym_eligible),
            "symbol_hit_at_10": doc_sym_hit_10,
            "symbol_hit_at_10_rate": rate(doc_sym_hit_10, doc_sym_eligible),
        },
        "unanswerable": unanswerable_count,
        "unanswerable_refusals": unanswerable_refusals,
        "unanswerable_refusal_rate": rate(unanswerable_refusals, unanswerable_count),
        "unanswerable_max_delivered_scores": unanswerable_max_sims,
        "latency_p50_ms": percentile(&q_latencies_ms, 50),
        "latency_p95_ms": percentile(&q_latencies_ms, 95),
        "per_question": q_results,
    });
    let report = json!({
        "decision": ["5-Q19", "5-Q21", "5-Q22", "5-Q23", "5-Q12(5)", "C40"],
        "repository": questions_file.repository,
        "branch": questions_file.branch,
        "replay_branch": REPLAY_BRANCH,
        "non_merge_total_commits": state.non_merge_total_commits,
        "r0_prime_initial_index": state.r0_prime_initial_index,
        "r0_prime_index": state.r0_prime_index,
        "r0_prime_commit": state.r0_prime_commit,
        "r0_prime_subject": state.r0_prime_subject,
        "r0_prime_author_date": state.r0_prime_author_date,
        "head_commit": state.head_commit,
        "evaluated_end_commit": actual_end_oid,
        "model_ollama": state.model_ollama,
        "model_digest": state.model_digest,
        "csharp_profile_5_5_item4": state.csharp_profile_at_r0_prime,
        "open_rebuild_5_q12_5": state.open_rebuild_at_r0_prime,
        "skeleton_of_r14_r16": state.skeleton_of_r14_r16,
        "ss_r11_at_r0_prime": state.ss_r11_at_r0_prime,
        "scale_parameters_at_r0_prime": state.scale_parameters_at_r0_prime,
        "documented_path_prefixes": state.documented_path_prefixes,
        "claude_runs": claude_runs_json,
        "git_replay_r0_prime_to_head": replay_json,
        "coverage_at_head": {
            "full": coverage_full,
            "without_migrations": coverage_no_migrations,
            "without_migrations_and_wwwroot_lib": coverage_no_migrations_no_vendor,
        },
        "star_examples_text_only_max5": star_examples_text_only,
        "frozen_questions_at_head_project_scope": questions_json,
        "acceptance_summary": acceptance,
    });

    if let Some(parent) = cli.output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&cli.output_path, serde_json::to_string_pretty(&report)?)?;
    println!(
        "Wrote {} (overall_status={:?}, pass={}, anchors={}, wrong_reloc={}, unjustified_stale={})",
        cli.output_path.display(),
        acceptance.overall_status,
        acceptance.pass,
        r0_anchors.len(),
        total_wrong_relocations,
        total_unjustified_stale,
    );
    Ok(())
}
