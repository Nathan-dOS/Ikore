//! Only disposable repositories and local host fixtures are used.
use ikore_core::{
    git_tool::{GitProjectLocks, admission::Priority, base::State, locks, watch::Batcher},
    mediated_writes::Actor,
    persistence_service::{CreateProjectRequest, PersistenceService},
};
use std::{fs, path::PathBuf};
struct Repo {
    _d: tempfile::TempDir,
    path: PathBuf,
    p: String,
    s: PersistenceService,
}
fn repo() -> Repo {
    let d = tempfile::tempdir().expect("temp");
    let path = d.path().join("checkout");
    fs::create_dir_all(path.join(".git/refs/heads")).expect("refs");
    fs::write(path.join(".git/HEAD"), "ref: refs/heads/main\n").expect("head");
    fs::write(path.join(".git/refs/heads/main"), "a".repeat(40)).expect("main");
    let s = PersistenceService::initialize(&d.path().join("host-data")).expect("db");
    let p = s
        .create_project(CreateProjectRequest {
            workspace_path: path.to_string_lossy().into_owned(),
            name: None,
        })
        .expect("project")
        .project
        .id;
    Repo { _d: d, path, p, s }
}
impl Repo {
    fn pin(&self, id: &str, writes: bool) -> State {
        self.s.pin_checkout(&self.p, id, writes).expect("pin")
    }
    fn write(&self, id: &str, content: &str) {
        let actor = Actor::agent(id, "id", "Agent", "v1");
        let r = self
            .s
            .read_for_write(&self.p, &actor, "login.rs")
            .expect("read");
        assert_eq!(
            self.s
                .write_read_version(&self.p, &actor, &r, Some(content))
                .expect("write"),
            ikore_core::mediated_writes::Outcome::Applied
        );
    }
    fn switch(&self) {
        fs::write(self.path.join(".git/refs/heads/other"), "a".repeat(40)).expect("ref");
        fs::write(self.path.join(".git/HEAD"), "ref: refs/heads/other\n").expect("switch");
    }
    fn advance(&self) {
        fs::write(self.path.join(".git/refs/heads/main"), "b".repeat(40)).expect("pull");
    }
}
#[test]
fn checkout_burst() {
    let r = repo();
    r.write("writer", "before");
    let mut batch = Batcher::default();
    for n in 0..8000 {
        batch.push(0, &format!("src/{n}.rs"), "modify");
    }
    r.switch();
    fs::write(r.path.join(".git/index"), b"index").unwrap();
    fs::write(r.path.join("login.rs"), "other").unwrap();
    let burst = batch.poll(75).unwrap();
    assert!(burst.overflow && burst.events.is_empty());
    let snapshot = r.s.rescan_checkout(&r.p).unwrap();
    assert_eq!(snapshot.head.branch, "other");
    assert_eq!(snapshot.index_hash.unwrap().len(), 64);
    assert_eq!(snapshot.owned["login.rs"].as_ref().unwrap().len(), 64);
    assert_eq!(snapshot.changed, ["writer"]);
    assert_eq!(r.pin("writer", true), State::BaseChanged);
}
#[test]
fn cargo_build_noise() {
    let mut batch = Batcher::default();
    for i in 0..8000 {
        batch.push(0, &format!("target/debug/build/{i}/lib.rs"), "create");
    }
    assert!(batch.poll(500).is_none());
}
#[test]
fn self_write_is_exact() {
    let r = repo();
    r.write("writer", "from host");
    assert!(r.s.is_host_version(&r.p, "login.rs").unwrap());
    fs::write(r.path.join("login.rs"), "external").unwrap();
    assert!(!r.s.is_host_version(&r.p, "login.rs").unwrap());
}
#[test]
fn external_switch() {
    let r = repo();
    assert_eq!(r.pin("reader", false), State::Ready);
    assert_eq!(r.pin("writer", true), State::Ready);
    r.switch();
    assert_eq!(r.pin("writer", true), State::BaseChanged);
    assert_eq!(r.pin("reader", false), State::Ready);
}
#[test]
fn app_commit_stays_live() {
    let r = repo();
    assert_eq!(r.pin("writer", true), State::Ready);
    r.advance();
    r.s.acknowledge_checkout_commit(&r.p, "main", &"b".repeat(40))
        .unwrap();
    assert_eq!(r.pin("writer", true), State::Ready);
}
#[test]
fn same_branch_pull() {
    let r = repo();
    r.pin("reader", false);
    r.pin("writer", true);
    r.advance();
    let changes = r.s.rescan_checkout(&r.p).unwrap();
    assert_eq!(changes.changed, ["writer"]);
    assert_eq!(r.pin("reader", false), State::Ready);
}
#[test]
fn switch_waits_for_owners() {
    let r = repo();
    r.write("hold", "held");
    assert_eq!(r.s.checkout_owners(&r.p).unwrap(), ["hold"]);
    r.s.finish_writes(&r.p, "hold").unwrap();
    assert!(r.s.checkout_owners(&r.p).unwrap().is_empty());
}
#[test]
fn operation_blocks_writers() {
    let r = repo();
    assert_eq!(r.pin("resume", true), State::Ready);
    fs::create_dir(r.path.join(".git/rebase-apply")).unwrap();
    for id in ["new", "resume"] {
        let State::Stopped(reason) = r.pin(id, true) else {
            panic!("must refuse")
        };
        assert!(reason.contains("rebase") && reason.contains("Retry"));
    }
    assert_eq!(r.pin("reader", false), State::Ready);
    assert!(r.path.join(".git/rebase-apply").exists());
}
#[test]
fn changed_undo() {
    let r = repo();
    r.write("a", "first");
    r.s.finish_writes(&r.p, "a").unwrap();
    let a = r.s.preview_undo(&r.p, "a").unwrap();
    r.write("b", "second");
    assert!(r.s.undo_writes(&a).is_err());
    assert_eq!(
        fs::read_to_string(r.path.join("login.rs")).unwrap(),
        "second"
    );
    assert_ne!(r.s.preview_undo(&r.p, "a").unwrap(), a);
}
#[test]
fn changed_release() {
    let r = repo();
    r.write("a", "from agent");
    let prompt = || {
        r.s.release_prompt(&r.p, "a", ikore_core::mediated_writes::Liveness::Unknown)
            .unwrap()
    };
    let a = prompt();
    fs::write(r.path.join("login.rs"), "from editor").unwrap();
    assert!(r.s.confirm_release(&a).is_err());
    assert_ne!(prompt(), a);
    assert_eq!(r.s.checkout_owners(&r.p).unwrap(), ["a"]);
}
#[test]
fn commit_ownership() {
    let r = repo();
    r.write("one", "own");
    assert!(r.s.can_commit_path(&r.p, "one", "login.rs").unwrap());
    assert!(!r.s.can_commit_path(&r.p, "one", "foreign.rs").unwrap());
    assert!(!r.s.can_commit_path(&r.p, "other", "login.rs").unwrap());
    r.s.finish_writes(&r.p, "one").unwrap();
    assert!(r.s.can_commit_path(&r.p, "one", "login.rs").unwrap());
    r.write("two", "replacement");
    assert!(!r.s.can_commit_path(&r.p, "one", "login.rs").unwrap());
}
#[tokio::test(start_paused = true)]
async fn persistent_lock() {
    let d = tempfile::tempdir().unwrap();
    let lock = d.path().join("index.lock");
    fs::write(&lock, "held").unwrap();
    assert!(!locks::wait_for_status(d.path()).await);
    let alert = locks::first_alert().unwrap();
    assert_eq!(alert.path, lock);
    assert!(alert.message.contains("index.lock"));
    assert!(!locks::retry(&lock));
    assert_eq!(fs::read_to_string(lock).unwrap(), "held");
}
#[test]
fn project_deletion_preserves_git_lock() {
    let r = repo();
    let path = r.path.join(".git/index.lock");
    fs::write(&path, "operation in progress").unwrap();
    let failure = r.s.preview_project_deletion(&r.p).unwrap_err();
    assert!(failure.to_string().contains("Git index lock"), "{failure}");
    assert_eq!(fs::read_to_string(path).unwrap(), "operation in progress");
}
#[tokio::test]
async fn focused_first() {
    let q = GitProjectLocks::default().lock_for("repository");
    let slot = q.acquire(Priority::Requested).await;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut tasks = vec![];
    for i in 0..7 {
        let queue = q.clone();
        let tx = tx.clone();
        tasks.push(tokio::spawn(async move {
            let priority = if i == 6 {
                Priority::Focused
            } else {
                Priority::Background
            };
            let _slot = queue.acquire(priority).await;
            tx.send(i).expect("receiver");
        }));
        while q.waiting() <= i {
            tokio::task::yield_now().await;
        }
    }
    drop(slot);
    for expected in [6, 0, 1, 2, 3, 4, 5] {
        assert_eq!(rx.recv().await, Some(expected));
    }
    for task in tasks {
        task.await.unwrap();
    }
}
#[cfg(windows)]
#[test]
fn moved_root() {
    use ikore_core::workspace_service::{NoopWorkspaceEventSink, WorkspaceWatcher};
    use std::{sync::Arc, time::Duration};
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("repo");
    fs::create_dir(&root).unwrap();
    let watcher = WorkspaceWatcher::start(root.clone(), Arc::new(NoopWorkspaceEventSink)).unwrap();
    fs::rename(root, d.path().join("moved")).unwrap();
    assert!(watcher.wait_closed(Duration::from_secs(10)));
}
