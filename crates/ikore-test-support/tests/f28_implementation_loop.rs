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

static FIXTURE_PATH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
struct FixturePath(
    Option<std::ffi::OsString>,
    std::sync::MutexGuard<'static, ()>,
);

impl Drop for FixturePath {
    fn drop(&mut self) {
        let _held = &self.1;
        // SAFETY: the nextest process owns these fixture CLIs and the harness is stopped.
        unsafe {
            match self.0.take() {
                Some(value) => std::env::set_var("PATH", value),
                None => std::env::remove_var("PATH"),
            }
        }
    }
}

fn reserve_harness(enabled: bool) -> (Harness, FixturePath, tempfile::TempDir) {
    reserve_harness_with_author(enabled, "claude")
}

fn reserve_harness_with_author(
    enabled: bool,
    author: &str,
) -> (Harness, FixturePath, tempfile::TempDir) {
    use ikore_contracts::pipeline_file::{AgentFallbackConfigV1, AgentFallbackReserveV1};
    use ikore_core::terminals::CliBackend;
    let lock = FIXTURE_PATH_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let binaries = tempfile::tempdir().unwrap();
    let original = std::env::var_os("PATH");
    let mut paths = vec![binaries.path().to_path_buf()];
    if let Some(old) = &original {
        paths.extend(std::env::split_paths(old));
    }
    for backend in ["codex", "claude", "gemini", "opencode", "agy"] {
        fs::copy(
            env!("CARGO_BIN_EXE_cli_fixture"),
            binaries
                .path()
                .join(format!("{backend}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }
    // SAFETY: this test installs both adapters before starting the harness.
    unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
    let restore = FixturePath(original, lock);
    let h = Harness::start(|facts, _, request| {
        if matches!(facts.executor.as_str(), "code_repairer" | "test_repairer") {
            let body: serde_json::Value = serde_json::from_str(&request.body).unwrap();
            assert_eq!(body["reserve"], true);
        }
        completed_reply(facts)
    });
    for backend in [author, "gemini"] {
        fs::write(
            binaries.path().join(format!("{backend}.fixture-state")),
            format!("f28-reserve={}", h.server_url("/v1/chat/completions")),
        )
        .unwrap();
    }
    h.service
        .set_project_allowed_models(
            &h.project,
            &[
                (
                    if author == "claude" {
                        CliBackend::Claude
                    } else {
                        CliBackend::parse("opencode").unwrap()
                    },
                    if author == "claude" {
                        "haiku".into()
                    } else {
                        "fixture-opencode-model".into()
                    },
                ),
                (CliBackend::Gemini, "gemini-2.5-flash".into()),
            ],
        )
        .unwrap();
    for role in ["backend_agent", "test_agent"] {
        h.route_role_to_official_cli(role, author);
        h.service
            .set_agent_fallback_config(
                &h.project,
                "default",
                role,
                &AgentFallbackConfigV1 {
                    enabled,
                    reserves: vec![
                        AgentFallbackReserveV1 {
                            backend: "claude".into(),
                            model: "haiku".into(),
                        },
                        AgentFallbackReserveV1 {
                            backend: "codex".into(),
                            model: "not-allowed".into(),
                        },
                        AgentFallbackReserveV1 {
                            backend: "gemini".into(),
                            model: "gemini-2.5-flash".into(),
                        },
                    ],
                },
            )
            .unwrap();
    }
    (h, restore, binaries)
}

#[test]
fn quota_fallback_in_code_and_test_retries_only_the_repairer_in_the_same_block() {
    use ikore_core::{persistence_service::CreateProjectRequest, terminals::CliBackend};
    let (h, _path, binaries) = reserve_harness(true);
    h.wait_for_checkpoint("SPECIFICATION");
    h.approve();
    h.wait_for_checkpoint("Contract");
    // A later selection in B must never redirect A's approved primary reserve.
    let second = tempfile::tempdir().unwrap();
    let other = h
        .service
        .create_project(CreateProjectRequest {
            workspace_path: second.path().to_string_lossy().into_owned(),
            name: None,
        })
        .unwrap()
        .project
        .id;
    let extra = h
        .service
        .register_extra_cli_account(CliBackend::Gemini, "Other project only")
        .unwrap();
    h.service
        .set_project_cli_account(&other, CliBackend::Gemini, Some(&extra.id))
        .unwrap();
    fs::write(binaries.path().join("forbidden-account"), &extra.id).unwrap();
    let author_other = h
        .service
        .register_extra_cli_account(CliBackend::Claude, "B only")
        .unwrap();
    h.service
        .set_project_cli_account(&other, CliBackend::Claude, Some(&author_other.id))
        .unwrap();
    fs::write(binaries.path().join("forbidden-author"), &author_other.id).unwrap();
    // A specialty override targeting the primary backend must not block the approved quota reserve.
    h.db()
        .execute(
            "INSERT INTO composition_specialty_overrides(project_id, executor_kind, execution_mode, backend, model, thinking_level, updated_at)
             VALUES(?1, 'code_repairer', 'cli_process', 'claude', 'haiku', 'high', '2026-12-20T00:00:00Z')",
            [&h.project],
        )
        .unwrap();
    h.approve();
    wait_until(&h.service, &h.pulse, |db| {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM checkpoints WHERE pulsation_id=?1 AND status='waiting')",
            [&h.pulse],
            |r| r.get(0),
        )
        .unwrap()
    });
    let history = h.service.list_agent_fallback_history(&h.pulse).unwrap();
    let db = h.db();
    for (stage, role, author, repairer) in [
        ("Code", "backend_agent", "code_implementer", "code_repairer"),
        ("Test", "test_agent", "test_author", "test_repairer"),
    ] {
        let attempts = db.prepare(
            "SELECT a.unit_id,a.executor_kind,a.state,COALESCE(a.error_code,''),t.backend,t.model,
                    CASE WHEN l.reservation_id IS NULL THEN r.pool ELSE 'loop' END,
                    a.agent_run_id,a.profile_snapshot_id,t.id,a.unit_generation
               FROM stage_work_unit_attempts a JOIN stage_executions e ON e.id=a.execution_id
               JOIN stage_invocation_reservations r ON r.id=a.reservation_id
               LEFT JOIN stage_loop_reservations l ON l.reservation_id=r.id
               JOIN terminal_runs t ON t.agent_run_id=a.agent_run_id
              WHERE e.pulsation_id=?1 AND e.stage=?2 ORDER BY a.unit_generation,a.ordinal"
        ).unwrap().query_map(rusqlite::params![h.pulse,stage], |r|Ok((
            r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,
            r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,String>(6)?,r.get::<_,String>(7)?,
            r.get::<_,String>(8)?,r.get::<_,String>(9)?,r.get::<_,i64>(10)?
        ))).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
        assert_eq!(
            attempts.len(),
            3,
            "{stage} must reach the authorized reserve after the repair quota failure: {attempts:?}"
        );
        let [first, failed, switched] = attempts.as_slice() else {
            unreachable!()
        };
        assert_eq!(first.0, failed.0);
        assert_eq!(failed.0, switched.0);
        assert_eq!(
            [first.1.as_str(), failed.1.as_str(), switched.1.as_str()],
            [author, repairer, repairer]
        );
        assert_eq!(
            [first.6.as_str(), failed.6.as_str(), switched.6.as_str()],
            ["initial", "loop", "extra"]
        );
        assert_eq!(
            [first.10, failed.10, switched.10],
            [1, 2, 2],
            "the operational retry is not a return round"
        );
        assert_eq!(failed.3, "quota_exhausted");
        assert_eq!(failed.4, "claude");
        assert_eq!(switched.4, "gemini");
        assert_eq!(switched.5, "gemini-2.5-flash");
        assert_eq!(switched.2, "succeeded");
        assert_ne!(failed.7, switched.7);
        assert_ne!(failed.8, switched.8);
        assert_ne!(failed.9, switched.9);
        let election = history.iter().find(|entry| entry.agent_id == role).unwrap();
        assert_eq!(election.reason, "quota_exhausted");
        assert_eq!(election.to_model, "gemini-2.5-flash");
        let original: String = db
            .query_row(
                "SELECT backend FROM cli_agent_configs WHERE project_id=?1 AND agent_role=?2",
                rusqlite::params![h.project, role],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(original, "claude");
    }
    assert_eq!(history.len(), 2);
    assert!(history.iter().all(|item| item.from_account_id == "primary"));
    assert_eq!(
        fs::read_to_string(binaries.path().join("author-profiles"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["primary"; 4],
        "the elected source must be the effective source for every attempt"
    );
    assert!(history.iter().all(|item| item.to_account_id == "primary"));
    assert_eq!(
        fs::read_to_string(binaries.path().join("reserve-profiles"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["primary", "primary"],
        "a different project must not redirect this reserve"
    );
    h.wait_for_checkpoint("Test");
    h.approve();
    h.wait_for_checkpoint("Integrator");
    assert_eq!(
        fs::read_to_string(h.workspace().join("src/auth.rs")).unwrap(),
        IMPLEMENTED_SOURCE
    );
    assert_eq!(
        fs::read_to_string(h.workspace().join("tests/auth_test.rs")).unwrap(),
        AUTHORED_TEST
    );
}

#[test]
fn quota_fallback_in_code_and_test_cannot_be_enabled_after_approval_or_used_after_revocation() {
    for approved in [false, true] {
        let (h, _path, _binaries) = reserve_harness(approved);
        h.wait_for_checkpoint("SPECIFICATION");
        h.approve();
        h.wait_for_checkpoint("Contract");
        let mut config = h
            .service
            .agent_fallback_config(&h.project, "default", "backend_agent")
            .unwrap();
        assert_eq!(config.enabled, approved);
        config.enabled = !approved;
        h.service
            .set_agent_fallback_config(&h.project, "default", "backend_agent", &config)
            .unwrap();
        h.approve();
        wait_until(&h.service, &h.pulse, |db| {
            db.query_row(
            "SELECT EXISTS(SELECT 1 FROM checkpoints WHERE pulsation_id=?1 AND status='waiting')",
            [&h.pulse],|r|r.get(0)).unwrap()
        });
        let db = h.db();
        let (quota, reserve): (i64, i64) = db
            .query_row(
                "SELECT COUNT(CASE WHEN a.error_code='quota_exhausted' THEN 1 END),
                    COUNT(CASE WHEN t.backend='gemini' THEN 1 END)
              FROM stage_work_unit_attempts a JOIN stage_executions e ON e.id=a.execution_id
              LEFT JOIN terminal_runs t ON t.agent_run_id=a.agent_run_id
             WHERE e.pulsation_id=?1 AND e.stage='Code' AND a.executor_kind='code_repairer'",
                [&h.pulse],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert!(
            quota >= 1,
            "a real repair attempt must hit the simulated quota"
        );
        assert_eq!(reserve, 0);
        assert!(
            h.service
                .list_agent_fallback_history(&h.pulse)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            fs::read_to_string(h.workspace().join("src/auth.rs")).unwrap(),
            ORIGINAL_SOURCE
        );
    }
}

#[test]
fn quota_fallback_in_code_and_test_resumes_the_author_then_switches_to_a_fresh_repairer() {
    let (h, _path, binaries) = reserve_harness_with_author(true, "opencode");
    h.wait_for_checkpoint("SPECIFICATION");
    h.approve();
    h.wait_for_checkpoint("Contract");
    h.approve();
    wait_until(&h.service, &h.pulse, |db| {
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM checkpoints WHERE pulsation_id=?1 AND status='waiting')",
            [&h.pulse],
            |r| r.get(0),
        )
        .unwrap()
    });
    let db = h.db();
    for (stage, author, repairer) in [
        ("Code", "code_implementer", "code_repairer"),
        ("Test", "test_author", "test_repairer"),
    ] {
        let attempts=db.prepare(
            "SELECT a.unit_id,a.executor_kind,a.unit_generation,COALESCE(a.error_code,''),t.backend,t.id,t.parent_run_id,
             CASE WHEN l.reservation_id IS NULL THEN r.pool ELSE 'loop' END,a.state
             FROM stage_work_unit_attempts a JOIN stage_executions e ON e.id=a.execution_id
             JOIN stage_invocation_reservations r ON r.id=a.reservation_id
             LEFT JOIN stage_loop_reservations l ON l.reservation_id=r.id
             JOIN terminal_runs t ON t.agent_run_id=a.agent_run_id
             WHERE e.pulsation_id=?1 AND e.stage=?2 ORDER BY a.unit_generation,a.ordinal"
        ).unwrap().query_map(rusqlite::params![h.pulse,stage],|r|Ok((
            r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?,
            r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,Option<String>>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?
        ))).unwrap().collect::<Result<Vec<_>,_>>().unwrap();
        let [initial, resumed, reserve] = attempts.as_slice() else {
            panic!("{stage}: {attempts:?}")
        };
        assert_eq!(
            [initial.1.as_str(), resumed.1.as_str(), reserve.1.as_str()],
            [author, author, repairer]
        );
        assert_eq!(initial.0, resumed.0);
        assert_eq!(resumed.0, reserve.0);
        assert_eq!([initial.2, resumed.2, reserve.2], [1, 2, 2]);
        assert_eq!(resumed.3, "quota_exhausted");
        assert_eq!(resumed.4, "opencode");
        assert_eq!(resumed.6.as_ref(), Some(&initial.5));
        assert_eq!(reserve.4, "gemini");
        assert!(reserve.6.is_none());
        assert_eq!(
            [initial.7.as_str(), resumed.7.as_str(), reserve.7.as_str()],
            ["initial", "loop", "extra"]
        );
        assert_eq!(reserve.8, "succeeded");
    }
    assert_eq!(
        fs::read_to_string(binaries.path().join("author-resumed"))
            .unwrap()
            .lines()
            .collect::<Vec<_>>(),
        ["fixture-native-session"; 2]
    );
    h.wait_for_checkpoint("Test");
    h.approve();
    h.wait_for_checkpoint("Integrator");
    assert_eq!(
        fs::read_to_string(h.workspace().join("src/auth.rs")).unwrap(),
        IMPLEMENTED_SOURCE
    );
    assert_eq!(
        fs::read_to_string(h.workspace().join("tests/auth_test.rs")).unwrap(),
        AUTHORED_TEST
    );
}
