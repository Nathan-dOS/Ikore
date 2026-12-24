//! Story validation and corrective drafts within the existing creation transaction.
use super::{
    CreationRow, CreationSeed, CreationStep, Error, PersistenceService, accepted_dependency_cards,
    assumption_category, check, creation_row, dependency_edge_of, english, holds_secret, json,
    latest_artifact, latest_artifact_version, latest_version, now_text, set_step, store_artifact,
    task_kind, wave_of,
};
use crate::feature_forge::{
    AcceptanceCriterion, AssumptionCategory, DependencyOrigin, Feature, FeatureAssumption,
    FeatureBrief, FeatureEvaluation, TaskDraft, Wave,
};
use crate::feature_forge::{
    FeatureState,
    preflight::{ArchitectureConflict, ConflictSeverity, DecisionInputs},
    service,
};
use ikore_contracts::forge::BriefAssumptionV1;
use ikore_contracts::forge::{
    AssumptionCategoryV1, FeatureAssessmentV1, FeatureBriefV1, FeaturePlanV1, PlanFindingV1,
    PlanTaskKindV1,
};
use ikore_contracts::loop_contract::FailedCheckV1;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use uuid::Uuid;

pub(super) fn brief_checks(brief: &FeatureBriefV1, require: bool) -> Vec<FailedCheckV1> {
    if !require && !brief.has_story_content() {
        return vec![];
    }
    if require && brief.technical_direction.is_none() {
        return vec![check(
            "technicalDirection",
            "Provide a technical recommendation and the reasons for it.",
        )];
    }
    let mut failures: Vec<_> = brief
        .story_errors()
        .into_iter()
        .map(|(k, v)| check(k, v))
        .collect();
    if !failures.is_empty() {
        return failures;
    }
    for story in &brief.stories {
        for field in [&story.title, &story.rationale, &story.independent_test] {
            failures.extend(english(&story.id, field));
        }
        for s in &story.scenarios {
            for part in [&s.given, &s.when, &s.then] {
                failures.extend(english(&story.id, part));
            }
        }
    }
    for edge in &brief.edge_cases {
        failures.extend(english(&edge.id, &edge.description));
    }
    for metric in &brief.success_criteria {
        failures.extend(english(&metric.id, &metric.description));
    }
    if let Some(d) = &brief.technical_direction {
        for text in [&d.recommendation, &d.rationale]
            .into_iter()
            .chain(&d.rejected_alternatives)
        {
            failures.extend(english("technicalDirection", text));
        }
    }
    failures
}

/// Human provenance must come from the seed or the answers, never from the
/// wording or examples of an agent question.
pub(super) fn human_input(db: &Connection, c: &CreationRow, value: &str) -> Result<bool, Error> {
    if !value.trim().is_empty() && c.seed_text.lines().any(|line| line.trim() == value) {
        return Ok(true);
    }
    Ok(db.query_row("SELECT EXISTS(
        SELECT 1 FROM pipeline_checkpoints cp
        LEFT JOIN pipeline_question_batches q ON q.checkpoint_id=cp.id
        WHERE cp.execution_id=?1 AND cp.agent_id='amber' AND cp.kind='question' AND cp.state='answered'
        AND ((q.checkpoint_id IS NULL AND trim(cp.decision_text)=?2)
           OR EXISTS(SELECT 1 FROM json_each(q.answers_json) WHERE trim(value)=?2))
        UNION ALL SELECT 1 FROM forge_creation_changes WHERE creation_id=?3 AND step='conversation' AND trim(note)=?2
    )",params![c.execution_id,value,c.id], |r|r.get(0))?)
}

pub(super) fn verify_source(db: &Connection, f: &Feature, revision: u64) -> Result<(), Error> {
    if f.state != FeatureState::ReadyForReview
        || f.revision != revision
        || f.approved_revision != Some(revision)
    {
        return Err(Error::Validation(
            "A correction needs the current approved revision ready for review.".into(),
        ));
    }
    let ready:bool=db.query_row(
        "SELECT EXISTS(SELECT 1 FROM forge_feature_revisions r
            JOIN forge_publications p USING(feature_id,revision)
            JOIN forge_features f ON f.id=r.feature_id
            WHERE r.feature_id=?1 AND r.revision=?2 AND r.approved_at IS NOT NULL
              AND r.brief_json=f.brief_json AND p.state='applied')
         AND NOT EXISTS(SELECT 1 FROM work_tasks WHERE feature_id=?1 AND (state IN ('ready','queued') OR active_pulsation_id IS NOT NULL))
         AND NOT EXISTS(SELECT 1 FROM forge_turns WHERE feature_id=?1 AND status='running')
         AND NOT EXISTS(SELECT 1 FROM forge_creations WHERE feature_id=?1 AND step='ready')",
         params![f.id,revision],|row|row.get(0))?;
    if !ready {
        return Err(Error::Validation(
            "The prior approval, publication or work is not settled.".into(),
        ));
    }
    Ok(())
}

pub(super) struct Correction {
    pub feature: Feature,
    pub missing: Vec<String>,
    pub existing: Option<String>,
}

pub(super) fn prepare_correction(
    db: &Connection,
    project: &str,
    seed: &CreationSeed,
    expected: Option<u64>,
) -> Result<Option<Correction>, Error> {
    let CreationSeed::CorrectiveRevision {
        feature_id,
        missing_criteria,
    } = seed
    else {
        return Ok(None);
    };
    let feature = service::feature(db, project, feature_id)?;
    let mut missing = missing_criteria.clone();
    missing.sort();
    // A seed without an explicit version names the initial delivery. A later delivery
    // must name the revision the developer reviewed. Replay never opens a new journey.
    let base = match expected {
        Some(value) => value,
        None => db
            .query_row(
                "SELECT min(revision) FROM forge_feature_revisions
            WHERE feature_id=?1 AND approved_at IS NOT NULL",
                [feature_id],
                |r| r.get::<_, Option<u64>>(0),
            )?
            .ok_or_else(|| {
                Error::Validation("A correction requires an approved revision.".into())
            })?,
    };
    if let Some(existing)=db.query_row("SELECT creation_id FROM forge_corrective_revisions
        WHERE feature_id=?1 AND base_revision=?2 AND missing_json=?3 AND published_revision IS NOT NULL",
        params![feature_id,base,json(&missing)?],|r|r.get(0)).optional()? {
        return Ok(Some(Correction{feature,missing,existing:Some(existing)}));
    }
    verify_source(db, &feature, base)?;
    if missing.is_empty()
        || missing.len() > 100
        || missing.windows(2).any(|w| w[0] == w[1])
        || missing.iter().any(|id| {
            id.trim().is_empty()
                || feature
                    .brief
                    .criteria
                    .iter()
                    .filter(|c| &c.id == id)
                    .count()
                    != 1
        })
    {
        return Err(Error::Validation(
            "Select distinct missing criteria from the approved revision.".into(),
        ));
    }
    // The caller holds BEGIN IMMEDIATE, including the read before allocating a new journey.
    let existing=db.query_row(
        "SELECT c.id,r.missing_json FROM forge_corrective_revisions r JOIN forge_creations c ON c.id=r.creation_id
          WHERE r.feature_id=?1 AND r.base_revision=?2 AND c.step NOT IN ('stopped','archived','done')",
        params![feature.id,feature.revision],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
    if let Some((_, previous)) = &existing
        && *previous != json(&missing)?
    {
        return Err(Error::Validation(
            "Review or stop the active correction before changing its scope.".into(),
        ));
    }
    Ok(Some(Correction {
        feature,
        missing,
        existing: existing.map(|x| x.0),
    }))
}

fn approved_brief(db: &Connection, f: &Feature) -> Result<FeatureBriefV1, Error> {
    // Prefer the exact original Amber output, including suggested links and opaque source handles.
    let raw:Option<String>=db.query_row(
        "SELECT a.artifact_json FROM forge_creations c
         JOIN forge_creation_artifacts a ON a.creation_id=c.id AND a.kind='brief' AND a.version=c.approved_brief_version
         LEFT JOIN forge_creation_approvals r ON r.creation_id=c.id
         WHERE c.step='done' AND ((r.feature_id=?1 AND r.revision=?2)
            OR (r.creation_id IS NULL AND c.feature_id=?1 AND c.seed_kind<>'revision'
            AND ?2=(SELECT MIN(revision) FROM forge_feature_revisions WHERE feature_id=?1 AND approved_at IS NOT NULL)))",
        params![f.id,f.revision],|row|row.get(0)).optional()?;
    if let Some(raw) = raw {
        return serde_json::from_str(&raw).map_err(|e| Error::Runtime(e.to_string()));
    }
    // A feature approved by the earlier Forge has no creation artifact. Preserve its known data.
    let b = &f.brief;
    Ok(FeatureBriefV1 {
        placement_options: vec![],
        requested_breaks: vec![],
        title: f.title.clone(),
        objective: b.objective.clone(),
        audience: b.audience.clone(),
        behavior: b.behavior.clone(),
        scope: b.scope.clone(),
        exclusions: b.exclusions.clone(),
        decisions: b.decisions.clone(),
        pending_decisions: b.pending_decisions.clone(),
        sources: b
            .sources
            .iter()
            .map(|s| s.relative_path.as_str().to_owned())
            .collect(),
        assumptions: b
            .assumptions
            .iter()
            .map(|a| BriefAssumptionV1 {
                id: a.id.clone(),
                text: a.text.clone(),
                reason: a.reason.clone(),
                category: match a.category {
                    AssumptionCategory::Scope => AssumptionCategoryV1::Scope,
                    AssumptionCategory::Security => AssumptionCategoryV1::Security,
                    AssumptionCategory::Technical => AssumptionCategoryV1::Technical,
                    AssumptionCategory::Ux => AssumptionCategoryV1::Ux,
                },
            })
            .collect(),
        suggested_prerequisites: Vec::new(),
        stories: b.stories.clone(),
        edge_cases: b.edge_cases.clone(),
        success_criteria: b.success_criteria.clone(),
        technical_direction: b.technical_direction.clone(),
    })
}

pub(super) fn reuse_brief(
    db: &Connection,
    id: &str,
    execution: &str,
    source: &Correction,
    now: &str,
) -> Result<(), Error> {
    let f = &source.feature;
    let brief = approved_brief(db, f)?;
    let encoded = json(&brief)?;
    // Retain the old V110/V111 receipt before advancing a feature first created there.
    db.execute("INSERT OR IGNORE INTO forge_creation_approvals(creation_id,feature_id,revision,receipt_json)
        SELECT id,feature_id,?2,?3 FROM forge_creations WHERE feature_id=?1 AND step='done' AND seed_kind<>'revision'
        AND ?2=(SELECT min(revision) FROM forge_feature_revisions WHERE feature_id=?1 AND approved_at IS NOT NULL)",
        params![f.id,f.revision,json(f)?])?;
    if holds_secret(&encoded) {
        return Err(Error::Validation(
            "The approved brief contains sensitive data.".into(),
        ));
    }
    db.execute(
        "INSERT INTO forge_corrective_revisions(creation_id,feature_id,base_revision,missing_json)
         VALUES(?1,?2,?3,?4)",
        params![id, f.id, f.revision, json(&source.missing)?],
    )?;
    let run: String = db.query_row(
        "UPDATE pipeline_node_runs SET status='reused',output_text=?2,finished_at=?3
         WHERE execution_id=?1 AND agent_id='amber' AND status='waiting' RETURNING id",
        params![execution, encoded, now],
        |row| row.get(0),
    )?;
    store_artifact(db, id, "brief", &brief, &[], &run, now)?;
    db.execute("INSERT INTO pipeline_artifacts(id,execution_id,node_run_id,producer_agent,recipient_agent,artifact_type,format,content,created_at)
          VALUES(?1,?2,?3,'amber','compass','brief','json',?4,?5)",
          params![Uuid::new_v4().to_string(),execution,run,encoded,now])?;
    set_step(db, id, CreationStep::Plan, now)
}

pub(super) fn missing(
    db: &Connection,
    creation: &CreationRow,
) -> Result<Vec<AcceptanceCriterion>, Error> {
    if creation.seed_kind != "revision" {
        return Ok(vec![]);
    }
    let (base, raw): (u64, String) = db.query_row(
        "SELECT base_revision,missing_json FROM forge_corrective_revisions WHERE creation_id=?1",
        [&creation.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let f = service::feature(db, &creation.project_id, &creation.feature_id)?;
    verify_source(db, &f, base)?;
    let ids: Vec<String> =
        serde_json::from_str(&raw).map_err(|err| Error::Runtime(err.to_string()))?;
    Ok(f.brief
        .criteria
        .into_iter()
        .filter(|c| ids.contains(&c.id))
        .collect())
}

pub(super) fn plan_checks(
    db: &Connection,
    creation: &CreationRow,
    brief: &FeatureBriefV1,
    plan: &FeaturePlanV1,
) -> Result<(Vec<PlanFindingV1>, Vec<FailedCheckV1>), Error> {
    let mut prose = Vec::new();
    let mut brief = brief.clone();
    if creation.seed_kind == "revision" {
        let missing = missing(db, creation)?;
        let source = service::feature(db, &creation.project_id, &creation.feature_id)?;
        let mut required = BTreeSet::new();
        for c in &missing {
            let Some(proposal) = plan.criteria.iter().find(|x| x.id == c.id) else {
                prose.push(check(
                    &c.id,
                    "The correction must address this missing criterion.",
                ));
                continue;
            };
            let links = source
                .brief
                .criterion_stories
                .get(&c.id)
                .cloned()
                .unwrap_or_default();
            let original = format!("{} Verify: {}", proposal.outcome, proposal.verify);
            if (c.description != original
                && (c.description.contains(" Verify: ") || c.description != proposal.outcome))
                || links.len() != proposal.story_ids.len()
                || !links.iter().all(|s| proposal.story_ids.contains(s))
            {
                prose.push(check(&c.id,"Preserve the approved outcome, verification and stories of this missing criterion."));
            }
            required.extend(links);
        }
        for c in &plan.criteria {
            if !missing.iter().any(|x| x.id == c.id) {
                prose.push(check(
                    &c.id,
                    "Only the selected missing criteria belong in this correction.",
                ));
            }
        }
        for task in &plan.tasks {
            if task.criterion_links.is_empty() {
                prose.push(check(
                    &task.id,
                    "Tie every corrective task to at least one missing criterion.",
                ));
            }
        }
        // Existing obligations outside this repair stay with the base revision.
        brief.stories.retain(|s| required.contains(&s.id));
        brief.success_criteria.retain_mut(|m| {
            m.criterion_ids
                .retain(|id| missing.iter().any(|x| x.id == *id));
            m.story_ids.retain(|story| {
                m.criterion_ids.iter().any(|id| {
                    source
                        .brief
                        .criterion_stories
                        .get(id)
                        .is_some_and(|ids| ids.contains(story))
                })
            });
            !m.criterion_ids.is_empty()
        });
    }

    Ok((plan.story_findings(&brief), prose))
}

// Keep M6 on the draft until Ready. An abandoned correction must never alter the
// finding or the approval of the delivered revision.
pub(super) fn draft_assessment(
    db: &Connection,
    creation: &CreationRow,
    run: &str,
) -> Result<(DecisionInputs, Vec<ArchitectureConflict>), Error> {
    let (inputs,conflicts):(String,String)=db.query_row(
       "SELECT inputs_json,conflicts_json FROM forge_corrective_assessments WHERE creation_id=?1 AND node_run_id=?2",
       params![creation.id,run], |row|Ok((row.get(0)?,row.get(1)?)))?;
    Ok((
        serde_json::from_str(&inputs).map_err(|e| Error::Runtime(e.to_string()))?,
        serde_json::from_str(&conflicts).map_err(|e| Error::Runtime(e.to_string()))?,
    ))
}

fn correction_resolution(
    db: &Connection,
    c: &CreationRow,
    run: &str,
    hash: &str,
) -> Result<Option<(String, String)>, Error> {
    Ok(db.query_row("SELECT reason,resolved_at FROM forge_corrective_resolutions r
        JOIN forge_creation_artifacts a ON a.creation_id=r.creation_id AND a.version=r.assessment_version AND a.kind='assessment'
        WHERE r.creation_id=?1 AND a.execution_run=?2 AND r.inputs_sha256=?3
        AND a.version=(SELECT max(version) FROM forge_creation_artifacts WHERE creation_id=?1 AND kind='assessment')",
        params![c.id,run,hash], |row|Ok((row.get(0)?,row.get(1)?))).optional()?)
}

impl PersistenceService {
    /// The developer's reason for rejecting a model finding on this correction only.
    /// The delivered revision and subsequent assessments never inherit this answer.
    pub fn explain_corrective_non_conflict(
        &self,
        id: &str,
        assessment_version: u32,
        reason: &str,
    ) -> Result<(), Error> {
        let reason = reason.trim();
        if reason.is_empty()
            || reason.chars().count() > crate::feature_forge::preflight::MAX_REASON_CHARS
            || holds_secret(reason)
        {
            return Err(Error::Validation(
                "Give a reason of 1 to 400 characters without secrets.".into(),
            ));
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let c = creation_row(&tx, "id", id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        if c.seed_kind != "revision"
            || c.step != CreationStep::Assessment
            || latest_version(&tx, id, "assessment")? != assessment_version
        {
            return Err(Error::Validation(
                "Refresh the current corrective assessment.".into(),
            ));
        }
        missing(&tx, &c)?;
        let run: String = tx.query_row(
            "SELECT execution_run FROM forge_creation_artifacts
            WHERE creation_id=?1 AND kind='assessment' AND version=?2",
            params![id, assessment_version],
            |r| r.get(0),
        )?;
        let (inputs, conflicts) = draft_assessment(&tx, &c, &run)?;
        super::rupture::check_agent_findings(&tx, &c.project_id, &inputs, &conflicts)?;
        if !conflicts
            .iter()
            .any(|c| c.severity == ConflictSeverity::Blocking)
            || inputs.sha256() != self.creation_decisions(&c).sha256()
        {
            return Err(Error::Validation(
                "The current review needs a matching blocking model finding.".into(),
            ));
        }
        // New assessments have a per-rule decision as well as the versioned
        // resolution. The old one-reason command is unambiguous for one finding only.
        if super::architecture::context(&tx, id)?.is_some() {
            let analyses = super::rupture::analyses(&tx, &c)?;
            let [analysis] = analyses.as_slice() else {
                return Err(Error::Validation(
                    "Choose the specific rule to review.".into(),
                ));
            };
            super::rupture::mark_non_conflict_in(
                &tx,
                id,
                assessment_version,
                &analysis.rule_id,
                reason,
                &now_text(self),
            )?;
            tx.commit()?;
            return Ok(());
        }
        tx.execute("INSERT INTO forge_corrective_resolutions(creation_id,assessment_version,inputs_sha256,reason,resolved_at)
            VALUES(?1,?2,?3,?4,?5) ON CONFLICT(creation_id,assessment_version) DO UPDATE SET
            inputs_sha256=excluded.inputs_sha256,reason=excluded.reason,resolved_at=excluded.resolved_at",
            params![id,assessment_version,inputs.sha256(),reason,now_text(self)])?;
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn draft_inputs_hash(
    db: &Connection,
    creation: &CreationRow,
    run: &str,
) -> Result<String, Error> {
    let (inputs, conflicts) = draft_assessment(db, creation, run)?;
    if conflicts
        .iter()
        .any(|c| c.severity == ConflictSeverity::Blocking)
        && correction_resolution(db, creation, run, &inputs.sha256())?.is_none()
    {
        return Err(Error::Validation(
            "Resolve the blocking architecture conflict in the correction first.".into(),
        ));
    }
    Ok(inputs.sha256())
}

pub(super) fn record_approval(
    db: &Connection,
    c: &CreationRow,
    current: &Feature,
) -> Result<(), Error> {
    if c.seed_kind == "revision" {
        let run: String = db.query_row(
            "SELECT execution_run FROM forge_creation_artifacts
           WHERE creation_id=?1 AND kind='assessment' ORDER BY version DESC LIMIT 1",
            [&c.id],
            |row| row.get(0),
        )?;
        let (inputs, conflicts) = draft_assessment(db, c, &run)?;
        let finding = service::insert_preflight_finding(
            db,
            &c.project_id,
            current,
            &run,
            &inputs,
            &conflicts,
        )?;
        if let Some((reason, at)) = correction_resolution(db, c, &run, &inputs.sha256())? {
            db.execute("UPDATE forge_preflight_findings SET resolution='dismissed',reason=?2,resolved_at=?3
                WHERE id=?1 AND resolution='pending'",params![finding.id,reason,at])?;
        }
        if db.execute(
            "UPDATE forge_corrective_revisions SET published_revision=?2
           WHERE creation_id=?1 AND published_revision IS NULL AND base_revision+1=?2",
            params![c.id, current.revision],
        )? != 1
        {
            return Err(Error::Validation(
                "The correction no longer targets this revision.".into(),
            ));
        }
    }
    db.execute(
        "INSERT INTO forge_creation_approvals(creation_id,feature_id,revision) VALUES(?1,?2,?3)",
        params![c.id, current.id, current.revision],
    )?;
    Ok(())
}

pub(super) fn approved_brief_for_plan(
    creation: &CreationRow,
    previous: &Feature,
    brief: &FeatureBriefV1,
    plan: &FeaturePlanV1,
    sources: Vec<crate::orchestration::SourceRevision>,
) -> FeatureBrief {
    let positions: BTreeMap<&str, usize> = plan
        .tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task.id.as_str(), index + 1))
        .collect();
    let mut legacy = FeatureBrief {
        assumptions: brief
            .assumptions
            .iter()
            .map(|assumption| FeatureAssumption {
                id: assumption.id.clone(),
                text: assumption.text.clone(),
                category: assumption_category(assumption.category),
                reason: assumption.reason.clone(),
                review: None,
            })
            .collect(),
        objective: brief.objective.clone(),
        audience: brief.audience.clone(),
        behavior: brief.behavior.clone(),
        scope: brief.scope.clone(),
        exclusions: brief.exclusions.clone(),
        alternatives: Vec::new(),
        decisions: brief.decisions.clone(),
        pending_decisions: brief.pending_decisions.clone(),
        criteria: plan
            .criteria
            .iter()
            .map(|criterion| AcceptanceCriterion {
                id: criterion.id.clone(),
                description: format!("{} Verify: {}", criterion.outcome, criterion.verify),
            })
            .collect(),
        tasks: plan
            .tasks
            .iter()
            .map(|task| TaskDraft {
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
                    .filter_map(|dependency| positions.get(dependency.as_str()))
                    .map(|position| format!("proposal:{position}"))
                    .collect(),
                feature_id: None,
            })
            .collect(),
        sources,
        coverage: "partial".into(),
        foundation: plan.foundation,
        ..FeatureBrief::default()
    };
    approved_scope(&mut legacy, brief, plan);
    if creation.seed_kind == "revision" {
        // Preserve the approved scope for criteria which did not require more work.
        for old in &previous.brief.criteria {
            if !legacy.criteria.iter().any(|c| c.id == old.id) {
                legacy.criteria.push(old.clone());
                if let Some(links) = previous.brief.criterion_stories.get(&old.id) {
                    legacy
                        .criterion_stories
                        .insert(old.id.clone(), links.clone());
                }
            }
        }
    }
    legacy
}

fn approved_scope(b: &mut FeatureBrief, brief: &FeatureBriefV1, plan: &FeaturePlanV1) {
    b.stories = brief.stories.clone();
    b.edge_cases = brief.edge_cases.clone();
    b.success_criteria = brief.success_criteria.clone();
    b.technical_direction = brief.technical_direction.clone();
    b.criterion_stories = plan
        .criteria
        .iter()
        .map(|c| (c.id.clone(), c.story_ids.clone()))
        .collect();
    b.task_stories = plan
        .tasks
        .iter()
        .map(|t| (t.id.clone(), t.story_ids.clone()))
        .collect();
    b.task_plan_ids = plan.tasks.iter().map(|t| t.id.clone()).collect();
    b.task_criterion_links = plan
        .tasks
        .iter()
        .map(|t| (t.id.clone(), t.criterion_links.clone()))
        .collect();
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryBatchSuggestion {
    pub foundation: bool,
    pub story_ids: Vec<String>,
    pub task_ids: Vec<String>,
    pub required_chars: usize,
    pub limit_chars: usize,
    #[serde(default)]
    pub destination_warning: Option<String>,
}

impl PersistenceService {
    /// Forecast the approved projection without publishing or enqueuing it. Source digests
    /// reserve the same number of characters as the hashes recomputed at approval.
    pub(super) fn plan_preview_in(
        &self,
        db: &Connection,
        c: &CreationRow,
        brief: &FeatureBriefV1,
        plan: &FeaturePlanV1,
    ) -> Result<crate::feature_forge::BatchManifest, Error> {
        let mut feature = service::feature(db, &c.project_id, &c.feature_id)?;
        feature.title = brief.title.clone();
        let mut sources = Vec::new();
        for name in &brief.sources {
            let name = name.trim();
            if name.is_empty()
                || ["star_", "con_", "seed:"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
            {
                continue;
            }
            if let Ok(relative_path) = crate::orchestration::RelativeSourcePath::new(name) {
                sources.push(crate::orchestration::SourceRevision {
                    project_id: c.project_id.clone(),
                    relative_path,
                    content_sha256: crate::orchestration::ContentSha256::of(b""),
                });
            }
        }
        feature.brief = approved_brief_for_plan(c, &feature, brief, plan, sources);
        let mut tasks = self.work_tasks_of(c, plan);
        // Use UUID-width aliases for the preview. Only approval assigns work task ids.
        let ids: BTreeMap<_, _> = tasks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.clone(), Uuid::from_u128(i as u128 + 1).to_string()))
            .collect();
        for (t, local) in tasks.iter_mut().zip(&plan.tasks) {
            t.id = ids[&t.id].clone();
            t.feature_revision = Some(feature.revision + 1);
            t.draft.dependencies = t
                .draft
                .dependencies
                .iter()
                .filter_map(|id| ids.get(id).cloned())
                .collect();
            feature
                .brief
                .task_bindings
                .insert(t.id.clone(), local.id.clone());
        }
        feature.revision += 1;
        feature.approved_revision = Some(feature.revision);
        feature.state = FeatureState::Planned;
        feature.position = crate::feature_forge::board::LAST_PLACE;
        feature.wave = c.wave.as_deref().and_then(wave_of).or(Some(Wave::Next));
        let mut feature_dependencies=db.prepare("SELECT prerequisite_id,rationale,origin FROM forge_feature_dependencies WHERE feature_id=?1 ORDER BY prerequisite_id")?
            .query_map([&feature.id],|r|Ok(crate::feature_forge::FeatureDependency{feature_id:feature.id.clone(),prerequisite_id:r.get(0)?,rationale:r.get(1)?,origin:DependencyOrigin::from_db(&r.get::<_,String>(2)?)}))?.collect::<Result<Vec<_>,_>>()?;
        if let Some((v, a, _)) = latest_artifact::<FeatureAssessmentV1>(db, &c.id, "assessment")? {
            feature.evaluation = FeatureEvaluation {
                value: a.dimensions.value,
                alignment: a.dimensions.alignment,
                feasibility: a.dimensions.feasibility,
                usability: a.dimensions.usability,
                impact: Some(a.ice.impact),
                confidence: Some(a.ice.confidence),
                effort: Some(a.ice.effort),
            };
            feature.structural_level = a.level;
            for (card, note) in accepted_dependency_cards(db, &c.id, v)? {
                if let Some((dependent, prerequisite)) = dependency_edge_of(&c.feature_id, &card)
                    && dependent == c.feature_id
                    && !feature_dependencies
                        .iter()
                        .any(|d| d.prerequisite_id == prerequisite)
                {
                    feature_dependencies.push(crate::feature_forge::FeatureDependency {
                        feature_id: feature.id.clone(),
                        prerequisite_id: prerequisite.to_owned(),
                        rationale: note.unwrap_or_default(),
                        origin: DependencyOrigin::Agent,
                    });
                }
            }
        }
        let manifest = crate::feature_forge::BatchManifest {
            schema_version: 1,
            title: feature.title.clone(),
            tasks,
            features: vec![feature],
            feature_dependencies,
            path_confirmation_source: Default::default(),
            task_destinations: Vec::new(),
            destination_notices: Vec::new(),
        };
        Ok(manifest)
    }

    pub(super) fn preview_cost_in(
        &self,
        db: &Connection,
        c: &CreationRow,
        plan: &FeaturePlanV1,
        manifest: &crate::feature_forge::BatchManifest,
        limit: usize,
    ) -> Result<
        (
            crate::feature_forge::batch_budget::BatchContextBudget,
            Option<String>,
        ),
        Error,
    > {
        let enabled = Self::composition_settings_for(db, &c.project_id)?.enabled;
        let version = crate::orchestration::PipelineVersion::for_new_batch(enabled);
        let mut selected = manifest.clone();
        let mut concern = None;
        if enabled {
            let ids = &selected.features[0].brief.task_bindings;
            let hints: HashMap<_, _> = selected
                .tasks
                .iter()
                .filter_map(|t| {
                    let local = ids.get(&t.id)?;
                    let task = plan.tasks.iter().find(|task| task.id == *local)?;
                    Some((t.id.as_str(), task.destination_hint.as_deref()))
                })
                .collect();
            match Self::resolve_batch_destinations(
                db,
                &c.project_id,
                &hints,
                &selected.tasks,
                &selected.features,
            ) {
                Ok(resolved) => {
                    selected.path_confirmation_source =
                        crate::feature_forge::PathConfirmationSource::ForgeGate;
                    selected.task_destinations = resolved.task_destinations;
                    selected.destination_notices = resolved.notices;
                }
                Err(err) => {
                    concern = Some(format!(
                        "Check destinations before starting this batch: {err}"
                    ))
                }
            }
        }
        let budget =
            crate::feature_forge::batch_budget::assess_batch_context(&selected, version, limit)
                .map_err(|err| Error::Runtime(err.to_string()))?;
        Ok((budget, concern))
    }

    /// Preview the same projection as the wave node. It never schedules a task.
    pub fn suggest_creation_batches(&self, id: &str) -> Result<Vec<StoryBatchSuggestion>, Error> {
        let db = self.connection()?;
        let row = creation_row(&db, "id", id)?
            .ok_or_else(|| Error::NotFound("No such creation.".into()))?;
        self.story_batches_in(&db, &row)
    }

    pub(super) fn story_batches_in(
        &self,
        db: &Connection,
        c: &CreationRow,
    ) -> Result<Vec<StoryBatchSuggestion>, Error> {
        let Some((bv, pv)) = c.approved else {
            return Ok(Vec::new());
        };
        let (_, brief, _) = latest_artifact_version::<FeatureBriefV1>(db, &c.id, "brief", bv)?
            .ok_or_else(|| Error::Runtime("Missing approved brief.".into()))?;
        if brief.stories.is_empty() {
            return Ok(vec![]);
        }
        let (_, plan, _) = latest_artifact_version::<FeaturePlanV1>(db, &c.id, "plan", pv)?
            .ok_or_else(|| Error::Runtime("Missing approved plan.".into()))?;
        let mut manifest = self.plan_preview_in(db, c, &brief, &plan)?;
        let limit = PersistenceService::runtime_config_from(db)?.context_chars_limit;
        let assess =
            |m: &crate::feature_forge::BatchManifest| self.preview_cost_in(db, c, &plan, m, limit);
        let tasks = std::mem::take(&mut manifest.tasks);
        let priorities: BTreeMap<_, _> =
            brief.stories.iter().map(|s| (&s.id, s.priority)).collect();
        let mut done = BTreeSet::new();
        let mut groups: Vec<StoryBatchSuggestion> = vec![];
        while done.len() < plan.tasks.len() {
            // Only a ready vertex participates in the priority comparison.
            let (index, task) = plan
                .tasks
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    !done.contains(&t.id) && t.depends_on.iter().all(|id| done.contains(id))
                })
                .min_by_key(|(idx, t)| {
                    (
                        t.kind != PlanTaskKindV1::Foundation,
                        t.story_ids
                            .iter()
                            .filter_map(|id| priorities.get(id).copied())
                            .min()
                            .unwrap_or(u8::MAX),
                        *idx,
                    )
                })
                .ok_or_else(|| Error::Validation("The task graph has no ready vertex.".into()))?;
            let foundation = task.kind == PlanTaskKindV1::Foundation;
            let mut stories = task.story_ids.clone();
            stories.sort();
            let selected = tasks[index].clone();
            let same = groups
                .last()
                .is_some_and(|b| b.foundation == foundation && b.story_ids == stories);
            if !same {
                manifest.tasks.clear();
            }
            manifest.tasks.push(selected.clone());
            let (mut cost, mut warning) = assess(&manifest)?;
            if same && cost.fits() && warning.is_none() {
                if let Some(group) = groups.last_mut() {
                    group.task_ids.push(task.id.clone());
                    group.required_chars = cost.required_chars;
                }
            } else {
                if same {
                    manifest.tasks = vec![selected];
                    (cost, warning) = assess(&manifest)?;
                }
                // An oversized singleton is visible with its actual deficit. It is never admitted here.
                groups.push(StoryBatchSuggestion {
                    foundation,
                    story_ids: stories,
                    task_ids: vec![task.id.clone()],
                    required_chars: cost.required_chars,
                    limit_chars: cost.limit_chars,
                    destination_warning: warning,
                });
            }
            done.insert(task.id.clone());
        }
        Ok(groups)
    }
}
