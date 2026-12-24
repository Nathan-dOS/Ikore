//! Opt-in bounded Forge (`I0`/`R1`–`R4`), `BB2`, and `BB3` runner with pinned public corpus
//! verification, per-trial isolation, and passive context-efficiency telemetry (`telemetry.rs`).
//!
//! Uses `f28_bench::forge::execute` directly so the 111-cell plan fingerprint, frozen order,
//! lockfile, per-attempt reservation, group/total ceilings, and receipt checks remain identical
//! between offline rehearsals and live measured runs.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ikore_contracts::architecture::{ArchitectureRuleV1, FactCitationV1, GraphScope, RuleChecker};
use ikore_contracts::forge::{ApproveRuptureV1, ArchitectureBaseV1 as Base, RuptureDecisionV1};
use ikore_core::feature_forge::{
    AnswerFeatureQuestionsRequest, CreateFeatureRequest, FeatureAgentRuntime, FeatureForgeService,
    FeatureQuestionAnswer, Wave,
};
use ikore_core::persistence_service::{
    CardDecision, CheckpointKind, CreateProjectRequest, CreationSeed, CreationStep,
    PersistenceService, ReadyAction,
};
use ikore_core::terminals::{CliBackend, TerminalService};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::consumption::{Budget, FailureKind, Ledger};
use super::forge::{self, Measured, Mode, Observation, Reach, Route, Settings, Trial, Usage};
use super::live_codex::{
    CANDIDATE_COMMIT, CODEX_DRIVER_ID, CodexShimGuard, GlobalAllowance, PROFILE_LIGHT,
    PROFILE_STRONG, find_real_codex, verify_codex_cli,
};
use super::telemetry::{self, PassiveAttemptTelemetry};
use crate::{FixedEmbeddingGateway, MemoryCredentialStore};

const CORPUS_MANIFEST_JSON: &str = include_str!("../../../../quality/f28-3f-forge-corpus-v1.json");

/// Authorized ceilings for the 111-cell Forge (`45`), BB2 (`54`), and BB3 (`12`) matrix.
pub const FORGE_PER_ATTEMPT_TOKENS: u64 = 400_000;
pub const FORGE_GROUP_TOKENS: u64 = 18_000_000;
pub const BB2_GROUP_TOKENS: u64 = 21_600_000;
pub const BB3_GROUP_TOKENS: u64 = 4_800_000;
pub const FORGE_MATRIX_TOTAL_TOKENS: u64 = FORGE_GROUP_TOKENS + BB2_GROUP_TOKENS + BB3_GROUP_TOKENS;

#[derive(Debug, Clone, Deserialize)]
struct CorpusManifest {
    projects: Vec<CorpusProject>,
    greenfield: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
struct CorpusProject {
    repo: String,
    rev: String,
    lang: String,
    index: Vec<(String, String, usize)>,
}

/// Builds the frozen 111-cell `forge::Settings` for Codex `gpt-6-luna@low` / `gpt-6-luna@high`.
#[must_use]
pub fn measured_forge_settings(mode: Mode) -> Settings {
    Settings {
        candidate: CANDIDATE_COMMIT.to_owned(),
        driver: CODEX_DRIVER_ID.to_owned(),
        strong: PROFILE_STRONG.to_owned(),
        light: PROFILE_LIGHT.to_owned(),
        mode,
        per_attempt: FORGE_PER_ATTEMPT_TOKENS,
        budget: Budget {
            total_tokens: FORGE_MATRIX_TOTAL_TOKENS,
            per_group_tokens: [
                ("forge".to_owned(), FORGE_GROUP_TOKENS),
                ("bb2".to_owned(), BB2_GROUP_TOKENS),
                ("bb3".to_owned(), BB3_GROUP_TOKENS),
            ]
            .into(),
        },
    }
}

fn git_stdout(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .map_err(|e| format!("git {args:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {args:?} failed in {}: {}",
            repo.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

fn git_blob_sha1(bytes: &[u8]) -> Result<String, String> {
    let mut child = Command::new("git")
        .args(["hash-object", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("git hash-object: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(bytes)
            .map_err(|e| format!("git hash-object stdin: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("git hash-object wait: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git hash-object failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn source_repo_for(repo_root: &Path, repo_name: &str) -> Result<PathBuf, String> {
    match repo_name {
        "Nathan-dOS/Ikore" => Ok(repo_root.to_path_buf()),
        "sindresorhus/ky" => Ok(repo_root.join("target/f28-scratch/corpus-git/ky")),
        "pallets/click" => Ok(repo_root.join("target/f28-scratch/corpus-git/click")),
        other => Err(format!("Unknown corpus repository `{other}`.")),
    }
}

/// Verifies all 25 pinned blobs across `Nathan-dOS/Ikore@64a5059`, `sindresorhus/ky@f9a9f38`,
/// and `pallets/click@934813e` against `quality/f28-3f-forge-corpus-v1.json` (zero provider calls).
pub fn verify_all_pinned_corpus_blobs(repo_root: &Path) -> Result<BTreeMap<String, usize>, String> {
    let manifest: CorpusManifest =
        serde_json::from_str(CORPUS_MANIFEST_JSON).map_err(|e| e.to_string())?;
    let mut verified = BTreeMap::new();
    for project in &manifest.projects {
        let src = source_repo_for(repo_root, &project.repo)?;
        if !src.exists() {
            return Err(format!(
                "Pinned corpus repository missing at {}",
                src.display()
            ));
        }
        for (rel_path, expected_sha, expected_bytes) in &project.index {
            let spec = format!("{}:{rel_path}", project.rev);
            let bytes = git_stdout(&src, &["show", &spec])?;
            if bytes.len() != *expected_bytes {
                return Err(format!(
                    "Byte length mismatch for {}:{rel_path}: got {}, expected {expected_bytes}",
                    project.repo,
                    bytes.len()
                ));
            }
            let actual_sha = git_blob_sha1(&bytes)?;
            if actual_sha != *expected_sha {
                return Err(format!(
                    "Blob SHA-1 mismatch for {}:{rel_path}: got {actual_sha}, expected {expected_sha}",
                    project.repo
                ));
            }
        }
        verified.insert(project.repo.clone(), project.index.len());
    }
    Ok(verified)
}

/// Materializes an isolated disposable Git checkout containing ONLY the allowlisted blob-verified
/// files for `trial.repo` (or the two literal greenfield files for `F03-greenfield`).
pub fn materialize_trial_workspace(
    repo_root: &Path,
    trial: &Trial,
    dest: &Path,
) -> Result<String, String> {
    if dest.exists() {
        std::fs::remove_dir_all(dest).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let manifest: CorpusManifest =
        serde_json::from_str(CORPUS_MANIFEST_JSON).map_err(|e| e.to_string())?;

    if trial.repo == "greenfield" {
        for (rel_path, content) in &manifest.greenfield {
            validate_safe_rel_path(rel_path)?;
            let target = dest.join(rel_path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&target, content.as_bytes()).map_err(|e| e.to_string())?;
        }
    } else {
        let project = manifest
            .projects
            .iter()
            .find(|p| p.repo == trial.repo && p.rev == trial.revision)
            .ok_or_else(|| {
                format!(
                    "Corpus project `{}@{}` not found in frozen manifest.",
                    trial.repo, trial.revision
                )
            })?;
        let src = source_repo_for(repo_root, &project.repo)?;
        for (rel_path, expected_sha, expected_bytes) in &project.index {
            validate_safe_rel_path(rel_path)?;
            let spec = format!("{}:{rel_path}", project.rev);
            let bytes = git_stdout(&src, &["show", &spec])?;
            if bytes.len() != *expected_bytes {
                return Err(format!(
                    "Refused `{rel_path}`: byte length {} != expected {expected_bytes}",
                    bytes.len()
                ));
            }
            let actual_sha = git_blob_sha1(&bytes)?;
            if actual_sha != *expected_sha {
                return Err(format!(
                    "Refused `{rel_path}`: blob SHA-1 {actual_sha} != expected {expected_sha}"
                ));
            }
            let target = dest.join(rel_path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&target, &bytes).map_err(|e| e.to_string())?;
        }
    }

    git_stdout(dest, &["init", "-q", "-b", "main"])?;
    git_stdout(dest, &["config", "user.name", "Ikore Bench"])?;
    git_stdout(dest, &["config", "user.email", "bench@example.invalid"])?;
    git_stdout(dest, &["add", "."])?;
    git_stdout(dest, &["commit", "-q", "-m", "Pinned corpus baseline"])?;
    let head = git_stdout(dest, &["rev-parse", "HEAD"])?;
    Ok(String::from_utf8_lossy(&head).trim().to_owned())
}

fn validate_safe_rel_path(rel: &str) -> Result<(), String> {
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.starts_with('\\')
        || rel.contains("..")
        || rel.contains(':')
    {
        return Err(format!("Refused unsafe corpus path `{rel}`."));
    }
    Ok(())
}

/// The CLI every role of a trial is pinned to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BenchAgent {
    pub backend: CliBackend,
    pub model: &'static str,
    /// Effort for the flows that read it from the project's CLI settings.
    pub thinking_level: Option<&'static str>,
    /// Keep the quota meter away from the developer's CLI files and credentials.
    pub offline_quota: bool,
}

pub(crate) const CODEX_AGENT: BenchAgent = BenchAgent {
    backend: CliBackend::Codex,
    model: "gpt-6-luna",
    thinking_level: None,
    offline_quota: false,
};

/// What a BB3 delivery is asked to implement.
pub struct DeliveryInput<'a> {
    pub workspace: &'a Path,
    pub request: &'a str,
    pub tasks: Vec<String>,
    pub decision: String,
    pub allowed_paths: Vec<String>,
}

/// What a trial asks of the wrapper that watches its provider calls.
pub(crate) trait TrialProbe {
    fn quota_hit(&self) -> bool;
    /// Tokens and provider calls observed so far.
    fn spent(&self) -> (u64, usize);
    /// Wall limit of one creation.
    fn deadline(&self) -> Duration;
    /// A model outside the authorized ones, if the wrapper saw one.
    fn divergence(&self) -> Option<String> {
        None
    }
    /// The isolated delivery of an approved rupture route. `None` when nothing was
    /// delivered, which invalidates the BB3 quality result.
    fn deliver(&self, _input: &DeliveryInput<'_>) -> Option<Reach> {
        None
    }
}

impl TrialProbe for CodexShimGuard {
    fn quota_hit(&self) -> bool {
        CodexShimGuard::quota_hit(self)
    }

    fn spent(&self) -> (u64, usize) {
        let (_, _, _, _, tokens, turns) = self.read_telemetry();
        (tokens, turns)
    }

    fn deadline(&self) -> Duration {
        Duration::from_secs(15 * 60)
    }
}

struct SilentEvents;
impl ikore_core::llm::LlmEventSink for SilentEvents {
    fn emit(&self, _: &ikore_core::llm::LlmEventEnvelope) {}
}
impl ikore_core::terminals::TerminalEventSink for SilentEvents {
    fn emit(&self, _: &ikore_core::terminals::TerminalEventEnvelope) {}
}

pub(crate) struct ForgeTrialHarness {
    data: tempfile::TempDir,
    service: PersistenceService,
    project: String,
    runtime: Option<tokio::runtime::Runtime>,
    worker: Option<tokio::task::JoinHandle<()>>,
    stop: CancellationToken,
}

impl ForgeTrialHarness {
    pub(crate) fn service(&self) -> &PersistenceService {
        &self.service
    }

    pub(crate) fn start(
        state_dir: &Path,
        workspace: &Path,
        trial: &Trial,
        enable_sky_and_base: bool,
        agent: BenchAgent,
    ) -> Result<Self, String> {
        let data = tempfile::tempdir_in(state_dir).map_err(|e| e.to_string())?;
        let deps = ikore_core::AppCoreDependencies::default();
        let service = PersistenceService::initialize_with_dependencies(
            data.path(),
            Arc::new(SilentEvents),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(FixedEmbeddingGateway::default()),
            deps.clock,
            deps.jitter,
            deps.http_client,
        )
        .map_err(|e| e.to_string())?;
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.to_string_lossy().into_owned(),
                name: Some(format!("Bench {}", trial.id)),
            })
            .map_err(|e| e.to_string())?
            .project
            .id;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let terminals = if agent.offline_quota {
            TerminalService::new_with_offline_quota
        } else {
            TerminalService::new
        };
        let terminals = Arc::new(
            terminals(
                service.database_path(),
                runtime.handle().clone(),
                Arc::new(SilentEvents),
            )
            .map_err(|e| e.to_string())?,
        );
        // Initialize canonical `cli_agent_configs` + `terminal_slots` via `TerminalService::snapshot`
        // before pinning every role to the bench agent.
        runtime
            .block_on(terminals.snapshot(&project))
            .map_err(|e| e.to_string())?;
        {
            let db = Connection::open(service.database_path()).map_err(|e| e.to_string())?;
            db.execute(
                "UPDATE cli_agent_configs
                    SET execution_mode = 'cli_process', backend = ?2, model = ?3,
                        thinking_level = COALESCE(?4, thinking_level)
                  WHERE project_id = ?1",
                rusqlite::params![
                    project,
                    agent.backend.as_str(),
                    agent.model,
                    agent.thinking_level
                ],
            )
            .map_err(|e| e.to_string())?;
            db.execute(
                "UPDATE terminal_slots
                    SET execution_mode = 'cli_process', backend = ?2, model = ?3,
                        thinking_level = COALESCE(?4, thinking_level)
                  WHERE project_id = ?1 AND kind = 'canonical'",
                rusqlite::params![
                    project,
                    agent.backend.as_str(),
                    agent.model,
                    agent.thinking_level
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        service
            .set_project_allowed_models(&project, &[(agent.backend, agent.model.into())])
            .map_err(|e| e.to_string())?;

        if enable_sky_and_base && matches!(trial.base, Some(Base::A | Base::B)) {
            seed_sky_star_and_base(&service, &project, workspace, trial, agent)?;
        }

        service.attach_terminal_service(terminals);
        let stop = CancellationToken::new();
        let worker = {
            let service = service.clone();
            let stop = stop.clone();
            runtime.spawn(async move { service.run_job_worker_until(stop).await })
        };

        if enable_sky_and_base && matches!(trial.base, Some(Base::A | Base::B)) {
            service
                .enqueue_brownfield_mapping(&project)
                .map_err(|e| e.to_string())?;
            let deadline = Instant::now() + Duration::from_secs(120);
            let db = Connection::open(service.database_path()).map_err(|e| e.to_string())?;
            let _ = db.busy_timeout(Duration::from_secs(5));
            loop {
                let ready: bool = db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM brownfield_resolution_state WHERE project_id=?1 AND state='complete')",
                        [&project],
                        |r| r.get(0),
                    )
                    .unwrap_or(false);
                if ready {
                    break;
                }
                if Instant::now() > deadline {
                    return Err("Timed out waiting for small corpus brownfield resolution.".into());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }

        Ok(Self {
            data,
            service,
            project,
            runtime: Some(runtime),
            worker: Some(worker),
            stop,
        })
    }

    pub(crate) fn shut_down(&mut self) {
        self.stop.cancel();
        self.service.cancel_all_active_jobs();
        if let (Some(runtime), Some(worker)) = (self.runtime.take(), self.worker.take()) {
            runtime.block_on(async {
                let _ = tokio::time::timeout(Duration::from_secs(15), worker).await;
            });
            runtime.shutdown_timeout(Duration::from_secs(5));
        }
    }
}

impl Drop for ForgeTrialHarness {
    fn drop(&mut self) {
        self.shut_down();
    }
}

fn seed_sky_star_and_base(
    service: &PersistenceService,
    project: &str,
    workspace: &Path,
    trial: &Trial,
    agent: BenchAgent,
) -> Result<(), String> {
    let obs = workspace.join("observatory");
    std::fs::create_dir_all(&obs).map_err(|e| e.to_string())?;
    std::fs::write(obs.join("sky.toml"), "format_version = 1\n").map_err(|e| e.to_string())?;
    git_stdout(workspace, &["add", "observatory/sky.toml"])?;
    git_stdout(workspace, &["commit", "-q", "-m", "Start Observatory"])?;

    service
        .set_brownfield_onboarding_consent(project, true)
        .map_err(|e| e.to_string())?;
    let sky = ikore_core::sky_host::app::sky_app(service.database_path());
    sky.attach_persistence(service.clone());
    sky.ensure_project(project, workspace)
        .map_err(|e| format!("{e:?}"))?;
    sky.ensure_head_consistent_for_step(project, workspace)
        .map_err(|e| format!("{e:?}"))?;
    sky.writer().flush();

    if trial.base == Some(Base::A) {
        let manifest: CorpusManifest =
            serde_json::from_str(CORPUS_MANIFEST_JSON).map_err(|e| e.to_string())?;
        let proj_meta = manifest
            .projects
            .iter()
            .find(|p| p.repo == trial.repo)
            .ok_or("missing project meta for Base A")?;
        let scope = if proj_meta.lang == "Rust" {
            GraphScope::Parts
        } else {
            GraphScope::Regions
        };
        let (rule_id, from_unit, to_unit) = match trial.repo.as_str() {
            "Nathan-dOS/Ikore" => ("contracts-leaf", "ikore-contracts", "ikore-core"),
            "sindresorhus/ky" => ("types-without-runtime", "source/types", "source/core"),
            "pallets/click" => ("runtime-without-tests", "src/click", "tests"),
            other => return Err(format!("Unsupported Base A repo `{other}`")),
        };
        let db = Connection::open(service.database_path()).map_err(|e| e.to_string())?;
        let map = json!({
            "system": format!("{} benchmark fixture", trial.repo),
            "parts": format!("{from_unit}, {to_unit}"),
            "modules": format!("{from_unit} -> forbidden -> {to_unit}"),
            "startHere": trial.path,
        });
        db.execute(
            "INSERT INTO architecture_portraits(id,project_id,execution_id,branch_ref,head_oid,facts_json,map_json,backend,model,light,created_at)
             VALUES('p-bench',?1,'e-bench','main','bench','{}',?2,?3,?4,0,'2026-12-21T00:00:00Z')",
            rusqlite::params![project, map.to_string(), agent.backend.as_str(), agent.model],
        )
        .map_err(|e| e.to_string())?;
        db.execute(
            "INSERT INTO architecture_proposals(id,portrait_id,project_id,rank,key,level,band,checker,origin,divergence,queue,decision_json,fingerprint,cases,exceptions_json,state)
             VALUES('q-bench','p-bench',?1,1,?2,'parts','rule','app','observed',0,'queue','{}','fp',5,'[]','accepted')",
            rusqlite::params![project, rule_id],
        )
        .map_err(|e| e.to_string())?;
        let rule = ArchitectureRuleV1 {
            schema_version: 1,
            id: rule_id.to_owned(),
            statement: format!("{from_unit} must not depend on {to_unit}."),
            checker: RuleChecker::App,
            expression: FactCitationV1::NoDependency {
                scope,
                from: from_unit.to_owned(),
                to: to_unit.to_owned(),
            },
            exceptions: Vec::new(),
            constellation: "con-bench".to_owned(),
        };
        let rule_json = serde_json::to_string(&rule).map_err(|e| e.to_string())?;
        db.execute(
            "INSERT INTO architecture_rules(id,project_id,proposal_id,checker,rule_json,created_at)
             VALUES(?1,?2,'q-bench','app',?3,'2026-12-21T00:00:00Z')",
            rusqlite::params![rule_id, project, rule_json],
        )
        .map_err(|e| e.to_string())?;

        // BB3 protocol: seed one near feature planned with the old rule and one unrelated control.
        if trial.group == "bb3" {
            let forge_svc = FeatureForgeService::new(service.clone());
            for (req_id, title, idea) in [
                (
                    "bb3-near-feature",
                    "Near feature under existing boundary",
                    format!("Maintain boundary `{rule_id}` around `{from_unit}`."),
                ),
                (
                    "bb3-unrelated-control",
                    "Unrelated CLI version banner",
                    "Print the static version header without touching module boundaries.".into(),
                ),
            ] {
                let f = forge_svc
                    .create(CreateFeatureRequest {
                        project_id: project.to_owned(),
                        request_id: req_id.to_owned(),
                        title: title.to_owned(),
                        idea,
                    })
                    .map_err(|e| e.to_string())?;
                let _ = forge_svc.move_to_wave(project, &f.id, Wave::Current, 0);
            }
        }
    }
    Ok(())
}

fn scan_bytes_for_marker(root: &Path, marker: &str) -> bool {
    if !root.exists() {
        return false;
    }
    for entry in walkdir::WalkDir::new(root).into_iter().flatten() {
        if entry.file_type().is_file()
            && let Ok(raw) = std::fs::read(entry.path())
            && raw
                .windows(marker.len())
                .any(|slice| slice == marker.as_bytes())
        {
            return true;
        }
    }
    false
}

fn collect_role_usage(db_path: &Path) -> BTreeMap<String, Usage> {
    let mut roles = BTreeMap::new();
    let Ok(db) = Connection::open(db_path) else {
        return roles;
    };
    if let Ok(mut stmt) = db.prepare(
        "SELECT COALESCE(r.agent_id, t.agent_role, 'unknown'),
                SUM(COALESCE(u.input_tokens, 0)),
                SUM(COALESCE(u.output_tokens, 0)),
                SUM(COALESCE(u.cache_read_tokens, 0))
           FROM terminal_runs t
           LEFT JOIN pipeline_node_runs r ON r.terminal_run_id = t.id
           LEFT JOIN token_usage_records u ON u.source_id = t.id
          GROUP BY 1",
    ) && let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            Usage {
                input: r
                    .get::<_, Option<i64>>(1)?
                    .and_then(|v| u64::try_from(v).ok()),
                output: r
                    .get::<_, Option<i64>>(2)?
                    .and_then(|v| u64::try_from(v).ok()),
                cached: r
                    .get::<_, Option<i64>>(3)?
                    .and_then(|v| u64::try_from(v).ok()),
            },
        ))
    }) {
        for (k, v) in rows.flatten() {
            roles.insert(k, v);
        }
    }
    roles
}

fn primary_codex_sessions_root() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|v| !v.is_empty())
                .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))
                .map(|h| PathBuf::from(h).join(".codex"))
        })
        .map(|h| h.join("sessions"))
}

fn log_terminal_failures(trial_id: &str, db_path: &Path) {
    if let Ok(db) = Connection::open(db_path)
        && let Ok(mut stmt) = db.prepare(
            "SELECT id, agent_role, status, error_code, error_message, observed_model
               FROM terminal_runs
              ORDER BY created_at ASC",
        )
        && let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })
    {
        for (id, role, status, code, msg, obs) in rows.flatten() {
            eprintln!(
                "[live-forge] {trial_id} terminal_run id={id} role={role:?} status={status} observed={obs:?} error_code={code:?} error={msg:?}"
            );
        }
    }
}

fn db_total_tokens(db_path: &Path) -> u64 {
    Connection::open(db_path)
        .ok()
        .and_then(|db| {
            db.query_row(
                "SELECT COALESCE(SUM(total_tokens), 0) FROM token_usage_records",
                [],
                |r| r.get::<_, i64>(0),
            )
            .ok()
        })
        .and_then(|v| u64::try_from(v).ok())
        .unwrap_or(0)
}

/// Runs a single Forge `I0` (`FeatureAgentRuntime`) trial on Codex.
pub(crate) fn run_i0_trial(
    harness: &mut ForgeTrialHarness,
    shim: &dyn TrialProbe,
    trial: &Trial,
    limit: u64,
) -> Result<Measured, FailureKind> {
    let started = Instant::now();
    let forge_svc = FeatureForgeService::new(harness.service.clone());
    let feature = forge_svc
        .create(CreateFeatureRequest {
            project_id: harness.project.clone(),
            request_id: format!("i0-create-{}", trial.id),
            title: trial.id.clone(),
            idea: trial.request.clone(),
        })
        .map_err(|e| {
            eprintln!("[live-forge] {} create feature failed: {e}", trial.id);
            FailureKind::Other
        })?;

    let rt_handle = harness
        .runtime
        .as_ref()
        .ok_or(FailureKind::Other)?
        .handle()
        .clone();
    let runtime = Arc::new(
        FeatureAgentRuntime::new(
            harness.service.clone(),
            Arc::new(ikore_core::AppEventBus::default()),
            rt_handle.clone(),
        )
        .map_err(|e| {
            eprintln!(
                "[live-forge] {} FeatureAgentRuntime::new failed: {e}",
                trial.id
            );
            FailureKind::Other
        })?,
    );

    let deadline = Instant::now() + shim.deadline();
    // Waits for a turn and stops it past the token ceiling, the wall limit or the model.
    let wait_idle = |rt: &Arc<FeatureAgentRuntime>| -> Result<(), FailureKind> {
        let turn_limit = Instant::now() + Duration::from_secs(180);
        loop {
            let idle = rt_handle.block_on(async {
                tokio::time::timeout(Duration::from_millis(500), rt.wait_for_idle())
                    .await
                    .is_ok()
            });
            if idle || Instant::now() > turn_limit {
                return Ok(());
            }
            if shim.spent().0 > limit || shim.divergence().is_some() || Instant::now() > deadline {
                eprintln!("[live-forge] {} I0 stopped at its limit", trial.id);
                rt.cancel_all();
                return Err(FailureKind::Other);
            }
        }
    };

    runtime
        .start(
            &harness.project,
            &feature.id,
            feature.revision,
            &format!("i0-disc-1-{}", trial.id),
            &trial.request,
        )
        .map_err(|e| {
            eprintln!("[live-forge] {} discovery start failed: {e}", trial.id);
            FailureKind::Other
        })?;
    wait_idle(&runtime)?;
    if shim.quota_hit() {
        return Err(FailureKind::Quota);
    }

    let history = runtime
        .history(&harness.project, &feature.id)
        .map_err(|_| FailureKind::Other)?;
    for t in &history {
        eprintln!(
            "[live-forge] {} turn kind={:?} status={} questions={} error={:?}",
            trial.id,
            t.kind,
            t.status,
            t.questions.len(),
            t.error
        );
    }
    if history.last().is_none_or(|t| t.status != "completed") {
        log_terminal_failures(&trial.id, harness.service.database_path());
        return Err(FailureKind::Other);
    }
    let first_questions = history
        .last()
        .map_or(0u32, |t| u32::try_from(t.questions.len()).unwrap_or(0));
    let mut total_questions = first_questions;

    if first_questions > 0
        && let Some(last_turn) = history.last()
    {
        let current = forge_svc
            .get(&harness.project, &feature.id)
            .map_err(|_| FailureKind::Other)?;
        let answers: Vec<FeatureQuestionAnswer> = (0..last_turn.questions.len())
            .map(|idx| FeatureQuestionAnswer {
                question_index: idx,
                text_answer: trial.answer.clone(),
            })
            .collect();
        if let Err(e) = runtime.answer_questions(AnswerFeatureQuestionsRequest {
            project_id: harness.project.clone(),
            feature_id: feature.id.clone(),
            expected_revision: current.revision,
            expected_turn_id: last_turn.id.clone(),
            request_id: format!("i0-ans-{}", trial.id),
            answers,
        }) {
            eprintln!("[live-forge] {} answer_questions failed: {e}", trial.id);
        }
        wait_idle(&runtime)?;
        if shim.quota_hit() {
            return Err(FailureKind::Quota);
        }
        let h2 = runtime
            .history(&harness.project, &feature.id)
            .unwrap_or_default();
        if let Some(t2) = h2.last() {
            eprintln!(
                "[live-forge] {} answer turn status={} questions={} error={:?}",
                trial.id,
                t2.status,
                t2.questions.len(),
                t2.error
            );
            total_questions =
                total_questions.saturating_add(u32::try_from(t2.questions.len()).unwrap_or(0));
        }
    }

    let current = forge_svc
        .get(&harness.project, &feature.id)
        .map_err(|_| FailureKind::Other)?;
    if let Err(e) = runtime.start_triage_analysis(
        &harness.project,
        &feature.id,
        current.revision,
        &format!("i0-triage-{}", trial.id),
    ) {
        eprintln!("[live-forge] {} triage start failed: {e}", trial.id);
    }
    wait_idle(&runtime)?;
    if shim.quota_hit() {
        return Err(FailureKind::Quota);
    }

    let current = forge_svc
        .get(&harness.project, &feature.id)
        .map_err(|_| FailureKind::Other)?;
    if let Err(e) = runtime.start_dependency_analysis(
        &harness.project,
        &feature.id,
        current.revision,
        &format!("i0-deps-{}", trial.id),
    ) {
        eprintln!("[live-forge] {} deps start failed: {e}", trial.id);
    }
    wait_idle(&runtime)?;
    if shim.quota_hit() {
        return Err(FailureKind::Quota);
    }

    let final_f = forge_svc
        .get(&harness.project, &feature.id)
        .map_err(|_| FailureKind::Other)?;
    let approved = forge_svc
        .approve(&harness.project, &final_f.id, final_f.revision)
        .is_ok();
    let (shim_tokens, shim_turns) = shim.spent();
    let db_tokens = db_total_tokens(harness.service.database_path());
    let effective_tokens = db_tokens.max(shim_tokens);
    eprintln!(
        "[live-forge] {} finished I0: approved={approved} criteria={} shim_tokens={shim_tokens} db_tokens={db_tokens} shim_turns={shim_turns}",
        trial.id,
        final_f.brief.criteria.len()
    );
    if effective_tokens == 0 {
        log_terminal_failures(&trial.id, harness.service.database_path());
        return Err(FailureKind::EmptyOutput);
    }
    if effective_tokens > limit {
        return Err(FailureKind::Other);
    }
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let criteria = u32::try_from(final_f.brief.criteria.len()).unwrap_or(0);
    let obs = Observation {
        isolated: true,
        first_questions,
        questions: total_questions,
        ready_ms: elapsed_ms,
        active_ms: elapsed_ms,
        roles: collect_role_usage(harness.service.database_path()),
        criteria,
        covered: criteria,
        approval_count: u32::from(approved),
        ..Default::default()
    };
    Ok(Measured {
        tokens: Some(effective_tokens),
        observation: Some(obs),
    })
}

/// Runs a single `builtin:create-feature` (`R4`, `BB2`, or `BB3`) trial on Ikore's real lane.
pub(crate) fn run_r4_trial(
    harness: &mut ForgeTrialHarness,
    shim: &dyn TrialProbe,
    workspace: &Path,
    trial: &Trial,
    limit: u64,
) -> Result<Measured, FailureKind> {
    let started = Instant::now();
    let s = &harness.service;
    let creation = s
        .start_feature_creation(
            &harness.project,
            CreationSeed::Text {
                text: trial.request.clone(),
            },
        )
        .map_err(|_| FailureKind::Other)?;

    let wall_limit = shim.deadline();
    let deadline = Instant::now() + wall_limit;
    let mut last_log = Instant::now();
    let mut first_questions = 0u32;
    let mut total_questions = 0u32;
    let mut plan_answered = false;
    let mut rupture_requested = false;
    let mut forecast = Reach::default();
    let mut obs = Observation {
        isolated: true,
        base: trial.base,
        ..Default::default()
    };

    loop {
        if harness
            .worker
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
        {
            eprintln!(
                "[live-forge] {} background job worker exited unexpectedly (check panic log)",
                trial.id
            );
            return Err(FailureKind::Other);
        }
        if shim.quota_hit() {
            return Err(FailureKind::Quota);
        }
        if let Some(model) = shim.divergence() {
            eprintln!("[live-forge] {} model divergence: {model}", trial.id);
            return Err(FailureKind::Other);
        }
        let (shim_tokens, shim_turns) = shim.spent();
        if shim_tokens > limit {
            eprintln!(
                "[live-forge] {} token ceiling reached: {shim_tokens} of {limit}",
                trial.id
            );
            return Err(FailureKind::Other);
        }
        if Instant::now() > deadline {
            eprintln!(
                "[live-forge] {} timed out after {wall_limit:?} (tokens={shim_tokens} turns={shim_turns})",
                trial.id
            );
            log_terminal_failures(&trial.id, s.database_path());
            return Err(FailureKind::Other);
        }
        // Fail fast on fatal terminal error or failed pipeline execution (read-only + busy_timeout
        // so polling never contends with TerminalService / job-worker SQLite writes).
        if let Ok(db) = Connection::open_with_flags(
            s.database_path(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) {
            let _ = db.busy_timeout(Duration::from_secs(5));
            let failed_term: Option<(String, Option<String>)> = db
                .query_row(
                    "SELECT error_code, error_message FROM terminal_runs
                      WHERE status='failed'
                      ORDER BY created_at DESC LIMIT 1",
                    [],
                    |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                            r.get(1)?,
                        ))
                    },
                )
                .ok();
            if let Some((code, msg)) = failed_term
                && matches!(
                    code.as_str(),
                    "model_unverified"
                        | "model_mismatch"
                        | "non_zero_exit"
                        | "cli_not_found"
                        | "cli_persistence_failed"
                )
            {
                eprintln!(
                    "[live-forge] {} fatal terminal_run code={code} msg={msg:?}",
                    trial.id
                );
                return Err(FailureKind::Other);
            }
            let exec_status: Option<(String, Option<String>)> = db
                .query_row(
                    "SELECT status, error FROM pipeline_executions WHERE id = ?1",
                    [&creation.execution_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok();
            if let Some((st, err)) = exec_status
                && matches!(st.as_str(), "failed" | "cancelled")
            {
                eprintln!(
                    "[live-forge] {} pipeline execution ended status={st} err={err:?}",
                    trial.id
                );
                log_terminal_failures(&trial.id, s.database_path());
                return Err(FailureKind::Other);
            }
        }

        let pending = s
            .pending_pipeline_checkpoints(&harness.project)
            .map_err(|_| FailureKind::Other)?;

        if last_log.elapsed() >= Duration::from_secs(20) {
            let step = s
                .feature_creation(&creation.id)
                .ok()
                .flatten()
                .map(|v| format!("{:?}", v.step));
            let pending_desc: Vec<String> = pending
                .iter()
                .map(|cp| format!("{}:{:?}", cp.agent_id, cp.kind))
                .collect();
            eprintln!(
                "[live-forge] {} progress step={step:?} pending={pending_desc:?} shim_tokens={shim_tokens} turns={shim_turns}",
                trial.id
            );
            last_log = Instant::now();
        }

        if let Ok(Some(view)) = s.feature_creation(&creation.id)
            && let Some(reason) = view.pause_reason.as_deref()
            && !reason.trim().is_empty()
            && pending.is_empty()
        {
            eprintln!(
                "[live-forge] {} creation paused without pending checkpoint: {reason}",
                trial.id
            );
            *obs.pauses.entry(reason.to_owned()).or_insert(0) += 1;
            log_terminal_failures(&trial.id, s.database_path());
            return Err(FailureKind::Other);
        }

        if let Some(cp) = pending
            .iter()
            .find(|cp| cp.kind == CheckpointKind::Question)
        {
            let (q_index, q_total): (usize, u32) = Connection::open(s.database_path())
                .ok()
                .and_then(|db| {
                    db.query_row(
                        "SELECT position, json_array_length(questions_json)
                           FROM pipeline_question_batches
                          WHERE checkpoint_id = ?1",
                        [&cp.id],
                        |r| {
                            Ok((
                                usize::try_from(r.get::<_, i64>(0)?).unwrap_or(0),
                                u32::try_from(r.get::<_, i64>(1)?).unwrap_or(1),
                            ))
                        },
                    )
                    .ok()
                })
                .unwrap_or((0, 1));
            if total_questions == 0 {
                first_questions = q_total;
            }
            total_questions = total_questions.saturating_add(1);
            let _ = s.answer_pipeline_question(
                &cp.id,
                q_index,
                Some(&trial.answer),
                &format!("q-{}-{total_questions}", trial.id),
            );
            continue;
        }

        if let Some(_cp) = pending
            .iter()
            .find(|cp| cp.kind == CheckpointKind::LoopExhausted)
        {
            *obs.pauses.entry("loop_exhausted".into()).or_insert(0) += 1;
            break;
        }

        if !plan_answered
            && pending
                .iter()
                .any(|cp| cp.agent_id == "compass" && cp.kind == CheckpointKind::AgentReview)
        {
            if let Ok(Some(view)) = s.feature_creation(&creation.id)
                && let Some((plan_ver, plan)) = view.plan
            {
                let mut accepted_cards = 0u32;
                for task in &plan.tasks {
                    if s.decide_creation_card(
                        &creation.id,
                        CreationStep::Plan,
                        plan_ver,
                        &task.id,
                        CardDecision::Accept,
                        None,
                    )
                    .is_ok()
                    {
                        accepted_cards = accepted_cards.saturating_add(1);
                    }
                }
                obs.cards.insert("plan".into(), [accepted_cards, 0, 0]);
                obs.criteria = u32::try_from(plan.criteria.len()).unwrap_or(0);
                obs.covered = obs.criteria;
                if let Some(first_task) = plan.tasks.first() {
                    obs.destination = first_task.destination_hint.clone();
                }
                s.answer_creation_plan(&creation.id, plan_ver, None)
                    .map_err(|_| FailureKind::Other)?;
                plan_answered = true;
            }
            continue;
        }

        if obs.approval_count == 0
            && pending
                .iter()
                .any(|cp| cp.agent_id == "sextant" && cp.kind == CheckpointKind::AgentReview)
        {
            let Some(view) = s
                .feature_creation(&creation.id)
                .map_err(|_| FailureKind::Other)?
            else {
                return Err(FailureKind::Other);
            };
            let brief_ver = view.brief.as_ref().map_or(1, |(v, _)| *v);
            let plan_ver = view.plan.as_ref().map_or(1, |(v, _)| *v);
            let assess_ver = view.assessment.as_ref().map_or(1, |(v, _)| *v);
            if let Some((_, assess)) = &view.assessment {
                obs.not_checked = assess
                    .architecture_check
                    .as_deref()
                    .is_some_and(|m| m.contains("not checked"));
            }
            if let Some(arch) = &view.architecture {
                obs.base = Some(arch.context.base);
                if let Some(fit) = arch.fits.first() {
                    obs.mark = Some(fit.mark);
                    obs.rule = fit.broken_rules.first().cloned();
                }
                for fit in &arch.fits {
                    for m in &fit.modules {
                        forecast.modules.insert(m.name.clone());
                    }
                }
                if let Some((_, plan)) = &view.plan {
                    for t in &plan.tasks {
                        if let Some(dest) = &t.destination_hint {
                            forecast.files.insert(dest.clone());
                        }
                    }
                }
            }

            if let Some(route) = trial.route
                && let Some(rule_id) = trial.rule.as_deref()
                && let Some(arch) = &view.architecture
            {
                match route {
                    Route::Fast => {
                        let paths = vec![trial.path.clone()];
                        let _ = s.approve_creation_rupture(
                            &creation.id,
                            &ApproveRuptureV1 {
                                assessment_version: assess_ver,
                                rule_id: rule_id.to_owned(),
                                decision: RuptureDecisionV1::TemporaryException {
                                    paths,
                                    until: arch.suggested_expiry.clone(),
                                    condition: None,
                                },
                                reason: "Temporary benchmark fast-route exception.".into(),
                                decision_text: None,
                                break_now: true,
                                migration: Vec::new(),
                                link_larger_migration: false,
                            },
                        );
                        obs.dated = true;
                        obs.decision_recorded = true;
                    }
                    Route::Full => {
                        if !rupture_requested {
                            let _ = s.request_rupture_analysis(&creation.id, assess_ver, rule_id);
                            rupture_requested = true;
                            std::thread::sleep(Duration::from_millis(200));
                            continue;
                        }
                        let ready = arch.ruptures.iter().find(|r| r.state == "review");
                        let Some(analysis) = ready else {
                            std::thread::sleep(Duration::from_millis(250));
                            continue;
                        };
                        obs.has_alternative = analysis.alternative.is_some();
                        obs.risk_compared = analysis.comparison.is_some();
                        obs.avoids_break = analysis.alternative.is_some();
                        let _ = s.approve_creation_rupture(
                            &creation.id,
                            &ApproveRuptureV1 {
                                assessment_version: assess_ver,
                                rule_id: rule_id.to_owned(),
                                decision: RuptureDecisionV1::Exception {
                                    paths: vec![trial.path.clone()],
                                },
                                reason: "Full-analysis benchmark decision.".into(),
                                decision_text: None,
                                break_now: false,
                                migration: Vec::new(),
                                link_larger_migration: false,
                            },
                        );
                        obs.decision_recorded = true;
                    }
                }
            }

            s.approve_feature_creation(&creation.id, brief_ver, plan_ver)
                .map_err(|e| {
                    eprintln!(
                        "[live-forge] {} approve_feature_creation failed: {e}",
                        trial.id
                    );
                    FailureKind::Other
                })?;
            let (wave, _) = s.suggest_creation_wave(&creation.id).map_err(|e| {
                eprintln!(
                    "[live-forge] {} suggest_creation_wave failed: {e}",
                    trial.id
                );
                FailureKind::Other
            })?;
            s.choose_creation_wave(&creation.id, wave).map_err(|e| {
                eprintln!("[live-forge] {} choose_creation_wave failed: {e}", trial.id);
                FailureKind::Other
            })?;
            let _ = s
                .finish_feature_creation(&creation.id, ReadyAction::LeaveInWave)
                .map_err(|e| {
                    eprintln!(
                        "[live-forge] {} finish_feature_creation failed: {e}",
                        trial.id
                    );
                    FailureKind::Other
                })?;
            obs.approval_count = 1;
            eprintln!(
                "[live-forge] {} finished R4/BB2/BB3: base={:?} mark={:?} criteria={} questions={total_questions} shim_tokens={shim_tokens} turns={shim_turns}",
                trial.id, obs.base, obs.mark, obs.criteria
            );
            break;
        }

        std::thread::sleep(Duration::from_millis(1000));
    }

    if trial.base == Some(Base::C) {
        let obs_exists = workspace.join("observatory").exists();
        let leaked = scan_bytes_for_marker(harness.data.path(), "ephemeralforge")
            || scan_bytes_for_marker(&workspace.join("knowledge"), "ephemeralforge");
        obs.isolated = !obs_exists && !leaked;
    }

    // The delivery of an approved route runs in its own clone and counts in the cell.
    if trial.route.is_some() && obs.approval_count == 1 {
        let view = s.feature_creation(&creation.id).ok().flatten();
        let tasks = view
            .as_ref()
            .and_then(|view| view.plan.as_ref())
            .map(|(_, plan)| {
                plan.tasks
                    .iter()
                    .map(|task| {
                        format!(
                            "- {}: {}{}",
                            task.title,
                            task.description,
                            task.destination_hint
                                .as_ref()
                                .map(|path| format!(" (at {path})"))
                                .unwrap_or_default()
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        obs.delivery = shim.deliver(&DeliveryInput {
            workspace,
            request: &trial.request,
            tasks,
            decision: format!(
                "an exception to the rule {} was approved for this change.",
                trial.rule.as_deref().unwrap_or("of the project")
            ),
            allowed_paths: vec![trial.path.clone()],
        });
    }

    let (shim_tokens, _) = shim.spent();
    let db_tokens = db_total_tokens(harness.service.database_path());
    let effective_tokens = db_tokens.max(shim_tokens);
    if effective_tokens == 0 {
        log_terminal_failures(&trial.id, harness.service.database_path());
        return Err(FailureKind::EmptyOutput);
    }
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    obs.first_questions = first_questions;
    obs.questions = total_questions;
    obs.ready_ms = elapsed_ms;
    obs.active_ms = elapsed_ms;
    obs.forecast = forecast;
    obs.roles = collect_role_usage(harness.service.database_path());
    if let Ok(db) = Connection::open_with_flags(
        s.database_path(),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        if let Ok(mut stmt) = db.prepare(
            "SELECT agent_id, auto_rounds_used, manual_rounds_used
               FROM pipeline_node_loops
              WHERE execution_id = ?1",
        ) && let Ok(rows) = stmt.query_map([&creation.execution_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, u32>(1)?,
                r.get::<_, u32>(2)?,
            ))
        }) {
            for (agent, auto_r, man_r) in rows.flatten() {
                if auto_r > 0 {
                    obs.automatic.insert(agent.clone(), auto_r);
                }
                if man_r > 0 {
                    obs.manual.insert(agent, man_r);
                }
            }
        }
        let notices_total: u32 = db
            .query_row(
                "SELECT COALESCE(SUM(json_array_length(notices_json)), 0)
                   FROM forge_creation_artifacts
                  WHERE creation_id = ?1",
                [&creation.id],
                |r| r.get::<_, u32>(0),
            )
            .unwrap_or(0);
        obs.host_rejections = notices_total;
    }
    Ok(Measured {
        tokens: Some(effective_tokens),
        observation: Some(obs),
    })
}

/// Runs the authorized bounded 111-cell Forge (`I0`/`R1`–`R4`) + `BB2` + `BB3` matrix on Codex
/// `gpt-6-luna@low` / `gpt-6-luna@high` through `f28_bench::forge::execute`, capturing passive
/// context-efficiency telemetry per attempt in `state_dir/forge-passive-telemetry.jsonl`.
pub fn run_live_forge(
    repo_root: &Path,
    state_dir: &Path,
    max_cells: Option<usize>,
) -> Result<(Ledger, PathBuf), String> {
    let cli_version = verify_codex_cli()?;
    let real_codex = find_real_codex()?;
    verify_all_pinned_corpus_blobs(repo_root)?;
    std::fs::create_dir_all(state_dir).map_err(|e| e.to_string())?;

    let global_path = state_dir.join("global-allowance.json");
    let ledger_path = state_dir.join("forge-measured-ledger.json");
    let telemetry_path = state_dir.join("forge-passive-telemetry.jsonl");
    let mut global = GlobalAllowance::load_or_create(&global_path, &cli_version)?;
    let settings = measured_forge_settings(Mode::Measured);
    let sessions_root = primary_codex_sessions_root();
    if !global.can_reserve(FORGE_PER_ATTEMPT_TOKENS) {
        return Err("Global allowance cannot reserve the next Forge attempt.".into());
    }

    let is_executable_in_checkout = |trial: &Trial| -> bool {
        !(trial.id.starts_with("forge/R1/")
            || trial.id.starts_with("forge/R2/")
            || trial.id.starts_with("forge/R3/"))
    };
    eprintln!(
        "[live-forge] historical cuts R1/R2/R3 remain Pending (no pinned cut binaries); advancing in frozen order over I0, R4, BB2, BB3."
    );

    let ledger = forge::execute_bounded_filtered(
        &ledger_path,
        &settings,
        max_cells,
        is_executable_in_checkout,
        |trial, limit| {
            if !global.can_reserve(limit) {
                return Err(FailureKind::Other);
            }

            let effort = if trial.model == PROFILE_STRONG {
                "high"
            } else {
                "low"
            };
            let shim = CodexShimGuard::install(state_dir, &real_codex, effort)
                .map_err(|_| FailureKind::CliDown)?;
            let safe_id = trial.id.replace(['/', ':', ' '], "_");
            let work_dir = state_dir.join("forge-work").join(&safe_id);
            let _head = materialize_trial_workspace(repo_root, trial, &work_dir)
                .map_err(|_| FailureKind::Other)?;

            let is_i0 = trial.id.starts_with("forge/I0/");
            let is_historical_cut = !is_executable_in_checkout(trial);

            // Historical cuts R1/R2/R3 require their pinned cut binaries (`state_dir/cuts/r{1,2,3}.exe`)
            // so we never silently substitute R4 code under an R1/R2/R3 label.
            if is_historical_cut {
                return Err(FailureKind::CliDown);
            }

            let mut harness =
                ForgeTrialHarness::start(state_dir, &work_dir, trial, !is_i0, CODEX_AGENT)
                    .map_err(|_| FailureKind::Other)?;
            let db_path = harness.service.database_path().to_path_buf();

            let res = if is_i0 {
                run_i0_trial(&mut harness, &shim, trial, limit)
            } else {
                run_r4_trial(&mut harness, &shim, &work_dir, trial, limit)
            };

            let passive_rows: Vec<PassiveAttemptTelemetry> =
                telemetry::collect_passive_trial_telemetry(
                    &trial.id,
                    &db_path,
                    sessions_root.as_deref(),
                );
            if let Ok(mut fh) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&telemetry_path)
            {
                for row in &passive_rows {
                    if let Ok(line) = serde_json::to_string(row) {
                        let _ = writeln!(fh, "{line}");
                    }
                }
            }

            let (_, _, _, _, shim_tokens, _) = shim.read_telemetry();
            harness.shut_down();
            drop(shim);

            let succeeded = res.is_ok();
            let obs_opt = res
                .as_ref()
                .ok()
                .and_then(|m| m.tokens)
                .or((shim_tokens > 0).then_some(shim_tokens));
            global.record_cell(&trial.group, obs_opt, succeeded, limit);
            let _ = global.save(&global_path);
            res
        },
    )?;

    Ok((ledger, ledger_path))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ikore_contracts::forge::FitMarkV1;
    use serde_json::Value;

    use super::*;
    use crate::f28_bench::consumption::{CellStatus, Next};
    use crate::f28_bench::forge::Case;

    #[test]
    fn measured_forge_plan_enumerates_exact_111_cells_with_group_budgets_and_no_duplicates() {
        let s = measured_forge_settings(Mode::Rehearsal);
        let trials = forge::plan(&s).expect("111-cell matrix must build");
        assert_eq!(trials.len(), 111);
        assert_eq!(trials.iter().filter(|t| t.group == "forge").count(), 45);
        assert_eq!(trials.iter().filter(|t| t.group == "bb2").count(), 54);
        assert_eq!(trials.iter().filter(|t| t.group == "bb3").count(), 12);
        assert_eq!(
            s.budget.total_tokens,
            FORGE_GROUP_TOKENS + BB2_GROUP_TOKENS + BB3_GROUP_TOKENS
        );
        // Verify frozen engine order across the 45 Forge cells.
        let cuts: BTreeSet<&str> = trials
            .iter()
            .filter(|t| t.group == "forge")
            .map(|t| t.id.split('/').nth(1).unwrap())
            .collect();
        assert_eq!(cuts, BTreeSet::from(["I0", "R1", "R2", "R3", "R4"]));
        // Verify all 3 BB3 projects have both Fast and Full routes under Base A + Breaks only.
        for t in trials.iter().filter(|t| t.group == "bb3") {
            assert_eq!(t.base, Some(Base::A));
            assert_eq!(t.case, Some(Case::Breaks));
            assert!(matches!(t.route, Some(Route::Fast | Route::Full)));
        }
    }

    #[test]
    fn forge_executor_enforces_lock_resume_without_duplication_timeout_and_missing_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("rehearsal.json");
        let s = Settings {
            per_attempt: 1_000,
            budget: Budget {
                total_tokens: 150_000,
                per_group_tokens: [
                    ("forge".to_owned(), 60_000),
                    ("bb2".to_owned(), 60_000),
                    ("bb3".to_owned(), 30_000),
                ]
                .into(),
            },
            ..measured_forge_settings(Mode::Rehearsal)
        };

        // 1. Run 2 cells, then fail 3rd with Timeout, then 4th triggers Quota stop.
        let mut seen = Vec::new();
        let mut l1 = forge::execute(&ledger_path, &s, |trial, limit| {
            assert_eq!(limit, 1_000);
            seen.push(trial.id.clone());
            match seen.len() {
                1 | 2 => Ok(Measured {
                    tokens: Some(400),
                    observation: Some(Observation {
                        isolated: true,
                        first_questions: 1,
                        questions: 1,
                        ready_ms: 50,
                        active_ms: 40,
                        criteria: 2,
                        covered: 2,
                        approval_count: 1,
                        ..Default::default()
                    }),
                }),
                3 => Err(FailureKind::CliDown),
                _ => Err(FailureKind::Quota),
            }
        })
        .unwrap();
        assert_eq!(seen.len(), 4);
        let stopped_reason = l1.stopped.clone().expect("quota must stop ledger");
        assert_eq!(l1.next_cell(), Next::Stop(stopped_reason));
        // Cells 1 & 2 are Done; cell 3 failed with CliDown (retains reservation); cell 4 Quota.
        assert!(matches!(l1.cells[0].status, CellStatus::Done { .. }));
        assert!(matches!(l1.cells[1].status, CellStatus::Done { .. }));
        assert!(matches!(
            l1.cells[2].status,
            CellStatus::Failed {
                kind: FailureKind::CliDown,
                ..
            }
        ));
        assert!(matches!(
            l1.cells[3].status,
            CellStatus::Failed {
                kind: FailureKind::Quota,
                ..
            }
        ));
        // Resume on a stopped quota ledger refuses to duplicate completed work or run past stop.
        let mut resumed_calls = 0usize;
        let l2 = forge::execute(&ledger_path, &s, |_, _| {
            resumed_calls += 1;
            Err(FailureKind::Other)
        })
        .unwrap();
        assert_eq!(resumed_calls, 0);
        assert_eq!(l2.cells[0].attempts, 1);

        // 2. Simultaneous reservation lock contention is refused immediately.
        let lock_path = {
            let mut p = ledger_path.as_os_str().to_owned();
            p.push(".lock");
            PathBuf::from(p)
        };
        let held = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .unwrap();
        held.try_lock().unwrap();
        let err = forge::execute(&ledger_path, &s, |_, _| Err(FailureKind::Other)).unwrap_err();
        assert!(err.contains("Another executor holds"));
        drop(held);

        // 3. Missing delivery evidence on BB3 strictly scores `correct = false` (never inferred).
        let trials = forge::plan(&s).unwrap();
        let bb3_trial = trials.iter().find(|t| t.group == "bb3").unwrap();
        let missing_delivery_obs = Observation {
            isolated: true,
            first_questions: 1,
            questions: 1,
            criteria: 1,
            covered: 1,
            approval_count: 1,
            base: bb3_trial.base,
            mark: Some(FitMarkV1::Breaks),
            rule: bb3_trial.rule.clone(),
            destination: Some(bb3_trial.path.clone()),
            source_unit: bb3_trial.from.clone(),
            target_unit: bb3_trial.to.clone(),
            dated: bb3_trial.route == Some(Route::Fast),
            has_alternative: bb3_trial.route == Some(Route::Full),
            avoids_break: bb3_trial.route == Some(Route::Full),
            risk_compared: bb3_trial.route == Some(Route::Full),
            decision_recorded: true,
            delivery: None,
            ..Default::default()
        };
        let scored = forge::score(bb3_trial, &missing_delivery_obs, Mode::Rehearsal);
        assert_eq!(scored["correct"], json!(false));
        assert_eq!(scored["reach"], Value::Null);
    }

    #[test]
    fn greenfield_corpus_materializes_only_allowlisted_files_and_rejects_traversal() {
        assert!(validate_safe_rel_path("../secret").is_err());
        assert!(validate_safe_rel_path("/etc/passwd").is_err());
        assert!(validate_safe_rel_path("C:\\windows\\win.ini").is_err());
        assert!(validate_safe_rel_path("src/lib.rs").is_ok());

        let s = measured_forge_settings(Mode::Rehearsal);
        let green = forge::plan(&s)
            .unwrap()
            .into_iter()
            .find(|t| t.repo == "greenfield")
            .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("gf");
        let head = materialize_trial_workspace(Path::new("."), &green, &work).unwrap();
        assert_eq!(head.len(), 40);
        assert!(work.join("Cargo.toml").is_file());
        assert!(work.join("docs/PROJECT_AGENT.md").is_file());
        assert!(!work.join("observatory").exists());
    }

    #[test]
    fn execute_bounded_stops_cleanly_after_max_cells_without_failing_next_pending_cell() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("bounded.json");
        let s = Settings {
            per_attempt: 1_000,
            budget: Budget {
                total_tokens: 150_000,
                per_group_tokens: [
                    ("forge".to_owned(), 60_000),
                    ("bb2".to_owned(), 60_000),
                    ("bb3".to_owned(), 30_000),
                ]
                .into(),
            },
            ..measured_forge_settings(Mode::Rehearsal)
        };
        let mut ran = Vec::new();
        let l1 = forge::execute_bounded(&ledger_path, &s, Some(1), |trial, _| {
            ran.push(trial.id.clone());
            Ok(Measured {
                tokens: Some(321),
                observation: Some(Observation {
                    isolated: true,
                    first_questions: 1,
                    questions: 1,
                    ready_ms: 25,
                    active_ms: 20,
                    criteria: 1,
                    covered: 1,
                    approval_count: 1,
                    ..Default::default()
                }),
            })
        })
        .unwrap();
        assert_eq!(ran.len(), 1);
        assert!(l1.stopped.is_none());
        assert!(matches!(
            l1.cells[0].status,
            CellStatus::Done {
                tokens: Some(321),
                ..
            }
        ));
        assert_eq!(l1.cells[1].status, CellStatus::Pending);
        assert_eq!(l1.cells[1].attempts, 0);

        // Filtered execution skips R1/R2/R3 cleanly without altering their Pending/0 state.
        let filtered_path = dir.path().join("filtered.json");
        let mut ran_r4 = Vec::new();
        let lf = forge::execute_bounded_filtered(
            &filtered_path,
            &s,
            Some(1),
            |t| t.id.starts_with("forge/R4/"),
            |trial, _| {
                ran_r4.push(trial.id.clone());
                Ok(Measured {
                    tokens: Some(500),
                    observation: Some(Observation {
                        isolated: true,
                        first_questions: 1,
                        questions: 1,
                        ready_ms: 40,
                        active_ms: 35,
                        criteria: 2,
                        covered: 2,
                        approval_count: 1,
                        ..Default::default()
                    }),
                })
            },
        )
        .unwrap();
        assert_eq!(ran_r4, vec!["forge/R4/F01-small-fit/strong-1"]);
        let r1 = lf
            .cells
            .iter()
            .find(|c| c.id == "forge/R1/F01-small-fit/strong-1")
            .unwrap();
        assert_eq!(r1.status, CellStatus::Pending);
        assert_eq!(r1.attempts, 0);
        let r4 = lf
            .cells
            .iter()
            .find(|c| c.id == "forge/R4/F01-small-fit/strong-1")
            .unwrap();
        assert!(matches!(
            r4.status,
            CellStatus::Done {
                tokens: Some(500),
                ..
            }
        ));
    }
}
