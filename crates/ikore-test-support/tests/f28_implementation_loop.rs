#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
//! Feature 28 Sublayer 3B in the default `Implementação` pipeline (F28-Q57, option a): a unit
//! whose output keeps failing a host check goes back to it as return rounds paid by the stage's
//! own loop reserve, twice by default (N217); then the stage pauses for the developer with
//! "One more round" (Retry) and "Stop" (N218, F28-Q58). The extra pool that pays transport
//! retries and fallback is untouched.
mod composition_support;

use composition_support::*;
use ikore_core::orchestration::SchemaV1;
use ikore_core::orchestration::composition::settings::CompositionSettings;
use ikore_core::orchestration::composition::{CheckKind, Handle, Uuid, ValidationCommandProfileV1};
use ikore_test_support::IsolatedTestEnvironment;
use std::fs;

const FIXTURE: &str = env!("CARGO_BIN_EXE_check_fixture");
const BUGGY_SOURCE: &str =
    "pub fn validate_token(expires_at: u64, now: u64) -> bool {\n    expires_at >= now\n}\n";

fn require_fix(harness: &Harness) {
    harness
        .service
        .upsert_validation_profile(
            &harness.project,
            ValidationCommandProfileV1 {
                schema_version: SchemaV1,
                profile_id: Uuid::generate(),
                profile_version: 1,
                check_ref: Handle::new("fixture_compile").unwrap(),
                kind: CheckKind::Compile,
                required: true,
                executable: FIXTURE.to_owned(),
                argv: [
                    "fail-unless",
                    "src/auth.rs",
                    "expires_at > now",
                    "--message-format=json",
                ]
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
                cwd_relative_path: ".".into(),
                input_globs: vec!["**/*.rs".into()],
                environment_names: vec![],
                toolchain_identity: "fixture".into(),
                timeout_seconds: 30,
                max_log_bytes: 65_536,
            },
            true,
        )
        .unwrap();
    harness
        .service
        .update_composition_settings(
            &harness.project,
            CompositionSettings {
                enabled: true,
                validation_enabled: true,
                ..CompositionSettings::default()
            },
        )
        .unwrap();
}

#[test]
fn a_unit_that_keeps_failing_its_check_gets_two_rounds_from_the_loop_reserve_then_pauses() {
    let env = IsolatedTestEnvironment::new();
    fs::create_dir_all(env.workspace_dir().join("src")).unwrap();
    fs::write(env.workspace_dir().join("src/auth.rs"), ORIGINAL_SOURCE).unwrap();
    let harness = Harness::start_in(env, vec![expiry_task()], |facts, _, _| {
        // The implementer and every repair keep the bug the check rejects.
        if matches!(
            facts.executor.as_str(),
            "code_implementer" | "code_repairer"
        ) {
            let mut options = ReplyOptions::default();
            options
                .contents
                .insert("src/auth.rs".into(), BUGGY_SOURCE.into());
            return provider_reply(unit_response_with(facts, &options));
        }
        completed_reply(facts)
    });
    require_fix(&harness);
    for stage in ["SPECIFICATION", "Contract"] {
        harness.wait_for_checkpoint(stage);
        harness.approve();
    }
    harness.wait_for_failure_checkpoint();
    let code_calls: Vec<String> = harness
        .calls()
        .into_iter()
        .filter(|call| call.starts_with("code_"))
        .collect();
    assert_eq!(
        code_calls,
        ["code_implementer", "code_repairer", "code_repairer"],
        "the initial attempt and two automatic rounds"
    );
    let db = harness.db();
    let (rounds, other_extra): (i64, i64) = db
        .query_row(
            "SELECT (SELECT COUNT(*) FROM stage_loop_reservations l JOIN stage_invocation_reservations r ON r.id=l.reservation_id JOIN stage_executions e ON e.id=r.execution_id WHERE e.pulsation_id=?1),
                    (SELECT COUNT(*) FROM stage_invocation_reservations r JOIN stage_executions e ON e.id=r.execution_id WHERE e.pulsation_id=?1 AND r.pool='extra' AND NOT EXISTS(SELECT 1 FROM stage_loop_reservations l WHERE l.reservation_id=r.id))",
            [&harness.pulse],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (rounds, other_extra),
        (2, 0),
        "rounds never use the extra pool"
    );
    let (code, allow_retry, diagnostic): (String, bool, String) = db
        .query_row(
            "SELECT f.error_code,f.allow_retry,f.diagnostic FROM stage_failure_requests f JOIN checkpoints c ON c.id=f.checkpoint_id WHERE f.pulsation_id=?1 AND c.status='waiting'",
            [&harness.pulse],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(code, "loop_exhausted");
    assert!(
        allow_retry,
        "\"One more round\" is offered while the extra pool lasts"
    );
    assert!(
        diagnostic.contains("after 2 automatic return rounds"),
        "{diagnostic}"
    );
    // Nothing failing was published.
    assert_eq!(
        fs::read_to_string(harness.workspace().join("src/auth.rs")).unwrap(),
        ORIGINAL_SOURCE
    );
}

#[test]
fn an_operational_fault_is_retried_from_the_extra_pool_and_spends_no_round() {
    // The first Code call fails at the provider: that is a transport retry (N41), never a
    // return round, so the loop reserve stays untouched (I59).
    let harness = Harness::start(|facts, ordinal, _| {
        if facts.executor == "code_implementer" && ordinal == 4 {
            ikore_test_support::ScriptedResponse::json(
                500,
                r#"{"error":{"message":"fixture outage"}}"#,
            )
        } else {
            completed_reply(facts)
        }
    });
    for stage in ["SPECIFICATION", "Contract", "Test"] {
        harness.wait_for_checkpoint(stage);
        harness.approve();
    }
    let db = harness.db();
    let (rounds, retries): (i64, i64) = db
        .query_row(
            "SELECT (SELECT COUNT(*) FROM stage_loop_reservations l JOIN stage_invocation_reservations r ON r.id=l.reservation_id JOIN stage_executions e ON e.id=r.execution_id WHERE e.pulsation_id=?1),
                    (SELECT COUNT(*) FROM stage_invocation_reservations r JOIN stage_executions e ON e.id=r.execution_id WHERE e.pulsation_id=?1 AND e.stage='Code' AND r.pool='extra')",
            [&harness.pulse],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((rounds, retries), (0, 1));
}
