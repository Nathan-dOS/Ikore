//! Stories are part of the frozen brief. Only acceptance criteria can carry an obligation
//! for the Integrator. An outcome observed after release is never an acceptance criterion.

use super::{CheckSeverityV1, FeatureBriefV1, FeaturePlanV1, PlanFindingV1, PlanTaskKindV1};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BriefScenarioV1 {
    pub given: String,
    pub when: String,
    pub then: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BriefStoryV1 {
    pub id: String,
    pub title: String,
    /// Smaller numbers come first. Priority one defines the MVP.
    pub priority: u8,
    pub rationale: String,
    pub independent_test: String,
    pub scenarios: Vec<BriefScenarioV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BriefEdgeCaseV1 {
    pub id: String,
    pub description: String,
    #[serde(default)]
    pub story_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuccessKindV1 {
    Verifiable,
    PostUse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BriefSuccessCriterionV1 {
    pub id: String,
    pub kind: SuccessKindV1,
    pub description: String,
    pub story_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub criterion_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TechnicalDirectionV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub developer_input: Option<String>,
    pub recommendation: String,
    pub rationale: String,
    #[serde(default)]
    pub rejected_alternatives: Vec<String>,
}

fn id_ok(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn prose_ok(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains('\0') && s.chars().count() <= 2000
}
fn ids_ok(ids: &[String], allowed: Option<&BTreeSet<&str>>) -> bool {
    let mut seen = BTreeSet::new();
    ids.len() <= 100
        && ids.iter().all(|id| {
            id_ok(id) && seen.insert(id) && allowed.is_none_or(|set| set.contains(id.as_str()))
        })
}

impl FeatureBriefV1 {
    /// Legacy briefs deserialize without stories. New Amber deliveries use this stricter check.
    pub fn story_errors(&self) -> Vec<(&'static str, String)> {
        let mut errors = Vec::new();
        let mut ids = BTreeSet::new();
        if !(1..=32).contains(&self.stories.len()) || !self.stories.iter().any(|s| s.priority == 1)
        {
            errors.push((
                "stories",
                "Supply 1 to 32 stories including a priority-one MVP.".into(),
            ));
        }
        for story in &self.stories {
            let mut scenarios = BTreeSet::new();
            if !id_ok(&story.id)
                || !ids.insert(story.id.as_str())
                || story.priority == 0
                || ![&story.title, &story.rationale, &story.independent_test]
                    .iter()
                    .all(|v| prose_ok(v))
                || !(1..=16).contains(&story.scenarios.len())
                || story.scenarios.iter().any(|s| {
                    ![&s.given, &s.when, &s.then].iter().all(|v| prose_ok(v))
                        || !scenarios.insert((s.given.trim(), s.when.trim(), s.then.trim()))
                })
            {
                errors.push(("stories","Give each story a unique id, positive priority, rationale, independent test and distinct complete Given/When/Then scenarios.".into()));
            }
        }
        let stories = ids.clone();
        if self.edge_cases.len() > 64
            || self.edge_cases.iter().any(|e| {
                !id_ok(&e.id)
                    || !ids.insert(&e.id)
                    || !prose_ok(&e.description)
                    || !ids_ok(&e.story_ids, Some(&stories))
            })
        {
            errors.push((
                "edgeCases",
                "Provide at most 64 distinct edge cases with valid story references.".into(),
            ));
        }
        if !(1..=64).contains(&self.success_criteria.len())
            || self.success_criteria.iter().any(|m| {
                !id_ok(&m.id)
                    || !ids.insert(&m.id)
                    || !prose_ok(&m.description)
                    || m.story_ids.is_empty()
                    || !ids_ok(&m.story_ids, Some(&stories))
                    || !ids_ok(&m.criterion_ids, None)
                    || match m.kind {
                        SuccessKindV1::Verifiable => m.criterion_ids.is_empty(),
                        SuccessKindV1::PostUse => !m.criterion_ids.is_empty(),
                    }
            })
        {
            errors.push(("successCriteria","Provide 1 to 64 distinct results related to stories. Only verifiable results must name acceptance criteria. Post-use indicators cannot claim execution evidence.".into()));
        }
        if let Some(d) = &self.technical_direction
            && (!prose_ok(&d.recommendation)
                || !prose_ok(&d.rationale)
                || d.developer_input
                    .as_ref()
                    .is_some_and(|value| !prose_ok(value))
                || d.rejected_alternatives.len() > 16
                || d.rejected_alternatives.iter().any(|s| !prose_ok(s)))
        {
            errors.push((
                "technicalDirection",
                "Provide a recommendation and rationale, with at most 16 rejected alternatives."
                    .into(),
            ));
        }
        errors
    }

    pub fn has_story_content(&self) -> bool {
        !self.stories.is_empty()
            || !self.edge_cases.is_empty()
            || !self.success_criteria.is_empty()
            || self.technical_direction.is_some()
    }
}

impl FeaturePlanV1 {
    /// Cross-artifact checks run after the host has both ends of each link.
    pub fn story_findings(&self, brief: &FeatureBriefV1) -> Vec<PlanFindingV1> {
        let stories: BTreeSet<_> = brief.stories.iter().map(|s| s.id.as_str()).collect();
        let mut findings = vec![];
        let mut check = |id: &str, links: &[String], required: bool| {
            if (required && !stories.is_empty() && links.is_empty())
                || !ids_ok(links, Some(&stories))
            {
                let detail = links
                    .iter()
                    .find(|s| !stories.contains(s.as_str()) && id_ok(s))
                    .map_or("", String::as_str);
                findings.push(PlanFindingV1{target:id.to_owned(),severity:CheckSeverityV1::Critical,
                    message:format!("Use distinct story ids from the frozen Brief. Missing, repeated or unknown story: {detail}.")});
            }
        };
        for c in &self.criteria {
            check(&c.id, &c.story_ids, true);
        }
        for t in &self.tasks {
            check(
                &t.id,
                &t.story_ids,
                !matches!(
                    t.kind,
                    PlanTaskKindV1::Foundation | PlanTaskKindV1::Refactor
                ),
            );
        }
        for result in &brief.success_criteria {
            if result.kind == SuccessKindV1::PostUse {
                continue;
            }
            let linked: Vec<_> = self
                .criteria
                .iter()
                .filter(|c| result.criterion_ids.contains(&c.id))
                .collect();
            if linked.len() != result.criterion_ids.len()
                || result
                    .story_ids
                    .iter()
                    .any(|s| !linked.iter().any(|c| c.story_ids.contains(s)))
                || linked
                    .iter()
                    .any(|c| !c.story_ids.iter().any(|s| result.story_ids.contains(s)))
            {
                findings.push(PlanFindingV1{target:result.id.clone(),severity:CheckSeverityV1::Critical,
                    message:"Each verifiable outcome must link to existing criteria covering its stories.".into()});
            }
        }
        for story in &brief.stories {
            if !self.tasks.iter().any(|t| {
                t.story_ids.contains(&story.id)
                    && self.criteria.iter().any(|c| {
                        c.story_ids.contains(&story.id) && t.criterion_links.contains(&c.id)
                    })
            }) {
                findings.push(PlanFindingV1 {
                    severity: CheckSeverityV1::High,
                    target: story.id.clone(),
                    message: "No task covers this story through a linked acceptance criterion."
                        .into(),
                });
            }
        }
        findings
    }
}
