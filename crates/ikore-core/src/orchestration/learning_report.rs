//! Consultative output: only host-supplied evidence IDs are admissible.
use super::{ContentSha256, ContractError};
use crate::agent_output_language::validate_english_prose;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LearningEvidence {
    pub id: String,
    pub pulsation_id: String,
    pub kind: String,
    pub text: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LearningInput {
    pub pulsation_id: String,
    pub integration_epoch: u64,
    pub report_version: u32,
    pub evidence: Vec<LearningEvidence>,
    pub omitted: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningFinding {
    pub text: String,
    pub evidence_ids: Vec<String>,
    pub recurring: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningReportV1 {
    pub schema_version: u8,
    pub observations: Vec<LearningFinding>,
    pub recommendations: Vec<LearningFinding>,
    pub limitations: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LearningInputV2 {
    pub pulsation_id: String,
    pub integration_epoch: u64,
    pub report_version: u32,
    pub evidence: Vec<LearningEvidence>,
    pub omitted: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LearningReportV2 {
    pub schema_version: u8,
    pub observations: Vec<LearningFinding>,
    pub recommendations: Vec<LearningFinding>,
    pub limitations: Vec<String>,
}

/// Item and text ceilings of a V2 report (also the schema's `maxItems`).
const MAX_OBSERVATIONS: usize = 8;
const MAX_RECOMMENDATIONS: usize = 6;
const MAX_LIMITATIONS: usize = 8;
const MAX_EVIDENCE_IDS: usize = 8;
const MAX_TEXT_CHARS: usize = 1000;

/// Cuts `text` to the ceiling at a character boundary, ending with "…".
fn clamp_text(text: &mut String) -> bool {
    if text.chars().count() <= MAX_TEXT_CHARS {
        return false;
    }
    let mut cut = text.chars().take(MAX_TEXT_CHARS - 1).collect::<String>();
    cut.push('…');
    *text = cut;
    true
}

/// Drops repeated ids (keeping the first) and ids beyond the ceiling.
fn clamp_ids(ids: &mut Vec<String>) -> usize {
    let before = ids.len();
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(id.clone()));
    ids.truncate(MAX_EVIDENCE_IDS);
    before - ids.len()
}

fn clamp_list<T>(items: &mut Vec<T>, limit: usize) -> usize {
    let dropped = items.len().saturating_sub(limit);
    items.truncate(limit);
    dropped
}

impl LearningReportV2 {
    /// Trims the report to its item and text limits instead of rejecting it:
    /// an over-long list is not a wrong answer, and the rejection cost a
    /// whole extra Learning call ("Teste Haiku Only 1", 2026-09-24). What the
    /// host cannot fix (unknown evidence, wrong language) is still rejected
    /// by `validate`. Returns how many items or texts were trimmed; a
    /// non-zero count is recorded in `limitations`, within its own limit.
    pub fn clamp_to_limits(&mut self) -> usize {
        let mut trimmed = clamp_list(&mut self.observations, MAX_OBSERVATIONS)
            + clamp_list(&mut self.recommendations, MAX_RECOMMENDATIONS);
        for finding in self
            .observations
            .iter_mut()
            .chain(&mut self.recommendations)
        {
            trimmed += usize::from(clamp_text(&mut finding.text));
            trimmed += clamp_ids(&mut finding.evidence_ids);
        }
        for limitation in &mut self.limitations {
            trimmed += usize::from(clamp_text(limitation));
        }
        let limit = if trimmed > 0 {
            MAX_LIMITATIONS - 1
        } else {
            MAX_LIMITATIONS
        };
        trimmed += clamp_list(&mut self.limitations, limit);
        if trimmed > 0 {
            self.limitations.push(format!(
                "Host trimmed {trimmed} items to the report limits."
            ));
        }
        trimmed
    }

    pub fn validate(&self, input: &LearningInputV2) -> Result<(), ContractError> {
        if self.schema_version != 2 {
            return Err(ContractError::Invalid(
                "Learning report schema_version must be 2",
            ));
        }
        if self.observations.len() > MAX_OBSERVATIONS
            || self.recommendations.len() > MAX_RECOMMENDATIONS
            || self.limitations.len() > MAX_LIMITATIONS
            || self
                .limitations
                .iter()
                .any(|value| value.chars().count() > MAX_TEXT_CHARS)
        {
            return Err(ContractError::Invalid(
                "Learning report exceeds its limits: at most 8 observations, 6 recommendations, 8 limitations, and 1000 characters per text",
            ));
        }
        validate_findings(
            self.observations.iter().chain(&self.recommendations),
            &input.evidence,
        )?;
        validate_learning_report_english(self, &developer_titles(input))?;
        Ok(())
    }

    pub fn markdown(&self, input: &LearningInputV2) -> Result<String, ContractError> {
        self.validate(input)?;
        let source =
            serde_json::to_vec(input).map_err(|_| ContractError::Invalid("input Learning V2"))?;
        let mut text = format!(
            "---\ntype: learning_report\nstatus: proposed\nlanguage: en\nschema_version: 2\npulsation_id: {}\nintegration_epoch: {}\nreport_version: {}\ninput_sha256: {}\n---\n\n# Consultative learning report\n\nThis report is non-normative and does not alter rules, code, queues, or the pulsation outcome.\n",
            serde_json::to_string(&input.pulsation_id).unwrap_or_default(),
            input.integration_epoch,
            input.report_version,
            ContentSha256::of(&source).as_str()
        );
        for (title, findings) in [
            ("Observations", &self.observations),
            ("Recommendations", &self.recommendations),
        ] {
            text.push_str(&format!("\n## {title}\n\n"));
            if findings.is_empty() {
                text.push_str("No supported finding.\n");
            }
            for finding in findings {
                text.push_str(&format!(
                    "- {}\n  Evidence: {}. Recurring: {}.\n",
                    finding.text,
                    finding.evidence_ids.join(", "),
                    finding.recurring
                ));
            }
        }
        text.push_str("\n## Limitations\n\n");
        for limitation in &self.limitations {
            text.push_str(&format!("- {limitation}\n"));
        }
        text.push_str(&format!(
            "- {} items or excerpts were omitted by the budget; scope is local.\n",
            input.omitted
        ));
        Ok(text)
    }
}

fn validate_findings<'a>(
    findings: impl Iterator<Item = &'a LearningFinding>,
    evidence: &[LearningEvidence],
) -> Result<(), ContractError> {
    let allowed = evidence
        .iter()
        .map(|item| (item.id.as_str(), item.pulsation_id.as_str()))
        .collect::<HashMap<_, _>>();
    for finding in findings {
        if finding.text.trim().is_empty() || finding.text.chars().count() > MAX_TEXT_CHARS {
            return Err(ContractError::Invalid(
                "a Learning finding text must have 1 to 1000 characters",
            ));
        }
        if finding.evidence_ids.is_empty() || finding.evidence_ids.len() > MAX_EVIDENCE_IDS {
            return Err(ContractError::Invalid(
                "a Learning finding must cite 1 to 8 evidence_ids",
            ));
        }
        let mut pulses = HashSet::new();
        let mut ids = HashSet::new();
        for id in &finding.evidence_ids {
            let Some(pulse) = allowed.get(id.as_str()) else {
                return Err(ContractError::Invalid(
                    "a Learning finding cites an evidence_id that was not supplied",
                ));
            };
            if !ids.insert(id) {
                return Err(ContractError::Invalid(
                    "a Learning finding repeats an evidence_id",
                ));
            }
            pulses.insert(pulse);
        }
        if finding.recurring && pulses.len() < 2 {
            return Err(ContractError::Invalid(
                "recurring=true requires evidence from at least two pulsations",
            ));
        }
    }
    Ok(())
}

/// Pulsation titles the developer wrote reach the report as host evidence
/// (the current request and `historical_summary` lines such as
/// `failed: teste 3`). Quoting them verbatim is correct, but the English guard
/// judged a title like `teste 3` as Portuguese prose and cost a whole extra
/// Learning call (`ToDoListWebView`, 2026-09-22). Only these host-supplied
/// names, short enough to be a title rather than a request body, are exempt.
fn developer_titles(input: &LearningInputV2) -> Vec<&str> {
    let mut titles = input
        .evidence
        .iter()
        .filter_map(|evidence| match evidence.kind.as_str() {
            "historical_summary" => evidence.text.split_once(": ").map(|(_, title)| title),
            "completed_request" => Some(evidence.text.as_str()),
            _ => None,
        })
        .map(str::trim)
        .filter(|title| !title.is_empty() && title.chars().count() <= 80)
        .collect::<Vec<_>>();
    // Longest first, so a title never leaves a fragment of a longer one.
    titles.sort_by_key(|title| std::cmp::Reverse(title.len()));
    titles.dedup();
    titles
}

fn validate_learning_report_english(
    report: &LearningReportV2,
    titles: &[&str],
) -> Result<(), ContractError> {
    let text_fields = report
        .observations
        .iter()
        .chain(&report.recommendations)
        .map(|finding| finding.text.as_str())
        .chain(report.limitations.iter().map(String::as_str));
    for text in text_fields {
        let prose = titles
            .iter()
            .fold(text.to_owned(), |prose, title| prose.replace(title, " "));
        validate_english_prose("Learning report text", &prose)
            .map_err(|_| ContractError::Invalid("Learning report must be English"))?;
    }
    Ok(())
}

impl LearningReportV1 {
    pub fn validate(&self, input: &LearningInput) -> Result<(), ContractError> {
        if self.schema_version != 1
            || self.observations.len() > 8
            || self.recommendations.len() > 6
            || self.limitations.len() > 8
            || self.limitations.iter().any(|s| s.chars().count() > 1000)
        {
            return Err(ContractError::Invalid("Learning report limits"));
        }
        let allowed: HashMap<_, _> = input
            .evidence
            .iter()
            .map(|e| (e.id.as_str(), e.pulsation_id.as_str()))
            .collect();
        for finding in self.observations.iter().chain(&self.recommendations) {
            if finding.text.trim().is_empty()
                || finding.text.chars().count() > 1000
                || finding.evidence_ids.is_empty()
                || finding.evidence_ids.len() > 8
            {
                return Err(ContractError::Invalid(
                    "Learning finding without evidence or over budget",
                ));
            }
            let mut pulses = HashSet::new();
            let mut ids = HashSet::new();
            for id in &finding.evidence_ids {
                let Some(pulse) = allowed.get(id.as_str()) else {
                    return Err(ContractError::Invalid("unknown Learning evidence"));
                };
                if !ids.insert(id) {
                    return Err(ContractError::Invalid("duplicate Learning evidence"));
                }
                pulses.insert(pulse);
            }
            if finding.recurring && pulses.len() < 2 {
                return Err(ContractError::Invalid(
                    "recurrence requires at least two pulsations",
                ));
            }
        }
        Ok(())
    }
    pub fn markdown(&self, input: &LearningInput) -> Result<String, ContractError> {
        self.validate(input)?;
        let source =
            serde_json::to_vec(input).map_err(|_| ContractError::Invalid("input Learning"))?;
        let mut text = format!(
            "---\ntype: learning_report\nstatus: proposed\nlanguage: en\nschema_version: 1\npulsation_id: {}\nintegration_epoch: {}\nreport_version: {}\ninput_sha256: {}\n---\n\n# Consultative learning report\n\nThis proposal does not change rules, code, queues, or the pulsation outcome.\n",
            serde_json::to_string(&input.pulsation_id).unwrap_or_default(),
            input.integration_epoch,
            input.report_version,
            ContentSha256::of(&source).as_str()
        );
        for (title, findings) in [
            ("Observations", &self.observations),
            ("Recommendations", &self.recommendations),
        ] {
            text.push_str(&format!("\n## {title}\n\n"));
            if findings.is_empty() {
                text.push_str("No supported finding.\n");
            }
            for finding in findings {
                text.push_str(&format!(
                    "- {}\n  Evidence: {}. Recurring: {}.\n",
                    finding.text,
                    finding.evidence_ids.join(", "),
                    finding.recurring
                ));
            }
        }
        text.push_str("\n## Limitations\n\n");
        for limitation in &self.limitations {
            text.push_str(&format!("- {limitation}\n"));
        }
        text.push_str(&format!("- {} input items or excerpts were omitted by the budget; scope is local, not a global review.\n",input.omitted));
        text.push_str("\n## Evidence provenance\n\n");
        for item in &input.evidence {
            text.push_str(&format!(
                "- `{}`: pulsation `{}`, {}.\n",
                item.id, item.pulsation_id, item.kind
            ));
        }
        Ok(text)
    }
}

#[allow(dead_code)] // Retained to read and validate historical V1 reports without migration.
pub(crate) fn schema() -> serde_json::Value {
    use serde_json::json;
    let finding = json!({"type":"object","additionalProperties":false,"required":["text","evidence_ids","recurring"],"properties":{"text":{"type":"string","minLength":1,"maxLength":1000},"evidence_ids":{"type":"array","minItems":1,"maxItems":8,"uniqueItems":true,"items":{"type":"string"}},"recurring":{"type":"boolean"}}});
    json!({"type":"object","additionalProperties":false,"required":["schema_version","observations","recommendations","limitations"],"properties":{"schema_version":{"type":"integer","const":1},"observations":{"type":"array","maxItems":8,"items":finding},"recommendations":{"type":"array","maxItems":6,"items":finding},"limitations":{"type":"array","maxItems":8,"items":{"type":"string","maxLength":1000}}}})
}

pub(crate) fn schema_v2() -> serde_json::Value {
    use serde_json::json;
    let finding = json!({"type":"object","additionalProperties":false,"required":["text","evidence_ids","recurring"],"properties":{"text":{"type":"string","minLength":1,"maxLength":1000},"evidence_ids":{"type":"array","minItems":1,"maxItems":8,"uniqueItems":true,"items":{"type":"string"}},"recurring":{"type":"boolean"}}});
    json!({"type":"object","additionalProperties":false,"required":["schema_version","observations","recommendations","limitations"],"properties":{"schema_version":{"type":"integer","const":2},"observations":{"type":"array","maxItems":8,"items":finding},"recommendations":{"type":"array","maxItems":6,"items":finding},"limitations":{"type":"array","maxItems":8,"items":{"type":"string","maxLength":1000}}}})
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LearningRunSnapshot {
    pub job_id: String,
    pub generation: u64,
    pub budget_calls: u32,
    pub total_calls: u32,
    pub budget_grants: u32,
    pub artifact_id: Option<String>,
    pub diagnostic: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LearningActionRequest {
    pub job_id: String,
    pub expected_generation: u64,
}
