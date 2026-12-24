//! What the developer changes in a creation without asking an agent again: the grades of the
//! assessment (`N251`) and which plan the journey goes on with, the one of today, an older version
//! or the alternative that does not break a rule (`N285`, `R136`). A child of `create_feature`.

use super::{
    COMPASS, Connection, CreationStep, Error, FeatureAssessmentV1, FeaturePlanV1,
    PersistenceService, SettleOutcome, TransactionBehavior, creation_row, json, latest_artifact,
    latest_artifact_version, latest_version, now_text, params, pronto_phase1_committed, rupture,
};

/// The plan to go on with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanChoice {
    /// "Keep version 2 and don't break": the alternative Compass wrote for this break.
    Alternative {
        assessment_version: u32,
        rule_id: String,
    },
    /// Back to a version kept in the history.
    Version(u32),
}

impl PersistenceService {
    /// The developer's own grades. The Assessor's stay in its answer; who approves is always the
    /// developer, so a changed grade asks for no new approval.
    pub fn grade_creation_assessment(
        &self,
        creation_id: &str,
        assessment_version: u32,
        (impact, confidence, effort): (u8, u8, u8),
    ) -> Result<(), Error> {
        if ![impact, confidence, effort]
            .iter()
            .all(|grade| (1..=5).contains(grade))
        {
            return Err(Error::Validation("A grade goes from 1 to 5.".into()));
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let creation = creation_row(&tx, "id", creation_id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        if !matches!(
            creation.step,
            CreationStep::Assessment
                | CreationStep::Dependencies
                | CreationStep::Wave
                | CreationStep::Ready
        ) || pronto_phase1_committed(&tx, &creation)?
        {
            return Err(Error::Validation(
                "The assessment is not open for changes.".into(),
            ));
        }
        let Some((version, mut assessment, _)) =
            latest_artifact::<FeatureAssessmentV1>(&tx, &creation.id, "assessment")?
        else {
            return Err(Error::Validation("There is no assessment yet.".into()));
        };
        if version != assessment_version {
            return Err(Error::Validation(
                "This is an older version of the assessment.".into(),
            ));
        }
        assessment.ice.impact = impact;
        assessment.ice.confidence = confidence;
        assessment.ice.effort = effort;
        tx.execute(
            "UPDATE forge_creation_artifacts SET artifact_json=?3
              WHERE creation_id=?1 AND kind='assessment' AND version=?2",
            params![creation.id, version, json(&assessment)?],
        )?;
        tx.execute(
            "UPDATE forge_creations SET updated_at=?2 WHERE id=?1",
            params![creation.id, now_text(self)],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The journey goes on with another plan, as a new version: the host judges it as it judges
    /// one of Compass, Prumo and Sextant look at it again, and the developer answers its cards.
    /// Compass does not run. Returns the new version.
    pub fn use_creation_plan(&self, creation_id: &str, choice: &PlanChoice) -> Result<u32, Error> {
        let now = now_text(self);
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let creation = creation_row(&tx, "id", creation_id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        let (plan, note) = match choice {
            PlanChoice::Version(version) => (
                latest_artifact_version::<FeaturePlanV1>(&tx, creation_id, "plan", *version)?
                    .map(|(_, plan, _)| plan)
                    .ok_or_else(|| Error::NotFound("The plan has no such version.".into()))?,
                format!("Back to version {version} of the plan."),
            ),
            PlanChoice::Alternative {
                assessment_version,
                rule_id,
            } => {
                if latest_version(&tx, creation_id, "assessment")? != *assessment_version {
                    return Err(Error::Validation(
                        "This analysis belongs to an older assessment.".into(),
                    ));
                }
                (
                    rupture::analyses(&tx, &creation)?
                        .into_iter()
                        .find(|analysis| analysis.rule_id == *rule_id)
                        .and_then(|analysis| analysis.alternative)
                        .ok_or_else(|| {
                            Error::Validation("There is no alternative to go on with yet.".into())
                        })?,
                    format!("Keep the alternative that respects rule {rule_id}."),
                )
            }
        };
        self.change_creation_in(&tx, creation_id, CreationStep::Plan, &note, None, &now)?;
        let creation = creation_row(&tx, "id", creation_id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        let run: String = tx.query_row(
            "SELECT id FROM pipeline_node_runs
              WHERE execution_id=?1 AND agent_id=?2 AND status='waiting'
              ORDER BY run_index DESC LIMIT 1",
            params![creation.execution_id, COMPASS],
            |row| row.get(0),
        )?;
        let output = match self.settle_plan_in(&tx, &creation, &run, &json(&plan)?, &now)? {
            SettleOutcome::Accepted(output) => output,
            SettleOutcome::Rejected(back) => {
                let first = back
                    .failed_tests
                    .into_iter()
                    .next()
                    .map(|failed| format!("{}: {}", failed.name, failed.message));
                return Err(Error::Validation(
                    first
                        .or(back.build_error)
                        .unwrap_or_else(|| "The host refused this plan.".into()),
                ));
            }
        };
        crate::persistence_service::pipeline_checkpoints::replace_output_in(
            &tx,
            &creation.execution_id,
            COMPASS,
            &run,
            &output,
            &now,
        )?;
        tx.execute(
            "UPDATE pipeline_artifacts SET format='json' WHERE node_run_id=?1",
            [&run],
        )?;
        tx.execute(
            "UPDATE pipeline_node_runs SET status='reused', error=NULL, finished_at=?2 WHERE id=?1",
            params![run, now],
        )?;
        let version = latest_version(&tx, creation_id, "plan")?;
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(version)
    }
}

/// The balance of time (`N255`): what the agents may work and what they worked. The developer's
/// wait is not theirs.
pub(super) fn creation_time_in(db: &Connection, creation_id: &str) -> Result<(i64, i64), Error> {
    Ok(db.query_row(
        "SELECT c.budget_ms,
                COALESCE((SELECT CAST(ROUND(SUM((julianday(r.finished_at) - julianday(r.started_at))
                               * 86400000.0)) AS INTEGER)
                            FROM pipeline_node_runs r
                           WHERE r.execution_id=c.execution_id
                             AND r.started_at IS NOT NULL AND r.finished_at IS NOT NULL), 0)
           FROM forge_creations c WHERE c.id=?1",
        [creation_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?)
}
