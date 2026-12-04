//! Sky batch events (`stars.stale`, `stars.quarantined`) and `docs_stale` domain trigger bridge (`CO-R16`, `E10`, `E12`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::coordinates::{StarState, StarStateTransition};
use crate::observatory::StarId;

/// Event types emitted by Sky into `sky_events` (`CO-R16`, `E10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SkyEventKind {
    #[serde(rename = "stars.stale")]
    StarsStale,
    #[serde(rename = "stars.quarantined")]
    StarsQuarantined,
}

/// Cause recorded inside a Sky batch event envelope (`E10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyEventCauseKind {
    Reindex,
    BranchSwitch,
    GitArrival,
    HumanEdit,
    Publication,
}

/// Structured cause block in `SkyEventEnvelope` (`E10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkyEventCause {
    pub kind: SkyEventCauseKind,
    pub paths: Vec<String>,
}

/// Batch event envelope emitted once per event type and `(project, branch)` per generation (`CO-R16`, `E10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkyEventEnvelope {
    pub event: SkyEventKind,
    pub project_id: String,
    pub branch_ref: String,
    pub head_oid: String,
    pub generation_seq: u64,
    pub cause: SkyEventCause,
    pub stars: Vec<StarStateTransition>,
}

/// New `docs_stale` domain event payload emitted by Sky in slice `4i` (`E10`, `V79`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocsStalePayload {
    pub kind: String,
    pub event: String,
    pub source: String,
    pub branch_ref: String,
    pub head_oid: String,
    pub generation_seq: u64,
    pub star_ids: Vec<StarId>,
}

/// Builds deduplicated batch `stars.stale` / `stars.quarantined` envelopes for one generation (`CO-R16`, `E10`, `4f`).
pub fn build_generation_event_envelopes(
    project_id: &str,
    branch_ref: &str,
    head_oid: &str,
    generation_seq: u64,
    cause: SkyEventCause,
    transitions: &[StarStateTransition],
) -> Vec<SkyEventEnvelope> {
    let latest: BTreeMap<_, _> = transitions
        .iter()
        .map(|item| (&item.star_id, item))
        .collect();
    let mut stale = Vec::new();
    let mut quarantined = Vec::new();
    for item in latest.into_values() {
        if item.previous_state == item.state {
            continue;
        }
        match item.state {
            StarState::Stale => stale.push(item.clone()),
            StarState::Quarantined => quarantined.push(item.clone()),
            _ => {}
        }
    }

    [
        (SkyEventKind::StarsStale, stale),
        (SkyEventKind::StarsQuarantined, quarantined),
    ]
    .into_iter()
    .filter(|(_, stars)| !stars.is_empty())
    .map(|(event, stars)| SkyEventEnvelope {
        event,
        project_id: project_id.to_owned(),
        branch_ref: branch_ref.to_owned(),
        head_oid: head_oid.to_owned(),
        generation_seq,
        cause: cause.clone(),
        stars,
    })
    .collect()
}

/// Formats the canonical `domain_trigger_outbox.subject_id` string `sky:<branch>:<generationSeq>:stars.stale` (`E10`, `4i`).
pub fn format_docs_stale_subject_id(_branch_ref: &str, _generation_seq: u64) -> String {
    todo!("sky:4i")
}

/// Builds the `docs_stale` JSON payload from a `stars.stale` batch envelope (`E10`, `4i`).
pub fn build_docs_stale_payload(_envelope: &SkyEventEnvelope) -> Option<DocsStalePayload> {
    todo!("sky:4i")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observatory::ConstellationId;

    fn transition(id: &str, previous_state: StarState, state: StarState) -> StarStateTransition {
        StarStateTransition {
            star_id: StarId(id.to_owned()),
            constellation_id: ConstellationId("con_feature".to_owned()),
            previous_state,
            state,
        }
    }

    fn envelopes(transitions: &[StarStateTransition]) -> Vec<SkyEventEnvelope> {
        build_generation_event_envelopes(
            "project",
            "main",
            "head",
            2,
            SkyEventCause {
                kind: SkyEventCauseKind::Reindex,
                paths: Vec::new(),
            },
            transitions,
        )
    }

    #[test]
    fn envelopes_deduplicate_and_sort_each_event() {
        let first = transition("star_a", StarState::Verified, StarState::Stale);
        let last = transition("star_z", StarState::Verified, StarState::Stale);
        let quarantined = transition("star_q", StarState::Stale, StarState::Quarantined);
        let result = envelopes(&[
            last.clone(),
            first.clone(),
            last.clone(),
            quarantined.clone(),
        ]);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].event, SkyEventKind::StarsStale);
        assert_eq!(result[0].stars, [first, last]);
        assert_eq!(result[1].event, SkyEventKind::StarsQuarantined);
        assert_eq!(result[1].stars, [quarantined]);
    }

    #[test]
    fn envelopes_only_use_the_last_transition_for_each_star() {
        let stale = transition("star_a", StarState::Verified, StarState::Stale);
        let quarantined = transition("star_a", StarState::Stale, StarState::Quarantined);
        let result = envelopes(&[stale, quarantined.clone()]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].stars, [quarantined]);
    }

    #[test]
    fn envelopes_omit_unchanged_stars_and_transitions_back_to_verified() {
        assert!(
            envelopes(&[
                transition("star_a", StarState::Verified, StarState::Stale),
                transition("star_a", StarState::Stale, StarState::Verified),
                transition("star_b", StarState::Quarantined, StarState::Quarantined),
            ])
            .is_empty()
        );
        assert!(envelopes(&[]).is_empty());
    }
}
