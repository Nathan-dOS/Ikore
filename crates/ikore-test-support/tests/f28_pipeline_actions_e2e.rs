#![allow(
    clippy::unwrap_used,
    reason = "Test-only integration helpers fail immediately when fixture setup is invalid"
)]
//! Feature 28 Sublayer 3D end to end: the action nodes the host runs between agents (`N46`,
//! `N126`, `N127`). A real Git repository, with a local bare remote, and the official CLIs and
//! `gh` played by the `cli_fixture` binary on PATH. The clock is manual. No network, keyring or
//! real provider.

mod composition_support;

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use composition_support::SilentEvents;
use ikore_core::host::policy::JobOrigin;
use ikore_core::persistence_service::{CreateProjectRequest, PersistenceService};
use ikore_core::pipeline_files::execution::{
    ExecutionStatus, ExecutionTrigger, PipelineExecutionView, StartPipelineOutcome,
    StartPipelineRequest,
};
use ikore_core::pipeline_files::registry::{
    DefinitionChangeOutcome, SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest,
};
use ikore_core::terminals::TerminalService;
use ikore_test_support::{FixedEmbeddingGateway, FixedJitter, ManualClock, MemoryCredentialStore};
use tokio_util::sync::CancellationToken;

static PATH_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

struct PathRestore(Option<std::ffi::OsString>);

impl Drop for PathRestore {
    fn drop(&mut self) {
        // SAFETY: PATH_LOCK serializes every PATH mutation of this binary.
        unsafe {
            match &self.0 {
                Some(path) => std::env::set_var("PATH", path),
                None => std::env::remove_var("PATH"),
            }
        }
    }
}

struct Fixtures {
    _restore: PathRestore,
    _lock: std::sync::MutexGuard<'static, ()>,
    _directory: tempfile::TempDir,
}

impl Fixtures {
    fn install() -> Self {
        let lock = PATH_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let directory = tempfile::tempdir().unwrap();
        // Every CLI the host may look for is a fixture: none of the machine's own runs.
        for name in ["codex", "claude", "gemini", "opencode", "agy", "gh"] {
            std::fs::copy(
                env!("CARGO_BIN_EXE_cli_fixture"),
                directory
                    .path()
                    .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
            )
            .unwrap();
        }
        let original = std::env::var_os("PATH");
        let mut paths = vec![directory.path().to_path_buf()];
        if let Some(original) = &original {
            paths.extend(std::env::split_paths(original));
        }
        // SAFETY: PATH_LOCK is held, and PathRestore puts the value back.
        unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };
        Self {
            _directory: directory,
            _restore: PathRestore(original),
            _lock: lock,
        }
    }
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A repository on `branch` with one commit, its own identity and hooks folder.
fn repository(root: &Path, branch: &str) {
    git(root, &["init", "-q", "-b", branch]);
    git(root, &["config", "user.name", "Fixture Developer"]);
    git(root, &["config", "user.email", "developer@example.invalid"]);
    git(root, &["config", "core.hooksPath", ".git/hooks"]);
    std::fs::write(root.join("README.md"), "# Project\n").unwrap();
    git(root, &["add", "README.md"]);
    git(root, &["commit", "-q", "-m", "Initial commit"]);
}

struct Harness {
    clock: ManualClock,
    service: PersistenceService,
    project: String,
    runtime: Option<tokio::runtime::Runtime>,
    worker: Option<tokio::task::JoinHandle<()>>,
    stop: CancellationToken,
    _data: tempfile::TempDir,
    workspace: tempfile::TempDir,
}

impl Harness {
    fn new(prepare: impl FnOnce(&Path)) -> Self {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        prepare(workspace.path());
        let clock = ManualClock::new("2027-03-01T12:00:00Z".parse().unwrap());
        let service = PersistenceService::initialize_with_dependencies(
            data.path(),
            Arc::new(SilentEvents),
            Arc::new(MemoryCredentialStore::default()),
            Arc::new(FixedEmbeddingGateway::default()),
            Arc::new(clock.clone()),
            Arc::new(FixedJitter::new(1.0)),
            reqwest::Client::new(),
        )
        .unwrap();
        let project = service
            .create_project(CreateProjectRequest {
                workspace_path: workspace.path().to_string_lossy().into_owned(),
                name: Some("Actions".into()),
            })
            .unwrap()
            .project
            .id;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let terminals = TerminalService::new(
            service.database_path(),
            runtime.handle().clone(),
            Arc::new(SilentEvents),
        )
        .unwrap();
        service.attach_terminal_service(Arc::new(terminals));
        let stop = CancellationToken::new();
        let worker = {
            let service = service.clone();
            let stop = stop.clone();
            runtime.spawn(async move { service.run_job_worker_until(stop).await })
        };
        Self {
            _data: data,
            workspace,
            clock,
            service,
            project,
            runtime: Some(runtime),
            worker: Some(worker),
            stop,
        }
    }

    fn root(&self) -> &Path {
        self.workspace.path()
    }

    fn activate(&self, id: &str, yaml: &str) {
        let sha = match self
            .service
            .save_pipeline_definition(SavePipelineDefinitionRequest {
                project_id: self.project.clone(),
                pipeline_id: id.into(),
                yaml: yaml.into(),
                expected_sha256: None,
            })
            .unwrap()
        {
            SavePipelineDefinitionOutcome::Saved { definition } => {
                definition.content_sha256.unwrap()
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(
            self.service
                .activate_pipeline(&self.project, id, &sha)
                .unwrap(),
            DefinitionChangeOutcome::Applied
        );
    }

    fn start(&self, id: &str) -> String {
        match self
            .service
            .start_pipeline_execution(StartPipelineRequest {
                project_id: self.project.clone(),
                pipeline_id: id.into(),
                branch: None,
                trigger: ExecutionTrigger::Manual,
                origin: JobOrigin::Developer,
                input: Some("Ship the feature.".into()),
            })
            .unwrap()
        {
            StartPipelineOutcome::Started { execution_id, .. } => execution_id,
            other => panic!("{other:?}"),
        }
    }

    fn view(&self, execution: &str) -> PipelineExecutionView {
        self.service.pipeline_execution(execution).unwrap().unwrap()
    }

    fn wait_for(
        &self,
        execution: &str,
        what: &str,
        done: impl Fn(&PipelineExecutionView) -> bool,
    ) -> PipelineExecutionView {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let view = self.view(execution);
            if done(&view) {
                return view;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}: {view:#?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn progress(&self, execution: &str, agent: &str) -> Option<String> {
        self.view(execution)
            .nodes
            .iter()
            .rev()
            .find(|node| node.agent_id == agent)
            .and_then(|node| node.progress.clone())
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.stop.cancel();
        self.service.cancel_all_active_jobs();
        if let Some(runtime) = self.runtime.take() {
            if let Some(worker) = self.worker.take() {
                runtime.block_on(async {
                    let _ = tokio::time::timeout(Duration::from_secs(30), worker).await;
                });
            }
            runtime.shutdown_timeout(Duration::from_secs(10));
        }
    }
}

/// An author whose first draft the pre-commit hook refuses, then the commit node.
#[cfg(windows)]
const COMMITTER: &str = "\
schemaVersion: 1
name: Committer
agents:
  - id: author
    instructions: Write the feature. pipeline-step-fixture:commit-author
    agent: {transport: cli, backend: claude, model: haiku}
    permissions:
      readFiles: {folders: [src]}
      writeFiles: {folders: [src]}
    loop: {enabled: true, sessionMode: new_session, maxAutoRounds: 2}
actions:
  - {id: commit, action: commit}
links:
  - {from: author, to: commit, kind: forward}
input: {delivery: [author], trigger: {kind: manual}}
";

#[cfg(windows)]
const PRE_COMMIT: &str = "#!/bin/sh\nif git diff --cached | grep -q TODO; then\n  echo \"TODO left in the staged changes\" >&2\n  exit 1\nfi\n";

/// The author writes through the toolbox bridge, which these tests reach on Windows only, like
/// the 3A and 3B bridge tests.
#[cfg(windows)]
#[test]
fn a_commit_node_never_skips_a_failing_hook_and_commits_only_the_execution_files() {
    let _fixtures = Fixtures::install();
    let harness = Harness::new(|root| {
        repository(root, "feature");
        std::fs::create_dir_all(root.join("src")).unwrap();
        // Another author staged a note of their own: it stays staged and out of the commit.
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::write(root.join("notes/other.txt"), "someone else's work\n").unwrap();
        git(root, &["add", "notes/other.txt"]);
        let hook = root.join(".git/hooks/pre-commit");
        std::fs::write(&hook, PRE_COMMIT).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    });
    harness.activate("committer", COMMITTER);
    let execution = harness.start("committer");
    let view = harness.wait_for(&execution, "the end", |view| !view.status.is_active());
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    let commit_runs: Vec<_> = view
        .nodes
        .iter()
        .filter(|node| node.agent_id == "commit")
        .collect();
    assert_eq!(
        commit_runs.len(),
        2,
        "the hook refused the first attempt: {view:#?}"
    );
    assert!(
        commit_runs[0]
            .error
            .as_deref()
            .unwrap()
            .contains("TODO left in the staged changes")
    );
    let author_runs = view
        .nodes
        .iter()
        .filter(|node| node.agent_id == "author")
        .count();
    assert_eq!(author_runs, 2, "one correction round");
    let root = harness.root();
    assert_eq!(
        git(root, &["log", "-1", "--format=%s"]),
        "feat: add the feature"
    );
    assert_eq!(
        git(root, &["rev-list", "--count", "HEAD"]),
        "2",
        "one commit, never skipped"
    );
    assert_eq!(
        git(root, &["show", "--name-only", "--format=", "HEAD"]),
        "src/feature.txt"
    );
    assert_eq!(
        git(root, &["show", "HEAD:src/feature.txt"]),
        "feature: done"
    );
    assert_eq!(
        git(root, &["diff", "--cached", "--name-only"]),
        "notes/other.txt",
        "the other author's staged work stays staged"
    );
    assert!(
        git(root, &["status", "--porcelain", "--", "src"]).is_empty(),
        "the developer's index follows the commit"
    );
}

/// An agent, then a pull request and the wait for its checks.
const SHIPPER: &str = "\
schemaVersion: 1
name: Shipper
agents:
  - id: writer
    instructions: Describe the change. pipeline-step-fixture:text
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
actions:
  - {id: pr, action: pull_request, baseBranch: main, linkedIssue: \"#12\"}
  - {id: checks, action: wait_checks, timeoutMinutes: 60}
links:
  - {from: writer, to: pr, kind: forward}
  - {from: pr, to: checks, kind: forward}
input: {delivery: [writer], trigger: {kind: manual}}
";

fn shipping_repository(root: &Path, remote: &Path, checks: &str) {
    git(remote, &["init", "-q", "--bare"]);
    repository(root, "main");
    git(
        root,
        &["remote", "add", "origin", &remote.to_string_lossy()],
    );
    git(root, &["push", "-q", "-u", "origin", "main"]);
    git(root, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(root.join("feature.txt"), "done\n").unwrap();
    git(root, &["add", "feature.txt"]);
    git(root, &["commit", "-q", "-m", "Add the feature"]);
    std::fs::write(root.join(".git/fixture-gh-checks"), checks).unwrap();
}

fn enable_git(harness: &Harness) {
    harness
        .service
        .save_project_git_rules(ikore_core::git_tool::SaveProjectGitRulesRequest {
            project_id: harness.project.clone(),
            enabled: true,
            rules: ikore_core::git_tool::CommitRulesV1::default(),
        })
        .unwrap();
}

#[test]
fn a_pull_request_node_opens_it_and_the_wait_follows_its_checks_without_a_cli_slot() {
    let _fixtures = Fixtures::install();
    let remote = tempfile::tempdir().unwrap();
    let harness = Harness::new(|root| {
        shipping_repository(
            root,
            remote.path(),
            "[{\"name\":\"build\",\"bucket\":\"pending\"},{\"name\":\"test\",\"bucket\":\"pending\"}]\n\
             RATE_LIMIT\n\
             [{\"name\":\"build\",\"bucket\":\"pass\"},{\"name\":\"test\",\"bucket\":\"pending\"}]\n\
             [{\"name\":\"build\",\"bucket\":\"pass\"},{\"name\":\"test\",\"bucket\":\"pass\"}]",
        );
    });
    enable_git(&harness);
    harness.activate("shipper", SHIPPER);
    let execution = harness.start("shipper");
    harness.wait_for(&execution, "the first read", |view| {
        view.nodes.iter().any(|node| {
            node.agent_id == "checks"
                && node.progress.as_deref() == Some("waiting for checks (0 of 2)")
        })
    });
    // The wait holds no slot: no runtime slot names its run.
    let checks_run = harness
        .view(&execution)
        .nodes
        .iter()
        .rev()
        .find(|node| node.agent_id == "checks")
        .unwrap()
        .id
        .clone();
    let slots: i64 = rusqlite::Connection::open(harness.service.database_path())
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM runtime_slots WHERE instr(token, ?1) > 0",
            [&checks_run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(slots, 0);
    // The branch went to the remote and the pull request names the issue and the commit.
    git(
        remote.path(),
        &["rev-parse", "--verify", "refs/heads/feature"],
    );
    let body = std::fs::read_to_string(harness.root().join(".git/fixture-gh-body")).unwrap();
    assert!(body.contains("Closes #12"), "{body}");
    assert!(body.contains("Add the feature"), "{body}");
    let calls = std::fs::read_to_string(harness.root().join(".git/fixture-gh-calls")).unwrap();
    assert!(
        calls.contains("pr create --base main --head feature"),
        "{calls}"
    );
    // A minute later GitHub's rate limit answers: the last state stays, with a warning.
    harness.clock.advance(chrono::Duration::seconds(61));
    let view = harness.wait_for(&execution, "the rate limit", |view| {
        view.nodes
            .iter()
            .any(|node| node.agent_id == "checks" && node.warning.is_some())
    });
    let node = view
        .nodes
        .iter()
        .rev()
        .find(|node| node.agent_id == "checks")
        .unwrap();
    assert!(
        node.warning.as_deref().unwrap().contains("rate limit"),
        "{node:#?}"
    );
    assert_eq!(
        node.progress.as_deref(),
        Some("waiting for checks (0 of 2)")
    );
    // The failed read doubled the wait to 120 s: a minute later nothing is read.
    harness.clock.advance(chrono::Duration::seconds(61));
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(
        harness.progress(&execution, "checks").as_deref(),
        Some("waiting for checks (0 of 2)")
    );
    harness.clock.advance(chrono::Duration::seconds(60));
    harness.wait_for(&execution, "one check done", |view| {
        view.nodes.iter().any(|node| {
            node.agent_id == "checks"
                && node.progress.as_deref() == Some("waiting for checks (1 of 2)")
        })
    });
    harness.clock.advance(chrono::Duration::seconds(61));
    let view = harness.wait_for(&execution, "the end", |view| !view.status.is_active());
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    let pr = view
        .nodes
        .iter()
        .find(|node| node.agent_id == "pr")
        .unwrap();
    assert!(
        pr.output_text.as_deref().unwrap().contains("/pull/7"),
        "{pr:#?}"
    );
}

#[test]
fn a_failed_check_fails_the_wait_once_every_check_finished() {
    let _fixtures = Fixtures::install();
    let remote = tempfile::tempdir().unwrap();
    let harness = Harness::new(|root| {
        shipping_repository(
            root,
            remote.path(),
            "[{\"name\":\"build\",\"bucket\":\"fail\"},{\"name\":\"test\",\"bucket\":\"pending\"}]\n\
             [{\"name\":\"build\",\"bucket\":\"fail\"},{\"name\":\"test\",\"bucket\":\"pass\"}]",
        );
    });
    enable_git(&harness);
    harness.activate("shipper", SHIPPER);
    let execution = harness.start("shipper");
    harness.wait_for(&execution, "the first read", |view| {
        view.nodes.iter().any(|node| {
            node.agent_id == "checks"
                && node.progress.as_deref() == Some("waiting for checks (1 of 2)")
        })
    });
    assert_eq!(
        harness.view(&execution).status,
        ExecutionStatus::Running,
        "still pending"
    );
    harness.clock.advance(chrono::Duration::seconds(61));
    let view = harness.wait_for(&execution, "the end", |view| !view.status.is_active());
    assert_eq!(view.status, ExecutionStatus::Failed, "{view:#?}");
    assert!(
        view.error.as_deref().unwrap().contains("build"),
        "{view:#?}"
    );
}

/// The author, a note-taker that read its draft, then the commit.
#[cfg(windows)]
const COMMITTER_WITH_NOTES: &str = "\
schemaVersion: 1
name: Committer
agents:
  - id: author
    instructions: Write the feature. pipeline-step-fixture:commit-author
    agent: {transport: cli, backend: claude, model: haiku}
    permissions:
      readFiles: {folders: [src]}
      writeFiles: {folders: [src]}
    loop: {enabled: true, sessionMode: new_session, maxAutoRounds: 2}
  - id: notes
    instructions: Note what changed. pipeline-step-fixture:text
    agent: {transport: cli, backend: codex, model: gpt-5.6-luna}
actions:
  - {id: commit, action: commit}
links:
  - {from: author, to: notes, kind: forward}
  - {from: notes, to: commit, kind: forward}
input: {delivery: [author], trigger: {kind: manual}}
";

/// The author writes through the toolbox bridge, which these tests reach on Windows only, like
/// the 3A and 3B bridge tests.
#[cfg(windows)]
#[test]
fn what_came_between_the_author_and_a_refused_commit_runs_again_before_it() {
    let _fixtures = Fixtures::install();
    let harness = Harness::new(|root| {
        repository(root, "feature");
        std::fs::create_dir_all(root.join("src")).unwrap();
        let hook = root.join(".git/hooks/pre-commit");
        std::fs::write(&hook, PRE_COMMIT).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    });
    harness.activate("committer", COMMITTER_WITH_NOTES);
    let execution = harness.start("committer");
    let view = harness.wait_for(&execution, "the end", |view| !view.status.is_active());
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
    let runs = |agent: &str| {
        view.nodes
            .iter()
            .filter(|node| node.agent_id == agent)
            .count()
    };
    assert_eq!(
        (runs("author"), runs("notes"), runs("commit")),
        (2, 2, 2),
        "{view:#?}"
    );
    assert_eq!(
        git(harness.root(), &["show", "HEAD:src/feature.txt"]),
        "feature: done",
        "the commit waited for the correction and the notes on it"
    );
}

#[test]
fn a_wait_for_checks_pauses_resumes_and_stops_with_its_execution() {
    let _fixtures = Fixtures::install();
    let remote = tempfile::tempdir().unwrap();
    let harness = Harness::new(|root| {
        shipping_repository(
            root,
            remote.path(),
            "[{\"name\":\"build\",\"bucket\":\"pending\"}]",
        );
    });
    enable_git(&harness);
    harness.activate("shipper", SHIPPER);
    let execution = harness.start("shipper");
    harness.wait_for(&execution, "the first read", |view| {
        view.nodes.iter().any(|node| {
            node.agent_id == "checks"
                && node.progress.as_deref() == Some("waiting for checks (0 of 1)")
        })
    });
    harness
        .service
        .pause_pipeline_execution(&execution)
        .unwrap();
    harness.wait_for(&execution, "the pause", |view| {
        view.status == ExecutionStatus::Paused
    });
    harness
        .service
        .resume_pipeline_execution(&execution)
        .unwrap();
    harness.wait_for(&execution, "the resume", |view| {
        view.status == ExecutionStatus::Running
    });
    harness.service.stop_pipeline_execution(&execution).unwrap();
    let view = harness.wait_for(&execution, "the stop", |view| view.finished_at.is_some());
    assert_eq!(view.status, ExecutionStatus::Cancelled, "{view:#?}");
    let checks = view
        .nodes
        .iter()
        .rev()
        .find(|node| node.agent_id == "checks")
        .unwrap();
    assert_eq!(
        checks.status,
        ikore_core::pipeline_files::execution::NodeStatus::Cancelled
    );
}

#[test]
fn a_pull_request_without_checks_passes_after_three_reads() {
    let _fixtures = Fixtures::install();
    let remote = tempfile::tempdir().unwrap();
    let harness = Harness::new(|root| shipping_repository(root, remote.path(), "NO_CHECKS"));
    enable_git(&harness);
    harness.activate("shipper", SHIPPER);
    let execution = harness.start("shipper");
    harness.wait_for(&execution, "the first read", |view| {
        view.nodes.iter().any(|node| {
            node.agent_id == "checks"
                && node.progress.as_deref() == Some("waiting for checks (0 of 0)")
        })
    });
    harness.clock.advance(chrono::Duration::seconds(61));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        harness.view(&execution).status.is_active(),
        "two reads are not enough"
    );
    harness.clock.advance(chrono::Duration::seconds(121));
    let view = harness.wait_for(&execution, "the end", |view| !view.status.is_active());
    assert_eq!(view.status, ExecutionStatus::Completed, "{view:#?}");
}
