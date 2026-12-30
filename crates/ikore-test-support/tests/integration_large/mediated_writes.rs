//! F28 host-level tests. No user checkout, credentials, network or CLI provider.
use ikore_core::{
    mediated_writes::{Actor, Liveness, Outcome, Rollback},
    persistence_service::{CreateProjectRequest, PersistenceService},
};
use std::{
    fs,
    path::PathBuf,
    sync::{
        Barrier,
        atomic::{AtomicBool, Ordering},
    },
};

struct Project {
    root: PathBuf,
    db: PersistenceService,
    id: String,
    name: String,
    dir: tempfile::TempDir,
}
fn project() -> Project {
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path().join("repo");
    fs::create_dir(&root).expect("workspace");
    let db = PersistenceService::initialize(dir.path()).expect("service");
    let p = db
        .create_project(CreateProjectRequest {
            workspace_path: root.to_string_lossy().into_owned(),
            name: None,
        })
        .expect("register")
        .project;
    Project {
        dir,
        root,
        db,
        id: p.id,
        name: p.name,
    }
}
fn agent(id: &str) -> Actor {
    Actor::agent(id, "reviewer", "Review", "v2")
}
impl Project {
    fn put(&self, run: &str, path: &str, text: &str) -> Outcome {
        let a = agent(run);
        let receipt = self.db.read_for_write(&self.id, &a, path).expect("read");
        self.db
            .write_read_version(&self.id, &a, &receipt, Some(text))
            .expect("write")
    }
    fn write(&self, run: &str, path: &str, text: &str) {
        assert_eq!(self.put(run, path, text), Outcome::Applied);
    }
}
#[test]
fn receipt_is_bound() {
    let p = project();
    let receipt = p.db.read_for_write(&p.id, &agent("a"), "login.rs").unwrap();
    for other in [agent("b"), Actor::agent("a", "dev", "Dev", "v1")] {
        assert!(
            p.db.write_read_version(&p.id, &other, &receipt, Some("bad"))
                .is_err()
        );
    }
    assert!(!p.root.join("login.rs").exists());
}
#[test]
fn stale_version() {
    let p = project();
    let a = agent("a");
    for path in ["../other", ".git/config", "file:stream", "REVIEW.md"] {
        assert!(p.db.read_for_write(&p.id, &a, path).is_err());
    }
    let r = p.db.read_for_write(&p.id, &a, "login.rs").unwrap();
    fs::write(p.root.join("login.rs"), "human").unwrap();
    assert!(
        p.db.write_read_version(&p.id, &a, &r, Some("oops"))
            .is_err()
    );
    let r = p.db.read_for_write(&p.id, &a, "login.rs").unwrap();
    fs::write(p.root.join("login.rs"), "human edit").unwrap();
    assert!(p.db.write_read_version(&p.id, &a, &r, None).is_err());
    assert_eq!(
        fs::read_to_string(p.root.join("login.rs")).unwrap(),
        "human edit"
    );
}
#[test]
fn reader_sees_whole_versions() {
    let p = project();
    let old = "A".repeat(64 * 1024);
    let new = "B".repeat(64 * 1024);
    p.write("a", "login.rs", &old);
    let barrier = Barrier::new(2);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut samples = 0;
            barrier.wait();
            while !done.load(Ordering::Acquire) && samples < 100_000 {
                let bytes = fs::read(p.root.join("login.rs")).unwrap();
                assert!(bytes == old.as_bytes() || bytes == new.as_bytes());
                samples += 1;
            }
            samples
        });
        barrier.wait();
        for _ in 0..6 {
            p.write("a", "login.rs", &new);
            p.write("a", "login.rs", &old);
        }
        done.store(true, Ordering::Release);
        assert!(reader.join().unwrap() > 1);
    });
}
#[test]
fn waiting_order() {
    let p = project();
    p.write("a", "one", "a");
    for run in ["b", "c"] {
        assert!(matches!(p.put(run, "one", run), Outcome::Waiting(_)));
    }
    let queue = p.db.write_queue(&p.id).unwrap();
    assert_eq!(
        queue
            .iter()
            .map(|w| w.execution.as_str())
            .collect::<Vec<_>>(),
        ["b", "c"]
    );
    p.db.finish_writes(&p.id, "a").unwrap();
    assert!(matches!(p.put("c", "one", "c"), Outcome::Waiting(_)));
    p.write("b", "one", "b");
    p.db.finish_writes(&p.id, "b").unwrap();
    p.write("c", "one", "c");
}
#[test]
fn pause_on_cycle() {
    let p = project();
    p.write("a", "one", "a");
    p.write("b", "two", "b");
    assert!(matches!(p.put("a", "two", "a"), Outcome::Waiting(_)));
    assert!(matches!(p.put("b", "one", "b"), Outcome::Paused(_)));
    let visible = p.db.write_queue(&p.id).unwrap();
    assert!(
        visible
            .iter()
            .any(|w| w.execution == "b" && w.paused && w.blockers == ["a"])
    );
    assert!(matches!(p.put("b", "three", "b"), Outcome::Paused(_)));
    assert!(!p.root.join("three").exists());
    p.db.finish_writes(&p.id, "a").unwrap();
    p.db.resume_writes(&p.id, "b").unwrap();
    p.write("b", "one", "b");
}
#[test]
fn checkpoint_keeps_owner() {
    let mut p = project();
    p.write("a", "one", "a");
    p.db = PersistenceService::initialize(p.dir.path()).unwrap();
    for state in [Liveness::Unknown, Liveness::ProvenDead] {
        let preview = p.db.release_prompt(&p.id, "a", state).unwrap();
        assert_eq!(preview.files.len(), 1);
        assert!(matches!(p.put("b", "one", "b"), Outcome::Waiting(_)));
    }
}
#[test]
fn release_needs_current_diff() {
    let p = project();
    p.write("a", "login.rs", "from agent");
    let preview = p.db.release_prompt(&p.id, "a", Liveness::Unknown).unwrap();
    assert!(preview.question.contains("login.rs") && preview.question.contains('a'));
    assert!(preview.files[0].after.as_deref() == Some("from agent"));
    p.write("a", "login.rs", "changed");
    assert!(p.db.confirm_release(&preview).is_err());
    assert!(matches!(p.put("b", "login.rs", "new"), Outcome::Waiting(_)));
}
#[test]
fn revoked_writer() {
    let p = project();
    p.write("a", "login.rs", "agent");
    let r = p.db.read_for_write(&p.id, &agent("a"), "login.rs").unwrap();
    let prompt = p.db.release_prompt(&p.id, "a", Liveness::Unknown).unwrap();
    p.db.confirm_release(&prompt).unwrap();
    p.write("b", "login.rs", "other");
    assert!(
        p.db.write_read_version(&p.id, &agent("a"), &r, Some("oops"))
            .is_err()
    );
    assert!(p.db.read_for_write(&p.id, &agent("a"), "new.rs").is_err());
}
#[test]
fn durable_history() {
    let p = project();
    fs::write(p.root.join("one"), "prior\n").unwrap();
    p.write("a", "one", "after\n");
    let db = PersistenceService::initialize(p.dir.path()).unwrap();
    let rows = db.write_history(&p.id, "a").unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.writer, agent("a"));
    assert_eq!(row.path, "one");
    assert_eq!(row.before.as_deref(), Some("prior\n"));
    assert_eq!(row.after.as_deref(), Some("after\n"));
    assert_ne!(row.before_hash, row.after_hash);
    assert!(!row.at.is_empty());
    let files = db.preview_undo(&p.id, "a").unwrap();
    assert_eq!(
        files.files[0].authors.as_ref().unwrap(),
        &[agent("a").author]
    );
}
#[test]
fn cancel_then_undo() {
    let p = project();
    fs::write(p.root.join("one"), "base").unwrap();
    p.write("a", "one", "agent");
    p.write("a", "two", "created");
    p.db.finish_writes(&p.id, "a").unwrap();
    let preview = p.db.preview_undo(&p.id, "a").unwrap();
    assert_eq!(preview.files.len(), 2);
    assert!(
        preview
            .files
            .iter()
            .all(|f| f.rollback == Rollback::KnownRollback)
    );
    assert_eq!(fs::read_to_string(p.root.join("one")).unwrap(), "agent");
    p.db.undo_writes(&preview).unwrap();
    assert_eq!(fs::read_to_string(p.root.join("one")).unwrap(), "base");
    assert!(!p.root.join("two").exists());
}
#[test]
fn undo_checks_again() {
    let p = project();
    p.write("a", "one", "agent");
    p.write("a", "two", "created");
    p.db.finish_writes(&p.id, "a").unwrap();
    let preview = p.db.preview_undo(&p.id, "a").unwrap();
    fs::write(p.root.join("two"), "human").unwrap();
    assert!(p.db.undo_writes(&preview).is_err());
    assert!(p.root.join("one").exists());
    assert_eq!(fs::read_to_string(p.root.join("two")).unwrap(), "human");
    let fresh = p.db.preview_undo(&p.id, "a").unwrap();
    assert!(
        fresh
            .files
            .iter()
            .any(|f| f.path == "two" && f.rollback == Rollback::Unknown)
    );
}
#[test]
fn deletion_lists_owners() {
    let p = project();
    p.write("exec-one", "one", "a");
    p.write("exec-two", "two", "b");
    let err =
        p.db.delete_project_permanently(&p.id, &p.name)
            .err()
            .unwrap()
            .to_string();
    assert!(
        err.contains("exec-one") && err.contains("exec-two"),
        "{err}"
    );
    assert!(p.root.join("one").exists() && p.root.join("two").exists());
    assert_eq!(p.db.pending_project_deletion_count().unwrap(), 0);
}
#[test]
fn extended_paths() {
    let p = project();
    let path = format!("{}login.rs", "longdir/".repeat(36));
    p.write("a", &path, "new");
    let target = p.root.canonicalize().unwrap().join(&path);
    #[cfg(windows)]
    assert!(target.to_string_lossy().starts_with(r"\\?\"));
    assert_eq!(fs::read_to_string(target).unwrap(), "new");
}
fn readonly(path: &std::path::Path) {
    let mut perm = fs::metadata(path).expect("metadata").permissions();
    perm.set_readonly(true);
    fs::set_permissions(path, perm).expect("readonly");
}
#[test]
fn replace_read_only() {
    let p = project();
    p.write("a", "one", "old");
    readonly(&p.root.join("one"));
    p.write("a", "one", "new");
    assert_eq!(fs::read_to_string(p.root.join("one")).unwrap(), "new");
}
#[test]
fn hard_link_keeps_permissions() {
    let p = project();
    let first = p.root.join("one");
    let second = p.root.join("two");
    p.write("a", "one", "old");
    fs::hard_link(&first, &second).unwrap();
    let original = fs::metadata(&second).unwrap().permissions();
    readonly(&first);
    let r = p.db.read_for_write(&p.id, &agent("a"), "one").unwrap();
    let _ = p.db.write_read_version(&p.id, &agent("a"), &r, Some("new"));
    assert!(fs::metadata(&second).unwrap().permissions().readonly());
    assert_eq!(fs::read_to_string(&second).unwrap(), "old");
    fs::set_permissions(&second, original).unwrap();
}
#[cfg(windows)]
#[test]
fn windows_busy_message() {
    use std::os::windows::fs::OpenOptionsExt;
    let p = project();
    p.write("a", "login.rs", "old");
    let r = p.db.read_for_write(&p.id, &agent("a"), "login.rs").unwrap();
    let _held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(p.root.join("login.rs"))
        .unwrap();
    let msg =
        p.db.write_read_version(&p.id, &agent("a"), &r, Some("new"))
            .unwrap_err()
            .to_string();
    assert!(
        msg.contains("login.rs") && msg.contains("another program"),
        "{msg}"
    );
}
#[test]
fn git_identity_is_unchanged() {
    let p = project();
    fs::create_dir(p.root.join(".git")).unwrap();
    let config = p.root.join(".git/config");
    let identity = "[user]\n name = Developer\n email = dev@example.invalid\n";
    fs::write(&config, identity).unwrap();
    p.write("a", "one", "agent");
    let files = p.db.preview_undo(&p.id, "a").unwrap();
    assert_eq!(files.files[0].authors.as_ref().unwrap().len(), 1);
    assert_eq!(fs::read_to_string(config).unwrap(), identity);
    assert_eq!(fs::read_dir(p.root.join(".git")).unwrap().count(), 1);
}

#[test]
fn formatter_child() {
    // Only a fixture directory created by the parent contains both sentinels.
    if fs::read_to_string("fmt-A").ok().as_deref() == Some("fixture before A")
        && fs::read_to_string("fmt-B").ok().as_deref() == Some("fixture before B")
    {
        fs::write("fmt-A", "after A").unwrap();
        fs::write("fmt-B", "after B").unwrap();
    }
}
#[tokio::test]
async fn formatter_all_or_none() {
    use ikore_contracts::pipeline_file::AllowedCommandV1;
    use ikore_core::toolbox::approval::{Declaration, Kind};
    let p = project();
    fs::write(p.root.join("fmt-A"), "fixture before A").unwrap();
    p.write("other", "fmt-B", "fixture before B");
    let actor = agent("formatter");
    let reads = ["fmt-A", "fmt-B"].map(|path| p.db.read_for_write(&p.id, &actor, path).unwrap());
    let cmd = Declaration {
        kind: Kind::Format,
        command: AllowedCommandV1 {
            executable: std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            args: vec!["--exact".into(), "mediated_writes::formatter_child".into()],
        },
    };
    p.db.save_local_command(&p.id, &cmd).unwrap();
    let stop = tokio_util::sync::CancellationToken::new();
    assert!(
        p.db.run_rewriter(&p.id, &actor, &cmd, &reads, &stop)
            .await
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(p.root.join("fmt-A")).unwrap(),
        "fixture before A"
    );
    assert!(p.db.owned_paths(&p.id, "formatter").unwrap().is_empty());
    assert!(
        p.db.write_queue(&p.id).unwrap().is_empty(),
        "failed formatter left a ticket"
    );
    p.db.finish_writes(&p.id, "other").unwrap();
    assert!(
        p.db.run_rewriter(&p.id, &actor, &cmd, &reads, &stop)
            .await
            .unwrap()
            .success
    );
    assert_eq!(p.db.owned_paths(&p.id, "formatter").unwrap().len(), 2);
    for name in ["A", "B"] {
        assert_eq!(
            fs::read_to_string(p.root.join(format!("fmt-{name}"))).unwrap(),
            format!("after {name}")
        );
    }
    assert_eq!(p.db.write_history(&p.id, "formatter").unwrap().len(), 2);
}
#[test]
fn cleanup_sees_owner() {
    let p = project();
    p.write("a", "build/output", "data");
    assert!(!p.db.cleanup_available(&p.id).unwrap());
    p.db.finish_writes(&p.id, "a").unwrap();
    assert!(p.db.cleanup_available(&p.id).unwrap());
}

#[test]
fn developer_save_contributes_to_the_running_diff() {
    use ikore_core::mediated_writes::Author;
    use ikore_core::workspace_service::{
        ReadWorkspaceFileRequest, WriteWorkspaceFileAtomicRequest, read_workspace_file,
    };
    let p = project();
    p.write("a", "one.md", "agent\n");
    let root = p.root.canonicalize().unwrap();
    let read = read_workspace_file(
        &root,
        ReadWorkspaceFileRequest {
            relative_path: "one.md".into(),
        },
    )
    .unwrap();
    p.db.save_workspace_edit(
        &root,
        WriteWorkspaceFileAtomicRequest {
            relative_path: "one.md".into(),
            expected_revision: read.revision,
            content: "agent\nhuman\n".into(),
        },
    )
    .unwrap();
    let view = p.db.preview_undo(&p.id, "a").unwrap();
    assert_eq!(
        view.files[0].authors.as_ref().unwrap(),
        &[agent("a").author, Author::Developer]
    );
}
#[test]
fn unverified_command_never_deletes_a_file() {
    let p = project();
    fs::write(p.root.join("unknown"), "no prior receipt").unwrap();
    p.db.unverified_command_change(&p.id, &agent("a"), "unknown")
        .unwrap();
    let preview = p.db.preview_undo(&p.id, "a").unwrap();
    assert_eq!(preview.files[0].rollback, Rollback::Unknown);
    assert!(p.db.undo_writes(&preview).is_err());
    assert!(p.root.join("unknown").exists());
}
