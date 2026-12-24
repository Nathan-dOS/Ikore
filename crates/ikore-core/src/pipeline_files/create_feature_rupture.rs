//! One decision per rule and assessment. Comparison runs share the frozen
//! pipeline and its cost ledger, never the developer's pending approval.
use super::{
    COMPASS, CreationRow, CreationStep, Error, NodeClaim, PersistenceService, SEXTANT,
    architecture::{self, context, decode, fits},
    creation_row, json, latest_artifact, latest_version, now_text,
};
use crate::feature_forge::preflight::DecisionInputs;
use crate::persistence_service::architecture_rules::{expiry, rules_in};
use ikore_contracts::architecture::{
    ArchitectureRuleV1, FactCitationV1, FitDeclarationV1, RuleChecker,
};
use ikore_contracts::forge::{
    ApproveRuptureV1, ConflictSeverityV1, FeatureAssessmentV1, FeatureBriefV1, FeaturePlanV1,
    FitMarkV1, RuptureAnalysisV1 as Analysis, RuptureComparisonV1 as Comparison,
    RuptureDecisionV1 as Decision, RuptureEntryV1 as Entry, RuptureReachV1 as Reach, TaskFitV1,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::collections::{BTreeMap, BTreeSet};

fn invalid(msg: &str) -> Error {
    Error::Validation(msg.into())
}

fn current(db: &Connection, id: &str, version: u32) -> Result<CreationRow, Error> {
    let c = creation_row(db, "id", id)?.ok_or_else(|| invalid("Unknown creation."))?;
    if c.step!=CreationStep::Assessment||c.pause_reason.is_some()||latest_version(db,id,"assessment")?!=version||
        !db.query_row("SELECT EXISTS(SELECT 1 FROM pipeline_checkpoints p JOIN pipeline_executions e ON e.id=p.execution_id
             WHERE p.execution_id=?1 AND p.agent_id=?2 AND p.state='pending' AND e.status='running')",params![c.execution_id,SEXTANT],|r|r.get::<_,bool>(0))?{
        return Err(invalid("Refresh the pending assessment."));
    }
    Ok(c)
}

pub(super) fn affected(db: &Connection, c: &CreationRow, rule: &str) -> Result<Vec<String>, Error> {
    let rows=db.prepare(
        "SELECT DISTINCT f.id,a.fit_json FROM forge_approved_fits a JOIN forge_features f ON f.id=a.feature_id
         AND f.project_id=a.project_id AND f.revision=a.revision WHERE f.project_id=?1 AND f.id<>?2
         AND f.state NOT IN ('archived','done','ready_for_review') AND (f.wave IS NULL OR f.wave IN ('current','next'))
         ORDER BY f.id")?.query_map(params![c.project_id,c.feature_id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?
        .collect::<Result<Vec<_>,_>>()?;
    let mut features = BTreeSet::new();
    for (id, raw) in rows {
        if decode::<FitDeclarationV1>(&raw)?
            .touched_rules
            .iter()
            .any(|r| r == rule)
        {
            features.insert(id);
        }
    }
    // Arriving creations can have a reviewed plan before they have approved
    // work tasks. Only the latest live plan can require a review.
    let drafts=db.prepare("SELECT COALESCE(r.feature_id,x.feature_id),m.fits_json
        FROM forge_creations x JOIN forge_creation_fits m ON m.creation_id=x.id
        LEFT JOIN forge_corrective_revisions r ON r.creation_id=x.id
        JOIN forge_features f ON f.id=COALESCE(r.feature_id,x.feature_id)
        WHERE x.project_id=?1 AND f.project_id=x.project_id AND x.id<>?2 AND f.id<>?3
          AND x.step IN ('plan','assessment','dependencies','wave','ready')
          AND f.state NOT IN ('archived','done') AND (f.wave IS NULL OR f.wave IN ('current','next'))
          AND m.plan_version=(SELECT MAX(version) FROM forge_creation_artifacts
             WHERE creation_id=x.id AND kind='plan')")?
        .query_map(params![c.project_id,c.id,c.feature_id],|r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?
        .collect::<Result<Vec<_>,_>>()?;
    for (id, raw) in drafts {
        if decode::<Vec<TaskFitV1>>(&raw)?
            .iter()
            .any(|m| m.touched_rules.iter().any(|r| r == rule))
        {
            features.insert(id);
        }
    }
    Ok(features.into_iter().collect())
}

fn reach(
    db: &Connection,
    c: &CreationRow,
    g: &crate::persistence_service::architecture_graph::ProjectGraph,
    rule: &ArchitectureRuleV1,
    marks: &[TaskFitV1],
    alternative: bool,
) -> Result<Reach, Error> {
    let mut modules = BTreeSet::new();
    let mut files = BTreeSet::new();
    let mut gaps = vec![];
    if g.partial || g.unresolved > 0 {
        gaps.push("The graph is incomplete. Impact may reach additional files.".into());
    }
    for m in marks
        .iter()
        .filter(|m| alternative || m.touched_rules.contains(&rule.id))
    {
        modules.extend(m.modules.iter().map(|u| u.name.clone()));
        modules.extend(
            m.dependencies
                .iter()
                .flat_map(|d| [d.from.clone(), d.to.clone()]),
        );
    }
    if !alternative {
        match &rule.expression {
            FactCitationV1::NoDependency { from, to, .. } => {
                modules.extend([from.clone(), to.clone()]);
            }
            FactCitationV1::AllowedDependencies { from, allowed, .. } => {
                modules.insert(from.clone());
                modules.extend(allowed.iter().cloned());
            }
            FactCitationV1::Location { pattern, .. } => {
                for (path, file) in &g.files {
                    if crate::persistence_service::architecture_graph::name_matches(path, pattern) {
                        modules.insert(file.part.clone());
                    }
                }
            }
            FactCitationV1::DependencyOnlyIn { parts, .. } => modules.extend(parts.iter().cloned()),
            FactCitationV1::NoCycle { .. } => {}
        }
    }
    for (path, file) in &g.files {
        if modules.contains(&file.part) || modules.contains(&file.region) {
            files.insert(path.clone());
        }
    }
    let mut queue: Vec<_> = files.iter().cloned().collect();
    let mut dependents = BTreeMap::<&str, Vec<&str>>::new();
    for (from, to) in &g.edges {
        dependents.entry(to).or_default().push(from);
    }
    while let Some(file) = queue.pop() {
        for from in dependents.get(file.as_str()).into_iter().flatten() {
            if files.insert((*from).to_owned()) {
                queue.push((*from).to_owned());
                if let Some(unit) = g.files.get(*from) {
                    modules.insert(unit.part.clone());
                }
            }
        }
    }
    Ok(Reach {
        modules: modules.into_iter().collect(),
        files: files.into_iter().collect(),
        features: affected(db, c, &rule.id)?,
        gaps,
    })
}

pub(super) fn observe(
    svc: &PersistenceService,
    db: &Connection,
    c: &CreationRow,
    version: u32,
    a: &FeatureAssessmentV1,
    inputs: &DecisionInputs,
) -> Result<(), Error> {
    let Some(ctx) = context(db, &c.id)? else {
        return Ok(());
    };
    if ctx.rules.is_empty() {
        return Ok(());
    }
    let brief = latest_artifact::<FeatureBriefV1>(db, &c.id, "brief")?
        .ok_or_else(|| invalid("Missing Brief."))?
        .1;
    let plan_version = latest_version(db, &c.id, "plan")?;
    let marks = fits(db, &c.id, plan_version)?;
    let g = architecture::graph(db, c, &ctx)?;
    let mut requested = BTreeMap::new();
    for item in &brief.requested_breaks {
        requested.insert(
            item.rule_id.clone(),
            (Entry::Conversation, item.developer_input.clone()),
        );
    }
    let mut placements = Vec::new();
    for o in &brief.placement_options {
        let t = ikore_contracts::forge::PlanTaskV1 {
            id: "placement".into(),
            story_ids: vec![],
            title: o.label.clone(),
            kind: ikore_contracts::forge::PlanTaskKindV1::Feature,
            description: String::new(),
            criteria: vec![],
            criterion_links: vec![],
            destination_hint: None,
            depends_on: vec![],
            touched_modules: o.touched_modules.clone(),
            new_dependencies: o.new_dependencies.clone(),
        };
        placements.extend(super::fit::fit_tasks(&g, &ctx.rules, &[t], svc.clock.now()));
    }
    if placements.iter().all(|m| m.mark == FitMarkV1::Breaks) {
        for mark in placements {
            for id in mark.broken_rules {
                requested
                    .entry(id)
                    .or_insert((Entry::Conversation, "No proposed placement fits.".into()));
            }
        }
    }
    for m in &marks {
        for rule in &m.broken_rules {
            requested.entry(rule.clone()).or_insert((
                Entry::Plan,
                format!(
                    "Task {}: {} {}",
                    m.task_id,
                    json(&m.modules)?,
                    json(&m.dependencies)?
                ),
            ));
        }
    }
    for conflict in a
        .conflicts
        .iter()
        .filter(|e| e.severity == ConflictSeverityV1::Blocking)
    {
        let mut id = conflict.decision_ref.clone();
        if let Some(path) = inputs.handle_path(&id)
            && let Some(key)=db.query_row("SELECT r.id FROM architecture_rules r JOIN architecture_decision_paths p ON p.proposal_id=r.proposal_id
                WHERE r.project_id=?1 AND r.state='active' AND p.path=?2",params![c.project_id,path],|r|r.get::<_,String>(0)).optional()?{
            id=key;
        }
        if ctx.rules.iter().any(|r| r.id == id) {
            requested
                .entry(id)
                .or_insert((Entry::Assessment, conflict.conflict.clone()));
        }
    }
    for (id, (entry, evidence)) in requested {
        let rule = ctx
            .rules
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| invalid("Review the changed rule."))?;
        let analysis = Analysis {
            rule_id: id,
            entry,
            evidence,
            reach: reach(db, c, &g, rule, &marks, false)?,
            alternative_reach: None,
            plan_version,
            alternative_version: None,
            alternative: None,
            comparison: None,
            state: "open".into(),
            agent_checked: rule.checker == RuleChecker::Agent,
        };
        db.execute("INSERT INTO forge_ruptures(creation_id,assessment_version,rule_id,analysis_json,state) VALUES(?1,?2,?3,?4,'open')",
            params![c.id,version,analysis.rule_id,json(&analysis)?])?;
        if ctx.light_only {
            make_suggestion(db, c)?;
        }
    }
    Ok(())
}

fn make_suggestion(db: &Connection, c: &CreationRow) -> Result<(), Error> {
    let mut allowed=db.prepare("SELECT a.backend,a.model FROM project_allowed_models a
        WHERE a.project_id=?1 AND EXISTS(SELECT 1 FROM cli_agent_configs b WHERE b.project_id=a.project_id
        AND b.execution_mode='cli_process' AND lower(a.backend)=lower(b.backend)) ORDER BY a.backend,a.model")?
        .query_map([&c.project_id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<Result<Vec<_>,_>>()?;
    allowed.retain(|(_, m)| crate::persistence_service::project_portrait::tier(m) > 1);
    if let Some((b, m)) = allowed
        .into_iter()
        .max_by_key(|(_, m)| crate::persistence_service::project_portrait::tier(m))
    {
        db.execute(
            "INSERT OR IGNORE INTO forge_stronger_suggestions(creation_id,model) VALUES(?1,?2)",
            params![c.id, format!("{b}/{m}")],
        )?;
    }
    Ok(())
}
pub(super) fn suggestion(db: &Connection, c: &CreationRow) -> Result<Option<String>, Error> {
    Ok(db
        .query_row(
            "SELECT model FROM forge_stronger_suggestions WHERE creation_id=?1 AND seen=0",
            [&c.id],
            |r| r.get(0),
        )
        .optional()?)
}
pub(super) fn analyses(db: &Connection, c: &CreationRow) -> Result<Vec<Analysis>, Error> {
    if matches!(c.step, CreationStep::Conversation | CreationStep::Plan) {
        return Ok(vec![]);
    }
    let version = latest_version(db, &c.id, "assessment")?;
    let rows=db.prepare("SELECT analysis_json,state FROM forge_ruptures WHERE creation_id=?1 AND assessment_version=?2 ORDER BY rule_id")?
        .query_map(params![c.id,version],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<Result<Vec<_>,_>>()?;
    rows.into_iter()
        .map(|(raw, state)| {
            let mut a: Analysis = decode(&raw)?;
            a.state = state;
            Ok(a)
        })
        .collect()
}
pub(super) fn ready(
    svc: &PersistenceService,
    db: &Connection,
    c: &CreationRow,
) -> Result<(), Error> {
    let Some(ctx) = context(db, &c.id)? else {
        return Ok(());
    };
    if rules_in(db, &c.project_id)? != ctx.rules {
        return Err(invalid(
            "The accepted architecture changed. Prepare and review a fresh plan.",
        ));
    }
    let version = latest_version(db, &c.id, "plan")?;
    let marks = fits(db, &c.id, version)?;
    let now = svc.clock.now();
    for req in super::sky::decisions(db, &c.id)? {
        if let Decision::TemporaryException {
            until, condition, ..
        } = req.decision
            && (condition.is_none() || req.break_now)
            && expiry(&until).is_none_or(|at| at <= now)
        {
            return Err(invalid(
                "The temporary exception expired. Review the assessment again.",
            ));
        }
    }
    if !ctx.rules.is_empty() {
        let plan = latest_artifact::<FeaturePlanV1>(db, &c.id, "plan")?
            .ok_or_else(|| invalid("Missing plan."))?
            .1;
        let current = super::fit::fit_tasks(
            &architecture::graph(db, c, &ctx)?,
            &ctx.rules,
            &plan.tasks,
            now,
        );
        if current != marks {
            return Err(invalid(
                "The architecture fit changed. Review the plan again.",
            ));
        }
    }
    let analyses = analyses(db, c)?;
    if marks.is_empty()
        || marks.iter().flat_map(|f| &f.broken_rules).any(|id| {
            !analyses
                .iter()
                .any(|a| a.rule_id == *id && a.state == "decided")
        })
        || analyses.iter().any(|a| {
            a.plan_version != version
                || !(a.state == "decided" || a.state == "not_conflict" && a.agent_checked)
        })
    {
        return Err(invalid(
            "Every architecture break needs a decision for this exact plan.",
        ));
    }
    Ok(())
}
fn enqueue(db: &Connection, c: &CreationRow, agent: &str, now: &str) -> Result<(), Error> {
    let node = uuid::Uuid::new_v4().to_string();
    if db.execute("INSERT INTO pipeline_node_runs(id,execution_id,agent_id,run_index,agent_version,agent_json,status,created_at)
        SELECT ?3,execution_id,agent_id,run_index+1,agent_version,agent_json,'waiting',?4 FROM pipeline_node_runs
        WHERE execution_id=?1 AND agent_id=?2 ORDER BY run_index DESC LIMIT 1",params![c.execution_id,agent,node,now])?!=1{
        return Err(invalid("The analysis role is missing."));
    }

    Ok(())
}

fn analysis_for(db: &Connection, c: &CreationRow, rule: &str) -> Result<Analysis, Error> {
    analyses(db, c)?
        .into_iter()
        .find(|r| r.rule_id == rule)
        .ok_or_else(|| invalid("No matching rupture for this assessment."))
}

fn job(db: &Connection, c: &CreationRow) -> Result<Option<Analysis>, Error> {
    let id = db
        .query_row(
            "SELECT rule_id FROM forge_rupture_jobs WHERE creation_id=?1",
            [&c.id],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    id.map(|id| analysis_for(db, c, &id)).transpose()
}

impl PersistenceService {
    pub fn acknowledge_stronger_suggestion(&self, id: &str) -> Result<(), Error> {
        self.connection()?.execute(
            "UPDATE forge_stronger_suggestions SET seen=1 WHERE creation_id=?1",
            [id],
        )?;
        Ok(())
    }

    /// Keep the original assessment checkpoint and accepted plan. These two additional
    /// turns produce comparison material, never a replacement approval.
    pub fn request_rupture_analysis(
        &self,
        id: &str,
        assessment: u32,
        rule_id: &str,
    ) -> Result<(), Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let c = current(&tx, id, assessment)?;
        if job(&tx, &c)?.is_some() || analysis_for(&tx, &c, rule_id)?.state != "open" {
            return Err(invalid(
                "Review the existing analysis before starting another.",
            ));
        }
        tx.execute("INSERT INTO forge_rupture_jobs(creation_id,assessment_version,rule_id) VALUES(?1,?2,?3)",params![id,assessment,rule_id])?;
        tx.execute("UPDATE forge_ruptures SET state='planning' WHERE creation_id=?1 AND assessment_version=?2 AND rule_id=?3",params![id,assessment,rule_id])?;
        enqueue(&tx, &c, COMPASS, &now_text(self))?;
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(())
    }
}

pub(super) fn instructions(db: &Connection, c: &CreationRow, role: &str) -> Result<String, Error> {
    let Some(a) = job(db, c)? else {
        return Ok(String::new());
    };
    let plan = latest_artifact::<FeaturePlanV1>(db, &c.id, "plan")?
        .ok_or_else(|| invalid("Missing plan."))?
        .1;
    let prompt = match role {
        COMPASS => {
            "Write a distinct second plan using the same outcomes. Avoid this break. Return Plan JSON only."
        }
        SEXTANT => {
            "Compare the original and alternative without approving either. For this comparison return JSON with non-empty currentCost, currentRisk, alternativeCost, alternativeRisk, recommendation, rationale and decisionText for developer review."
        }
        _ => return Err(invalid("Unexpected role in the analysis.")),
    };
    Ok(format!(
        "\n### Rupture analysis\n{}\nOriginal: {}\n{prompt}\n",
        json(&a)?,
        json(&plan)?
    ))
}

enum Delivery {
    Alternative(FeaturePlanV1, Reach),
    Comparison(Comparison),
}
fn validate_delivery(
    svc: &PersistenceService,
    db: &Connection,
    c: &CreationRow,
    a: &Analysis,
    claim: &NodeClaim,
    raw: &str,
) -> Result<Delivery, Error> {
    if raw.len() > 250_000 || super::holds_secret(raw) {
        return Err(invalid(
            "The analysis contains a secret or exceeds the size limit.",
        ));
    }
    match (a.state.as_str(), claim.agent.id.as_str()) {
        ("planning", COMPASS) => {
            let plan = super::parse_json_answer::<FeaturePlanV1>(raw)
                .map_err(|_| invalid("Expected an alternative Plan."))?;
            let original = latest_artifact::<FeaturePlanV1>(db, &c.id, "plan")?
                .ok_or_else(|| invalid("Missing plan."))?
                .1;
            let mut errors = vec![];
            architecture::validate_plan(db, c, &plan, raw, &mut errors)?;
            let ctx = context(db, &c.id)?.ok_or_else(|| invalid("Missing architecture."))?;
            let g = architecture::graph(db, c, &ctx)?;
            let marks = super::fit::fit_tasks(&g, &ctx.rules, &plan.tasks, svc.clock.now());
            if !errors.is_empty()
                || plan.tasks.is_empty()
                || plan.tasks.len() > 100
                || plan.tasks == original.tasks
                || plan.criteria != original.criteria
                || plan
                    .check()
                    .iter()
                    .any(|f| f.severity == ikore_contracts::forge::CheckSeverityV1::Critical)
                || plan.tasks.iter().any(|t| {
                    t.criteria.is_empty()
                        || t.title.trim().is_empty()
                        || t.description.trim().is_empty()
                })
                || marks.iter().any(|f| f.mark == FitMarkV1::Breaks)
            {
                return Err(invalid(
                    "Give a distinct, valid alternative that keeps the criteria and avoids the break.",
                ));
            }
            let rule = ctx
                .rules
                .iter()
                .find(|rule| rule.id == a.rule_id)
                .ok_or_else(|| invalid("Missing rule."))?;
            Ok(Delivery::Alternative(
                plan,
                reach(db, c, &g, rule, &marks, true)?,
            ))
        }
        ("comparing", SEXTANT) => {
            let comparison = super::parse_json_answer::<Comparison>(raw)
                .map_err(|_| invalid("Expected a comparison."))?;
            for value in [
                &comparison.current_cost,
                &comparison.current_risk,
                &comparison.alternative_cost,
                &comparison.alternative_risk,
                &comparison.recommendation,
                &comparison.rationale,
                &comparison.decision_text,
            ] {
                if value.trim().is_empty()
                    || value.len() > 2000
                    || super::english("comparison", value).is_some()
                {
                    return Err(invalid(
                        "Include short costs, risks, a recommendation, a reason and decision text.",
                    ));
                }
            }
            Ok(Delivery::Comparison(comparison))
        }
        _ => Err(invalid(
            "The submitted analysis no longer matches this turn.",
        )),
    }
}

pub(super) fn judge(
    svc: &PersistenceService,
    claim: &NodeClaim,
    raw: &str,
) -> Result<Option<super::SettleOutcome>, Error> {
    if !matches!(claim.agent.id.as_str(), COMPASS | SEXTANT) {
        return Ok(None);
    }
    let db = svc.connection()?;
    let Some(c) = creation_row(&db, "execution_id", &claim.execution_id)? else {
        return Ok(None);
    };
    let Some(a) = job(&db, &c)? else {
        return Ok(None);
    };
    Ok(Some(
        match validate_delivery(svc, &db, &c, &a, claim, raw) {
            Ok(_) => super::SettleOutcome::Accepted(raw.to_owned()),
            Err(e) => super::SettleOutcome::Rejected(super::digest(
                super::LoopTrigger::HostCheckFailed,
                vec![super::check("rupture", e.to_string())],
                None,
            )),
        },
    ))
}

impl PersistenceService {
    /// Commit a comparison and release its worker slot in one transaction. A crash before
    /// this point leaves the run recoverable, with the original approval still pending.
    pub(crate) fn finish_rupture_node(
        &self,
        claim: &NodeClaim,
        raw: &str,
        terminal: Option<&str>,
    ) -> Result<bool, Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(c) = creation_row(&tx, "execution_id", &claim.execution_id)? else {
            return Ok(false);
        };
        let Some(mut a) = job(&tx, &c)? else {
            return Ok(false);
        };
        let version = latest_version(&tx, &c.id, "assessment")?;
        let now = now_text(self);
        let outcome = validate_delivery(self, &tx, &c, &a, claim, raw)?;
        if tx.execute("UPDATE pipeline_node_runs SET status='completed',terminal_run_id=?2,finished_at=?3,slot_token=NULL,output_text=?4
          WHERE id=?1 AND status='running' AND slot_token=?5 AND EXISTS(SELECT 1 FROM pipeline_executions WHERE id=?6 AND status='running')",
            params![claim.node_run_id,terminal,now,raw,claim.slot_token,claim.execution_id])?!=1{return Ok(false);}
        tx.execute(
            "DELETE FROM runtime_slots WHERE token=?1",
            [&claim.slot_token],
        )?;

        match outcome {
            Delivery::Alternative(plan, reach) => {
                a.alternative_reach = Some(reach);
                a.alternative_version = Some(a.plan_version + 1);
                a.alternative = Some(plan);
                a.state = "comparing".into();
                enqueue(&tx, &c, SEXTANT, &now)?;
            }
            Delivery::Comparison(comparison) => {
                a.comparison = Some(comparison);
                a.state = "review".into();
                tx.execute(
                    "DELETE FROM forge_rupture_jobs WHERE creation_id=?1",
                    [&c.id],
                )?;
            }
        }
        tx.execute("UPDATE forge_ruptures SET state=?4,analysis_json=?5 WHERE creation_id=?1 AND assessment_version=?2 AND rule_id=?3",
            params![c.id,version,a.rule_id,a.state,json(&a)?])?;
        super::check_creation_budget_in(&tx, &c.execution_id, &now)?;
        tx.commit()?;
        self.runtime_control.wakeup.notify_waiters();
        Ok(true)
    }
}
fn reason(value: &str) -> Result<(), Error> {
    if value.trim().is_empty()
        || value.chars().count() > crate::feature_forge::preflight::MAX_REASON_CHARS
        || super::holds_secret(value)
    {
        return Err(invalid(
            "Include a reason of 1 to 400 characters without secrets.",
        ));
    }
    Ok(())
}

pub(crate) fn check_agent_findings(
    db: &Connection,
    project: &str,
    inputs: &DecisionInputs,
    conflicts: &[crate::feature_forge::preflight::ArchitectureConflict],
) -> Result<(), Error> {
    let rules = rules_in(db, project)?;
    for f in conflicts
        .iter()
        .filter(|f| f.severity == crate::feature_forge::preflight::ConflictSeverity::Blocking)
    {
        let path = inputs.handle_path(&f.decision_ref);
        let key = if let Some(path) = path {
            db.query_row("SELECT r.id FROM architecture_rules r JOIN architecture_decision_paths p ON p.proposal_id=r.proposal_id
                WHERE r.project_id=?1 AND r.state='active' AND p.path=?2",params![project,path],|r|r.get::<_,String>(0)).optional()?
        } else {
            Some(f.decision_ref.clone())
        };
        if let Some(rule_id) = key
            && !rules
                .iter()
                .any(|r| r.id == rule_id && r.checker == RuleChecker::Agent)
        {
            return Err(invalid(
                "Only an agent-checked rule can be marked Not a conflict.",
            ));
        }
    }
    Ok(())
}

fn apply_resolution(
    db: &Connection,
    c: &CreationRow,
    version: u32,
    now: &str,
) -> Result<(), Error> {
    let analysis = analyses(db, c)?;
    if !analysis
        .iter()
        .all(|r| matches!(r.state.as_str(), "decided" | "not_conflict"))
    {
        return Ok(());
    }
    let raw = latest_artifact::<FeatureAssessmentV1>(db, &c.id, "assessment")?
        .ok_or_else(|| invalid("Missing assessment."))?
        .1;
    if !raw
        .conflicts
        .iter()
        .any(|e| e.severity == ConflictSeverityV1::Blocking)
    {
        return Ok(());
    }
    let run:String=db.query_row("SELECT execution_run FROM forge_creation_artifacts WHERE creation_id=?1 AND kind='assessment' AND version=?2",
        params![c.id,version],|r|r.get(0))?;
    let (inputs, conflicts) = if c.seed_kind == "revision" {
        super::stories::draft_assessment(db, c, &run)?
    } else {
        let feature = crate::feature_forge::service::feature(db, &c.project_id, &c.feature_id)?;
        let f = crate::feature_forge::service::preflight_finding_for(
            db,
            &c.feature_id,
            feature.revision,
        )?
        .ok_or_else(|| invalid("Missing finding."))?;
        (f.inputs, f.conflicts)
    };
    for conflict in conflicts
        .iter()
        .filter(|f| f.severity == crate::feature_forge::preflight::ConflictSeverity::Blocking)
    {
        let key=match inputs.handle_path(&conflict.decision_ref){
            Some(path)=>db.query_row("SELECT r.id FROM architecture_rules r JOIN architecture_decision_paths p ON p.proposal_id=r.proposal_id WHERE r.project_id=?1 AND r.state='active' AND p.path=?2",
                params![c.project_id,path],|r|r.get::<_,String>(0)).optional()?,
            None=>Some(conflict.decision_ref.clone())
        };
        if !analysis.iter().any(|a| Some(&a.rule_id) == key.as_ref()) {
            return Ok(());
        }
    }
    let reasons:String=db.query_row("SELECT group_concat(reason,' / ') FROM forge_ruptures WHERE creation_id=?1 AND assessment_version=?2",
        params![c.id,version],|r|r.get(0))?;
    // V34's wire value 'dismissed' represents a released block. The versioned
    // decisions preserve which resolution the developer actually chose.
    if c.seed_kind == "revision" {
        db.execute("INSERT INTO forge_corrective_resolutions(creation_id,assessment_version,inputs_sha256,reason,resolved_at)
            VALUES(?1,?2,?3,?4,?5) ON CONFLICT(creation_id,assessment_version) DO UPDATE SET
            inputs_sha256=excluded.inputs_sha256,reason=excluded.reason,resolved_at=excluded.resolved_at",
            params![c.id,version,inputs.sha256(),reasons,now])?;
    } else {
        db.execute("UPDATE forge_preflight_findings SET resolution='dismissed',reason=?3,resolved_at=?4 WHERE feature_id=?1 AND turn_id=?2 AND resolution='pending'",
            params![c.feature_id,run,reasons,now])?;
    }
    Ok(())
}

pub(crate) fn can_explain_single(
    db: &Connection,
    id: &str,
    assessment: u32,
) -> Result<bool, Error> {
    let c = match current(db, id, assessment) {
        Ok(c) => c,
        Err(Error::Validation(_)) => return Ok(false),
        Err(error) => return Err(error),
    };
    if active(db, id)? {
        return Ok(false);
    }
    let list = analyses(db, &c)?;
    let mut open = list
        .iter()
        .filter(|a| matches!(a.state.as_str(), "open" | "review"));
    let Some(a) = open.next() else {
        return Ok(false);
    };
    Ok(open.next().is_none()
        && a.agent_checked
        && rules_in(db, &c.project_id)?
            .iter()
            .any(|r| r.id == a.rule_id && r.checker == RuleChecker::Agent))
}

pub(super) fn mark_non_conflict_in(
    db: &Connection,
    id: &str,
    assessment: u32,
    rule_id: &str,
    explanation: &str,
    now: &str,
) -> Result<(), Error> {
    reason(explanation)?;
    let c = current(db, id, assessment)?;
    let a = analysis_for(db, &c, rule_id)?;
    if !a.agent_checked
        || active(db, id)?
        || !matches!(a.state.as_str(), "open" | "review")
        || !rules_in(db, &c.project_id)?
            .iter()
            .any(|r| r.id == rule_id && r.checker == RuleChecker::Agent)
    {
        return Err(invalid(
            "Only an agent-checked rule can be marked Not a conflict.",
        ));
    }
    db.execute("UPDATE forge_ruptures SET state='not_conflict',reason=?4 WHERE creation_id=?1 AND assessment_version=?2 AND rule_id=?3",
            params![id,assessment,rule_id,explanation.trim()])?;
    apply_resolution(db, &c, assessment, now)
}

impl PersistenceService {
    pub fn mark_creation_non_conflict(
        &self,
        id: &str,
        assessment: u32,
        rule_id: &str,
        explanation: &str,
    ) -> Result<(), Error> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        mark_non_conflict_in(&tx, id, assessment, rule_id, explanation, &now_text(self))?;
        tx.commit()?;
        Ok(())
    }

    /// Only a developer command can select the scope and duration. A pending
    /// analysis, an old revision or a model response cannot stand in for that command.
    pub fn approve_creation_rupture(
        &self,
        id: &str,
        request: &ApproveRuptureV1,
    ) -> Result<(), Error> {
        reason(&request.reason)?;
        if let Some(text) = &request.decision_text
            && (text.trim().is_empty()
                || text.len() > 2000
                || super::holds_secret(text)
                || super::english("decisionText", text).is_some())
        {
            return Err(invalid(
                "Write the decision in English, in up to 2000 characters and without secrets.",
            ));
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let c = current(&tx, id, request.assessment_version)?;
        let a = analysis_for(&tx, &c, &request.rule_id)?;
        if request.break_now {
            if a.state != "open" || !matches!(request.decision, Decision::TemporaryException { .. })
            {
                return Err(invalid(
                    "Break now requires a dated temporary exception before analysis.",
                ));
            }
        } else if a.state != "review"
            || a.comparison.is_none()
            || a.alternative.is_none()
            || a.alternative_reach.is_none()
        {
            return Err(invalid(
                "Review the alternative and the cost and risk comparison first.",
            ));
        }
        let ctx = context(&tx, id)?.ok_or_else(|| invalid("Missing architecture."))?;
        let rule = ctx
            .rules
            .iter()
            .find(|r| r.id == request.rule_id)
            .ok_or_else(|| invalid("Unknown rule."))?;
        if rules_in(&tx, &c.project_id)? != ctx.rules {
            return Err(invalid("The rule changed. Review the plan again."));
        }
        let plan = latest_artifact::<FeaturePlanV1>(&tx, id, "plan")?
            .ok_or_else(|| invalid("Missing plan."))?
            .1;
        let marks = fits(&tx, id, a.plan_version)?;
        match &request.decision {
            Decision::TemporaryException { paths, .. } | Decision::Exception { paths } => {
                if let Decision::TemporaryException {
                    until, condition, ..
                } = &request.decision
                {
                    match condition {
                        Some(text) if until.is_empty() && !request.break_now => reason(text)?,
                        None if expiry(until).is_some_and(|date| date > self.clock.now()) => (),
                        _ => {
                            return Err(invalid(
                                "Choose a future expiry date, or a review condition after the full comparison.",
                            ));
                        }
                    }
                }
                let valid = |p: &String| {
                    a.reach.files.contains(p)
                        || a.reach.modules.contains(p)
                        || plan
                            .tasks
                            .iter()
                            .any(|t| t.destination_hint.as_ref() == Some(p))
                };
                let units = matches!(
                    rule.expression,
                    FactCitationV1::NoCycle { .. } | FactCitationV1::DependencyOnlyIn { .. }
                );
                if paths.is_empty()
                    || paths.len() > 100
                    || paths.iter().any(|p| {
                        !valid(p)
                            || p.trim().is_empty()
                            || p.contains("..")
                            || p.contains('*')
                            || p.contains('\0')
                    })
                    || marks
                        .iter()
                        .filter(|f| f.broken_rules.contains(&a.rule_id))
                        .any(|f| {
                            if units {
                                return !f.modules.iter().any(|u| paths.contains(&u.name));
                            }
                            !plan
                                .tasks
                                .iter()
                                .filter(|t| t.id == f.task_id)
                                .filter_map(|t| t.destination_hint.as_ref())
                                .any(|p| paths.contains(p))
                        })
                {
                    return Err(invalid(
                        "Name the exact paths or counted modules covered by this exception.",
                    ));
                }
                if units && rule.checker == RuleChecker::App {
                    let mut amended = rule.clone();
                    amended.exceptions.extend(paths.iter().map(|p| {
                        ikore_contracts::architecture::RuleExceptionV1 {
                            path: p.clone(),
                            debt: false,
                            expires_at: None,
                            condition: None,
                        }
                    }));
                    let graph = architecture::graph(&tx, &c, &ctx)?;
                    if super::fit::fit_tasks(&graph, &[amended], &plan.tasks, self.clock.now())
                        .iter()
                        .any(|f| !f.broken_rules.is_empty())
                    {
                        return Err(invalid(
                            "The exception does not cover every affected module.",
                        ));
                    }
                }
            }
            Decision::ChangeRule { replacement: r } => {
                if r.id != rule.id
                    || r.schema_version != 1
                    || r.checker != rule.checker
                    || r.exceptions != rule.exceptions
                    || r.statement.trim().is_empty()
                    || r.statement == rule.statement
                    || r.statement.len() > 400
                    || r.constellation != rule.constellation
                {
                    return Err(invalid(
                        "Review the replacement statement and rule identity.",
                    ));
                }
                let g = architecture::graph(&tx, &c, &ctx)?;
                if r.checker == RuleChecker::App
                    && (g.evaluate(&r.expression).is_err()
                        || super::fit::fit_tasks(
                            &g,
                            std::slice::from_ref(r),
                            &plan.tasks,
                            self.clock.now(),
                        )
                        .iter()
                        .any(|m| m.mark == FitMarkV1::Breaks))
                {
                    return Err(invalid(
                        "The app cannot verify that the replacement rule permits the plan.",
                    ));
                }
            }
        }
        super::sky::check_migration(self, &tx, &c, &plan, request)?;
        let data = json(request)?;
        if super::holds_secret(&data) || data.len() > 250_000 {
            return Err(invalid("The decision is too large or contains a secret."));
        }
        tx.execute("UPDATE forge_ruptures SET state='decided',reason=?4,decision_json=?5 WHERE creation_id=?1 AND assessment_version=?2 AND rule_id=?3",
            params![id,request.assessment_version,request.rule_id,request.reason,data])?;
        apply_resolution(&tx, &c, request.assessment_version, &now_text(self))?;
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn active(db: &Connection, id: &str) -> Result<bool, Error> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM forge_rupture_jobs WHERE creation_id=?1)",
        [id],
        |r| r.get(0),
    )?)
}
