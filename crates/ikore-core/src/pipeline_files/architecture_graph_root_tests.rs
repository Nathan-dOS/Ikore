//! A workspace keeps a README, scripts and tooling outside every package. They have no import
//! graph, and they were enough to make every "only depends on" rule uncountable.

use ikore_contracts::architecture::{FactCitationV1, GraphScope};

use super::{PartNode, file, graph};

#[test]
fn files_outside_every_package_do_not_hide_a_dependency_rule() {
    let mut graph = graph();
    graph.files.retain(|_, file| file.part != "web");
    graph.parts.retain(|part| part.name != "web");
    graph.regions.remove("web");
    graph
        .files
        .insert("README.md".to_owned(), file(".", ".", false));
    graph
        .files
        .insert("scripts/bake.py".to_owned(), file(".", "scripts", false));
    graph.regions.insert("scripts".to_owned());
    graph.parts.push(PartNode {
        name: ".".to_owned(),
        dir: String::new(),
        manifest: None,
        dependencies: Vec::new(),
    });

    for (scope, from) in [
        (GraphScope::Parts, "core"),
        (GraphScope::Regions, "core/src"),
    ] {
        let count = graph
            .evaluate(&FactCitationV1::AllowedDependencies {
                scope,
                from: from.to_owned(),
                allowed: Vec::new(),
            })
            .unwrap();
        assert_eq!((count.cases, count.exceptions.len()), (2, 0), "{scope:?}");
    }
}
