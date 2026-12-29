//! What the developer does on the board and on the page of a delivery (`N232`, `R59`, `R65`): puts
//! a feature in a wave, by hand and in the order they want, asks for the evidence of a criterion
//! and closes a delivery that still lacks one, with the reason.
//!
//! The limit of Now warns and lets in (ADR-016): what it holds back is the start of the work, in
//! `held_by_the_limit`, which both ways of starting a feature ask.

use std::cmp::Ordering;
use std::collections::HashMap;

use super::service::{feature, insert_task, invalid, json, now, record, task, tasks, text};
use super::{
    AcceptanceCriterion, Feature, FeatureBrief, FeatureForgeService, FeatureState, ForgeSnapshot,
    TaskDraft, TaskEvidence, TaskKind, Wave, WorkTask,
};
use crate::persistence_service::PersistenceServiceError as Error;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

/// The features one wave shows, in its order.
const ON_THE_BOARD: &str = "state NOT IN ('done','archived')";
/// Where a feature that was just created stands: after every other one.
pub(crate) const LAST_PLACE: i64 = i64::MAX / 2;
const EVIDENCE: &str = "Evidence: ";

/// The receipt of a delivery closed with something missing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompletionReceipt {
    pub reason: String,
    /// The criteria that had no evidence then.
    pub missing: Vec<String>,
}

fn limit_of(db: &Connection, project: &str) -> Result<u32, Error> {
    Ok(db
        .query_row(
            "SELECT current_wave_limit FROM forge_project_settings WHERE project_id=?1",
            [project],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(3))
}

/// The order of the board: by hand first and, among those nobody moved, the higher ICE. The
/// features come by age, which settles the rest.
pub(crate) fn in_order(a: &Feature, b: &Feature) -> Ordering {
    a.position
        .cmp(&b.position)
        .then_with(|| match (a.evaluation.score(), b.evaluation.score()) {
            (Some(a), Some(b)) => b.total_cmp(&a),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            _ => Ordering::Equal,
        })
}

/// The features of one wave, or of Arriving, as the board shows them.
fn wave_in_order(
    db: &Connection,
    project: &str,
    wave: Option<Wave>,
) -> Result<Vec<Feature>, Error> {
    let name = wave
        .map(|wave| super::service::enum_string(&wave))
        .transpose()?;
    let ids: Vec<String> = db
        .prepare(&format!(
            "SELECT id FROM forge_features WHERE project_id=?1 AND wave IS ?2 AND {ON_THE_BOARD}
              ORDER BY position, created_at, id"
        ))?
        .query_map(params![project, name], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut found = ids
        .iter()
        .map(|id| feature(db, project, id))
        .collect::<Result<Vec<_>, _>>()?;
    found.sort_by(in_order);
    Ok(found)
}

const fn on_the_way(state: FeatureState) -> bool {
    matches!(
        state,
        FeatureState::Executing | FeatureState::ReadyForReview
    )
}

/// More features are in Now than it holds, and this one is past the limit: what already runs or
/// waits for its review has its place, then the order of the board counts. `(in Now, limit)`.
pub(crate) fn held_by_the_limit(db: &Connection, f: &Feature) -> Result<Option<(u32, u32)>, Error> {
    if f.wave != Some(Wave::Current) || on_the_way(f.state) {
        return Ok(None);
    }
    let limit = limit_of(db, &f.project_id)?;
    let now = wave_in_order(db, &f.project_id, Some(Wave::Current))?;
    let place = now.iter().position(|known| known.id == f.id);
    let ahead = now
        .iter()
        .enumerate()
        .filter(|(index, known)| {
            known.id != f.id && (on_the_way(known.state) || place.is_some_and(|at| *index < at))
        })
        .count();
    let total = u32::try_from(now.len()).unwrap_or(u32::MAX);
    Ok((ahead >= limit as usize).then_some((total, limit)))
}

/// Now is full for a feature that is not in it yet. `(in Now, limit)`.
pub(crate) fn full_for(
    db: &Connection,
    project: &str,
    feature_id: &str,
) -> Result<Option<(u32, u32)>, Error> {
    let limit = limit_of(db, project)?;
    let total: u32 = db.query_row(
        &format!(
            "SELECT count(*) FROM forge_features
              WHERE project_id=?1 AND id<>?2 AND wave='current' AND {ON_THE_BOARD}"
        ),
        params![project, feature_id],
        |row| row.get(0),
    )?;
    Ok((total >= limit).then_some((total, limit)))
}

pub(crate) fn limit_message(in_now: u32, limit: u32) -> String {
    format!(
        "Now has {in_now} of {limit}: this feature starts when another one leaves, or when you put \
         it higher in Now."
    )
}

/// The task whose evidence proves a criterion of a feature. The evidence is of tasks, and the plan
/// says which criteria each task delivers: a criterion is proven once every task that delivers it
/// is done and proven, or once a task asked only for its evidence is. A feature planned before
/// those links is proven as a whole.
pub fn proof_of<'a>(
    feature: &Feature,
    criterion: &str,
    tasks: &[&'a WorkTask],
    evidence: &HashMap<&str, &TaskEvidence>,
) -> Option<&'a WorkTask> {
    let brief = &feature.brief;
    let proven = |task: &WorkTask| {
        task.state == "done"
            && evidence.get(task.id.as_str()).is_some_and(|found| {
                let asked = &task.draft.criteria;
                asked.iter().all(|c| found.criterion_ids.contains(&c.id))
            })
    };
    let (asked, planned): (Vec<&WorkTask>, Vec<&WorkTask>) = tasks
        .iter()
        .copied()
        .partition(|task| is_evidence_task(&task.draft, brief));
    let by_request = asked
        .into_iter()
        .find(|task| task.draft.criteria.iter().any(|c| c.id == criterion) && proven(task));
    if by_request.is_some() {
        return by_request;
    }
    let linked = !brief.task_criterion_links.is_empty();
    let delivers = |task: &WorkTask| {
        !linked
            || brief
                .task_bindings
                .get(&task.id)
                .and_then(|plan| brief.task_criterion_links.get(plan))
                .is_some_and(|links| links.iter().any(|link| link == criterion))
    };
    let by_plan: Vec<&WorkTask> = planned.into_iter().filter(|task| delivers(task)).collect();
    by_plan
        .iter()
        .all(|task| proven(task))
        .then(|| by_plan.last().copied())
        .flatten()
}

/// The tasks a feature is judged by: a task of an older revision only counts when it was done.
pub fn tasks_of<'a>(snapshot: &'a ForgeSnapshot, feature: &Feature) -> Vec<&'a WorkTask> {
    snapshot
        .tasks
        .iter()
        .filter(|task| task.draft.feature_id.as_deref() == Some(feature.id.as_str()))
        .filter(|task| {
            task.state != "superseded"
                && (task.feature_revision == feature.approved_revision || task.state == "done")
        })
        .collect()
}

/// The criteria of a feature that have no evidence yet.
fn unproven(db: &Connection, f: &Feature) -> Result<Vec<String>, Error> {
    let snapshot = FeatureForgeService::snapshot_from_connection(db, &f.project_id)?;
    let evidence: HashMap<&str, &TaskEvidence> = snapshot
        .integration_evidence
        .iter()
        .map(|found| (found.task_id.as_str(), found))
        .collect();
    let tasks = tasks_of(&snapshot, f);
    Ok(f.brief
        .criteria
        .iter()
        .filter(|criterion| proof_of(f, &criterion.id, &tasks, &evidence).is_none())
        .map(|criterion| criterion.id.clone())
        .collect())
}

/// Puts an approved feature in a wave, or back in Arriving, before another one or at the end.
/// Work that runs goes on: only its place changes.
pub(crate) fn place_in(
    db: &Connection,
    project: &str,
    f: &Feature,
    wave: Option<Wave>,
    before: Option<&str>,
) -> Result<Feature, Error> {
    if f.approved_revision != Some(f.revision)
        || matches!(f.state, FeatureState::Archived | FeatureState::Done)
    {
        return Err(invalid(
            "Only an approved feature that is not finished has a wave",
        ));
    }
    let name = wave
        .map(|wave| super::service::enum_string(&wave))
        .transpose()?;
    let mut order: Vec<String> = wave_in_order(db, project, wave)?
        .into_iter()
        .map(|known| known.id)
        .filter(|id| *id != f.id)
        .collect();
    let place = before
        .and_then(|before| order.iter().position(|id| id == before))
        .unwrap_or(order.len());
    order.insert(place, f.id.clone());
    let state = match f.state {
        kept @ (FeatureState::Executing | FeatureState::ReadyForReview) => kept,
        _ if wave.is_some() => FeatureState::Planned,
        _ => FeatureState::Approved,
    };
    db.execute(
        "UPDATE forge_features SET wave=?2, state=?3, updated_at=?4 WHERE id=?1",
        params![f.id, name, super::service::enum_string(&state)?, now()],
    )?;
    for (position, id) in order.iter().enumerate() {
        db.execute(
            "UPDATE forge_features SET position=?2 WHERE id=?1 AND position<>?2",
            params![id, position as i64],
        )?;
    }
    feature(db, project, &f.id)
}

/// A feature that was just created goes last in the wave the developer chose. Its position is the
/// one the forecast of its batch was made with: the admission counts the same characters.
pub(crate) fn enter_in(
    db: &Connection,
    project: &str,
    f: &Feature,
    wave: Wave,
) -> Result<Feature, Error> {
    let placed = place_in(db, project, f, Some(wave), None)?;
    db.execute(
        "UPDATE forge_features SET position=?2 WHERE id=?1",
        params![placed.id, LAST_PLACE],
    )?;
    feature(db, project, &placed.id)
}

/// A task that only brings the evidence of one criterion of its feature.
pub fn is_evidence_task(draft: &TaskDraft, brief: &FeatureBrief) -> bool {
    draft.title.starts_with(EVIDENCE)
        && draft
            .criteria
            .iter()
            .all(|asked| brief.criteria.iter().any(|known| known.id == asked.id))
}

impl FeatureForgeService {
    /// The developer drags a card, or picks its wave. `None` is Arriving.
    pub fn place(
        &self,
        project: &str,
        feature_id: &str,
        wave: Option<Wave>,
        before: Option<&str>,
    ) -> Result<Feature, Error> {
        let mut db = self.persistence.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let f = feature(&tx, project, feature_id)?;
        let placed = place_in(&tx, project, &f, wave, before)?;
        tx.commit()?;
        Ok(placed)
    }

    /// "Request evidence": the criterion becomes a ready task of the same feature, and goes in the
    /// next batch the developer starts (`R65`).
    pub fn request_evidence(
        &self,
        project: &str,
        feature_id: &str,
        expected: u64,
        criterion_id: &str,
    ) -> Result<WorkTask, Error> {
        let mut db = self.persistence.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let f = feature(&tx, project, feature_id)?;
        if f.revision != expected || f.approved_revision != Some(expected) {
            return Err(invalid("Feature revision changed"));
        }
        if f.state != FeatureState::ReadyForReview {
            return Err(invalid(
                "Evidence is asked for while the delivery is under review",
            ));
        }
        let criterion = f
            .brief
            .criteria
            .iter()
            .find(|criterion| criterion.id == criterion_id)
            .ok_or_else(|| invalid("The feature has no such criterion"))?;
        let asked = tasks(&tx, project)?.into_iter().any(|known| {
            known.draft.feature_id.as_deref() == Some(feature_id)
                && !matches!(known.state.as_str(), "done" | "superseded")
                && is_evidence_task(&known.draft, &f.brief)
                && known.draft.criteria.iter().any(|c| c.id == criterion_id)
        });
        if asked {
            return Err(invalid(
                "The evidence of this criterion was already asked for",
            ));
        }
        let words = criterion.description.trim().trim_end_matches('.');
        let title: String = format!("{EVIDENCE}{words}").chars().take(200).collect();
        let created = insert_task(
            &tx,
            project,
            &TaskDraft {
                title,
                kind: TaskKind::Adjustment,
                description: format!(
                    "Prove that the delivered feature meets this criterion, with a check that can \
                     run again: {}\nChange the product only if the check fails.",
                    criterion.description
                ),
                criteria: vec![AcceptanceCriterion {
                    id: criterion.id.clone(),
                    description: criterion.description.clone(),
                }],
                dependencies: Vec::new(),
                feature_id: Some(feature_id.to_owned()),
            },
            Some(expected),
        )?;
        tx.commit()?;
        Ok(created)
    }

    /// "Complete": every criterion has its evidence, judged here again (`R65`).
    pub fn complete_proven(
        &self,
        project: &str,
        feature_id: &str,
        expected: u64,
    ) -> Result<(), Error> {
        {
            let db = self.persistence.connection()?;
            let f = feature(&db, project, feature_id)?;
            let left = unproven(&db, &f)?.len();
            if left > 0 {
                return Err(invalid(format!(
                    "{left} of {} criteria have no evidence: ask for it, or complete with a reason",
                    f.brief.criteria.len()
                )));
            }
        }
        // Evidence is never taken away from a revision: what was proven above still is.
        self.complete(project, feature_id, expected)
    }

    /// "Complete with the reason" (ADR-041): the delivery is closed with a criterion still without
    /// evidence, and the reason stays with it. Evidence asked for and never started is let go.
    pub fn complete_with_reason(
        &self,
        project: &str,
        feature_id: &str,
        expected: u64,
        receipt: &CompletionReceipt,
    ) -> Result<(), Error> {
        text(&receipt.reason, 400)?;
        if ikore_text_policy::secret_redactor::redact_secrets(&receipt.reason)
            .map_or(true, |clean| clean.text != receipt.reason)
        {
            return Err(invalid("The reason holds a secret: remove it"));
        }
        let mut db = self.persistence.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let f = feature(&tx, project, feature_id)?;
        if f.revision != expected || f.approved_revision != Some(expected) {
            return Err(invalid("Feature revision changed"));
        }
        if f.state != FeatureState::ReadyForReview {
            return Err(invalid("Only a delivery under review can be completed"));
        }
        for known in tasks(&tx, project)? {
            if known.draft.feature_id.as_deref() == Some(feature_id)
                && known.state == "ready"
                && known.active_pulsation_id.is_none()
                && is_evidence_task(&known.draft, &f.brief)
            {
                tx.execute(
                    "UPDATE work_tasks SET state='superseded', updated_at=?2 WHERE id=?1",
                    params![known.id, now()],
                )?;
                task(&tx, project, &known.id)?;
            }
        }
        let pending: u32 = tx.query_row(
            "SELECT count(*) FROM work_tasks WHERE feature_id=?1 AND feature_revision=?2
               AND state NOT IN ('done','superseded')",
            params![feature_id, expected],
            |row| row.get(0),
        )?;
        if pending > 0 {
            return Err(invalid(
                "All tasks must be integrated before the delivery is completed",
            ));
        }
        // What is missing is counted here, whatever the screen thought was.
        let receipt = &CompletionReceipt {
            reason: receipt.reason.clone(),
            missing: unproven(&tx, &f)?,
        };
        tx.execute(
            "UPDATE forge_features SET state='done', updated_at=?2 WHERE id=?1",
            params![feature_id, now()],
        )?;
        record(
            &tx,
            project,
            &format!("complete:{feature_id}:{expected}"),
            "complete_feature",
            &json(&receipt)?,
            receipt,
        )?;
        tx.commit()?;
        Ok(())
    }
}
