//! What the host checks, the agent is told: a refusal names what is wrong inside the answered
//! block, and each agent knows the limit or form its own field is judged against. The first
//! real series lost both automatic rounds to these.

use super::*;

fn started() -> Project {
    let project = project();
    project
        .service
        .start_feature_creation(
            &project.id,
            CreationSeed::Text {
                text: "Receipts.".into(),
            },
        )
        .unwrap();
    project
}

fn context(project: &Project, claim: &NodeClaim) -> String {
    project
        .service
        .create_feature_context(claim)
        .unwrap()
        .expect("the agent's context")
}

fn model() -> crate::persistence_service::pipeline_defaults::DefaultAgentChoice {
    crate::persistence_service::pipeline_defaults::DefaultAgentChoice {
        backend: "claude".into(),
        model: "haiku".into(),
    }
}

fn instructions(agent: usize) -> String {
    create_feature_definition(&CreationModels {
        amber: model(),
        compass: model(),
        prumo: model(),
        sextant: model(),
    })
    .agents[agent]
        .instructions
        .clone()
}

#[test]
fn a_fenced_answer_that_breaks_the_contract_is_told_what_broke() {
    let project = started();
    let amber = project.claim(AMBER);
    let raw = format!(
        "Here is the Brief.\n{}",
        brief(&project.billing).replace("\"sources\":[]", "\"sources\":[],\"extraField\":1")
    );

    let back = project.answer(&amber, &raw);

    let error = rejected(&back)
        .build_error
        .clone()
        .expect("the contract error");
    assert!(error.contains("unknown field `extraField`"), "{error}");
}

#[test]
fn amber_is_told_where_the_placement_fields_go() {
    let project = started();
    let text = context(&project, &project.claim(AMBER));
    assert!(text.contains("top-level fields of the Brief"), "{text}");
}

#[test]
fn compass_is_told_the_batch_limit_and_what_a_destination_is() {
    let project = started();
    let amber = project.claim(AMBER);
    let accepted = project.answer(&amber, &brief(&project.billing));
    assert!(answered(&accepted));

    let text = context(&project, &project.claim(COMPASS));

    assert!(text.contains("one batch of 8000 characters"), "{text}");
    let rules = instructions(1);
    assert!(
        rules.contains("relative path of a file") && rules.contains("never a directory"),
        "{rules}"
    );
}

#[test]
fn prumo_is_told_that_local_task_criteria_are_not_targets() {
    let rules = instructions(2);
    assert!(
        rules.contains("local criteria inside a task") && rules.contains("are not targets"),
        "{rules}"
    );
}

#[test]
fn amber_is_shown_the_shape_and_limits_of_a_placement_option() {
    let project = started();
    let text = context(&project, &project.claim(AMBER));
    let example = text
        .lines()
        .find(|line| line.starts_with("{\"label\""))
        .unwrap_or_else(|| panic!("no example entry: {text}"));

    let option: ikore_contracts::forge::PlacementOptionV1 =
        serde_json::from_str(example).expect("the example follows the contract");

    assert_eq!(option.touched_modules.len(), 1);
    assert_eq!(option.new_dependencies.len(), 1);
    for limit in ["At most 4 entries", "160 characters", "400 characters"] {
        assert!(text.contains(limit), "`{limit}` missing: {text}");
    }
}
