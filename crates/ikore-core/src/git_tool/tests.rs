use std::process::Command;
use std::sync::Arc;

use tempfile::TempDir;

use super::process::{HostBinary, resolve_host_binary_in_path, validate_executable_path};
use super::rules::{canonical_rules_json_and_sha256, validate_commit_rules};
use super::status::{inspect_with_explicit_binaries, parse_gh_auth_status, scrub_remote_url};
use super::{
    CommitRulesV1, SaveProjectGitRulesOutcome, SaveProjectGitRulesRequest, fixed_git_rules,
};
use crate::app_core::{AppCore, AppCoreDependencies, AppPaths};
use crate::llm::{CredentialStore, LlmError};
use crate::secret_redactor::SecretRedactor;

#[derive(Debug, Default)]
struct NoopCredentialStore;

impl CredentialStore for NoopCredentialStore {
    fn get(&self, _credential_ref: &str) -> Result<Option<String>, LlmError> {
        Ok(None)
    }
    fn set(&self, _credential_ref: &str, _secret: &str) -> Result<(), LlmError> {
        Ok(())
    }
    fn delete(&self, _credential_ref: &str) -> Result<bool, LlmError> {
        Ok(false)
    }
}

fn init_test_core() -> (TempDir, Arc<AppCore>) {
    let dir = TempDir::new().unwrap();
    let deps = AppCoreDependencies {
        credentials: Arc::new(NoopCredentialStore),
        ..AppCoreDependencies::default()
    };
    let core = AppCore::initialize_with_dependencies(
        AppPaths::from_data_dir(dir.path()),
        tokio::runtime::Handle::current(),
        deps,
    )
    .unwrap();
    (dir, core)
}

#[test]
fn rules_validate_field_by_field_including_regex_and_task_kinds() {
    let valid = CommitRulesV1::default();
    assert!(validate_commit_rules(&valid).is_empty());

    let mut invalid = CommitRulesV1::default();
    invalid.message.pattern = "[unclosed".into();
    invalid.message.types = vec!["feat".into()]; // Missing types used by Bug/Refactor/...
    invalid.message.subject_max_chars = 15;
    invalid.message.body_wrap = 300;
    invalid.limits.max_changed_lines = 0;
    invalid.limits.max_files = 0;
    invalid.paths.forbidden = Vec::new();
    invalid.branch.pattern = "bad/{unknown}".into();
    invalid.push.remote = "-bad".into();
    invalid.pull.remote = "https://remote".into();

    let errors = validate_commit_rules(&invalid);
    assert!(
        errors
            .iter()
            .any(|e| e.field == "message.pattern" && e.code == "invalid_regex")
    );
    assert!(errors.iter().any(|e| e.field == "message.subjectMaxChars"));
    assert!(errors.iter().any(|e| e.field == "message.bodyWrap"));
    assert!(errors.iter().any(|e| e.field == "limits.maxChangedLines"));
    assert!(errors.iter().any(|e| e.field == "limits.maxFiles"));
    assert!(errors.iter().any(|e| e.field == "paths.forbidden"));
    assert!(errors.iter().any(|e| e.field == "branch.pattern"));
    assert!(errors.iter().any(|e| e.field == "push.remote"));
    assert!(errors.iter().any(|e| e.field == "pull.remote"));
    assert!(
        errors
            .iter()
            .any(|e| e.field == "message.typeByTaskKind.Bug")
    );
    for error in &errors {
        assert!(
            !error.message.contains('`'),
            "backtick in {}",
            error.message
        );
    }
}

#[tokio::test]
async fn saving_rules_versions_hashes_and_deletes_with_project() {
    let (_dir, core) = init_test_core();
    let workspace = TempDir::new().unwrap();
    let project = core
        .persistence()
        .create_project(crate::persistence_service::CreateProjectRequest {
            workspace_path: workspace.path().to_string_lossy().into_owned(),
            name: Some("Git M1".into()),
        })
        .unwrap()
        .project;

    let initial = core
        .persistence()
        .get_project_git_rules(&project.id)
        .unwrap();
    assert_eq!(initial.version, 0);
    assert!(!initial.enabled, "git tool must be disabled by default");
    assert_eq!(initial.rules_sha256.len(), 64);

    let mut invalid = CommitRulesV1::default();
    invalid.message.pattern = "(".into();
    let outcome = core
        .persistence()
        .save_project_git_rules(SaveProjectGitRulesRequest {
            project_id: project.id.clone(),
            enabled: true,
            rules: invalid,
        })
        .unwrap();
    assert!(matches!(outcome, SaveProjectGitRulesOutcome::Invalid(_)));

    let mut custom = CommitRulesV1::default();
    custom.limits.max_changed_lines = 650;
    custom.limits.exclude_from_count.push("custom.lock".into());
    let (expected_json, expected_sha) = canonical_rules_json_and_sha256(&custom).unwrap();
    assert!(expected_json.contains("custom.lock"));

    let saved = match core
        .persistence()
        .save_project_git_rules(SaveProjectGitRulesRequest {
            project_id: project.id.clone(),
            enabled: true,
            rules: custom.clone(),
        })
        .unwrap()
    {
        SaveProjectGitRulesOutcome::Saved(rec) => *rec,
        other => panic!("expected saved record, got {other:?}"),
    };
    assert_eq!(saved.version, 1);
    assert!(saved.enabled);
    assert_eq!(saved.rules_sha256, expected_sha);

    let restored = core
        .persistence()
        .restore_default_project_git_rules(&project.id)
        .unwrap();
    assert_eq!(restored.version, 2);
    assert!(restored.enabled, "restore defaults keeps enabled state");
    assert_eq!(restored.rules, CommitRulesV1::default());

    let versions = core
        .persistence()
        .list_project_git_rule_versions(&project.id)
        .unwrap();
    assert_eq!(versions.len(), 2);

    let outcome = core
        .delete_project_permanently(&project.id, &project.name)
        .unwrap();
    assert!(outcome.deleted);
    let db = core.persistence().connection().unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM project_git_rules", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn canary_tokens_never_appear_in_remote_url_or_gh_auth_status() {
    let redactor = SecretRedactor::new().unwrap();
    let remote_canary = "ghp_CANARY0123456789SecretRemoteToken";
    let bare_url = format!("https://{remote_canary}@github.com/Nathan-dOS/Ikore.git");
    let userpass_url = format!("https://oauth2:{remote_canary}@github.com/Nathan-dOS/Ikore.git");

    let scrubbed_bare = scrub_remote_url(&bare_url, &redactor);
    let scrubbed_userpass = scrub_remote_url(&userpass_url, &redactor);
    assert!(!scrubbed_bare.contains(remote_canary));
    assert!(!scrubbed_userpass.contains(remote_canary));
    assert_eq!(scrubbed_bare, "https://***@github.com/Nathan-dOS/Ikore.git");
    assert_eq!(
        scrubbed_userpass,
        "https://***@github.com/Nathan-dOS/Ikore.git"
    );

    let gh_canary = "gho_CANARY0123456789GitHubCliToken";
    let pat_canary = "github_pat_CANARY0123456789PatValue";
    let fake_gh_output = format!(
        "github.com\n  ✓ Logged in to github.com account Nathan-dOS (keyring)\n  - Token: {gh_canary}\n  - Extra: {pat_canary}\n"
    );
    let parsed = parse_gh_auth_status(&fake_gh_output, true, &redactor);
    assert!(parsed.authenticated);
    assert_eq!(parsed.account.as_deref(), Some("Nathan-dOS"));
    assert!(!parsed.summary.contains(gh_canary));
    assert!(!parsed.summary.contains(pat_canary));
}

#[test]
fn wrapper_scripts_and_shortcuts_are_rejected_and_fixed_rules_have_no_backticks() {
    let dir = TempDir::new().unwrap();
    for ext in ["cmd", "bat", "ps1", "lnk"] {
        let wrapper = dir.path().join(format!("git.{ext}"));
        std::fs::write(&wrapper, "@echo off\n").unwrap();
        let err = validate_executable_path(&wrapper).unwrap_err();
        assert!(
            err.to_string().contains("Wrapper scripts"),
            "expected wrapper error for .{ext}, got: {err}"
        );
    }
    let path_err =
        resolve_host_binary_in_path(HostBinary::Git, dir.path().as_os_str()).unwrap_err();
    assert!(path_err.to_string().contains("Wrapper scripts"));

    for rule in fixed_git_rules() {
        assert!(!rule.title.contains('`'));
        assert!(!rule.description.contains('`'));
    }
}

#[tokio::test]
async fn inspect_git_status_reads_real_repo_without_writing_anything() {
    let repo_dir = TempDir::new().unwrap();
    assert!(
        Command::new("git")
            .args(["init", "-b", "feature/status-check"])
            .current_dir(repo_dir.path())
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.name", "QA Tester"])
            .current_dir(repo_dir.path())
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["config", "user.email", "qa@example.com"])
            .current_dir(repo_dir.path())
            .status()
            .unwrap()
            .success()
    );
    let canary = "ghp_CANARY9876543210NeverExpose";
    assert!(
        Command::new("git")
            .args([
                "remote",
                "add",
                "origin",
                &format!("https://oauth2:{canary}@github.com/Nathan-dOS/Ikore.git"),
            ])
            .current_dir(repo_dir.path())
            .status()
            .unwrap()
            .success()
    );

    let missing_gh = repo_dir.path().join("no-such-gh.exe");
    let status =
        inspect_with_explicit_binaries(repo_dir.path(), "origin", None, Some(&missing_gh)).await;

    assert!(status.git.available);
    assert!(status.git.sha256.as_ref().is_some_and(|s| s.len() == 64));
    assert!(status.in_git_repository);
    assert_eq!(
        status.current_branch.as_deref(),
        Some("feature/status-check")
    );
    assert_eq!(status.user_name.as_deref(), Some("QA Tester"));
    assert_eq!(status.user_email.as_deref(), Some("qa@example.com"));
    let serialized = serde_json::to_string(&status).unwrap();
    assert!(
        !serialized.contains(canary),
        "canary leaked into GitStatusV1"
    );
    assert_eq!(
        status.remote_url.as_deref(),
        Some("https://***@github.com/Nathan-dOS/Ikore.git")
    );
    assert!(!status.gh.available);
}

fn run_git_cmd(repo: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .expect("run git command");
    assert!(
        out.status.success(),
        "git {:?} failed: stdout={}, stderr={}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_real_repo_with_initial_files(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().unwrap();
    run_git_cmd(dir.path(), &["init", "-b", "main"]);
    run_git_cmd(dir.path(), &["config", "user.name", "QA Tester"]);
    run_git_cmd(dir.path(), &["config", "user.email", "qa@example.com"]);
    run_git_cmd(dir.path(), &["config", "core.autocrlf", "false"]);
    for (rel, body) in files {
        let full = dir.path().join(rel);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&full, body).unwrap();
    }
    run_git_cmd(dir.path(), &["add", "--all"]);
    run_git_cmd(dir.path(), &["commit", "-m", "chore: initial commit"]);
    dir
}

struct SeedTask<'a> {
    id: &'a str,
    position: i64,
    title: &'a str,
    kind: &'a str,
}

struct SeedArtifact<'a> {
    id: &'a str,
    rel_path: &'a str,
    content: &'a str,
    base_content: Option<&'a str>,
    stage: &'a str,
    job_id: &'a str,
    output_position: i64,
    task_ids: &'a [&'a str],
}

fn sha256_str(s: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn create_test_project(
    core: &AppCore,
    name: &str,
    repo_path: &std::path::Path,
) -> crate::persistence_service::Project {
    core.persistence()
        .create_project(crate::persistence_service::CreateProjectRequest {
            workspace_path: repo_path.to_string_lossy().into_owned(),
            name: Some(name.to_owned()),
        })
        .unwrap()
        .project
}

fn seed_done_pulsation_for_git(
    core: &AppCore,
    project_id: &str,
    pulsation_id: &str,
    feature_name: &str,
    completed_at: &str,
    tasks: &[SeedTask<'_>],
    artifacts: &[SeedArtifact<'_>],
) {
    use rusqlite::params;
    let db = core.persistence().connection().unwrap();
    db.execute(
        "INSERT INTO pulsations(id, project_id, feature_name, stage, status, created_at, updated_at, queue_sequence)
         VALUES (?1, ?2, ?3, 'Integrator', 'done', ?4, ?4, (SELECT COALESCE(MAX(queue_sequence),0)+1 FROM pulsations WHERE project_id=?2))",
        params![pulsation_id, project_id, feature_name, completed_at],
    )
    .unwrap();

    for t in tasks {
        let draft_json = serde_json::json!({
            "title": t.title,
            "kind": t.kind,
            "objective": format!("Implement {}", t.title),
            "acceptanceCriteria": [format!("Verify {}", t.title)],
        })
        .to_string();
        db.execute(
            "INSERT INTO work_tasks(id, project_id, revision, draft_json, state, completed_pulsation_id, created_at, updated_at)
             VALUES (?1, ?2, 1, ?3, 'done', ?4, ?5, ?5)",
            params![t.id, project_id, draft_json, pulsation_id, completed_at],
        )
        .unwrap();
        db.execute(
            "INSERT INTO pulsation_tasks(pulsation_id, task_id, revision, position) VALUES (?1, ?2, 1, ?3)",
            params![pulsation_id, t.id, t.position],
        )
        .unwrap();
    }

    let mut jobs_inserted = std::collections::BTreeSet::new();
    let mut task_job_positions: std::collections::BTreeMap<(&str, &str, &str), Vec<i64>> =
        std::collections::BTreeMap::new();
    let mut base_seen = std::collections::BTreeSet::new();

    for (idx, a) in artifacts.iter().enumerate() {
        if jobs_inserted.insert(a.job_id) {
            db.execute(
                "INSERT INTO jobs(id, pulsation_id, kind, status, created_at, updated_at, project_id, input_revision, generation, state_version, job_class, idempotency_key)
                 VALUES (?1, ?2, 'stage_run', 'done', ?3, ?3, ?4, 1, 1, 1, 'main', ?5)",
                params![a.job_id, pulsation_id, completed_at, project_id, format!("idem:{pulsation_id}:{}", a.job_id)],
            )
            .unwrap();
        }
        let desired_sha = sha256_str(a.content);
        let base_sha = a.base_content.map(sha256_str);
        db.execute(
            "INSERT INTO artifacts(
                id, pulsation_id, name, kind, relative_path, content_sha256, created_at, updated_at,
                content, producer_job_id, producer_stage, generation, input_revision,
                producer_state_version, output_position, acceptance, publication_state
             ) VALUES (?1, ?2, ?3, 'file', ?3, ?4, ?5, ?5, ?6, ?7, ?8, 1, 1, 1, ?9, 'accepted', 'applied')",
            params![
                a.id,
                pulsation_id,
                a.rel_path,
                desired_sha,
                completed_at,
                a.content,
                a.job_id,
                a.stage,
                a.output_position
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO artifact_publications(
                artifact_id, project_id, pulsation_id, relative_path, expected_sha256, desired_sha256, state, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'applied', ?7)",
            params![a.id, project_id, pulsation_id, a.rel_path, base_sha, desired_sha, completed_at],
        )
        .unwrap();

        let path_key = a.rel_path.to_ascii_lowercase();
        if base_seen.insert(path_key.clone()) {
            let (state, sha, text) = match a.base_content {
                Some(txt) => ("present", Some(sha256_str(txt)), Some(txt)),
                None => ("absent", None, None),
            };
            db.execute(
                "INSERT INTO pulsation_file_bases(
                    pulsation_id, path_key, relative_path, state, content_sha256, content, first_artifact_id, captured_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![pulsation_id, path_key, a.rel_path, state, sha, text, a.id, completed_at],
            )
            .unwrap();
        }
        for tid in a.task_ids {
            task_job_positions
                .entry((a.job_id, a.stage, *tid))
                .or_default()
                .push(a.output_position);
        }
        let _ = idx;
    }

    for ((job_id, stage, tid), positions) in task_job_positions {
        let ev_json = serde_json::json!({ "artifactPositions": positions }).to_string();
        db.execute(
            "INSERT INTO task_evidence(pulsation_id, job_id, generation, stage, task_id, evidence_json)
             VALUES (?1, ?2, 1, ?3, ?4, ?5)",
            params![pulsation_id, job_id, stage, tid, ev_json],
        )
        .unwrap();
    }
}

#[tokio::test]
async fn commit_plan_groups_tasks_merges_shared_file_preserves_dirty_worktree_and_builds_report() {
    let repo = init_real_repo_with_initial_files(&[
        ("README.md", "# Demo\n"),
        ("src/shared.rs", "pub fn shared() -> i32 { 1 }\n"),
        ("Cargo.lock", "lock = 1\n"),
    ]);
    // Local untracked worktree change must remain untouched across plumbing commits.
    std::fs::write(repo.path().join("dirty-local.txt"), "do not stage\n").unwrap();

    let (_dir, core) = init_test_core();
    let project = create_test_project(&core, "Git M2 Demo", repo.path());
    let rules_outcome = core
        .save_project_git_rules(SaveProjectGitRulesRequest {
            project_id: project.id.clone(),
            enabled: true,
            rules: CommitRulesV1::default(),
        })
        .unwrap();
    assert!(matches!(
        rules_outcome,
        SaveProjectGitRulesOutcome::Saved(_)
    ));

    seed_done_pulsation_for_git(
        &core,
        &project.id,
        "pulse-m2-001",
        "Task grouping and docs",
        "2026-11-26T01:00:00Z",
        &[
            SeedTask {
                id: "task-a",
                position: 1,
                title: "add shared parser",
                kind: "Feature",
            },
            SeedTask {
                id: "task-b",
                position: 2,
                title: "fix edge case in shared parser",
                kind: "Bug",
            },
            SeedTask {
                id: "task-c",
                position: 3,
                title: "extract helper module",
                kind: "Refactor",
            },
        ],
        &[
            SeedArtifact {
                id: "art-1",
                rel_path: "src/shared.rs",
                content: "pub fn shared() -> i32 { 42 }\n",
                base_content: Some("pub fn shared() -> i32 { 1 }\n"),
                stage: "Code",
                job_id: "job-code-1",
                output_position: 0,
                task_ids: &["task-a", "task-b"],
            },
            SeedArtifact {
                id: "art-2",
                rel_path: "tests/shared_test.rs",
                content: "#[test]\nfn shared_ok() { assert_eq!(42, 42); }\n",
                base_content: None,
                stage: "Test",
                job_id: "job-test-1",
                output_position: 1,
                task_ids: &["task-a"],
            },
            SeedArtifact {
                id: "art-3",
                rel_path: "Cargo.lock",
                content: "lock = 1\n+added\n",
                base_content: Some("lock = 1\n"),
                stage: "Code",
                job_id: "job-code-1",
                output_position: 2,
                task_ids: &["task-b"],
            },
            SeedArtifact {
                id: "art-4",
                rel_path: "src/helper.rs",
                content: "pub fn help() {}\n",
                base_content: None,
                stage: "Code",
                job_id: "job-code-2",
                output_position: 0,
                task_ids: &["task-c"],
            },
            SeedArtifact {
                id: "art-5",
                rel_path: "tests/helper_test.rs",
                content: "#[test]\nfn help_ok() {}\n",
                base_content: None,
                stage: "Test",
                job_id: "job-test-2",
                output_position: 1,
                task_ids: &["task-c"],
            },
            SeedArtifact {
                id: "art-6",
                rel_path: "docs/notes.md",
                content: "# Release notes\n",
                base_content: None,
                stage: "Integrator",
                job_id: "job-int-1",
                output_position: 0,
                task_ids: &[],
            },
        ],
    );

    let preview = core
        .preview_git_commit(&project.id, "pulse-m2-001")
        .await
        .unwrap();
    assert!(
        preview.plan.blocking_violations.is_empty(),
        "unexpected blocking violations: {:?}",
        preview.plan.blocking_violations
    );
    assert!(!preview.already_in_head);
    // T1 + T2 merged (shared file), T3 separate, trailing docs separate => 3 commits.
    assert_eq!(preview.plan.groups.len(), 3);
    assert_eq!(preview.plan.groups[0].task_ids, vec!["task-a", "task-b"]);
    assert_eq!(preview.plan.groups[1].task_ids, vec!["task-c"]);
    assert!(preview.plan.groups[2].task_ids.is_empty());
    assert_eq!(preview.plan.groups[2].commit_type, "docs");
    // Cargo.lock excluded from counted_files.
    assert!(!preview.plan.groups[0].paths.is_empty());
    assert_eq!(preview.plan.groups[0].counted_files, 2);

    // Simulate publication having written accepted artifacts to the workspace on disk, plus a dirty tracked edit.
    for (rel, body) in [
        ("src/shared.rs", "pub fn shared() -> i32 { 42 }\n"),
        (
            "tests/shared_test.rs",
            "#[test]\nfn shared_ok() { assert_eq!(42, 42); }\n",
        ),
        ("Cargo.lock", "lock = 1\n+added\n"),
        ("src/helper.rs", "pub fn help() {}\n"),
        ("tests/helper_test.rs", "#[test]\nfn help_ok() {}\n"),
        ("docs/notes.md", "# Release notes\n"),
    ] {
        let p = repo.path().join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, body).unwrap();
    }
    std::fs::write(repo.path().join("README.md"), "# Demo dirty local\n").unwrap();

    // Enqueue and execute via AppCore.
    {
        let db = core.persistence().connection().unwrap();
        super::queue::enqueue_done_pulsation_in_tx(
            &db,
            &project.id,
            "pulse-m2-001",
            "2026-11-26T01:00:00Z",
        )
        .unwrap();
    }
    let outcome = core
        .execute_git_commit(&project.id, "pulse-m2-001", None)
        .await
        .unwrap();
    assert_eq!(outcome.status, super::GitOperationStatus::Succeeded);
    let receipt = outcome.receipt.expect("commit receipt");
    assert_eq!(receipt.commits.len(), 3);
    assert!(receipt.branch.starts_with("ikore/pulse-m2-"));
    assert!(
        !receipt.commits[0]
            .message
            .to_ascii_lowercase()
            .contains("co-authored-by")
    );
    assert!(
        receipt.commits[0]
            .message
            .contains("Ikore-Pulsation: pulse-m2-001")
    );

    // Target branch has 3 new commits above main; main stayed at initial commit; dirty files preserved.
    let main_count = run_git_cmd(repo.path(), &["rev-list", "--count", "main"]);
    let branch_count = run_git_cmd(repo.path(), &["rev-list", "--count", &receipt.branch]);
    assert_eq!(main_count, "1");
    assert_eq!(branch_count, "4");
    assert_eq!(
        std::fs::read_to_string(repo.path().join("dirty-local.txt")).unwrap(),
        "do not stage\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("README.md")).unwrap(),
        "# Demo dirty local\n"
    );
    let porcelain = run_git_cmd(repo.path(), &["status", "--porcelain"]);
    assert!(
        porcelain
            .lines()
            .all(|l| l.starts_with("?? dirty-local.txt") || l.trim() == "M README.md"),
        "unexpected git status after plumbing commit: {porcelain}"
    );

    // Pulsation report includes commit metadata (#git-commit).
    let report = core
        .persistence()
        .build_pulsation_report("pulse-m2-001")
        .unwrap();
    let git_report = report
        .git_commit
        .as_ref()
        .expect("git_commit section in report");
    assert_eq!(git_report.branch, receipt.branch);
    let html = crate::reports::render_pulsation_report(&report);
    assert!(html.contains("id=\"git-commit\""));
}

#[tokio::test]
async fn f2_app_branch_commit_parks_another_queued_pulsation() {
    use crate::persistence_service::CreatePulsationRequest;
    let repo = init_real_repo_with_initial_files(&[("README.md", "before\n")]);
    let (_dir, core) = init_test_core();
    let project = create_test_project(&core, "Checkout change", repo.path());
    core.save_project_git_rules(SaveProjectGitRulesRequest {
        project_id: project.id.clone(),
        enabled: true,
        rules: CommitRulesV1::default(),
    })
    .unwrap();
    let id = "pulse-switch";
    let at = "2026-11-26T01:10:00Z";
    seed_done_pulsation_for_git(
        &core,
        &project.id,
        id,
        "Docs",
        at,
        &[],
        &[SeedArtifact {
            id: "art-doc",
            rel_path: "docs/update.md",
            content: "updated\n",
            base_content: None,
            stage: "Integrator",
            job_id: "job-doc",
            output_position: 0,
            task_ids: &[],
        }],
    );
    let s = core.persistence();
    super::queue::enqueue_done_pulsation_in_tx(&s.connection().unwrap(), &project.id, id, at)
        .unwrap();
    let next = s
        .create_pulsation(CreatePulsationRequest {
            project_id: project.id.clone(),
            feature_name: "Independent queued work".into(),
        })
        .unwrap()
        .pulsation;
    s.pin_checkout(&project.id, &next.id, true).unwrap();
    // Keep the app supervisor from starting the job during the real Git
    // subprocesses. The branch change must park even a deferred writer.
    let db = s.connection().unwrap();
    assert_eq!(
        db.execute(
            "UPDATE jobs SET available_at='2099-01-01T00:00:00Z'
        WHERE pulsation_id=?1 AND status='pending' AND kind='run_stage::Intake'",
            [&next.id]
        )
        .unwrap(),
        1
    );
    let result = core
        .execute_git_commit(&project.id, id, None)
        .await
        .unwrap();
    assert_eq!(
        result.status,
        super::GitOperationStatus::Succeeded,
        "{:?}",
        result.violations
    );
    assert_ne!(super::base::head(repo.path()).unwrap().branch, "main");
    let waiting:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM stage_failure_requests WHERE pulsation_id=?1 AND error_code='base_changed' AND allow_retry=1 AND decision IS NULL)",[&next.id],|r|r.get(0)).unwrap();
    assert!(
        waiting,
        "app branch switch left a pending writer without a decision"
    );
    let (checkpoint_id, state_version) = db
        .query_row(
            "SELECT id,state_version FROM checkpoints WHERE pulsation_id=?1 AND status='waiting'",
            [&next.id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    s.resolve_stage_failure(crate::persistence_service::ResolveStageFailureRequest {
        checkpoint_id,
        expected_state_version: state_version,
        decision: crate::persistence_service::StageFailureDecision::RetryStage,
        feedback: None,
    })
    .unwrap();
    assert_eq!(
        s.claim_next_pending_job()
            .unwrap()
            .unwrap()
            .0
            .pulsation_id
            .as_ref(),
        Some(&next.id)
    );
}

#[tokio::test]
async fn pipeline_commit_requires_developer_branch_switch() {
    let repo = init_real_repo_with_initial_files(&[("README.md", "before\n")]);
    let (_dir, core) = init_test_core();
    let project = create_test_project(&core, "Pipeline Git", repo.path());
    core.save_project_git_rules(SaveProjectGitRulesRequest {
        project_id: project.id.clone(),
        enabled: true,
        rules: CommitRulesV1::default(),
    })
    .unwrap();
    let id = "pulse-switch";
    let at = "2026-11-26T01:10:00Z";
    seed_done_pulsation_for_git(
        &core,
        &project.id,
        id,
        "Docs",
        at,
        &[],
        &[SeedArtifact {
            id: "art-doc",
            rel_path: "docs/update.md",
            content: "updated\n",
            base_content: None,
            stage: "Integrator",
            job_id: "job-doc",
            output_position: 0,
            task_ids: &[],
        }],
    );
    super::queue::enqueue_done_pulsation_in_tx(
        &core.persistence().connection().unwrap(),
        &project.id,
        id,
        at,
    )
    .unwrap();
    let branch = run_git_cmd(repo.path(), &["branch", "--show-current"]);
    let head = run_git_cmd(repo.path(), &["rev-parse", "HEAD"]);
    let outcome = super::admission::background(core.execute_git_commit(&project.id, id, None))
        .await
        .unwrap();
    assert_eq!(outcome.status, super::GitOperationStatus::Blocked);
    assert!(
        outcome
            .violations
            .iter()
            .any(|v| v.code == "branch_switch_required" && v.message.contains("ikore/")),
        "{:?}",
        outcome.violations
    );
    assert_eq!(
        run_git_cmd(repo.path(), &["branch", "--show-current"]),
        branch
    );
    assert_eq!(run_git_cmd(repo.path(), &["rev-parse", "HEAD"]), head);
}

#[tokio::test]
async fn commit_plan_respects_autocrlf_and_gitattributes_without_base_mismatch() {
    let repo = init_real_repo_with_initial_files(&[
        (".gitattributes", "* text=auto\n"),
        ("src/win.rs", "fn win() {\n    println!(\"ok\");\n}\n"),
    ]);
    run_git_cmd(repo.path(), &["config", "core.autocrlf", "true"]);

    let (_dir, core) = init_test_core();
    let project = create_test_project(&core, "Git CRLF Demo", repo.path());
    core.save_project_git_rules(SaveProjectGitRulesRequest {
        project_id: project.id.clone(),
        enabled: true,
        rules: CommitRulesV1::default(),
    })
    .unwrap();

    seed_done_pulsation_for_git(
        &core,
        &project.id,
        "pulse-crlf",
        "Windows line endings",
        "2026-11-26T01:10:00Z",
        &[SeedTask {
            id: "t-win",
            position: 1,
            title: "update win helper",
            kind: "Feature",
        }],
        &[
            SeedArtifact {
                id: "art-w1",
                rel_path: "src/win.rs",
                content: "fn win() {\r\n    println!(\"updated\");\r\n}\r\n",
                base_content: Some("fn win() {\r\n    println!(\"ok\");\r\n}\r\n"),
                stage: "Code",
                job_id: "job-w1",
                output_position: 0,
                task_ids: &["t-win"],
            },
            SeedArtifact {
                id: "art-w2",
                rel_path: "tests/win_test.rs",
                content: "#[test]\nfn ok() {}\n",
                base_content: None,
                stage: "Test",
                job_id: "job-w2",
                output_position: 1,
                task_ids: &["t-win"],
            },
        ],
    );
    {
        let db = core.persistence().connection().unwrap();
        super::queue::enqueue_done_pulsation_in_tx(
            &db,
            &project.id,
            "pulse-crlf",
            "2026-11-26T01:10:00Z",
        )
        .unwrap();
    }
    let outcome = core
        .execute_git_commit(&project.id, "pulse-crlf", None)
        .await
        .unwrap();
    assert_eq!(outcome.status, super::GitOperationStatus::Succeeded);
}

#[tokio::test]
async fn blocking_violations_and_secret_canary_leave_repository_untouched() {
    let repo = init_real_repo_with_initial_files(&[("README.md", "# Base\n")]);
    let head_before = run_git_cmd(repo.path(), &["rev-parse", "HEAD"]);
    let canary = "ghp_CANARY0123456789SecretInArtifact";

    let (_dir, core) = init_test_core();
    let project = create_test_project(&core, "Git Block Demo", repo.path());
    let mut rules = CommitRulesV1::default();
    rules.branch.mode = super::BranchMode::CurrentBranch; // points at protected "main"
    core.save_project_git_rules(SaveProjectGitRulesRequest {
        project_id: project.id.clone(),
        enabled: true,
        rules,
    })
    .unwrap();

    seed_done_pulsation_for_git(
        &core,
        &project.id,
        "pulse-blocked",
        "Blocked commit",
        "2026-11-26T01:20:00Z",
        &[SeedTask {
            id: "t-blk",
            position: 1,
            title: "touch code without tests",
            kind: "Feature",
        }],
        &[SeedArtifact {
            id: "art-blk",
            rel_path: "src/secret.rs",
            content: &format!("pub const TOKEN: &str = \"{canary}\";\n"),
            base_content: None,
            stage: "Code",
            job_id: "job-blk",
            output_position: 0,
            task_ids: &["t-blk"],
        }],
    );
    {
        let db = core.persistence().connection().unwrap();
        super::queue::enqueue_done_pulsation_in_tx(
            &db,
            &project.id,
            "pulse-blocked",
            "2026-11-26T01:20:00Z",
        )
        .unwrap();
    }

    let outcome = core
        .execute_git_commit(&project.id, "pulse-blocked", None)
        .await
        .unwrap();
    assert_eq!(outcome.status, super::GitOperationStatus::Blocked);
    let codes: std::collections::BTreeSet<&str> =
        outcome.violations.iter().map(|v| v.code.as_str()).collect();
    assert!(codes.contains("protected_branch"));
    assert!(codes.contains("missing_tests"));
    assert!(codes.contains("secret_detected"));
    let serialized = serde_json::to_string(&outcome).unwrap();
    assert!(
        !serialized.contains(canary),
        "secret canary leaked into outcome"
    );

    let head_after = run_git_cmd(repo.path(), &["rev-parse", "HEAD"]);
    assert_eq!(head_before, head_after);
    let ops = core.list_git_operations(&project.id, 10).unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].status, super::GitOperationStatus::Blocked);
}

#[tokio::test]
async fn p5_backfill_p6_already_in_head_p7_skip_and_g3_user_staged_preserved() {
    let already_src = "pub fn already() -> i32 { 7 }\n";
    let already_test_src = "#[test]\nfn already_ok() {}\n";
    let repo = init_real_repo_with_initial_files(&[
        ("src/already.rs", already_src),
        ("tests/already_test.rs", already_test_src),
        ("src/staged.rs", "pub fn staged() -> i32 { 0 }\n"),
    ]);

    let (_dir, core) = init_test_core();
    let project = create_test_project(&core, "Queue And P5/P6/P7", repo.path());

    // Two pulsations completed BEFORE enabling git tool (P5 backfill test).
    seed_done_pulsation_for_git(
        &core,
        &project.id,
        "pulse-order-1",
        "First done pulsation",
        "2026-11-26T00:01:00Z",
        &[SeedTask {
            id: "t-o1",
            position: 1,
            title: "first work",
            kind: "Feature",
        }],
        &[
            SeedArtifact {
                id: "art-o1",
                rel_path: "src/staged.rs",
                content: "pub fn staged() -> i32 { 1 }\n",
                base_content: Some("pub fn staged() -> i32 { 0 }\n"),
                stage: "Code",
                job_id: "job-o1",
                output_position: 0,
                task_ids: &["t-o1"],
            },
            SeedArtifact {
                id: "art-o1-t",
                rel_path: "tests/staged_test.rs",
                content: "#[test] fn t() {}\n",
                base_content: None,
                stage: "Test",
                job_id: "job-o1-t",
                output_position: 1,
                task_ids: &["t-o1"],
            },
        ],
    );
    seed_done_pulsation_for_git(
        &core,
        &project.id,
        "pulse-order-2",
        "Second already in head",
        "2026-11-26T00:02:00Z",
        &[SeedTask {
            id: "t-o2",
            position: 1,
            title: "already landed",
            kind: "Feature",
        }],
        &[
            SeedArtifact {
                id: "art-o2",
                rel_path: "src/already.rs",
                content: already_src,
                base_content: Some("pub fn old() -> i32 { 0 }\n"),
                stage: "Code",
                job_id: "job-o2",
                output_position: 0,
                task_ids: &["t-o2"],
            },
            SeedArtifact {
                id: "art-o2-t",
                rel_path: "tests/already_test.rs",
                content: already_test_src,
                base_content: None,
                stage: "Test",
                job_id: "job-o2-t",
                output_position: 1,
                task_ids: &["t-o2"],
            },
        ],
    );

    core.save_project_git_rules(SaveProjectGitRulesRequest {
        project_id: project.id.clone(),
        enabled: true,
        rules: CommitRulesV1::default(),
    })
    .unwrap();

    let queue = core.list_pulsation_commit_queue(&project.id).unwrap();
    assert_eq!(queue.len(), 2);
    assert_eq!(queue[0].pulsation_id, "pulse-order-1");
    assert_eq!(queue[1].pulsation_id, "pulse-order-2");

    // Out-of-order commit of second pulsation is blocked while first is pending.
    let ooo = core
        .execute_git_commit(&project.id, "pulse-order-2", None)
        .await
        .unwrap();
    assert_eq!(ooo.status, super::GitOperationStatus::Blocked);
    assert!(
        ooo.violations
            .iter()
            .any(|v| v.code == super::violation_codes::EARLIER_PULSATION_PENDING)
    );

    // G3 test: user stages a custom edit on src/staged.rs before committing pulse-order-1.
    std::fs::write(
        repo.path().join("src/staged.rs"),
        "pub fn staged() -> i32 { 999 }\n",
    )
    .unwrap();
    run_git_cmd(repo.path(), &["add", "src/staged.rs"]);
    let user_staged_blob = run_git_cmd(repo.path(), &["ls-files", "-s", "--", "src/staged.rs"]);

    let first_outcome = core
        .execute_git_commit(&project.id, "pulse-order-1", None)
        .await
        .unwrap();
    assert_eq!(first_outcome.status, super::GitOperationStatus::Succeeded);
    assert!(
        first_outcome
            .violations
            .iter()
            .any(|v| v.code == "index_modified_by_user")
    );
    // Developer's staged blob stayed untouched in real index.
    let index_after = run_git_cmd(repo.path(), &["ls-files", "-s", "--", "src/staged.rs"]);
    assert_eq!(user_staged_blob, index_after);

    // P6 test: second pulsation matches HEAD content -> marks skipped(already_in_head) without creating commits.
    let head_before_p2 = run_git_cmd(repo.path(), &["rev-parse", "HEAD"]);
    let second_outcome = core
        .execute_git_commit(&project.id, "pulse-order-2", None)
        .await
        .unwrap();
    assert_eq!(second_outcome.status, super::GitOperationStatus::Succeeded);
    assert!(second_outcome.skipped_already_in_head);
    let head_after = run_git_cmd(repo.path(), &["rev-parse", "HEAD"]);
    assert_eq!(head_before_p2, head_after);
    assert_eq!(
        core.persistence()
            .get_pulsation_commit_state("pulse-order-2")
            .unwrap()
            .as_deref(),
        Some("skipped")
    );

    // P7 skip test on a third pulsation.
    seed_done_pulsation_for_git(
        &core,
        &project.id,
        "pulse-order-3",
        "Skipped pulsation",
        "2026-11-26T00:03:00Z",
        &[],
        &[],
    );
    {
        let db = core.persistence().connection().unwrap();
        super::queue::enqueue_done_pulsation_in_tx(
            &db,
            &project.id,
            "pulse-order-3",
            "2026-11-26T00:03:00Z",
        )
        .unwrap();
    }
    let skipped = core
        .skip_pulsation_commit(super::SkipPulsationCommitRequest {
            project_id: project.id.clone(),
            pulsation_id: "pulse-order-3".into(),
            reason: "Landed manually upstream".into(),
        })
        .unwrap();
    assert_eq!(skipped.state, super::PulsationCommitQueueState::Skipped);
    assert_eq!(
        skipped.skip_reason.as_deref(),
        Some("Landed manually upstream")
    );
}

#[tokio::test]
async fn push_succeeds_with_upstream_blocks_protected_and_diverged_and_classifies_auth() {
    let bare = TempDir::new().unwrap();
    run_git_cmd(bare.path(), &["init", "--bare", "-b", "main"]);

    let repo = init_real_repo_with_initial_files(&[("README.md", "# Remote test\n")]);
    let bare_str = bare.path().to_string_lossy().replace('\\', "/");
    run_git_cmd(repo.path(), &["remote", "add", "origin", &bare_str]);
    run_git_cmd(repo.path(), &["push", "-u", "origin", "main"]);

    let (_dir, core) = init_test_core();
    let project = create_test_project(&core, "Push M3 Demo", repo.path());
    core.save_project_git_rules(SaveProjectGitRulesRequest {
        project_id: project.id.clone(),
        enabled: true,
        rules: CommitRulesV1::default(),
    })
    .unwrap();

    // Pushing from protected "main" is blocked.
    let blocked_main = core.execute_git_push(&project.id).await.unwrap();
    assert_eq!(blocked_main.status, super::GitOperationStatus::Blocked);
    assert!(
        blocked_main
            .violations
            .iter()
            .any(|v| v.code == super::violation_codes::PROTECTED_BRANCH)
    );

    // Switch to non-protected branch and push cleanly with upstream.
    run_git_cmd(repo.path(), &["switch", "-c", "feat/m3-push"]);
    std::fs::write(repo.path().join("README.md"), "# Feature push\n").unwrap();
    run_git_cmd(repo.path(), &["add", "README.md"]);
    run_git_cmd(repo.path(), &["commit", "-m", "feat: update readme"]);

    let ok_push = core.execute_git_push(&project.id).await.unwrap();
    assert_eq!(ok_push.status, super::GitOperationStatus::Succeeded);
    let receipt = ok_push.receipt.expect("push receipt");
    assert_eq!(receipt.branch, "feat/m3-push");
    assert!(receipt.set_upstream);
    let upstream = run_git_cmd(
        repo.path(),
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    );
    assert_eq!(upstream, "origin/feat/m3-push");

    // Advance origin/feat/m3-push from a second clone so local push is non-fast-forward.
    let writer = TempDir::new().unwrap();
    run_git_cmd(
        writer.path(),
        &["clone", "-b", "feat/m3-push", &bare_str, "."],
    );
    run_git_cmd(writer.path(), &["config", "user.name", "Other Dev"]);
    run_git_cmd(
        writer.path(),
        &["config", "user.email", "other@example.com"],
    );
    std::fs::write(writer.path().join("remote.txt"), "from remote\n").unwrap();
    run_git_cmd(writer.path(), &["add", "remote.txt"]);
    run_git_cmd(writer.path(), &["commit", "-m", "chore: remote commit"]);
    run_git_cmd(writer.path(), &["push", "origin", "feat/m3-push"]);

    std::fs::write(repo.path().join("local.txt"), "from local\n").unwrap();
    run_git_cmd(repo.path(), &["add", "local.txt"]);
    run_git_cmd(repo.path(), &["commit", "-m", "chore: local commit"]);

    let rejected = core.execute_git_push(&project.id).await.unwrap();
    assert_eq!(rejected.status, super::GitOperationStatus::Blocked);
    assert!(
        rejected
            .violations
            .iter()
            .any(|v| v.code == super::violation_codes::PUSH_REJECTED)
    );

    // Missing remote classification.
    run_git_cmd(repo.path(), &["remote", "remove", "origin"]);
    let no_remote = core.execute_git_push(&project.id).await.unwrap();
    assert_eq!(no_remote.status, super::GitOperationStatus::Blocked);
    assert!(
        no_remote
            .violations
            .iter()
            .any(|v| v.code == super::violation_codes::REMOTE_MISSING)
    );

    // Auth failure classifier unit assertions.
    assert!(super::push::is_auth_failure(
        "fatal: authentication failed for 'https://github.com/org/repo.git'"
    ));
    assert!(super::push::is_auth_failure(
        "fatal: could not read username for 'https://github.com': terminal prompts disabled"
    ));
}

#[tokio::test]
async fn pull_ff_only_enforces_guards_updates_baselines_and_reports_local_conflicts() {
    let bare = TempDir::new().unwrap();
    run_git_cmd(bare.path(), &["init", "--bare", "-b", "main"]);
    let bare_str = bare.path().to_string_lossy().replace('\\', "/");

    let repo = init_real_repo_with_initial_files(&[("tracked.txt", "v1\n")]);
    run_git_cmd(repo.path(), &["remote", "add", "origin", &bare_str]);
    run_git_cmd(repo.path(), &["switch", "-c", "feat/m3-pull"]);
    run_git_cmd(repo.path(), &["push", "-u", "origin", "feat/m3-pull"]);

    // Second clone advances feat/m3-pull with updated tracked.txt + added incoming.txt.
    let upstream = TempDir::new().unwrap();
    run_git_cmd(
        upstream.path(),
        &["clone", "-b", "feat/m3-pull", &bare_str, "."],
    );
    run_git_cmd(upstream.path(), &["config", "user.name", "Remote Dev"]);
    run_git_cmd(
        upstream.path(),
        &["config", "user.email", "remote@example.com"],
    );
    std::fs::write(upstream.path().join("tracked.txt"), "v2\n").unwrap();
    std::fs::write(upstream.path().join("incoming.txt"), "hello remote\n").unwrap();
    run_git_cmd(upstream.path(), &["add", "--all"]);
    run_git_cmd(upstream.path(), &["commit", "-m", "feat: incoming changes"]);
    run_git_cmd(upstream.path(), &["push", "origin", "feat/m3-pull"]);
    let remote_head = run_git_cmd(upstream.path(), &["rev-parse", "HEAD"]);

    let (_dir, core) = init_test_core();
    let project = create_test_project(&core, "Pull M3 Demo", repo.path());
    core.save_project_git_rules(SaveProjectGitRulesRequest {
        project_id: project.id.clone(),
        enabled: true,
        rules: CommitRulesV1::default(),
    })
    .unwrap();

    // Guard 1: active pulsation blocks pull.
    {
        let db = core.persistence().connection().unwrap();
        db.execute(
            "INSERT INTO pulsations(id, project_id, feature_name, stage, status, created_at, updated_at, queue_sequence)
             VALUES('p-active', ?1, 'Running pulse', 'Code', 'running', '2026-11-26T00:00:00Z', '2026-11-26T00:00:00Z', 1)",
            [&project.id],
        )
        .unwrap();
    }
    let blocked_pulse = core.execute_git_pull(&project.id).await.unwrap();
    assert_eq!(blocked_pulse.status, super::GitOperationStatus::Blocked);
    assert!(
        blocked_pulse
            .violations
            .iter()
            .any(|v| v.code == super::violation_codes::PULSATION_ACTIVE)
    );
    {
        let db = core.persistence().connection().unwrap();
        db.execute(
            "UPDATE pulsations SET status='done' WHERE id='p-active'",
            [],
        )
        .unwrap();
    }

    // Guard 2: another automation slot blocks pull unless ignore_slot_owner_id matches.
    {
        let db = core.persistence().connection().unwrap();
        db.execute(
            "INSERT INTO automation_slots(token, class, project_id, owner_id, acquired_at)
             VALUES('tok-pull', 'custom_step', ?1, 'run-step-1', '2026-11-26T00:00:00Z')",
            [&project.id],
        )
        .unwrap();
    }
    let blocked_auto = core.execute_git_pull(&project.id).await.unwrap();
    assert_eq!(blocked_auto.status, super::GitOperationStatus::Blocked);
    assert!(
        blocked_auto
            .violations
            .iter()
            .any(|v| v.code == super::violation_codes::AUTOMATION_RUNNING)
    );

    // Local dirty edit on tracked.txt blocks pull with affected path when self-authorized.
    std::fs::write(repo.path().join("tracked.txt"), "local uncommitted edit\n").unwrap();
    let conflict = super::execute_pull_for_project(
        core.persistence(),
        core.git_locks(),
        None,
        &project.id,
        Some("run-step-1"),
        None,
    )
    .await
    .unwrap();
    assert_eq!(conflict.status, super::GitOperationStatus::Blocked);
    assert!(conflict.violations.iter().any(|v| v.code
        == super::violation_codes::LOCAL_CHANGES_WOULD_BE_OVERWRITTEN
        && v.path.as_deref() == Some("tracked.txt")));

    // Restore clean working tree; self-authorized pull succeeds (--ff-only) and updates baselines + logs.
    run_git_cmd(repo.path(), &["checkout", "--", "tracked.txt"]);
    let ok_pull = super::execute_pull_for_project(
        core.persistence(),
        core.git_locks(),
        None,
        &project.id,
        Some("run-step-1"),
        None,
    )
    .await
    .unwrap();
    assert_eq!(ok_pull.status, super::GitOperationStatus::Succeeded);
    let receipt = ok_pull.receipt.expect("pull receipt");
    assert!(receipt.fast_forwarded);
    assert_eq!(
        run_git_cmd(repo.path(), &["rev-parse", "HEAD"]),
        remote_head
    );
    assert!(ok_pull.changed_paths.contains(&"tracked.txt".to_owned()));
    assert!(ok_pull.changed_paths.contains(&"incoming.txt".to_owned()));

    {
        let db = core.persistence().connection().unwrap();
        let baseline_sha: String = db
            .query_row(
                "SELECT content_sha256 FROM project_file_baselines WHERE project_id=?1 AND relative_path='incoming.txt'",
                [&project.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(baseline_sha, sha256_str("hello remote\n"));
        let log_count: i64 = db
            .query_row(
                "SELECT count(*) FROM logs WHERE project_id=?1",
                [&project.id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(log_count >= 1);
        db.execute("DELETE FROM automation_slots WHERE token='tok-pull'", [])
            .unwrap();
    }

    // Diverged commit on local vs remote triggers non_fast_forward.
    std::fs::write(upstream.path().join("remote-only.txt"), "r\n").unwrap();
    run_git_cmd(upstream.path(), &["add", "--all"]);
    run_git_cmd(upstream.path(), &["commit", "-m", "chore: diverge remote"]);
    run_git_cmd(upstream.path(), &["push", "origin", "feat/m3-pull"]);

    std::fs::write(repo.path().join("local-only.txt"), "l\n").unwrap();
    run_git_cmd(repo.path(), &["add", "--all"]);
    run_git_cmd(repo.path(), &["commit", "-m", "chore: diverge local"]);

    let nff = core.execute_git_pull(&project.id).await.unwrap();
    assert_eq!(nff.status, super::GitOperationStatus::Blocked);
    assert!(
        nff.violations
            .iter()
            .any(|v| v.code == super::violation_codes::NON_FAST_FORWARD)
    );
}

#[tokio::test]
async fn sky_publication_trailers_cover_all_four_bs_r14_cases_and_bind_only_after_update_ref() {
    use ikore_contracts::git_tool::BranchMode;
    use ikore_sky::git_branch::{PublicationReceipt, import_git_commit, issue_publication_id};

    let repo = init_real_repo_with_initial_files(&[("README.md", "# Sky BS-R14\n")]);
    let (_data_dir, core) = init_test_core();
    let project = create_test_project(&core, "Sky BS-R14 Project", repo.path());
    // Stay on the current branch (`main`) for deterministic receipt branch matching (`BS-R14`).
    let mut rules = CommitRulesV1::default();
    rules.branch.mode = BranchMode::CurrentBranch;
    rules.branch.protected.clear();
    core.save_project_git_rules(SaveProjectGitRulesRequest {
        project_id: project.id.clone(),
        enabled: true,
        rules,
    })
    .unwrap();

    let con_id = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
    let star_id = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";
    let note_rel = "observatory/billing/order.md";
    let meta_rel = format!("observatory/.sky/stars/{star_id}.md");
    let valid_note = format!(
        "\
---
type: component
id: {con_id}
title: Order billing
region: src/billing
---
## Purpose

Calculates order totals cleanly.

## Stars
"
    );
    let tombstone_meta = format!("tombstone {star_id} {con_id}\n");
    std::fs::create_dir_all(repo.path().join("observatory/billing")).unwrap();
    std::fs::create_dir_all(repo.path().join("observatory/.sky/stars")).unwrap();
    std::fs::write(
        repo.path().join("observatory/sky.toml"),
        "format_version = 1\n",
    )
    .unwrap();
    run_git_cmd(repo.path(), &["add", "observatory/sky.toml"]);
    run_git_cmd(repo.path(), &["commit", "-m", "chore: add sky manifest"]);

    // Case 1: Complete group contains note + tombstone matching receipt -> trailer appended once
    // and receipt bound strictly after `update-ref` succeeds (`BS-R14`, `4-Q81`).
    let base_1 = run_git_cmd(repo.path(), &["rev-parse", "HEAD"]);
    std::fs::write(repo.path().join(note_rel), &valid_note).unwrap();
    std::fs::write(repo.path().join(&meta_rel), &tombstone_meta).unwrap();
    let blob_note = run_git_cmd(
        repo.path(),
        &["hash-object", &format!("--path={note_rel}"), note_rel],
    );
    let blob_meta = run_git_cmd(
        repo.path(),
        &["hash-object", &format!("--path={meta_rel}"), &meta_rel],
    );
    let pub_1 = issue_publication_id();
    {
        let db = core.persistence().connection().unwrap();
        crate::sky_host::git_state::save_publication_receipt(
            &db,
            &PublicationReceipt {
                publication_id: pub_1.clone(),
                project_id: project.id.clone(),
                branch_ref: "main".to_owned(),
                base_oid: base_1.clone(),
                path_blobs: vec![
                    (note_rel.to_owned(), Some(blob_note.clone())),
                    (meta_rel.clone(), Some(blob_meta.clone())),
                ],
            },
        )
        .unwrap();
    }
    seed_done_pulsation_for_git(
        &core,
        &project.id,
        "pulse-bsr14-1",
        "Complete Sky publication",
        "2026-12-05T01:00:00Z",
        &[SeedTask {
            id: "t-c1",
            position: 1,
            title: "retire order star",
            kind: "Feature",
        }],
        &[
            SeedArtifact {
                id: "art-c1-note",
                rel_path: note_rel,
                content: &valid_note,
                base_content: None,
                stage: "Code",
                job_id: "job-c1",
                output_position: 0,
                task_ids: &["t-c1"],
            },
            SeedArtifact {
                id: "art-c1-meta",
                rel_path: &meta_rel,
                content: &tombstone_meta,
                base_content: None,
                stage: "Code",
                job_id: "job-c1",
                output_position: 1,
                task_ids: &["t-c1"],
            },
        ],
    );
    {
        let db = core.persistence().connection().unwrap();
        super::queue::enqueue_done_pulsation_in_tx(
            &db,
            &project.id,
            "pulse-bsr14-1",
            "2026-12-05T01:00:00Z",
        )
        .unwrap();
    }
    let out_1 = core
        .execute_git_commit(&project.id, "pulse-bsr14-1", None)
        .await
        .unwrap();
    assert_eq!(out_1.status, super::GitOperationStatus::Succeeded);
    let receipt_1 = out_1.receipt.expect("commit receipt 1");
    assert_eq!(receipt_1.commits.len(), 1);
    let commit_1_sha = &receipt_1.commits[0].sha;
    let commit_1_msg = run_git_cmd(repo.path(), &["show", "-s", "--format=%B", commit_1_sha]);
    let expected_trailer_1 = format!("Ikore-Publication: {pub_1}");
    assert_eq!(
        commit_1_msg.matches(&expected_trailer_1).count(),
        1,
        "complete group must receive trailer exactly once: {commit_1_msg}"
    );
    {
        let db = core.persistence().connection().unwrap();
        let (_, bound) = crate::sky_host::git_state::load_publication_receipt(&db, &pub_1)
            .unwrap()
            .unwrap();
        assert_eq!(bound.as_deref(), Some(commit_1_sha.as_str()));
    }

    // Case 2: Split across two commit groups (note in group 1, tombstone in group 2) -> group 1
    // gets NO trailer, group 2 gets trailer when candidate tree completes the receipt (`BS-R14`).
    let base_2 = run_git_cmd(repo.path(), &["rev-parse", "HEAD"]);
    let note_v2 = valid_note.replace("cleanly.", "deterministically.");
    let star_2 = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0D";
    let meta_2_rel = format!("observatory/.sky/stars/{star_2}.md");
    let meta_2 = format!("tombstone {star_2} {con_id}\n");
    std::fs::write(repo.path().join(note_rel), &note_v2).unwrap();
    std::fs::write(repo.path().join(&meta_2_rel), &meta_2).unwrap();
    let blob_note_2 = run_git_cmd(
        repo.path(),
        &["hash-object", &format!("--path={note_rel}"), note_rel],
    );
    let blob_meta_2 = run_git_cmd(
        repo.path(),
        &["hash-object", &format!("--path={meta_2_rel}"), &meta_2_rel],
    );
    let pub_2 = issue_publication_id();
    {
        let db = core.persistence().connection().unwrap();
        crate::sky_host::git_state::save_publication_receipt(
            &db,
            &PublicationReceipt {
                publication_id: pub_2.clone(),
                project_id: project.id.clone(),
                branch_ref: "main".to_owned(),
                base_oid: base_2,
                path_blobs: vec![
                    (note_rel.to_owned(), Some(blob_note_2)),
                    (meta_2_rel.clone(), Some(blob_meta_2)),
                ],
            },
        )
        .unwrap();
    }
    seed_done_pulsation_for_git(
        &core,
        &project.id,
        "pulse-bsr14-2",
        "Split Sky publication",
        "2026-12-05T02:00:00Z",
        &[
            SeedTask {
                id: "t-c2-a",
                position: 1,
                title: "update billing note",
                kind: "Feature",
            },
            SeedTask {
                id: "t-c2-b",
                position: 2,
                title: "retire second star",
                kind: "Feature",
            },
        ],
        &[
            SeedArtifact {
                id: "art-c2-note",
                rel_path: note_rel,
                content: &note_v2,
                base_content: Some(&valid_note),
                stage: "Code",
                job_id: "job-c2-a",
                output_position: 0,
                task_ids: &["t-c2-a"],
            },
            SeedArtifact {
                id: "art-c2-meta",
                rel_path: &meta_2_rel,
                content: &meta_2,
                base_content: None,
                stage: "Code",
                job_id: "job-c2-b",
                output_position: 0,
                task_ids: &["t-c2-b"],
            },
        ],
    );
    {
        let db = core.persistence().connection().unwrap();
        super::queue::enqueue_done_pulsation_in_tx(
            &db,
            &project.id,
            "pulse-bsr14-2",
            "2026-12-05T02:00:00Z",
        )
        .unwrap();
    }
    let out_2 = core
        .execute_git_commit(&project.id, "pulse-bsr14-2", None)
        .await
        .unwrap();
    assert_eq!(out_2.status, super::GitOperationStatus::Succeeded);
    let receipt_2 = out_2.receipt.expect("commit receipt 2");
    assert_eq!(receipt_2.commits.len(), 2);
    let msg_g1 = run_git_cmd(
        repo.path(),
        &["show", "-s", "--format=%B", &receipt_2.commits[0].sha],
    );
    let msg_g2 = run_git_cmd(
        repo.path(),
        &["show", "-s", "--format=%B", &receipt_2.commits[1].sha],
    );
    assert!(
        !msg_g1.contains(&pub_2),
        "group 1 missing tombstone must NOT receive trailer: {msg_g1}"
    );
    assert_eq!(
        msg_g2
            .matches(&format!("Ikore-Publication: {pub_2}"))
            .count(),
        1,
        "group 2 completing publication must receive trailer once: {msg_g2}"
    );

    // Case 3: Manual edit after publication causes blob to diverge -> NO trailer added and receipt
    // remains unbound (`BS-R14`).
    let base_3 = run_git_cmd(repo.path(), &["rev-parse", "HEAD"]);
    let note_v3_manual = note_v2.replace("deterministically.", "with manual override.");
    std::fs::write(repo.path().join(note_rel), &note_v3_manual).unwrap();
    let pub_3 = issue_publication_id();
    {
        let db = core.persistence().connection().unwrap();
        crate::sky_host::git_state::save_publication_receipt(
            &db,
            &PublicationReceipt {
                publication_id: pub_3.clone(),
                project_id: project.id.clone(),
                branch_ref: "main".to_owned(),
                base_oid: base_3,
                path_blobs: vec![(
                    note_rel.to_owned(),
                    Some("0000000000000000000000000000000000000000".to_owned()),
                )],
            },
        )
        .unwrap();
    }
    seed_done_pulsation_for_git(
        &core,
        &project.id,
        "pulse-bsr14-3",
        "Diverged manual edit",
        "2026-12-05T03:00:00Z",
        &[SeedTask {
            id: "t-c3",
            position: 1,
            title: "manual note edit",
            kind: "Feature",
        }],
        &[SeedArtifact {
            id: "art-c3-note",
            rel_path: note_rel,
            content: &note_v3_manual,
            base_content: Some(&note_v2),
            stage: "Code",
            job_id: "job-c3",
            output_position: 0,
            task_ids: &["t-c3"],
        }],
    );
    {
        let db = core.persistence().connection().unwrap();
        super::queue::enqueue_done_pulsation_in_tx(
            &db,
            &project.id,
            "pulse-bsr14-3",
            "2026-12-05T03:00:00Z",
        )
        .unwrap();
    }
    let out_3 = core
        .execute_git_commit(&project.id, "pulse-bsr14-3", None)
        .await
        .unwrap();
    assert_eq!(out_3.status, super::GitOperationStatus::Succeeded);
    let receipt_3 = out_3.receipt.expect("commit receipt 3");
    let msg_3 = run_git_cmd(
        repo.path(),
        &["show", "-s", "--format=%B", &receipt_3.commits[0].sha],
    );
    assert!(
        !msg_3.contains(&pub_3),
        "diverged blob must NOT receive publication trailer: {msg_3}"
    );
    {
        let db = core.persistence().connection().unwrap();
        let (_, bound) = crate::sky_host::git_state::load_publication_receipt(&db, &pub_3)
            .unwrap()
            .unwrap();
        assert!(bound.is_none(), "unqualified receipt must remain unbound");
    }

    // Case 4: External Git client uses `"Copy publication trailer"` (keeps HEAD and staging intact);
    // committing without pasting the trailer imports with empty declared publication IDs (`BS-R09`/`BS-R14`).
    let head_before_copy = run_git_cmd(repo.path(), &["rev-parse", "HEAD"]);
    let status_before_copy = run_git_cmd(repo.path(), &["status", "--porcelain"]);
    let copied = crate::sky_host::git_state::copy_publication_trailer_line(&pub_3).unwrap();
    assert_eq!(copied, format!("Ikore-Publication: {pub_3}"));
    assert_eq!(
        run_git_cmd(repo.path(), &["rev-parse", "HEAD"]),
        head_before_copy
    );
    assert_eq!(
        run_git_cmd(repo.path(), &["status", "--porcelain"]),
        status_before_copy
    );

    let note_v4_ext = note_v3_manual.replace("with manual override.", "from external client.");
    std::fs::write(repo.path().join(note_rel), &note_v4_ext).unwrap();
    run_git_cmd(repo.path(), &["add", note_rel]);
    run_git_cmd(repo.path(), &["commit", "-m", "External manual edit"]);
    let ext_report = import_git_commit(
        repo.path(),
        "External Dev",
        "External manual edit",
        &[note_rel.to_owned()],
    )
    .unwrap();
    assert_eq!(ext_report.git_author, "External Dev");
    assert!(ext_report.declared_publication_ids.is_empty());
}

#[tokio::test]
async fn git_tool_commit_on_watched_project_keeps_generation_and_preserves_token() {
    use std::time::{Duration, Instant};

    use ikore_contracts::git_tool::BranchMode;
    use ikore_sky::git_branch::SystemGit;
    use ikore_sky::index::open_sky_index;
    use ikore_sky::search::HostSearchContext;
    use ikore_sky::tools::{ExecutionId, ExecutorSkyPolicy, SkyCapability, StepRegistration};

    use crate::persistence_service::{ArchiveProjectRequest, OpenProjectRequest};
    use crate::sky_host::app::sky_app;
    use crate::sky_host::listener::StepBinding;

    let repo = init_real_repo_with_initial_files(&[
        ("observatory/sky.toml", "format_version = 1\n"),
        ("src/app.rs", "pub fn version() -> u32 { 1 }\n"),
    ]);
    let (_data_dir, core) = init_test_core();
    let project = create_test_project(&core, "Sky 4-Q94 Watched Commit", repo.path());
    let mut rules = CommitRulesV1::default();
    rules.branch.mode = BranchMode::CurrentBranch;
    rules.branch.protected.clear();
    core.save_project_git_rules(SaveProjectGitRulesRequest {
        project_id: project.id.clone(),
        enabled: true,
        rules,
    })
    .unwrap();

    // Opening the project starts its live `SkyGitHeadWatcher`; attaching Sky indexes `main` (`4-Q94`).
    core.persistence()
        .open_project(OpenProjectRequest {
            project_id: project.id.clone(),
        })
        .unwrap();
    let app = sky_app(core.persistence().database_path());
    assert!(
        app.is_head_watcher_active(&project.id),
        "open_project must start the live HEAD watcher for a Git repository"
    );
    app.ensure_project(&project.id, repo.path()).unwrap();

    let gen_before = open_sky_index(app.index_dir(), &project.id)
        .unwrap()
        .active_generation
        .expect("active generation before git_tool commit");
    assert_eq!(gen_before.branch_ref, "main");
    let head_before = run_git_cmd(repo.path(), &["rev-parse", "HEAD"]);
    assert_eq!(gen_before.head_oid, head_before);

    // Open a live E2 token pinned to `main`; an app-authored commit must keep it valid (`E2`, `4-Q94`).
    let exec_id = ExecutionId("pulsation:q94-watched-commit:serial".to_owned());
    let step_token = app
        .transport()
        .open_step(
            StepRegistration::own_project(exec_id.clone(), &project.id, 5, 5),
            StepBinding {
                context: HostSearchContext {
                    project_id: project.id.clone(),
                    branch_ref: "main".to_owned(),
                    head_oid: head_before.clone(),
                    execution_id: exec_id.0.clone(),
                    active_feature_constellation: None,
                    required_context_paths: Vec::new(),
                    active_stage_role: None,
                    stage_allowed_kinds: None,
                },
                policy: ExecutorSkyPolicy {
                    executor_id: "code".to_owned(),
                    host_context_only: false,
                    capabilities: vec![SkyCapability::ReadStar],
                    query_limit: 5,
                    proposal_limit: 5,
                },
            },
        )
        .unwrap();

    // Execute a real commit through `git_tool` (code + companion test to satisfy commit rules).
    let updated_src = "pub fn version() -> u32 { 2 }\n";
    let app_test = "#[test]\nfn version_is_two() { assert_eq!(2, 2); }\n";
    std::fs::write(repo.path().join("src/app.rs"), updated_src).unwrap();
    std::fs::create_dir_all(repo.path().join("tests")).unwrap();
    std::fs::write(repo.path().join("tests/app_test.rs"), app_test).unwrap();
    seed_done_pulsation_for_git(
        &core,
        &project.id,
        "pulse-q94-commit",
        "Bump app version",
        "2026-12-05T04:00:00Z",
        &[SeedTask {
            id: "t-q94",
            position: 1,
            title: "bump version to 2",
            kind: "Feature",
        }],
        &[
            SeedArtifact {
                id: "art-q94",
                rel_path: "src/app.rs",
                content: updated_src,
                base_content: Some("pub fn version() -> u32 { 1 }\n"),
                stage: "Code",
                job_id: "job-q94",
                output_position: 0,
                task_ids: &["t-q94"],
            },
            SeedArtifact {
                id: "art-q94-test",
                rel_path: "tests/app_test.rs",
                content: app_test,
                base_content: None,
                stage: "Test",
                job_id: "job-q94-test",
                output_position: 1,
                task_ids: &["t-q94"],
            },
        ],
    );
    {
        let db = core.persistence().connection().unwrap();
        super::queue::enqueue_done_pulsation_in_tx(
            &db,
            &project.id,
            "pulse-q94-commit",
            "2026-12-05T04:00:00Z",
        )
        .unwrap();
    }
    let commit_out = core
        .execute_git_commit(&project.id, "pulse-q94-commit", None)
        .await
        .unwrap();
    assert_eq!(
        commit_out.status,
        super::GitOperationStatus::Succeeded,
        "violations={:?}",
        commit_out.violations
    );
    let new_sha = commit_out
        .receipt
        .expect("git_tool commit receipt")
        .commits
        .first()
        .expect("at least one commit")
        .sha
        .clone();
    assert_ne!(new_sha, head_before);

    // Poll until the live HEAD watcher observes and reconciles the new commit SHA (no fixed sleep).
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if app.head_watcher_observed_oid(&project.id).as_deref() == Some(new_sha.as_str()) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "live HEAD watcher did not observe git_tool commit {new_sha} within 15s (observed={:?})",
            app.head_watcher_observed_oid(&project.id)
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Active generation MUST stay the same (no generation swap) and the E2 token MUST remain valid.
    let gen_after = open_sky_index(app.index_dir(), &project.id)
        .unwrap()
        .active_generation
        .expect("active generation after git_tool commit");
    assert_eq!(
        gen_after.seq, gen_before.seq,
        "git_tool commit must NOT swap the active Sky generation"
    );
    assert_eq!(
        app.transport()
            .tools()
            .binding(&project.id)
            .unwrap()
            .generation()
            .seq,
        gen_before.seq
    );
    assert!(
        app.transport()
            .authorize_step_token(&exec_id, &step_token.plaintext_token)
            .is_ok(),
        "git_tool commit must NOT revoke E2 step token"
    );
    assert!(
        app.head_watcher_notices(&project.id).is_empty(),
        "git_tool commit must NOT emit external-change notices: {:?}",
        app.head_watcher_notices(&project.id)
    );

    // Subsequent step-start HEAD consistency check also keeps the generation intact.
    app.ensure_head_consistent_for_step(&project.id, repo.path())
        .expect("step check after acknowledged app commit must succeed");
    assert!(
        app.verify_index_consistent_with_head(&project.id, repo.path(), &SystemGit)
            .is_ok()
    );
    let gen_after_step_check = open_sky_index(app.index_dir(), &project.id)
        .unwrap()
        .active_generation
        .expect("active generation after step check");
    assert_eq!(gen_after_step_check.seq, gen_before.seq);

    // Stop watcher and drain Sky background workers cleanly before TempDir teardown.
    core.persistence()
        .archive_project(ArchiveProjectRequest {
            project_id: project.id.clone(),
        })
        .unwrap();
    assert!(!app.is_head_watcher_active(&project.id));
    drop(app);
    core.shutdown().await;
}
