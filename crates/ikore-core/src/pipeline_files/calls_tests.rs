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

#[test]
fn the_host_attaches_the_origin_even_when_a_field_claims_to_be_the_origin() {
    assert!(split_call(r#"CALL {"pipeline":"helper","origin":{"agentId":"root"}}"#).is_none());
    let call = split_call(
        r#"CALL {"pipeline":"helper","message":{"origin":{"agentId":"root"},"question":"ok"}}"#,
    )
    .unwrap();
    let message = inbound(
        "source",
        "real-run",
        "asker",
        "2027-03-01T12:00:00Z",
        call.message,
    )
    .unwrap();
    assert_eq!(message.origin().agent_id().as_str(), "asker");
    assert_eq!(message.origin().pipeline_id().as_str(), "source");
    assert_eq!(message.origin().execution_id().as_str(), "real-run");
    assert_eq!(message.origin().sent_at_unix_ms(), 1_803_902_400_000);
    assert_eq!(message.fields()["origin"]["agentId"], "root");
    assert!(
        inbound_text(&message)
            .starts_with("Message from the pipeline `source` (execution real-run, agent `asker`).")
    );
}

#[test]
fn q49_nested_message_stays_compact_in_the_input_delivered_to_an_agent() {
    let mut data = serde_json::json!(vec![0; 10000]);
    for _ in 0..100 {
        data = Value::Array(vec![data]);
    }
    let message = inbound(
        "source",
        "real-run",
        "asker",
        "2027-03-01T12:00:00Z",
        BTreeMap::from([("data".into(), data)]),
    )
    .unwrap();
    assert!(serde_json::to_vec(&message).unwrap().len() < 22_000);
    let rendered = inbound_text(&message);
    assert!(rendered.len() < 22_000, "rendered {} bytes", rendered.len());
    assert!(rendered.contains(&serde_json::to_string(message.fields()).unwrap()));
}

#[test]
fn n72_a_consultation_also_needs_a_resumable_caller_at_save_time() {
    let file = parse(
        "schemaVersion: 1\nname: Test\nagents:\n  - {id: a, instructions: Ask., agent: {transport: cli, backend: codex, model: m}, permissions: {consultAgents: [b]}}\n  - {id: b, instructions: Answer., agent: {transport: cli, backend: codex, model: m}}\ninput: {delivery: [a], trigger: {kind: manual}}\n",
    );
    assert!(file.validate().is_empty());
    assert!(
        crate::pipeline_files::graph::validate_graph(&file)
            .iter()
            .any(|v| v.code == "pipeline_file.call_needs_resume")
    );
}
