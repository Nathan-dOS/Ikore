use super::*;

fn agent(project: &str, label: &str, former: &[&str]) -> NamedAgent {
    NamedAgent {
        project_id: project.into(),
        agent_id: format!("{project}-{}", label.to_lowercase()),
        label: label.into(),
        former: former.iter().map(|name| (*name).into()).collect(),
    }
}

/// Three projects, one of them excluded: `financas` must never be searched.
fn index() -> NameIndex {
    NameIndex {
        projects: vec![
            NamedProject::new("p1", "ikore"),
            NamedProject::new("p2", "cerebro"),
            NamedProject::new("p3", "loja-api"),
        ],
        excluded: vec![NamedProject::new("p9", "financas")],
        pipelines: vec![
            NamedPipeline::new("p1", "implementation", "Implementação"),
            NamedPipeline::new("p3", "implementation", "Implementação"),
        ],
        agents: vec![
            agent("p1", "Ferro", &["Rust Hand"]),
            agent("p2", "Nuvem", &["Cosmic Behavior"]),
            agent("p1", "Coral", &[]),
            agent("p3", "Coral", &[]),
        ],
        branches: vec![NamedBranch::new("p2", "feat/sky-chart")],
        runs: vec![
            NamedRun::new("p1", "exec-31", 31, "Implementação"),
            NamedRun::new("p3", "exec-14", 14, "Implementação"),
        ],
    }
}

fn projects(resolution: &ScopeResolution) -> Vec<&str> {
    resolution.projects.iter().map(String::as_str).collect()
}

#[test]
fn the_attached_run_comes_before_any_name_in_the_question() {
    let attached = [ScopeAttachment {
        project_id: "p3".into(),
        label: "Coral · Implementação #14".into(),
    }];
    let resolved = resolve_scope("Why did Nuvem stop?", &attached, Some("p1"), &index());
    assert_eq!(resolved.layer, ScopeLayer::Attached);
    assert_eq!(projects(&resolved), ["p3"]);
    assert!(resolved.question.is_none());
}

#[test]
fn a_unique_name_takes_the_search_to_its_project() {
    for question in ["did nuvem already run?", "O agente NUVEM já rodou?"] {
        let resolved = resolve_scope(question, &[], Some("p1"), &index());
        assert_eq!(resolved.layer, ScopeLayer::Named, "{question}");
        assert_eq!(projects(&resolved), ["p2"], "{question}");
    }
    let branch = resolve_scope("what changed on feat/sky-chart?", &[], Some("p1"), &index());
    assert_eq!(projects(&branch), ["p2"]);
    let number = resolve_scope("how is #14 going?", &[], Some("p1"), &index());
    assert_eq!(projects(&number), ["p3"]);
    assert_eq!(number.matches[0].label, "Implementação #14");
}

#[test]
fn a_former_name_finds_the_agent_and_says_the_current_one() {
    let resolved = resolve_scope("what did Cosmic Behavior do?", &[], Some("p1"), &index());
    assert_eq!(resolved.layer, ScopeLayer::Named);
    assert_eq!(projects(&resolved), ["p2"]);
    assert_eq!(resolved.matches[0].label, "Nuvem (before: Cosmic Behavior)");
}

#[test]
fn a_name_in_two_projects_becomes_a_question_unless_the_project_is_named() {
    let ambiguous = resolve_scope("what is Coral doing?", &[], Some("p2"), &index());
    assert_eq!(ambiguous.layer, ScopeLayer::Ambiguous);
    assert_eq!(
        ambiguous.question.as_deref(),
        Some("Do you mean Coral in ikore or in loja-api?")
    );
    // The project in the question settles it.
    let settled = resolve_scope(
        "what is Coral doing in loja-api?",
        &[],
        Some("p2"),
        &index(),
    );
    assert_eq!(settled.layer, ScopeLayer::Named);
    assert_eq!(projects(&settled), ["p3"]);
}

#[test]
fn without_a_name_the_current_project_starts_and_a_general_question_reads_them_all() {
    let here = resolve_scope("explain the admission queue", &[], Some("p2"), &index());
    assert_eq!(here.layer, ScopeLayer::CurrentProject);
    assert_eq!(projects(&here), ["p2"]);
    for question in [
        "what is running now?",
        "O que está rodando agora?",
        "what changed since yesterday?",
    ] {
        let all = resolve_scope(question, &[], Some("p2"), &index());
        assert_eq!(all.layer, ScopeLayer::AllProjects, "{question}");
        // The current project first; the excluded one never.
        assert_eq!(projects(&all), ["p2", "p1", "p3"], "{question}");
    }
}

#[test]
fn an_excluded_project_is_never_searched_and_the_resolution_says_so() {
    let resolved = resolve_scope("what ran in financas?", &[], Some("p9"), &index());
    assert!(!projects(&resolved).contains(&"p9"));
    assert_eq!(resolved.excluded, ["financas"]);
    // Part of a word is not the word.
    let other = resolve_scope("explain the coralline reef", &[], None, &index());
    assert_eq!(other.layer, ScopeLayer::CurrentProject);
    assert!(other.matches.is_empty());
}
