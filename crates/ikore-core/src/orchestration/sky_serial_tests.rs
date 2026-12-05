//! Sky state at the serial pulsation engine's approval and cancellation boundaries.

use ikore_contracts::custom_pipeline::{AgentSkyGrantV1, AgentSkyRole};
use ikore_sky::tools::{ExecutionId, dispatch_api_tool_call};
use serde_json::json;

use crate::persistence_service::PersistenceService;
use crate::sky_host::agent_session::stage_unit_key;
use crate::sky_host::app::{PipelineSkyBinding, SkyApp, sky_app};
use crate::sky_host::runtime::IssuedExecutionToken;

use super::{
    CancelPulsationJobsRequest, Fixture, HitlDecision, PersistenceServiceError, PulsationStage,
    PulsationStatus,
};

fn open_stage(
    fixture: &Fixture,
    app: &SkyApp,
    key: &ExecutionId,
) -> (PipelineSkyBinding, IssuedExecutionToken) {
    let grant = AgentSkyGrantV1::template(AgentSkyRole::Integrator);
    let step = app
        .prepare_pipeline_context(
            &fixture.pulse.project_id,
            fixture.workspace.path(),
            key,
            &grant,
            None,
        )
        .unwrap();
    let token = app
        .open_pipeline_step(&step, Some(&fixture.pulse.id))
        .unwrap();
    (step, token)
}

fn prepare_note(app: &SkyApp, step: &PipelineSkyBinding) {
    let result = dispatch_api_tool_call(
        app.transport().tools(),
        &step.transport.context,
        &step.transport.policy,
        "note-1",
        "propose_constellation",
        &json!({
            "op": "ensure",
            "key": "prepare-shipping",
            "path": "components/shipping.md",
            "type": "component",
            "title": "Shipping component"
        }),
    )
    .unwrap();
    assert_eq!(result["status"], "prepared");
}

fn debit_one_stored_query(app: &SkyApp, step: &PipelineSkyBinding) {
    dispatch_api_tool_call(
        app.transport().tools(),
        &step.transport.context,
        &step.transport.policy,
        "search-1",
        "search",
        &json!({"queries":[{"type":"path","path":"src/shipping.rs"}]}),
    )
    .unwrap();
    app.writer().flush();
}

#[test]
fn sky_pulsation_retry_reopens_the_same_step_with_fresh_token_and_state() {
    let fixture = Fixture::new(PulsationStage::Contract);
    let app = sky_app(fixture.service.database_path());
    let key = stage_unit_key(&fixture.job.id, "serial");
    let (step, first) = open_stage(&fixture, &app, &key);
    prepare_note(&app, &step);
    debit_one_stored_query(&app, &step);

    fixture
        .service
        .transition_for_failed_job(
            &fixture.job,
            &PersistenceServiceError::Retryable("Synthetic retry.".to_owned()),
            true,
        )
        .unwrap();
    assert_eq!(fixture.state().status, PulsationStatus::Planning);
    assert_eq!(fixture.count("sky_step_state"), 1);
    assert!(app.transport().tools().states().project_of(&key).is_err());
    let (_, second) = open_stage(&fixture, &app, &key);
    assert_ne!(first.plaintext_token, second.plaintext_token);
    let snapshot = app.transport().tools().states().snapshot(&key).unwrap();
    assert_eq!(snapshot.queries_used, 1);
    assert_eq!(snapshot.proposals.len(), 1);
}

#[test]
fn sky_pulsation_human_approval_publishes_the_paused_proposal() {
    let fixture = Fixture::new(PulsationStage::Contract);
    let app = sky_app(fixture.service.database_path());
    let key = stage_unit_key(&fixture.job.id, "serial");
    let (step, _) = open_stage(&fixture, &app, &key);
    prepare_note(&app, &step);
    let note = fixture
        .workspace
        .path()
        .join("observatory/components/shipping.md");
    fixture
        .accept(&fixture.output("checkpoint_ready", None, "Approved shipping contract."))
        .unwrap();
    assert_eq!(fixture.state().status, PulsationStatus::Checkpoint);
    assert_eq!(fixture.count("sky_step_state"), 1);
    assert!(!note.exists());
    fixture
        .service
        .apply_hitl_decision(fixture.decision(HitlDecision::Approve))
        .unwrap();
    assert!(note.is_file());
    assert_eq!(fixture.count("sky_step_state"), 0);
}

#[test]
fn sky_pulsation_publishes_only_after_auto_advance_passes_acceptance_checks() {
    let fixture = Fixture::new(PulsationStage::Code);
    let app = sky_app(fixture.service.database_path());
    let key = stage_unit_key(&fixture.job.id, "serial");
    let (step, _) = open_stage(&fixture, &app, &key);
    prepare_note(&app, &step);
    let note = fixture
        .workspace
        .path()
        .join("observatory/components/shipping.md");
    let db = fixture.service.connection().unwrap();
    db.execute_batch(
        "CREATE TRIGGER refuse_acceptance BEFORE INSERT ON stage_acceptances
         BEGIN SELECT RAISE(ABORT, 'test acceptance refusal'); END;",
    )
    .unwrap();
    let output = fixture.output("advance", Some("src/new.rs"), "pub fn new() {}\n");
    assert!(fixture.accept(&output).is_err());
    assert!(!note.exists());

    db.execute_batch("DROP TRIGGER refuse_acceptance").unwrap();
    fixture.accept(&output).unwrap();
    assert!(note.is_file());
    assert_eq!(fixture.state().stage, PulsationStage::Test);
    assert_eq!(fixture.count("sky_step_state"), 0);
}

#[test]
fn sky_pulsation_cancel_discards_an_open_steps_proposals() {
    let fixture = Fixture::new(PulsationStage::Contract);
    let app = sky_app(fixture.service.database_path());
    let key = stage_unit_key(&fixture.job.id, "serial");
    let (step, _) = open_stage(&fixture, &app, &key);
    prepare_note(&app, &step);
    fixture
        .service
        .cancel_pulsation_jobs(CancelPulsationJobsRequest {
            pulsation_id: fixture.pulse.id.clone(),
        })
        .unwrap();
    assert_eq!(fixture.state().status, PulsationStatus::Failed);
    assert!(app.transport().tools().states().project_of(&key).is_err());
    assert!(
        !fixture
            .workspace
            .path()
            .join("observatory/components/shipping.md")
            .exists()
    );
    assert_eq!(fixture.count("sky_step_state"), 0);
}

#[test]
fn sky_pulsation_recovers_only_durable_debits_after_a_crash_without_pause() {
    let fixture = Fixture::new(PulsationStage::Contract);
    let key = stage_unit_key(&fixture.job.id, "serial");
    let before = SkyApp::new_with(fixture.service.database_path(), None, false);
    let (step, token) = open_stage(&fixture, &before, &key);
    debit_one_stored_query(&before, &step);
    prepare_note(&before, &step);
    before
        .transport()
        .tools()
        .states()
        .reserve_queries(&key, 1, 6)
        .unwrap();
    assert_eq!(fixture.count("sky_step_state"), 0);
    drop(before);

    let reopened = PersistenceService::initialize(fixture._data.path()).unwrap();
    reopened.recover_interrupted_jobs().unwrap();
    let (resumed, _) = reopened.claim_next_pending_job().unwrap().unwrap();
    assert_eq!(resumed.id, fixture.job.id);
    assert_eq!(stage_unit_key(&resumed.id, "serial"), key);
    let after = SkyApp::new_with(reopened.database_path(), None, false);
    let (_, current) = open_stage(&fixture, &after, &key);
    assert_ne!(token.plaintext_token, current.plaintext_token);
    let recovered = after.transport().tools().states().snapshot(&key).unwrap();
    assert_eq!(recovered.queries_used, 1);
    assert!(recovered.proposals.is_empty());
}

#[test]
fn sky_parallel_units_of_one_role_have_independent_query_balances() {
    let fixture = Fixture::new(PulsationStage::Contract);
    let app = sky_app(fixture.service.database_path());
    let left = stage_unit_key("stage-execution", "unit-left");
    let right = stage_unit_key("stage-execution", "unit-right");
    let (first, _) = open_stage(&fixture, &app, &left);
    let (_, _) = open_stage(&fixture, &app, &right);
    debit_one_stored_query(&app, &first);
    let states = app.transport().tools().states();
    assert_eq!(states.budget(&left, 6).unwrap().used, 1);
    assert_eq!(states.budget(&right, 6).unwrap().used, 0);
}
