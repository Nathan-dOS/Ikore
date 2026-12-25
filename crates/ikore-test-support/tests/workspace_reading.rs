//! The Workspace reading room over a real repository (Feature 28, `4D4`): the files, another
//! branch without touching the checkout (`R54`), and a save that never writes over what it did
//! not read, nor over a file an execution holds (`N51`).

use std::fs;
use std::path::Path;
use std::process::Command;

use ikore_core::workspace_reading::{Change, SaveRefusal};
use ikore_test_support::CoreTestHarness;

fn git(root: &Path, args: &[&str]) {
    let done = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_AUTHOR_NAME", "Dev")
        .env("GIT_AUTHOR_EMAIL", "dev@example.com")
        .env("GIT_COMMITTER_NAME", "Dev")
        .env("GIT_COMMITTER_EMAIL", "dev@example.com")
        .output()
        .expect("git runs");
    assert!(
        done.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
}

fn write(root: &Path, path: &str, content: &str) {
    let full = root.join(path);
    fs::create_dir_all(full.parent().expect("a file has a folder")).expect("folder");
    fs::write(full, content).expect("file");
}

#[test]
fn another_branch_is_read_without_touching_the_checkout_and_saves_are_guarded() {
    let harness = CoreTestHarness::new();
    let core = harness.core();
    let root = harness.workspace_dir();
    git(root, &["init", "-b", "main"]);
    git(root, &["config", "core.autocrlf", "false"]);
    write(root, ".gitignore", "target/\n.env\n");
    write(root, "src/camera.rs", "pub fn zoom() {}\n");
    write(root, "README.md", "# Read me\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "first"]);
    git(root, &["switch", "-c", "feat/zoom"]);
    write(root, "src/camera.rs", "pub fn zoom() { fast() }\n");
    write(root, "src/inertia.rs", "pub fn inertia() {}\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "zoom"]);
    git(root, &["switch", "main"]);
    write(root, "target/debug/app.exe", "binary");
    write(root, ".env", "KEY=1\n");
    write(root, "notes.txt", "new\n");

    let listing = core.project_files(root).unwrap();
    let entry = |path: &str| listing.entries.iter().find(|entry| entry.path == path);
    assert!(entry("src/camera.rs").is_some_and(|e| !e.ignored));
    assert!(entry("notes.txt").is_some_and(|e| !e.ignored));
    assert!(
        entry("target").is_some_and(|e| e.ignored && e.folder),
        "{listing:?}"
    );
    assert!(entry(".env").is_some_and(|e| e.ignored && !e.folder));

    let standing = core.project_git(root);
    assert_eq!(standing.branch.as_deref(), Some("main"));
    assert_eq!(standing.branches, ["feat/zoom"]);
    assert_eq!(standing.changes.get("notes.txt"), Some(&Change::Untracked));

    let branch = core.project_branch_files(root, "feat/zoom").unwrap();
    assert_eq!(branch.differs.get("src/camera.rs"), Some(&Change::Modified));
    assert_eq!(branch.differs.get("src/inertia.rs"), Some(&Change::Added));
    assert_eq!(
        core.project_file_at(root, "feat/zoom", "src/camera.rs")
            .unwrap(),
        b"pub fn zoom() { fast() }\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("src/camera.rs")).unwrap(),
        "pub fn zoom() {}\n"
    );
    assert_eq!(core.project_git(root).branch.as_deref(), Some("main"));
    assert!(core.project_branch_files(root, "--output=x").is_err());

    let history = core.project_history(root, "project", "src/camera.rs");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].subject, "first");

    let file = ikore_core::workspace_reading::read_project_file(root, "README.md").unwrap();
    let saved = core
        .save_project_text(
            root,
            "project",
            "README.md",
            &file.revision,
            "# Read me\n\nMore.\n",
        )
        .unwrap();
    assert_eq!(
        core.save_project_text(root, "project", "README.md", &file.revision, "lost"),
        Err(SaveRefusal::Changed)
    );
    let db = rusqlite::Connection::open(harness.data_dir().join("ikore.db")).unwrap();
    db.pragma_update(None, "foreign_keys", false).unwrap();
    db.execute(
        "INSERT INTO write_owners(project,path_key,path,execution) VALUES('project','readme.md','README.md','Implementation #43')",
        [],
    )
    .unwrap();
    assert_eq!(
        core.save_project_text(root, "project", "README.md", &saved, "over the agent"),
        Err(SaveRefusal::Held("Implementation #43".into()))
    );
    // However the path is written, the file an execution holds is the same file (`N51`).
    for spelling in [
        "./README.md",
        "src/../README.md",
        ".//README.md",
        "readme.MD",
    ] {
        let saved = core.save_project_text(root, "project", spelling, &saved, "over");
        assert!(
            matches!(saved, Err(SaveRefusal::Held(_) | SaveRefusal::Failed(_))),
            "{spelling}: {saved:?}"
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "# Read me\n\nMore.\n"
    );
    let agents = core.agents_in_files("project");
    assert_eq!(agents.holders[0].path, "README.md");
}
