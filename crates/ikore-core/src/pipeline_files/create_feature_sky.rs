//! Architecture commitments at Ready. The host writes the durable intent in
//! the feature transaction, and publishes it through the existing Sky writer.
use super::{
    CreationRow, Error, PersistenceService,
    architecture::{self, context, decode},
    json, latest_artifact, latest_version,
};
use crate::feature_forge::{CreateFeatureRequest, DependencyOrigin, Feature, service};
use ikore_contracts::architecture::{
    ArchitectureRuleV1, BreakExceptionV1, FitDeclarationV1, RuleExceptionV1,
};
use ikore_contracts::forge::{
    ApproveRuptureV1 as Request, ArchitectureBaseV1 as Base, FeatureBriefV1, FeaturePlanV1,
    FitMarkV1, PlanTaskKindV1, RuptureDecisionV1 as Decision,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;

fn invalid(message: &str) -> Error {
    Error::Validation(message.into())
}
pub(super) fn decisions(db: &Connection, id: &str) -> Result<Vec<Request>, Error> {
    let rows=db.prepare("SELECT decision_json FROM forge_ruptures WHERE creation_id=?1 AND assessment_version=?2 AND state='decided' ORDER BY rule_id")?
        .query_map(params![id,latest_version(db,id,"assessment")?],|r|r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
    rows.iter().map(|s| decode(s)).collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MigrationSuggestion {
    pub original_batches: usize,
    pub migration_batches: usize,
    pub separate_feature: bool,
    pub title: String,
}
fn count(
    svc: &PersistenceService,
    db: &Connection,
    c: &CreationRow,
    b: &FeatureBriefV1,
    p: &FeaturePlanV1,
) -> Result<usize, Error> {
    let limit = PersistenceService::runtime_config_from(db)?.context_chars_limit;
    let mut batch = svc.plan_preview_in(db, c, b, p)?;
    let tasks = std::mem::take(&mut batch.tasks);
    let mut total = 0usize;
    for task in tasks {
        batch.tasks.push(task.clone());
        let (cost, _) = svc.preview_cost_in(db, c, p, &batch, limit)?;
        if batch.tasks.len() > 1 && !cost.fits() {
            total += 1;
            batch.tasks = vec![task];
        }
        let (cost, _) = svc.preview_cost_in(db, c, p, &batch, limit)?;
        if !cost.fits() {
            total += cost.required_chars.div_ceil(cost.limit_chars.max(1));
            batch.tasks.clear();
        }
    }
    Ok(total + usize::from(!batch.tasks.is_empty()))
}

fn migration_plan(
    svc: &PersistenceService,
    db: &Connection,
    c: &CreationRow,
    b: &FeatureBriefV1,
    p: &FeaturePlanV1,
    requests: &[Request],
) -> Result<Option<(MigrationSuggestion, FeaturePlanV1)>, Error> {
    let tasks: Vec<_> = requests
        .iter()
        .flat_map(|r| r.migration.iter().cloned())
        .collect();
    if tasks.is_empty() {
        return Ok(None);
    }
    let migration = FeaturePlanV1 {
        tasks,
        criteria: p.criteria.clone(),
        foundation: true,
    };
    let ids: BTreeSet<_> = migration.tasks.iter().map(|t| &t.id).collect();
    if ids.len() != migration.tasks.len()
        || ids.len() > 100
        || p.tasks.iter().any(|t| ids.contains(&t.id))
        || migration.tasks.iter().any(|t| {
            t.id.trim().is_empty()
                || t.kind != PlanTaskKindV1::Foundation
                || t.title.trim().is_empty()
                || t.description.trim().is_empty()
                || t.criteria.is_empty()
                || t.touched_modules.is_empty()
                || t.depends_on.iter().any(|dep| !ids.contains(dep))
                || t.criterion_links.is_empty()
                || t.criterion_links
                    .iter()
                    .any(|id| !p.criteria.iter().any(|criterion| criterion.id == *id))
                || t.story_ids
                    .iter()
                    .any(|id| !b.stories.iter().any(|s| s.id == *id))
        })
    {
        return Err(invalid(
            "Migration tasks must be distinct foundation tasks with linked criteria and their own prerequisites.",
        ));
    }
    let mut combined = p.clone();
    combined.tasks.extend(migration.tasks.iter().cloned());
    if combined
        .check()
        .iter()
        .any(|m| m.severity == ikore_contracts::forge::CheckSeverityV1::Critical)
    {
        return Err(invalid(
            "The migration and the feature must have a valid dependency graph.",
        ));
    }
    let original_batches = count(svc, db, c, b, p)?;
    let migration_batches = count(svc, db, c, b, &migration)?;
    let separate_feature = migration_batches > original_batches;
    Ok(Some((
        MigrationSuggestion {
            original_batches,
            migration_batches,
            separate_feature,
            title: format!("Migration: {}", b.title)
                .chars()
                .take(200)
                .collect(),
        },
        migration,
    )))
}

impl PersistenceService {
    pub fn preview_creation_migration(
        &self,
        id: &str,
        request: &Request,
    ) -> Result<Option<MigrationSuggestion>, Error> {
        let db = self.connection()?;
        let c = super::creation_row(&db, "id", id)?.ok_or_else(|| invalid("Missing creation."))?;
        let b = latest_artifact::<FeatureBriefV1>(&db, id, "brief")?
            .ok_or_else(|| invalid("Missing Brief."))?
            .1;
        let p = latest_artifact::<FeaturePlanV1>(&db, id, "plan")?
            .ok_or_else(|| invalid("Missing Plan."))?
            .1;
        let mut selected = decisions(&db, id)?;
        selected.retain(|r| r.rule_id != request.rule_id);
        selected.push(request.clone());
        Ok(migration_plan(self, &db, &c, &b, &p, &selected)?.map(|(choice, _)| choice))
    }
}

pub(super) fn check_migration(
    svc: &PersistenceService,
    db: &Connection,
    c: &CreationRow,
    p: &FeaturePlanV1,
    req: &Request,
) -> Result<(), Error> {
    let b = latest_artifact::<FeatureBriefV1>(db, &c.id, "brief")?
        .ok_or_else(|| invalid("Missing Brief."))?
        .1;
    let mut selected = decisions(db, &c.id)?;
    selected.push(req.clone());
    if let Some((preview, migration)) = migration_plan(svc, db, c, &b, p, &selected)? {
        if preview.separate_feature != req.link_larger_migration {
            return Err(invalid(
                "Review the migration preview and confirm whether to link a separate feature.",
            ));
        }
        let mut errors = Vec::new();
        architecture::validate_plan(db, c, &migration, &json(&migration)?, &mut errors)?;
        if !errors.is_empty() {
            return Err(invalid("Review the migration modules and dependencies."));
        }
        let ctx = context(db, &c.id)?.ok_or_else(|| invalid("Missing architecture."))?;
        let g = architecture::graph(db, c, &ctx)?;
        let marks = super::fit::fit_tasks(&g, &ctx.rules, &migration.tasks, svc.clock.now());
        if marks.iter().any(|m| m.mark == FitMarkV1::Breaks) {
            return Err(invalid(
                "Migration steps must respect the existing architecture.",
            ));
        }
        if super::rupture::analyses(db, c)?.iter().all(|a| {
            a.rule_id == req.rule_id || matches!(a.state.as_str(), "decided" | "not_conflict")
        }) {
            check_final_rules(svc, &selected, db, c, p)?;
        }
    } else if req.link_larger_migration {
        return Err(invalid("There is no migration to link."));
    }
    Ok(())
}

// Run the entire post-migration plan on the rules that will actually be in
// force. Two individually valid tasks may close a cycle only when combined.
fn check_final_rules(
    svc: &PersistenceService,
    requests: &[Request],
    db: &Connection,
    c: &CreationRow,
    p: &FeaturePlanV1,
) -> Result<(), Error> {
    if requests.is_empty() {
        return Ok(());
    }
    let ctx = context(db, &c.id)?.ok_or_else(|| invalid("Missing architecture."))?;
    let graph = architecture::graph(db, c, &ctx)?;
    let mut rules = ctx.rules;
    for req in requests {
        let rule = rules
            .iter_mut()
            .find(|r| r.id == req.rule_id)
            .ok_or_else(|| invalid("Missing rule."))?;
        match &req.decision {
            Decision::ChangeRule { replacement } => *rule = replacement.clone(),
            Decision::TemporaryException { paths, .. } | Decision::Exception { paths } => {
                for path in paths {
                    rule.exceptions.retain(|e| e.path != *path);
                    rule.exceptions.push(RuleExceptionV1 {
                        path: path.clone(),
                        debt: false,
                        expires_at: None,
                        condition: None,
                    });
                }
            }
        }
    }
    let mut combined = p.tasks.clone();
    combined.extend(requests.iter().flat_map(|r| r.migration.iter().cloned()));
    if super::fit::fit_tasks(&graph, &rules, &combined, svc.clock.now())
        .iter()
        .any(|m| m.mark == FitMarkV1::Breaks)
    {
        return Err(invalid(
            "The combined plan conflicts with the approved architecture decisions.",
        ));
    }
    Ok(())
}

pub(super) fn apply_migration(
    svc: &PersistenceService,
    db: &Connection,
    c: &CreationRow,
    b: &FeatureBriefV1,
    p: &mut FeaturePlanV1,
    action: super::ReadyAction,
) -> Result<(), Error> {
    let requests = decisions(db, &c.id)?;
    check_final_rules(svc, &requests, db, c, p)?;
    let Some((choice, migration)) = migration_plan(svc, db, c, b, p, &requests)? else {
        return Ok(());
    };
    if choice.separate_feature != requests.iter().any(|r| r.link_larger_migration) {
        return Err(invalid(
            "The migration size changed. Review the updated choice.",
        ));
    }
    if choice.separate_feature {
        if action == super::ReadyAction::ImplementNow {
            return Err(invalid(
                "Deliver the linked migration before starting this feature.",
            ));
        }
        let created = service::create_feature_in_tx(
            db,
            &CreateFeatureRequest {
                project_id: c.project_id.clone(),
                request_id: format!("migration-{}", c.id),
                title: choice.title,
                idea: format!("Migrate the architecture before {}.", b.title),
            },
        )?;
        let mut brief = super::stories::approved_brief_for_plan(c, &created, b, &migration, vec![]);
        for t in &mut brief.tasks {
            t.feature_id = Some(created.id.clone());
        }
        brief.objective = created.original_idea.clone();
        service::save_brief(db, &created, &mut brief)?;
        service::upsert_dependency(
            db,
            &c.feature_id,
            &created.id,
            "Deliver the migration first.",
            DependencyOrigin::Human,
        )?;
    } else {
        for t in &mut p.tasks {
            if t.depends_on.is_empty() {
                t.depends_on
                    .extend(migration.tasks.iter().map(|x| x.id.clone()));
            }
        }
        p.tasks.splice(0..0, migration.tasks);
        p.foundation = true;
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchitectureOffer {
    pub feature_id: String,
    pub kind: String,
    pub subject: String,
    pub prompt: String,
}

impl PersistenceService {
    pub fn forge_architecture_offers(
        &self,
        project: &str,
    ) -> Result<Vec<ArchitectureOffer>, Error> {
        let db = self.connection()?;
        Ok(db.prepare("SELECT c.feature_id,c.kind,c.subject FROM forge_architecture_cards c JOIN forge_features f
            ON f.project_id=c.project_id AND f.id=c.feature_id WHERE c.project_id=?1 AND f.state<>'archived'
            AND (c.state='open' OR (c.state='pending_delivery' AND f.state='done')) ORDER BY c.kind,c.feature_id,c.subject")?
            .query_map([project],|r|{
                let kind:String=r.get(1)?;
                let prompt=match kind.as_str(){"review_plan"=>"Review plan?","full_analysis"=>"Run the full rupture analysis?",_=>"Save these patterns as rules?"};
                Ok(ArchitectureOffer{feature_id:r.get(0)?,kind,subject:r.get(2)?,prompt:prompt.into()})
            })?.collect::<Result<Vec<_>,_>>()?)
    }
}

fn card(
    db: &Connection,
    c: &CreationRow,
    feature: &str,
    kind: &str,
    subject: &str,
) -> Result<(), Error> {
    db.execute(
        "INSERT OR IGNORE INTO forge_architecture_cards(project_id,feature_id,kind,subject,state)
        VALUES(?1,?2,?3,?4,CASE WHEN ?3='full_analysis' THEN 'pending_delivery' ELSE 'open' END)",
        params![c.project_id, feature, kind, subject],
    )?;
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Intent {
    pub(crate) request: Request,
    pub(crate) expected: ArchitectureRuleV1,
    pub(crate) path: String,
    pub(crate) original: Option<(String, String)>,
    pub(crate) hub: Option<(String, String)>,
    pub(crate) text: String,
}

/// Bind the approvals to real work task UUIDs, never titles. No filesystem writes here.
pub(super) fn stage(
    svc: &PersistenceService,
    db: &Connection,
    c: &CreationRow,
    f: &Feature,
    p: &FeaturePlanV1,
) -> Result<(), Error> {
    let Some(ctx) = context(db, &c.id)? else {
        return Ok(());
    };
    let version = latest_version(db, &c.id, "plan")?;
    let mut marks = architecture::fits(db, &c.id, version)?;
    let requests = decisions(db, &c.id)?;
    let analyses = super::rupture::analyses(db, c)?;
    let root = svc.project_workspace_path(&c.project_id)?;
    if p.tasks.len() != marks.len() {
        let graph = architecture::graph(db, c, &ctx)?;
        marks = super::fit::fit_tasks(&graph, &ctx.rules, &p.tasks, svc.clock.now());
        if marks
            .iter()
            .flat_map(|m| &m.broken_rules)
            .any(|id| !requests.iter().any(|r| r.rule_id == *id))
        {
            return Err(invalid(
                "Review the additional break in the migration plan.",
            ));
        }
    }
    if !requests.is_empty()
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM forge_rupture_publications p
         JOIN forge_creations c ON c.id=p.creation_id WHERE c.project_id=?1 AND p.state='pending')",
            [&c.project_id],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Err(invalid(
            "Finish the pending architecture publication in this project first.",
        ));
    }
    // Freeze a single post-image for the shared Map. On recovery any of the
    // decisions can see the approved result of the other writes in this batch.
    use crate::persistence_service::project_portrait::{HUB_PATH, section_text};
    let shared_map = if requests
        .iter()
        .any(|r| matches!(r.decision, Decision::ChangeRule { .. }))
        && root.join("observatory").join(HUB_PATH).exists()
    {
        let before = hash(&root, HUB_PATH)?;
        let mut text = section_text(&root, HUB_PATH, "Map");
        for req in &requests {
            if let Decision::ChangeRule { replacement } = &req.decision {
                let old = ctx
                    .rules
                    .iter()
                    .find(|r| r.id == req.rule_id)
                    .ok_or_else(|| invalid("Missing accepted rule."))?;
                let line = format!("Rule {}: {}", old.id, replacement.statement);
                if text.contains(&old.statement) {
                    text = text.replacen(&old.statement, &line, 1);
                } else {
                    text.push_str(&format!("\n\n{line}"));
                }
            }
        }
        Some((before, text.trim().to_owned()))
    } else {
        None
    };
    for request in &requests {
        let a = analyses
            .iter()
            .find(|a| a.rule_id == request.rule_id)
            .ok_or_else(|| invalid("Missing break analysis."))?;
        let expected = ctx
            .rules
            .iter()
            .find(|r| r.id == request.rule_id)
            .ok_or_else(|| invalid("Missing accepted rule."))?
            .clone();
        let digest = crate::exchange::render::sha256_hex(&format!(
            "{}:{}:{}",
            c.id, request.assessment_version, request.rule_id
        ));
        let path = format!("decisions/forge-{}.md", &digest[..24]);
        if root.join("observatory").join(&path).exists() {
            return Err(invalid("A file already occupies the decision destination."));
        }
        let mut original = None;
        let mut hub = None;
        if matches!(request.decision, Decision::ChangeRule { .. }) {
            let snapshot = ikore_sky::observatory::load_observatory_snapshot(&root)
                .map_err(|_| invalid("Review the current Observatory."))?;
            let old = snapshot
                .constellations
                .iter()
                .find(|con| con.id.0 == expected.constellation)
                .ok_or_else(|| {
                    invalid("The original decision disappeared. Refresh the architecture.")
                })?;
            original = Some((old.relative_path.clone(), hash(&root, &old.relative_path)?));
            hub.clone_from(&shared_map);
        }
        let text = request
            .decision_text
            .clone()
            .or_else(|| a.comparison.as_ref().map(|c| c.decision_text.clone()))
            .unwrap_or_else(|| request.reason.clone());
        let intent = Intent {
            request: request.clone(),
            expected,
            path,
            original,
            hub,
            text,
        };
        db.execute("INSERT INTO forge_rupture_publications(creation_id,assessment_version,rule_id,intent_json) VALUES(?1,?2,?3,?4)",
            params![c.id,request.assessment_version,request.rule_id,json(&intent)?])?;
    }
    for (uuid, local) in &f.brief.task_bindings {
        let m = marks
            .iter()
            .find(|m| m.task_id == *local)
            .ok_or_else(|| invalid("An approved task has no fit."))?;
        let mut fit = FitDeclarationV1 {
            modules: m.modules.clone(),
            dependencies: m.dependencies.clone(),
            touched_rules: m.touched_rules.clone(),
            break_exceptions: vec![],
        };
        let mut selected = Vec::new();
        for request in &requests {
            if !fit.touched_rules.contains(&request.rule_id) {
                continue;
            }
            selected.push(request);
            if let Decision::Exception { paths } | Decision::TemporaryException { paths, .. } =
                &request.decision
            {
                for path in paths {
                    if fit.modules.iter().any(|m| m.name == *path)
                        || p.tasks
                            .iter()
                            .any(|t| t.id == *local && t.destination_hint.as_ref() == Some(path))
                    {
                        fit.break_exceptions.push(BreakExceptionV1 {
                            rule: request.rule_id.clone(),
                            path: path.clone(),
                        });
                    }
                }
            }
        }
        db.execute("INSERT INTO forge_approved_fits(project_id,feature_id,revision,task_id,fit_json,decision_json) VALUES(?1,?2,?3,?4,?5,?6)",
            params![c.project_id,f.id,f.revision,uuid,json(&fit)?,json(&selected)?])?;
    }
    if ctx.base != Base::A {
        card(db, c, &f.id, "save_patterns", &c.id)?;
    }
    Ok(())
}

pub(crate) fn hash(root: &Path, path: &str) -> Result<String, Error> {
    let mut full = root.join("observatory");
    let safe = |p: &Path| {
        std::fs::symlink_metadata(p).is_ok_and(|m| !crate::repository_context::is_link(&m))
    };
    if !safe(&full) {
        return Err(invalid("No safe Observatory path."));
    }
    for part in Path::new(path).components() {
        if !matches!(part, std::path::Component::Normal(_)) {
            return Err(invalid("Invalid decision path."));
        }
        full.push(part);
        if !safe(&full) {
            return Err(invalid("A Sky file changed or was moved."));
        }
    }
    Ok(
        crate::orchestration::ContentSha256::of(&std::fs::read(&full)?)
            .as_str()
            .to_owned(),
    )
}

pub(crate) fn record_batch_fit(
    svc: &PersistenceService,
    db: &Connection,
    project: &str,
    pulse: &str,
    tasks: &[crate::feature_forge::WorkTask],
) -> Result<(), Error> {
    let mut found = false;
    let mut base = "A".to_owned();
    let mut modules = BTreeSet::new();
    let mut dependencies = BTreeSet::new();
    let mut rules = BTreeSet::new();
    let mut exceptions = BTreeSet::new();
    for task in tasks {
        let raw:Option<String>=db.query_row("SELECT fit_json FROM forge_approved_fits WHERE project_id=?1 AND task_id=?2 AND revision=?3 AND feature_id=?4",
            params![project,task.id,task.feature_revision,task.draft.feature_id],|r|r.get(0)).optional()?;
        if let Some(raw) = raw {
            let fit: FitDeclarationV1 = decode(&raw)?;
            let source:Option<String>=db.query_row("SELECT a.base FROM forge_creation_architecture a JOIN forge_creation_approvals r ON r.creation_id=a.creation_id
                JOIN forge_creations c ON c.id=a.creation_id LEFT JOIN forge_corrective_revisions cr ON cr.creation_id=c.id
                WHERE COALESCE(cr.feature_id,c.feature_id)=?1 AND r.revision=?2 AND c.project_id=?3",
                params![task.draft.feature_id,task.feature_revision,project],|row|row.get(0)).optional()?;
            if let Some(source) = source {
                base = base.max(source);
            }
            found = true;
            modules.extend(fit.modules);
            dependencies.extend(fit.dependencies);
            rules.extend(fit.touched_rules);
            exceptions.extend(fit.break_exceptions);
        }
    }
    if found {
        db.execute(
            "INSERT INTO forge_dispatched_fits(project_id,pulsation_id,base) VALUES(?1,?2,?3)",
            params![project, pulse, base],
        )?;
        svc.record_task_fit_in(
            db,
            project,
            pulse,
            &FitDeclarationV1 {
                modules: modules.into_iter().collect(),
                dependencies: dependencies.into_iter().collect(),
                touched_rules: rules.into_iter().collect(),
                break_exceptions: exceptions.into_iter().collect(),
            },
        )?;
    }
    Ok(())
}

fn decision_text(intent: &Intent) -> (String, String, String) {
    let label = match &intent.request.decision {
        Decision::Exception { .. } => "Exception",
        Decision::TemporaryException { .. } => "Temporary exception",
        Decision::ChangeRule { .. } => "Change rule",
    };
    let context = format!(
        "{label} for rule {} in {}.",
        intent.expected.id, intent.expected.constellation
    );
    let text = match &intent.request.decision {
        Decision::ChangeRule { replacement } => replacement.statement.clone(),
        Decision::Exception { .. } | Decision::TemporaryException { .. } => format!(
            "{label} for rule {}. {}",
            intent.expected.id,
            crate::persistence_service::project_portrait::plain(&intent.request.reason)
                .chars()
                .take(240)
                .collect::<String>()
        ),
    };
    let tail = match &intent.request.decision {
        Decision::ChangeRule { .. } => format!("Replaces {}.", intent.expected.id),
        Decision::Exception { paths } => format!("Applies only to {}.", paths.join(", ")),
        Decision::TemporaryException {
            paths,
            condition: Some(reason),
            ..
        } => {
            format!(
                "Applies only to {}. Review when: {reason}",
                paths.join(", ")
            )
        }
        Decision::TemporaryException { paths, until, .. } => {
            format!("Applies only to {} through {}.", paths.join(", "), until)
        }
    };
    (
        context,
        text,
        format!(
            "{tail} {}",
            crate::persistence_service::project_portrait::plain(&intent.text)
        ),
    )
}

// The writer appends a Star below the reviewed decision. Check the whole
// section including its exact Star ID so an external edit is never ignored.
fn decision_matches(
    root: &Path,
    path: &str,
    statement: &str,
    stars: &[ikore_sky::observatory::Star],
) -> bool {
    let mut expected = statement.to_owned();
    for star in stars {
        if star.kind == ikore_sky::observatory::StarKind::Decision {
            if star.text.trim() != statement {
                return false;
            }
            expected.push_str(&format!(
                "\n\n> [!star] {} · decision\n> {statement}",
                star.id.0
            ));
        }
    }
    crate::persistence_service::project_portrait::section_text(root, path, "Decision") == expected
}

/// Never adopt an occupied path as proof that a write succeeded. Recovery
/// verifies the exact reviewed sections and Star before it records a receipt.
fn materialize(
    svc: &PersistenceService,
    c: &CreationRow,
    root: &Path,
    intent: &Intent,
) -> Result<String, Error> {
    use crate::persistence_service::project_portrait::{HUB_PATH, section_text};
    use ikore_sky::observatory::{ConstellationType, StarKind, load_observatory_snapshot};
    let (context, statement, consequences) = decision_text(intent);
    let path = &intent.path;
    let on_disk = root.join("observatory").join(path);
    let conflict = || {
        invalid(
            "The Sky decision differs on disk. Preserve the external edit and review publication.",
        )
    };
    let snapshot = load_observatory_snapshot(root).map_err(|_| conflict())?;
    let existing = snapshot
        .constellations
        .iter()
        .find(|con| con.relative_path == *path);
    let mut updated = false;
    if on_disk.exists() {
        hash(root, path)?;
        let con = existing.ok_or_else(conflict)?;
        if con.constellation_type != ConstellationType::Decision
            || con.stars.len() != 1
            || !con
                .stars
                .iter()
                .any(|s| s.kind == StarKind::Decision && s.text.trim() == statement)
            || section_text(root, path, "Context") != context
            || !decision_matches(root, path, &statement, &con.stars)
            || section_text(root, path, "Consequences") != consequences
        {
            return Err(conflict());
        }
    }
    let key = format!("forge-decision:{}:{}", c.id, intent.request.rule_id);
    let mut writer = svc
        .host_writer(&c.project_id, root, &key)
        .map_err(Error::Validation)?;
    let result = (|| -> Result<String, Error> {
        let id = if let Some(con) = existing {
            con.id.clone()
        } else {
            let (id, exists) = writer
                .ensure(
                    path,
                    ConstellationType::Decision,
                    "Approved architecture decision",
                )
                .map_err(Error::Validation)?;
            if exists {
                return Err(conflict());
            }
            for (section, text) in [
                ("Context", &context),
                ("Decision", &statement),
                ("Consequences", &consequences),
            ] {
                writer
                    .set_prose(&id, path, false, section, text)
                    .map_err(Error::Validation)?;
            }
            writer
                .upsert_decision(&id, &statement, None)
                .map_err(Error::Validation)?;
            updated = true;
            id
        };
        if let Some((old, expected_hash)) = &intent.original {
            let prev = snapshot
                .constellations
                .iter()
                .find(|con| con.id.0 == intent.expected.constellation && con.relative_path == *old)
                .ok_or_else(conflict)?;
            let replacement = format!("Superseded by {}.", id.0);
            let written = decision_matches(root, old, &replacement, &prev.stars);
            if !written {
                if hash(root, old)? != *expected_hash {
                    return Err(conflict());
                }
                writer
                    .set_prose(&prev.id, old, true, "Decision", &replacement)
                    .map_err(Error::Validation)?;
                for star in &prev.stars {
                    if star.kind == StarKind::Decision {
                        writer
                            .upsert_decision(&prev.id, &replacement, Some(star))
                            .map_err(Error::Validation)?;
                    }
                }
                updated = true;
            }
            if let Some((base, changed)) = &intent.hub {
                let hub = snapshot
                    .constellations
                    .iter()
                    .find(|con| con.relative_path == HUB_PATH)
                    .ok_or_else(conflict)?;
                let map = section_text(root, HUB_PATH, "Map");
                if map != *changed {
                    if hash(root, HUB_PATH)? != *base {
                        return Err(conflict());
                    }
                    writer
                        .set_prose(&hub.id, HUB_PATH, true, "Map", changed)
                        .map_err(Error::Validation)?;
                    updated = true;
                }
            }
        }
        Ok(id.0)
    })();
    let id = match result {
        Ok(id) => id,
        Err(e) => {
            writer.discard();
            return Err(e);
        }
    };
    if updated {
        writer
            .publish(&c.project_id, root)
            .map_err(Error::Validation)?;
    } else {
        writer.discard();
    }
    let snapshot = load_observatory_snapshot(root).map_err(|_| conflict())?;
    if !snapshot.constellations.iter().any(|con| {
        con.id.0 == id
            && con.relative_path == *path
            && con.stars.iter().any(|s| s.text.trim() == statement)
    }) {
        return Err(conflict());
    }
    if let Some((_, map)) = &intent.hub
        && section_text(root, HUB_PATH, "Map") != *map
    {
        return Err(conflict());
    }
    if let Some((path, _)) = &intent.original {
        let old = snapshot
            .constellations
            .iter()
            .find(|con| con.relative_path == *path && con.id.0 == intent.expected.constellation)
            .ok_or_else(conflict)?;
        if !decision_matches(root, path, &format!("Superseded by {id}."), &old.stars) {
            return Err(conflict());
        }
    }
    Ok(id)
}

pub(super) fn reconcile(svc: &PersistenceService, c: &CreationRow) -> Result<(), Error> {
    // The host's Sky queue serializes individual writes. Serialize the entire
    // read/verify/write/receipt sequence too, including concurrent Ready calls.
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut db = svc.connection()?;
    let rows=db.prepare("SELECT intent_json FROM forge_rupture_publications WHERE creation_id=?1 AND state='pending' ORDER BY rule_id")?
        .query_map([&c.id],|r|r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?;
    if rows.is_empty() {
        return Ok(());
    }
    let root = svc.project_workspace_path(&c.project_id)?;
    if super::checkout_branch(&root) != c.frozen.branch {
        return Err(invalid("Return to the branch of the approved decision."));
    }
    for raw in rows {
        let intent: Intent = decode(&raw)?;
        let rule = &intent.expected;
        let req = &intent.request;
        let current:String=db.query_row("SELECT rule_json FROM architecture_rules WHERE id=?1 AND project_id=?2 AND state='active'",
            params![rule.id,c.project_id],|r|r.get(0))?;
        if decode::<ArchitectureRuleV1>(&current)? != *rule {
            return Err(invalid(
                "The rule changed before publication. Review the accepted version.",
            ));
        }
        let con = materialize(svc, c, &root, &intent)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut changed = rule.clone();
        match &req.decision {
            Decision::ChangeRule { replacement } => {
                changed = replacement.clone();
                changed.constellation = con;
                for id in super::rupture::affected(&tx, c, &rule.id)? {
                    card(&tx, c, &id, "review_plan", &format!("{}:{}", rule.id, c.id))?;
                }
                let portrait:Option<(String,String)>=tx.query_row("SELECT id,map_json FROM architecture_portraits WHERE project_id=?1 AND branch_ref=?2 AND map_json IS NOT NULL ORDER BY created_at DESC,id DESC LIMIT 1",
                    params![c.project_id,c.frozen.branch],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
                if let Some((id, raw)) = portrait {
                    let mut map: ikore_contracts::architecture::ArchitectureMapV1 = decode(&raw)?;
                    let section = match rule.expression.level() {
                        ikore_contracts::architecture::ArchitectureLevel::System => &mut map.system,
                        ikore_contracts::architecture::ArchitectureLevel::Parts => &mut map.parts,
                        ikore_contracts::architecture::ArchitectureLevel::Modules => {
                            &mut map.modules
                        }
                    };
                    if section.contains(&rule.statement) {
                        *section = section.replacen(&rule.statement, &changed.statement, 1);
                    } else {
                        section.push_str(&format!(" Rule {}: {}", changed.id, changed.statement));
                    }
                    tx.execute(
                        "UPDATE architecture_portraits SET map_json=?2 WHERE id=?1",
                        params![id, json(&map)?],
                    )?;
                }
                tx.execute(
                    "DELETE FROM architecture_rule_states WHERE rule_id=?1",
                    [&rule.id],
                )?;
            }
            Decision::Exception { paths } | Decision::TemporaryException { paths, .. } => {
                let (until, condition) = match &req.decision {
                    Decision::TemporaryException {
                        until, condition, ..
                    } => (
                        (!until.is_empty()).then(|| until.clone()),
                        condition.clone(),
                    ),
                    _ => (None, None),
                };
                for path in paths {
                    changed.exceptions.retain(|e| e.path != *path);
                    changed.exceptions.push(RuleExceptionV1 {
                        path: path.clone(),
                        debt: false,
                        expires_at: until.clone(),
                        condition: condition.clone(),
                    });
                }
                if let Some(raw_state) = tx
                    .query_row(
                        "SELECT violations_json FROM architecture_rule_states WHERE rule_id=?1",
                        [&rule.id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                    && let Ok(mut violations) =
                        serde_json::from_str::<std::collections::BTreeSet<String>>(&raw_state)
                {
                    for path in paths {
                        violations.remove(path);
                    }
                    tx.execute(
                        "UPDATE architecture_rule_states SET violations_json=?2 WHERE rule_id=?1",
                        params![rule.id, json(&violations)?],
                    )?;
                }
                if req.break_now {
                    card(&tx, c, &c.feature_id, "full_analysis", &c.id)?;
                }
            }
        }
        if tx.execute("UPDATE architecture_rules SET rule_json=?3 WHERE project_id=?1 AND id=?2 AND rule_json=?4 AND state='active'",
            params![c.project_id,rule.id,json(&changed)?,current])?!=1{return Err(invalid("The approved rule changed during publication."));}
        tx.execute(
            "DELETE FROM architecture_engine_heads WHERE project_id=?1",
            [&c.project_id],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO architecture_decision_paths(proposal_id,path)
            SELECT proposal_id,?2 FROM architecture_rules WHERE id=?1",
            params![rule.id, format!("observatory/{}", intent.path)],
        )?;
        tx.execute("UPDATE forge_rupture_publications SET state='published' WHERE creation_id=?1 AND assessment_version=?2 AND rule_id=?3 AND state='pending'",
            params![c.id,req.assessment_version,rule.id])?;
        tx.commit()?;
    }
    Ok(())
}
