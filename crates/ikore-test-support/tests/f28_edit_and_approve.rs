#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
//! `F28-Q58`: "Edit and approve" in the default `Implementation` pipeline. When the automatic
//! return rounds end without a pass, the developer edits the staged candidate; the host checks it
//! again with no model call, and the pipeline goes on from the paused stage.
mod composition_support;

use composition_support::*;
use ikore_core::orchestration::SchemaV1;
use ikore_core::orchestration::composition::settings::CompositionSettings;
use ikore_core::orchestration::composition::{CheckKind, Handle, Uuid, ValidationCommandProfileV1};
use ikore_core::persistence_service::{
    EditAndApproveStagedCandidateRequest, EditableCandidate, PersistenceServiceError,
    ResolveStageFailureRequest, StageFailureDecision, StagedFileEdit,
};
use ikore_test_support::IsolatedTestEnvironment;
use std::fs;

const FIXTURE: &str = env!("CARGO_BIN_EXE_check_fixture");
const BUGGY: &str =
    "pub fn validate_token(expires_at: u64, now: u64) -> bool {\n    expires_at >= now\n}\n";
const STILL_BUGGY: &str = "pub fn validate_token(expires_at: u64, now: u64) -> bool {\n    // looked at by hand\n    expires_at >= now\n}\n";
const FIXED: &str = "pub fn validate_token(expires_at: u64, now: u64) -> bool {\n    // fixed by hand\n    expires_at > now\n}\n";

/// A run whose Code unit keeps the bug through both automatic rounds and pauses.
fn paused() -> Harness {
    let env = IsolatedTestEnvironment::new();
    fs::create_dir_all(env.workspace_dir().join("src")).unwrap();
    fs::write(env.workspace_dir().join("src/auth.rs"), ORIGINAL_SOURCE).unwrap();
    let harness = Harness::start_in(env, vec![expiry_task()], |facts, _, _| {
        if matches!(
            facts.executor.as_str(),
            "code_implementer" | "code_repairer"
        ) {
            let mut options = ReplyOptions::default();
            options.contents.insert("src/auth.rs".into(), BUGGY.into());
            return provider_reply(unit_response_with(facts, &options));
        }
        completed_reply(facts)
    });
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
                .map(str::to_owned)
                .to_vec(),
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
    for stage in ["SPECIFICATION", "Contract"] {
        harness.wait_for_checkpoint(stage);
        harness.approve();
    }
    harness.wait_for_failure_checkpoint();
    harness
}

fn candidate(harness: &Harness) -> EditableCandidate {
    let [candidate] = harness
        .service
        .editable_candidates(&harness.project)
        .unwrap()
        .try_into()
        .unwrap();
    candidate
}

fn submit(
    harness: &Harness,
    candidate: &EditableCandidate,
    path: &str,
    content: &str,
) -> Result<Vec<String>, Box<PersistenceServiceError>> {
    harness
        .service
        .edit_and_approve_staged_candidate(EditAndApproveStagedCandidateRequest {
            checkpoint_id: candidate.checkpoint_id.clone(),
            expected_state_version: candidate.expected_state_version,
            edits: vec![StagedFileEdit {
                relative_path: path.into(),
                content: content.into(),
            }],
        })
        .map(|response| response.edited_paths)
        .map_err(Box::new)
}

fn code_calls(harness: &Harness) -> usize {
    harness
        .calls()
        .iter()
        .filter(|call| call.starts_with("code_"))
        .count()
}

fn live(harness: &Harness) -> String {
    fs::read_to_string(harness.workspace().join("src/auth.rs")).unwrap()
}

/// The next failure pause after `previous`.
fn next_pause(harness: &Harness, previous: &EditableCandidate) -> String {
    let mut id = String::new();
    wait_until(&harness.service, &harness.pulse, |db| {
        id = db
            .query_row(
                "SELECT c.id FROM checkpoints c JOIN pulsations p ON p.id=c.pulsation_id
                  WHERE p.id=?1 AND p.status='checkpoint' AND c.status='waiting'
                    AND c.kind='stage_failure' AND c.id<>?2",
                [&harness.pulse, &previous.checkpoint_id],
                |r| r.get(0),
            )
            .unwrap_or_default();
        !id.is_empty()
    });
    id
}

#[test]
fn an_approved_edit_passes_the_host_checks_and_the_run_goes_on_to_the_next_stages() {
    let harness = paused();
    assert_eq!(code_calls(&harness), 3, "one attempt and two rounds");
    let first = candidate(&harness);
    assert_eq!(first.error_code, "loop_exhausted");
    let files = harness
        .service
        .list_staged_candidate_files(&first.execution_id)
        .unwrap();
    assert_eq!(
        files
            .iter()
            .map(|f| (
                f.relative_path.as_str(),
                f.content.as_str(),
                f.author_kind.as_str()
            ))
            .collect::<Vec<_>>(),
        [("src/auth.rs", BUGGY, "agent")]
    );

    // An edit that still fails pauses again, keeps the developer's text and publishes nothing.
    assert_eq!(
        submit(&harness, &first, "src/auth.rs", STILL_BUGGY).unwrap(),
        ["src/auth.rs"]
    );
    next_pause(&harness, &first);
    let second = candidate(&harness);
    assert!(
        second.diagnostic.contains("your edit"),
        "{}",
        second.diagnostic
    );
    let files = harness
        .service
        .list_staged_candidate_files(&second.execution_id)
        .unwrap();
    assert_eq!(files[0].content, STILL_BUGGY);
    assert_eq!(files[0].author_kind, "developer");
    assert_eq!(live(&harness), ORIGINAL_SOURCE);
    assert_eq!(code_calls(&harness), 3, "no model runs for an edit");

    // The fixed edit passes and the pipeline goes on: Test and the Integrator still run.
    submit(&harness, &second, "src/auth.rs", FIXED).unwrap();
    harness.wait_for_checkpoint("Test");
    assert_eq!(code_calls(&harness), 3, "no model runs for an edit");
    assert!(
        harness
            .service
            .editable_candidates(&harness.project)
            .unwrap()
            .is_empty()
    );
    harness.approve();
    harness.wait_for_checkpoint("Integrator");
    assert_eq!(live(&harness), FIXED);

    // The decision names the developer's files, and the accepted stage says who wrote them.
    let db = harness.db();
    let receipt: String = db
        .query_row(
            "SELECT receipt_json FROM checkpoint_approval_receipts WHERE checkpoint_id=?1",
            [&second.checkpoint_id],
            |r| r.get(0),
        )
        .unwrap();
    let receipt: serde_json::Value = serde_json::from_str(&receipt).unwrap();
    assert_eq!(
        receipt["confirmedPaths"],
        serde_json::json!(["src/auth.rs"])
    );
    let outcome: String = db
        .query_row(
            "SELECT a.outcome_json FROM stage_acceptances a JOIN stage_executions e ON e.id=a.stage_execution_id
              WHERE e.pulsation_id=?1 AND e.stage='Code' AND e.status='accepted'",
            [&harness.pulse],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        outcome.contains("The developer edited src/auth.rs"),
        "{outcome}"
    );
}

#[test]
fn an_edit_that_cannot_be_approved_leaves_the_pause_as_it_was() {
    let harness = paused();
    let candidate = candidate(&harness);
    let calls = harness.calls().len();
    for (path, content) in [
        ("src/auth.rs", BUGGY),
        ("src/other.rs", "fn other() {}\n"),
        ("../outside.rs", "fn outside() {}\n"),
        ("src/auth.rs", "nul \0 byte"),
    ] {
        assert!(
            submit(&harness, &candidate, path, content).is_err(),
            "{path}"
        );
    }
    let stale = EditableCandidate {
        expected_state_version: candidate.expected_state_version - 1,
        ..candidate.clone()
    };
    assert!(submit(&harness, &stale, "src/auth.rs", FIXED).is_err());
    assert_eq!(
        harness
            .service
            .editable_candidates(&harness.project)
            .unwrap(),
        [candidate]
    );
    assert_eq!(live(&harness), ORIGINAL_SOURCE);
    assert_eq!(harness.calls().len(), calls);
}

#[test]
fn an_edit_whose_base_changed_in_the_workspace_pauses_without_calling_a_model() {
    let harness = paused();
    let candidate = candidate(&harness);
    let changed = format!("{ORIGINAL_SOURCE}// changed outside Ikore\n");
    fs::write(harness.workspace().join("src/auth.rs"), &changed).unwrap();
    submit(&harness, &candidate, "src/auth.rs", FIXED).unwrap();
    let pause = next_pause(&harness, &candidate);
    let (code, why, execution): (String, String, String) = harness
        .db()
        .query_row(
            "SELECT error_code,diagnostic,stage_execution_id FROM stage_failure_requests
              WHERE checkpoint_id=?1",
            [&pause],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(code, "developer_edit_stale");
    // What the developer wrote is not lost: it stays as a file, and the pause says where.
    let (_, folder) = why.split_once("Your version is kept in ").expect(&why);
    let folder = std::path::Path::new(folder.trim_end_matches('.'));
    assert!(folder.to_string_lossy().contains(&execution), "{why}");
    assert_eq!(
        fs::read_to_string(folder.join("src").join("auth.rs")).unwrap(),
        FIXED
    );
    assert_eq!(code_calls(&harness), 3, "no model runs for an edit");
    assert_eq!(live(&harness), changed);
}

#[test]
fn one_more_round_after_the_automatic_rounds_calls_the_agent_once() {
    let harness = paused();
    let candidate = candidate(&harness);
    assert!(candidate.allow_retry);
    harness
        .service
        .resolve_stage_failure(ResolveStageFailureRequest {
            checkpoint_id: candidate.checkpoint_id.clone(),
            expected_state_version: candidate.expected_state_version,
            decision: StageFailureDecision::RetryStage,
            feedback: None,
        })
        .unwrap();
    next_pause(&harness, &candidate);
    assert_eq!(code_calls(&harness), 4, "one click buys one round");
    // The unit's extra round is spent: another click would buy nothing, so it is not offered.
    let [again] = harness
        .service
        .editable_candidates(&harness.project)
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!(again.error_code, "loop_exhausted");
    assert!(!again.allow_retry);
}
