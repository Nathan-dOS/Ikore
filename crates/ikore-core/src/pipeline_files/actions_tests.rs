#![allow(
    clippy::unwrap_used,
    reason = "Action node tests assert exact intervals, verdicts and validation codes."
)]

use super::*;

fn check(name: &str, bucket: &str) -> CheckState {
    CheckState {
        name: name.into(),
        bucket: bucket.into(),
    }
}

#[test]
fn a_pull_request_without_checks_reads_as_an_empty_set() {
    let output = |stdout: &str, stderr: &str| CommandOutput {
        status_code: Some(1),
        success: false,
        stdout: stdout.into(),
        stderr: stderr.into(),
    };
    assert_eq!(
        parse_checks(&output("", "no checks reported on the 'feature' branch")),
        Some(Vec::new())
    );
    assert_eq!(
        parse_checks(&output("[{\"name\":\"build\",\"bucket\":\"pass\"}]", "")),
        Some(vec![check("build", "pass")])
    );
    assert_eq!(
        parse_checks(&output("", "GraphQL: API rate limit exceeded")),
        None
    );
}

#[test]
fn polling_slows_down_while_nothing_changes_and_backs_off_while_reading_fails() {
    // Nothing changes: 60 s, then 120 s, and never more.
    assert_eq!(next_poll_secs(60, PollOutcome::Unchanged), 120);
    assert_eq!(next_poll_secs(120, PollOutcome::Unchanged), 120);
    // A change brings it back to 60 s.
    assert_eq!(next_poll_secs(120, PollOutcome::Changed), 60);
    // Failures double from 60 s up to 15 minutes.
    let mut interval = 60;
    let mut seen = Vec::new();
    for _ in 0..6 {
        interval = next_poll_secs(interval, PollOutcome::Failed);
        seen.push(interval);
    }
    assert_eq!(seen, [120, 240, 480, 900, 900, 900]);
    // A read that works again without a change goes back to the quiet ceiling.
    assert_eq!(next_poll_secs(900, PollOutcome::Unchanged), 120);
}

#[test]
fn a_set_is_pending_while_any_check_runs_then_fails_on_any_failure_or_cancel() {
    assert_eq!(
        checks_verdict(&[check("build", "pass"), check("test", "pending")]),
        ChecksVerdict::Pending { done: 1, total: 2 }
    );
    // A failure while another still runs keeps the set pending.
    assert_eq!(
        checks_verdict(&[check("build", "fail"), check("test", "pending")]),
        ChecksVerdict::Pending { done: 1, total: 2 }
    );
    assert_eq!(
        checks_verdict(&[
            check("build", "fail"),
            check("lint", "cancel"),
            check("test", "pass")
        ]),
        ChecksVerdict::Failed {
            names: vec!["build".into(), "lint".into()]
        }
    );
    assert_eq!(
        checks_verdict(&[check("build", "pass"), check("docs", "skipping")]),
        ChecksVerdict::Passed { total: 2 }
    );
}

fn parse(yaml: &str) -> PipelineFileV1 {
    serde_yaml::from_str(yaml).unwrap()
}

fn codes(file: &PipelineFileV1) -> Vec<String> {
    file.validate()
        .into_iter()
        .chain(crate::pipeline_files::graph::validate_graph(file))
        .map(|violation| violation.code)
        .collect()
}

const AGENT: &str =
    "{id: coder, instructions: Code., agent: {transport: cli, backend: codex, model: gpt-5}}";

#[test]
fn a_wait_for_checks_must_follow_a_pull_request_and_links_to_actions_carry_no_artifact() {
    let lonely = parse(&format!(
        "schemaVersion: 1\nname: Ship\nagents:\n  - {AGENT}\nactions:\n  - {{id: commit, action: commit}}\n  - {{id: checks, action: wait_checks}}\nlinks:\n  - {{from: coder, to: commit, kind: forward}}\n  - {{from: commit, to: checks, kind: forward}}\ninput: {{delivery: [coder], trigger: {{kind: manual}}}}\n"
    ));
    assert!(
        codes(&lonely).contains(&"pipeline_file.wait_checks_without_pull_request".to_owned()),
        "{:?}",
        codes(&lonely)
    );
    let shipped = parse(&format!(
        "schemaVersion: 1\nname: Ship\nagents:\n  - {AGENT}\nactions:\n  - {{id: commit, action: commit}}\n  - {{id: pr, action: pull_request, baseBranch: main, linkedIssue: \"#12\"}}\n  - {{id: checks, action: wait_checks, timeoutMinutes: 30}}\nlinks:\n  - {{from: coder, to: commit, kind: forward}}\n  - {{from: commit, to: pr, kind: forward}}\n  - {{from: pr, to: checks, kind: forward}}\ninput: {{delivery: [coder], trigger: {{kind: manual}}}}\n"
    ));
    assert!(codes(&shipped).is_empty(), "{:?}", codes(&shipped));
    let graph = PipelineGraph::new(&shipped);
    assert_eq!(graph.len(), 4, "agents first, then the actions");
    assert_eq!(graph.id(0).as_str(), "coder");
    let typed = parse(&format!(
        "schemaVersion: 1\nname: Ship\nartifactTypes: [{{name: plan, format: text}}]\nagents:\n  - {AGENT}\nactions:\n  - {{id: commit, action: commit, timeoutMinutes: 5}}\nlinks:\n  - {{from: coder, to: commit, kind: forward, artifact: plan}}\ninput: {{delivery: [coder], trigger: {{kind: manual}}}}\n"
    ));
    let found = codes(&typed);
    assert!(
        found.contains(&"pipeline_file.action_link_invalid".to_owned()),
        "{found:?}"
    );
    assert!(
        found.contains(&"pipeline_file.action_option_unused".to_owned()),
        "{found:?}"
    );
}

#[test]
fn a_pipeline_standing_in_for_the_commit_action_declares_exactly_its_inputs() {
    let file = |inputs: &str| {
        parse(&format!(
            "schemaVersion: 1\nname: Commit\nagents:\n  - {AGENT}\ninput:\n  delivery: [coder]\n  trigger: {{kind: app_action, action: commit}}\n  inputs: {inputs}\n"
        ))
    };
    assert!(codes(&file("[executionFiles, patch, branch, suggestedMessage]")).is_empty());
    let missing = codes(&file("[executionFiles, patch, branch]"));
    assert!(
        missing.contains(&"pipeline_file.input_missing".to_owned()),
        "{missing:?}"
    );
    let unknown = codes(&file(
        "[executionFiles, patch, branch, suggestedMessage, author]",
    ));
    assert!(
        unknown.contains(&"pipeline_file.input_unknown".to_owned()),
        "{unknown:?}"
    );
    let repeated = codes(&file(
        "[executionFiles, patch, branch, suggestedMessage, patch]",
    ));
    assert!(
        repeated.contains(&"pipeline_file.input_name_invalid".to_owned())
            || repeated.contains(&"pipeline_file.input_duplicate".to_owned()),
        "{repeated:?}"
    );
}

#[test]
fn the_hook_correction_tells_the_agent_never_to_skip_the_hook_nor_commit() {
    let digest = crate::persistence_service::pipeline_loops::digest_for_hook(
        "pre-commit: TODO left in src/feature.txt",
    );
    let text = crate::pipeline_files::digest::render(&digest);
    assert!(
        text.contains("Do not skip the hook and do not commit."),
        "{text}"
    );
    assert!(text.contains("TODO left in src/feature.txt"), "{text}");
}

#[test]
fn an_action_needs_a_predecessor_and_a_commit_never_runs_beside_a_writer() {
    let orphan = parse(&format!(
        "schemaVersion: 1\nname: Ship\nagents:\n  - {AGENT}\nactions:\n  - {{id: commit, action: commit}}\ninput: {{delivery: [coder], trigger: {{kind: manual}}}}\n"
    ));
    assert!(codes(&orphan).contains(&"pipeline_file.action_without_predecessor".to_owned()));
    let beside = parse(
        "schemaVersion: 1\nname: Ship\nagents:\n  - {id: coder, instructions: Code., agent: {transport: cli, backend: codex, model: gpt-5}}\n  - {id: docs, instructions: Docs., agent: {transport: cli, backend: codex, model: gpt-5}, permissions: {writeFiles: {folders: [docs]}}}\nactions:\n  - {id: commit, action: commit}\nlinks:\n  - {from: coder, to: commit, kind: forward}\ninput: {delivery: [coder, docs], trigger: {kind: manual}}\n",
    );
    assert!(
        codes(&beside).contains(&"pipeline_file.commit_beside_writer".to_owned()),
        "{:?}",
        codes(&beside)
    );
    let ordered = parse(
        "schemaVersion: 1\nname: Ship\nagents:\n  - {id: coder, instructions: Code., agent: {transport: cli, backend: codex, model: gpt-5}}\n  - {id: docs, instructions: Docs., agent: {transport: cli, backend: codex, model: gpt-5}, permissions: {writeFiles: {folders: [docs]}}}\nactions:\n  - {id: commit, action: commit}\nlinks:\n  - {from: coder, to: docs, kind: forward}\n  - {from: docs, to: commit, kind: forward}\ninput: {delivery: [coder], trigger: {kind: manual}}\n",
    );
    assert!(codes(&ordered).is_empty(), "{:?}", codes(&ordered));
}

#[test]
fn adding_an_action_a_call_or_a_constellation_operation_needs_the_developer() {
    use crate::pipeline_files::access::{ApprovedAccessV1, access_changes, widens};
    let access = |yaml: &str| ApprovedAccessV1::of(&parse(yaml));
    let base = format!(
        "schemaVersion: 1\nname: Ship\nagents:\n  - {AGENT}\ninput: {{delivery: [coder], trigger: {{kind: manual}}}}\n"
    );
    let with_pr = format!(
        "schemaVersion: 1\nname: Ship\nagents:\n  - {AGENT}\nactions:\n  - {{id: pr, action: pull_request}}\nlinks:\n  - {{from: coder, to: pr, kind: forward}}\ninput: {{delivery: [coder], trigger: {{kind: manual}}}}\n"
    );
    assert!(widens(&access_changes(&access(&base), &access(&with_pr))));
    assert!(
        !widens(&access_changes(&access(&with_pr), &access(&base))),
        "removing narrows"
    );
    let caller = "schemaVersion: 1\nname: Ship\nagents:\n  - {id: coder, instructions: Code., agent: {transport: cli, backend: opencode, model: m}, calls: [{pipeline: helper}]}\ninput: {delivery: [coder], trigger: {kind: manual}}\n";
    let plain = "schemaVersion: 1\nname: Ship\nagents:\n  - {id: coder, instructions: Code., agent: {transport: cli, backend: opencode, model: m}}\ninput: {delivery: [coder], trigger: {kind: manual}}\n";
    assert!(widens(&access_changes(&access(plain), &access(caller))));
    let sky = |ops: &str| {
        format!(
            "schemaVersion: 1\nname: Ship\nagents:\n  - {{id: coder, instructions: Code., agent: {{transport: cli, backend: codex, model: m}}, permissions: {{sky: {{structureTypes: [component]{ops}}}}}}}\ninput: {{delivery: [coder], trigger: {{kind: manual}}}}\n"
        )
    };
    let ensure_only = sky(", structureOps: [ensure]");
    assert!(
        widens(&access_changes(&access(&ensure_only), &access(&sky("")))),
        "empty means all three"
    );
    assert!(!widens(&access_changes(
        &access(&sky("")),
        &access(&ensure_only)
    )));
}
