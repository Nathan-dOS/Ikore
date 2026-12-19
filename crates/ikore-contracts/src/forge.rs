//! Feature 28 3F: the artifacts of the "Create feature" journey (`N248`–`N256`, ADR-016).
//!
//! Each artifact has a declared type and version (`N61`); the host attaches its origin (`N70`)
//! and fills what is a fact (ids, counts). The prose of the Brief, the criteria and the tasks is
//! English. The plan's consistency check is the `I5` function of Feature 24: a criterion without
//! a task or an invalid reference is critical, a task linked to no criterion is high, a duplicate
//! or a vague term without a measure is medium.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FeatureBriefV1 {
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

    fn task(id: &str, links: &[&str], depends: &[&str]) -> PlanTaskV1 {
        PlanTaskV1 {
            id: id.into(),
            title: format!("Task {id}"),
            kind: PlanTaskKindV1::Feature,
            description: "Do it.".into(),
            criteria: Vec::new(),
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
}
