//! Deterministic fit of the proposed plan, evaluated before any model reviews it.
//! The virtual vertices represent proposed imports, never files observed on disk.
use crate::persistence_service::architecture_graph::{
    FileNode, PartNode, ProjectGraph, name_matches,
};
use crate::persistence_service::architecture_rules::check_rules;
use chrono::{DateTime, Utc};
use ikore_contracts::architecture::{
    ArchitectureRuleV1, DeclaredDependencyV1, FactCitationV1, FitUnitV1, GraphScope, RuleChecker,
};
use ikore_contracts::forge::{FitMarkV1, PlanTaskV1, TaskFitV1};
use std::collections::{BTreeMap, BTreeSet};

fn unit(file: &FileNode, scope: GraphScope) -> &str {
    match scope {
        GraphScope::Parts => &file.part,
        GraphScope::Regions => &file.region,
    }
}

fn known(graph: &ProjectGraph, u: &FitUnitV1) -> bool {
    match u.scope {
        GraphScope::Parts => graph.parts.iter().any(|p| p.name == u.name),
        GraphScope::Regions => graph.regions.contains(&u.name),
    }
}

fn impacts(rule: &ArchitectureRuleV1, t: &PlanTaskV1) -> bool {
    let touches = |scope: GraphScope, unit: &str| {
        t.touched_modules
            .iter()
            .any(|m| m.scope == scope && m.name == unit)
    };
    match &rule.expression {
        FactCitationV1::NoDependency { scope, from, to } => {
            touches(*scope, from) || touches(*scope, to)
        }
        FactCitationV1::AllowedDependencies { scope, from, .. } => touches(*scope, from),
        FactCitationV1::NoCycle { scope } => t.touched_modules.iter().any(|m| m.scope == *scope),
        FactCitationV1::Location { pattern, .. } => t
            .destination_hint
            .as_deref()
            .is_none_or(|path| name_matches(path, pattern)),
        FactCitationV1::DependencyOnlyIn { dependency, parts } => {
            parts.iter().any(|p| touches(GraphScope::Parts, p))
                || t.new_dependencies.iter().any(|d| {
                    d.to.replace('-', "_")
                        .eq_ignore_ascii_case(&dependency.replace('-', "_"))
                })
        }
    }
}

fn known_edge(graph: &ProjectGraph, d: &DeclaredDependencyV1) -> bool {
    graph.edges.iter().any(|(from, to)| {
        graph
            .files
            .get(from)
            .is_some_and(|f| unit(f, d.scope) == d.from)
            && graph
                .files
                .get(to)
                .is_some_and(|f| unit(f, d.scope) == d.to)
    })
}

fn ensure_unit(g: &mut ProjectGraph, scope: GraphScope, name: &str) {
    match scope {
        GraphScope::Parts if !g.parts.iter().any(|p| p.name == name) => {
            g.parts.push(PartNode {
                name: name.into(),
                dir: name.into(),
                manifest: None,
                dependencies: vec![],
            });
        }
        GraphScope::Regions => {
            g.regions.insert(name.into());
        }
        _ => {}
    }
}

// Separate projected graphs keep an import between Regions from inventing a crate edge.
// Evaluate the existing 3G predicates over all proposals at once so two tasks cannot hide a cycle.
fn projected(
    g: &ProjectGraph,
    tasks: &[PlanTaskV1],
    scope: GraphScope,
) -> (ProjectGraph, BTreeMap<String, String>) {
    let mut graph = g.clone();
    let mut owners = BTreeMap::new();
    for (i, t) in tasks.iter().enumerate() {
        for (j, d) in t
            .new_dependencies
            .iter()
            .enumerate()
            .filter(|(_, d)| d.scope == scope)
        {
            ensure_unit(&mut graph, scope, &d.from);
            ensure_unit(&mut graph, scope, &d.to);
            let src = format!("\0proposal/{i}/{j}");
            let dst = format!("\0target/{i}/{j}");
            let file = |unit: &str| FileNode {
                part: unit.into(),
                region: unit.into(),
                measured: true,
            };
            graph.files.insert(src.clone(), file(&d.from));
            graph.files.insert(dst.clone(), file(&d.to));
            graph.edges.insert((src.clone(), dst));
            owners.insert(src, t.id.clone());
            if scope == GraphScope::Parts
                && let Some(p) = graph.parts.iter_mut().find(|p| p.name == d.from)
            {
                p.manifest
                    .get_or_insert_with(|| format!("\0manifest/{}", d.from));
                p.dependencies.push(d.to.clone());
            }
        }
        if let Some(path) = &t.destination_hint
            && let Some(m) = t.touched_modules.first()
        {
            graph.files.entry(path.clone()).or_insert_with(|| FileNode {
                part: m.name.clone(),
                region: m.name.clone(),
                measured: false,
            });
        }
    }
    (graph, owners)
}

pub(crate) fn fit_tasks(
    graph: &ProjectGraph,
    rules: &[ArchitectureRuleV1],
    tasks: &[PlanTaskV1],
    now: DateTime<Utc>,
) -> Vec<TaskFitV1> {
    let mut fits: Vec<_> = tasks
        .iter()
        .map(|t| {
            let extends = t.touched_modules.iter().any(|m| !known(graph, m))
                || t.new_dependencies.iter().any(|d| !known_edge(graph, d));
            let relevant = rules.iter().filter(|rule| impacts(rule, t));
            let mut gaps = vec![];
            if graph.partial || graph.unresolved > 0 {
                gaps.push("Import graph incomplete.".to_owned());
            }
            if t.touched_modules.is_empty() {
                gaps.push("No module was declared.".to_owned());
            }
            TaskFitV1 {
                task_id: t.id.clone(),
                mark: if extends {
                    FitMarkV1::Extends
                } else {
                    FitMarkV1::Fits
                },
                modules: t.touched_modules.clone(),
                dependencies: t.new_dependencies.clone(),
                touched_rules: relevant.clone().map(|r| r.id.clone()).collect(),
                broken_rules: vec![],
                to_check: relevant
                    .filter(|r| r.checker == RuleChecker::Agent)
                    .map(|r| r.id.clone())
                    .collect(),
                gaps,
                comparison: if rules.is_empty() {
                    "compared with observed patterns, not rules"
                } else {
                    "compared with accepted rules"
                }
                .into(),
            }
        })
        .collect();
    for scope in [GraphScope::Parts, GraphScope::Regions] {
        let applicable = rules
            .iter()
            .filter(|r| match &r.expression {
                FactCitationV1::NoDependency { scope: s, .. }
                | FactCitationV1::AllowedDependencies { scope: s, .. }
                | FactCitationV1::NoCycle { scope: s } => scope == *s,
                _ => scope == GraphScope::Parts,
            })
            .cloned()
            .collect::<Vec<_>>();
        if applicable.is_empty() {
            continue;
        }
        let (mut candidate, owners) = projected(graph, tasks, scope);
        // Exceptions attach to concrete paths. A proposal receives a path exemption only
        // when its own explicit destination is exactly that path and the exception is current.
        let active: Vec<_> = applicable
            .into_iter()
            .map(|mut rule| {
                for (subject, task) in &owners {
                    if let Some(path) = tasks
                        .iter()
                        .find(|t| t.id == *task)
                        .and_then(|t| t.destination_hint.as_ref())
                    {
                        let copies: Vec<_> = rule
                            .exceptions
                            .iter()
                            .filter(|e| e.path == *path)
                            .cloned()
                            .map(|mut e| {
                                e.path = subject.clone();
                                e
                            })
                            .collect();
                        rule.exceptions.extend(copies);
                    }
                }
                rule
            })
            .collect();
        // Evaluate declared module relationships independently from coverage gaps in
        // other languages. No inferred edges are added to the measured graph.
        let names: BTreeSet<_> = candidate
            .files
            .values()
            .map(|f| unit(f, scope).to_owned())
            .collect();
        for name in names {
            candidate.files.insert(
                format!("\0unit/{name}"),
                FileNode {
                    part: name.clone(),
                    region: name,
                    measured: true,
                },
            );
        }
        let cycles = if active
            .iter()
            .any(|r| matches!(r.expression, FactCitationV1::NoCycle { .. }))
        {
            candidate.cycles(scope)
        } else {
            vec![]
        };
        for check in check_rules(&active, &candidate, now) {
            for (fit, t) in fits.iter_mut().zip(tasks) {
                if !fit.touched_rules.contains(&check.rule.id) {
                    continue;
                }
                if let Some(reason) = &check.uncounted {
                    fit.gaps.push(format!("{}: {reason}", check.rule.id));
                    continue;
                }
                let broken = check
                    .violations
                    .iter()
                    .any(|s| match &check.rule.expression {
                        FactCitationV1::Location { .. } => t.destination_hint.as_ref() == Some(s),
                        FactCitationV1::NoCycle { .. } => t.new_dependencies.iter().any(|d| {
                            d.scope == scope
                                && d.from == *s
                                && cycles
                                    .iter()
                                    .any(|cc| cc.contains(&d.from) && cc.contains(&d.to))
                        }),
                        FactCitationV1::DependencyOnlyIn { dependency, .. } => {
                            t.new_dependencies.iter().any(|d| {
                                d.scope == scope
                                    && d.from == *s
                                    && d.to
                                        .replace('-', "_")
                                        .eq_ignore_ascii_case(&dependency.replace('-', "_"))
                            })
                        }
                        _ => owners.get(s) == Some(&t.id),
                    });
                if broken {
                    fit.mark = FitMarkV1::Breaks;
                    fit.broken_rules.push(check.rule.id.clone());
                }
            }
        }
    }
    fits
}
