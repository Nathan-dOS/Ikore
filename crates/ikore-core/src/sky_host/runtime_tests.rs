//! Normal regressions of the execution registry (`E2`, `E3`, `FD2`, `4-Q53`–`4-Q56`).

use std::collections::BTreeSet;
use std::sync::{Arc, Barrier, Mutex};

use ikore_sky::coordinates::{
    CoordinateError, CoordinateErrorCode, CoordinatesEventSink, StarState,
    default_coordinates_config, record_fp_validation_attempt,
};
use ikore_sky::observatory::{ConstellationId, StarId, StarKind};
use ikore_sky::tools::{
    ExecutionId, ProposeStarItem, StepRegistration, TokenRevocationEvent, ToolErrorCode,
};

use super::runtime::ExecutionRegistry;

fn step(id: &str, project: &str, limit: u32) -> StepRegistration {
    StepRegistration {
        execution_id: ExecutionId(id.to_owned()),
        project_id: project.to_owned(),
        readable_projects: BTreeSet::new(),
        query_limit: limit,
        proposal_limit: 2,
        pulse_id: None,
    }
}

fn decision(key: &str) -> ProposeStarItem {
    ProposeStarItem::Upsert {
        key: key.to_owned(),
        constellation: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0D".to_owned()),
        heading: "Decision".to_owned(),
        kind: StarKind::Decision,
        text: "Billing uses integer cents.".to_owned(),
        coordinates: None,
        also: Vec::new(),
        lines: Vec::new(),
        id: None,
        base: None,
    }
}

#[derive(Default)]
struct Sink(Vec<String>);

impl CoordinatesEventSink for Sink {
    fn emit_user_alert(&mut self, _: &str) {}

    fn emit_star_quarantined(&mut self, _: &StarId, execution_id: &str) {
        self.0.push(execution_id.to_owned());
    }
}

#[test]
fn tokens_are_random_hex_and_only_their_hash_identifies_the_step() {
    let mut registry = ExecutionRegistry::new();
    let first = registry
        .issue_step_token(step("exec-hex", "proj-1", 3), "main")
        .expect("issue");
    assert_eq!(first.plaintext_token.len(), 64);
    assert!(first.plaintext_token.bytes().all(|b| b.is_ascii_hexdigit()));
    let other = registry
        .issue_step_token(step("exec-hex-2", "proj-1", 3), "main")
        .expect("issue");
    assert_ne!(first.plaintext_token, other.plaintext_token);
    assert_eq!(
        registry.authenticate(&first.plaintext_token).expect("auth"),
        ExecutionId("exec-hex".to_owned())
    );
    let unknown = registry
        .authenticate(&"0".repeat(64))
        .expect_err("an unknown token is refused");
    assert_eq!(unknown.error.code, ToolErrorCode::InvalidExecution);
    assert!(
        !format!("{registry:?}").contains(&first.plaintext_token),
        "the registry never keeps the token itself"
    );
}

#[test]
fn a_step_id_bound_to_one_project_cannot_be_reopened_for_another() {
    let mut registry = ExecutionRegistry::new();
    registry
        .issue_step_token(step("exec-p", "proj-1", 3), "main")
        .expect("issue");
    let refused = registry
        .issue_step_token(step("exec-p", "proj-2", 3), "main")
        .expect_err("same step id, other project");
    assert_eq!(refused.error.code, ToolErrorCode::InvalidExecution);
}

#[test]
fn concurrent_debits_share_one_balance_and_only_one_fits() {
    let mut registry = ExecutionRegistry::new();
    let token = registry
        .issue_step_token(step("exec-race", "proj-1", 1), "main")
        .expect("issue")
        .plaintext_token;
    let registry = Arc::new(Mutex::new(registry));
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|index| {
            let registry = Arc::clone(&registry);
            let barrier = Arc::clone(&barrier);
            let token = token.clone();
            std::thread::spawn(move || {
                barrier.wait();
                registry.lock().expect("registry").debit_search_query(
                    &ExecutionId("exec-race".to_owned()),
                    &token,
                    1,
                    &format!("call-{index}"),
                    "{}",
                )
            })
        })
        .collect();
    let results: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread"))
        .collect();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .filter_map(|result| result.as_ref().err())
            .all(|error| error.error.code == ToolErrorCode::BudgetExhausted)
    );
    let registry = registry.lock().expect("registry");
    assert_eq!(
        registry
            .remaining_budget(&ExecutionId("exec-race".to_owned()))
            .expect("budget"),
        0
    );
}

#[test]
fn the_same_tool_call_states_replay_and_mismatching_arguments_are_refused() {
    let mut registry = ExecutionRegistry::new();
    let exec = ExecutionId("exec-replay".to_owned());
    let token = registry
        .issue_step_token(step("exec-replay", "proj-1", 5), "main")
        .expect("issue")
        .plaintext_token;
    assert_eq!(
        registry
            .debit_search_query(&exec, &token, 2, "call-1", r#"{"results":[1]}"#)
            .expect("debit"),
        3
    );
    assert_eq!(
        registry
            .debit_search_query(&exec, &token, 2, "call-1", r#"{"results":[2]}"#)
            .expect("replay"),
        3,
        "a replay never debits"
    );
    assert_eq!(
        registry
            .lookup_replay(&exec, &token, "call-1")
            .expect("lookup")
            .as_deref(),
        Some(r#"{"results":[1]}"#),
        "the first delivered result is kept"
    );
    let mismatch = registry
        .debit_search_query(&exec, &token, 1, "call-1", "{}")
        .expect_err("same call key, other arguments");
    assert_eq!(mismatch.error.code, ToolErrorCode::InvalidQuery);
    assert_eq!(registry.remaining_budget(&exec).expect("budget"), 3);
}

#[test]
fn ending_a_step_revokes_its_token_drops_its_state_and_spares_the_others() {
    let mut registry = ExecutionRegistry::new();
    let exec_a = ExecutionId("exec-end-a".to_owned());
    let exec_b = ExecutionId("exec-end-b".to_owned());
    let tok_a = registry
        .issue_step_token(step("exec-end-a", "proj-1", 3), "main")
        .expect("a")
        .plaintext_token;
    let tok_b = registry
        .issue_step_token(step("exec-end-b", "proj-1", 3), "main")
        .expect("b")
        .plaintext_token;
    registry
        .stage_proposal(&exec_a, &tok_a, "k", decision("k"))
        .expect("stage");
    registry.apply_revocation_event(
        TokenRevocationEvent::ExecutionCancelled,
        Some(&exec_a),
        None,
    );
    assert_eq!(
        registry
            .authorize(&exec_a, &tok_a)
            .expect_err("revoked")
            .error
            .code,
        ToolErrorCode::InvalidExecution
    );
    assert!(registry.remaining_budget(&exec_a).is_err(), "state dropped");
    registry.authorize(&exec_b, &tok_b).expect("B unaffected");

    registry.end_project("proj-1");
    assert!(registry.authorize(&exec_b, &tok_b).is_err());
}

#[test]
fn a_branch_switch_revokes_tokens_of_that_branch_and_keeps_other_branches() {
    let mut registry = ExecutionRegistry::new();
    let exec_main = ExecutionId("exec-br-main".to_owned());
    let exec_dev = ExecutionId("exec-br-dev".to_owned());
    let tok_main = registry
        .issue_step_token(step("exec-br-main", "proj-1", 3), "main")
        .expect("main")
        .plaintext_token;
    let tok_dev = registry
        .issue_step_token(step("exec-br-dev", "proj-1", 3), "dev")
        .expect("dev")
        .plaintext_token;
    registry.apply_revocation_event(
        TokenRevocationEvent::ExternalHeadAdvanceSameBranch,
        None,
        Some("main"),
    );
    registry
        .authorize(&exec_main, &tok_main)
        .expect("pull keeps tokens");
    registry.apply_revocation_event(TokenRevocationEvent::BranchSwitched, None, Some("main"));
    assert!(registry.authorize(&exec_main, &tok_main).is_err());
    registry
        .authorize(&exec_dev, &tok_dev)
        .expect("other branch kept");
}

#[test]
fn a_paused_step_resumes_with_a_new_token_and_its_state_including_f8() {
    let mut registry = ExecutionRegistry::new();
    let exec = ExecutionId("exec-pause".to_owned());
    let old = registry
        .issue_step_token(step("exec-pause", "proj-1", 4), "main")
        .expect("issue")
        .plaintext_token;
    registry
        .debit_search_query(&exec, &old, 3, "call-1", "{}")
        .expect("debit");
    registry
        .stage_proposal(&exec, &old, "k1", decision("k1"))
        .expect("stage");
    let star = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let config = default_coordinates_config();
    let mut sink = Sink::default();
    for _ in 0..2 {
        record_fp_validation_attempt(
            "exec-pause",
            &star,
            "k1",
            Err(CoordinateError {
                code: CoordinateErrorCode::FpNotUnique,
                message: "Fingerprint is not unique.".to_owned(),
            }),
            &config,
            &mut sink,
        );
    }

    let saved = registry.pause_step(&exec).expect("snapshot");
    assert!(registry.authorize(&exec, &old).is_err(), "pause revokes");
    assert!(
        registry.remaining_budget(&exec).is_err(),
        "state left memory"
    );
    let json = serde_json::to_string(&saved).expect("serialize");
    assert!(
        !json.contains(&old),
        "the pause state never holds the token"
    );

    let resumed = registry.resume_step(serde_json::from_str(&json).expect("parse"), "main");
    assert_ne!(resumed.plaintext_token, old);
    assert!(
        registry.authorize(&exec, &old).is_err(),
        "old token stays dead"
    );
    assert_eq!(registry.remaining_budget(&exec).expect("budget"), 1);
    assert_eq!(
        registry
            .prepared_proposal_keys(&exec, &resumed.plaintext_token)
            .expect("keys"),
        vec!["k1".to_owned()]
    );
    let after = record_fp_validation_attempt("exec-pause", &star, "k1", Ok(()), &config, &mut sink);
    assert_eq!(
        after.state,
        StarState::Quarantined,
        "F8 came back with the pause"
    );

    registry.apply_revocation_event(TokenRevocationEvent::ExecutionEnded, Some(&exec), None);
    let fresh = record_fp_validation_attempt("exec-pause", &star, "k1", Ok(()), &config, &mut sink);
    assert_eq!(
        fresh.state,
        StarState::Unverified,
        "the end of the step drops F8"
    );
}

#[test]
fn the_proposal_limit_counts_distinct_keys_and_a_correction_reuses_its_key() {
    let mut registry = ExecutionRegistry::new();
    let exec = ExecutionId("exec-limit".to_owned());
    let token = registry
        .issue_step_token(step("exec-limit", "proj-1", 3), "main")
        .expect("issue")
        .plaintext_token;
    registry
        .stage_proposal(&exec, &token, "a", decision("a"))
        .expect("first");
    registry
        .stage_proposal(&exec, &token, "b", decision("b"))
        .expect("second");
    registry
        .stage_proposal(&exec, &token, "a", decision("a"))
        .expect("a correction of a known key fits");
    let refused = registry
        .stage_proposal(&exec, &token, "c", decision("c"))
        .expect_err("third distinct key");
    assert_eq!(refused.error.code, ToolErrorCode::ProposalLimitExceeded);
}
