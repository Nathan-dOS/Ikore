//! Real repository validation & Git replay driver (`5-Q13`, `5-Q12(5)`, `C40`).
//!
//! Opt-in validation binary (outside default test tiers; consumes real Claude Code `haiku` quota).
//! Runs the exact `5-Q13` protocol on a disposable clone of `Nathan-dOS/ReservationSystem`:
//! 1. At `R0`: opens project, creates Observatory skeleton (`OF-R14`..`OF-R16`), measures
//!    `open_rebuild` latency (`5-Q12(5)`), records `SS-R11` metrics and C# `.csproj` profile /
//!    fallback rate (`5.5` item 4).
//! 2. Runs up to 6 real custom-pipeline `agent` steps (`claude --model haiku`) via real MCP
//!    (`ikore-mcp.exe` adjacent to executable) with grant (`search`, `read_star`, `propose_stars`,
//!    `propose_constellation`) over the 5 regions (+ optional reserve run 6 for env failure or
//!    quarantine repair), collecting all per-run telemetry from `ikore.db` (`terminal_runs`,
//!    `terminal_events`, `capability_uses`, `sky_search_traces`).
//! 3. Reconciles real Ollama embeddings (`nomic-embed-text:137m-v1.5-fp16`, verified digest),
//!    measures `"Sky: N% charted"` overall & by Region (with and without `Migrations/`), and
//!    evaluates the 20 frozen questions in `project` scope.
//! 4. Advances local branch `l5-replay` commit-by-commit from `R0` to `HEAD` (`git merge --ff-only`)
//!    via `SkyApp::reconcile_external_head_change` (`4g` Git arrival) and compares every Star's
//!    resolved state/line against `git blame --reverse` from its original `R0` line (`0` wrong
//!    relocations acceptance; counts Stage-2 recoverable `stale` cases for `C40`).
//! 5. Writes sanitized JSON output with NO `fp` and NO code snippets (up to 5 text-only Star
//!    examples).
//!
//! Usage:
//!   `sky_real_repo <repo_dir> <data_dir> <questions_json> <output_json>`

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
    EmbeddingProvider, PublicSymbolTable, WordPieceTokenCounter, active_generation_for_branch,
    compute_scale_parameters, open_sky_index, pinned_embedding_model, read_generation_rows,
    read_quarantined_stars, rebuild_index, reconcile_pending_embeddings, verify_model_digest,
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
use serde::Deserialize;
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

#[derive(Debug, Deserialize)]
struct QuestionsFile {
    repository: String,
    branch: String,
    first_parent_total_commits: usize,
    r0_position: usize,
    r0_commit: String,
    head_commit: String,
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
        query_limit: Some(20),
        proposal_limit: Some(50),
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
    status: &str,
    error: Option<&str>,
    duration_ms: f64,
    residual_bridges: &[u32],
    prev_cap_offset: Option<i64>,
) -> Result<(Value, bool)> {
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
    let mut observatory_block_lines: Vec<String> = Vec::new();
    let mut mcp_calls_by_tool: BTreeMap<String, usize> = BTreeMap::new();
    let mut stars_proposed: usize = 0;
    let mut stars_accepted: usize = 0;
    let mut stars_refused: usize = 0;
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
                stars_accepted += acc_len;
                stars_refused += rej_len;
                stars_proposed += acc_len + rej_len;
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
    let cli_ver = cli_version.unwrap_or_else(claude_cli_version);

    Ok((
        json!({
            "step_id": step_id,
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
            "token_exposed_in_argv_or_output": !token_check_ok,
            "observatory_block_lines": observatory_block_lines,
        }),
        quota_exhausted,
    ))
}

fn run_claude_step(
    service: &PersistenceService,
    project_id: &str,
    step_id: &str,
    pipeline_name: &str,
    instructions: String,
    baseline_bridges: &BTreeSet<u32>,
) -> Result<Value> {
    let step = PipelineStep::Agent(AgentStep {
        id: step_id.to_owned(),
        label: pipeline_name.to_owned(),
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

    let existing_slot: Option<(String, u32)> = {
        let db_chk = Connection::open(service.database_path())?;
        let active_cnt: i64 = db_chk.query_row(
            "SELECT count(*) FROM custom_pipelines WHERE project_id=?1 AND scope='project' AND archived=0",
            [project_id],
            |r| r.get(0),
        )?;
        if active_cnt >= 5 {
            db_chk
                .query_row(
                    "SELECT id, current_version FROM custom_pipelines WHERE project_id=?1 AND scope='project' AND archived=0 ORDER BY rowid DESC LIMIT 1",
                    [project_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok()
        } else {
            None
        }
    };

    let pipeline = match service.save_custom_pipeline(SaveCustomPipelineRequest {
        project_id: project_id.to_owned(),
        pipeline_id: existing_slot.as_ref().map(|(id, _)| id.clone()),
        expected_version: existing_slot.as_ref().map(|(_, v)| *v),
        scope: None,
        parent_pipeline_id: None,
        name: pipeline_name.to_owned(),
        description: "Layer 5 real repository validation step (5-Q13)".to_owned(),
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

    // Wait briefly for audit writer & bridge exit.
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
    let (val, _) = collect_run_telemetry_from_db(
        &db,
        project_id,
        &term_run_id,
        &run_id,
        step_id,
        pipeline_name,
        view.status.as_str(),
        view.error.as_deref(),
        duration_ms,
        &residual_bridges,
        Some(prev_cap_use_count),
    )?;
    Ok(val)
}

fn compute_coverage_json(
    rows: &ikore_sky::index::GenerationRows,
    exclude_migrations: bool,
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

fn blame_reverse_expected(
    repo: &Path,
    r0: &str,
    target_commit: &str,
    path: &str,
    orig_line: u32,
) -> Result<Option<u32>> {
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
        return Ok(None);
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let Some(first_line) = stdout.lines().next() else {
        return Ok(None);
    };
    let mut parts = first_line.split_whitespace();
    let Some(last_commit) = parts.next() else {
        return Ok(None);
    };
    let Some(line_in_last) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
        return Ok(None);
    };
    if last_commit == target_commit {
        Ok(Some(line_in_last))
    } else {
        Ok(None)
    }
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.len() != 4 && args.len() != 5 {
        return Err(
            "usage: sky_real_repo <repo_dir> <data_dir> <questions_json> <output_json> [--resume-run6]"
                .into(),
        );
    }
    let repo_dir = PathBuf::from(&args[0]);
    let data_dir = PathBuf::from(&args[1]);
    let questions_path = PathBuf::from(&args[2]);
    let output_path = PathBuf::from(&args[3]);
    let resume_run6 = args.get(4).is_some_and(|a| a == "--resume-run6");

    let questions_file: QuestionsFile =
        serde_json::from_str(&fs::read_to_string(&questions_path)?)?;
    if resume_run6 {
        git_ok(&repo_dir, &["reset", "--hard", &questions_file.r0_commit])?;
    }
    let r0_head = git_ok(&repo_dir, &["rev-parse", "HEAD"])?;
    let branch_now = git_ok(&repo_dir, &["symbolic-ref", "--short", "HEAD"])?;
    if r0_head != questions_file.r0_commit {
        return Err(format!(
            "repo HEAD {r0_head} does not match R0 {}",
            questions_file.r0_commit
        )
        .into());
    }

    // Verify Ollama digest upfront (`5-Q2`/`5-Q13`).
    let pin = pinned_embedding_model();
    let mut ollama_check = OllamaEmbeddingProvider::new(OLLAMA_BASE_URL, pin.tag.clone())
        .map_err(|e| format!("Ollama unavailable: {e:?}"))?;
    let model_digest = ollama_check
        .check_model_digest()
        .map_err(|e| format!("Ollama digest failed: {e:?}"))?;
    verify_model_digest(&pin, &model_digest)
        .map_err(|e| format!("Ollama digest mismatch: {e:?}"))?;

    // 1. Inspect C# profile & fallback rate on every .cs file at R0 (`5.5` item 4).
    let coord_cfg = default_coordinates_config();
    let mut cs_eligible_files = 0usize;
    let mut cs_fallback_files = 0usize;
    let mut cs_detected_versions: BTreeSet<String> = BTreeSet::new();
    let mut cs_extracted_symbols = 0usize;
    for entry in WalkDir::new(&repo_dir)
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
        let Ok(rel) = entry.path().strip_prefix(&repo_dir) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if profile_for_path(&rel_str) != Some(LanguageProfile::CSharp) {
            continue;
        }
        let source = fs::read_to_string(entry.path())?;
        let (syms, report) =
            extract_symbols(&repo_dir, &rel_str, &source, &coord_cfg, &mut NoopCoordSink)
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

    // 2. Create Observatory skeleton (`OF-R14`..`OF-R16`).
    init_manifest(&repo_dir).map_err(|e| format!("init_manifest: {e:?}"))?;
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
        let res = bootstrap_brownfield_component(&repo_dir, *region, title)
            .map_err(|e| format!("bootstrap {:?}: {e:?}", region))?;
        skeleton_notes.push(json!({
            "region": region,
            "path": res.relative_path,
            "id": res.id.0,
            "created": res.created,
        }));
    }

    // 3. Boot real PersistenceService + TerminalService + job worker in isolated `%TEMP%\ikore-l5\data`.
    fs::create_dir_all(&data_dir)?;
    let deps = ikore_core::AppCoreDependencies::default();
    let service = PersistenceService::initialize_with_dependencies(
        &data_dir,
        Arc::new(SilentEvents),
        Arc::new(MemoryCredentialStore::default()),
        Arc::new(FixedEmbeddingGateway::default()),
        deps.clock,
        deps.jitter,
        deps.http_client,
    )?;
    let project_id = if resume_run6 {
        let db = Connection::open(service.database_path())?;
        db.query_row("SELECT id FROM projects LIMIT 1", [], |r| {
            r.get::<_, String>(0)
        })?
    } else {
        service
            .create_project(CreateProjectRequest {
                workspace_path: repo_dir.to_string_lossy().into_owned(),
                name: Some("ReservationSystem".to_owned()),
            })?
            .project
            .id
    };

    // 4. Measure `open_rebuild_5_q12_5` latency on ReservationSystem (5 samples, p50/p95).
    let sky_dir = data_dir.join("sky");
    let mut idx_handle =
        open_sky_index(&sky_dir, &project_id).map_err(|e| format!("open_sky_index: {e:?}"))?;
    let mut open_rebuild_ms = Vec::with_capacity(5);
    let mut r0_gen = None;
    for _ in 0..5 {
        let t0 = Instant::now();
        let g = rebuild_index(&mut idx_handle, &repo_dir, &branch_now, &r0_head)
            .map_err(|e| format!("rebuild_index: {e:?}"))?;
        open_rebuild_ms.push(t0.elapsed().as_secs_f64() * 1_000.0);
        r0_gen = Some(g);
    }
    let r0_gen = r0_gen.ok_or("rebuild_index produced no generation")?;
    let r0_rows = read_generation_rows(&idx_handle, &r0_gen)
        .map_err(|e| format!("read_generation_rows R0: {e:?}"))?;
    let ss_r11_at_r0 = serde_json::to_value(&r0_rows.metrics)?;
    let scale_params_at_r0 = serde_json::to_value(compute_scale_parameters(&r0_rows.metrics))?;
    drop(idx_handle);

    // Start TerminalService + job worker for the real Claude Code custom-pipeline runs.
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

    let baseline_bridges = bridge_pids();

    // 5. Up to 6 Claude Code (`haiku`) executions (`5-Q13`).
    let planned_regions: &[(&str, &str)] = &[
        (
            "run1-models-data",
            "Reservation/Models/ and Reservation/Data/",
        ),
        (
            "run2-repo-interfaces",
            "Reservation/Repository/ and Reservation/Interfaces/",
        ),
        (
            "run3-reserve-flow",
            "Reservation/Controllers/ReserveController.cs and the reservation flow (including Reservation/Services/ReserveServicesRepository.cs)",
        ),
        (
            "run4-other-controllers",
            "the other controllers in Reservation/Controllers/ (AccountController.cs, EquipmentController.cs, HistoryController.cs, HomeController.cs, ReportController.cs, RoomController.cs, and UserManagmentController.cs)",
        ),
        (
            "run5-program-config",
            "Reservation/Program.cs and configuration (including Reservation/Services/BanCleanupService.cs and Reservation/Services/RoomServicesRepository.cs)",
        ),
    ];

    let mut runs_report = Vec::new();
    let mut quota_stopped = false;
    let mut total_runs_used = 0usize;

    if resume_run6 {
        // Reconstruct Runs 1-5 accurately from existing `ikore.db` before running reserve Run 6/6.
        let db = Connection::open(service.database_path())?;
        let mut stmt = db.prepare(
            "SELECT r.id, s.run_id, s.step_id, r.free_form_label, s.status, s.error,
                    (julianday(s.finished_at) - julianday(s.started_at)) * 86400000.0
             FROM custom_pipeline_step_runs s
             JOIN terminal_runs r ON r.id = s.terminal_run_id
             WHERE r.project_id=?1
             ORDER BY r.rowid ASC",
        )?;
        struct PrevRunRow {
            term_id: String,
            prun_id: String,
            step_id: String,
            label: String,
            status: String,
            err: Option<String>,
            dur_ms: f64,
        }
        let prev_rows: Vec<PrevRunRow> = stmt
            .query_map([&project_id], |r| {
                Ok(PrevRunRow {
                    term_id: r.get(0)?,
                    prun_id: r.get(1)?,
                    step_id: r.get(2)?,
                    label: r.get(3)?,
                    status: r.get(4)?,
                    err: r.get(5)?,
                    dur_ms: r.get::<_, Option<f64>>(6)?.unwrap_or(0.0),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        for PrevRunRow {
            term_id,
            prun_id,
            step_id,
            label,
            status,
            err,
            dur_ms,
        } in prev_rows
        {
            let (val, _) = collect_run_telemetry_from_db(
                &db,
                &project_id,
                &term_id,
                &prun_id,
                &step_id,
                &label,
                &status,
                err.as_deref(),
                dur_ms,
                &[],
                None,
            )?;
            runs_report.push(val);
            total_runs_used += 1;
        }
        drop(stmt);
        drop(db);

        // Execute reserve Run 6/6 (with fixed concrete-fp MCP schema) to pin concrete Coordinates
        // onto existing pending Stars across all 5 regions + files modified in R0->HEAD.
        let run6_prompt = "Update existing pending Sky Stars across Reservation/ so they have concrete Coordinates (kind='concrete', path, symbol, fp) instead of pending. Prioritize the Stars covering Reservation/Services/ReserveServicesRepository.cs, Reservation/Services/BanCleanupService.cs, Reservation/Controllers/ReserveController.cs, Reservation/Repository/ReserveRepository.cs, Reservation/Repository/EquipmentRepository.cs, Reservation/Repository/UserManagmentRepository.cs, Reservation/Models/User.cs, Reservation/Models/Reserve.cs, Reservation/Data/ApplicationDBContext.cs, Reservation/Controllers/RoomController.cs, Reservation/Controllers/AccountController.cs, Reservation/Controllers/ReportController.cs, and Reservation/Program.cs. Search Sky first to get each Star's id, base, constellation, heading, kind, and text, read the C# source files to pick a verbatim 15-80 character single-line substring for fp (not a hash) and exact C# Stage-1 symbol (Namespace.Class or Namespace.Class.Method(ParamType), or null for Program.cs top-level statements), and submit upserts with propose_stars.";
        eprintln!(
            "[sky_real_repo] Starting reserve run 6/6 (pinning concrete Coordinates after schema fix)"
        );
        let mut run6 = run_claude_step(
            &service,
            &project_id,
            "run6-pin-coordinates",
            "Sky L5 run6-pin-coordinates",
            run6_prompt.to_owned(),
            &baseline_bridges,
        )?;
        total_runs_used += 1;
        let mut h2 = open_sky_index(&sky_dir, &project_id)
            .map_err(|e| format!("open index after run6: {e:?}"))?;
        let g2 = rebuild_index(&mut h2, &repo_dir, &branch_now, &r0_head)
            .map_err(|e| format!("rebuild after run6: {e:?}"))?;
        let _ = reconcile_pending_embeddings(
            &h2,
            &g2,
            &pin,
            &mut WordPieceTokenCounter,
            &mut ollama_check,
        );
        let rows2 =
            read_generation_rows(&h2, &g2).map_err(|e| format!("rows after run6: {e:?}"))?;
        let q2 = read_quarantined_stars(&h2, &g2)
            .map_err(|e| format!("quarantined after run6: {e:?}"))?;
        run6["live_stars_after_run"] = json!(rows2.stars.len());
        run6["verified_stars_after_run"] = json!(
            rows2
                .stars
                .iter()
                .filter(|s| s.state == StarState::Verified)
                .count()
        );
        run6["quarantined_stars_after_run"] = json!(q2.len());
        eprintln!(
            "[sky_real_repo] Finished run6-pin-coordinates: status={} accepted={} refused={} live={} verified={} quarantined={}",
            run6["status"],
            run6["stars_accepted"],
            run6["stars_refused"],
            rows2.stars.len(),
            run6["verified_stars_after_run"],
            q2.len()
        );
        runs_report.push(run6);
    } else {
        for (idx, (step_id, region_desc)) in planned_regions.iter().enumerate() {
            let prompt = format!(
                "Document the code in {region_desc} as Sky Stars: search first to avoid duplicates, write 1–3 sentence English Stars with Coordinates (path, symbol, fp) that follow the tool contract, and group them in Constellations of the right type."
            );
            eprintln!(
                "[sky_real_repo] Starting run {}/6: {step_id} ({region_desc})",
                idx + 1
            );
            let run_json = run_claude_step(
                &service,
                &project_id,
                step_id,
                &format!("Sky L5 {step_id}"),
                prompt,
                &baseline_bridges,
            )?;
            total_runs_used += 1;

            // Reconcile index after run to observe live & quarantined Star counts.
            let mut h = open_sky_index(&sky_dir, &project_id)
                .map_err(|e| format!("open index after {step_id}: {e:?}"))?;
            let g = rebuild_index(&mut h, &repo_dir, &branch_now, &r0_head)
                .map_err(|e| format!("rebuild after {step_id}: {e:?}"))?;
            let _ = reconcile_pending_embeddings(
                &h,
                &g,
                &pin,
                &mut WordPieceTokenCounter,
                &mut ollama_check,
            );
            let rows =
                read_generation_rows(&h, &g).map_err(|e| format!("rows after {step_id}: {e:?}"))?;
            let quarantined = read_quarantined_stars(&h, &g)
                .map_err(|e| format!("quarantined after {step_id}: {e:?}"))?;
            let mut run_obj = run_json;
            run_obj["live_stars_after_run"] = json!(rows.stars.len());
            run_obj["verified_stars_after_run"] = json!(
                rows.stars
                    .iter()
                    .filter(|s| s.state == StarState::Verified)
                    .count()
            );
            run_obj["quarantined_stars_after_run"] = json!(quarantined.len());
            eprintln!(
                "[sky_real_repo] Finished {step_id}: status={} accepted={} refused={} live={} verified={} quarantined={}",
                run_obj["status"],
                run_obj["stars_accepted"],
                run_obj["stars_refused"],
                rows.stars.len(),
                run_obj["verified_stars_after_run"],
                quarantined.len()
            );

            let hit_quota = run_obj["quota_exhausted_signal"].as_bool().unwrap_or(false)
                && run_obj["status"].as_str() != Some("done");
            runs_report.push(run_obj);
            if hit_quota {
                quota_stopped = true;
                eprintln!("[sky_real_repo] Quota exhausted; stopping per 5-Q13.");
                break;
            }
        }
    }

    // Shut down job worker cleanly before search evaluation & Git replay.
    stop.cancel();
    service.cancel_all_active_jobs();
    runtime.block_on(async {
        let _ = tokio::time::timeout(Duration::from_secs(30), worker).await;
    });
    runtime.shutdown_timeout(Duration::from_secs(10));

    // 6. Final R0 rebuild + real Ollama embedding reconciliation + coverage + 20 frozen questions!
    let mut handle =
        open_sky_index(&sky_dir, &project_id).map_err(|e| format!("open final R0 index: {e:?}"))?;
    let final_r0_gen = rebuild_index(&mut handle, &repo_dir, &branch_now, &r0_head)
        .map_err(|e| format!("rebuild final R0: {e:?}"))?;
    reconcile_pending_embeddings(
        &handle,
        &final_r0_gen,
        &pin,
        &mut WordPieceTokenCounter,
        &mut ollama_check,
    )
    .map_err(|e| format!("reconcile final R0 embeddings: {e:?}"))?;
    let final_r0_rows = read_generation_rows(&handle, &final_r0_gen)
        .map_err(|e| format!("read final R0 rows: {e:?}"))?;
    let final_r0_quarantined = read_quarantined_stars(&handle, &final_r0_gen)
        .map_err(|e| format!("read final R0 quarantined: {e:?}"))?;

    let coverage_with_migrations = compute_coverage_json(&final_r0_rows, false);
    let coverage_without_migrations = compute_coverage_json(&final_r0_rows, true);

    // Collect up to 5 sanitized text-only Star examples (NO fp, NO code snippets!).
    let star_examples_text_only: Vec<Value> = final_r0_rows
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

    // Evaluate the 20 frozen questions in `project` scope with real Ollama!
    let source = SearchSource::load(
        &handle,
        &final_r0_gen,
        Some(repo_dir.clone()),
        Vec::new(),
        Vec::new(),
    )
    .map_err(|e| format!("SearchSource::load: {e:?}"))?;
    let search_cfg = default_search_config();
    let mut q_results = Vec::new();
    let mut answerable_count = 0usize;
    let mut file_hit_5 = 0usize;
    let mut file_hit_10 = 0usize;
    let mut sym_hit_5 = 0usize;
    let mut sym_hit_10 = 0usize;
    let mut sym_eligible = 0usize;
    let mut unanswerable_count = 0usize;
    let mut unanswerable_refusals = 0usize;
    let mut unanswerable_max_sims = Vec::new();
    let mut q_latencies_ms = Vec::new();

    for q in &questions_file.questions {
        let t0 = Instant::now();
        let req = SearchRequest {
            queries: vec![SearchQuery::Project {
                query: q.question.clone(),
            }],
        };
        let q_embs = embed_search_queries(&req, Some(&mut ollama_check))
            .map_err(|e| format!("embed query {}: {e:?}", q.id))?;
        let host_ctx = HostSearchContext {
            project_id: project_id.clone(),
            branch_ref: branch_now.clone(),
            head_oid: r0_head.clone(),
            execution_id: format!("eval-{}", q.id),
            active_feature_constellation: None,
            required_context_paths: Vec::new(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        };
        let budget = SearchBudget { used: 1, limit: 10 };
        let ablations = SearchAblations::default();
        let resp = execute_search(&SearchInputs {
            context: &host_ctx,
            request: &req,
            sources: std::slice::from_ref(&source),
            config: &search_cfg,
            ablations,
            query_vectors: &q_embs,
            budget,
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
            answerable_count += 1;
            let exp_path = q.expected_path.as_deref().unwrap_or("");
            let fh5 = delivered_paths.iter().take(5).any(|p| p == exp_path);
            let fh10 = delivered_paths.iter().take(10).any(|p| p == exp_path);
            if fh5 {
                file_hit_5 += 1;
            }
            if fh10 {
                file_hit_10 += 1;
            }
            let (sh5, sh10) = if let Some(exp_sym) = q.expected_symbol.as_deref() {
                sym_eligible += 1;
                let sym_matches = |got: &str| {
                    let base = got.split('(').next().unwrap_or(got);
                    base == exp_sym
                        || base.ends_with(&format!(".{exp_sym}"))
                        || base.starts_with(&format!("{exp_sym}."))
                        || base.contains(&format!(".{exp_sym}."))
                };
                let s5 = delivered_syms
                    .iter()
                    .take(5)
                    .any(|s| s.as_deref().is_some_and(sym_matches));
                let s10 = delivered_syms
                    .iter()
                    .take(10)
                    .any(|s| s.as_deref().is_some_and(sym_matches));
                if s5 {
                    sym_hit_5 += 1;
                }
                if s10 {
                    sym_hit_10 += 1;
                }
                (Some(s5), Some(s10))
            } else {
                (None, None)
            };
            q_results.push(json!({
                "id": q.id,
                "region": q.region,
                "answerable": true,
                "expected_path": q.expected_path,
                "expected_symbol": q.expected_symbol,
                "delivered_count": group.stars.len(),
                "delivered_paths": delivered_paths,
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
                "refused": refused,
                "delivered_count": group.stars.len(),
                "max_delivered_score": max_sim,
                "latency_ms": ms,
            }));
        }
    }
    drop(handle);

    // 7. Real robustness replay `R0 -> HEAD` on `l5-replay` via `4g` Git arrival (`5-Q13`).
    // Capture every verified primary coordinate at R0 (star_id -> (path, symbol, orig_line)).
    let mut r0_anchors: Vec<(String, String, Option<String>, u32)> = Vec::new();
    for star in &final_r0_rows.stars {
        if star.state != StarState::Verified {
            continue;
        }
        if let Some(primary) = star.coordinates.iter().find(|c| c.is_primary)
            && let (Some(path), Some(line)) = (primary.path.as_ref(), primary.line)
        {
            r0_anchors.push((
                star.id.0.clone(),
                path.clone(),
                primary
                    .resolved_symbol
                    .clone()
                    .or_else(|| primary.symbol.clone()),
                line,
            ));
        }
    }

    let app = sky_app(service.database_path());
    app.attach_persistence(service.clone());
    app.ensure_project(&project_id, &repo_dir)
        .map_err(|e| format!("ensure_project before replay: {e:?}"))?;

    let commits_to_replay_raw = git_ok(
        &repo_dir,
        &[
            "rev-list",
            "--first-parent",
            "--reverse",
            &format!("{}..{}", questions_file.r0_commit, questions_file.branch),
        ],
    )?;
    let commits_to_replay: Vec<String> = commits_to_replay_raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();

    let mut current_oid = r0_head.clone();
    let mut replay_steps = Vec::new();
    let mut total_unchanged_verified = 0usize;
    let mut total_correct_relocations = 0usize;
    let mut total_wrong_relocations = 0usize;
    let mut total_justified_stale = 0usize;
    let mut total_unjustified_stale = 0usize;
    let mut stage2_recoverable_stale = 0usize;

    for target_commit in &commits_to_replay {
        git_ok(&repo_dir, &["merge", "--ff-only", target_commit])?;
        let mut watchers = NoopWatchers;
        let mut notifier = CollectingNotifier(Vec::new());
        let arrival = app
            .reconcile_external_head_change(
                &project_id,
                &repo_dir,
                &branch_now,
                &current_oid,
                &mut watchers,
                &mut notifier,
            )
            .map_err(|e| format!("reconcile_external_head_change {target_commit}: {e:?}"))?;

        let h = open_sky_index(&sky_dir, &project_id)
            .map_err(|e| format!("open index replay {target_commit}: {e:?}"))?;
        let g = active_generation_for_branch(&h, &branch_now)
            .map_err(|e| format!("active gen replay {target_commit}: {e:?}"))?
            .ok_or("no active gen after replay")?;
        let rows = read_generation_rows(&h, &g)
            .map_err(|e| format!("rows replay {target_commit}: {e:?}"))?;
        let star_map: BTreeMap<&str, &ikore_sky::index::SnapshotStar> =
            rows.stars.iter().map(|s| (s.id.0.as_str(), s)).collect();

        let mut step_unchanged = 0usize;
        let mut step_correct_reloc = 0usize;
        let mut step_wrong_reloc = 0usize;
        let mut step_justified_stale = 0usize;
        let mut step_unjustified_stale = 0usize;
        let mut step_stage2_rec = 0usize;
        let mut step_notable = Vec::new();

        for (star_id, path, orig_sym, orig_line) in &r0_anchors {
            let expected_line = blame_reverse_expected(
                &repo_dir,
                &questions_file.r0_commit,
                target_commit,
                path,
                *orig_line,
            )?;
            let Some(star) = star_map.get(star_id.as_str()) else {
                continue;
            };
            let primary = star.coordinates.iter().find(|c| c.is_primary);
            let actual_state = primary.map(|c| c.state);
            let actual_line = primary.and_then(|c| c.line);

            match (expected_line, actual_state, actual_line) {
                (Some(exp_ln), Some(CoordinateState::Verified), Some(act_ln))
                    if act_ln == exp_ln =>
                {
                    if exp_ln != *orig_line {
                        step_correct_reloc += 1;
                        step_notable.push(json!({
                            "star_id": star_id,
                            "path": path,
                            "classification": "correct_relocation",
                            "orig_line": orig_line,
                            "expected_line": exp_ln,
                            "actual_line": act_ln,
                        }));
                    } else {
                        step_unchanged += 1;
                    }
                }
                (Some(exp_ln), Some(CoordinateState::Verified), Some(act_ln)) => {
                    step_wrong_reloc += 1;
                    step_notable.push(json!({
                        "star_id": star_id,
                        "path": path,
                        "classification": "wrong_relocation",
                        "orig_line": orig_line,
                        "expected_line": exp_ln,
                        "actual_line": act_ln,
                    }));
                }
                (None, Some(CoordinateState::Verified), Some(act_ln)) => {
                    // Line was modified/deleted by git blame --reverse, yet Sky resolved verified!
                    step_wrong_reloc += 1;
                    step_notable.push(json!({
                        "star_id": star_id,
                        "path": path,
                        "classification": "wrong_relocation_on_deleted_or_modified_line",
                        "orig_line": orig_line,
                        "actual_line": act_ln,
                    }));
                }
                (None, Some(CoordinateState::Stale), _) => {
                    step_justified_stale += 1;
                    // Check if the enclosing symbol still exists in this commit (Stage-2 recoverable, C40).
                    let recoverable = if let Some(sym) = orig_sym.as_deref() {
                        fs::read_to_string(repo_dir.join(path))
                            .ok()
                            .and_then(|src| {
                                extract_symbols(
                                    &repo_dir,
                                    path,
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
                        "star_id": star_id,
                        "path": path,
                        "classification": "justified_stale",
                        "orig_line": orig_line,
                        "stage2_recoverable_c40": recoverable,
                    }));
                }
                (Some(exp_ln), Some(CoordinateState::Stale), _) => {
                    step_unjustified_stale += 1;
                    step_stage2_rec += 1;
                    step_notable.push(json!({
                        "star_id": star_id,
                        "path": path,
                        "classification": "unjustified_stale",
                        "orig_line": orig_line,
                        "expected_line": exp_ln,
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

    let any_token_exposed = runs_report.iter().any(|r| {
        r["token_exposed_in_argv_or_output"]
            .as_bool()
            .unwrap_or(true)
    });
    let any_residual_bridge = runs_report.iter().any(|r| {
        !r["residual_bridge_pids"]
            .as_array()
            .is_some_and(Vec::is_empty)
    });
    let total_accepted_stars: usize = runs_report
        .iter()
        .map(|r| r["stars_accepted"].as_u64().unwrap_or(0) as usize)
        .sum();
    let accepted_code_stars: usize = final_r0_rows
        .stars
        .iter()
        .filter(|s| !matches!(s.kind, StarKind::Decision | StarKind::Glossary))
        .count();
    let accepted_code_stars_concrete_verified: usize = final_r0_rows
        .stars
        .iter()
        .filter(|s| !matches!(s.kind, StarKind::Decision | StarKind::Glossary))
        .filter(|s| {
            s.state == StarState::Verified
                && s.coordinates.iter().any(|c| {
                    c.is_primary && c.state == CoordinateState::Verified && c.path.is_some()
                })
        })
        .count();
    let acceptance = evaluate_real_repo_acceptance(&RealRepoAcceptanceInput {
        runs_executed: total_runs_used,
        total_accepted_stars,
        accepted_code_stars,
        accepted_code_stars_concrete_verified,
        r0_verified_anchors: r0_anchors.len(),
        commits_replayed: commits_to_replay.len(),
        replay_aborted: false,
        total_wrong_relocations,
        any_token_exposed,
        any_residual_bridge,
    });

    let report = json!({
        "decision": ["5-Q13", "5-Q12(5)", "C40"],
        "repository": questions_file.repository,
        "branch": questions_file.branch,
        "first_parent_total_commits": questions_file.first_parent_total_commits,
        "r0_position": questions_file.r0_position,
        "r0_commit": questions_file.r0_commit,
        "head_commit": questions_file.head_commit,
        "model_ollama": pin.tag,
        "model_digest": model_digest,
        "csharp_profile_5_5_item4": {
            "csproj_target_framework": "net8.0",
            "detected_versions": cs_detected_versions,
            "in_supported_range": cs_detected_versions.contains("12"),
            "eligible_cs_files": cs_eligible_files,
            "fallback_files": cs_fallback_files,
            "fallback_rate": cs_fallback_rate,
            "extracted_symbols": cs_extracted_symbols,
        },
        "open_rebuild_5_q12_5": {
            "samples_ms": open_rebuild_ms,
            "p50_ms": percentile(&open_rebuild_ms, 50),
            "p95_ms": percentile(&open_rebuild_ms, 95),
            "exceeds_2s": percentile(&open_rebuild_ms, 95).is_some_and(|v| v > 2_000.0),
        },
        "skeleton_of_r14_r16": skeleton_notes,
        "ss_r11_at_r0": ss_r11_at_r0,
        "scale_parameters_at_r0": scale_params_at_r0,
        "claude_runs": {
            "budget_max": 6,
            "runs_used": total_runs_used,
            "quota_stopped": quota_stopped,
            "total_stars_accepted": total_accepted_stars,
            "final_r0_live_stars": final_r0_rows.stars.len(),
            "final_r0_verified_stars": final_r0_rows.stars.iter().filter(|s| s.state == StarState::Verified).count(),
            "final_r0_quarantined_stars": final_r0_quarantined.len(),
            "final_r0_constellations": final_r0_rows.constellations.len(),
            "any_token_exposed": any_token_exposed,
            "any_residual_bridge": any_residual_bridge,
            "runs": runs_report,
        },
        "coverage": {
            "with_migrations": coverage_with_migrations,
            "without_migrations": coverage_without_migrations,
        },
        "star_examples_text_only_max5": star_examples_text_only,
        "frozen_questions_project_scope": {
            "total": questions_file.questions.len(),
            "answerable": answerable_count,
            "file_hit_at_5": file_hit_5,
            "file_hit_at_5_rate": if answerable_count > 0 { file_hit_5 as f64 / answerable_count as f64 } else { 0.0 },
            "file_hit_at_10": file_hit_10,
            "file_hit_at_10_rate": if answerable_count > 0 { file_hit_10 as f64 / answerable_count as f64 } else { 0.0 },
            "symbol_eligible": sym_eligible,
            "symbol_hit_at_5": sym_hit_5,
            "symbol_hit_at_5_rate": if sym_eligible > 0 { sym_hit_5 as f64 / sym_eligible as f64 } else { 0.0 },
            "symbol_hit_at_10": sym_hit_10,
            "symbol_hit_at_10_rate": if sym_eligible > 0 { sym_hit_10 as f64 / sym_eligible as f64 } else { 0.0 },
            "unanswerable": unanswerable_count,
            "unanswerable_refusals": unanswerable_refusals,
            "unanswerable_refusal_rate": if unanswerable_count > 0 { unanswerable_refusals as f64 / unanswerable_count as f64 } else { 0.0 },
            "unanswerable_max_delivered_scores": unanswerable_max_sims,
            "latency_p50_ms": percentile(&q_latencies_ms, 50),
            "latency_p95_ms": percentile(&q_latencies_ms, 95),
            "per_question": q_results,
        },
        "git_replay_r0_to_head": {
            "r0_verified_anchors": r0_anchors.len(),
            "commits_replayed": commits_to_replay.len(),
            "total_unchanged_verified": total_unchanged_verified,
            "total_correct_relocations": total_correct_relocations,
            "total_wrong_relocations": total_wrong_relocations,
            "total_justified_stale": total_justified_stale,
            "total_unjustified_stale": total_unjustified_stale,
            "stage2_recoverable_stale_c40": stage2_recoverable_stale,
            "acceptance_zero_wrong_relocations_status": acceptance.zero_wrong_relocations_replay,
            "steps": replay_steps,
        },
        "acceptance_summary": acceptance,
    });

    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&output_path, serde_json::to_string_pretty(&report)?)?;
    println!("Wrote {}", output_path.display());
    Ok(())
}
