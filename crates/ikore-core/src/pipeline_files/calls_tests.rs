#![allow(
    clippy::unwrap_used,
    reason = "Call tests assert the exact line format and validation codes."
)]

use super::*;

#[test]
fn a_call_is_the_last_line_of_the_answer_and_names_a_pipeline() {
    let call = split_call(
        "I need the helper.\nCALL {\"pipeline\": \"helper\", \"message\": {\"question\": \"why?\"}}",
    )
    .unwrap();
    assert_eq!(call.pipeline, "helper");
    assert_eq!(call.message["question"], "why?");
    // Not the last line, not a call; unknown keys are not a call either.
    assert!(split_call("CALL {\"pipeline\": \"helper\"}\nAnd then I went on.").is_none());
    assert!(split_call("CALL {\"pipeline\": \"helper\", \"to\": \"x\"}").is_none());
    assert!(split_call("CALL not json").is_none());
}

fn parse(yaml: &str) -> PipelineFileV1 {
    serde_yaml::from_str(yaml).unwrap()
}

fn caller(backend: &str, callee: &str) -> String {
    format!(
        "schemaVersion: 1\nname: Asker\nagents:\n  - id: asker\n    instructions: Ask.\n    agent: {{transport: cli, backend: {backend}, model: some-model}}\n    calls: [{{pipeline: {callee}}}]\ninput: {{delivery: [asker], trigger: {{kind: manual}}}}\n"
    )
}

#[test]
fn only_a_cli_that_resumes_its_session_may_call_and_wait() {
    let codes = |yaml: &str| -> Vec<String> {
        crate::pipeline_files::graph::validate_graph(&parse(yaml))
            .into_iter()
            .map(|violation| violation.code)
            .collect()
    };
    assert!(
        codes(&caller("codex", "helper")).contains(&"pipeline_file.call_needs_resume".to_owned())
    );
    assert!(codes(&caller("opencode", "helper")).is_empty());
}

#[test]
fn pipelines_that_would_start_one_another_in_a_cycle_are_refused() {
    use crate::pipeline_files::registry::{
        SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    let service = PersistenceService::initialize(dir.path()).unwrap();
    let project = service
        .create_project(crate::persistence_service::CreateProjectRequest {
            workspace_path: root.to_string_lossy().into_owned(),
            name: None,
        })
        .unwrap()
        .project
        .id;
    let save = |id: &str, yaml: String| {
        service
            .save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: project.clone(),
                pipeline_id: id.into(),
                yaml,
                expected_sha256: None,
            })
            .unwrap()
    };
    assert!(matches!(
        save("first", caller("opencode", "second")),
        SavePipelineDefinitionOutcome::Saved { .. }
    ));
    // `second` calls `first`, which calls `second`: a cycle.
    match save("second", caller("opencode", "first")) {
        SavePipelineDefinitionOutcome::Invalid { problems } => {
            assert_eq!(problems[0].code, "pipeline_file.pipeline_cycle");
            assert!(
                problems[0]
                    .message
                    .contains("`second` -> `first` -> `second`"),
                "{problems:?}"
            );
        }
        other => panic!("{other:?}"),
    }
    // A listener of a pipeline that never reaches it back is fine.
    let listener = "schemaVersion: 1\nname: Third\nagents:\n  - {id: writer, instructions: Write., agent: {transport: cli, backend: codex, model: m}}\ninput: {delivery: [writer], trigger: {kind: pipelines, sources: [first]}}\n";
    assert!(matches!(
        save("third", listener.to_owned()),
        SavePipelineDefinitionOutcome::Saved { .. }
    ));
}

#[test]
fn every_round_of_an_agent_spends_from_one_sky_balance() {
    // The key names the execution and the agent; no run, round or session is part of it.
    let key = crate::persistence_service::pipeline_engine::agent_sky_key("execution-1", "coder");
    assert_eq!(key.0, "pipeline-agent:execution-1:coder");
    assert_ne!(
        key,
        crate::persistence_service::pipeline_engine::agent_sky_key("execution-2", "coder")
    );
}

#[test]
fn a_second_round_cannot_spend_what_the_first_round_used() {
    use ikore_sky::tools::ToolErrorCode;
    use ikore_sky::tools::state::{StepRegistration, StepStateStore};
    let store = StepStateStore::default();
    let key = crate::persistence_service::pipeline_engine::agent_sky_key("execution-1", "coder");
    // Round 1 opens the step with the Intake's 3 queries and spends them.
    store
        .open_step(StepRegistration::own_project(key.clone(), "project", 3, 0))
        .unwrap();
    store.reserve_queries(&key, 3, 3).unwrap();
    // Round 2 of the same agent opens the same step: the balance is what is left (`N226`).
    let round_two =
        crate::persistence_service::pipeline_engine::agent_sky_key("execution-1", "coder");
    store
        .open_step(StepRegistration::own_project(
            round_two.clone(),
            "project",
            3,
            0,
        ))
        .unwrap();
    assert_eq!(store.remaining_queries(&round_two).unwrap(), 0);
    let refused = store.reserve_queries(&round_two, 1, 3).unwrap_err();
    assert_eq!(
        refused,
        ikore_sky::tools::ToolErrorEnvelope::of(ToolErrorCode::BudgetExhausted)
    );
}
