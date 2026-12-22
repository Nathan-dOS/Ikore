//! Feature 28 3G cut 3: at the close of a pulsation the host checks the accepted architecture
//! rules against what the delivery touched, and the Integrator receives the finding as host
//! evidence (`N283`, `N290`), without a block.
#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
mod composition_support;

use composition_support::*;
use rusqlite::{Connection, params};
use std::fs;
use std::sync::{Arc, Mutex};

#[test]
fn the_integrator_receives_the_rule_the_delivery_broke() {
    let env = ikore_test_support::IsolatedTestEnvironment::new();
    fs::create_dir_all(env.workspace_dir().join("src")).unwrap();
    // A project with a portrait has an Observatory.
    fs::create_dir_all(env.workspace_dir().join("observatory")).unwrap();
    fs::write(
        env.workspace_dir().join("observatory/sky.toml"),
        "format_version = 1\n",
    )
    .unwrap();
    fs::write(
        env.workspace_dir().join("src/auth.rs"),
        ikore_test_support::composition_replies::ORIGINAL_SOURCE,
    )
    .unwrap();
    let seen: Arc<Mutex<Option<String>>> = Arc::default();
    let captured = seen.clone();
    let harness = Harness::start_prepared(
        env,
        vec![expiry_task()],
        ikore_core::orchestration::composition::settings::CompositionSettings {
            enabled: true,
            ..Default::default()
        }
        .with_all_recipes_qualified(),
        move |facts, _, _| {
            if facts.executor == "integration_reviewer" {
                *captured.lock().unwrap() = Some(facts.user_prompt.clone());
            }
            completed_reply(facts)
        },
        |harness| {
            // Sky reads the workspace, and the project holds an accepted rule the app checks:
            // `auth.rs` lives under `lib/`. The delivery edits `src/auth.rs`.
            let app = ikore_core::sky_host::app::SkyApp::new_with(
                harness.service.database_path(),
                None,
                false,
            );
            app.attach_persistence(harness.service.clone());
            app.ensure_project(&harness.project, harness.workspace())
                .unwrap();
            app.writer().flush();
            let rule = serde_json::json!({
                "schemaVersion": 1,
                "id": "rule-1",
                "statement": "Authentication code lives under lib.",
                "checker": "app",
                "expression": {"fact": "location", "pattern": "auth.rs", "within": ["lib"]},
                "exceptions": [],
                "constellation": "con-1"
            });
            let db = Connection::open(harness.service.database_path()).unwrap();
            db.execute(
                "INSERT INTO architecture_portraits(id, project_id, execution_id, branch_ref,
                     head_oid, facts_json, map_json, backend, model, light, created_at)
                 VALUES('p1', ?1, 'e1', 'main', 'abc', '{}', '{}', 'claude', 'opus', 0, 'now')",
                [&harness.project],
            )
            .unwrap();
            db.execute(
                "INSERT INTO architecture_proposals(id, portrait_id, project_id, rank, key, level,
                     band, checker, origin, divergence, queue, decision_json, fingerprint, cases,
                     exceptions_json, state)
                 VALUES('q1', 'p1', ?1, 1, 'auth-under-lib', 'modules', 'rule', 'app',
                        'observed', 0, 'queue', '{}', 'f', 5, '[]', 'accepted')",
                [&harness.project],
            )
            .unwrap();
            db.execute(
                "INSERT INTO architecture_rules(id, project_id, proposal_id, checker, rule_json,
                     created_at)
                 VALUES('rule-1', ?1, 'q1', 'app', ?2, 'now')",
                params![harness.project, rule.to_string()],
            )
            .unwrap();
        },
    );
    for stage in ["SPECIFICATION", "Contract", "Test"] {
        harness.wait_for_checkpoint(stage);
        harness.approve();
    }
    harness.wait_for_checkpoint("Integrator");
    let user = seen
        .lock()
        .unwrap()
        .clone()
        .expect("the reviewer was called");
    assert!(
        user.contains(
            "Architecture: `src/auth.rs` breaks the rule \"Authentication code lives under lib.\""
        ),
        "{user}"
    );
    // Recorded for the checkpoint; the stage still reached its human review: no block.
    let found: i64 = Connection::open(harness.service.database_path())
        .unwrap()
        .query_row(
            "SELECT count(*) FROM architecture_close_findings
              WHERE pulsation_id=?1 AND kind='rule_broken' AND path='src/auth.rs'",
            [&harness.pulse],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(found, 1);
}
