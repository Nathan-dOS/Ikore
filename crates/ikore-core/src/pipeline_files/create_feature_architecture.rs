//! Forge reads the same graph and the same decisions as the 3G engine. A raw
//! checkout contributes only a bounded observation for the current call.
use super::{
    AMBER, COMPASS, CreationModels, CreationRow, Error, PRUMO, PersistenceService, SEXTANT, json,
};
use crate::persistence_service::{
    architecture_graph::ProjectGraph, architecture_rules::rules_in,
    brownfield_resolution::observed_graph, project_portrait::tier,
};
use ikore_contracts::architecture::{ArchitectureMapV1, ArchitectureRuleV1};
use ikore_contracts::forge::{
    ArchitectureBaseV1 as Base, ArchitectureContextV1 as Context, ArchitectureViewV1,
    FeaturePlanV1, FitMarkV1, TaskFitV1,
};
use ikore_sky::index::GenerationRows;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;
use std::path::Path;

pub(super) const NOT_CHECKED: &str = "not checked: project has no accepted rules";
const OBSERVED: &str = "observed patterns, not rules";
const LIGHT: &str = "Light model in every role. Model-based architecture review is weaker.";
// Provisional until the same Forge I0 replay sets the input limit (N282, Q49).
const LIGHT_BYTES: usize = super::PRINCIPLES_FILE_BYTES;
const MAX_UNIT_LINES: usize = 48;

fn compact(s: &str, n: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(n)
        .collect()
}
fn tokenized(s: &str) -> BTreeSet<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|q| q.len() >= 3)
        .map(str::to_lowercase)
        .collect()
}
fn candidates(g: &ProjectGraph, idea: &str, root: &Path) -> BTreeSet<String> {
    let words = tokenized(idea);
    let mut selected = BTreeSet::new();
    let mut matched = BTreeSet::new();
    // Search is read only, through the same exclusions as Intake. Never re-enumerate
    // a raw checkout: its filter uses only the graph already in memory.
    if !g.head.is_empty()
        && let Ok(repo) = crate::repository_context::RepositoryContext::new(root)
    {
        for term in words.iter().filter(|s| s.len() > 3).take(3) {
            if let Ok(hits) = repo.search(crate::repository_context::SearchRepositoryArgs {
                query: term.clone(),
                mode: None,
                path: None,
                max_results: Some(20),
            }) {
                matched.extend(hits.matches.into_iter().map(|h| h.path));
            }
        }
    }
    for (path, file) in &g.files {
        if matched.contains(path)
            || [path, &file.part, &file.region]
                .iter()
                .any(|name| !tokenized(name).is_disjoint(&words))
        {
            selected.insert(file.part.clone());
            selected.insert(file.region.clone());
        }
    }
    if selected.is_empty() {
        selected.extend(g.parts.iter().take(MAX_UNIT_LINES).map(|p| p.name.clone()));
    }
    selected
}

fn observations(g: &ProjectGraph, selected: &BTreeSet<String>) -> Vec<String> {
    let mut lines = BTreeSet::new();
    for f in g
        .files
        .values()
        .filter(|f| selected.contains(&f.part) || selected.contains(&f.region))
    {
        lines.insert(format!("{} / {}", f.part, f.region));
    }
    for (from, to) in &g.edges {
        if let (Some(a), Some(b)) = (g.files.get(from), g.files.get(to))
            && (selected.contains(&a.part)
                || selected.contains(&a.region)
                || selected.contains(&b.part)
                || selected.contains(&b.region))
        {
            lines.insert(format!(
                "{} / {} -> {} / {}",
                a.part, a.region, b.part, b.region
            ));
        }
    }
    lines.into_iter().collect()
}

pub(super) fn prepare(
    db: &Connection,
    id: &str,
    project: &str,
    root: &Path,
    source: (&str, &str),
    models: &CreationModels,
    rows: Option<&GenerationRows>,
) -> Result<(), Error> {
    let (branch, idea) = source;
    let rules = rules_in(db, project)?;
    let base = if !rules.is_empty() {
        Base::A
    } else if rows.is_some() {
        Base::B
    } else {
        Base::C
    };
    let mut ctx = Context {
        schema_version: 1,
        base,
        portrait_revision: None,
        summary: String::new(),
        parts: vec![],
        selected_units: vec![],
        rules,
        stars: vec![],
        gaps: vec![],
        light_only: [
            &models.amber,
            &models.compass,
            &models.prumo,
            &models.sextant,
        ]
        .iter()
        .all(|m| tier(&m.model) == 1),
    };
    let mut graph_json = None;
    if base == Base::A {
        let portrait:Option<(String,String)>=db.query_row(
            "SELECT head_oid,map_json FROM architecture_portraits WHERE project_id=?1 AND branch_ref=?2 AND map_json IS NOT NULL
             ORDER BY created_at DESC,id DESC LIMIT 1",params![project,branch],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((head, raw)) = portrait {
            let map: ArchitectureMapV1 = decode(&raw)?;
            ctx.portrait_revision = Some(head);
            ctx.summary = compact(&map.system, 1000);
            ctx.parts.extend([map.parts, map.modules]);
        } else {
            ctx.gaps
                .push("The portrait is unavailable on this branch.".into());
        }
    } else {
        ctx.summary = OBSERVED.into();
        ctx.gaps.push(NOT_CHECKED.into());
    }
    if let Some(rows) = rows {
        let graph = if base == Base::B {
            // Stars do not imply that the project was mapped. Read today's imports
            // under the onboarding budget without creating or refreshing a cache.
            let mut g = observed_graph(
                root,
                project,
                crate::orchestration::CollectionBudget::default(),
            )?;
            g.head.clone_from(&rows.generation.head_oid);
            let mut regions = rows
                .constellations
                .iter()
                .filter_map(|c| c.region.as_ref())
                .collect::<Vec<_>>();
            regions.sort_by_key(|r| std::cmp::Reverse(r.len()));
            for (path, file) in &mut g.files {
                if let Some(r) = regions.iter().find(|r| {
                    path.strip_prefix(r.as_str())
                        .is_some_and(|tail| tail.starts_with('/'))
                }) {
                    file.region.clone_from(r);
                }
            }
            g.regions = g.files.values().map(|f| f.region.clone()).collect();
            g
        } else {
            ProjectGraph::read(db, project, root, rows)?
        };
        let selected = candidates(&graph, idea, root);
        ctx.selected_units.extend(selected.iter().cloned());
        if graph.partial || graph.unresolved > 0 {
            ctx.gaps.push("The import graph is partial.".into());
        }
        let mut parts = observations(&graph, &selected);
        if parts.len() > MAX_UNIT_LINES {
            parts.truncate(MAX_UNIT_LINES);
            ctx.gaps
                .push("Only part of the module map is shown.".into());
        }
        if !ctx.light_only || ctx.parts.is_empty() {
            parts.append(&mut ctx.parts);
        }
        ctx.parts = parts;
        for star in &rows.stars {
            let relevant = rows
                .constellations
                .iter()
                .find(|c| c.id == star.constellation_id)
                .and_then(|c| c.region.as_ref())
                .is_some_and(|r| selected.contains(r))
                || star
                    .coordinates
                    .iter()
                    .filter_map(|c| c.path.as_ref())
                    .any(|p| {
                        graph.files.get(p).is_some_and(|f| {
                            selected.contains(&f.part) || selected.contains(&f.region)
                        })
                    });
            if !relevant {
                continue;
            }
            if ctx.stars.len() >= MAX_UNIT_LINES {
                ctx.gaps
                    .push("Additional Stars available through search.".into());
                break;
            }
            let text = format!("{}: {} — {}", star.id.0, star.heading, star.text);
            if !super::holds_secret(&text) {
                ctx.stars
                    .push(compact(&text, if ctx.light_only { 180 } else { 800 }));
            }
        }
        graph_json = Some(json(&graph)?);
    } else if base == Base::A {
        return Err(Error::Validation(
            "Refresh the Sky index for the accepted architecture before planning.".into(),
        ));
    }
    db.execute("INSERT INTO forge_creation_architecture(creation_id,base,context_json,graph_json) VALUES(?1,?2,?3,?4)",
        params![id,format!("{base:?}"),json(&ctx)?,graph_json])?;
    if base != Base::A {
        db.execute("INSERT OR IGNORE INTO forge_architecture_choices(project_id,creation_id) VALUES(?1,?2)",params![project,id])?;
    }
    Ok(())
}

pub(super) fn decode<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, Error> {
    serde_json::from_str(raw)
        .map_err(|_| Error::Validation("The frozen architecture record is invalid.".into()))
}
pub(super) fn context(db: &Connection, id: &str) -> Result<Option<Context>, Error> {
    db.query_row(
        "SELECT context_json FROM forge_creation_architecture WHERE creation_id=?1",
        [id],
        |r| r.get::<_, String>(0),
    )
    .optional()?
    .map(|raw| decode(&raw))
    .transpose()
}
pub(super) fn graph(
    db: &Connection,
    c: &CreationRow,
    ctx: &Context,
) -> Result<ProjectGraph, Error> {
    if ctx.base == Base::C {
        let root: String = db.query_row(
            "SELECT workspace_path FROM projects WHERE id=?1",
            [&c.project_id],
            |r| r.get(0),
        )?;
        return observed_graph(
            Path::new(&root),
            &c.project_id,
            crate::orchestration::CollectionBudget::default(),
        );
    }
    let raw: String = db.query_row(
        "SELECT graph_json FROM forge_creation_architecture WHERE creation_id=?1",
        [&c.id],
        |r| r.get(0),
    )?;
    decode(&raw)
}
pub(super) fn fits(db: &Connection, id: &str, version: u32) -> Result<Vec<TaskFitV1>, Error> {
    let row = db
        .query_row(
            "SELECT fits_json FROM forge_creation_fits WHERE creation_id=?1 AND plan_version=?2",
            params![id, version],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    row.map(|r| decode(&r))
        .transpose()
        .map(Option::unwrap_or_default)
}
fn base_line(ctx: &Context) -> String {
    match ctx.base {
        Base::A => format!(
            "Architecture base A: {} accepted rules, portrait {}",
            ctx.rules.len(),
            ctx.portrait_revision.as_deref().unwrap_or("unavailable")
        ),
        Base::B => format!("Architecture base B: Sky Stars only, {OBSERVED}"),
        Base::C => format!("Architecture base C: no Sky, {OBSERVED}"),
    }
}

fn fit_line(fits: &[TaskFitV1]) -> String {
    let mut text = "Fit".to_owned();
    for f in fits {
        let names = f
            .modules
            .iter()
            .map(|m| m.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let deps = f
            .dependencies
            .iter()
            .map(|d| format!("{} -> {}", d.from, d.to))
            .collect::<Vec<_>>()
            .join(", ");
        text.push_str(&format!(
            "\n{}: {:?} [{}] [{}] {}. Rules [{}].",
            f.task_id,
            f.mark,
            names,
            deps,
            f.comparison,
            f.touched_rules.join(", ")
        ));
        if !f.broken_rules.is_empty() {
            text.push_str(&format!(" Breaks [{}].", f.broken_rules.join(", ")));
        }
        if !f.to_check.is_empty() {
            text.push_str(&format!(
                " Agent rules to check [{}].",
                f.to_check.join(", ")
            ));
        }
        for gap in &f.gaps {
            text.push(' ');
            text.push_str(gap);
        }
    }
    text
}

fn related(rule: &ArchitectureRuleV1, selected: &BTreeSet<&str>) -> bool {
    use ikore_contracts::architecture::FactCitationV1;
    if selected.is_empty() {
        return true;
    }
    match &rule.expression {
        FactCitationV1::NoDependency { from, to, .. } => {
            selected.contains(from.as_str()) || selected.contains(to.as_str())
        }
        FactCitationV1::AllowedDependencies { from, .. } => selected.contains(from.as_str()),
        // The rest constrain the project, including unwanted new locations and declarations
        // *outside* the allowed set.
        FactCitationV1::NoCycle { .. }
        | FactCitationV1::Location { .. }
        | FactCitationV1::DependencyOnlyIn { .. } => true,
    }
}

/// Never split a rule, task or observation in the middle of a line.
fn append_lines(result: &mut String, lines: &str, budget: usize, notice: &str) {
    if lines.len() <= budget {
        result.push_str(lines);
        return;
    }
    let limit = budget.saturating_sub(notice.len());
    let mut remaining = limit;
    for line in lines.split_inclusive('\n') {
        if line.len() > remaining {
            break;
        }
        result.push_str(line);
        remaining -= line.len();
    }
    if notice.len() <= budget {
        result.push_str(notice);
    }
}
pub(super) fn role_context(
    db: &Connection,
    c: &CreationRow,
    role: &str,
    transient: &mut Vec<String>,
) -> Result<String, Error> {
    let Some(mut ctx) = context(db, &c.id)? else {
        return Ok(String::new());
    };
    let mut result = format!("### {}\n{}\n", base_line(&ctx), ctx.summary);
    if ctx.light_only {
        result.push_str(LIGHT);
        result.push('\n');
    }
    if ctx.base == Base::C && role != SEXTANT {
        let g = graph(db, c, &ctx)?;
        let selected = candidates(&g, &c.seed_text, Path::new(""));
        ctx.parts = observations(&g, &selected);
        if g.partial || g.unresolved > 0 {
            ctx.gaps.push("The observed graph is incomplete.".into());
        }
        result.push_str("Use these observations in this turn only. Do not copy the map, raw observations or file inventory into any answer.\n");
    }
    let marks = if role == SEXTANT || role == PRUMO {
        let version = super::latest_version(db, &c.id, "plan")?;
        fits(db, &c.id, version)?
    } else {
        vec![]
    };
    let mut selected = ctx
        .selected_units
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    selected.extend(
        marks
            .iter()
            .flat_map(|f| f.modules.iter().map(|m| m.name.as_str())),
    );
    let touched = marks
        .iter()
        .flat_map(|m| m.touched_rules.iter().map(String::as_str))
        .collect::<BTreeSet<_>>();
    let mut rules = ctx
        .rules
        .iter()
        .filter(|r| role == SEXTANT || touched.contains(r.id.as_str()) || related(r, &selected))
        .collect::<Vec<_>>();
    rules.sort_by_key(|r| !touched.contains(r.id.as_str()));
    let mut lines = String::new();
    for r in rules {
        let statement = compact(
            &r.statement,
            if role == AMBER {
                96
            } else if ctx.light_only {
                160
            } else {
                260
            },
        );
        let note = if r.checker == ikore_contracts::architecture::RuleChecker::Agent {
            " (agent: to check)"
        } else {
            ""
        };
        lines.push_str(&format!("[{}] {statement}{note}\n", r.id));
    }
    // Sextant needs every accepted decision and every mark. Planning roles get
    // only the selected units, global constraints and the rules of actual tasks.
    if role == SEXTANT {
        result.push_str(&lines);
    } else {
        append_lines(
            &mut result,
            &lines,
            if ctx.light_only {
                LIGHT_BYTES / 2
            } else {
                super::PRINCIPLES_TOTAL_BYTES
            },
            "Partial rule list. The host checks all accepted rules.\n",
        );
    }
    if role == SEXTANT || role == PRUMO {
        let marks = format!("{}\n", fit_line(&marks));
        if ctx.light_only && role == PRUMO {
            let available = LIGHT_BYTES.saturating_sub(result.len() + 1024);
            append_lines(
                &mut result,
                &marks,
                available,
                "Partial fit list. See the original tasks.\n",
            );
        } else {
            result.push_str(&marks);
        }
        result.push_str("Cite rule IDs, review every agent rule marked to check and reflect these marks in cost and risk.\n");
    }
    if role == COMPASS {
        result.push_str("Every task declares touchedModules (objects with scope parts or regions and name) and newDependencies (scope, from, to). Each dependency starts in a declared module. Use [] when no new dependencies are needed.\n");
    }
    if role == AMBER {
        result.push_str("For architectural placement include placementOptions. For a developer-requested rule break, include requestedBreaks (ruleId, developerInput quoted verbatim). Both are top-level fields of the Brief, beside technicalDirection and never inside it. At most 4 entries in placementOptions, each with a label of at most 160 characters, a consequence of at most 400 characters and at least one touched module; scope is parts or regions, and every new dependency starts in one of the entry's modules. Entry shape:\n{\"label\":\"...\",\"consequence\":\"...\",\"recommended\":true,\"touchedModules\":[{\"scope\":\"parts\",\"name\":\"api\"}],\"newDependencies\":[{\"scope\":\"parts\",\"from\":\"api\",\"to\":\"store\"}]}\n");
    }
    if role == SEXTANT {
        if ctx.base != Base::A {
            result.push_str(&format!(
                "Set architectureCheck to '{NOT_CHECKED}'. Never claim no architecture conflict.\n"
            ));
        } else {
            result.push_str(
                "Use the bracketed rule id in decisionRef for a conflict with an accepted rule.\n",
            );
        }
    }
    result.push_str(&ctx.gaps.join("\n"));
    result.push('\n');
    if role != SEXTANT {
        let mut detail = String::new();
        for name in ctx
            .parts
            .iter()
            .take(if role == AMBER { 8 } else { MAX_UNIT_LINES })
        {
            detail.push_str(&format!(
                "- {}\n",
                compact(name, if role == AMBER { 100 } else { 800 })
            ));
        }
        if role != AMBER {
            for star in &ctx.stars {
                detail.push_str(&format!("Star {star}\n"));
            }
        }
        let start = result.len();
        let limit = if ctx.light_only {
            LIGHT_BYTES.saturating_sub(start)
        } else {
            super::PRINCIPLES_TOTAL_BYTES
        };
        append_lines(
            &mut result,
            &detail,
            limit,
            "Partial view: more details did not fit.\n",
        );
        if ctx.base == Base::C {
            transient.extend(
                result[start..]
                    .lines()
                    .filter_map(|line| line.strip_prefix("- "))
                    .map(str::to_owned),
            );
        }
    }
    Ok(result)
}

impl PersistenceService {
    pub fn answer_creation_load_offer(
        &self,
        creation_id: &str,
        request_load: bool,
    ) -> Result<(), Error> {
        let db = self.connection()?;
        let changed=db.execute("UPDATE forge_architecture_choices SET answer=?1 WHERE creation_id=?2 AND answer IS NULL",
            params![if request_load{"load"}else{"continue"},creation_id])?;
        if changed != 1 {
            return Err(Error::Validation(
                "The load offer is no longer pending.".into(),
            ));
        }
        // A request opens the existing charge review. It never grants consent by itself.
        Ok(())
    }

    pub(super) fn creation_architecture_view(
        &self,
        db: &Connection,
        c: &CreationRow,
    ) -> Result<Option<ArchitectureViewV1>, Error> {
        let Some(ctx) = context(db, &c.id)? else {
            return Ok(None);
        };
        let choice: Option<(String, Option<String>)> = db
            .query_row(
                "SELECT creation_id,answer FROM forge_architecture_choices WHERE project_id=?1",
                [&c.project_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let plan = super::latest_version(db, &c.id, "plan")?;
        let marks = fits(db, &c.id, plan)?;
        let ruptures = super::rupture::analyses(db, c)?;
        let suggested_expiry = (self.clock.now() + chrono::Duration::weeks(2))
            .date_naive()
            .to_string();
        let stronger_model = if ctx.light_only && !ruptures.is_empty() {
            super::rupture::suggestion(db, c)?
        } else {
            None
        };
        Ok(Some(ArchitectureViewV1 {
            base_line: base_line(&ctx),
            fit_line: fit_line(&marks),
            fits: marks,
            warning: ctx.light_only.then(|| LIGHT.into()),
            offer_load: ctx.base != Base::A
                && choice
                    .as_ref()
                    .is_some_and(|(id, a)| id == &c.id && a.is_none()),
            load_requested: choice.and_then(|(_, v)| v).map(|a| a == "load"),
            context: ctx,
            ruptures,
            stronger_model,
            suggested_expiry,
        }))
    }
}

pub(super) fn record_fits(
    svc: &PersistenceService,
    db: &Connection,
    c: &CreationRow,
    version: u32,
    plan: &FeaturePlanV1,
) -> Result<(), Error> {
    let Some(ctx) = context(db, &c.id)? else {
        return Ok(());
    };
    let g = graph(db, c, &ctx)?;
    let marks = super::fit::fit_tasks(&g, &ctx.rules, &plan.tasks, svc.clock.now());
    db.execute(
        "INSERT INTO forge_creation_fits(creation_id,plan_version,fits_json) VALUES(?1,?2,?3)",
        params![c.id, version, json(&marks)?],
    )?;
    Ok(())
}
pub(super) fn validate_plan(
    db: &Connection,
    c: &CreationRow,
    plan: &FeaturePlanV1,
    raw: &str,
    errors: &mut Vec<super::FailedCheckV1>,
) -> Result<(), Error> {
    if context(db, &c.id)?.is_none() {
        return Ok(());
    }
    let present = super::parse_json_answer::<serde_json::Value>(raw).ok();
    let valid = |s: &str| {
        !s.trim().is_empty()
            && s.trim() == s
            && s.len() <= 256
            && !s.chars().any(char::is_control)
            && !s.split(['/', '\\']).any(|p| p == "..")
    };
    for (i, t) in plan.tasks.iter().enumerate() {
        let explicit = present
            .as_ref()
            .is_some_and(|v| v["tasks"][i]["newDependencies"].is_array());
        if !explicit
            || t.touched_modules.is_empty()
            || t.touched_modules.len() > 64
            || t.new_dependencies.len() > 128
            || t.touched_modules.iter().any(|m| !valid(&m.name))
            || t.new_dependencies.iter().any(|d| {
                !valid(&d.from)
                    || !valid(&d.to)
                    || d.from == d.to
                    || !t
                        .touched_modules
                        .iter()
                        .any(|m| m.name == d.from && m.scope == d.scope)
            })
        {
            errors.push(super::check(&t.id,"Declare 1-64 touchedModules and up to 128 newDependencies. Declare the source module of each new dependency."));
        }
    }
    Ok(())
}

pub(super) fn assessment_checks(
    db: &Connection,
    c: &CreationRow,
    a: &mut super::FeatureAssessmentV1,
    errors: &mut Vec<super::FailedCheckV1>,
) -> Result<Vec<String>, Error> {
    let Some(ctx) = context(db, &c.id)? else {
        return Ok(vec![]);
    };
    if ctx.base != Base::A {
        let s = json(a)?
            .to_ascii_lowercase()
            .split(|ch: char| !ch.is_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if [
            "no architecture conflict",
            "no architectural conflict",
            "no conflict with the architecture",
            "no conflict with architecture",
            "architecture has no conflict",
            "architecture is clear",
            "no conflicts with the architecture",
            "no conflicts with architecture",
            "no conflicts with accepted rules",
            "no conflict with accepted rules",
            "no conflict detected",
            "no conflicts detected",
            "no rule violations",
            "no architectural issues",
            "conflict free architecture",
            "no conflicts found",
        ]
        .iter()
        .any(|phrase| s.contains(phrase))
            || a.architecture_check
                .as_deref()
                .is_some_and(|s| s != NOT_CHECKED)
        {
            errors.push(super::check("architectureBase", NOT_CHECKED));
        }
        a.architecture_check = Some(NOT_CHECKED.into());
    } else {
        let version = super::latest_version(db, &c.id, "plan")?;
        let marks = fits(db, &c.id, version)?;
        a.architecture_check = Some(
            if marks.iter().any(|m| m.mark == FitMarkV1::Breaks) {
                "accepted rule broken"
            } else if !a.conflicts.is_empty() {
                "review conflicts with accepted decisions"
            } else if marks.iter().any(|m| !m.gaps.is_empty()) {
                "partial check of accepted rules"
            } else {
                "compared with accepted rules"
            }
            .into(),
        );
    }
    Ok(if ctx.light_only {
        vec![LIGHT.into()]
    } else {
        vec![]
    })
}

/// The host, not the Brief author, decides whether placement is a question.
pub(super) fn placement(
    svc: &PersistenceService,
    db: &Connection,
    c: &CreationRow,
    b: &mut super::FeatureBriefV1,
    errors: &mut Vec<super::FailedCheckV1>,
    can_ask: bool,
) -> Result<Option<String>, Error> {
    use ikore_contracts::forge::{
        AssumptionCategoryV1, BriefAssumptionV1, PlanTaskKindV1, PlanTaskV1,
    };
    let Some(ctx) = context(db, &c.id)? else {
        return Ok(None);
    };
    for request in &b.requested_breaks {
        if !ctx.rules.iter().any(|r| r.id == request.rule_id)
            || !super::stories::human_input(db, c, &request.developer_input)?
        {
            errors.push(super::check(
                "requestedBreaks",
                "Name a delivered rule and quote the developer's request exactly.",
            ));
        }
    }
    if b.placement_options.is_empty() || !errors.is_empty() {
        return Ok(None);
    }
    if b.placement_options.len() > 4
        || b.placement_options.iter().any(|o| {
            o.touched_modules.is_empty()
                || o.label.trim().is_empty()
                || o.label.len() > 160
                || o.consequence.len() > 400
                || o.new_dependencies.iter().any(|d| {
                    !o.touched_modules
                        .iter()
                        .any(|m| m.scope == d.scope && m.name == d.from)
                })
        })
    {
        errors.push(super::check(
            "placementOptions",
            "Include up to four named options with a module and short user consequence.",
        ));
        return Ok(None);
    }
    let g = graph(db, c, &ctx)?;
    let mut options = Vec::new();
    let mut broken = BTreeSet::new();
    b.placement_options.sort_by_key(|o| !o.recommended);
    for o in &b.placement_options {
        let t = PlanTaskV1 {
            id: "placement".into(),
            story_ids: vec![],
            title: o.label.clone(),
            kind: PlanTaskKindV1::Feature,
            description: String::new(),
            criteria: vec![],
            criterion_links: vec![],
            destination_hint: None,
            depends_on: vec![],
            touched_modules: o.touched_modules.clone(),
            new_dependencies: o.new_dependencies.clone(),
        };
        let fit = super::fit::fit_tasks(&g, &ctx.rules, &[t], svc.clock.now()).remove(0);
        if fit.mark == FitMarkV1::Breaks {
            broken.extend(fit.broken_rules);
        } else {
            options.push((o, fit));
        }
    }
    if options.is_empty() {
        b.decisions.push(format!(
            "No proposed placement fits. Review the break with the developer: {}.",
            broken.into_iter().collect::<Vec<_>>().join(", ")
        ));
    } else if options.len() > 1
        && options
            .iter()
            .map(|(o, _)| o.consequence.trim())
            .collect::<BTreeSet<_>>()
            .len()
            > 1
    {
        let choices=options.iter().enumerate().map(|(i,(o,f))|{
            let names=o.touched_modules.iter().map(|m|format!("{:?}/{}",m.scope,m.name)).collect::<Vec<_>>().join(", ");
            let deps=o.new_dependencies.iter().map(|d|format!("{:?}/{} -> {}",d.scope,d.from,d.to)).collect::<Vec<_>>().join(", ");
            serde_json::json!({"label":format!("{} ({:?}): {} [{}] [{}]",o.label,f.mark,o.consequence,names,deps),"recommended":i==0})
        }).collect::<Vec<_>>();
        let encoded = json(&choices)?;
        let answer=db.query_row(
            "SELECT cp.decision_text,cp.question_json FROM pipeline_checkpoints cp
             WHERE cp.execution_id=?1 AND cp.kind='question' AND cp.agent_id=?2 AND cp.state='answered'
               AND json_extract(cp.question_json,'$.prompt')='Where should this feature live?'
               AND cp.decision_text IS NOT NULL ORDER BY cp.rowid DESC LIMIT 1",params![c.execution_id,AMBER],
             |row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))).optional()?;
        if let Some((label, question)) = answer {
            let previous: serde_json::Value = decode(&question)?;
            let labels = |opts: &[serde_json::Value]| {
                opts.iter()
                    .map(|v| {
                        (
                            v["label"].as_str().unwrap_or_default().to_owned(),
                            v["recommended"].as_bool().unwrap_or(false),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            if previous["options"]
                .as_array()
                .is_some_and(|opts| labels(opts) == labels(&choices))
            {
                if choices.iter().any(|v| v["label"].as_str() == Some(&label)) {
                    b.decisions.push(format!("Developer placement: {label}"));
                } else {
                    b.assumptions.push(BriefAssumptionV1 {
                        id: "architecture-placement".into(),
                        category: AssumptionCategoryV1::Technical,
                        text: format!("Review the proposed placement in {}.", options[0].0.label),
                        reason: format!("No option was selected. Developer answer: {label}"),
                    });
                }
                return Ok(None);
            }
        }
        // `I63`: no fourth blocking question; the rest is an assumption to review.
        if !can_ask {
            let (o, f) = &options[0];
            b.assumptions.push(BriefAssumptionV1 {
                id: "architecture-placement".into(),
                category: AssumptionCategoryV1::Technical,
                text: format!("Place the feature in {}.", o.label),
                reason: format!(
                    "The conversation's three questions are used; review this location. Host fit: {:?}. {}",
                    f.mark, o.consequence
                ),
            });
            return Ok(None);
        }
        if encoded.len() > 4000 {
            errors.push(super::check(
                "placementOptions",
                "Shorten the location choices.",
            ));
            return Ok(None);
        }
        let question =
            serde_json::json!({"prompt":"Where should this feature live?","options":choices});
        return Ok(Some(format!("ASK {}", json(&question)?)));
    } else {
        let (o, f) = &options[0];
        b.assumptions.push(BriefAssumptionV1 {
            id: "architecture-placement".into(),
            category: AssumptionCategoryV1::Technical,
            text: format!("Place the feature in {}.", o.label),
            reason: format!(
                "Host fit: {:?}. {} {}",
                f.mark,
                o.consequence,
                f.touched_rules.join(", ")
            ),
        });
    }
    Ok(None)
}
