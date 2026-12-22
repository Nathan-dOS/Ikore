//! Rehearsal of the one-profile Claude benchmark (`F28-Q117`): the real runner, wrapper
//! and product path, with `cli_fixture` standing in for `claude`. No network, keyring or
//! provider.
#![cfg(windows)]
#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use ikore_test_support::f28_bench::claude_shim::ClaudeShim;
use ikore_test_support::f28_bench::live_claude;
use ikore_test_support::f28_bench::live_forge::DeliveryInput;
use serde_json::{Value, json};

fn fixture_claude(dir: &Path) -> PathBuf {
    let path = dir.join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_cli_fixture"), &path).unwrap();
    path
}

fn receipts(state: &Path) -> Vec<Value> {
    std::fs::read_to_string(state.join("claude-attempts.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_rehearsed_cell_runs_every_role_on_the_one_profile_without_session_variables() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = fixture_claude(temp.path());
    let state = temp.path().join("state");
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_f28_bench"))
            .args(["live-claude", "forge", "--rehearsal", "--claude"])
            .arg(&fixture)
            .arg("--state-dir")
            .arg(&state)
            .args(["--only", "medium-forge/R4/F03-greenfield/rep1"])
            .env("ANTHROPIC_API_KEY", "not-a-key")
            .env("ANTHROPIC_AUTH_TOKEN", "not-a-token")
            .env("CLAUDECODE", "1")
            .env("CLAUDE_CODE_SESSION_ID", "outer-session")
            .output()
            .unwrap()
    };

    let output = run();
    let log = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "{log}");
    let first = receipts(&state);
    assert_eq!(first.len(), 1, "{log}");
    let receipt = &first[0];
    assert_eq!(receipt["cell"], "medium-forge/R4/F03-greenfield/rep1");
    assert_eq!(receipt["finished"], true, "{receipt}\n{log}");
    assert_eq!(receipt["profile"], live_claude::CLAUDE_PROFILE);
    let usage = &receipt["usage"];
    assert_eq!(usage["models"], json!(["claude-haiku-5-5"]), "{usage}");
    assert_eq!(usage["refusedModels"], json!([]), "{usage}");
    // Planning, review and assessment fix their own effort in the product.
    assert_eq!(usage["efforts"], json!(["medium"]), "{usage}");
    assert_eq!(usage["thinkingBudgets"], json!(["12000"]), "{usage}");
    assert!(usage["calls"].as_u64().unwrap() >= 3, "{usage}");
    // Greenfield is architecture base C: no Sky session.
    assert_eq!(usage["skyCalls"], 0, "{usage}");
    let session: BTreeSet<&str> = usage["sessionVariables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    let allowed = BTreeSet::from([
        "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
        "CLAUDE_CONFIG_DIR",
        "MAX_THINKING_TOKENS",
    ]);
    assert!(session.is_subset(&allowed), "inherited: {session:?}");

    // The finished cell is not run again.
    let output = run();
    assert!(output.status.success());
    assert_eq!(receipts(&state).len(), 1);
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=Bench",
            "-c",
            "user.email=bench@example.com",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn a_bb3_delivery_changes_real_files_in_an_isolated_copy() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = fixture_claude(temp.path());
    let repo = temp.path().join("frozen");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    std::fs::write(repo.join("src/lib.rs"), "pub fn original() {}\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "frozen"]);

    let shim = ClaudeShim::install(
        temp.path(),
        Path::new(env!("CARGO_BIN_EXE_f28_bench")),
        &fixture,
        &temp.path().join("quota.json"),
        &temp.path().join("telemetry.jsonl"),
    )
    .unwrap();
    let reach = live_claude::deliver(
        &shim,
        400_000,
        &DeliveryInput {
            workspace: &repo,
            request: "Add a function.",
            tasks: vec!["- add: add a function".to_owned()],
            decision: "approved".to_owned(),
            allowed_paths: vec!["src/lib.rs".to_owned()],
        },
    )
    .unwrap();

    assert_eq!(
        reach.files,
        BTreeSet::from([
            "crates/extra/src/lib.rs".to_owned(),
            "src/lib.rs".to_owned()
        ])
    );
    assert_eq!(
        reach.modules,
        BTreeSet::from(["extra".to_owned(), "src".to_owned()])
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("src/lib.rs")).unwrap(),
        "pub fn original() {}\n",
        "the frozen tree is untouched"
    );
    let summary = shim.summary();
    assert_eq!(summary.divergence(), None);
    assert_eq!(summary.efforts, BTreeSet::from(["medium".to_owned()]));
}
