use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::Command;

use super::git_runner::{
    GitRunner, NameStatusEntry, SystemGit, diff_name_status, hash_object_with_filters,
    is_commit_ancestor, list_publication_trailers_in_history, list_tree_blobs,
    read_conflict_stages, read_git_objects_batch, read_revision_file, read_unmerged_paths,
    resolve_git_binary_in_path, resolve_git_directories,
};
use super::pure::{
    InterruptionRecoveryPlan, check_observatory_manifest_format_version, is_valid_publication_id,
    issue_publication_id, parse_publication_trailers, plan_interruption_recovery,
};
use super::{
    BranchSwitchErrorCode, ChangeOriginClass, PublicationReceipt, append_publication_trailers,
    check_manifest_format_version, classify_change_origin, format_publication_trailer,
    is_pending_repair_eligible, recover_index_after_interruption, validate_new_branch_name,
};

const PUB_A: &str = "pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
const PUB_B: &str = "pub_01JDXK3M9Q7Z4V8B2N6C5T1R0B";

fn git_cmd(repo: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .args([
            "-c",
            "user.name=Sky Unit",
            "-c",
            "user.email=sky-unit@example.test",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .expect("spawn git")
}

fn git_ok(repo: &Path, args: &[&str]) -> String {
    let out = git_cmd(repo, args);
    assert!(
        out.status.success(),
        "git {:?} failed: stdout={}, stderr={}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn receipt(id: &str, base_oid: &str, blobs: Vec<(&str, Option<&str>)>) -> PublicationReceipt {
    PublicationReceipt {
        publication_id: id.to_owned(),
        project_id: "proj-1".to_owned(),
        branch_ref: "main".to_owned(),
        base_oid: base_oid.to_owned(),
        path_blobs: blobs
            .into_iter()
            .map(|(p, b)| (p.to_owned(), b.map(str::to_owned)))
            .collect(),
    }
}

#[test]
fn origin_classification_and_repair_scoping_follow_contract_rules() {
    assert_eq!(
        classify_change_origin(true, false, false),
        ChangeOriginClass::MergeConflict
    );
    assert_eq!(
        classify_change_origin(false, true, false),
        ChangeOriginClass::LocalHostPublication
    );
    assert_eq!(
        classify_change_origin(false, false, true),
        ChangeOriginClass::GitCommitArrival
    );
    assert_eq!(
        classify_change_origin(false, false, false),
        ChangeOriginClass::LocalHumanEdit
    );

    assert!(is_pending_repair_eligible("p1", "main", "p1", "main"));
    assert!(!is_pending_repair_eligible("", "main", "", "main"));
    assert!(!is_pending_repair_eligible("p1", "", "p1", ""));
    assert!(!is_pending_repair_eligible("p1", "feat/a", "p1", "main"));
    assert!(!is_pending_repair_eligible("p1", "main", "p2", "main"));
}

#[test]
fn interruption_recovery_distinguishes_consistent_incremental_and_full_rebuild() {
    assert_eq!(
        plan_interruption_recovery("main", "abc", "main", "abc", false),
        InterruptionRecoveryPlan::AlreadyConsistent
    );
    assert!(recover_index_after_interruption("main", "abc", "main", "abc", false, false).is_ok());
    assert_eq!(
        plan_interruption_recovery("main", "abc", "main", "def", true),
        InterruptionRecoveryPlan::IncrementalDiff
    );
    let err = recover_index_after_interruption("main", "abc", "main", "def", true, false)
        .expect_err("incomplete incremental reconciliation must refuse search");
    assert_eq!(err.code, BranchSwitchErrorCode::IndexUnavailable);
    assert_eq!(err.message, "The Sky index is not ready.");
    assert!(recover_index_after_interruption("main", "abc", "main", "def", true, true).is_ok());
    assert_eq!(
        plan_interruption_recovery("main", "abc", "feat/b", "def", false),
        InterruptionRecoveryPlan::FullRebuild
    );
}

#[test]
fn parse_trailers_ignores_body_mentions_malformed_ids_and_deduplicates_preserving_order() {
    let generated = issue_publication_id();
    assert!(is_valid_publication_id(&generated));
    assert_eq!(
        format_publication_trailer(&format!("  {PUB_A}  ")),
        format!("Ikore-Publication: {PUB_A}")
    );

    // Body mention separated by a later prose paragraph is NOT a trailer block.
    let body_only = format!(
        "Update docs\n\nIkore-Publication: {PUB_A}\n\nThis paragraph discusses the earlier trailer.\n"
    );
    assert!(parse_publication_trailers(&body_only).is_empty());

    // Subject line alone with no blank line is NOT a trailer block.
    assert!(parse_publication_trailers(&format!("Ikore-Publication: {PUB_A}")).is_empty());

    // Mixed prose + trailer in the final paragraph is rejected as non-trailer block.
    let mixed = format!("Subject\n\nNot a trailer\nIkore-Publication: {PUB_A}\n");
    assert!(parse_publication_trailers(&mixed).is_empty());

    // Final trailer block keeps only valid canonical ULIDs, deduplicated in order of appearance.
    let msg = format!(
        "Subject\n\nIkore-Publication: {PUB_A}\n\n\
         Co-authored-by: Dev <dev@example.test>\n\
         Ikore-Publication: not-a-pub-id\n\
         Ikore-Publication: pub_01jdxk3m9q7z4v8b2n6c5t1r0a\n\
         Ikore-Publication: pub_81JDXK3M9Q7Z4V8B2N6C5T1R0A\n\
         Ikore-Publication: pub_01JDXK3M9Q7Z4V8B2N6C5T1R0I\n\
         Ikore-Publication: {PUB_B}\n\
         Ikore-Publication: {PUB_B}\n\
         Ikore-Publication: {PUB_A}\n\
         Signed-off-by: Dev <dev@example.test>\n"
    );
    assert_eq!(
        parse_publication_trailers(&msg),
        vec![PUB_B.to_owned(), PUB_A.to_owned()]
    );
}

#[test]
fn append_trailers_handles_duplicates_existing_trailers_sorting_and_deletions() {
    let r_b = receipt(PUB_B, "base", vec![("observatory/b.md", Some("blob_b"))]);
    let r_a_del = receipt(
        PUB_A,
        "base",
        vec![
            ("observatory/a.md", Some("blob_a")),
            ("observatory/old.md", None),
        ],
    );
    let r_bad = receipt(
        "pub_invalid",
        "base",
        vec![("observatory/a.md", Some("blob_a"))],
    );

    // Omitting `observatory/old.md` from `group_tree_blobs` matches deletion (`None`).
    let msg = append_publication_trailers(
        "Update notes\n\nCo-authored-by: Dev <dev@example.test>\n",
        &[
            ("observatory/a.md".to_owned(), Some("blob_a".to_owned())),
            ("observatory/b.md".to_owned(), Some("blob_b".to_owned())),
        ],
        &["observatory/a.md".to_owned(), "observatory/b.md".to_owned()],
        &[r_b.clone(), r_a_del.clone(), r_bad],
        &[],
    );
    assert_eq!(
        msg,
        format!(
            "Update notes\n\nCo-authored-by: Dev <dev@example.test>\nIkore-Publication: {PUB_A}\nIkore-Publication: {PUB_B}\n"
        )
    );

    // If the deleted path still exists in the candidate tree, the deletion receipt must NOT qualify.
    let still_present = append_publication_trailers(
        "Keep old",
        &[
            ("observatory/a.md".to_owned(), Some("blob_a".to_owned())),
            ("observatory/old.md".to_owned(), Some("blob_old".to_owned())),
        ],
        &["observatory/a.md".to_owned()],
        std::slice::from_ref(&r_a_del),
        &[],
    );
    assert_eq!(still_present, "Keep old");

    // Repeated qualifying trailer already present in final block collapses to a single occurrence.
    let deduped = append_publication_trailers(
        &format!("Repeat\n\nIkore-Publication: {PUB_B}\nIkore-Publication: {PUB_B}"),
        &[("observatory/b.md".to_owned(), Some("blob_b".to_owned()))],
        &["observatory/b.md".to_owned()],
        std::slice::from_ref(&r_b),
        &[],
    );
    assert_eq!(deduped, format!("Repeat\n\nIkore-Publication: {PUB_B}"));

    // Mention in body (not final block) still appends the real trailer in the final block.
    let body_mention = append_publication_trailers(
        &format!("Note\n\nMentions Ikore-Publication: {PUB_B} inline."),
        &[("observatory/b.md".to_owned(), Some("blob_b".to_owned()))],
        &["observatory/b.md".to_owned()],
        std::slice::from_ref(&r_b),
        &[],
    );
    assert_eq!(
        body_mention,
        format!(
            "Note\n\nMentions Ikore-Publication: {PUB_B} inline.\n\nIkore-Publication: {PUB_B}"
        )
    );

    // Already in history -> untouched byte-for-byte (including trailing whitespace/newline).
    let original = "Already recorded\n\n";
    let skipped = append_publication_trailers(
        original,
        &[("observatory/b.md".to_owned(), Some("blob_b".to_owned()))],
        &["observatory/b.md".to_owned()],
        &[r_b],
        &[PUB_B.to_owned()],
    );
    assert_eq!(skipped, original);
}

#[test]
fn non_ancestor_receipt_base_is_rejected_against_real_git_history() {
    let dir = tempfile::tempdir().expect("tempdir");
    git_ok(dir.path(), &["init", "-b", "main"]);
    fs::write(dir.path().join("a.txt"), "root\n").unwrap();
    git_ok(dir.path(), &["add", "."]);
    git_ok(dir.path(), &["commit", "-m", "Root"]);
    let root_oid = git_ok(dir.path(), &["rev-parse", "HEAD"]);

    git_ok(dir.path(), &["checkout", "-b", "side"]);
    fs::write(dir.path().join("side.txt"), "side\n").unwrap();
    git_ok(dir.path(), &["add", "."]);
    git_ok(dir.path(), &["commit", "-m", "Side commit"]);
    let side_oid = git_ok(dir.path(), &["rev-parse", "HEAD"]);

    git_ok(dir.path(), &["checkout", "main"]);
    fs::write(dir.path().join("main.txt"), "main\n").unwrap();
    git_ok(dir.path(), &["add", "."]);
    let msg = format!("Main commit\n\nIkore-Publication: {PUB_A}\n");
    git_ok(dir.path(), &["commit", "-m", &msg]);
    let main_oid = git_ok(dir.path(), &["rev-parse", "HEAD"]);

    let git = SystemGit;
    assert!(is_commit_ancestor(&git, dir.path(), &root_oid, &main_oid).unwrap());
    assert!(
        !is_commit_ancestor(&git, dir.path(), &side_oid, &main_oid).unwrap(),
        "divergent side commit must not qualify as an ancestor of main"
    );

    let history_ids =
        list_publication_trailers_in_history(&git, dir.path(), Some(&root_oid), &main_oid).unwrap();
    assert_eq!(history_ids, vec![PUB_A.to_owned()]);

    let tree_oid = git_ok(dir.path(), &["rev-parse", "HEAD^{tree}"]);
    let blobs = list_tree_blobs(
        &git,
        dir.path(),
        &tree_oid,
        &["main.txt".to_owned(), "absent.txt".to_owned()],
    )
    .unwrap();
    let expected_blob = hash_object_with_filters(&git, dir.path(), "main.txt", b"main\n").unwrap();
    assert_eq!(blobs[0], ("main.txt".to_owned(), Some(expected_blob)));
    assert_eq!(blobs[1], ("absent.txt".to_owned(), None));
}

#[test]
fn system_git_resolution_skips_relative_entries_and_rejects_wrappers_and_repo_binaries() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wrapper_dir = dir.path().join("wrappers");
    fs::create_dir_all(&wrapper_dir).unwrap();
    #[cfg(windows)]
    let wrapper = wrapper_dir.join("git.cmd");
    #[cfg(not(windows))]
    let wrapper = wrapper_dir.join("git.sh");
    fs::write(&wrapper, "echo fake\n").unwrap();

    let rel_and_wrapper = std::env::join_paths([Path::new("."), wrapper_dir.as_path()]).unwrap();
    let err = resolve_git_binary_in_path(&rel_and_wrapper, None).expect_err("wrapper rejected");
    assert!(err.contains("wrapper"));

    let repo_dir = dir.path().join("repo");
    fs::create_dir_all(&repo_dir).unwrap();
    #[cfg(windows)]
    let fake_bin = repo_dir.join("git.exe");
    #[cfg(not(windows))]
    let fake_bin = repo_dir.join("git");
    fs::write(&fake_bin, b"not-real").unwrap();
    let only_repo = OsString::from(repo_dir.as_os_str());
    let err =
        resolve_git_binary_in_path(&only_repo, Some(&repo_dir)).expect_err("repo binary rejected");
    assert!(err.contains("repository root"));
}

#[test]
fn revision_reader_handles_cat_file_batch_diff_renames_worktrees_and_conflict_stages() {
    let dir = tempfile::tempdir().expect("tempdir");
    let repo = dir.path().join("main-repo");
    fs::create_dir_all(&repo).unwrap();
    git_ok(&repo, &["init", "-b", "main"]);
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("src/old.rs"), "pub fn alpha() -> i32 { 1 }\n").unwrap();
    fs::write(repo.join("src/note.md"), "base line\n").unwrap();
    fs::write(repo.join("bin.dat"), b"\x00\x01\r\n\x02").unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "Base"]);
    let base_oid = git_ok(&repo, &["rev-parse", "HEAD"]);

    git_ok(&repo, &["checkout", "-b", "feat/other"]);
    git_ok(&repo, &["mv", "src/old.rs", "src/new.rs"]);
    fs::write(repo.join("src/note.md"), "theirs line\n").unwrap();
    fs::write(repo.join("src/caf\u{00e9}.rs"), "pub fn c() {}\n").unwrap();
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-m", "Other"]);
    let other_oid = git_ok(&repo, &["rev-parse", "HEAD"]);

    git_ok(&repo, &["checkout", "main"]);
    fs::write(repo.join("src/note.md"), "ours line\n").unwrap();
    git_ok(&repo, &["add", "src/note.md"]);
    git_ok(&repo, &["commit", "-m", "Ours"]);

    let git = SystemGit;
    // Read file from `feat/other` without switching branches (Nebula / Feature 28 contract).
    let remote_bytes = read_revision_file(&git, &repo, "feat/other", "src/new.rs")
        .unwrap()
        .expect("blob exists on feat/other");
    assert_eq!(remote_bytes, b"pub fn alpha() -> i32 { 1 }\n");
    assert!(!repo.join("src/new.rs").exists());

    let batch = read_git_objects_batch(
        &git,
        &repo,
        &[&format!("{base_oid}:bin.dat"), "feat/other:does/not/exist"],
    )
    .unwrap();
    assert_eq!(
        batch[0].as_ref().map(|obj| obj.bytes.as_slice()),
        Some(b"\x00\x01\r\n\x02".as_slice())
    );
    assert!(batch[1].is_none());

    let diff = diff_name_status(&git, &repo, &base_oid, &other_oid).unwrap();
    assert!(diff.contains(&NameStatusEntry::Renamed {
        old_path: "src/old.rs".to_owned(),
        new_path: "src/new.rs".to_owned(),
    }));
    assert!(diff.contains(&NameStatusEntry::Added("src/caf\u{00e9}.rs".to_owned())));
    assert!(diff.contains(&NameStatusEntry::Modified("src/note.md".to_owned())));

    // Linked worktree resolves distinct git_dir and shared git_common_dir.
    let wt_path = dir.path().join("linked-wt");
    git_ok(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "wt-branch",
            wt_path.to_str().unwrap(),
            &base_oid,
        ],
    );
    let main_dirs = resolve_git_directories(&git, &repo).unwrap();
    let wt_dirs = resolve_git_directories(&git, &wt_path).unwrap();
    assert_ne!(wt_dirs.git_dir, wt_dirs.git_common_dir);
    assert_eq!(wt_dirs.git_common_dir, main_dirs.git_common_dir);

    // Real merge conflict yields stages 1, 2, 3 via ls-files + cat-file --batch.
    let merge = git_cmd(&repo, &["merge", "feat/other"]);
    assert!(!merge.status.success());
    assert_eq!(
        read_unmerged_paths(&git, &repo).unwrap(),
        vec!["src/note.md".to_owned()]
    );
    let stages = read_conflict_stages(&git, &repo, "src/note.md")
        .unwrap()
        .expect("conflict stages");
    assert_eq!(stages.base.as_deref(), Some(b"base line\n".as_slice()));
    assert_eq!(stages.ours.as_deref(), Some(b"ours line\n".as_slice()));
    assert_eq!(stages.theirs.as_deref(), Some(b"theirs line\n".as_slice()));
    assert!(
        read_conflict_stages(&git, &repo, "bin.dat")
            .unwrap()
            .is_none()
    );

    // `git` runner sanity check.
    let head = git
        .run(&repo, &["rev-parse", "--is-inside-work-tree"], None, true)
        .unwrap();
    assert!(head.success);
}

#[test]
fn branch_name_and_manifest_version_validation_enforce_strict_bounds() {
    let dir = tempfile::tempdir().expect("tempdir");
    git_ok(dir.path(), &["init", "-b", "main"]);
    fs::write(dir.path().join("f.txt"), "x\n").unwrap();
    git_ok(dir.path(), &["add", "."]);
    git_ok(dir.path(), &["commit", "-m", "Init"]);

    assert!(validate_new_branch_name(dir.path(), "feat/orders-2", &["main".to_owned()]).is_ok());
    for bad in [
        "",
        " main",
        "-flag",
        "HEAD",
        "a..b",
        "bad branch?",
        "main",
        "taken",
    ] {
        let err = validate_new_branch_name(dir.path(), bad, &["taken".to_owned()])
            .expect_err(&format!("expected '{bad}' to be rejected"));
        assert_eq!(err.code, BranchSwitchErrorCode::InvalidBranch);
    }

    // Absent observatory -> Ok(None).
    assert_eq!(check_manifest_format_version(dir.path(), 1).unwrap(), None);
    // Empty observatory -> Ok(None).
    let obs = dir.path().join("observatory");
    fs::create_dir_all(&obs).unwrap();
    assert_eq!(check_manifest_format_version(dir.path(), 1).unwrap(), None);
    // Non-empty observatory without manifest -> UnsupportedObservatoryFormat.
    fs::write(obs.join("note.md"), "unmanifested\n").unwrap();
    let err = check_manifest_format_version(dir.path(), 1).unwrap_err();
    assert_eq!(
        err.code,
        BranchSwitchErrorCode::UnsupportedObservatoryFormat
    );
    assert_eq!(err.message, "This Observatory format is not supported.");

    // Valid version 1 matches supported=1, rejects supported=2.
    fs::write(obs.join("sky.toml"), "format_version = 1\n").unwrap();
    assert_eq!(
        check_manifest_format_version(dir.path(), 1).unwrap(),
        Some(1)
    );
    assert_eq!(
        check_manifest_format_version(dir.path(), 2)
            .unwrap_err()
            .code,
        BranchSwitchErrorCode::UnsupportedObservatoryFormat
    );

    // Invalid manifest payloads rejected.
    for payload in [
        "format_version = 0\n",
        "format_version = \"1\"\n",
        "format_version = 1.0\n",
        "format_version = 1\nformat_version = 1\n",
        "format_version = 1\nextra = 2\n",
    ] {
        fs::write(obs.join("sky.toml"), payload).unwrap();
        assert_eq!(
            check_observatory_manifest_format_version(&obs, 1)
                .unwrap_err()
                .code,
            BranchSwitchErrorCode::UnsupportedObservatoryFormat
        );
    }
}
