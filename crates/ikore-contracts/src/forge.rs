//! Feature 28 3F: the artifacts of the "Create feature" journey (`N248`–`N256`, ADR-016).
//!
//! Each artifact has a declared type and version (`N61`); the host attaches its origin (`N70`)
//! and fills what is a fact (ids, counts). The prose of the Brief, the criteria and the tasks is
//! English. The plan's consistency check is the `I5` function of Feature 24: a criterion without
//! a task or an invalid reference is critical, a task linked to no criterion is high, a duplicate
//! or a vague term without a measure is medium.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

#[path = "forge_stories.rs"]
mod stories;
pub use stories::*;
#[path = "forge_architecture.rs"]
mod architecture;
pub use architecture::*;

/// Version of the artifacts of this module.
pub const FORGE_SCHEMA_VERSION: u32 = 1;

/// Why an assumption was made (ADR-016, `I2` of Feature 24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssumptionCategoryV1 {
    Scope,
    Security,
    Ux,
    Technical,
}

/// A gap the Feature Agent filled instead of asking (`I2` of Feature 24).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BriefAssumptionV1 {
    pub id: String,
    pub text: String,
    pub reason: String,
    pub category: AssumptionCategoryV1,
}

/// A feature this one may wait for, as the Feature Agent suggests it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SuggestedPrerequisiteV1 {
    pub feature_id: String,
    pub rationale: String,
}

/// What the conversation settled (`N248`): the Feature Agent's Brief.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FeatureBriefV1 {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placement_options: Vec<PlacementOptionV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requested_breaks: Vec<RequestedBreakV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stories: Vec<BriefStoryV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edge_cases: Vec<BriefEdgeCaseV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub success_criteria: Vec<BriefSuccessCriterionV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub technical_direction: Option<TechnicalDirectionV1>,
    pub title: String,
    pub objective: String,
    pub audience: String,
    pub behavior: String,
    pub scope: String,
    pub exclusions: String,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub pending_decisions: Vec<String>,
    #[serde(default)]
    pub assumptions: Vec<BriefAssumptionV1>,
    #[serde(default)]
    pub suggested_prerequisites: Vec<SuggestedPrerequisiteV1>,
    /// The Stars and files read, as the agent cites them.
    #[serde(default)]
    pub sources: Vec<String>,
}

/// One acceptance criterion of the feature (`I5` of Feature 24).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanCriterionV1 {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub story_ids: Vec<String>,
    pub id: String,
    /// The result that can be seen.
    pub outcome: String,
    pub why: String,
    /// How to check it.
    pub verify: String,
}

/// A local criterion of one task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskCriterionV1 {
    pub id: String,
    pub description: String,
}

/// The kind of a task, the Forge's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanTaskKindV1 {
    Bug,
    Adjustment,
    Improvement,
    Refactor,
    Feature,
    Foundation,
}

/// One task of the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanTaskV1 {
    #[serde(default)]
    pub touched_modules: Vec<crate::architecture::FitUnitV1>,
    #[serde(default)]
    pub new_dependencies: Vec<crate::architecture::DeclaredDependencyV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub story_ids: Vec<String>,
    pub id: String,
    pub title: String,
    pub kind: PlanTaskKindV1,
    pub description: String,
    #[serde(default)]
    pub criteria: Vec<TaskCriterionV1>,
    /// The feature's criteria this task delivers (`criterionLinks`, `I5`).
    #[serde(default)]
    pub criterion_links: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_hint: Option<String>,
    /// Tasks of this plan it waits for.
    #[serde(default)]
    pub depends_on: Vec<String>,
}

/// The Planner's plan (`N248`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FeaturePlanV1 {
    pub criteria: Vec<PlanCriterionV1>,
    pub tasks: Vec<PlanTaskV1>,
    #[serde(default)]
    pub foundation: bool,
}

/// How serious a finding of the plan's check is (`I5` of Feature 24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckSeverityV1 {
    Critical,
    High,
    Medium,
}

/// One finding of the plan's check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanFindingV1 {
    pub severity: CheckSeverityV1,
    /// The criterion or task it is about.
    pub target: String,
    pub message: String,
}

/// Words that promise a quality without a measure (`I5`, medium).
const VAGUE: [&str; 9] = [
    "fast",
    "quick",
    "easy",
    "intuitive",
    "user-friendly",
    "robust",
    "scalable",
    "efficient",
    "simple",
];

fn vague(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    let measured = lower.chars().any(|character| character.is_ascii_digit());
    if measured {
        return None;
    }
    VAGUE.into_iter().find(|word| {
        lower
            .split(|character: char| !character.is_ascii_alphanumeric() && character != '-')
            .any(|token| token == *word)
    })
}

impl FeaturePlanV1 {
    /// The consistency check of `I5`: critical, high and medium findings.
    pub fn check(&self) -> Vec<PlanFindingV1> {
        let mut findings = Vec::new();
        let mut push = |severity, target: &str, message: String| {
            findings.push(PlanFindingV1 {
                severity,
                target: target.to_owned(),
                message,
            });
        };
        let mut criteria = BTreeSet::new();
        if self.criteria.is_empty() {
            push(
                CheckSeverityV1::Critical,
                "criteria",
                "The plan has no acceptance criteria.".to_owned(),
            );
        }
        for criterion in &self.criteria {
            if criterion.id.trim().is_empty() {
                push(
                    CheckSeverityV1::Critical,
                    "criteria",
                    "Every acceptance criterion needs a non-empty id.".to_owned(),
                );
                continue;
            }
            if !criteria.insert(criterion.id.as_str()) {
                push(
                    CheckSeverityV1::Critical,
                    &criterion.id,
                    format!("The criterion id `{}` is repeated.", criterion.id),
                );
            }
        }
        let mut tasks = BTreeSet::new();
        if self.tasks.is_empty() {
            push(
                CheckSeverityV1::Critical,
                "tasks",
                "The plan has no tasks.".to_owned(),
            );
        }
        for task in &self.tasks {
            if task.id.trim().is_empty() {
                push(
                    CheckSeverityV1::Critical,
                    "tasks",
                    "Every task needs a non-empty id.".to_owned(),
                );
                continue;
            }
            if !tasks.insert(task.id.as_str()) {
                push(
                    CheckSeverityV1::Critical,
                    &task.id,
                    format!("The task id `{}` is repeated.", task.id),
                );
            }
        }
        let mut delivered: BTreeMap<&str, usize> = BTreeMap::new();
        let mut adjacency: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for task in &self.tasks {
            for link in &task.criterion_links {
                if criteria.contains(link.as_str()) {
                    *delivered.entry(link.as_str()).or_default() += 1;
                } else {
                    push(
                        CheckSeverityV1::Critical,
                        &task.id,
                        format!(
                            "The task links to `{link}`, which is not a criterion of the plan."
                        ),
                    );
                }
            }
            let entry = adjacency.entry(task.id.as_str()).or_default();
            for dependency in &task.depends_on {
                if !tasks.contains(dependency.as_str()) || dependency == &task.id {
                    push(
                        CheckSeverityV1::Critical,
                        &task.id,
                        format!(
                            "The task waits for `{dependency}`, which is not another task of the plan."
                        ),
                    );
                } else {
                    entry.push(dependency.as_str());
                }
            }
            if task.criterion_links.is_empty() {
                push(
                    CheckSeverityV1::High,
                    &task.id,
                    "The task delivers no criterion of the feature.".to_owned(),
                );
            }
        }
        // Detect multi-task dependency cycles deterministically (Kahn's algorithm on valid edges).
        let mut in_degree: BTreeMap<&str, usize> = BTreeMap::new();
        let mut dependents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for &id in &tasks {
            in_degree.insert(id, 0);
        }
        for (&task_id, deps) in &adjacency {
            if !tasks.contains(task_id) {
                continue;
            }
            let mut unique_deps = BTreeSet::new();
            for &dep in deps {
                if unique_deps.insert(dep) {
                    *in_degree.entry(task_id).or_default() += 1;
                    dependents.entry(dep).or_default().push(task_id);
                }
            }
        }
        let mut ready: Vec<&str> = in_degree
            .iter()
            .filter_map(|(&id, &deg)| (deg == 0).then_some(id))
            .collect();
        let mut visited = 0usize;
        while let Some(id) = ready.pop() {
            visited += 1;
            if let Some(next_list) = dependents.get(id) {
                for &next in next_list {
                    if let Some(deg) = in_degree.get_mut(next) {
                        *deg -= 1;
                        if *deg == 0 {
                            ready.push(next);
                        }
                    }
                }
            }
        }
        if visited < tasks.len() {
            for (&id, &deg) in &in_degree {
                if deg > 0 {
                    push(
                        CheckSeverityV1::Critical,
                        id,
                        format!("Task `{id}` is part of a dependency cycle."),
                    );
                }
            }
        }
        for criterion in &self.criteria {
            if !delivered.contains_key(criterion.id.as_str()) {
                push(
                    CheckSeverityV1::Critical,
                    &criterion.id,
                    "No task delivers this criterion.".to_owned(),
                );
            }
            if let Some(word) = vague(&criterion.outcome) {
                push(
                    CheckSeverityV1::Medium,
                    &criterion.id,
                    format!("\"{word}\" without a measure cannot be checked."),
                );
            }
        }
        let mut titles = BTreeSet::new();
        for task in &self.tasks {
            if !titles.insert(task.title.trim().to_ascii_lowercase()) {
                push(
                    CheckSeverityV1::Medium,
                    &task.id,
                    format!("Another task has the title \"{}\".", task.title),
                );
            }
        }
        findings.sort_by(|left, right| {
            left.severity
                .cmp(&right.severity)
                .then(left.target.cmp(&right.target))
        });
        findings
    }
}

/// Minimum and maximum items in Prumo's `I9` quality checklist (`N250`, `N309`).
pub const PLAN_REVIEW_MIN_CHECKLIST: usize = 5;
pub const PLAN_REVIEW_MAX_CHECKLIST: usize = 10;

/// Verdict of one Prumo finding or quality checklist item (`N250`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanReviewVerdictV1 {
    Ok,
    Caveat,
    Problem,
}

impl PlanReviewVerdictV1 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Caveat => "caveat",
            Self::Problem => "problem",
        }
    }
}

/// What a Prumo finding points to (`N250`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanReviewTargetKindV1 {
    Criterion,
    Task,
    Gap,
}

impl PlanReviewTargetKindV1 {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Criterion => "criterion",
            Self::Task => "task",
            Self::Gap => "gap",
        }
    }
}

/// One finding of Prumo's independent plan review (`N250`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanReviewFindingV1 {
    pub id: String,
    pub target_kind: PlanReviewTargetKindV1,
    pub target_id: String,
    pub verdict: PlanReviewVerdictV1,
    /// One-line explanation; caveats feed the card's "why" line.
    pub reason: String,
    #[serde(default)]
    pub evidence_refs: Vec<String>,
}

/// The three mandatory fixed questions in Prumo's quality checklist (`N309`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixedQualityQuestionV1 {
    /// Where does the product invoke each criterion?
    ProductEntryPoint,
    /// What happens on reopen, mid-flow crash, or delete?
    ReopenCrashDelete,
    /// Who still calls or depends on anything being removed?
    RemovedCallers,
}

impl FixedQualityQuestionV1 {
    pub const ALL: [Self; 3] = [
        Self::ProductEntryPoint,
        Self::ReopenCrashDelete,
        Self::RemovedCallers,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ProductEntryPoint => "product_entry_point",
            Self::ReopenCrashDelete => "reopen_crash_delete",
            Self::RemovedCallers => "removed_callers",
        }
    }

    pub const fn canonical_question(self) -> &'static str {
        match self {
            Self::ProductEntryPoint => "Where does the product invoke each criterion?",
            Self::ReopenCrashDelete => "What happens on reopen, mid-flow crash, or delete?",
            Self::RemovedCallers => "Who still calls or depends on anything being removed?",
        }
    }
}

/// One question of Prumo's quality checklist (`I9` of Feature 24, `N309`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QualityChecklistItemV1 {
    pub id: String,
    pub question: String,
    /// Criterion id, task id, or `gap:<topic>`.
    pub target_ref: String,
    pub status: PlanReviewVerdictV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_question: Option<FixedQualityQuestionV1>,
    pub note: String,
}

/// Prumo's independent plan review (`N250`, `I66`, `I9`, `N309`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanReviewV1 {
    pub summary: String,
    #[serde(default)]
    pub findings: Vec<PlanReviewFindingV1>,
    pub checklist: Vec<QualityChecklistItemV1>,
}

impl PlanReviewV1 {
    /// True when any finding or checklist item is a blocking problem that returns to Compass.
    pub fn has_problems(&self) -> bool {
        self.findings
            .iter()
            .any(|finding| finding.verdict == PlanReviewVerdictV1::Problem)
            || self
                .checklist
                .iter()
                .any(|item| item.status == PlanReviewVerdictV1::Problem)
    }

    /// Worst verdict across findings and checklist items.
    pub fn overall_verdict(&self) -> PlanReviewVerdictV1 {
        if self.has_problems() {
            PlanReviewVerdictV1::Problem
        } else if self
            .findings
            .iter()
            .any(|finding| finding.verdict == PlanReviewVerdictV1::Caveat)
            || self
                .checklist
                .iter()
                .any(|item| item.status == PlanReviewVerdictV1::Caveat)
        {
            PlanReviewVerdictV1::Caveat
        } else {
            PlanReviewVerdictV1::Ok
        }
    }

    /// One-line caveats/warnings targeting `target_id` to feed the card's `"why"` line (`N250`).
    pub fn caveats_for_target(&self, target_id: &str) -> Vec<String> {
        let target = target_id.trim();
        let mut lines = Vec::new();
        for finding in &self.findings {
            if finding.target_id.trim() == target
                && matches!(
                    finding.verdict,
                    PlanReviewVerdictV1::Caveat | PlanReviewVerdictV1::Problem
                )
            {
                let line = finding.reason.trim();
                if !line.is_empty() {
                    lines.push(line.to_owned());
                }
            }
        }
        for item in &self.checklist {
            if item.target_ref.trim() == target
                && matches!(
                    item.status,
                    PlanReviewVerdictV1::Caveat | PlanReviewVerdictV1::Problem
                )
            {
                let line = item.note.trim();
                if !line.is_empty() && !lines.iter().any(|existing| existing == line) {
                    lines.push(line.to_owned());
                }
            }
        }
        lines
    }

    /// Blocking findings as `(id, message)` pairs for `N299` contest tracking.
    pub fn blocking_items(&self) -> Vec<(String, String)> {
        let mut items: Vec<(String, String)> = self
            .findings
            .iter()
            .filter(|finding| finding.verdict == PlanReviewVerdictV1::Problem)
            .map(|finding| (finding.id.clone(), finding.reason.clone()))
            .collect();
        for item in &self.checklist {
            if item.status == PlanReviewVerdictV1::Problem {
                items.push((item.id.clone(), item.note.clone()));
            }
        }
        items
    }

    /// Concise reviewer opinion sent back to Compass on rejection (`N214`, `N215`).
    pub fn problem_opinion(&self) -> String {
        let mut lines = vec![self.summary.trim().to_owned()];
        for finding in &self.findings {
            if finding.verdict == PlanReviewVerdictV1::Problem {
                let refs = if finding.evidence_refs.is_empty() {
                    String::new()
                } else {
                    format!(" [refs: {}]", finding.evidence_refs.join(", "))
                };
                lines.push(format!(
                    "- {} ({} `{}`): {}{}",
                    finding.id,
                    finding.target_kind.as_str(),
                    finding.target_id,
                    finding.reason.trim(),
                    refs
                ));
            }
        }
        for item in &self.checklist {
            if item.status == PlanReviewVerdictV1::Problem {
                lines.push(format!(
                    "- {} (checklist `{}`): {} — {}",
                    item.id,
                    item.target_ref,
                    item.question.trim(),
                    item.note.trim()
                ));
            }
        }
        lines.join("\n")
    }

    /// Structural and semantic contract checks for `PlanReviewV1` against `plan` (`I66`, `I9`,
    /// `N309`). Returns every violation so the host can send them back to Prumo.
    pub fn validate(&self, plan: &FeaturePlanV1) -> Vec<String> {
        const MAX_FINDINGS: usize = 64;
        const MAX_EVIDENCE_REFS: usize = 16;
        const MAX_EVIDENCE_REF_CHARS: usize = 200;
        const MAX_TARGET_ID_CHARS: usize = 128;

        let mut errors = Vec::new();
        if self.summary.trim().is_empty()
            || self.summary.chars().count() > 2_000
            || self.summary.contains('\0')
        {
            errors.push(
                "`summary` must be non-empty and at most 2000 characters without null bytes."
                    .to_owned(),
            );
        }
        if self.findings.len() > MAX_FINDINGS {
            errors.push(format!(
                "`findings` may contain at most {MAX_FINDINGS} entries; found {}.",
                self.findings.len()
            ));
        }
        if !(PLAN_REVIEW_MIN_CHECKLIST..=PLAN_REVIEW_MAX_CHECKLIST).contains(&self.checklist.len())
        {
            errors.push(format!(
                "`checklist` must contain between {PLAN_REVIEW_MIN_CHECKLIST} and {PLAN_REVIEW_MAX_CHECKLIST} quality questions (`I9`); found {}.",
                self.checklist.len()
            ));
        }
        let criteria: BTreeSet<&str> = plan.criteria.iter().map(|c| c.id.as_str()).collect();
        let tasks: BTreeSet<&str> = plan.tasks.iter().map(|t| t.id.as_str()).collect();

        let mut all_ids = BTreeSet::new();
        for finding in &self.findings {
            let fid = finding.id.trim();
            if fid.is_empty() || fid.chars().count() > 64 || fid.contains('\0') {
                errors.push("Every finding needs a non-empty id (at most 64 chars).".to_owned());
            } else if !all_ids.insert(fid) {
                errors.push(format!("Finding id `{fid}` is repeated."));
            }
            let target = finding.target_id.trim();
            if target.is_empty()
                || target.chars().count() > MAX_TARGET_ID_CHARS
                || target.contains('\0')
            {
                errors.push(format!(
                    "Finding `{fid}` needs a non-empty `targetId` (at most {MAX_TARGET_ID_CHARS} chars)."
                ));
            } else {
                match finding.target_kind {
                    PlanReviewTargetKindV1::Criterion if !criteria.contains(target) => {
                        errors.push(format!(
                            "Finding `{fid}` targets unknown criterion `{target}`."
                        ));
                    }
                    PlanReviewTargetKindV1::Task if !tasks.contains(target) => {
                        errors.push(format!("Finding `{fid}` targets unknown task `{target}`."));
                    }
                    _ => {}
                }
            }
            if finding.reason.trim().is_empty()
                || finding.reason.chars().count() > 500
                || finding.reason.contains('\n')
                || finding.reason.contains('\r')
                || finding.reason.contains('\0')
            {
                errors.push(format!(
                    "Finding `{fid}` needs a non-empty single-line `reason` (at most 500 chars)."
                ));
            }
            if finding.evidence_refs.len() > MAX_EVIDENCE_REFS {
                errors.push(format!(
                    "Finding `{fid}` may cite at most {MAX_EVIDENCE_REFS} evidence references."
                ));
            }
            if finding.evidence_refs.iter().any(|r| {
                r.trim().is_empty()
                    || r.chars().count() > MAX_EVIDENCE_REF_CHARS
                    || r.contains('\0')
            }) {
                errors.push(format!(
                    "Finding `{fid}` has an invalid or oversized evidence reference (at most {MAX_EVIDENCE_REF_CHARS} chars)."
                ));
            }
            if finding.verdict != PlanReviewVerdictV1::Ok && finding.evidence_refs.is_empty() {
                errors.push(format!(
                    "Finding `{fid}` ({}) must cite at least one non-empty evidence reference.",
                    finding.verdict.as_str()
                ));
            }
        }

        let mut covered_fixed = BTreeSet::new();
        for item in &self.checklist {
            let qid = item.id.trim();
            if qid.is_empty() || qid.chars().count() > 64 || qid.contains('\0') {
                errors.push(
                    "Every checklist item needs a non-empty id (at most 64 chars).".to_owned(),
                );
            } else if !all_ids.insert(qid) {
                errors.push(format!(
                    "Checklist id `{qid}` is repeated or collides with a finding id."
                ));
            }
            if item.question.trim().is_empty()
                || item.question.chars().count() > 500
                || item.question.contains('\0')
            {
                errors.push(format!(
                    "Checklist item `{qid}` needs a non-empty question (at most 500 chars)."
                ));
            }
            if item.note.trim().is_empty()
                || item.note.chars().count() > 1_000
                || item.note.contains('\0')
            {
                errors.push(format!(
                    "Checklist item `{qid}` needs a non-empty note (at most 1000 chars)."
                ));
            }
            let target = item.target_ref.trim();
            let valid_target = target.chars().count() <= MAX_TARGET_ID_CHARS
                && !target.contains('\0')
                && (criteria.contains(target)
                    || tasks.contains(target)
                    || target
                        .strip_prefix("gap:")
                        .is_some_and(|rest| !rest.trim().is_empty()));
            if !valid_target {
                errors.push(format!(
                    "Checklist item `{qid}` targetRef `{}` must reference a known criterion, task, or `gap:<topic>`.",
                    item.target_ref
                ));
            }
            if let Some(fixed) = item.fixed_question
                && !covered_fixed.insert(fixed)
            {
                errors.push(format!(
                    "Fixed quality question `{}` is duplicated in checklist.",
                    fixed.label()
                ));
            }
        }
        for required in FixedQualityQuestionV1::ALL {
            if !covered_fixed.contains(&required) {
                errors.push(format!(
                    "Missing mandatory N309 fixed quality question `{}` ({}).",
                    required.label(),
                    required.canonical_question()
                ));
            }
        }
        errors
    }
}

/// The ICE score, with the reason for each grade (`N251`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IceV1 {
    pub impact: u8,
    pub impact_why: String,
    pub confidence: u8,
    pub confidence_why: String,
    /// 5 is the largest effort.
    pub effort: u8,
    pub effort_why: String,
}

/// The four screens of an assessment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssessmentDimensionsV1 {
    pub value: String,
    pub alignment: String,
    pub feasibility: String,
    pub usability: String,
}

/// Approve or archive, as the Assessor recommends: never an approval by itself (`N251`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecommendationV1 {
    Approve,
    Archive,
}

/// How a conflict with an accepted decision weighs (ADR-034 M6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictSeverityV1 {
    Blocking,
    Advisory,
}

/// A conflict with a decision the host delivered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssessmentConflictV1 {
    pub decision_ref: String,
    pub conflict: String,
    pub severity: ConflictSeverityV1,
}

/// Whether this feature waits for another or frees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyDirectionV1 {
    Waits,
    Frees,
}

/// A dependency the Assessor suggests (`N252`): a card the developer accepts or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssessmentDependencyV1 {
    pub feature_id: String,
    pub direction: DependencyDirectionV1,
    /// From 1 to 5.
    pub confidence: u8,
    pub rationale: String,
}

/// The Assessor's assessment (`N251`, `N252`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FeatureAssessmentV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub architecture_check: Option<String>,
    pub ice: IceV1,
    pub dimensions: AssessmentDimensionsV1,
    /// 0 foundation, 1 domain, 2 interface, 3 optimization.
    pub level: u8,
    pub recommendation: RecommendationV1,
    pub rationale: String,
    #[serde(default)]
    pub conflicts: Vec<AssessmentConflictV1>,
    #[serde(default)]
    pub dependencies: Vec<AssessmentDependencyV1>,
}

impl FeatureAssessmentV1 {
    /// What is outside the contract's ranges, field by field.
    pub fn range_errors(&self) -> Vec<String> {
        let mut errors = Vec::new();
        for (name, value) in [
            ("ice.impact", self.ice.impact),
            ("ice.confidence", self.ice.confidence),
            ("ice.effort", self.ice.effort),
        ] {
            if !(1..=5).contains(&value) {
                errors.push(format!("`{name}` is {value}; it goes from 1 to 5."));
            }
        }
        if self.level > 3 {
            errors.push(format!("`level` is {}; it goes from 0 to 3.", self.level));
        }
        for dependency in &self.dependencies {
            if !(1..=5).contains(&dependency.confidence) {
                errors.push(format!(
                    "The confidence for `{}` is {}; it goes from 1 to 5.",
                    dependency.feature_id, dependency.confidence
                ));
            }
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storyless_legacy_json_roundtrips_without_inventing_a_story_or_link() {
        let old = serde_json::json!({"title":"Old","objective":"Proof","audience":"Users","behavior":"Mail","scope":"Orders","exclusions":""});
        let legacy: FeatureBriefV1 = serde_json::from_value(old).unwrap();
        assert!(
            legacy.stories.is_empty()
                && legacy.edge_cases.is_empty()
                && legacy.success_criteria.is_empty()
                && legacy.technical_direction.is_none()
        );
        assert!(
            serde_json::to_value(&legacy)
                .unwrap()
                .get("stories")
                .is_none()
        );
        let c: PlanCriterionV1 =
            serde_json::from_str(r#"{"id":"a","outcome":"Seen","why":"Proof","verify":"Read"}"#)
                .unwrap();
        let t: PlanTaskV1 = serde_json::from_str(
            r#"{"id":"old","title":"Mail","kind":"feature","description":"Sends"}"#,
        )
        .unwrap();
        assert!(c.story_ids.is_empty() && t.story_ids.is_empty());
        assert!(
            serde_json::from_str::<BriefScenarioV1>(
                r#"{"given":"A","when":"B","then":"C","bogus":true}"#
            )
            .is_err()
        );
    }

    #[test]
    fn story_contract_distinguishes_post_use_and_checks_cross_story_coverage() {
        let mut brief:FeatureBriefV1=serde_json::from_value(serde_json::json!({
            "stories": [{"id":"s1","title":"Receive a receipt","priority":1,"rationale":"Customers need proof.","independentTest":"Read the receipt in an empty inbox.","scenarios":[{"given":"A paid order","when":"The charge clears","then":"One receipt arrives"}]}],
"edgeCases": [{"id":"e1","description":"The mailer is offline.","storyIds":["s1"]}],
"successCriteria": [{"id":"m1","kind":"verifiable","description":"One receipt per charge.","storyIds":["s1"],"criterionIds":["c1"]},{"id":"m2","kind":"post_use","description":"Fewer support tickets.","storyIds":["s1"]}],
"technicalDirection":{"developerInput":"Reuse the mailer.","recommendation":"Queue receipts.","rationale":"Handle outages.","rejectedAlternatives":["Send synchronously."]},
            "title":"Orders","objective":"Proof","audience":"Users","behavior":"Mail","scope":"Orders","exclusions":""
        })).unwrap();
        let mut second = brief.stories[0].clone();
        second.id = "s2".into();
        second.priority = 2;
        brief.stories.push(second);
        let mut plan = FeaturePlanV1 {
            criteria: vec![criterion("c1", "Mail arrives.")],
            tasks: vec![task("t1", &["c1"], &[])],
            foundation: false,
        };
        plan.criteria[0].story_ids = vec!["s1".into(), "s2".into()];
        plan.tasks[0].story_ids = plan.criteria[0].story_ids.clone();
        assert!(brief.story_errors().is_empty());
        assert!(plan.story_findings(&brief).is_empty());
        plan.tasks[0].story_ids.pop();
        assert!(
            plan.story_findings(&brief)
                .iter()
                .any(|f| f.target == "s2" && f.severity == CheckSeverityV1::High)
        );
        brief.success_criteria[0].criterion_ids = vec!["missing".into()];
        assert!(
            plan.story_findings(&brief)
                .iter()
                .any(|f| f.severity == CheckSeverityV1::Critical && f.target == "m1")
        );
        brief.success_criteria[1].criterion_ids = vec!["c1".into()];
        assert!(
            brief
                .story_errors()
                .iter()
                .any(|(key, _)| *key == "successCriteria")
        );
        brief.stories[1].id = "s1".into();
        assert!(
            brief
                .story_errors()
                .iter()
                .any(|(key, _)| *key == "stories")
        );
        brief.stories[1].id = "s2".into();
        brief.stories[0].priority = 0;
        assert!(
            brief
                .story_errors()
                .iter()
                .any(|(key, _)| *key == "stories")
        );
        brief.edge_cases[0].story_ids = vec!["unknown".into()];
        assert!(
            brief
                .story_errors()
                .iter()
                .any(|(key, _)| *key == "edgeCases")
        );
    }

    fn task(id: &str, links: &[&str], depends: &[&str]) -> PlanTaskV1 {
        PlanTaskV1 {
            touched_modules: vec![],
            new_dependencies: vec![],
            id: id.into(),
            title: format!("Task {id}"),
            kind: PlanTaskKindV1::Feature,
            description: "Do it.".into(),
            criteria: Vec::new(),
            story_ids: Vec::new(),
            criterion_links: links.iter().map(|link| (*link).to_owned()).collect(),
            destination_hint: None,
            depends_on: depends
                .iter()
                .map(|dependency| (*dependency).to_owned())
                .collect(),
        }
    }

    fn criterion(id: &str, outcome: &str) -> PlanCriterionV1 {
        PlanCriterionV1 {
            id: id.into(),
            story_ids: Vec::new(),
            outcome: outcome.into(),
            why: "Because.".into(),
            verify: "A test.".into(),
        }
    }

    #[test]
    fn a_criterion_without_a_task_or_an_invalid_reference_is_critical() {
        let plan = FeaturePlanV1 {
            criteria: vec![
                criterion("c1", "Expired tokens are rejected."),
                criterion("c2", "The rejection is logged."),
            ],
            tasks: vec![task("t1", &["c1", "c9"], &["t7"])],
            foundation: false,
        };
        let findings = plan.check();
        let critical: Vec<&str> = findings
            .iter()
            .filter(|finding| finding.severity == CheckSeverityV1::Critical)
            .map(|finding| finding.target.as_str())
            .collect();
        assert_eq!(critical, ["c2", "t1", "t1"], "{findings:?}");
    }

    #[test]
    fn a_task_without_a_link_is_high_and_vague_or_duplicate_is_medium() {
        let mut duplicate = task("t3", &["c1"], &[]);
        duplicate.title = "Task t1".into();
        let plan = FeaturePlanV1 {
            criteria: vec![criterion("c1", "The screen is fast.")],
            tasks: vec![
                task("t1", &["c1"], &[]),
                task("t2", &[], &["t1"]),
                duplicate,
            ],
            foundation: false,
        };
        let findings = plan.check();
        assert!(
            findings
                .iter()
                .all(|finding| finding.severity != CheckSeverityV1::Critical)
        );
        assert!(
            findings
                .iter()
                .any(|finding| finding.severity == CheckSeverityV1::High && finding.target == "t2")
        );
        assert!(
            findings
                .iter()
                .any(|finding| finding.severity == CheckSeverityV1::Medium
                    && finding.message.contains("fast"))
        );
        assert!(
            findings.iter().any(
                |finding| finding.severity == CheckSeverityV1::Medium && finding.target == "t3"
            )
        );
        let measured = FeaturePlanV1 {
            criteria: vec![criterion("c1", "The screen is fast: under 200 ms.")],
            tasks: vec![task("t1", &["c1"], &[])],
            foundation: false,
        };
        assert!(measured.check().is_empty());
    }

    #[test]
    fn the_artifacts_are_strict_and_their_ranges_are_checked() {
        assert!(
            serde_json::from_str::<FeaturePlanV1>(r#"{"criteria":[],"tasks":[],"extra":1}"#)
                .is_err()
        );
        let assessment = FeatureAssessmentV1 {
            architecture_check: None,
            ice: IceV1 {
                impact: 6,
                impact_why: "x".into(),
                confidence: 3,
                confidence_why: "x".into(),
                effort: 0,
                effort_why: "x".into(),
            },
            dimensions: AssessmentDimensionsV1 {
                value: "v".into(),
                alignment: "a".into(),
                feasibility: "f".into(),
                usability: "u".into(),
            },
            level: 4,
            recommendation: RecommendationV1::Approve,
            rationale: "r".into(),
            conflicts: Vec::new(),
            dependencies: Vec::new(),
        };
        assert_eq!(assessment.range_errors().len(), 3);
    }

    #[test]
    fn multi_task_dependency_cycle_is_critical_while_acyclic_diamond_passes() {
        let two_cycle = FeaturePlanV1 {
            criteria: vec![criterion("c1", "A receipt is sent within 10 seconds.")],
            tasks: vec![task("t1", &["c1"], &["t2"]), task("t2", &["c1"], &["t1"])],
            foundation: false,
        };
        let findings = two_cycle.check();
        let cycle_targets: Vec<&str> = findings
            .iter()
            .filter(|finding| {
                finding.severity == CheckSeverityV1::Critical
                    && finding.message.contains("dependency cycle")
            })
            .map(|finding| finding.target.as_str())
            .collect();
        assert_eq!(cycle_targets, ["t1", "t2"], "{findings:?}");

        let three_cycle = FeaturePlanV1 {
            criteria: vec![criterion("c1", "A receipt is sent within 10 seconds.")],
            tasks: vec![
                task("t1", &["c1"], &["t2"]),
                task("t2", &["c1"], &["t3"]),
                task("t3", &["c1"], &["t1"]),
            ],
            foundation: false,
        };
        let findings = three_cycle.check();
        assert_eq!(
            findings
                .iter()
                .filter(|finding| finding.severity == CheckSeverityV1::Critical
                    && finding.message.contains("dependency cycle"))
                .count(),
            3
        );

        let diamond = FeaturePlanV1 {
            criteria: vec![criterion("c1", "A receipt is sent within 10 seconds.")],
            tasks: vec![
                task("t0", &["c1"], &[]),
                task("t1", &["c1"], &["t0"]),
                task("t2", &["c1"], &["t0"]),
                task("t3", &["c1"], &["t1", "t2"]),
            ],
            foundation: false,
        };
        assert!(diamond.check().is_empty(), "{:?}", diamond.check());
    }

    fn valid_checklist_item(
        id: &str,
        target_ref: &str,
        fixed_question: Option<FixedQualityQuestionV1>,
        status: PlanReviewVerdictV1,
    ) -> QualityChecklistItemV1 {
        QualityChecklistItemV1 {
            id: id.into(),
            question: fixed_question
                .map(|q| q.canonical_question().to_owned())
                .unwrap_or_else(|| format!("Check quality item {id}?")),
            target_ref: target_ref.into(),
            status,
            fixed_question,
            note: "Checked against brief and plan.".into(),
        }
    }

    #[test]
    fn plan_review_enforces_i9_checklist_bounds_n309_fixed_questions_and_valid_targets() {
        let plan = FeaturePlanV1 {
            criteria: vec![criterion("c1", "Expired tokens are rejected within 50 ms.")],
            tasks: vec![task("t1", &["c1"], &[])],
            foundation: false,
        };
        let mut review = PlanReviewV1 {
            summary: "Plan covers the brief with one minor caveat.".into(),
            findings: vec![PlanReviewFindingV1 {
                id: "f1".into(),
                target_kind: PlanReviewTargetKindV1::Task,
                target_id: "t1".into(),
                verdict: PlanReviewVerdictV1::Caveat,
                reason: "Verify edge case on clock skew during validation.".into(),
                evidence_refs: vec!["brief:scope".into()],
            }],
            checklist: vec![
                valid_checklist_item(
                    "q1",
                    "c1",
                    Some(FixedQualityQuestionV1::ProductEntryPoint),
                    PlanReviewVerdictV1::Ok,
                ),
                valid_checklist_item(
                    "q2",
                    "t1",
                    Some(FixedQualityQuestionV1::ReopenCrashDelete),
                    PlanReviewVerdictV1::Ok,
                ),
                valid_checklist_item(
                    "q3",
                    "gap:removals",
                    Some(FixedQualityQuestionV1::RemovedCallers),
                    PlanReviewVerdictV1::Ok,
                ),
                valid_checklist_item("q4", "c1", None, PlanReviewVerdictV1::Ok),
                valid_checklist_item("q5", "t1", None, PlanReviewVerdictV1::Ok),
            ],
        };
        assert!(
            review.validate(&plan).is_empty(),
            "{:?}",
            review.validate(&plan)
        );
        assert!(!review.has_problems());
        assert_eq!(review.overall_verdict(), PlanReviewVerdictV1::Caveat);
        assert_eq!(
            review.caveats_for_target("t1"),
            vec!["Verify edge case on clock skew during validation."]
        );

        // Missing one fixed N309 question fails validation.
        review.checklist[2].fixed_question = None;
        assert!(
            review
                .validate(&plan)
                .iter()
                .any(|e| e.contains("removed_callers"))
        );
        review.checklist[2].fixed_question = Some(FixedQualityQuestionV1::RemovedCallers);

        // Fewer than 5 checklist items fails I9.
        let popped = review.checklist.pop().unwrap();
        assert!(
            review
                .validate(&plan)
                .iter()
                .any(|e| e.contains("between 5 and 10"))
        );
        review.checklist.push(popped);

        // Unknown target in finding fails validation.
        review.findings[0].target_id = "t99".into();
        assert!(
            review
                .validate(&plan)
                .iter()
                .any(|e| e.contains("unknown task `t99`"))
        );
    }
}
