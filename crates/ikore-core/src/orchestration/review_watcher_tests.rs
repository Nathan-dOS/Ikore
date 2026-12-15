//! The checkout test relies on native overflow through the maintenance sink.
//! The same-branch test exercises that handler directly with a fixture ref.
use super::*;
use crate::events::{AppEventBus, MaintenanceWorkspaceEventSink};
use crate::persistence_service::{
    GetPulsationRuntimeSnapshotRequest, ResolveStageFailureRequest, StageFailureDecision,
};
use crate::workspace_service::{WorkspaceChangedEvent, WorkspaceEventSink, WorkspaceWatcher};
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const BOUND: Duration = Duration::from_secs(45);
const FILES: usize = 6_000;

struct Forward {
    sink: MaintenanceWorkspaceEventSink,
    seen: mpsc::Sender<String>,
    // Stall a single real delivery. The independent native callback keeps
    // collecting writes even on machines too slow to fill one 100 ms window.
    gate: Mutex<Option<mpsc::Receiver<()>>>,
}

impl WorkspaceEventSink for Forward {
    fn emit(&self, event: WorkspaceChangedEvent) {
        let path = event.relative_path.clone();
        self.sink.emit(event);
        let _ = self.seen.send(path.clone());
        if path == "gate.rs"
            && let Some(release) = self.gate.lock().unwrap().take()
        {
            let _ = release.recv_timeout(BOUND);
        }
    }
    fn overflow(&self) {
        self.sink.overflow();
        let _ = self.seen.send("overflow".into());
    }
}

fn watch(
    f: &Fixture,
    gate: Option<mpsc::Receiver<()>>,
) -> (WorkspaceWatcher, mpsc::Receiver<String>) {
    let (seen, rx) = mpsc::channel();
    let root = f.workspace.path().to_owned();
    let sink = MaintenanceWorkspaceEventSink::new(
        Arc::new(AppEventBus::default()),
        f.service.clone(),
        root.clone(),
    );
    let watcher = WorkspaceWatcher::start(
        root,
        Arc::new(Forward {
            sink,
            seen,
            gate: Mutex::new(gate),
        }),
    )
    .unwrap();
    (watcher, rx)
}

fn git(root: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .current_dir(root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("empty-test-config"))
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "core.hooksPath=disabled-hooks",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn pending(f: &Fixture) {
    f.service
        .connection()
        .unwrap()
        .execute("DELETE FROM checkout_bases", [])
        .unwrap();
    f.service
        .pin_checkout(&f.pulse.project_id, &f.pulse.id, true)
        .unwrap();
    f.accept(&f.output("advance", Some("owned.md"), "already applied\n"))
        .unwrap();
    f.service.reconcile_publications().unwrap();
    assert_eq!(
        f.count("jobs WHERE kind='run_stage::Test' AND status='pending'"),
        1
    );
    assert_eq!(f.count("stage_failure_requests"), 0);
}

fn verify_and_resume(f: &Fixture) {
    let snapshot = f
        .service
        .get_pulsation_runtime_snapshot(GetPulsationRuntimeSnapshotRequest {
            project_id: f.pulse.project_id.clone(),
        })
        .unwrap()
        .snapshot;
    assert_eq!(
        snapshot.failure_checkpoints.len(),
        1,
        "no visible decision for the pending writer"
    );
    let checkpoint = &snapshot.failure_checkpoints[0];
    assert_eq!(checkpoint.error_code, "base_changed");
    assert_eq!(checkpoint.pulsation_id, f.pulse.id);
    assert!(checkpoint.allow_retry);
    assert_eq!(f.state().status, PulsationStatus::Checkpoint);
    f.service
        .resolve_stage_failure(ResolveStageFailureRequest {
            checkpoint_id: checkpoint.checkpoint_id.clone(),
            expected_state_version: checkpoint.state_version,
            decision: StageFailureDecision::RetryStage,
            feedback: None,
        })
        .unwrap();
    assert_eq!(
        f.service.claim_next_pending_job().unwrap().unwrap().0.kind,
        "run_stage::Test"
    );
}

#[test]
fn f21_physical_checkout_overflow_parks_a_pending_writer() {
    let f = Fixture::new(PulsationStage::Code);
    let root = f.workspace.path();
    git(root, &["init", "-b", "main"]);
    fs::write(root.join("branch.txt"), "main").unwrap();
    git(root, &["add", "branch.txt"]);
    git(root, &["commit", "-m", "initial"]);
    git(root, &["checkout", "-b", "next"]);
    fs::write(root.join("branch.txt"), "next").unwrap();
    git(root, &["commit", "-am", "other"]);
    git(root, &["checkout", "main"]);
    pending(&f);
    let (release, gate) = mpsc::channel();
    let (watcher, rx) = watch(&f, Some(gate));
    fs::write(root.join("gate.rs"), "// first native event").unwrap();
    assert_eq!(rx.recv_timeout(BOUND).unwrap(), "gate.rs");
    let start = Instant::now();
    git(root, &["checkout", "next"]);
    assert_eq!(fs::read_to_string(root.join("branch.txt")).unwrap(), "next");
    std::thread::scope(|scope| {
        for thread in 0..4 {
            scope.spawn(move || {
                for i in (thread..FILES).step_by(4) {
                    fs::write(root.join(format!("burst-{i}.rs")), "// burst").unwrap();
                }
            });
        }
    });
    assert_eq!(f.count("stage_failure_requests"), 0);
    release.send(()).unwrap();
    let deadline = Instant::now() + BOUND;
    loop {
        if rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .expect("native overflow")
            == "overflow"
        {
            break;
        }
    }
    eprintln!(
        "physical checkout plus {FILES} files through native overflow and maintenance: {:?}",
        start.elapsed()
    );
    drop(watcher);
    verify_and_resume(&f);
}

#[test]
fn f21_native_build_events_never_reach_the_sink() {
    let f = Fixture::new(PulsationStage::Code);
    let root = f.workspace.path();
    let target = root.join("target/debug/deps");
    fs::create_dir_all(&target).unwrap();
    let (watcher, rx) = watch(&f, None);
    fs::write(root.join("before.rs"), "// marker").unwrap();
    assert_eq!(rx.recv_timeout(BOUND).unwrap(), "before.rs");
    for i in 0..512 {
        fs::write(target.join(format!("generated-{i}.rs")), "// generated").unwrap();
    }
    fs::write(root.join("zz-after.rs"), "// marker").unwrap();
    let deadline = Instant::now() + BOUND;
    loop {
        let path = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        if path == "zz-after.rs" {
            break;
        }
        assert_eq!(path, "before.rs", "build leaked into the sink");
    }
    drop(watcher);
    assert!(rx.try_iter().all(|p| p == "zz-after.rs"));
}

#[test]
fn f21_same_branch_advance_is_visible_to_the_panel() {
    let f = Fixture::new(PulsationStage::Code);
    let root = f.workspace.path();
    fs::create_dir_all(root.join(".git/refs/heads")).unwrap();
    fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let head = root.join(".git/refs/heads/main");
    fs::write(&head, "a".repeat(40)).unwrap();
    pending(&f);
    fs::write(&head, "b".repeat(40)).unwrap();
    let sink = MaintenanceWorkspaceEventSink::new(
        Arc::new(AppEventBus::default()),
        f.service.clone(),
        root.to_owned(),
    );
    sink.overflow();
    verify_and_resume(&f);
}
