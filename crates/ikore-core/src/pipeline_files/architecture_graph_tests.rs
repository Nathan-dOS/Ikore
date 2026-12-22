use std::collections::{BTreeMap, BTreeSet};

use ikore_contracts::architecture::{FactCitationV1, GraphScope, NOT_MEASURED, RuleBand};

use super::{FileNode, PartNode, ProjectGraph, name_matches};

fn file(part: &str, region: &str, measured: bool) -> FileNode {
    FileNode {
        part: part.to_owned(),
        region: region.to_owned(),
        measured,
    }
}

fn part(name: &str, dir: &str, dependencies: &[&str]) -> PartNode {
    PartNode {
        name: name.to_owned(),
        dir: dir.to_owned(),
        manifest: Some(format!("{dir}/Cargo.toml")),
        dependencies: dependencies.iter().map(|name| (*name).to_owned()).collect(),
    }
}

/// `api` imports `core`, `core` imports nothing, `db` imports `core`, and `web` is Python.
fn graph() -> ProjectGraph {
    let mut files = BTreeMap::new();
    for index in 0..6 {
        files.insert(
            format!("api/src/route{index}.rs"),
            file("api", "api/src", true),
        );
    }
    files.insert("core/src/lib.rs".into(), file("core", "core/src", true));
    files.insert("core/src/model.rs".into(), file("core", "core/src", true));
    files.insert("db/src/lib.rs".into(), file("db", "db/src", true));
    files.insert("web/app.py".into(), file("web", "web", false));
    let mut edges = BTreeSet::new();
    for index in 0..6 {
        edges.insert((
            format!("api/src/route{index}.rs"),
            "core/src/model.rs".to_owned(),
        ));
    }
    edges.insert(("db/src/lib.rs".into(), "core/src/lib.rs".into()));
    ProjectGraph {
        head: "abc".into(),
        files,
        edges,
        parts: vec![
            part("api", "api", &["axum", "serde"]),
            part("core", "core", &["serde"]),
            part("db", "db", &["rusqlite"]),
            PartNode {
                name: "web".into(),
                dir: "web".into(),
                manifest: None,
                dependencies: Vec::new(),
            },
        ],
        regions: ["api/src", "core/src", "db/src", "web"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        unresolved: 0,
        partial: false,
        unindexed_locations: BTreeSet::new(),
        stale_measured_files: BTreeSet::new(),
    }
}

#[test]
fn a_dependency_rule_is_counted_by_source_file() {
    let graph = graph();
    let count = graph
        .evaluate(&FactCitationV1::NoDependency {
            scope: GraphScope::Parts,
            from: "api".into(),
            to: "db".into(),
        })
        .unwrap();
    assert_eq!(count.cases, 6);
    assert!(count.exceptions.is_empty());
    assert_eq!(RuleBand::classify(count.cases, 0), RuleBand::Rule);
    // The opposite claim has every file as an exception.
    let wrong = graph
        .evaluate(&FactCitationV1::NoDependency {
            scope: GraphScope::Parts,
            from: "api".into(),
            to: "core".into(),
        })
        .unwrap();
    assert_eq!(wrong.exceptions.len(), 6);
    // `web` has no graph: a claim that leaves it out could miss an import into it.
    assert!(
        graph
            .evaluate(&FactCitationV1::AllowedDependencies {
                scope: GraphScope::Parts,
                from: "core".into(),
                allowed: Vec::new(),
            })
            .unwrap_err()
            .contains("`web`")
    );
    let allowed = graph
        .evaluate(&FactCitationV1::AllowedDependencies {
            scope: GraphScope::Parts,
            from: "core".into(),
            allowed: vec!["web".into()],
        })
        .unwrap();
    assert_eq!((allowed.cases, allowed.exceptions.len()), (2, 0));
    // The same about a unit without a graph as the target.
    assert!(
        graph
            .evaluate(&FactCitationV1::NoDependency {
                scope: GraphScope::Parts,
                from: "api".into(),
                to: "web".into(),
            })
            .is_err()
    );
}

#[test]
fn a_part_without_a_graph_is_not_measured_never_guessed() {
    let graph = graph();
    let error = graph
        .evaluate(&FactCitationV1::NoDependency {
            scope: GraphScope::Parts,
            from: "web".into(),
            to: "db".into(),
        })
        .unwrap_err();
    assert!(error.contains(NOT_MEASURED), "{error}");
    let facts = graph.facts(std::path::Path::new("."));
    let web = facts
        .unmeasured
        .iter()
        .find(|unmeasured| unmeasured.part == "web")
        .unwrap();
    assert_eq!(web.reason, NOT_MEASURED);
    // An unknown unit is refused, not counted as zero.
    assert!(
        graph
            .evaluate(&FactCitationV1::NoDependency {
                scope: GraphScope::Parts,
                from: "api".into(),
                to: "payments".into(),
            })
            .is_err()
    );
}

#[test]
fn cycles_edges_and_manifests_are_counted() {
    let mut graph = graph();
    let none = graph
        .evaluate(&FactCitationV1::NoCycle {
            scope: GraphScope::Parts,
        })
        .unwrap();
    assert_eq!((none.cases, none.exceptions.len()), (3, 0));
    graph
        .edges
        .insert(("core/src/lib.rs".into(), "db/src/lib.rs".into()));
    let cycle = graph
        .evaluate(&FactCitationV1::NoCycle {
            scope: GraphScope::Parts,
        })
        .unwrap();
    assert_eq!(
        cycle.exceptions.into_iter().collect::<Vec<_>>(),
        ["core", "db"]
    );
    let facts = graph.facts(std::path::Path::new("."));
    assert_eq!(
        facts.part_cycles,
        vec![vec!["core".to_owned(), "db".to_owned()]]
    );
    let api_core = facts
        .part_edges
        .iter()
        .find(|edge| edge.from == "api" && edge.to == "core")
        .unwrap();
    assert_eq!(api_core.files, 6);
    let only = graph
        .evaluate(&FactCitationV1::DependencyOnlyIn {
            dependency: "rusqlite".into(),
            parts: vec!["db".into()],
        })
        .unwrap();
    assert_eq!((only.cases, only.exceptions.len()), (3, 0));
    let serde = graph
        .evaluate(&FactCitationV1::DependencyOnlyIn {
            dependency: "serde".into(),
            parts: vec!["core".into()],
        })
        .unwrap();
    assert_eq!(serde.exceptions.into_iter().collect::<Vec<_>>(), ["api"]);
}

#[test]
fn location_counts_files_by_name_pattern() {
    let graph = graph();
    let count = graph
        .evaluate(&FactCitationV1::Location {
            pattern: "route*.rs".into(),
            within: vec!["api/src".into()],
        })
        .unwrap();
    assert_eq!((count.cases, count.exceptions.len()), (6, 0));
    assert!(name_matches("a/b/lib.rs", "lib.rs"));
    assert!(!name_matches("a/b/lib.rs", "*.ts"));
    assert!(
        graph
            .evaluate(&FactCitationV1::Location {
                pattern: "src/*.rs".into(),
                within: Vec::new(),
            })
            .is_err()
    );
}

#[test]
fn include_touched_root_file_does_not_poison_allowed_dependencies() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("README.md"), "# Root\n").unwrap();
    std::fs::write(dir.path().join("root_auth.txt"), "auth\n").unwrap();
    let mut g = graph();
    g.files.retain(|_, f| f.part != "web");
    g.parts.retain(|p| p.name != "web");
    g.regions.remove("web");
    let touched = BTreeSet::from([
        "README.md".to_owned(),
        "root_auth.txt".to_owned(),
        "../outside.txt".to_owned(),
    ]);
    g.include_touched(dir.path(), &touched, &BTreeMap::new());
    let allowed = g
        .evaluate(&FactCitationV1::AllowedDependencies {
            scope: GraphScope::Parts,
            from: "api".into(),
            allowed: vec!["core".into()],
        })
        .expect("root-level touched files must not poison AllowedDependencies");
    assert_eq!(allowed.cases, 6);
    assert!(allowed.exceptions.is_empty());
    let loc = g
        .evaluate(&FactCitationV1::Location {
            pattern: "*auth.txt".into(),
            within: vec!["api".into()],
        })
        .unwrap();
    assert_eq!(loc.exceptions, BTreeSet::from(["root_auth.txt".to_owned()]));
}

#[path = "architecture_graph_root_tests.rs"]
mod root_tests;
