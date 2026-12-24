//! The "Create feature" journey of the Forge as one execution of the engine (`N248`–`N256`,
//! F28 3F cut 1, F28-Q95). A module of `persistence_service`.
//!
//! Preparar starts the execution with what it froze: the revision, the principles, the known
//! features and tasks, a bounded inventory, whether the project has no code yet, the models of
//! each agent and the budget. Amber talks (the only agent that asks, up to three questions at
//! once) and writes the Brief; Compass plans; Sextant assesses. Each delivery is judged by the
//! host (Conferir o brief, o plano, a avaliação): what is outside the contract goes back to its
//! author through the return loop, the slips in suggestion fields are repaired with a notice. The
//! Plan and the Assessment stop at the developer's checkpoint; the approval is always the
//! developer's and is bound to the versions it saw. Dependencies, the wave and Pronto are the
//! developer's choices in nodes of the app; Pronto is the single exporter. No agent writes to the
//! repository, the database or Sky.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::Path;

use ikore_contracts::forge::{
    AssumptionCategoryV1, CheckSeverityV1, ConflictSeverityV1, DependencyDirectionV1,
    FeatureAssessmentV1, FeatureBriefV1, FeaturePlanV1, PlanFindingV1, PlanReviewTargetKindV1,
    PlanReviewV1, PlanReviewVerdictV1, PlanTaskKindV1,
};
use ikore_contracts::loop_contract::{FailedCheckV1, LoopFailureDigestV1, LoopTrigger};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::pipeline_defaults::{
    AMBER, COMPASS, CREATE_FEATURE, CreationModels, DefaultAgentChoice, PRUMO, SEXTANT,
    agent_cli_in, checkout_branch, create_feature_definition,
};
use super::pipeline_engine::{NodeAnswer, NodeClaim, now_text};
use super::{PersistenceService, PersistenceServiceError as Error};
use crate::feature_forge::{
    AcceptanceCriterion, AssumptionCategory, DependencyOrigin, Feature, FeatureEvaluation,
    TaskDraft, TaskKind, Wave,
};
use crate::pipeline_files::execution::{
    ExecutionTrigger, StartPipelineOutcome, StartPipelineRequest,
};
use crate::pipeline_files::registry::{DefinitionStorage, RunnableDefinition};

#[path = "create_feature_architecture.rs"]
mod architecture;
#[path = "create_feature_choices.rs"]
mod choices;
#[path = "create_feature_fit.rs"]
mod fit;
#[path = "create_feature_reading.rs"]
mod reading;
#[path = "create_feature_rupture.rs"]
pub(crate) mod rupture;
#[path = "create_feature_sky.rs"]
pub(crate) mod sky;
#[path = "create_feature_stories.rs"]
mod stories;
pub use choices::PlanChoice;
use choices::creation_time_in;
pub use reading::{
    CreationAgent, CreationCard, CreationPause, CreationQuestion, CreationReading,
    CreationSkySearch, CreationTurn, Delivery, ForgeReading, ReachArrow, RuptureAnswer,
    RuptureChoices,
};
pub use sky::{ArchitectureOffer, MigrationSuggestion};
pub use stories::StoryBatchSuggestion;

/// Tokens one creation may spend before it asks for more (`N255`). Provisional until the
/// measurement of cut 1 sets it.
pub const CREATION_BUDGET_TOKENS: i64 = 400_000;
/// Time one creation may run before it asks for more, in milliseconds. Provisional.
pub const CREATION_BUDGET_MS: i64 = 45 * 60 * 1000;
/// What "A little more" adds.
pub const CREATION_EXTRA_TOKENS: i64 = 100_000;
/// "A little more" of agent time: 15 minutes (provisional, F28-Q49).
pub const CREATION_EXTRA_MS: i64 = 15 * 60 * 1000;
/// Bytes of one principles file and of both together (`I1` of Feature 24).
const PRINCIPLES_FILE_BYTES: usize = 16 * 1024;
const PRINCIPLES_TOTAL_BYTES: usize = 32 * 1024;
/// Files of the inventory the agents read.
const INVENTORY_FILES: usize = 400;
/// The notice of a repaired suggestion (ADR-016).
pub const HOST_ADJUSTED: &str = "Adjusted by the host";

/// Where a creation's seed comes from (`N244`, `N256`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum CreationSeed {
    /// The developer's text ("New feature", the "+" card).
    Text { text: String },
    /// A note, its text the first answer of the conversation.
    Note { note_id: String, text: String },
    /// Enter the Plan step of an approved, delivered feature without reopening its conversation.
    CorrectiveRevision {
        feature_id: String,
        missing_criteria: Vec<String>,
    },
}

/// The step a creation stands at (`N249`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreationStep {
    Conversation,
    Plan,
    Assessment,
    Dependencies,
    Wave,
    Ready,
    Done,
    Archived,
    Stopped,
}

impl CreationStep {
    const fn as_db(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::Plan => "plan",
            Self::Assessment => "assessment",
            Self::Dependencies => "dependencies",
            Self::Wave => "wave",
            Self::Ready => "ready",
            Self::Done => "done",
            Self::Archived => "archived",
            Self::Stopped => "stopped",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "plan" => Self::Plan,
            "assessment" => Self::Assessment,
            "dependencies" => Self::Dependencies,
            "wave" => Self::Wave,
            "ready" => Self::Ready,
            "done" => Self::Done,
            "archived" => Self::Archived,
            "stopped" => Self::Stopped,
            _ => Self::Conversation,
        }
    }
}

/// What Preparar froze (`N248`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrozenContext {
    pub branch: String,
    pub revision: String,
    pub principles: Vec<PrinciplesFile>,
    pub known_features: Vec<(String, String)>,
    pub known_tasks: Vec<KnownTask>,
    pub inventory: Vec<String>,
    pub greenfield: bool,
    #[serde(default)]
    pub story_contract: bool,
}

/// A principles file, read once and kept with its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinciplesFile {
    pub path: String,
    pub sha256: String,
    pub text: String,
    pub truncated: bool,
}

/// A task the project already has, with the feature that owns it (ADR-016).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownTask {
    pub id: String,
    pub title: String,
    pub feature_id: Option<String>,
}

/// A creation, as the journey shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationView {
    #[serde(default)]
    pub architecture: Option<ikore_contracts::forge::ArchitectureViewV1>,
    pub id: String,
    pub feature_id: String,
    pub execution_id: String,
    pub seed_note_id: Option<String>,
    pub step: CreationStep,
    pub pause_reason: Option<String>,
    pub models: CreationModels,
    pub budget_tokens: i64,
    pub spent_tokens: i64,
    pub brief: Option<(u32, FeatureBriefV1)>,
    pub plan: Option<(u32, FeaturePlanV1)>,
    pub plan_versions: Vec<u32>,
    pub plan_findings: Vec<PlanFindingV1>,
    pub plan_review: Option<(u32, PlanReviewV1)>,
    /// Caveats/warnings from Prumo keyed by criterion or task id to feed each card's `"why"` line.
    pub plan_card_why: BTreeMap<String, Vec<String>>,
    /// Durable `I9` quality checklist flags for the latest Plan version (`flagged`, optional answer).
    pub checklist_flags: BTreeMap<String, (bool, Option<String>)>,
    pub assessment: Option<(u32, FeatureAssessmentV1)>,
    pub notices: Vec<String>,
    pub approved_versions: Option<(u32, u32)>,
    pub wave: Option<String>,
    pub wave_suggested: Option<String>,
    #[serde(default)]
    pub suggested_batches: Vec<StoryBatchSuggestion>,
}

/// The developer's answer to one card (`N113`, `N121`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardDecision {
    Accept,
    Adjust,
    Refuse,
}

impl CardDecision {
    const fn as_db(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Adjust => "adjust",
            Self::Refuse => "refuse",
        }
    }
}

/// What Pronto does after creating the feature (`N249`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadyAction {
    LeaveInWave,
    ImplementNow,
}

fn json<T: Serialize>(value: &T) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|error| Error::Runtime(error.to_string()))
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

/// Reject a copied raw graph before question parsing, validation, artifacts or feedback.
/// Keep only the correction. Neither the rejected answer nor its excerpt enters the loop.
pub(crate) fn observation_echo(terminal: String) -> NodeAnswer {
    NodeAnswer::Rejected {
        trigger: LoopTrigger::HostCheckFailed,
        digest: digest(
            LoopTrigger::HostCheckFailed,
            vec![check(
                "architectureBase",
                "Do not quote temporary observations. Supply only the requested result.",
            )],
            None,
        ),
        terminal_run_id: Some(terminal),
    }
}

fn check(name: &str, message: impl Into<String>) -> FailedCheckV1 {
    FailedCheckV1 {
        name: name.to_owned(),
        message: message.into(),
    }
}

fn wave_db(wave: Wave) -> &'static str {
    match wave {
        Wave::Current => "current",
        Wave::Next => "next",
        Wave::Horizon => "horizon",
    }
}

fn wave_of(value: &str) -> Option<Wave> {
    match value {
        "current" => Some(Wave::Current),
        "next" => Some(Wave::Next),
        "horizon" => Some(Wave::Horizon),
        _ => None,
    }
}

/// What a review against the architecture of today reads outside the transaction: the plan version
/// it is about, the workspace and its generation.
type FreshBase = (
    u32,
    std::path::PathBuf,
    Option<ikore_sky::index::GenerationRows>,
);

/// Outcome of the host's check on one delivery of "Create feature".
enum SettleOutcome {
    Accepted(String),
    Rejected(LoopFailureDigestV1),
}

fn assumption_category(category: AssumptionCategoryV1) -> AssumptionCategory {
    match category {
        AssumptionCategoryV1::Scope => AssumptionCategory::Scope,
        AssumptionCategoryV1::Security => AssumptionCategory::Security,
        AssumptionCategoryV1::Ux => AssumptionCategory::Ux,
        AssumptionCategoryV1::Technical => AssumptionCategory::Technical,
    }
}

fn task_kind(kind: PlanTaskKindV1) -> TaskKind {
    match kind {
        PlanTaskKindV1::Bug => TaskKind::Bug,
        PlanTaskKindV1::Adjustment => TaskKind::Adjustment,
        PlanTaskKindV1::Improvement => TaskKind::Improvement,
        PlanTaskKindV1::Refactor => TaskKind::Refactor,
        PlanTaskKindV1::Feature => TaskKind::Feature,
        PlanTaskKindV1::Foundation => TaskKind::Foundation,
    }
}

/// Truncates `raw` on a UTF-8 character boundary so the returned prefix is at most `max_bytes`
/// bytes long (`I1` of Feature 24).
fn truncate_utf8_bytes(raw: &str, max_bytes: usize) -> (&str, bool) {
    if raw.len() <= max_bytes {
        return (raw, false);
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    (&raw[..end], true)
}

/// The principles, resolving root `PROJECT_AGENT.md` before `docs/PROJECT_AGENT.md` (`I1` of
/// Feature 24) through the safe `RepositoryContext` reader + `SanitizationStore` (rejecting
/// symlinks/escapes and redacting secrets, C5) and enforcing byte budgets (`16 KiB` / `32 KiB`).
fn read_principles(db_path: &Path, project_id: &str, root: &Path) -> Vec<PrinciplesFile> {
    let Ok(repository) = crate::repository_context::RepositoryContext::new(root) else {
        return Vec::new();
    };
    let sanitization = crate::sanitization::SanitizationStore::new(db_path);
    let policy = sanitization.policy_for_project(project_id).ok();
    let mut files = Vec::new();
    let limit = PRINCIPLES_FILE_BYTES.min(PRINCIPLES_TOTAL_BYTES);
    for path in [
        crate::feature_forge::preflight::PROJECT_AGENT,
        crate::feature_forge::preflight::GREENFIELD_PROJECT_AGENT,
    ] {
        // Use `symlink_metadata` so a broken or symlinked root `PROJECT_AGENT.md` still blocks
        // fallback to `docs/PROJECT_AGENT.md` (`I1`) and never reads outside the workspace.
        let present = match std::fs::symlink_metadata(root.join(path)) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => true,
        };
        if !present {
            continue;
        }
        let Ok(raw) = repository.read_document(path) else {
            break;
        };
        let safe = match &policy {
            Some(policy) => match sanitization.sanitize_source_with_policy(policy, path, &raw) {
                Ok(view) => view.text,
                Err(_) => break,
            },
            None => ikore_text_policy::secret_redactor::redact_secrets(&raw)
                .map(|result| result.text)
                .unwrap_or_default(),
        };
        let (prefix, truncated) = truncate_utf8_bytes(&safe, limit);
        let mut text = prefix.to_owned();
        if truncated {
            text.push_str("\n[... truncated]");
        }
        files.push(PrinciplesFile {
            path: path.to_owned(),
            sha256: crate::orchestration::ContentSha256::of(raw.as_bytes())
                .as_str()
                .to_owned(),
            text,
            truncated,
        });
        // I1: root `PROJECT_AGENT.md` takes precedence over `docs/PROJECT_AGENT.md`.
        break;
    }
    files
}

/// Resolves the current Git `HEAD` object id directly from `.git` metadata without spawning a
/// raw `git` subprocess (ADR-010). Supports linked worktrees via `commondir`.
fn read_head_oid(root: &Path) -> String {
    let dot_git = root.join(".git");
    let git_dir = if dot_git.is_file() {
        let Ok(pointer) = std::fs::read_to_string(&dot_git) else {
            return String::new();
        };
        let Some(rest) = pointer.trim().strip_prefix("gitdir:") else {
            return String::new();
        };
        let target = Path::new(rest.trim());
        if target.is_absolute() {
            target.to_path_buf()
        } else {
            root.join(target)
        }
    } else if dot_git.is_dir() {
        dot_git
    } else {
        return String::new();
    };
    let Ok(head) = std::fs::read_to_string(git_dir.join("HEAD")) else {
        return String::new();
    };
    let trimmed = head.trim();
    if let Some(reference) = trimmed.strip_prefix("ref:") {
        let reference = reference.trim();
        let ref_path = git_dir.join(reference);
        if let Ok(oid) = std::fs::read_to_string(&ref_path) {
            return oid.trim().to_owned();
        }
        let common_dir = std::fs::read_to_string(git_dir.join("commondir"))
            .ok()
            .map(|rel| git_dir.join(rel.trim()))
            .unwrap_or_else(|| git_dir.clone());
        // Linked worktrees store loose branch refs under `common_dir`.
        if let Ok(oid) = std::fs::read_to_string(common_dir.join(reference)) {
            return oid.trim().to_owned();
        }
        if let Ok(packed) = std::fs::read_to_string(common_dir.join("packed-refs")) {
            for line in packed.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') || line.starts_with('^') {
                    continue;
                }
                if let Some((oid, name)) = line.split_once(' ')
                    && name.trim() == reference
                {
                    return oid.trim().to_owned();
                }
            }
        }
        String::new()
    } else {
        trimmed.to_owned()
    }
}

/// A bounded inventory of the repository's files and greenfield detection, read-only through
/// `RepositoryContext` (no raw `git` process, works for untracked and non-git workspaces).
fn repo_inventory(root: &Path) -> (Vec<String>, bool) {
    let Ok(repository) = crate::repository_context::RepositoryContext::new(root) else {
        return (Vec::new(), true);
    };
    let Ok(tree) = repository.list_tree(crate::repository_context::ListRepositoryTreeArgs {
        path: None,
        depth: Some(8),
        max_entries: Some(INVENTORY_FILES * 2),
    }) else {
        return (Vec::new(), true);
    };
    let files: Vec<String> = tree
        .entries
        .iter()
        .filter(|entry| entry.kind == "file")
        .filter(|entry| !entry.path.starts_with("observatory/"))
        .map(|entry| entry.path.clone())
        .take(INVENTORY_FILES)
        .collect();
    let greenfield = !tree.truncated && !files.iter().any(|path| code_file(path));
    (files, greenfield)
}

fn code_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [
        ".rs", ".ts", ".tsx", ".js", ".jsx", ".py", ".go", ".java", ".kt", ".cs", ".rb", ".php",
        ".swift", ".c", ".cpp",
    ]
    .iter()
    .any(|extension| lower.ends_with(extension))
}

/// The cheaper model the project allows, different from `other`, for the independent look of the
/// Assessor (`N255`, `N14`). Searches `project_allowed_models` (across configured backends and
/// `other.backend`) and falls back to the latest `cli_model_catalog_entries` snapshot; else
/// returns `other` itself.
fn independent_model(
    db: &Connection,
    project_id: &str,
    other: &DefaultAgentChoice,
) -> Result<DefaultAgentChoice, Error> {
    let configured_backends: BTreeSet<String> = db
        .prepare(
            "SELECT DISTINCT lower(backend) FROM cli_agent_configs
              WHERE project_id=?1 AND execution_mode='cli_process' AND backend IS NOT NULL",
        )?
        .query_map([project_id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|backend| crate::terminals::CliBackend::parse(backend).is_some())
        .collect();
    let mut allowed_backends = configured_backends;
    if crate::terminals::CliBackend::parse(&other.backend).is_some() {
        allowed_backends.insert(other.backend.to_ascii_lowercase());
    }

    let mut candidates: Vec<(String, String, f64)> = db
        .prepare(
            "SELECT backend, model FROM project_allowed_models
              WHERE project_id=?1 ORDER BY backend, model",
        )?
        .query_map([project_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, 0.0))
        })?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|(backend, model, _)| {
            allowed_backends.contains(&backend.to_ascii_lowercase())
                && !(backend.eq_ignore_ascii_case(&other.backend) && model == &other.model)
        })
        .collect();

    if candidates.is_empty() {
        let project_restricts: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_allowed_models WHERE project_id=?1)",
            [project_id],
            |row| row.get(0),
        )?;
        if !project_restricts {
            for backend in &allowed_backends {
                let rows: Vec<(String, f64)> = db
                    .prepare(
                        "SELECT e.model_id, COALESCE(e.output_cost_usd_per_million, 0)
                           FROM cli_model_catalog_entries e
                          WHERE e.snapshot_id=(SELECT id FROM cli_model_catalog_snapshots
                                                WHERE project_id=?1 AND lower(backend)=?2
                                                ORDER BY refreshed_at DESC, id DESC LIMIT 1)
                            AND e.model_id<>''",
                    )?
                    .query_map(params![project_id, backend], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })?
                    .collect::<Result<_, _>>()?;
                for (model, cost) in rows {
                    if !(backend.eq_ignore_ascii_case(&other.backend) && model == other.model) {
                        candidates.push((backend.clone(), model, cost));
                    }
                }
            }
        }
    }

    let lighter = |model: &str| {
        let name = model.to_ascii_lowercase();
        ["haiku", "mini", "flash", "lite", "sonnet"]
            .iter()
            .position(|tier| name.contains(tier))
            .unwrap_or(usize::MAX)
    };
    Ok(candidates
        .into_iter()
        .min_by(|left, right| {
            lighter(&left.1)
                .cmp(&lighter(&right.1))
                .then(left.2.total_cmp(&right.2))
                .then(
                    (!left.0.eq_ignore_ascii_case(&other.backend))
                        .cmp(&!right.0.eq_ignore_ascii_case(&other.backend)),
                )
                .then(left.1.cmp(&right.1))
        })
        .map_or_else(
            || other.clone(),
            |(backend, model, _)| DefaultAgentChoice { backend, model },
        ))
}

/// A creation's row.
#[derive(Debug, Clone)]
struct CreationRow {
    id: String,
    project_id: String,
    feature_id: String,
    execution_id: String,
    seed_kind: String,
    seed_note_id: Option<String>,
    seed_text: String,
    frozen: FrozenContext,
    models: CreationModels,
    budget_tokens: i64,
    step: CreationStep,
    pause_reason: Option<String>,
    approved: Option<(u32, u32)>,
    wave: Option<String>,
    wave_suggested: Option<String>,
}

type CreationRecord = (
    (
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        String,
    ),
    (String, String, i64, String, Option<String>),
    (Option<u32>, Option<u32>, Option<String>, Option<String>),
);

fn creation_row(db: &Connection, column: &str, value: &str) -> Result<Option<CreationRow>, Error> {
    let sql = format!(
        "SELECT id, project_id, CASE WHEN seed_kind='revision' THEN
                (SELECT r.feature_id FROM forge_corrective_revisions r WHERE r.creation_id=forge_creations.id)
                ELSE feature_id END, execution_id, seed_kind, seed_note_id, seed_text,
                frozen_json, models_json, budget_tokens, step, pause_reason, approved_brief_version,
                approved_plan_version, wave, wave_suggested
           FROM forge_creations WHERE {column}=?1"
    );
    let row: Option<CreationRecord> = db
        .query_row(&sql, [value], |row| {
            Ok((
                (
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ),
                (
                    row.get(7)?,
                    row.get(8)?,
                    row.get(9)?,
                    row.get(10)?,
                    row.get(11)?,
                ),
                (row.get(12)?, row.get(13)?, row.get(14)?, row.get(15)?),
            ))
        })
        .optional()?;
    row.map(
        |(
            (id, project_id, feature_id, execution_id, seed_kind, seed_note_id, seed_text),
            (frozen, models, budget_tokens, step, pause_reason),
            (brief, plan, wave, wave_suggested),
        )| {
            Ok(CreationRow {
                id,
                project_id,
                feature_id,
                execution_id,
                seed_kind,
                seed_note_id,
                seed_text,
                frozen: serde_json::from_str(&frozen)
                    .map_err(|error| Error::Runtime(error.to_string()))?,
                models: serde_json::from_str(&models)
                    .map_err(|error| Error::Runtime(error.to_string()))?,
                budget_tokens,
                step: CreationStep::parse(&step),
                pause_reason,
                approved: brief.zip(plan),
                wave,
                wave_suggested,
            })
        },
    )
    .transpose()
}

fn latest_artifact<T: serde::de::DeserializeOwned>(
    db: &Connection,
    creation_id: &str,
    kind: &str,
) -> Result<Option<(u32, T, Vec<String>)>, Error> {
    let row: Option<(u32, String, String)> = db
        .query_row(
            "SELECT version, artifact_json, notices_json FROM forge_creation_artifacts
              WHERE creation_id=?1 AND kind=?2 ORDER BY version DESC LIMIT 1",
            params![creation_id, kind],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    row.map(|(version, artifact, notices)| {
        Ok((
            version,
            serde_json::from_str(&artifact).map_err(|error| Error::Runtime(error.to_string()))?,
            serde_json::from_str(&notices).unwrap_or_default(),
        ))
    })
    .transpose()
}

fn latest_artifact_version<T: serde::de::DeserializeOwned>(
    db: &Connection,
    creation_id: &str,
    kind: &str,
    version: u32,
) -> Result<Option<(u32, T, Vec<String>)>, Error> {
    db.query_row(
        "SELECT artifact_json, notices_json FROM forge_creation_artifacts
          WHERE creation_id=?1 AND kind=?2 AND version=?3",
        params![creation_id, kind, version],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )
    .optional()?
    .map(|(artifact, notices)| {
        Ok((
            version,
            serde_json::from_str(&artifact).map_err(|error| Error::Runtime(error.to_string()))?,
            serde_json::from_str(&notices).unwrap_or_default(),
        ))
    })
    .transpose()
}

fn store_artifact<T: Serialize>(
    db: &Connection,
    creation_id: &str,
    kind: &str,
    artifact: &T,
    notices: &[String],
    run: &str,
    now: &str,
) -> Result<u32, Error> {
    let version: u32 = db.query_row(
        "SELECT COALESCE(MAX(version), 0) + 1 FROM forge_creation_artifacts
          WHERE creation_id=?1 AND kind=?2",
        params![creation_id, kind],
        |row| row.get(0),
    )?;
    db.execute(
        "INSERT INTO forge_creation_artifacts(creation_id, kind, version, artifact_json,
             notices_json, execution_run, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            creation_id,
            kind,
            version,
            json(artifact)?,
            json(&notices)?,
            run,
            now
        ],
    )?;
    Ok(version)
}

/// The step an agent of the journey delivers, and the kind of its artifact.
fn step_of_agent(agent: &str) -> Option<(CreationStep, &'static str)> {
    match agent {
        AMBER => Some((CreationStep::Conversation, "brief")),
        COMPASS => Some((CreationStep::Plan, "plan")),
        SEXTANT => Some((CreationStep::Assessment, "assessment")),
        _ => None,
    }
}

fn latest_version(db: &Connection, creation_id: &str, kind: &str) -> Result<u32, Error> {
    Ok(db.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM forge_creation_artifacts
          WHERE creation_id=?1 AND kind=?2",
        params![creation_id, kind],
        |row| row.get(0),
    )?)
}

fn set_step(
    db: &Connection,
    creation_id: &str,
    step: CreationStep,
    now: &str,
) -> Result<(), Error> {
    db.execute(
        "UPDATE forge_creations SET step=?2, updated_at=?3
          WHERE id=?1 AND step NOT IN ('done', 'archived', 'stopped')",
        params![creation_id, step.as_db(), now],
    )?;
    Ok(())
}

/// True when the creation and its execution are still live and eligible to record a node delivery
/// (`H6`): prevents a finishing agent from resurrecting a stopped or archived creation.
fn creation_active_for_settle_in(db: &Connection, creation: &CreationRow) -> Result<bool, Error> {
    if matches!(
        creation.step,
        CreationStep::Done | CreationStep::Archived | CreationStep::Stopped
    ) {
        return Ok(false);
    }
    let status: Option<String> = db
        .query_row(
            "SELECT status FROM pipeline_executions WHERE id=?1",
            [&creation.execution_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(matches!(status.as_deref(), Some("running" | "paused")))
}

/// Tokens the creation's agents spent, as their CLI reported them.
fn spent_tokens(db: &Connection, execution_id: &str) -> Result<i64, Error> {
    Ok(db.query_row(
        "SELECT COALESCE(SUM(u.total_tokens), 0) FROM token_usage_records u
           JOIN pipeline_node_runs r ON r.terminal_run_id=u.source_id
          WHERE r.execution_id=?1 AND u.source_kind='terminal_run'",
        [execution_id],
        |row| row.get(0),
    )?)
}

/// Parses a JSON artifact from an agent answer: tries raw trimmed JSON first (so JSON strings
/// containing embedded triple backticks still parse), falling back to the last fenced code block.
fn parse_json_answer<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, serde_json::Error> {
    let trimmed = raw.trim();
    match serde_json::from_str::<T>(trimmed) {
        Ok(value) => Ok(value),
        Err(direct_error) => {
            let fenced = answer_json(raw);
            if fenced == trimmed {
                return Err(direct_error);
            }
            // The agent answered with a block: say what is wrong inside it, not that the
            // prose around it is not JSON. A bare object keeps its own error.
            serde_json::from_str::<T>(fenced).map_err(|fenced_error| {
                if trimmed.starts_with('{') {
                    direct_error
                } else {
                    fenced_error
                }
            })
        }
    }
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

/// A text with a secret in it is refused before it is stored (ADR-030).
fn holds_secret(text: &str) -> bool {
    ikore_text_policy::secret_redactor::redact_secrets(text)
        .map(|result| result.text != text)
        .unwrap_or(true)
}

fn english(field: &str, text: &str) -> Option<FailedCheckV1> {
    crate::agent_output_language::validate_english_prose("creation artifact", text)
        .err()
        .map(|error| check(field, format!("{error}: write it in English.")))
}

impl PersistenceService {
    /// Preparar (`N248`): creates the feature "in creation" in Arriving, freezes what the agents
    /// read and starts the execution in a single atomic transaction (no orphan feature on error).
    /// Holds no file and no live CLI while it waits (`N249`).
    pub fn start_feature_creation(
        &self,
        project_id: &str,
        seed: CreationSeed,
    ) -> Result<CreationView, Error> {
        self.start_creation_checked(project_id, seed, None)
    }

    /// Start a correction bound to the revision the developer reviewed. Use this
    /// entry for later deliveries, including when the same obligation is missing again.
    pub fn start_corrective_revision(
        &self,
        project_id: &str,
        feature_id: &str,
        expected_revision: u64,
        missing_criteria: Vec<String>,
    ) -> Result<CreationView, Error> {
        self.start_creation_checked(
            project_id,
            CreationSeed::CorrectiveRevision {
                feature_id: feature_id.to_owned(),
                missing_criteria,
            },
            Some(expected_revision),
        )
    }

    fn start_creation_checked(
        &self,
        project_id: &str,
        seed: CreationSeed,
        expected: Option<u64>,
    ) -> Result<CreationView, Error> {
        let (seed_kind, seed_note_id, seed_text) = match &seed {
            CreationSeed::CorrectiveRevision { .. } => (
                "revision",
                None,
                "Correct the selected missing criteria.".to_owned(),
            ),
            CreationSeed::Text { text } => ("text", None, text.trim().to_owned()),
            CreationSeed::Note { note_id, text } => {
                let note = note_id.trim();
                (
                    "note",
                    (!note.is_empty()).then(|| note.to_owned()),
                    text.trim().to_owned(),
                )
            }
        };
        if seed_text.is_empty() {
            return Err(Error::Validation(
                "A creation starts from a text or a note.".into(),
            ));
        }
        let root = self.project_workspace_path(project_id)?;
        let branch = checkout_branch(&root);
        let revision = read_head_oid(&root);
        let rows = self.checkout_generation_rows(project_id)?;
        let (mut inventory, greenfield) = repo_inventory(&root);
        if rows.is_none() {
            inventory.clear();
        }
        let principles = read_principles(self.database_path(), project_id, &root);
        let title: String = seed_text
            .lines()
            .next()
            .unwrap_or("New feature")
            .chars()
            .take(120)
            .collect();
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(integrator) = agent_cli_in(&tx, project_id)? else {
            return Err(Error::Validation(
                "Set a CLI and a model for the Integrator to create features with agents.".into(),
            ));
        };
        let correction = stories::prepare_correction(&tx, project_id, &seed, expected)?;
        if let Some(existing) = correction.as_ref().and_then(|r| r.existing.as_ref()) {
            drop(tx);
            drop(db);
            return self
                .feature_creation(existing)?
                .ok_or_else(|| Error::NotFound("The correction disappeared.".into()));
        }
        let feature = if let Some(r) = &correction {
            r.feature.clone()
        } else {
            crate::feature_forge::service::create_feature_in_tx(
                &tx,
                &crate::feature_forge::CreateFeatureRequest {
                    project_id: project_id.to_owned(),
                    request_id: format!("creation-{}", Uuid::new_v4()),
                    title,
                    idea: seed_text.clone(),
                },
            )?
        };
        let known_features: Vec<(String, String)> = tx
            .prepare(
                "SELECT id, title FROM forge_features
                  WHERE project_id=?1 AND id<>?2 AND state<>'archived' ORDER BY position, id",
            )?
            .query_map(params![project_id, feature.id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        let known_tasks: Vec<KnownTask> = tx
            .prepare(
                "SELECT id, draft_json, feature_id FROM work_tasks
                  WHERE project_id=?1 AND state NOT IN ('superseded') ORDER BY id LIMIT 500",
            )?
            .query_map([project_id], |row| {
                let draft: String = row.get(1)?;
                Ok(KnownTask {
                    id: row.get(0)?,
                    title: serde_json::from_str::<TaskDraft>(&draft)
                        .map(|draft| draft.title)
                        .unwrap_or_default(),
                    feature_id: row.get(2)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let (strong, _) =
            super::project_portrait::strongest_model_in(&tx, project_id, &integrator)?;
        let independent = independent_model(&tx, project_id, &strong)?;
        let models = CreationModels {
            amber: strong.clone(),
            compass: strong,
            prumo: independent.clone(),
            sextant: independent,
        };
        let frozen = FrozenContext {
            branch: branch.clone(),
            revision,
            principles,
            known_features,
            known_tasks,
            inventory,
            greenfield,
            story_contract: true,
        };
        let file = create_feature_definition(&models);
        let definition = json(&file)?;
        let runnable = RunnableDefinition {
            pipeline_id: CREATE_FEATURE.to_owned(),
            file,
            content_sha256: crate::exchange::render::sha256_hex(&definition),
            storage: DefinitionStorage::App,
            relative_path: CREATE_FEATURE.to_owned(),
            branch: Some(branch.clone()),
            absolute_path: None,
        };
        let creation = Uuid::new_v4().to_string();
        let input = json(&serde_json::json!({
            "creation": creation,
            "featureId": feature.id,
            "seed": seed_text,
        }))?;
        let request = StartPipelineRequest {
            project_id: project_id.to_owned(),
            pipeline_id: CREATE_FEATURE.to_owned(),
            branch: Some(branch),
            trigger: ExecutionTrigger::Manual,
            origin: crate::host::policy::JobOrigin::Developer,
            input: Some(input.clone()),
        };
        let started =
            super::pipeline_engine::start_in_tx(&tx, &request, &runnable, Some(&input), &now)?;
        let StartPipelineOutcome::Started { execution_id, .. } = started.outcome else {
            return Err(Error::Validation("The creation could not start.".into()));
        };
        tx.execute(
            "INSERT INTO forge_creations(id, project_id, feature_id, execution_id, seed_kind,
                 seed_note_id, seed_text, frozen_json, models_json, budget_tokens, budget_ms,
                 step, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'conversation', ?12, ?12)",
            params![
                creation,
                project_id,
                if correction.is_some() {
                    format!("revision:{creation}")
                } else {
                    feature.id.clone()
                },
                execution_id,
                seed_kind,
                seed_note_id,
                seed_text,
                json(&frozen)?,
                json(&models)?,
                CREATION_BUDGET_TOKENS,
                CREATION_BUDGET_MS,
                now
            ],
        )?;
        architecture::prepare(
            &tx,
            &creation,
            project_id,
            &root,
            (request.branch.as_deref().unwrap_or_default(), &seed_text),
            &models,
            rows.as_ref(),
        )?;
        if let Some(source) = &correction {
            stories::reuse_brief(&tx, &creation, &execution_id, source, &now)?;
        }
        if let Some(note_id) = &seed_note_id {
            tx.execute(
                "INSERT OR IGNORE INTO companion_note_feature_links(
                     note_id, project_id, feature_id, creation_id, linked_at)
                 VALUES(?1, ?2, ?3, ?4, ?5)",
                params![note_id, project_id, feature.id, creation, now],
            )?;
        }
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        self.feature_creation(&creation)?
            .ok_or_else(|| Error::Runtime("The creation is missing.".into()))
    }

    /// Feature ids started from a Companion note (`N244`, `I72`).
    pub fn feature_links_for_note(
        &self,
        project_id: &str,
        note_id: &str,
    ) -> Result<Vec<String>, Error> {
        let db = self.connection()?;
        let links = db
            .prepare(
                "SELECT feature_id FROM companion_note_feature_links
                  WHERE project_id=?1 AND note_id=?2 ORDER BY linked_at, feature_id",
            )?
            .query_map(params![project_id, note_id], |row| row.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        Ok(links)
    }

    /// A creation, as the journey shows it.
    pub fn feature_creation(&self, creation_id: &str) -> Result<Option<CreationView>, Error> {
        let db = self.connection()?;
        let Some(row) = creation_row(&db, "id", creation_id)? else {
            return Ok(None);
        };
        let brief = latest_artifact::<FeatureBriefV1>(&db, &row.id, "brief")?;
        let plan = latest_artifact::<FeaturePlanV1>(&db, &row.id, "plan")?;
        let plan_versions: Vec<u32> = db
            .prepare(
                "SELECT version FROM forge_creation_artifacts
                  WHERE creation_id=?1 AND kind='plan' ORDER BY version",
            )?
            .query_map([&row.id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let plan_check = latest_artifact::<Vec<PlanFindingV1>>(&db, &row.id, "plan_check")?;
        let (plan_review, plan_card_why, checklist_flags) =
            if let Some((plan_version, _, _)) = &plan {
                let latest_review: Option<(u32, String)> = db
                    .query_row(
                        "SELECT review_version, review_json FROM forge_creation_plan_reviews
                      WHERE creation_id=?1 AND plan_version=?2
                      ORDER BY review_version DESC LIMIT 1",
                        params![row.id, plan_version],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let mut flags_map: BTreeMap<String, (bool, Option<String>)> = BTreeMap::new();
                let flag_rows: Vec<(String, i64, Option<String>)> = db
                    .prepare(
                        "SELECT item_id, flagged, answer FROM forge_creation_checklist_flags
                      WHERE creation_id=?1 AND plan_version=?2 ORDER BY item_id",
                    )?
                    .query_map(params![row.id, plan_version], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })?
                    .collect::<Result<_, _>>()?;
                for (item_id, flagged, answer) in flag_rows {
                    flags_map.insert(item_id, (flagged != 0, answer));
                }
                if let Some((review_version, review_json)) = latest_review {
                    let parsed: PlanReviewV1 = serde_json::from_str(&review_json)
                        .map_err(|error| Error::Runtime(error.to_string()))?;
                    let mut why_map: BTreeMap<String, Vec<String>> = BTreeMap::new();
                    // L1: only criterion and task notes feed cards so `gap` ids never collide with
                    // task/criterion cards.
                    let note_rows: Vec<(String, String)> = db
                        .prepare(
                            "SELECT target_id, why_line FROM forge_creation_plan_review_notes
                          WHERE creation_id=?1 AND plan_version=?2 AND review_version=?3
                            AND target_kind IN ('criterion', 'task')
                          ORDER BY target_kind, target_id, why_line",
                        )?
                        .query_map(params![row.id, plan_version, review_version], |r| {
                            Ok((r.get(0)?, r.get(1)?))
                        })?
                        .collect::<Result<_, _>>()?;
                    for (target_id, line) in note_rows {
                        why_map.entry(target_id).or_default().push(line);
                    }
                    (Some((review_version, parsed)), why_map, flags_map)
                } else {
                    (None, BTreeMap::new(), flags_map)
                }
            } else {
                (None, BTreeMap::new(), BTreeMap::new())
            };
        let assessment = latest_artifact::<FeatureAssessmentV1>(&db, &row.id, "assessment")?;
        let mut notices = Vec::new();
        for list in [
            brief.as_ref().map(|item| item.2.clone()),
            plan.as_ref().map(|item| item.2.clone()),
            assessment.as_ref().map(|item| item.2.clone()),
        ]
        .into_iter()
        .flatten()
        {
            notices.extend(list);
        }
        let suggested_batches = if matches!(row.step, CreationStep::Wave | CreationStep::Ready) {
            self.story_batches_in(&db, &row)?
        } else {
            Vec::new()
        };
        Ok(Some(CreationView {
            architecture: self.creation_architecture_view(&db, &row)?,
            suggested_batches,
            spent_tokens: spent_tokens(&db, &row.execution_id)?,
            id: row.id,
            feature_id: row.feature_id,
            execution_id: row.execution_id,
            seed_note_id: row.seed_note_id,
            step: row.step,
            pause_reason: row.pause_reason,
            models: row.models,
            budget_tokens: row.budget_tokens,
            brief: brief.map(|(version, brief, _)| (version, brief)),
            plan: plan.map(|(version, plan, _)| (version, plan)),
            plan_versions,
            plan_findings: plan_check
                .map(|(_, findings, _)| findings)
                .unwrap_or_default(),
            plan_review,
            plan_card_why,
            checklist_flags,
            assessment: assessment.map(|(version, assessment, _)| (version, assessment)),
            notices,
            approved_versions: row.approved,
            wave: row.wave,
            wave_suggested: row.wave_suggested,
        }))
    }

    fn creation_of(&self, execution_id: &str) -> Result<Option<CreationRow>, Error> {
        creation_row(&*self.connection()?, "execution_id", execution_id)
    }

    /// What the host prepares for each agent of "Create feature": the frozen context, and the
    /// artifacts it reads, never the conversation of another agent (`N14`).
    #[cfg(test)]
    pub(crate) fn create_feature_context(
        &self,
        claim: &NodeClaim,
    ) -> Result<Option<String>, Error> {
        self.prepare_creation_context(claim, &mut Vec::new())
    }

    pub(crate) fn prepare_creation_context(
        &self,
        claim: &NodeClaim,
        transient: &mut Vec<String>,
    ) -> Result<Option<String>, Error> {
        let Some(creation) = self.creation_of(&claim.execution_id)? else {
            return Ok(None);
        };
        let db = self.connection()?;
        let frozen = &creation.frozen;
        let mut text =
            architecture::role_context(&db, &creation, claim.agent.id.as_str(), transient)?;
        let principles = || {
            let mut part = String::new();
            for file in &frozen.principles {
                part.push_str(&format!(
                    "### Principles: `{}` (sha256 {})\n```text\n{}\n```\n",
                    file.path, file.sha256, file.text
                ));
            }
            part
        };
        let features = || {
            let mut part = "### Known features (id: title)\n".to_owned();
            for (id, title) in &frozen.known_features {
                part.push_str(&format!("- `{id}`: {title}\n"));
            }
            part
        };
        if creation.seed_kind == "revision" {
            let missing = stories::missing(&db, &creation)?;
            let f = crate::feature_forge::service::feature(
                &db,
                &creation.project_id,
                &creation.feature_id,
            )?;
            text.push_str(&format!("### Corrective scope for approved revision {}\nReview only these obligations. The rest of the frozen Brief remains covered by the base revision.\n",f.revision));
            let obligations: Vec<_>=missing.iter().map(|c|serde_json::json!({"id":c.id,"description":c.description,
                        "storyIds":f.brief.criterion_stories.get(&c.id).cloned().unwrap_or_default()})).collect();
            text.push_str(&format!("### Missing criteria for this corrective revision\n{}\nPreserve ids and storyIds. Copy each description as outcome, splitting off its exact verification at ' Verify: ' when present.\n",json(&obligations)?));
        }
        match claim.agent.id.as_str() {
            AMBER => {
                text.push_str(&match creation.seed_kind.as_str() {
                    "note" => format!(
                        "### The developer's note, the first answer of the conversation\n{}\n\n",
                        creation.seed_text
                    ),
                    _ => format!("### The developer's idea\n{}\n\n", creation.seed_text),
                });
                text.push_str(&principles());
                text.push_str(&features());
                text.push_str("### Existing tasks (id: title · owner feature)\n");
                for task in &frozen.known_tasks {
                    text.push_str(&format!(
                        "- `{}`: {} · {}\n",
                        task.id,
                        task.title,
                        task.feature_id.as_deref().unwrap_or("no feature")
                    ));
                }
                text.push_str(&format!(
                    "\n### Repository\n- Branch `{}` at `{}`\n- {}\n",
                    frozen.branch,
                    frozen.revision,
                    if frozen.greenfield {
                        "No application code yet (greenfield)."
                    } else {
                        "An existing codebase."
                    }
                ));
            }
            COMPASS => {
                let Some((version, brief, _)) =
                    latest_artifact::<FeatureBriefV1>(&db, &creation.id, "brief")?
                else {
                    return Ok(None);
                };
                text.push_str(&format!(
                    "### The frozen Brief (version {version})\n```json\n{}\n```\n",
                    serde_json::to_string_pretty(&brief).unwrap_or_default()
                ));
                text.push_str(&principles());
                text.push_str("### Existing tasks\n");
                for task in &frozen.known_tasks {
                    text.push_str(&format!("- `{}`: {}\n", task.id, task.title));
                }
                text.push_str(&format!(
                    "### Inventory ({} files)\n{}\n",
                    frozen.inventory.len(),
                    frozen.inventory.join("\n")
                ));
                if frozen.greenfield {
                    text.push_str(
                        "\nThe project has no code yet: start with foundation tasks (wave 0).\n",
                    );
                }
                // The reviewer sends back a plan over this limit, so its author knows it.
                let version = crate::orchestration::PipelineVersion::for_new_batch(
                    Self::composition_settings_for(&db, &creation.project_id)?.enabled,
                );
                let limit = crate::feature_forge::batch_budget::batch_char_limit(
                    version,
                    PersistenceService::runtime_config_from(&db)?.context_chars_limit,
                );
                text.push_str(&format!(
                    "\n### Batch size\nThe host measures the frozen Brief and every task together against one batch of {limit} characters. Keep task descriptions and local criteria short, and do not add tasks the Brief does not need.\n"
                ));
            }
            PRUMO => {
                let Some((brief_version, brief, _)) =
                    latest_artifact::<FeatureBriefV1>(&db, &creation.id, "brief")?
                else {
                    return Ok(None);
                };
                let Some((plan_version, plan, plan_notices)) =
                    latest_artifact::<FeaturePlanV1>(&db, &creation.id, "plan")?
                else {
                    return Ok(None);
                };
                let host_findings =
                    latest_artifact::<Vec<PlanFindingV1>>(&db, &creation.id, "plan_check")?
                        .map(|(_, findings, _)| findings)
                        .unwrap_or_default();
                text.push_str(&format!(
                    "### The frozen Brief (version {brief_version})\n```json\n{}\n```\n### The Plan to review (version {plan_version})\n```json\n{}\n```\n",
                    serde_json::to_string_pretty(&brief).unwrap_or_default(),
                    serde_json::to_string_pretty(&plan).unwrap_or_default()
                ));
                if !host_findings.is_empty() {
                    text.push_str("### Host consistency report (`I5` & batch fit)\n");
                    for finding in &host_findings {
                        text.push_str(&format!(
                            "- [{:?}] `{}`: {}\n",
                            finding.severity, finding.target, finding.message
                        ));
                    }
                }
                if !plan_notices.is_empty() {
                    text.push_str("### Resolved destinations\n");
                    for notice in &plan_notices {
                        text.push_str(&format!("- {notice}\n"));
                    }
                }
                text.push_str(&principles());
                text.push_str(&format!(
                    "\n### Repository status\n- {}\n",
                    if frozen.greenfield {
                        "Greenfield (no application code yet): verify foundation tasks exist first."
                    } else {
                        "Existing codebase."
                    }
                ));
            }
            SEXTANT => {
                let Some((brief_version, brief, _)) =
                    latest_artifact::<FeatureBriefV1>(&db, &creation.id, "brief")?
                else {
                    return Ok(None);
                };
                let Some((plan_version, plan, _)) =
                    latest_artifact::<FeaturePlanV1>(&db, &creation.id, "plan")?
                else {
                    return Ok(None);
                };
                text.push_str(&format!(
                    "### The Brief (version {brief_version})\n```json\n{}\n```\n### The accepted Plan (version {plan_version})\n```json\n{}\n```\n",
                    serde_json::to_string_pretty(&brief).unwrap_or_default(),
                    serde_json::to_string_pretty(&plan).unwrap_or_default()
                ));
                if let Some(review_json) = db
                    .query_row(
                        "SELECT review_json FROM forge_creation_plan_reviews
                          WHERE creation_id=?1 AND plan_version=?2
                          ORDER BY review_version DESC LIMIT 1",
                        params![creation.id, plan_version],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?
                    && let Ok(review) = serde_json::from_str::<PlanReviewV1>(&review_json)
                {
                    text.push_str(&format!(
                        "### Prumo plan review summary ({})\n{}\n",
                        review.overall_verdict().as_str(),
                        review.summary
                    ));
                }
                text.push_str(&principles());
                text.push_str(&features());
                drop(db);
                if let Some(section) =
                    self.creation_decisions_section(&creation, &claim.node_run_id)?
                {
                    text.push('\n');
                    text.push_str(&section);
                }
            }
            _ => return Ok(None),
        }
        // "Mudar" (`I71`): what the developer changed in this step, until a newer delivery.
        let db = self.connection()?;
        if let Some((step, kind)) = step_of_agent(claim.agent.id.as_str()) {
            let latest = latest_version(&db, &creation.id, kind)?;
            let change: Option<String> = db
                .query_row(
                    "SELECT note FROM forge_creation_changes
                      WHERE creation_id=?1 AND step=?2 AND after_version=?3
                      ORDER BY id DESC LIMIT 1",
                    params![creation.id, step.as_db(), latest],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(note) = change {
                text.push_str(&format!(
                    "\n### The developer changed this step\nRedo it with this change; keep what it does not touch.\n{note}\n"
                ));
            }
        }
        text.push_str(&rupture::instructions(
            &db,
            &creation,
            claim.agent.id.as_str(),
        )?);
        Ok(Some(text))
    }

    /// The accepted decisions (M6), selected and sanitized by the host, with their handles.
    fn creation_decisions(
        &self,
        creation: &CreationRow,
    ) -> crate::feature_forge::preflight::DecisionInputs {
        let root = self
            .project_workspace_path(&creation.project_id)
            .unwrap_or_default();
        crate::feature_forge::preflight::read_decisions(
            self.database_path(),
            &creation.project_id,
            &root,
            Some(&creation.feature_id),
        )
    }

    fn creation_decisions_section(
        &self,
        creation: &CreationRow,
        node_run_id: &str,
    ) -> Result<Option<String>, Error> {
        let decisions = self.creation_decisions(creation);
        // Snapshot the exact handles/hashes delivered to this Sextant run so `settle_assessment`
        // validates against the same handle numbering even if Sky reindexes concurrently (M3).
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = store_artifact(
            &tx,
            &creation.id,
            "preflight_inputs",
            &decisions,
            &[],
            node_run_id,
            &now,
        )?;
        tx.commit()?;
        let sanitization = crate::sanitization::SanitizationStore::new(self.database_path());
        let policy = sanitization
            .policy_for_project(&creation.project_id)
            .map_err(|error| Error::Runtime(error.to_string()))?;
        Ok(crate::feature_forge::preflight::prompt_section_for_field(
            &decisions,
            "conflicts",
            &|path, content| {
                sanitization
                    .sanitize_source_with_policy(&policy, path, content)
                    .ok()
                    .map(|view| view.text)
            },
        ))
    }

    /// Loads the preflight decision inputs snapshotted for this Sextant run, falling back to a
    /// fresh read if the prompt was constructed directly in a unit test.
    fn decisions_for_assessment(
        &self,
        db: &Connection,
        creation: &CreationRow,
        node_run_id: &str,
    ) -> crate::feature_forge::preflight::DecisionInputs {
        let snapshotted: Option<String> = db
            .query_row(
                "SELECT artifact_json FROM forge_creation_artifacts
                  WHERE creation_id=?1 AND kind='preflight_inputs' AND execution_run=?2
                  ORDER BY version DESC LIMIT 1",
                params![creation.id, node_run_id],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if let Some(raw) = snapshotted
            && let Ok(inputs) = serde_json::from_str(&raw)
        {
            return inputs;
        }
        self.creation_decisions(creation)
    }

    /// The host's verdict on one delivery of "Create feature".
    ///
    /// Returns the canonical repaired JSON on acceptance (so `pipeline_artifacts` and
    /// `pipeline_exports` match `forge_creation_artifacts`), or `NodeAnswer::Rejected` on any
    /// contract/validation failure so the 3B return loop schedules automatic rounds and opens
    /// the `LoopExhausted` checkpoint (`N218`) when exhausted. Budget and pause state are
    /// synchronized inside `finish_pipeline_node` after `finished_at` and `terminal_run_id` are
    /// persisted (`I73`).
    pub(crate) fn create_feature_settle(
        &self,
        claim: &NodeClaim,
        raw: String,
        terminal_run_id: Option<String>,
    ) -> NodeAnswer {
        if claim.agent.id.as_str() == AMBER {
            let questions =
                crate::persistence_service::pipeline_checkpoints::parse_all_questions(&raw);
            if !questions.is_empty() {
                // `I63`: at most 3 blocking questions in the first conversation pass; any further
                // open choice must become a Brief assumption instead of asking a 4th question.
                match self.amber_questions_asked_in_pass(claim) {
                    Ok(asked)
                        if asked + questions.len()
                            > crate::persistence_service::pipeline_checkpoints::MAX_QUESTIONS_AT_ONCE =>
                    {
                        let remaining =
                            crate::persistence_service::pipeline_checkpoints::MAX_QUESTIONS_AT_ONCE
                                .saturating_sub(asked);
                        let message = if remaining == 0 {
                            "The first conversation pass already used its 3 blocking questions: convert remaining open choices into Brief assumptions with category and reason, and deliver the Brief JSON now.".to_owned()
                        } else {
                            format!(
                                "The first conversation pass has only {remaining} blocking question(s) left (at most 3 total): ask at most {remaining} or convert the rest into Brief assumptions."
                            )
                        };
                        return NodeAnswer::Rejected {
                            trigger: LoopTrigger::HostCheckFailed,
                            digest: digest(
                                LoopTrigger::HostCheckFailed,
                                vec![check("questions", message)],
                                None,
                            ),
                            terminal_run_id,
                        };
                    }
                    Ok(_) => {
                        return NodeAnswer::Answered {
                            raw,
                            terminal_run_id,
                        };
                    }
                    Err(error) => {
                        return NodeAnswer::Failed {
                            error: format!("Could not check conversation question budget: {error}"),
                            terminal_run_id,
                        };
                    }
                }
            }
        }
        let judged = match rupture::judge(self, claim, &raw) {
            Ok(Some(outcome)) => Ok(outcome),
            Err(e) => Err(e),
            Ok(None) => match claim.agent.id.as_str() {
                AMBER => self.settle_brief(claim, &raw),
                COMPASS => self.settle_plan(claim, &raw),
                PRUMO => self.settle_plan_review(claim, &raw),
                SEXTANT => self.settle_assessment(claim, &raw),
                _ => Ok(SettleOutcome::Accepted(raw)),
            },
        };
        match judged {
            Ok(SettleOutcome::Accepted(canonical)) => NodeAnswer::Answered {
                raw: canonical,
                terminal_run_id,
            },
            Ok(SettleOutcome::Rejected(back)) => NodeAnswer::Rejected {
                trigger: back.trigger,
                digest: back,
                terminal_run_id,
            },
            Err(error) => NodeAnswer::Failed {
                error: format!("The creation could not keep the answer: {error}"),
                terminal_run_id,
            },
        }
    }

    /// Counts how many questions Amber has already asked in the current conversation pass (since
    /// the start or since the last completed Brief delivery / `"Mudar"`).
    fn amber_questions_asked_in_pass(&self, claim: &NodeClaim) -> Result<usize, Error> {
        let db = self.connection()?;
        let last_brief_run: u32 = db.query_row(
            "SELECT COALESCE(MAX(run_index), 0) FROM pipeline_node_runs
              WHERE execution_id=?1 AND agent_id=?2 AND run_index < ?3
                AND status IN ('completed', 'reused')
                AND COALESCE(error, '') <> 'Asked the developer.'",
            params![claim.execution_id, AMBER, claim.run_index],
            |row| row.get(0),
        )?;
        let rows: Vec<(String, Option<String>)> = db
            .prepare(
                "SELECT c.id, b.questions_json FROM pipeline_checkpoints c
                   JOIN pipeline_node_runs r ON r.id=c.node_run_id
                   LEFT JOIN pipeline_question_batches b ON b.checkpoint_id=c.id
                  WHERE c.execution_id=?1 AND c.agent_id=?2
                    AND c.kind='question' AND c.state='answered'
                    AND r.run_index > ?3 AND r.run_index < ?4",
            )?
            .query_map(
                params![claim.execution_id, AMBER, last_brief_run, claim.run_index],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .collect::<Result<_, _>>()?;
        let mut total = 0usize;
        for (_, batch_json) in rows {
            if let Some(raw) = batch_json
                && let Ok(list) = serde_json::from_str::<Vec<serde_json::Value>>(&raw)
            {
                total += list.len().max(1);
            } else {
                total += 1;
            }
        }
        Ok(total)
    }

    /// Conferir o brief (`I64`): the type, the ids, the sources, assumptions, no secret, English
    /// prose; the slips in suggestion fields repaired with a notice.
    fn settle_brief(&self, claim: &NodeClaim, raw: &str) -> Result<SettleOutcome, Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(creation) = creation_row(&tx, "execution_id", &claim.execution_id)? else {
            return Ok(SettleOutcome::Accepted(raw.to_owned()));
        };
        if !creation_active_for_settle_in(&tx, &creation)? {
            return Ok(SettleOutcome::Accepted(raw.to_owned()));
        }
        let outcome = self.settle_brief_in(&tx, &creation, &claim.node_run_id, raw, &now)?;
        if matches!(outcome, SettleOutcome::Accepted(_)) {
            tx.commit()?;
        }
        Ok(outcome)
    }

    fn settle_brief_in(
        &self,
        tx: &Connection,
        creation: &CreationRow,
        node_run_id: &str,
        raw: &str,
        now: &str,
    ) -> Result<SettleOutcome, Error> {
        let mut brief: FeatureBriefV1 = match parse_json_answer(raw) {
            Ok(brief) => brief,
            Err(error) => {
                return Ok(SettleOutcome::Rejected(digest(
                    LoopTrigger::InvalidArtifact,
                    Vec::new(),
                    Some(format!(
                        "The Brief is outside its contract: {error}. Answer with the Brief's JSON object only, with exactly its fields."
                    )),
                )));
            }
        };
        if creation.seed_kind == "revision" {
            return Err(Error::Validation(
                "A corrective revision reuses the approved brief.".into(),
            ));
        }
        let mut failures = stories::brief_checks(&brief, creation.frozen.story_contract);
        // Answered questions of this conversation pass, as the budget of `I63` counts them.
        let asked:i64=tx.query_row("SELECT COALESCE(sum(max(1,coalesce(json_array_length(b.questions_json),1))),0)
             FROM pipeline_checkpoints c LEFT JOIN pipeline_question_batches b ON b.checkpoint_id=c.id
             JOIN pipeline_node_runs n ON n.id=c.node_run_id WHERE c.execution_id=?1 AND c.kind='question'
             AND c.state='answered' AND c.agent_id=?2 AND n.run_index>(SELECT coalesce(max(run_index),0)
             FROM pipeline_node_runs WHERE execution_id=?1 AND agent_id=?2 AND status IN ('completed','reused')
             AND coalesce(error,'')<>'Asked the developer.')",params![creation.execution_id,AMBER],|r|r.get(0))?;
        let placement =
            architecture::placement(self, tx, creation, &mut brief, &mut failures, asked < 3)?;
        if json(&brief)?.len() > crate::feature_forge::service::MAX_BRIEF_BYTES {
            failures.push(check(
                "briefSize",
                "Reduce the Brief to at most 250000 UTF-8 bytes, including its structured fields.",
            ));
        }
        if let Some(input) = brief
            .technical_direction
            .as_ref()
            .and_then(|d| d.developer_input.as_deref())
            && !stories::human_input(tx, creation, input)?
        {
            failures.push(check(
                "technicalDirection.developerInput",
                "Quote the developer's exact technical input or omit developerInput.",
            ));
        }
        for (field, text, max_chars) in [
            ("title", &brief.title, 200usize),
            ("objective", &brief.objective, 20_000),
            ("audience", &brief.audience, 8_000),
            ("behavior", &brief.behavior, 40_000),
            ("scope", &brief.scope, 20_000),
        ] {
            if text.trim().is_empty() {
                failures.push(check(field, "This field of the Brief is empty."));
            } else if text.chars().count() > max_chars || text.contains('\0') {
                failures.push(check(
                    field,
                    format!("This field exceeds its maximum size of {max_chars} characters."),
                ));
            } else if let Some(failure) = english(field, text) {
                failures.push(failure);
            }
        }
        if !brief.exclusions.trim().is_empty()
            && let Some(failure) = english("exclusions", &brief.exclusions)
        {
            failures.push(failure);
        }
        if !brief.pending_decisions.is_empty() {
            failures.push(check(
                "pendingDecisions",
                "Resolve pending decisions into assumptions or developer questions before delivering the Brief.",
            ));
        }
        for (index, decision) in brief.decisions.iter().enumerate() {
            if !decision.trim().is_empty()
                && let Some(failure) = english(&format!("decisions[{index}]"), decision)
            {
                failures.push(failure);
            }
        }
        for (index, prereq) in brief.suggested_prerequisites.iter().enumerate() {
            if !prereq.rationale.trim().is_empty()
                && let Some(failure) = english(
                    &format!("suggestedPrerequisites[{index}].rationale"),
                    &prereq.rationale,
                )
            {
                failures.push(failure);
            }
        }
        let whole = json(&brief)?;
        if holds_secret(&whole) {
            failures.push(check(
                "secrets",
                "The Brief holds a secret (a key or a token): remove it.",
            ));
        }
        // Validate assumptions against `assumptions.rs` (`I2`) rules.
        if brief.assumptions.len() > 32 {
            failures.push(check(
                "assumptions",
                "A Brief may contain at most 32 assumptions.",
            ));
        }
        let mut ids = BTreeSet::new();
        for assumption in &brief.assumptions {
            let valid_id = !assumption.id.is_empty()
                && assumption.id.len() <= 64
                && assumption
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
            if !valid_id || !ids.insert(assumption.id.clone()) {
                failures.push(check(
                    &format!("assumptions.{}", assumption.id),
                    "Each assumption needs a unique ASCII id (letters, digits, dashes or underscores, 1-64 bytes).",
                ));
            }
            if assumption.text.trim().is_empty()
                || assumption.reason.trim().is_empty()
                || assumption.text.chars().count() > 2_000
                || assumption.reason.chars().count() > 2_000
            {
                failures.push(check(
                    &format!("assumptions.{}", assumption.id),
                    "Each assumption needs non-empty text and reason (at most 2000 characters each).",
                ));
            } else {
                failures.extend(english(
                    &format!("assumptions.{}.text", assumption.id),
                    &assumption.text,
                ));
                failures.extend(english(
                    &format!("assumptions.{}.reason", assumption.id),
                    &assumption.reason,
                ));
            }
        }
        // Validate cited sources (`I64`): reject empty, forbidden, traversal, or missing files.
        let root_str: String = tx.query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [&creation.project_id],
            |row| row.get(0),
        )?;
        let root = Path::new(&root_str);
        // The refusal goes back to the agent, so it names the forms that pass.
        const ACCEPTED: &str = "Use the relative path of an existing workspace file, an id starting `star_`, `con_` or `seed:`, or an empty list.";
        for source in &brief.sources {
            let trimmed = source.trim();
            if trimmed.is_empty() {
                failures.push(check(
                    "sources",
                    format!("An entry in `sources` is empty. {ACCEPTED}"),
                ));
                continue;
            }
            if trimmed.starts_with("star_")
                || trimmed.starts_with("con_")
                || trimmed.starts_with("seed:")
            {
                continue;
            }
            match crate::orchestration::RelativeSourcePath::new(trimmed) {
                Err(_) => failures.push(check(
                    "sources",
                    format!("Source `{trimmed}` is not a safe workspace-relative path. {ACCEPTED}"),
                )),
                Ok(rel) => {
                    if crate::feature_forge::validate_destination_path(root, rel.as_str()).is_err()
                        || crate::orchestration::publication::observed_hash(root, rel.as_str())
                            .ok()
                            .flatten()
                            .is_none()
                    {
                        failures.push(check(
                            "sources",
                            format!("Source `{trimmed}` does not exist in the workspace or is not readable. {ACCEPTED}"),
                        ));
                    }
                }
            }
        }
        if !failures.is_empty() {
            return Ok(SettleOutcome::Rejected(digest(
                LoopTrigger::HostCheckFailed,
                failures,
                None,
            )));
        }
        if let Some(question) = placement {
            return Ok(SettleOutcome::Accepted(question));
        }
        // A suggestion is advisory: a slip is repaired or dropped with a notice (ADR-016).
        let mut notices = Vec::new();
        let features: BTreeMap<&str, &str> = creation
            .frozen
            .known_features
            .iter()
            .map(|(id, title)| (id.as_str(), title.as_str()))
            .collect();
        let tasks: BTreeMap<&str, &KnownTask> = creation
            .frozen
            .known_tasks
            .iter()
            .map(|task| (task.id.as_str(), task))
            .collect();
        let mut kept = Vec::new();
        let mut seen_prereqs = BTreeSet::new();
        for mut suggestion in std::mem::take(&mut brief.suggested_prerequisites) {
            if features.contains_key(suggestion.feature_id.as_str()) {
                if seen_prereqs.insert(suggestion.feature_id.clone()) {
                    kept.push(suggestion);
                }
            } else if let Some(task) = tasks.get(suggestion.feature_id.as_str()) {
                match task
                    .feature_id
                    .as_deref()
                    .filter(|owner| features.contains_key(owner))
                {
                    Some(owner) => {
                        notices.push(format!(
                            "{HOST_ADJUSTED}: \u{ab}{}\u{bb} is a task of \u{ab}{}\u{bb}, so that feature is the suggested prerequisite.",
                            task.title, features[owner]
                        ));
                        suggestion.feature_id = owner.to_owned();
                        if seen_prereqs.insert(suggestion.feature_id.clone()) {
                            kept.push(suggestion);
                        }
                    }
                    None => notices.push(format!(
                        "{HOST_ADJUSTED}: \u{ab}{}\u{bb} is a task of no known feature; that suggestion was dropped.",
                        task.title
                    )),
                }
            } else {
                notices.push(format!(
                    "{HOST_ADJUSTED}: `{}` is not a known feature; that suggestion was dropped.",
                    suggestion.feature_id
                ));
            }
        }
        brief.suggested_prerequisites = kept;
        let canonical = json(&brief)?;
        store_artifact(
            tx,
            &creation.id,
            "brief",
            &brief,
            &notices,
            node_run_id,
            now,
        )?;
        // Prune flags for assumptions resolved and removed in the new Brief version (H2).
        let existing_flags: Vec<String> = tx
            .prepare(
                "SELECT assumption_id FROM forge_creation_assumption_flags WHERE creation_id=?1",
            )?
            .query_map([&creation.id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for flagged_id in existing_flags {
            if !ids.contains(&flagged_id) {
                tx.execute(
                    "DELETE FROM forge_creation_assumption_flags
                      WHERE creation_id=?1 AND assumption_id=?2",
                    params![creation.id, flagged_id],
                )?;
            }
        }
        set_step(tx, &creation.id, CreationStep::Plan, now)?;
        Ok(SettleOutcome::Accepted(canonical))
    }

    /// Conferir o plano (`I65`): the `I5` consistency check, the batch it fits in and the
    /// destination the app would resolve today. A critical finding goes back to Compass.
    fn settle_plan(&self, claim: &NodeClaim, raw: &str) -> Result<SettleOutcome, Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(creation) = creation_row(&tx, "execution_id", &claim.execution_id)? else {
            return Ok(SettleOutcome::Accepted(raw.to_owned()));
        };
        if !creation_active_for_settle_in(&tx, &creation)? {
            return Ok(SettleOutcome::Accepted(raw.to_owned()));
        }
        let outcome = self.settle_plan_in(&tx, &creation, &claim.node_run_id, raw, &now)?;
        if matches!(outcome, SettleOutcome::Accepted(_)) {
            tx.commit()?;
        }
        Ok(outcome)
    }

    fn settle_plan_in(
        &self,
        tx: &Connection,
        creation: &CreationRow,
        node_run_id: &str,
        raw: &str,
        now: &str,
    ) -> Result<SettleOutcome, Error> {
        // H4 (`N299`): on a reviewer-rejected return round, Compass may append
        // `CONTEST <finding id>: <evidence>` lines after its Plan JSON. Strip them before parsing
        // JSON and re-attach them on acceptance so `finish_pipeline_node` records `contests` while
        // storing clean JSON in `pipeline_artifacts`.
        let reviewer_round = super::pipeline_loops::round_of(tx, node_run_id)?
            .is_some_and(|digest| digest.trigger == LoopTrigger::ReviewerRejected);
        let (body, contested) = if reviewer_round {
            super::pipeline_loops::split_contests(raw)
        } else {
            (raw.to_owned(), BTreeMap::new())
        };
        let plan: FeaturePlanV1 = match parse_json_answer(&body) {
            Ok(plan) => plan,
            Err(error) => {
                return Ok(SettleOutcome::Rejected(digest(
                    LoopTrigger::InvalidArtifact,
                    Vec::new(),
                    Some(format!("The Plan is outside its contract: {error}.")),
                )));
            }
        };
        let mut findings = plan.check();
        let (_, brief, _) = latest_artifact::<FeatureBriefV1>(tx, &creation.id, "brief")?
            .ok_or_else(|| Error::Validation("A plan needs a frozen brief.".into()))?;
        let (story_findings, mut prose) = stories::plan_checks(tx, creation, &brief, &plan)?;
        findings.extend(story_findings);
        architecture::validate_plan(tx, creation, &plan, &body, &mut prose)?;
        if plan.tasks.len() > 100 {
            prose.push(check("tasks", "A Plan may contain at most 100 tasks."));
        }
        for criterion in &plan.criteria {
            if criterion.outcome.trim().is_empty() || criterion.verify.trim().is_empty() {
                prose.push(check(
                    &criterion.id,
                    "Every acceptance criterion needs non-empty outcome and verify fields.",
                ));
            } else {
                prose.extend(english(&criterion.id, &criterion.outcome));
                prose.extend(english(
                    &format!("{}.verify", criterion.id),
                    &criterion.verify,
                ));
            }
            if !criterion.why.trim().is_empty() {
                prose.extend(english(&format!("{}.why", criterion.id), &criterion.why));
            }
        }
        for task in &plan.tasks {
            if task.title.trim().is_empty() || task.title.chars().count() > 200 {
                prose.push(check(
                    &task.id,
                    "Each task needs a non-empty title of at most 200 characters.",
                ));
            } else {
                prose.extend(english(&task.id, &task.title));
            }
            if task.description.trim().is_empty() || task.description.chars().count() > 20_000 {
                prose.push(check(
                    &format!("{}.description", task.id),
                    "Each task needs a non-empty description of at most 20000 characters.",
                ));
            } else {
                prose.extend(english(
                    &format!("{}.description", task.id),
                    &task.description,
                ));
            }
            if task.criteria.is_empty() || task.criteria.len() > 40 {
                prose.push(check(
                    &format!("{}.criteria", task.id),
                    "Each task needs between 1 and 40 local acceptance criteria.",
                ));
            }
            let mut local_ids = BTreeSet::new();
            for criterion in &task.criteria {
                if criterion.id.trim().is_empty()
                    || criterion.id.chars().count() > 80
                    || !local_ids.insert(criterion.id.as_str())
                {
                    prose.push(check(
                        &format!("{}.{}", task.id, criterion.id),
                        "Each task criterion needs a unique non-empty id (at most 80 characters).",
                    ));
                }
                if criterion.description.trim().is_empty()
                    || criterion.description.chars().count() > 4_000
                {
                    prose.push(check(
                        &format!("{}.{}", task.id, criterion.id),
                        "Each task criterion needs a non-empty description (at most 4000 characters).",
                    ));
                } else {
                    prose.extend(english(
                        &format!("{}.{}", task.id, criterion.id),
                        &criterion.description,
                    ));
                }
            }
        }
        if holds_secret(&json(&plan)?) {
            prose.push(check(
                "secrets",
                "The Plan holds a secret (a key or a token): remove it.",
            ));
        }
        let critical: Vec<FailedCheckV1> = findings
            .iter()
            .filter(|finding| finding.severity == CheckSeverityV1::Critical)
            .map(|finding| check(&finding.target, finding.message.clone()))
            .chain(prose)
            .collect();
        if !critical.is_empty() {
            return Ok(SettleOutcome::Rejected(digest(
                LoopTrigger::HostCheckFailed,
                critical,
                None,
            )));
        }
        // The batch the tasks fit in, with the admission's own count (ADR-016).
        let manifest = self.plan_preview_in(tx, creation, &brief, &plan)?;
        if json(&manifest.features[0].brief)?.len() > crate::feature_forge::service::MAX_BRIEF_BYTES
        {
            return Ok(SettleOutcome::Rejected(digest(
                LoopTrigger::HostCheckFailed,
                vec![check(
                    "briefSize",
                    "The approved brief including tasks would exceed 250000 UTF-8 bytes. Shorten or split the plan.",
                )],
                None,
            )));
        }
        let fit = self.plan_batch_fit_in(tx, creation, &plan, &manifest)?;
        if let Some(warning) = fit {
            findings.push(PlanFindingV1 {
                severity: CheckSeverityV1::High,
                target: "batch".into(),
                message: warning,
            });
        }
        let notices = self.plan_destinations_in(tx, creation, &plan)?;
        let canonical = json(&plan)?;
        let version = store_artifact(tx, &creation.id, "plan", &plan, &notices, node_run_id, now)?;
        architecture::record_fits(self, tx, creation, version, &plan)?;
        store_artifact(
            tx,
            &creation.id,
            "plan_check",
            &findings,
            &[],
            node_run_id,
            now,
        )?;
        // A card the developer accepted that did not change stays accepted (`I71`).
        if version > 1
            && let Some((_, previous, _)) =
                latest_artifact_version::<FeaturePlanV1>(tx, &creation.id, "plan", version - 1)?
        {
            for task in &plan.tasks {
                let unchanged = previous
                    .tasks
                    .iter()
                    .any(|before| before.id == task.id && before == task);
                if unchanged {
                    tx.execute(
                        "INSERT OR IGNORE INTO forge_creation_cards(creation_id, step, version,
                             card, decision, note, decided_at)
                         SELECT creation_id, step, ?3, card, decision, note, decided_at
                           FROM forge_creation_cards
                          WHERE creation_id=?1 AND step='plan' AND version=?2 AND card=?4
                            AND decision='accept'",
                        params![creation.id, version - 1, version, task.id],
                    )?;
                }
            }
        }
        // A new plan after an approval invalidates it: the developer saw another version.
        tx.execute(
            "UPDATE forge_creations SET approved_brief_version=NULL, approved_plan_version=NULL
              WHERE id=?1 AND approved_plan_version IS NOT NULL AND approved_plan_version<>?2",
            params![creation.id, version],
        )?;
        set_step(tx, &creation.id, CreationStep::Plan, now)?;
        let mut returned = canonical;
        for (id, evidence) in contested {
            returned.push_str(&format!("\nCONTEST {id}: {evidence}"));
        }
        Ok(SettleOutcome::Accepted(returned))
    }

    fn work_tasks_of(
        &self,
        creation: &CreationRow,
        plan: &FeaturePlanV1,
    ) -> Vec<crate::feature_forge::WorkTask> {
        plan.tasks
            .iter()
            .map(|task| crate::feature_forge::WorkTask {
                id: format!("{}:{}", creation.id, task.id),
                project_id: creation.project_id.clone(),
                revision: 1,
                draft: TaskDraft {
                    title: task.title.clone(),
                    kind: task_kind(task.kind),
                    description: task.description.clone(),
                    criteria: task
                        .criteria
                        .iter()
                        .map(|criterion| AcceptanceCriterion {
                            id: criterion.id.clone(),
                            description: criterion.description.clone(),
                        })
                        .collect(),
                    dependencies: task
                        .depends_on
                        .iter()
                        .map(|id| format!("{}:{id}", creation.id))
                        .collect(),
                    feature_id: Some(creation.feature_id.clone()),
                },
                feature_revision: None,
                state: "ready".into(),
                active_pulsation_id: None,
                completed_pulsation_id: None,
            })
            .collect()
    }

    /// A warning when the tasks do not fit one batch, with the admission's count.
    fn plan_batch_fit_in(
        &self,
        db: &Connection,
        creation: &CreationRow,
        plan: &FeaturePlanV1,
        manifest: &crate::feature_forge::BatchManifest,
    ) -> Result<Option<String>, Error> {
        let limit = PersistenceService::runtime_config_from(db)?.context_chars_limit;
        let (budget, warning) = self.preview_cost_in(db, creation, plan, manifest, limit)?;
        if warning.is_some() {
            return Ok(warning);
        }
        Ok((!budget.fits()).then(|| {
            format!(
                "The plan does not fit one batch: {} characters for a limit of {}. Split it into smaller features or batches.",
                budget.required_chars, budget.limit_chars
            )
        }))
    }

    /// The destination the app would resolve today for each task, as notices.
    fn plan_destinations_in(
        &self,
        db: &Connection,
        creation: &CreationRow,
        plan: &FeaturePlanV1,
    ) -> Result<Vec<String>, Error> {
        let root_str: String = db.query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [&creation.project_id],
            |row| row.get(0),
        )?;
        let root = Path::new(&root_str);
        let tasks = self.work_tasks_of(creation, plan);
        let hints: HashMap<String, String> = plan
            .tasks
            .iter()
            .filter_map(|task| {
                task.destination_hint
                    .clone()
                    .map(|hint| (format!("{}:{}", creation.id, task.id), hint))
            })
            .collect();
        let resolution =
            match crate::feature_forge::resolve_task_destinations(root, &tasks, &[], &hints) {
                Ok(resolution) => resolution,
                Err(error) => {
                    return Ok(vec![format!(
                        "The destinations could not be resolved: {error}"
                    )]);
                }
            };
        let mut notices: Vec<String> = resolution
            .task_destinations
            .iter()
            .map(|destination| {
                format!(
                    "`{}` would go to {}.",
                    destination
                        .task_id
                        .rsplit(':')
                        .next()
                        .unwrap_or(&destination.task_id),
                    destination
                        .paths
                        .iter()
                        .map(|path| format!("`{}`", path.as_str()))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })
            .collect();
        notices.extend(resolution.notices);
        Ok(notices)
    }

    /// Prumo (`I66`, `N250`, `I9`, `N309`): validates the independent Plan review contract
    /// (5–10 checklist items including all 3 fixed `N309` questions, valid criterion/task/gap
    /// targets, English prose, no secrets) and persists the review and per-card `"why"` notes.
    fn settle_plan_review(&self, claim: &NodeClaim, raw: &str) -> Result<SettleOutcome, Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(creation) = creation_row(&tx, "execution_id", &claim.execution_id)? else {
            return Ok(SettleOutcome::Accepted(raw.to_owned()));
        };
        if !creation_active_for_settle_in(&tx, &creation)? {
            return Ok(SettleOutcome::Accepted(raw.to_owned()));
        }
        let outcome = self.settle_plan_review_in(&tx, &creation, &claim.node_run_id, raw, &now)?;
        if matches!(outcome, SettleOutcome::Accepted(_)) {
            tx.commit()?;
        }
        Ok(outcome)
    }

    fn settle_plan_review_in(
        &self,
        tx: &Connection,
        creation: &CreationRow,
        node_run_id: &str,
        raw: &str,
        now: &str,
    ) -> Result<SettleOutcome, Error> {
        // L3: guard against duplicate inserts on the same `node_run_id`.
        if let Some(existing) = tx
            .query_row(
                "SELECT review_json FROM forge_creation_plan_reviews WHERE node_run_id=?1",
                [node_run_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            return Ok(SettleOutcome::Accepted(existing));
        }
        let review: PlanReviewV1 = match parse_json_answer(raw) {
            Ok(review) => review,
            Err(error) => {
                return Ok(SettleOutcome::Rejected(digest(
                    LoopTrigger::InvalidArtifact,
                    Vec::new(),
                    Some(format!(
                        "The Plan review is outside its contract: {error}. Answer with the PlanReviewV1 JSON object only."
                    )),
                )));
            }
        };
        let Some((plan_version, plan, _)) =
            latest_artifact::<FeaturePlanV1>(tx, &creation.id, "plan")?
        else {
            return Err(Error::Runtime("Prumo ran before a Plan was stored.".into()));
        };
        let mut failures: Vec<FailedCheckV1> = review
            .validate(&plan)
            .into_iter()
            .map(|error| check("plan_review", error))
            .collect();
        let canonical = json(&review)?;
        if holds_secret(&canonical) {
            failures.push(check(
                "secrets",
                "The Plan review holds a secret (a key or a token): remove it.",
            ));
        }
        if !review.summary.trim().is_empty() {
            failures.extend(english("summary", &review.summary));
        }
        for finding in &review.findings {
            if !finding.reason.trim().is_empty() {
                failures.extend(english(
                    &format!("findings.{}.reason", finding.id),
                    &finding.reason,
                ));
            }
        }
        for item in &review.checklist {
            if !item.question.trim().is_empty() {
                failures.extend(english(
                    &format!("checklist.{}.question", item.id),
                    &item.question,
                ));
            }
            if !item.note.trim().is_empty() {
                failures.extend(english(&format!("checklist.{}.note", item.id), &item.note));
            }
        }
        if !failures.is_empty() {
            return Ok(SettleOutcome::Rejected(digest(
                LoopTrigger::HostCheckFailed,
                failures,
                None,
            )));
        }
        let review_version: u32 = tx.query_row(
            "SELECT COALESCE(MAX(review_version), 0) + 1 FROM forge_creation_plan_reviews
              WHERE creation_id=?1 AND plan_version=?2",
            params![creation.id, plan_version],
            |row| row.get(0),
        )?;
        let overall = review.overall_verdict().as_str();
        tx.execute(
            "INSERT INTO forge_creation_plan_reviews(
                 id, creation_id, plan_version, review_version, node_run_id, verdict, summary,
                 review_json, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                Uuid::new_v4().to_string(),
                creation.id,
                plan_version,
                review_version,
                node_run_id,
                overall,
                review.summary.trim(),
                canonical,
                now
            ],
        )?;
        // Feed caveats and problems into each card's `"why"` line (`N250`).
        for finding in &review.findings {
            if matches!(
                finding.verdict,
                PlanReviewVerdictV1::Caveat | PlanReviewVerdictV1::Problem
            ) {
                tx.execute(
                    "INSERT OR IGNORE INTO forge_creation_plan_review_notes(
                         creation_id, plan_version, review_version, target_kind, target_id,
                         verdict, why_line)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        creation.id,
                        plan_version,
                        review_version,
                        finding.target_kind.as_str(),
                        finding.target_id.trim(),
                        finding.verdict.as_str(),
                        finding.reason.trim()
                    ],
                )?;
            }
        }
        let criterion_ids: BTreeSet<&str> = plan.criteria.iter().map(|c| c.id.as_str()).collect();
        let task_ids: BTreeSet<&str> = plan.tasks.iter().map(|t| t.id.as_str()).collect();
        for item in &review.checklist {
            if matches!(
                item.status,
                PlanReviewVerdictV1::Caveat | PlanReviewVerdictV1::Problem
            ) {
                let target = item.target_ref.trim();
                let kind = if criterion_ids.contains(target) {
                    PlanReviewTargetKindV1::Criterion
                } else if task_ids.contains(target) {
                    PlanReviewTargetKindV1::Task
                } else {
                    PlanReviewTargetKindV1::Gap
                };
                tx.execute(
                    "INSERT OR IGNORE INTO forge_creation_plan_review_notes(
                         creation_id, plan_version, review_version, target_kind, target_id,
                         verdict, why_line)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        creation.id,
                        plan_version,
                        review_version,
                        kind.as_str(),
                        target,
                        item.status.as_str(),
                        item.note.trim()
                    ],
                )?;
            }
        }
        set_step(tx, &creation.id, CreationStep::Plan, now)?;
        Ok(SettleOutcome::Accepted(canonical))
    }

    /// Conferir a avaliação (`I67`): the ranges, only the decisions and features the host
    /// delivered; the M6 finding is recorded. A recommendation never approves.
    fn settle_assessment(&self, claim: &NodeClaim, raw: &str) -> Result<SettleOutcome, Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(creation) = creation_row(&tx, "execution_id", &claim.execution_id)? else {
            return Ok(SettleOutcome::Accepted(raw.to_owned()));
        };
        if !creation_active_for_settle_in(&tx, &creation)? {
            return Ok(SettleOutcome::Accepted(raw.to_owned()));
        }
        let outcome = self.settle_assessment_in(&tx, &creation, &claim.node_run_id, raw, &now)?;
        if matches!(outcome, SettleOutcome::Accepted(_)) {
            tx.commit()?;
        }
        Ok(outcome)
    }

    fn settle_assessment_in(
        &self,
        tx: &Connection,
        creation: &CreationRow,
        node_run_id: &str,
        raw: &str,
        now: &str,
    ) -> Result<SettleOutcome, Error> {
        let mut assessment = match parse_assessment_answer(raw) {
            Ok(assessment) => assessment,
            Err(error) => {
                return Ok(SettleOutcome::Rejected(digest(
                    LoopTrigger::InvalidArtifact,
                    Vec::new(),
                    Some(format!("The Assessment is outside its contract: {error}.")),
                )));
            }
        };
        let mut failures: Vec<FailedCheckV1> = assessment
            .range_errors()
            .into_iter()
            .map(|error| check("ranges", error))
            .collect();
        let architecture_notes =
            architecture::assessment_checks(tx, creation, &mut assessment, &mut failures)?;
        let canonical = json(&assessment)?;
        if holds_secret(&canonical) {
            failures.push(check(
                "secrets",
                "The Assessment holds a secret (a key or a token): remove it.",
            ));
        }
        let decisions = self.decisions_for_assessment(tx, creation, node_run_id);
        let conflicts: Vec<crate::feature_forge::preflight::ArchitectureConflict> = assessment
            .conflicts
            .iter()
            .map(
                |conflict| crate::feature_forge::preflight::ArchitectureConflict {
                    decision_ref: conflict.decision_ref.clone(),
                    conflict: conflict.conflict.clone(),
                    severity: match conflict.severity {
                        ConflictSeverityV1::Blocking => {
                            crate::feature_forge::preflight::ConflictSeverity::Blocking
                        }
                        ConflictSeverityV1::Advisory => {
                            crate::feature_forge::preflight::ConflictSeverity::Advisory
                        }
                    },
                },
            )
            .collect();
        let arch = architecture::context(tx, &creation.id)?;
        let rule_ids = arch
            .iter()
            .flat_map(|a| a.rules.iter().map(|r| r.id.as_str()))
            .collect::<BTreeSet<_>>();
        if arch.is_some() {
            for conflict in assessment
                .conflicts
                .iter()
                .filter(|f| f.severity == ConflictSeverityV1::Blocking)
            {
                let linked = if let Some(path) = decisions.handle_path(&conflict.decision_ref) {
                    tx.query_row("SELECT r.id FROM architecture_rules r JOIN architecture_decision_paths p ON p.proposal_id=r.proposal_id
                        WHERE r.project_id=?1 AND r.state='active' AND p.path=?2",params![creation.project_id,path],|r|r.get::<_,String>(0)).optional()?
                        .is_some_and(|id|rule_ids.contains(id.as_str()))
                } else {
                    rule_ids.contains(conflict.decision_ref.as_str())
                };
                if !linked {
                    failures.push(check("conflicts","Only an accepted architecture rule can block the plan. Report other evidence as advisory."));
                }
            }
        }
        if let Err(error) = crate::feature_forge::preflight::validate_delivered_conflicts(
            &conflicts, &decisions, &rule_ids,
        ) {
            failures.push(check(
                "conflicts",
                format!("{error}: cite only the decisions the input lists."),
            ));
        }
        let known: BTreeSet<&str> = creation
            .frozen
            .known_features
            .iter()
            .map(|(id, _)| id.as_str())
            .collect();
        for (index, dependency) in assessment.dependencies.iter().enumerate() {
            if !known.contains(dependency.feature_id.as_str()) {
                failures.push(check(
                    &dependency.feature_id,
                    "This is not a known feature: cite only the features the input lists.",
                ));
            }
            if !dependency.rationale.trim().is_empty() {
                failures.extend(english(
                    &format!("dependencies[{index}].rationale"),
                    &dependency.rationale,
                ));
            }
        }
        for (field, text) in [
            ("rationale", &assessment.rationale),
            ("ice.impactWhy", &assessment.ice.impact_why),
            ("ice.confidenceWhy", &assessment.ice.confidence_why),
            ("ice.effortWhy", &assessment.ice.effort_why),
            ("dimensions.value", &assessment.dimensions.value),
            ("dimensions.alignment", &assessment.dimensions.alignment),
            ("dimensions.feasibility", &assessment.dimensions.feasibility),
            ("dimensions.usability", &assessment.dimensions.usability),
        ] {
            if !text.trim().is_empty() {
                failures.extend(english(field, text));
            }
        }
        for (index, conflict) in assessment.conflicts.iter().enumerate() {
            if !conflict.conflict.trim().is_empty() {
                failures.extend(english(
                    &format!("conflicts[{index}].conflict"),
                    &conflict.conflict,
                ));
            }
        }
        if !failures.is_empty() {
            return Ok(SettleOutcome::Rejected(digest(
                LoopTrigger::HostCheckFailed,
                failures,
                None,
            )));
        }
        if creation.seed_kind == "revision" {
            stories::missing(tx, creation)?;
            tx.execute("INSERT INTO forge_corrective_assessments(creation_id,node_run_id,inputs_json,conflicts_json)
                VALUES(?1,?2,?3,?4) ON CONFLICT(creation_id,node_run_id) DO UPDATE SET
                inputs_json=excluded.inputs_json,conflicts_json=excluded.conflicts_json",
                params![creation.id,node_run_id,json(&decisions)?,json(&conflicts)?])?;
        } else {
            let feature = crate::feature_forge::service::feature(
                tx,
                &creation.project_id,
                &creation.feature_id,
            )?;
            crate::feature_forge::service::insert_preflight_finding(
                tx,
                &creation.project_id,
                &feature,
                node_run_id,
                &decisions,
                &conflicts,
            )?;
        }
        let version = store_artifact(
            tx,
            &creation.id,
            "assessment",
            &assessment,
            &architecture_notes,
            node_run_id,
            now,
        )?;
        rupture::observe(self, tx, creation, version, &assessment, &decisions)?;
        set_step(tx, &creation.id, CreationStep::Assessment, now)?;
        let wrapped = json(&serde_json::json!({
            "message": { "assessment": canonical }
        }))?;
        Ok(SettleOutcome::Accepted(wrapped))
    }

    /// Validates and persists a developer's `EditAndApprove` JSON for `builtin:create-feature`
    /// inside the checkpoint/loop transaction so `I5`, secrets, English prose, `M6`, and
    /// `forge_creation_artifacts` are never bypassed (`C4`, `N218`). Returns `(canonical_json,
    /// plan_was_edited)` so `loops.rs` can distinguish unmodified "Proceed with warnings" from an
    /// edited new Plan version (`M2`).
    pub(crate) fn settle_edited_creation_in(
        &self,
        tx: &Connection,
        execution_id: &str,
        agent_id: &str,
        node_run_id: &str,
        raw: &str,
        now: &str,
    ) -> Result<(String, bool), Error> {
        let Some(creation) = creation_row(tx, "execution_id", execution_id)? else {
            return Ok((raw.to_owned(), true));
        };
        let mut plan_was_edited = true;
        let outcome = match agent_id {
            AMBER => self.settle_brief_in(tx, &creation, node_run_id, raw, now)?,
            COMPASS => {
                // If the developer chose "Proceed with warnings" without modifying the latest
                // validated Plan JSON, re-validate it against host criticals/prose/secrets and
                // keep the same plan version so Prumo's review notes stay bound to it (`I66`).
                if let Ok(parsed) = parse_json_answer::<FeaturePlanV1>(raw)
                    && let Some((_, existing, _)) =
                        latest_artifact::<FeaturePlanV1>(tx, &creation.id, "plan")?
                    && parsed == existing
                {
                    plan_was_edited = false;
                    let has_critical = parsed
                        .check()
                        .iter()
                        .any(|finding| finding.severity == CheckSeverityV1::Critical);
                    let canonical = json(&parsed)?;
                    if has_critical {
                        SettleOutcome::Rejected(digest(
                            LoopTrigger::HostCheckFailed,
                            vec![check("plan", "The Plan still has a host critical finding.")],
                            None,
                        ))
                    } else if holds_secret(&canonical) {
                        SettleOutcome::Rejected(digest(
                            LoopTrigger::HostCheckFailed,
                            vec![check("secrets", "The Plan holds a secret: remove it.")],
                            None,
                        ))
                    } else {
                        SettleOutcome::Accepted(canonical)
                    }
                } else {
                    self.settle_plan_in(tx, &creation, node_run_id, raw, now)?
                }
            }
            PRUMO => self.settle_plan_review_in(tx, &creation, node_run_id, raw, now)?,
            SEXTANT => self.settle_assessment_in(tx, &creation, node_run_id, raw, now)?,
            _ => SettleOutcome::Accepted(raw.to_owned()),
        };
        match outcome {
            SettleOutcome::Accepted(canonical) => {
                if agent_id == SEXTANT {
                    // `V105`: pipeline_exports(execution_id, node_run_id, agent_id, fields_json, created_at)
                    let fields_json = serde_json::from_str::<serde_json::Value>(&canonical)
                        .ok()
                        .and_then(|value| value.get("message").cloned())
                        .and_then(|message| serde_json::to_string(&message).ok())
                        .unwrap_or_else(|| canonical.clone());
                    tx.execute(
                        "INSERT INTO pipeline_exports(execution_id, node_run_id, agent_id, fields_json, created_at)
                         VALUES(?1, ?2, ?3, ?4, ?5)
                         ON CONFLICT(execution_id) DO UPDATE SET node_run_id=excluded.node_run_id,
                             agent_id=excluded.agent_id, fields_json=excluded.fields_json,
                             created_at=excluded.created_at",
                        params![execution_id, node_run_id, SEXTANT, fields_json, now],
                    )?;
                }
                Ok((canonical, plan_was_edited))
            }
            SettleOutcome::Rejected(back) => {
                let reason = back.build_error.unwrap_or_else(|| {
                    back.failed_tests
                        .into_iter()
                        .map(|f| format!("{}: {}", f.name, f.message))
                        .collect::<Vec<_>>()
                        .join("; ")
                });
                Err(Error::Validation(reason))
            }
        }
    }

    /// "Mudar" (`N65`, `N249`, `I71`): redoes the chosen step and what depends on it.
    /// Changing Conversation, Plan or Assessment reruns the affected agents without redoing
    /// preparation; changing Dependencies or Wave resets only those app nodes with zero agent
    /// invocations, keeping the approved Brief, Plan and Assessment intact.
    pub fn change_feature_creation(
        &self,
        creation_id: &str,
        step: CreationStep,
        note: &str,
    ) -> Result<(), Error> {
        self.change_creation_with_base(creation_id, step, note, None)
    }

    /// An explicit human review refreshes just the architecture input and
    /// invalidates the approval, without changing the frozen brief or models.
    pub fn review_creation_architecture(
        &self,
        creation_id: &str,
        plan_version: u32,
    ) -> Result<(), Error> {
        self.change_creation_with_base(
            creation_id,
            CreationStep::Plan,
            "Review this plan against the current architecture.",
            Some(plan_version),
        )
    }

    fn change_creation_with_base(
        &self,
        creation_id: &str,
        step: CreationStep,
        note: &str,
        refresh: Option<u32>,
    ) -> Result<(), Error> {
        let note = note.trim();
        let fresh = if let Some(expected) = refresh {
            let c = creation_row(&*self.connection()?, "id", creation_id)?
                .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
            let root = self.project_workspace_path(&c.project_id)?;
            let rows = self.checkout_generation_rows(&c.project_id)?;
            Some((expected, root, rows))
        } else {
            None
        };
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.change_creation_in(&tx, creation_id, step, note, fresh, &now)?;
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(())
    }

    /// The change itself, inside a transaction a caller may go on with.
    fn change_creation_in(
        &self,
        tx: &Connection,
        creation_id: &str,
        step: CreationStep,
        note: &str,
        fresh: Option<FreshBase>,
        now: &str,
    ) -> Result<(), Error> {
        if note.is_empty() {
            return Err(Error::Validation("Say what to change.".into()));
        }
        let Some(creation) = creation_row(tx, "id", creation_id)? else {
            return Err(Error::NotFound("No such creation.".into()));
        };
        if matches!(
            creation.step,
            CreationStep::Done | CreationStep::Archived | CreationStep::Stopped
        ) {
            return Err(Error::Validation(
                "A finished, archived or stopped creation cannot change.".into(),
            ));
        }
        if creation.seed_kind == "revision" && step == CreationStep::Conversation {
            return Err(Error::Validation(
                "Start at Plan to preserve the approved brief.".into(),
            ));
        }
        if rupture::active(tx, &creation.id)? {
            return Err(Error::Validation(
                "Finish the pending architecture comparison first.".into(),
            ));
        }
        // Once Pronto Phase 1 has committed the approved feature revision, no further step edits
        // are allowed: finish/reconcile the committed publication instead (`C2`, `N249`).
        if pronto_phase1_committed(tx, &creation)? {
            return Err(Error::Validation(
                "This feature's approval has already committed; resolve publication and finish it."
                    .into(),
            ));
        }
        if matches!(step, CreationStep::Dependencies | CreationStep::Wave) {
            if creation.approved.is_none() {
                return Err(Error::Validation(
                    "Approve the Assessment before changing dependencies or wave.".into(),
                ));
            }
            if step == CreationStep::Wave
                && !matches!(creation.step, CreationStep::Wave | CreationStep::Ready)
            {
                return Err(Error::Validation("The wave is not open yet.".into()));
            }
            if step == CreationStep::Dependencies
                && !matches!(
                    creation.step,
                    CreationStep::Dependencies | CreationStep::Wave | CreationStep::Ready
                )
            {
                return Err(Error::Validation(
                    "The dependencies are not open yet.".into(),
                ));
            }
            let after = latest_version(tx, &creation.id, "assessment")?;
            tx.execute(
                "INSERT INTO forge_creation_changes(creation_id, step, after_version, note, created_at)
                 VALUES(?1, ?2, ?3, ?4, ?5)",
                params![creation.id, step.as_db(), after, note, now],
            )?;
            tx.execute(
                "UPDATE forge_creations SET wave=NULL, wave_suggested=NULL, step=?2, updated_at=?3
                  WHERE id=?1",
                params![creation.id, step.as_db(), now],
            )?;
            return Ok(());
        }
        let nodes = super::pipeline_engine::latest_nodes(tx, &creation.execution_id)?;
        // H3: in-flight creations started under V110 have a pinned 3-agent definition without
        // `prumo`; only include `PRUMO` when it exists in `pipeline_node_runs`.
        let mut agents: Vec<&str> = match step {
            CreationStep::Conversation => vec![AMBER, COMPASS],
            CreationStep::Plan => vec![COMPASS],
            CreationStep::Assessment => vec![SEXTANT],
            _ => {
                return Err(Error::Validation(
                    "Only the conversation, the plan, the assessment, the dependencies or the wave can change.".into(),
                ));
            }
        };
        if matches!(step, CreationStep::Conversation | CreationStep::Plan) {
            if nodes.contains_key(PRUMO) {
                agents.push(PRUMO);
            }
            agents.push(SEXTANT);
        }
        let status: String = tx.query_row(
            "SELECT status FROM pipeline_executions WHERE id=?1",
            [&creation.execution_id],
            |row| row.get(0),
        )?;
        let reopen_completed = status == "completed"
            && matches!(
                creation.step,
                CreationStep::Dependencies | CreationStep::Wave | CreationStep::Ready
            );
        let reopen_paused =
            status == "paused" && creation.pause_reason.as_deref() != Some("budget");
        if status != "running" && !reopen_completed && !reopen_paused {
            return Err(Error::Validation(
                "The creation is not running: extend budget or resume it first.".into(),
            ));
        }
        let working: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_node_runs
                WHERE execution_id=?1 AND status='running')",
            [&creation.execution_id],
            |row| row.get(0),
        )?;
        if working {
            return Err(Error::Validation(
                "An agent is still working: change it when it finishes.".into(),
            ));
        }
        if let Some((expected, root, rows)) = fresh {
            if expected == 0
                || latest_version(tx, &creation.id, "plan")? != expected
                || checkout_branch(&root) != creation.frozen.branch
            {
                return Err(Error::Validation(
                    "Review the current plan and checkout first.".into(),
                ));
            }
            if tx.execute("INSERT OR IGNORE INTO forge_prior_architecture(creation_id,plan_version,context_json)
                SELECT creation_id,?2,context_json FROM forge_creation_architecture WHERE creation_id=?1",
                params![creation.id,expected])?!=1{
                return Err(Error::Validation("This plan is already being reviewed.".into()));
            }
            tx.execute(
                "DELETE FROM forge_creation_architecture WHERE creation_id=?1",
                [&creation.id],
            )?;
            architecture::prepare(
                tx,
                &creation.id,
                &creation.project_id,
                &root,
                (&creation.frozen.branch, &creation.seed_text),
                &creation.models,
                rows.as_ref(),
            )?;
            tx.execute("UPDATE forge_architecture_cards SET state='answered' WHERE project_id=?1 AND feature_id=?2 AND kind='review_plan'",params![creation.project_id,creation.feature_id])?;
        }
        let (_, kind) = step_of_agent(agents[0]).unwrap_or((step, "brief"));
        let after = latest_version(tx, &creation.id, kind)?;
        if after == 0 {
            return Err(Error::Validation("This step has not delivered yet.".into()));
        }
        tx.execute(
            "INSERT INTO forge_creation_changes(creation_id, step, after_version, note, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![creation.id, step.as_db(), after, note, now],
        )?;
        // M4: changing Conversation or Plan invalidates prior N121 card-note delivery digests so
        // legitimate notes on the revised plan are never suppressed.
        if matches!(step, CreationStep::Conversation | CreationStep::Plan) {
            tx.execute(
                "DELETE FROM forge_creation_card_note_deliveries WHERE creation_id=?1",
                [&creation.id],
            )?;
        }
        // The step waiting for the developer gives way, stale `'adjusting'` guidance on redone
        // agents is retired, loop budgets are reset (`H6`), and waiting runs are cancelled.
        crate::persistence_service::pipeline_checkpoints::stop_checkpoints_in(
            tx,
            &creation.execution_id,
            now,
        )?;
        for agent in &agents {
            tx.execute(
                "UPDATE pipeline_checkpoints SET state='stopped', resolved_at=COALESCE(resolved_at, ?3)
                  WHERE execution_id=?1 AND agent_id=?2 AND state='adjusting'",
                params![creation.execution_id, agent, now],
            )?;
            tx.execute(
                "DELETE FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
                params![creation.execution_id, agent],
            )?;
        }
        tx.execute(
            "UPDATE pipeline_node_runs SET status='cancelled', finished_at=?2
              WHERE execution_id=?1 AND status='waiting'",
            params![creation.execution_id, now],
        )?;
        if reopen_completed || reopen_paused {
            tx.execute(
                "UPDATE pipeline_executions SET status='running', finished_at=NULL, error=NULL, updated_at=?2
                  WHERE id=?1",
                params![creation.execution_id, now],
            )?;
        }
        for agent in &agents {
            let node = nodes
                .get(*agent)
                .ok_or_else(|| Error::Runtime(format!("`{agent}` has no run to redo.")))?;
            tx.execute(
                "INSERT INTO pipeline_node_runs(id, execution_id, agent_id, run_index,
                     agent_version, agent_json, status, created_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, 'waiting', ?7)",
                params![
                    Uuid::new_v4().to_string(),
                    creation.execution_id,
                    agent,
                    node.run_index + 1,
                    node.agent_version,
                    node.agent_json,
                    now
                ],
            )?;
        }
        tx.execute(
            "UPDATE forge_creations
                SET approved_brief_version=NULL, approved_plan_version=NULL,
                    wave=NULL, wave_suggested=NULL, pause_reason=NULL, updated_at=?2
              WHERE id=?1",
            params![creation.id, now],
        )?;
        set_step(tx, &creation.id, step, now)
    }

    /// "A little more": the budget grows and the creation goes on (`N255`).
    pub fn extend_creation_budget(&self, creation_id: &str) -> Result<(), Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(creation) = creation_row(&tx, "id", creation_id)? else {
            return Err(Error::NotFound("No such creation.".into()));
        };
        if matches!(
            creation.step,
            CreationStep::Done | CreationStep::Archived | CreationStep::Stopped
        ) {
            return Err(Error::Validation(
                "A finished, archived or stopped creation cannot extend its budget.".into(),
            ));
        }
        let was_budget_pause = creation.pause_reason.as_deref() == Some("budget");
        // M6: if an exhausted loop still holds the creation paused after the budget is extended,
        // restore `pause_reason = 'loop_exhausted'` rather than clearing it to NULL.
        let still_loop_exhausted: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pipeline_node_loops
                WHERE execution_id=?1 AND state='exhausted')",
            [&creation.execution_id],
            |row| row.get(0),
        )?;
        let next_reason: Option<&str> = if was_budget_pause {
            still_loop_exhausted.then_some("loop_exhausted")
        } else {
            creation.pause_reason.as_deref()
        };
        tx.execute(
            "UPDATE forge_creations
                SET budget_tokens=budget_tokens+?2, budget_ms=budget_ms+?4,
                    pause_reason=?5, updated_at=?3
              WHERE id=?1",
            params![
                creation.id,
                CREATION_EXTRA_TOKENS,
                now,
                CREATION_EXTRA_MS,
                next_reason
            ],
        )?;
        // Only resume when paused due to budget and no exhausted loop or non-budget pause holds it.
        if was_budget_pause && !still_loop_exhausted {
            tx.execute(
                "UPDATE pipeline_executions SET status='running', updated_at=?2
                  WHERE id=?1 AND status='paused' AND pause_requested=0",
                params![creation.execution_id, now],
            )?;
            super::pipeline_engine::settle_execution(&tx, &creation.execution_id, &now)?;
        }
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(())
    }

    /// "Stop": the creation ends where it stands in one transaction; the feature stays in Arriving.
    pub fn stop_feature_creation(&self, creation_id: &str) -> Result<(), Error> {
        let now = now_text(self);
        let processes = {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let Some(creation) = creation_row(&tx, "id", creation_id)? else {
                return Err(Error::NotFound("No such creation.".into()));
            };
            if matches!(creation.step, CreationStep::Done | CreationStep::Archived) {
                return Err(Error::Validation(
                    "A finished or archived creation cannot be stopped.".into(),
                ));
            }
            if creation.step == CreationStep::Stopped {
                tx.commit()?;
                return Ok(());
            }
            if creation.step == CreationStep::Ready && pronto_phase1_committed(&tx, &creation)? {
                return Err(Error::Validation(
                    "Finish the already approved publication before leaving this creation.".into(),
                ));
            }
            let processes = super::pipeline_engine::stop_execution_in(
                &tx,
                &creation.execution_id,
                crate::pipeline_files::execution::ExecutionStatus::Cancelled,
                Some("The developer stopped this feature creation."),
                &now,
            )?;
            tx.execute(
                "UPDATE forge_creations SET step='stopped', pause_reason=NULL, updated_at=?2
                  WHERE id=?1",
                params![creation.id, now],
            )?;
            tx.commit()?;
            processes
        };
        self.cancel_node_processes(&processes);
        Ok(())
    }

    /// The developer's answer to one card of the Plan (`N113`, `N121`). Dependency cards go
    /// through `decide_creation_dependency` so cycle and target checks are never bypassed (`H8`).
    pub fn decide_creation_card(
        &self,
        creation_id: &str,
        step: CreationStep,
        version: u32,
        card: &str,
        decision: CardDecision,
        note: Option<&str>,
    ) -> Result<(), Error> {
        if step != CreationStep::Plan {
            return Err(Error::Validation(
                "Only Plan cards use decide_creation_card; use decide_creation_dependency for dependencies.".into(),
            ));
        }
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(creation) = creation_row(&tx, "id", creation_id)? else {
            return Err(Error::NotFound("No such creation.".into()));
        };
        if creation.step != CreationStep::Plan {
            return Err(Error::Validation(
                "The Plan cards are not open for decisions right now.".into(),
            ));
        }
        let latest =
            latest_artifact::<FeaturePlanV1>(&tx, &creation.id, "plan")?.map(|item| item.0);
        if latest != Some(version) {
            return Err(Error::Validation(
                "This card belongs to an older version of the plan.".into(),
            ));
        }
        if decision != CardDecision::Accept && note.is_none_or(|note| note.trim().is_empty()) {
            return Err(Error::Validation(
                "Adjusting or refusing a card needs a note.".into(),
            ));
        }
        tx.execute(
            "INSERT INTO forge_creation_cards(creation_id, step, version, card, decision, note, decided_at)
             VALUES(?1, 'plan', ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(creation_id, step, version, card) DO UPDATE SET
               decision=excluded.decision, note=excluded.note, decided_at=excluded.decided_at",
            params![creation.id, version, card, decision.as_db(), note, now],
        )?;
        // M4: accepting a card clears any prior N121 delivered-note digest for that card so a
        // later adjustment on a subsequent plan version is never suppressed.
        if decision == CardDecision::Accept {
            tx.execute(
                "DELETE FROM forge_creation_card_note_deliveries
                  WHERE creation_id=?1 AND card_id=?2",
                params![creation.id, card],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn pending_checkpoint_in(
        db: &Connection,
        execution_id: &str,
        agent: &str,
    ) -> Result<Option<String>, Error> {
        // C2: match ONLY `agent_review` checkpoints (never `loop_exhausted` or `question`).
        Ok(db
            .query_row(
                "SELECT id FROM pipeline_checkpoints
                  WHERE execution_id=?1 AND agent_id=?2
                    AND kind='agent_review' AND state='pending'",
                params![execution_id, agent],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Reads a specific historical Plan version intact (`I66`, `N250`).
    pub fn creation_plan_version(
        &self,
        creation_id: &str,
        version: u32,
    ) -> Result<Option<FeaturePlanV1>, Error> {
        let db = self.connection()?;
        Ok(
            latest_artifact_version::<FeaturePlanV1>(&db, creation_id, "plan", version)?
                .map(|(_, plan, _)| plan),
        )
    }

    /// Reads every Prumo review recorded for `(creation_id, plan_version)` in order (`I66`).
    pub fn creation_plan_reviews(
        &self,
        creation_id: &str,
        plan_version: u32,
    ) -> Result<Vec<(u32, PlanReviewV1)>, Error> {
        let db = self.connection()?;
        let rows: Vec<(u32, String)> = db
            .prepare(
                "SELECT review_version, review_json FROM forge_creation_plan_reviews
                  WHERE creation_id=?1 AND plan_version=?2 ORDER BY review_version",
            )?
            .query_map(params![creation_id, plan_version], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        rows.into_iter()
            .map(|(version, raw)| {
                let review = serde_json::from_str(&raw)
                    .map_err(|error| Error::Runtime(error.to_string()))?;
                Ok((version, review))
            })
            .collect()
    }

    /// Flags or resolves an `I9` quality checklist item (`I66`, `I9`). Unreviewed items warn
    /// without blocking; a flagged item blocks approval and Pronto until answered/cleared.
    pub fn flag_creation_checklist_item(
        &self,
        creation_id: &str,
        plan_version: u32,
        item_id: &str,
        flagged: bool,
        answer: Option<&str>,
    ) -> Result<(), Error> {
        let item_id = item_id.trim();
        if plan_version == 0 {
            return Err(Error::Validation(
                "Checklist flags require plan version 1 or higher.".into(),
            ));
        }
        if item_id.is_empty() {
            return Err(Error::Validation("A checklist item id is required.".into()));
        }
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let creation = creation_row(&tx, "id", creation_id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        if matches!(
            creation.step,
            CreationStep::Done | CreationStep::Archived | CreationStep::Stopped
        ) {
            return Err(Error::Validation(
                "A finished, archived or stopped creation cannot change checklist flags.".into(),
            ));
        }
        if flagged {
            let latest_review_json: Option<String> = tx
                .query_row(
                    "SELECT review_json FROM forge_creation_plan_reviews
                      WHERE creation_id=?1 AND plan_version=?2
                      ORDER BY review_version DESC LIMIT 1",
                    params![creation.id, plan_version],
                    |row| row.get(0),
                )
                .optional()?;
            let known = latest_review_json
                .and_then(|raw| serde_json::from_str::<PlanReviewV1>(&raw).ok())
                .is_some_and(|review| review.checklist.iter().any(|item| item.id == item_id));
            if !known {
                return Err(Error::Validation(
                    "The plan review has no such checklist item.".into(),
                ));
            }
            tx.execute(
                "INSERT INTO forge_creation_checklist_flags(
                     creation_id, plan_version, item_id, flagged, answer, updated_at)
                 VALUES(?1, ?2, ?3, 1, ?4, ?5)
                 ON CONFLICT(creation_id, plan_version, item_id) DO UPDATE SET
                   flagged=1, answer=excluded.answer, updated_at=excluded.updated_at",
                params![
                    creation.id,
                    plan_version,
                    item_id,
                    answer.map(str::trim).filter(|s| !s.is_empty()),
                    now
                ],
            )?;
        } else {
            // L2: never insert orphan `flagged=0` rows for nonexistent items; clear existing flags.
            tx.execute(
                "UPDATE forge_creation_checklist_flags
                    SET flagged=0, answer=?4, updated_at=?5
                  WHERE creation_id=?1 AND plan_version=?2 AND item_id=?3",
                params![
                    creation.id,
                    plan_version,
                    item_id,
                    answer.map(str::trim).filter(|s| !s.is_empty()),
                    now
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// "Proceed with warnings" (`N218`, `I66`): after Compass exhausts its automatic rounds on
    /// Prumo's rejection, lets the developer carry the validated plan forward to the Plan cards
    /// checkpoint (`K1`) with Prumo's warnings attached. Runs atomically inside one `Immediate`
    /// transaction (`H5`, `I37`) and NEVER bypasses host `Critical` (`I5`), mandatory decisions,
    /// or `M6`.
    pub fn proceed_creation_plan_with_warnings(
        &self,
        creation_id: &str,
        command_id: &str,
    ) -> Result<super::pipeline_loops::LoopActionOutcome, Error> {
        if command_id.trim().is_empty() {
            return Err(Error::Validation("A command id is required.".into()));
        }
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(first_outcome) = tx
            .query_row(
                "SELECT outcome FROM pipeline_loop_actions WHERE command_id=?1",
                [command_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            return Ok(super::pipeline_loops::LoopActionOutcome::Duplicate { first_outcome });
        }
        let creation = creation_row(&tx, "id", creation_id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        if creation.step != CreationStep::Plan {
            return Ok(super::pipeline_loops::LoopActionOutcome::Refused {
                reason: "The plan is not paused after Prumo review.".into(),
            });
        }
        let Some((_, plan, _)) = latest_artifact::<FeaturePlanV1>(&tx, &creation.id, "plan")?
        else {
            return Ok(super::pipeline_loops::LoopActionOutcome::Refused {
                reason: "No validated Plan exists to proceed with.".into(),
            });
        };
        if plan
            .check()
            .iter()
            .any(|finding| finding.severity == CheckSeverityV1::Critical)
        {
            return Ok(super::pipeline_loops::LoopActionOutcome::Refused {
                reason:
                    "Cannot proceed with warnings while a host critical finding (`I5`) remains."
                        .into(),
            });
        }
        let plan_json = json(&plan)?;
        let (outcome, processes) = self.resolve_loop_exhausted_in(
            &tx,
            &creation.execution_id,
            COMPASS,
            ikore_contracts::loop_contract::LoopExhaustedAction::EditAndApprove,
            command_id,
            Some(plan_json),
            Some("reviewer_rejected"),
            &now,
        )?;
        tx.commit()?;
        self.cancel_node_processes(&processes);
        if matches!(outcome, super::pipeline_loops::LoopActionOutcome::Applied) {
            self.runtime_control.wakeup.notify_waiters();
        }
        Ok(outcome)
    }

    /// The Plan's checkpoint (`N249`, `N121`, `I66`): accepted as a whole when no card is refused
    /// or adjusted and no general note is given; otherwise "Ask for another plan" sends ONLY the
    /// unsent/edited pertinent card notes (`adjust`/`refuse`) and the general note, creates plan
    /// version `version + 1` keeping previous versions intact, and runs Prumo again on it.
    pub fn answer_creation_plan(
        &self,
        creation_id: &str,
        version: u32,
        general_note: Option<&str>,
    ) -> Result<(), Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(creation) = creation_row(&tx, "id", creation_id)? else {
            return Err(Error::NotFound("No such creation.".into()));
        };
        if creation.step != CreationStep::Plan {
            return Err(Error::Validation("The plan is not waiting for you.".into()));
        }
        let latest =
            latest_artifact::<FeaturePlanV1>(&tx, &creation.id, "plan")?.map(|item| item.0);
        if latest != Some(version) {
            return Err(Error::Validation(
                "This is an older version of the plan.".into(),
            ));
        }
        let notes: Vec<(String, String, Option<String>)> = tx
            .prepare(
                "SELECT card, decision, note FROM forge_creation_cards
                  WHERE creation_id=?1 AND step='plan' AND version=?2 AND decision<>'accept'
                  ORDER BY card",
            )?
            .query_map(params![creation.id, version], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<_, _>>()?;
        let checkpoint = Self::pending_checkpoint_in(&tx, &creation.execution_id, COMPASS)?
            .ok_or_else(|| Error::Validation("The plan is not waiting for you.".into()))?;
        let trimmed_general = general_note.map(str::trim).filter(|note| !note.is_empty());
        let mut delivered_notes: Vec<(String, String)> = Vec::new();
        let decision = if notes.is_empty() && trimmed_general.is_none() {
            super::pipeline_checkpoints::CheckpointDecision::Approve
        } else {
            // `N121`: send only pertinent card notes not already sent (or edited since last send),
            // plus the general note. Accepted cards and unchanged previously sent notes stay out.
            let mut note = String::new();
            if let Some(general) = trimmed_general {
                note.push_str(&format!("General note: {general}\n"));
            }
            for (card, card_decision, text) in &notes {
                let body = text.as_deref().unwrap_or("").trim();
                if body.is_empty() {
                    continue;
                }
                let digest_hex =
                    crate::exchange::render::sha256_hex(&format!("{card_decision}:{body}"));
                let already_sent: Option<String> = tx
                    .query_row(
                        "SELECT sent_note_sha256 FROM forge_creation_card_note_deliveries
                          WHERE creation_id=?1 AND card_id=?2",
                        params![creation.id, card],
                        |row| row.get(0),
                    )
                    .optional()?;
                if already_sent.as_deref() == Some(digest_hex.as_str()) {
                    continue;
                }
                note.push_str(&format!(
                    "Card `{card}` (plan v{version}, {card_decision}): {body}\n"
                ));
                delivered_notes.push((card.clone(), digest_hex));
            }
            if note.trim().is_empty() {
                return Err(Error::Validation(
                    "Add a new or edited card note or a general note before asking for another plan.".into(),
                ));
            }
            super::pipeline_checkpoints::CheckpointDecision::RequestAdjustment { note }
        };
        let approve = matches!(
            decision,
            super::pipeline_checkpoints::CheckpointDecision::Approve
        );
        let command_id = format!("creation-plan-{creation_id}-{version}-{}", Uuid::new_v4());
        let (outcome, processes) = self.resolve_non_loop_checkpoint_in(
            &tx,
            &checkpoint,
            decision,
            &command_id,
            None,
            &now,
        )?;
        match outcome {
            super::pipeline_checkpoints::CheckpointOutcome::Applied => {
                if approve {
                    set_step(&tx, &creation.id, CreationStep::Assessment, &now)?;
                } else {
                    for (card_id, digest_hex) in delivered_notes {
                        tx.execute(
                            "INSERT INTO forge_creation_card_note_deliveries(
                                 creation_id, card_id, sent_note_sha256, sent_for_plan_version,
                                 sent_at)
                             VALUES(?1, ?2, ?3, ?4, ?5)
                             ON CONFLICT(creation_id, card_id) DO UPDATE SET
                               sent_note_sha256=excluded.sent_note_sha256,
                               sent_for_plan_version=excluded.sent_for_plan_version,
                               sent_at=excluded.sent_at",
                            params![creation.id, card_id, digest_hex, version, now],
                        )?;
                    }
                    // Reset Compass's loop budget for the new plan version (Prumo's loop reset and
                    // waiting run are already ensured atomically inside
                    // `resolve_non_loop_checkpoint_in`, `H2`/`M3`).
                    tx.execute(
                        "DELETE FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
                        params![creation.execution_id, COMPASS],
                    )?;
                    tx.execute(
                        "DELETE FROM pipeline_node_loops WHERE execution_id=?1 AND agent_id=?2",
                        params![creation.execution_id, PRUMO],
                    )?;
                }
            }
            super::pipeline_checkpoints::CheckpointOutcome::Refused { reason } => {
                return Err(Error::Validation(reason));
            }
            super::pipeline_checkpoints::CheckpointOutcome::Duplicate { .. } => {}
        }
        tx.commit()?;
        self.cancel_node_processes(&processes);
        self.runtime_control.wakeup.notify_waiters();
        Ok(())
    }

    /// The Assessment's checkpoint (`N251`): "Approve and go on" is the developer's, bound to the
    /// Brief and Plan versions it saw; a blocking conflict or a flagged assumption holds it.
    /// Runs atomically in one `Immediate` transaction and verifies `CheckpointOutcome::Applied`.
    pub fn approve_feature_creation(
        &self,
        creation_id: &str,
        brief_version: u32,
        plan_version: u32,
    ) -> Result<(), Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let creation = creation_row(&tx, "id", creation_id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        if creation.step != CreationStep::Assessment {
            return Err(Error::Validation(
                "The assessment is not waiting for you.".into(),
            ));
        }
        creation_blockers_in(self, &tx, &creation, brief_version, plan_version)?;
        let checkpoint = Self::pending_checkpoint_in(&tx, &creation.execution_id, SEXTANT)?
            .ok_or_else(|| Error::Validation("The assessment is not waiting for you.".into()))?;
        let command_id = format!("creation-approve-{creation_id}-{}", Uuid::new_v4());
        let (outcome, processes) = self.resolve_non_loop_checkpoint_in(
            &tx,
            &checkpoint,
            super::pipeline_checkpoints::CheckpointDecision::Approve,
            &command_id,
            None,
            &now,
        )?;
        match outcome {
            super::pipeline_checkpoints::CheckpointOutcome::Applied => {
                tx.execute(
                    "UPDATE forge_creations
                        SET approved_brief_version=?2, approved_plan_version=?3,
                            step='dependencies', pause_reason=NULL, updated_at=?4
                      WHERE id=?1",
                    params![creation.id, brief_version, plan_version, now],
                )?;
            }
            super::pipeline_checkpoints::CheckpointOutcome::Refused { reason } => {
                return Err(Error::Validation(reason));
            }
            super::pipeline_checkpoints::CheckpointOutcome::Duplicate { .. } => {}
        }
        tx.commit()?;
        self.cancel_node_processes(&processes);
        self.runtime_control.wakeup.notify_waiters();
        Ok(())
    }

    /// The developer confirms an assumption of the Brief or flags it; a flagged one holds the
    /// approval until the conversation answers it (`I63`, `I2` of Feature 24).
    pub fn flag_creation_assumption(
        &self,
        creation_id: &str,
        assumption_id: &str,
        flagged: bool,
    ) -> Result<(), Error> {
        let db = self.connection()?;
        let creation = creation_row(&db, "id", creation_id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        if flagged {
            let known = latest_artifact::<FeatureBriefV1>(&db, &creation.id, "brief")?.is_some_and(
                |(_, brief, _)| {
                    brief
                        .assumptions
                        .iter()
                        .any(|assumption| assumption.id == assumption_id)
                },
            );
            if !known {
                return Err(Error::Validation(
                    "The Brief has no such assumption.".into(),
                ));
            }
            db.execute(
                "INSERT OR IGNORE INTO forge_creation_assumption_flags(creation_id, assumption_id, flagged_at)
                 VALUES(?1, ?2, ?3)",
                params![creation.id, assumption_id, now_text(self)],
            )?;
        } else {
            // Always allow clearing a flag even if the assumption was removed in a later Brief (H2).
            db.execute(
                "DELETE FROM forge_creation_assumption_flags WHERE creation_id=?1 AND assumption_id=?2",
                params![creation.id, assumption_id],
            )?;
        }
        Ok(())
    }

    /// "Archive with the reason": atomically cancels the entire pipeline execution, archives the
    /// feature, and marks the creation `archived` (`N249`, `C3`).
    pub fn archive_feature_creation(&self, creation_id: &str, reason: &str) -> Result<(), Error> {
        let reason = reason.trim();
        if reason.is_empty() || reason.chars().count() > 400 {
            return Err(Error::Validation(
                "Archiving needs a reason of 1 to 400 characters.".into(),
            ));
        }
        let now = now_text(self);
        let processes = {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let creation = creation_row(&tx, "id", creation_id)?
                .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
            if matches!(
                creation.step,
                CreationStep::Done | CreationStep::Archived | CreationStep::Stopped
            ) {
                return Err(Error::Validation(
                    "A finished, archived or stopped creation cannot be archived.".into(),
                ));
            }
            if creation.step == CreationStep::Ready && pronto_phase1_committed(&tx, &creation)? {
                return Err(Error::Validation(
                    "Finish the already approved publication before leaving this creation.".into(),
                ));
            }
            let processes = super::pipeline_engine::stop_execution_in(
                &tx,
                &creation.execution_id,
                crate::pipeline_files::execution::ExecutionStatus::Cancelled,
                Some("The developer archived this feature creation."),
                &now,
            )?;
            if creation.seed_kind != "revision" {
                let feature = crate::feature_forge::service::feature(
                    &tx,
                    &creation.project_id,
                    &creation.feature_id,
                )?;
                crate::feature_forge::service::editable_feature(&tx, &feature, feature.revision)?;
                tx.execute("UPDATE forge_features SET state='archived', archive_reason=?2, wave=NULL, updated_at=?3 WHERE id=?1",
                   params![creation.feature_id,reason,now])?;
            }
            tx.execute(
                "UPDATE forge_creations
                    SET step='archived', archive_reason=?2, pause_reason=NULL, updated_at=?3
                  WHERE id=?1",
                params![creation.id, reason, now],
            )?;
            tx.commit()?;
            processes
        };
        self.cancel_node_processes(&processes);
        Ok(())
    }

    /// The developer's answer to a suggested dependency (`N252`, `N249`): recorded only as a
    /// creation card until Pronto (`finish_feature_creation`) commits everything in one
    /// transaction. A cycle against existing or already-accepted creation dependencies is refused,
    /// and a link made by hand never changes.
    pub fn decide_creation_dependency(
        &self,
        creation_id: &str,
        feature_id: &str,
        direction: DependencyDirectionV1,
        accept: bool,
    ) -> Result<(), Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let creation = creation_row(&tx, "id", creation_id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        if creation.step != CreationStep::Dependencies {
            return Err(Error::Validation(
                "The dependencies are not open yet.".into(),
            ));
        }
        if feature_id == creation.feature_id {
            return Err(Error::Validation(
                "A feature cannot depend on itself.".into(),
            ));
        }
        let target = crate::feature_forge::service::feature(&tx, &creation.project_id, feature_id)?;
        if target.state == crate::feature_forge::FeatureState::Archived {
            return Err(Error::Validation(
                "Cannot link a dependency to an archived feature.".into(),
            ));
        }
        let assessment_version = latest_version(&tx, &creation.id, "assessment")?.max(1);
        let card = format!(
            "{}:{feature_id}",
            match direction {
                DependencyDirectionV1::Waits => "waits",
                DependencyDirectionV1::Frees => "frees",
            }
        );
        let rationale = if accept {
            let (dependent, prerequisite) = match direction {
                DependencyDirectionV1::Waits => (creation.feature_id.as_str(), feature_id),
                DependencyDirectionV1::Frees => (feature_id, creation.feature_id.as_str()),
            };
            if combined_dependency_cycle(
                &tx,
                &creation.project_id,
                &creation.id,
                &creation.feature_id,
                assessment_version,
                dependent,
                prerequisite,
            )? {
                return Err(Error::Validation(
                    "This dependency would close a cycle; it was not added.".into(),
                ));
            }
            latest_artifact::<FeatureAssessmentV1>(&tx, &creation.id, "assessment")?
                .and_then(|(_, assessment, _)| {
                    assessment
                        .dependencies
                        .into_iter()
                        .find(|dependency| {
                            dependency.feature_id == feature_id && dependency.direction == direction
                        })
                        .map(|dependency| dependency.rationale)
                })
                .filter(|text| !text.trim().is_empty())
        } else {
            None
        };
        tx.execute(
            "INSERT INTO forge_creation_cards(creation_id, step, version, card, decision, note, decided_at)
             VALUES(?1, 'dependencies', ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(creation_id, step, version, card) DO UPDATE SET
               decision=excluded.decision, note=excluded.note, decided_at=excluded.decided_at",
            params![
                creation.id,
                assessment_version,
                card,
                if accept { "accept" } else { "refuse" },
                rationale,
                now
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The Wave (`N252`): the rule suggests (Now holds three; never before a prerequisite; the
    /// ICE breaks ties) and says when it decided alone (`by_rule`); the developer confirms.
    pub fn suggest_creation_wave(&self, creation_id: &str) -> Result<(Wave, bool), Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let creation = creation_row(&tx, "id", creation_id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        if creation.approved.is_none()
            || !matches!(
                creation.step,
                CreationStep::Dependencies | CreationStep::Wave
            )
        {
            return Err(Error::Validation(
                "Approve the Assessment and review dependencies before suggesting a wave.".into(),
            ));
        }
        let limit = current_wave_limit_in(&tx, &creation.project_id)?;
        let now_count: u32 = tx.query_row(
            "SELECT count(*) FROM forge_features WHERE project_id=?1 AND wave='current'
               AND state NOT IN ('done', 'archived') AND id<>?2",
            params![creation.project_id, creation.feature_id],
            |row| row.get(0),
        )?;
        let assessment_version = latest_version(&tx, &creation.id, "assessment")?.max(1);
        let mut prereq_ids: BTreeSet<String> = tx
            .prepare("SELECT prerequisite_id FROM forge_feature_dependencies WHERE feature_id=?1")?
            .query_map([&creation.feature_id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for (card, _) in accepted_dependency_cards(&tx, &creation.id, assessment_version)? {
            if let Some(target) = card.strip_prefix("waits:") {
                prereq_ids.insert(target.to_owned());
            }
        }
        // A linked migration is still a draft when Ready creates it. Use the
        // same floor as an existing prerequisite without an approved wave.
        let mut floor: u8 = if sky::decisions(&tx, &creation.id)?
            .iter()
            .any(|r| r.link_larger_migration)
        {
            2
        } else {
            0
        };
        for prereq_id in &prereq_ids {
            let row: Option<(String, Option<String>, u64, Option<u64>)> = tx
                .query_row(
                    "SELECT state, wave, revision, approved_revision FROM forge_features WHERE id=?1",
                    [prereq_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()?;
            let Some((state, wave, revision, approved_revision)) = row else {
                continue;
            };
            if state == "done" || state == "archived" {
                continue;
            }
            let rank = match wave.as_deref().and_then(wave_of) {
                Some(Wave::Current) if approved_revision == Some(revision) => 0,
                Some(Wave::Next) => 1,
                _ => 2,
            };
            floor = floor.max(rank);
        }
        let (wave, by_rule) = if floor > 0 || now_count >= limit {
            let wanted: u8 = if now_count < limit { 0 } else { 1 };
            let chosen = wanted.max(floor);
            let wave = match chosen {
                0 => Wave::Current,
                1 => Wave::Next,
                _ => Wave::Horizon,
            };
            (wave, true)
        } else {
            let open_slots = limit - now_count;
            let my_ice = latest_artifact::<FeatureAssessmentV1>(&tx, &creation.id, "assessment")?
                .map(|(_, assessment, _)| {
                    (
                        u64::from(assessment.ice.impact) * u64::from(assessment.ice.confidence),
                        u64::from(assessment.ice.effort.max(1)),
                    )
                });
            let (mut strictly_higher, mut tied, mut strictly_lower) = (0u32, 0u32, 0u32);
            if let Some((my_num, my_den)) = my_ice {
                let competitors: Vec<(String, String)> = tx
                    .prepare(
                        "SELECT id, evaluation_json FROM forge_features
                          WHERE project_id=?1 AND id<>?2
                            AND state NOT IN ('done', 'archived')
                            AND COALESCE(wave, '') <> 'current'
                            AND approved_revision = revision",
                    )?
                    .query_map(params![creation.project_id, creation.feature_id], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })?
                    .collect::<Result<_, _>>()?;
                for (comp_id, eval_json) in competitors {
                    if crate::feature_forge::service::check_feature_prerequisites(&tx, &comp_id)
                        .is_err()
                    {
                        continue;
                    }
                    let Ok(eval) = serde_json::from_str::<FeatureEvaluation>(&eval_json) else {
                        continue;
                    };
                    let (Some(i), Some(c), Some(e)) = (eval.impact, eval.confidence, eval.effort)
                    else {
                        continue;
                    };
                    let comp_num = u64::from(i) * u64::from(c);
                    let comp_den = u64::from(e.max(1));
                    match (comp_num * my_den).cmp(&(my_num * comp_den)) {
                        std::cmp::Ordering::Greater => strictly_higher += 1,
                        std::cmp::Ordering::Equal => tied += 1,
                        std::cmp::Ordering::Less => strictly_lower += 1,
                    }
                }
            }
            if strictly_higher >= open_slots {
                (Wave::Next, true)
            } else if strictly_higher + tied >= open_slots && tied > 0 {
                (Wave::Current, false)
            } else if strictly_lower > 0 && strictly_higher + tied + strictly_lower >= open_slots {
                (Wave::Current, true)
            } else {
                (Wave::Current, false)
            }
        };
        tx.execute(
            "UPDATE forge_creations SET wave_suggested=?2, step='wave', updated_at=?3 WHERE id=?1",
            params![creation.id, wave_db(wave), now],
        )?;
        tx.commit()?;
        Ok((wave, by_rule))
    }

    /// The developer confirms the wave.
    pub fn choose_creation_wave(&self, creation_id: &str, wave: Wave) -> Result<(), Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let creation = creation_row(&tx, "id", creation_id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        if !matches!(creation.step, CreationStep::Wave | CreationStep::Ready) {
            return Err(Error::Validation("The wave is not open yet.".into()));
        }
        if pronto_phase1_committed(&tx, &creation)? {
            return Err(Error::Validation(
                "This feature's approval has already committed; resolve publication and finish it."
                    .into(),
            ));
        }
        tx.execute(
            "UPDATE forge_creations SET wave=?2, step='ready', updated_at=?3
              WHERE id=?1 AND step IN ('wave', 'ready')",
            params![creation_id, wave_db(wave), now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Pronto (`N249`, `N3`, `F28-Q46`): checks everything again and, in one transaction, writes
    /// the approved Brief, Plan, assumptions, sources and accepted dependencies into the feature,
    /// approves its revision (tasks, durable plan publication intent, `FeatureApproved`) and puts
    /// it in its wave. Then reconciles the plan publication on disk and only marks the creation
    /// `Done` once publication is `applied` (and, for `ImplementNow`, once `start.rs` succeeds).
    /// Safe to repeat after a crash or concurrently.
    pub fn finish_feature_creation(
        &self,
        creation_id: &str,
        action: ReadyAction,
    ) -> Result<Feature, Error> {
        let now = now_text(self);
        let (creation, placed) = {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let creation = creation_row(&tx, "id", creation_id)?
                .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
            if creation.step == CreationStep::Done {
                let receipt:Option<String>=tx.query_row(
                    "SELECT receipt_json FROM forge_creation_approvals WHERE creation_id=?1 AND receipt_json IS NOT NULL",
                    [&creation.id],|row|row.get(0)).optional()?;
                if let Some(raw) = receipt {
                    return serde_json::from_str(&raw).map_err(|e| Error::Runtime(e.to_string()));
                }
                let feature = crate::feature_forge::service::feature(
                    &tx,
                    &creation.project_id,
                    &creation.feature_id,
                )?;
                tx.commit()?;
                return Ok(feature);
            }
            if creation.step != CreationStep::Ready {
                return Err(Error::Validation("The creation is not ready yet.".into()));
            }
            let (brief_version, plan_version) = creation
                .approved
                .ok_or_else(|| Error::Validation("The feature was not approved.".into()))?;
            let wave = creation
                .wave
                .as_deref()
                .and_then(wave_of)
                .ok_or_else(|| Error::Validation("Choose the wave first.".into()))?;
            let previous = crate::feature_forge::service::feature(
                &tx,
                &creation.project_id,
                &creation.feature_id,
            )?;
            // Recovery check (`F28-Q46`): if Phase 1 already committed before a crash or
            // publication conflict, reuse the committed revision instead of duplicating tasks or
            // outbox events.
            let already_committed = pronto_phase1_committed(&tx, &creation)?;
            let placed = if already_committed {
                previous
            } else {
                creation_blockers_in(self, &tx, &creation, brief_version, plan_version)?;
                let (assessment_version, assessment, _) =
                    latest_artifact::<FeatureAssessmentV1>(&tx, &creation.id, "assessment")?
                        .ok_or_else(|| Error::Runtime("The Assessment is missing.".into()))?;
                // Pre-check `ImplementNow` invariants BEFORE committing Phase 1 (`C2`, `I70`) so
                // choosing ImplementNow on a feature in Next or with an unfinished prerequisite
                // refuses cleanly without committing half-finished state.
                if action == ReadyAction::ImplementNow {
                    if wave != Wave::Current {
                        return Err(Error::Validation(
                            "Implement now needs the feature in Now.".into(),
                        ));
                    }
                    if let Some((total, limit)) = crate::feature_forge::board::full_for(
                        &tx,
                        &creation.project_id,
                        &creation.feature_id,
                    )? {
                        return Err(Error::Validation(
                            crate::feature_forge::board::limit_message(total + 1, limit),
                        ));
                    }
                    let mut prereqs: BTreeSet<String> = tx
                        .prepare(
                            "SELECT prerequisite_id FROM forge_feature_dependencies WHERE feature_id=?1",
                        )?
                        .query_map([&creation.feature_id], |row| row.get(0))?
                        .collect::<Result<_, _>>()?;
                    for (card, _) in
                        accepted_dependency_cards(&tx, &creation.id, assessment_version)?
                    {
                        if let Some(target) = card.strip_prefix("waits:") {
                            prereqs.insert(target.to_owned());
                        }
                    }
                    for prereq_id in &prereqs {
                        let unfinished: bool = tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM forge_features WHERE id=?1 AND state<>'done')",
                            [prereq_id],
                            |row| row.get(0),
                        )?;
                        if unfinished {
                            return Err(Error::Validation(
                                "Deliver the feature's prerequisites before starting it now."
                                    .into(),
                            ));
                        }
                    }
                }
                let brief = latest_artifact::<FeatureBriefV1>(&tx, &creation.id, "brief")?
                    .ok_or_else(|| Error::Runtime("The Brief is missing.".into()))?
                    .1;
                let mut plan = latest_artifact::<FeaturePlanV1>(&tx, &creation.id, "plan")?
                    .ok_or_else(|| Error::Runtime("The Plan is missing.".into()))?
                    .1;
                sky::apply_migration(self, &tx, &creation, &brief, &mut plan, action)?;
                let root_path: String = tx.query_row(
                    "SELECT workspace_path FROM projects WHERE id=?1",
                    [&creation.project_id],
                    |row| row.get(0),
                )?;
                let root = Path::new(&root_path);
                let mut seen_sources = BTreeSet::new();
                let mut sources = Vec::new();
                for source in &brief.sources {
                    let trimmed = source.trim();
                    if trimmed.is_empty()
                        || trimmed.starts_with("star_")
                        || trimmed.starts_with("con_")
                        || trimmed.starts_with("seed:")
                    {
                        continue;
                    }
                    let rel = crate::orchestration::RelativeSourcePath::new(trimmed)
                        .map_err(|error| Error::Validation(error.to_string()))?;
                    if !seen_sources.insert(rel.as_str().to_owned()) {
                        continue;
                    }
                    crate::feature_forge::validate_destination_path(root, rel.as_str())?;
                    let hash =
                        crate::orchestration::publication::observed_hash(root, rel.as_str())?
                            .ok_or_else(|| {
                                Error::Validation(format!(
                                    "Source `{trimmed}` is no longer readable in the workspace."
                                ))
                            })?;
                    sources.push(crate::orchestration::SourceRevision {
                        project_id: creation.project_id.clone(),
                        relative_path: rel,
                        content_sha256: hash,
                    });
                }
                let mut legacy =
                    stories::approved_brief_for_plan(&creation, &previous, &brief, &plan, sources);
                let evaluation = FeatureEvaluation {
                    value: assessment.dimensions.value.clone(),
                    alignment: assessment.dimensions.alignment.clone(),
                    feasibility: assessment.dimensions.feasibility.clone(),
                    usability: assessment.dimensions.usability.clone(),
                    impact: Some(assessment.ice.impact),
                    confidence: Some(assessment.ice.confidence),
                    effort: Some(assessment.ice.effort),
                };
                // Apply accepted dependency cards atomically inside Pronto (`N249`, `N252`),
                // preserving human-authored links and rechecking cycles.
                for (card, note) in
                    accepted_dependency_cards(&tx, &creation.id, assessment_version)?
                {
                    let Some((dependent, prerequisite)) =
                        dependency_edge_of(&creation.feature_id, &card)
                    else {
                        continue;
                    };
                    if dependent == prerequisite {
                        continue;
                    }
                    let other = if dependent == creation.feature_id {
                        prerequisite
                    } else {
                        dependent
                    };
                    let other_state: Option<String> = tx
                        .query_row(
                            "SELECT state FROM forge_features WHERE id=?1 AND project_id=?2",
                            params![other, creation.project_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if other_state
                        .as_deref()
                        .is_none_or(|state| state == "archived")
                    {
                        continue;
                    }
                    let already_exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM forge_feature_dependencies
                            WHERE feature_id=?1 AND prerequisite_id=?2)",
                        params![dependent, prerequisite],
                        |row| row.get(0),
                    )?;
                    if !already_exists
                        && crate::feature_forge::service::dependency_cycle(
                            &tx,
                            dependent,
                            prerequisite,
                        )?
                    {
                        return Err(Error::Validation(
                            "An accepted dependency now closes a cycle; review dependencies before finishing.".into(),
                        ));
                    }
                    crate::feature_forge::service::upsert_dependency(
                        &tx,
                        dependent,
                        prerequisite,
                        note.as_deref().unwrap_or(""),
                        DependencyOrigin::Agent,
                    )?;
                }
                crate::feature_forge::service::save_brief(&tx, &previous, &mut legacy)?;
                tx.execute(
                    "UPDATE forge_features SET title=?2 WHERE id=?1",
                    params![creation.feature_id, brief.title.trim()],
                )?;
                let current_revision = previous.revision + 1;
                if creation.seed_kind != "revision" {
                    carry_preflight_finding_to_revision(
                        &tx,
                        &previous.id,
                        previous.revision,
                        current_revision,
                    )?;
                }
                crate::feature_forge::service::apply_evaluation(
                    &tx,
                    &creation.feature_id,
                    &evaluation,
                    assessment.level,
                )?;
                let current = crate::feature_forge::service::feature(
                    &tx,
                    &creation.project_id,
                    &creation.feature_id,
                )?;
                stories::record_approval(&tx, &creation, &current)?;
                let approved = crate::feature_forge::service::approve_revision(
                    &tx,
                    &creation.project_id,
                    &current,
                    current.revision,
                    creation.seed_kind != "revision",
                )?;
                sky::stage(self, &tx, &creation, &approved, &plan)?;
                let ready_action_db = match action {
                    ReadyAction::LeaveInWave => "leave_in_wave",
                    ReadyAction::ImplementNow => "implement_now",
                };
                tx.execute(
                    "UPDATE forge_creations SET ready_action=?2, updated_at=?3 WHERE id=?1",
                    params![creation.id, ready_action_db, now],
                )?;
                // The developer chose the wave knowing what is in it: a full Now lets it in and
                // only holds its start (ADR-016).
                crate::feature_forge::board::enter_in(&tx, &creation.project_id, &approved, wave)?
            };
            tx.commit()?;
            (creation, placed)
        };
        // Phase 2: reconcile the plan publication outside the approval transaction (`F28-Q46`).
        crate::feature_forge::FeatureForgeService::new(self.clone())
            .reconcile_plan_publications(&creation.project_id)?;
        // Phase 3: verify the plan note actually reached `applied` before completing Pronto or
        // starting implementation.
        let pub_state: Option<(String, Option<String>)> = self
            .connection()?
            .query_row(
                "SELECT state, error FROM forge_publications WHERE feature_id=?1 AND revision=?2",
                params![placed.id, placed.revision],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match pub_state
            .as_ref()
            .map(|(state, error)| (state.as_str(), error.as_deref()))
        {
            Some(("applied", _)) => {
                if let Err(error) = sky::reconcile(self, &creation) {
                    self.connection()?.execute("UPDATE forge_creations SET pause_reason='publication_conflict', updated_at=?2 WHERE id=?1 AND step='ready'",params![creation.id,now_text(self)])?;
                    return Err(error);
                }
                self.notify_automation_wakeup();
            }
            Some(("conflict", error)) => {
                self.connection()?.execute(
                    "UPDATE forge_creations SET pause_reason='publication_conflict', updated_at=?2
                      WHERE id=?1 AND step='ready'",
                    params![creation.id, now_text(self)],
                )?;
                return Err(Error::Validation(format!(
                    "The approved plan note met a conflict on disk: {}. Resolve it and finish again.",
                    error.unwrap_or("conflict")
                )));
            }
            _ => {
                self.connection()?.execute(
                    "UPDATE forge_creations SET pause_reason='publication_pending', updated_at=?2
                      WHERE id=?1 AND step='ready'",
                    params![creation.id, now_text(self)],
                )?;
                return Err(Error::Validation(
                    "The approved plan note is still pending publication; reconcile and finish again."
                        .into(),
                ));
            }
        }
        // Phase 4: if the developer chose "Implement now", start through `start.rs` BEFORE
        // marking the creation Done so a start blocker leaves the creation recoverable.
        if action == ReadyAction::ImplementNow {
            self.implement_created_feature(&creation, &placed)?;
        }
        // Phase 5: finalize creation state atomically.
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE forge_creation_approvals SET receipt_json=?2
            WHERE creation_id=?1 AND receipt_json IS NULL AND revision=?3",
            params![creation.id, json(&placed)?, placed.revision],
        )?;
        tx.execute(
            "UPDATE forge_creations SET step='done', pause_reason=NULL, updated_at=?2
              WHERE id=?1 AND step='ready'",
            params![creation.id, now],
        )?;
        tx.commit()?;
        Ok(placed)
    }

    /// Reconciles creations in `project_id` whose Pronto approval already committed before a
    /// crash or publication conflict (`F28-Q46`). Preserves persisted `ready_action` intent (`C2`).
    pub fn reconcile_pending_feature_creations(&self, project_id: &str) -> Result<usize, Error> {
        let pending_rows: Vec<(String, Option<String>)> = self
            .connection()?
            .prepare(
                "SELECT c.id, c.ready_action FROM forge_creations c
                   LEFT JOIN forge_corrective_revisions r ON r.creation_id=c.id
                   JOIN forge_features f ON f.id=COALESCE(r.feature_id,c.feature_id)
                  WHERE c.project_id=?1 AND c.step='ready'
                    AND (c.seed_kind<>'revision' OR r.published_revision=f.revision)
                    AND f.approved_revision = f.revision
                    AND EXISTS(
                        SELECT 1 FROM forge_publications p
                         WHERE p.feature_id=f.id AND p.revision=f.revision
                    )
                  ORDER BY c.created_at, c.id",
            )?
            .query_map([project_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut completed = 0usize;
        for (creation_id, ready_action) in pending_rows {
            let action = match ready_action.as_deref() {
                Some("implement_now") => ReadyAction::ImplementNow,
                _ => ReadyAction::LeaveInWave,
            };
            if self.finish_feature_creation(&creation_id, action).is_ok() {
                completed += 1;
            }
        }
        Ok(completed)
    }

    /// Startup recovery hook (`C1`, `F28-Q46`): reconciles pending Forge plan publications and
    /// committed-but-unfinished feature creations across all active projects.
    pub(crate) fn reconcile_pending_forge_on_startup(&self) -> Result<(), Error> {
        let project_ids: Vec<String> = self
            .connection()?
            .prepare(
                "SELECT DISTINCT f.project_id FROM forge_publications p
                   JOIN forge_features f ON f.id=p.feature_id
                  WHERE p.state='pending'
                 UNION
                 SELECT DISTINCT c.project_id FROM forge_creations c
                   LEFT JOIN forge_corrective_revisions r ON r.creation_id=c.id
                   JOIN forge_features f ON f.id=COALESCE(r.feature_id,c.feature_id)
                  WHERE c.step='ready' AND (c.seed_kind<>'revision' OR r.published_revision=f.revision) AND f.approved_revision = f.revision",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let forge = crate::feature_forge::FeatureForgeService::new(self.clone());
        for project_id in project_ids {
            let _ = forge.reconcile_plan_publications(&project_id);
            let _ = self.reconcile_pending_feature_creations(&project_id);
        }
        Ok(())
    }

    /// "Implement now" (`I70`): only in Now, published, with no open prerequisite and no start
    /// blocker, through `start.rs`.
    fn implement_created_feature(
        &self,
        creation: &CreationRow,
        feature: &Feature,
    ) -> Result<(), Error> {
        if feature.wave != Some(Wave::Current) {
            return Err(Error::Validation(
                "Implement now needs the feature in Now.".into(),
            ));
        }
        {
            let db = self.connection()?;
            let applied: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM forge_publications
                    WHERE feature_id=?1 AND revision=?2 AND state='applied')",
                params![feature.id, feature.revision],
                |row| row.get(0),
            )?;
            if !applied {
                return Err(Error::Validation(
                    "Implement now needs the approved plan note to be published first.".into(),
                ));
            }
            crate::feature_forge::service::check_feature_prerequisites(&db, &feature.id)?;
            let unfinished_prereq: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM forge_feature_dependencies d
                    JOIN forge_features p ON p.id=d.prerequisite_id
                   WHERE d.feature_id=?1 AND p.state<>'done')",
                [&feature.id],
                |row| row.get(0),
            )?;
            if unfinished_prereq {
                return Err(Error::Validation(
                    "Deliver the feature's prerequisites before starting it now.".into(),
                ));
            }
        }
        let forge = crate::feature_forge::FeatureForgeService::new(self.clone());
        let request = crate::feature_forge::ApproveAndStartRequest {
            project_id: creation.project_id.clone(),
            feature_id: feature.id.clone(),
            expected_revision: feature.revision,
            request_id: format!("creation-start-{}", creation.id),
        };
        let command_recorded = || -> Result<bool, Error> {
            Ok(self.connection()?.query_row(
                "SELECT EXISTS(SELECT 1 FROM forge_commands
                    WHERE project_id=?1 AND kind='approve_and_start' AND request_id=?2)",
                params![creation.project_id, request.request_id],
                |row| row.get(0),
            )?)
        };
        if !command_recorded()? {
            let preview = forge.preview_approve_and_start(&request)?;
            if !preview.blockers.is_empty() && !command_recorded()? {
                let reason = preview
                    .blockers
                    .into_iter()
                    .map(|b| b.message)
                    .collect::<Vec<_>>()
                    .join(" ");
                return Err(Error::Validation(reason));
            }
        }
        let result = forge.approve_and_start(request)?;
        if !result.blockers.is_empty() || result.pulsation_id.is_none() {
            let reason = if result.blockers.is_empty() {
                "Implementation could not start for this feature.".to_owned()
            } else {
                result
                    .blockers
                    .into_iter()
                    .map(|b| b.message)
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            return Err(Error::Validation(reason));
        }
        Ok(())
    }
}

/// Parses `FeatureAssessmentV1` either directly or from an exporter `{"message":{"assessment":...}}`
/// envelope, trying raw trimmed JSON before fenced-block extraction (`M7`).
fn parse_assessment_answer(raw: &str) -> Result<FeatureAssessmentV1, serde_json::Error> {
    match parse_json_answer::<FeatureAssessmentV1>(raw) {
        Ok(assessment) => Ok(assessment),
        Err(direct_error) => {
            if let Ok(value) = parse_json_answer::<serde_json::Value>(raw)
                && let Some(inner) = value.get("message").and_then(|msg| msg.get("assessment"))
            {
                if let Some(text) = inner.as_str() {
                    return serde_json::from_str::<FeatureAssessmentV1>(text);
                }
                return serde_json::from_value::<FeatureAssessmentV1>(inner.clone());
            }
            Err(direct_error)
        }
    }
}

/// True when Pronto Phase 1 has already committed an approved revision with a durable publication
/// row for this creation's feature (`C2`).
fn pronto_phase1_committed(db: &Connection, c: &CreationRow) -> Result<bool, Error> {
    let approval: Option<u64> = db
        .query_row(
            "SELECT revision FROM forge_creation_approvals WHERE creation_id=?1 AND feature_id=?2",
            params![c.id, c.feature_id],
            |row| row.get(0),
        )
        .optional()?;
    if c.seed_kind == "revision" && approval.is_none() {
        return Ok(false);
    }
    let published:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM forge_features f JOIN forge_publications p
        ON p.feature_id=f.id AND p.revision=f.revision WHERE f.project_id=?1 AND f.id=?2 AND f.approved_revision=f.revision
        AND (?3 IS NULL OR f.revision=?3))",params![c.project_id,c.feature_id,approval],|row|row.get(0))?;
    if approval.is_some() && !published {
        return Err(Error::Validation(
            "The approved revision changed during publication.".into(),
        ));
    }
    Ok(published)
}

/// Checks creation budget inside `finish_pipeline_node`'s transaction after `finished_at` and
/// `terminal_run_id` are saved (`I73`, `N255`).
pub(crate) fn check_creation_budget_in(
    tx: &Connection,
    execution_id: &str,
    now: &str,
) -> Result<bool, Error> {
    let Some(creation) = creation_row(tx, "execution_id", execution_id)? else {
        return Ok(false);
    };
    if matches!(
        creation.step,
        CreationStep::Done | CreationStep::Archived | CreationStep::Stopped
    ) {
        return Ok(false);
    }
    // The agents' own time counts, never the developer's wait at a checkpoint (`N255`).
    let (budget_ms, spent_ms) = creation_time_in(tx, &creation.id)?;
    if spent_tokens(tx, execution_id)? < creation.budget_tokens && spent_ms < budget_ms {
        return Ok(false);
    }
    tx.execute(
        "UPDATE forge_creations SET pause_reason='budget', updated_at=?2
          WHERE id=?1 AND step NOT IN ('done', 'archived', 'stopped')",
        params![creation.id, now],
    )?;
    tx.execute(
        "UPDATE pipeline_executions SET status='paused', updated_at=?2
          WHERE id=?1 AND status='running'",
        params![execution_id, now],
    )?;
    Ok(true)
}

/// Synchronizes creation budget and operational pause reasons inside `finish_pipeline_node` (`I73`).
pub(crate) fn sync_creation_pause_and_budget_in(
    tx: &Connection,
    execution_id: &str,
    developer_reason: Option<&str>,
    now: &str,
) -> Result<(), Error> {
    if check_creation_budget_in(tx, execution_id, now)? {
        return Ok(());
    }
    if let Some(reason) = developer_reason
        && !reason.trim().is_empty()
    {
        tx.execute(
            "UPDATE forge_creations SET pause_reason=?2, updated_at=?3
              WHERE execution_id=?1 AND pause_reason IS NULL
                AND step NOT IN ('done', 'archived', 'stopped')",
            params![execution_id, reason.trim(), now],
        )?;
    }
    Ok(())
}

fn creation_blockers_in(
    service: &PersistenceService,
    db: &Connection,
    creation: &CreationRow,
    brief_version: u32,
    plan_version: u32,
) -> Result<(), Error> {
    let brief = latest_artifact::<FeatureBriefV1>(db, &creation.id, "brief")?;
    let plan = latest_artifact::<FeaturePlanV1>(db, &creation.id, "plan")?;
    if brief.as_ref().map(|item| item.0) != Some(brief_version)
        || plan.as_ref().map(|item| item.0) != Some(plan_version)
    {
        return Err(Error::Validation(
            "The approval must see the latest Brief and Plan.".into(),
        ));
    }
    if plan.as_ref().is_some_and(|(_, plan, _)| {
        plan.check()
            .iter()
            .any(|finding| finding.severity == CheckSeverityV1::Critical)
    }) {
        return Err(Error::Validation("The plan has a critical finding.".into()));
    }
    if let (Some((_, b, _)), Some((_, p, _))) = (&brief, &plan) {
        let (findings, failures) = stories::plan_checks(db, creation, b, p)?;
        if findings
            .iter()
            .any(|f| f.severity == CheckSeverityV1::Critical)
            || !failures.is_empty()
            || (creation.seed_kind != "revision"
                && !stories::brief_checks(b, creation.frozen.story_contract).is_empty())
        {
            return Err(Error::Validation(
                "The frozen stories and plan need a new review.".into(),
            ));
        }
    }
    // C2: require the latest Sextant run to be completed and backed by a fresh assessment artifact
    // so an exhausted or superseded Sextant cannot be bypassed with an older assessment.
    let latest_sextant: Option<(String, String)> = db
        .query_row(
            "SELECT id, status FROM pipeline_node_runs
              WHERE execution_id=?1 AND agent_id=?2
              AND id NOT IN(SELECT run_id FROM forge_rupture_runs WHERE creation_id=?3)
              ORDER BY run_index DESC LIMIT 1",
            params![creation.execution_id, SEXTANT, creation.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((sextant_run_id, sextant_status)) = latest_sextant else {
        return Err(Error::Validation(
            "The Assessment has not completed yet.".into(),
        ));
    };
    if sextant_status != "completed" && sextant_status != "reused" {
        return Err(Error::Validation(
            "The Assessment has not completed yet.".into(),
        ));
    }
    let has_current_assessment: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM forge_creation_artifacts
            WHERE creation_id=?1 AND kind='assessment' AND execution_run=?2)",
        params![creation.id, sextant_run_id],
        |row| row.get(0),
    )?;
    if !has_current_assessment {
        return Err(Error::Validation(
            "The latest Assessment run has not delivered a valid Assessment yet.".into(),
        ));
    }
    let feature =
        crate::feature_forge::service::feature(db, &creation.project_id, &creation.feature_id)?;
    rupture::ready(service, db, creation)?;
    let assessed_hash = if creation.seed_kind == "revision" {
        stories::missing(db, creation)?;
        Some(stories::draft_inputs_hash(db, creation, &sextant_run_id)?)
    } else if let Some(finding) =
        crate::feature_forge::service::preflight_finding_for(db, &feature.id, feature.revision)?
    {
        if finding.blocking > 0
            && finding.resolution != crate::feature_forge::preflight::PreflightResolution::Dismissed
        {
            return Err(Error::Validation("A blocking architecture conflict needs a decision first: adjust the feature, break on purpose or explain an agent finding.".into()));
        }
        Some(finding.inputs_sha256)
    } else {
        None
    };
    if let Some(hash) = assessed_hash {
        // Verify preflight decisions have not changed since Sextant assessed (`M3`, `M6`).
        let root: String = db.query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [&creation.project_id],
            |row| row.get(0),
        )?;
        let current = match db.path().map(Path::new) {
            Some(path) => crate::feature_forge::preflight::read_decisions(
                path,
                &creation.project_id,
                Path::new(&root),
                Some(&feature.id),
            ),
            None => crate::feature_forge::preflight::read_agent_only_decisions(Path::new(&root)),
        };
        if current.sha256() != hash {
            return Err(Error::Validation(
                "preflight_stale: the project's decisions changed since the assessment; redo the assessment before approving.".into(),
            ));
        }
    }
    let flagged: Vec<String> = db
        .prepare("SELECT assumption_id FROM forge_creation_assumption_flags WHERE creation_id=?1 ORDER BY assumption_id")?
        .query_map([&creation.id], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    if !flagged.is_empty() {
        return Err(Error::Validation(format!(
            "A flagged assumption needs an answer first: {}.",
            flagged.join(", ")
        )));
    }
    let flagged_checklist: Vec<String> = db
        .prepare(
            "SELECT item_id FROM forge_creation_checklist_flags
              WHERE creation_id=?1 AND plan_version=?2 AND flagged=1 ORDER BY item_id",
        )?
        .query_map(params![creation.id, plan_version], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    if !flagged_checklist.is_empty() {
        return Err(Error::Validation(format!(
            "A flagged quality checklist item needs an answer first: {}.",
            flagged_checklist.join(", ")
        )));
    }
    Ok(())
}

fn current_wave_limit_in(db: &Connection, project_id: &str) -> Result<u32, Error> {
    if let Some(limit) = db
        .query_row(
            "SELECT current_wave_limit FROM forge_project_settings WHERE project_id=?1",
            [project_id],
            |row| row.get::<_, u32>(0),
        )
        .optional()?
    {
        return Ok(limit);
    }
    Ok(db
        .query_row(
            "SELECT value FROM runtime_settings WHERE key=?1",
            [format!("forge.current_wave_limit.{project_id}")],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .and_then(|value| value.parse().ok())
        .unwrap_or(3))
}

fn accepted_dependency_cards(
    db: &Connection,
    creation_id: &str,
    version: u32,
) -> Result<Vec<(String, Option<String>)>, Error> {
    let rows = db
        .prepare(
            "SELECT card, note FROM forge_creation_cards
              WHERE creation_id=?1 AND step='dependencies' AND version=?2 AND decision='accept'
              ORDER BY card",
        )?
        .query_map(params![creation_id, version], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn dependency_edge_of<'a>(
    creation_feature_id: &'a str,
    card: &'a str,
) -> Option<(&'a str, &'a str)> {
    if let Some(target) = card.strip_prefix("waits:") {
        Some((creation_feature_id, target))
    } else if let Some(target) = card.strip_prefix("frees:") {
        Some((target, creation_feature_id))
    } else {
        None
    }
}

/// Checks whether adding `(dependent -> prerequisite)` would close a cycle across both persisted
/// `forge_feature_dependencies` and currently accepted creation dependency cards.
fn combined_dependency_cycle(
    db: &Connection,
    project_id: &str,
    creation_id: &str,
    creation_feature_id: &str,
    assessment_version: u32,
    dependent: &str,
    prerequisite: &str,
) -> Result<bool, Error> {
    if dependent == prerequisite {
        return Ok(true);
    }
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    let persisted: Vec<(String, String)> = db
        .prepare(
            "SELECT d.feature_id, d.prerequisite_id FROM forge_feature_dependencies d
               JOIN forge_features f ON f.id=d.feature_id
              WHERE f.project_id=?1",
        )?
        .query_map([project_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (dep, pre) in persisted {
        adj.entry(dep).or_default().push(pre);
    }
    for (card, _) in accepted_dependency_cards(db, creation_id, assessment_version)? {
        if let Some((dep, pre)) = dependency_edge_of(creation_feature_id, &card) {
            if dep == dependent && pre == prerequisite {
                continue;
            }
            adj.entry(dep.to_owned()).or_default().push(pre.to_owned());
        }
    }
    // Check if `dependent` is already reachable from `prerequisite`.
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(prerequisite.to_owned());
    visited.insert(prerequisite.to_owned());
    while let Some(node) = queue.pop_front() {
        if node == dependent {
            return Ok(true);
        }
        if let Some(neighbors) = adj.get(&node) {
            for next in neighbors {
                if visited.insert(next.clone()) {
                    queue.push_back(next.clone());
                }
            }
        }
    }
    Ok(false)
}

/// Carries the latest preflight finding from `from_revision` forward to `to_revision` when
/// Pronto writes the approved Brief revision, so `admit_preflight` verifies decision hashes and
/// `dismissed_conflicts_for_pulsation` sees dismissed conflicts on the approved revision.
fn carry_preflight_finding_to_revision(
    db: &Connection,
    feature_id: &str,
    from_revision: u64,
    to_revision: u64,
) -> Result<(), Error> {
    let latest_id: Option<String> = db
        .query_row(
            "SELECT id FROM forge_preflight_findings
              WHERE feature_id=?1 AND feature_revision=?2
              ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![feature_id, from_revision],
            |row| row.get(0),
        )
        .optional()?;
    let Some(latest_id) = latest_id else {
        return Ok(());
    };
    db.execute(
        "INSERT INTO forge_preflight_findings(
             id, project_id, feature_id, feature_revision, turn_id, inputs_state, inputs_json,
             inputs_sha256, conflicts_json, blocking, resolution, reason, proposal_feature_id,
             created_at, resolved_at)
         SELECT ?1, project_id, feature_id, ?3, turn_id, inputs_state, inputs_json,
                inputs_sha256, conflicts_json, blocking, resolution, reason, proposal_feature_id,
                created_at, resolved_at
           FROM forge_preflight_findings WHERE id=?2",
        params![Uuid::new_v4().to_string(), latest_id, to_revision],
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "create_feature_tests.rs"]
mod tests;
