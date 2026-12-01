//! Layer 3 red tests — Group 10: Branch switching and Git arrivals (`BS-R01`–`BS-R15`).

use std::path::Path;

use ikore_sky::coordinates::StarState;
use ikore_sky::git_branch::{
    BranchSwitchErrorCode, BranchSwitchPreview, ChangeOriginClass, ConflictSide,
    DirtyWorktreeAction, PublicationReceipt, append_publication_trailers,
    check_manifest_format_version, classify_change_origin, execute_branch_switch,
    format_publication_trailer, handle_external_head_change, import_git_commit,
    is_pending_repair_eligible, list_branches_grouped, prepare_branch_switch,
    recover_index_after_interruption, resolve_constellation_merge_conflict,
    resolve_duplicate_star_id, resolve_star_metadata_conflict, validate_new_branch_name,
};
use ikore_sky::observatory::StarId;

#[test]
#[ignore = "sky-red:4g:BS-R01"]
fn sky_red_bs_r01_groups_local_and_remote_branches_and_validates_new_branch_names() {
    let dir = tempfile::tempdir().expect("tempdir");
    let inventory = list_branches_grouped(dir.path()).expect("grouped branches");
    assert!(inventory.offers_new_branch);
    assert!(
        inventory
            .local_branches
            .iter()
            .all(|b| !b.starts_with("origin/"))
    );

    let err = validate_new_branch_name(dir.path(), "new branch?", &["main".to_owned()])
        .expect_err("invalid git ref must fail");
    assert_eq!(err.code, BranchSwitchErrorCode::InvalidBranch);
}

#[test]
#[ignore = "sky-red:4g:BS-R02"]
fn sky_red_bs_r02_blocks_switch_during_active_pulsation_and_counts_distinct_impact() {
    let dir = tempfile::tempdir().expect("tempdir");
    let blocked = prepare_branch_switch(dir.path(), "feat/orders", true)
        .expect_err("active pulsation must block switch");
    assert_eq!(blocked.code, BranchSwitchErrorCode::PulsationRunning);
    assert_eq!(
        blocked.message,
        "Pause the running pulsation before switching branches."
    );

    let preview = prepare_branch_switch(dir.path(), "feat/orders", false).expect("preview");
    assert!(preview.summary_message.contains("files"));
    assert!(preview.summary_message.contains("Stars"));
}

#[test]
#[ignore = "sky-red:4g:BS-R03"]
fn sky_red_bs_r03_never_auto_stashes_and_rejects_switch_when_checkout_changes() {
    let dir = tempfile::tempdir().expect("tempdir");
    let preview = BranchSwitchPreview {
        source_branch: "main".to_owned(),
        source_oid: "aaaa1111".to_owned(),
        target_branch: "feat/orders".to_owned(),
        target_oid: "bbbb2222".to_owned(),
        dirty_worktree: true,
        distinct_changed_files: 3,
        distinct_affected_stars: 2,
        summary_message: "Changes 3 files; 2 Stars will be re-verified".to_owned(),
    };

    let changed = execute_branch_switch(
        dir.path(),
        &preview,
        Some(DirtyWorktreeAction::StashAndSwitch),
        true,
    )
    .expect_err("checkout modified while confirmation open must fail");
    assert_eq!(changed.code, BranchSwitchErrorCode::SwitchContextChanged);
}

#[test]
#[ignore = "sky-red:4g:BS-R04"]
fn sky_red_bs_r04_pauses_and_resumes_watchers_and_tracks_renames_across_head_switch() {
    let dir = tempfile::tempdir().expect("tempdir");
    let preview = BranchSwitchPreview {
        source_branch: "main".to_owned(),
        source_oid: "aaaa1111".to_owned(),
        target_branch: "feat/orders".to_owned(),
        target_oid: "bbbb2222".to_owned(),
        dirty_worktree: false,
        distinct_changed_files: 2,
        distinct_affected_stars: 1,
        summary_message: "Changes 2 files; 1 Stars will be re-verified".to_owned(),
    };

    let outcome = execute_branch_switch(dir.path(), &preview, None, false).expect("switch");
    assert!(outcome.watchers_resumed);
    assert_eq!(outcome.target_branch, "feat/orders");
}

#[test]
#[ignore = "sky-red:4g:BS-R05"]
fn sky_red_bs_r05_invalidates_only_diff_paths_and_preserves_untouched_coordinates() {
    let dir = tempfile::tempdir().expect("tempdir");
    let preview = BranchSwitchPreview {
        source_branch: "main".to_owned(),
        source_oid: "aaaa1111".to_owned(),
        target_branch: "feat/orders".to_owned(),
        target_oid: "bbbb2222".to_owned(),
        dirty_worktree: false,
        distinct_changed_files: 1,
        distinct_affected_stars: 5,
        summary_message: "Changes 1 files; 5 Stars will be re-verified".to_owned(),
    };

    let outcome = execute_branch_switch(dir.path(), &preview, None, false).expect("switch");
    assert!(
        outcome
            .invalidated_paths
            .contains(&"src/bill.rs".to_owned())
    );
    assert!(outcome.preserved_paths.contains(&"src/tax.rs".to_owned()));
    assert!(outcome.notice_message.contains("Switched to feat/orders."));
}

#[test]
#[ignore = "sky-red:4g:BS-R06"]
fn sky_red_bs_r06_detects_external_same_oid_branch_switch_and_pauses_pulsation() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outcome = handle_external_head_change(
        dir.path(),
        "main",
        "aaaa1111",
        "feat/same-oid",
        "aaaa1111",
        true,
    )
    .expect("external same-OID switch detected");
    assert!(outcome.pulsation_paused);
    assert!(outcome.user_notified);
    assert!(!outcome.ran_git_switch);
    assert!(outcome.diff_paths.is_empty());
    assert_eq!(outcome.new_branch, "feat/same-oid");
}

#[test]
#[ignore = "sky-red:4g:BS-R07"]
fn sky_red_bs_r07_scopes_pending_repair_strictly_to_active_project_and_branch() {
    assert!(is_pending_repair_eligible(
        "proj-1",
        "feat/orders",
        "proj-1",
        "feat/orders"
    ));
    assert!(!is_pending_repair_eligible(
        "proj-1",
        "feat/orders",
        "proj-1",
        "main"
    ));
    assert!(!is_pending_repair_eligible(
        "proj-1", "main", "proj-2", "main"
    ));
}

#[test]
#[ignore = "sky-red:4g:BS-R08"]
fn sky_red_bs_r08_classifies_change_origin_in_strict_precedence_order() {
    assert_eq!(
        classify_change_origin(true, true, true),
        ChangeOriginClass::MergeConflict
    );
    assert_eq!(
        classify_change_origin(false, true, true),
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
}

#[test]
#[ignore = "sky-red:4g:BS-R09"]
fn sky_red_bs_r09_quarantines_invalid_git_star_without_human_attempt_or_auto_revert() {
    let dir = tempfile::tempdir().expect("tempdir");
    let msg = "Update billing docs\n\nIkore-Publication: pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A\n";
    let report = import_git_commit(
        dir.path(),
        "Alex",
        msg,
        &["observatory/billing/order.md".to_owned()],
    )
    .expect("import commit");
    assert_eq!(report.git_author, "Alex");
    assert_eq!(
        report.declared_publication_ids,
        vec!["pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()]
    );
    assert_eq!(
        report.notice_message.as_deref(),
        Some("This change came from git.")
    );
    assert!(!report.counted_human_attempt);
    assert!(!report.scheduled_auto_revert);
}

#[test]
#[ignore = "sky-red:4g:BS-R10"]
fn sky_red_bs_r10_isolates_conflicted_constellation_and_never_creates_resolution_commit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let outcome = resolve_constellation_merge_conflict(
        dir.path(),
        "observatory/billing/order.md",
        &[(star_a, ConflictSide::Ours)],
    )
    .expect("constellation merge resolution");
    assert!(!outcome.created_commit);
}

#[test]
#[ignore = "sky-red:4g:BS-R11"]
fn sky_red_bs_r11_isolates_duplicate_star_id_and_honors_existing_tombstone() {
    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let dup = resolve_duplicate_star_id(
        &star_id,
        &[("a.md".to_owned(), 1), ("z.md".to_owned(), 1)],
        Some("a.md"),
        false,
    );
    assert_eq!(dup.kept_path, "a.md");
    assert_eq!(dup.quarantined_path, "z.md");
    assert!(dup.proposed_new_id.is_some());
    assert_eq!(dup.error_code, BranchSwitchErrorCode::DuplicateStarId);

    let with_tombstone = resolve_duplicate_star_id(
        &star_id,
        &[("a.md".to_owned(), 1), ("z.md".to_owned(), 1)],
        None,
        true,
    );
    assert!(with_tombstone.tombstone_prevailed);
}

#[test]
#[ignore = "sky-red:4g:BS-R12"]
fn sky_red_bs_r12_checks_manifest_format_version_before_interpreting_stars() {
    let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    assert_eq!(
        check_manifest_format_version(&fixture_root, 1).expect("version 1 supported"),
        Some(1)
    );

    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join("observatory")).expect("mkdir observatory");
    std::fs::write(
        dir.path().join("observatory/sky.toml"),
        "format_version = 2\n",
    )
    .expect("write v2 manifest");
    let err = check_manifest_format_version(dir.path(), 1)
        .expect_err("unsupported format_version = 2 must fail");
    assert_eq!(
        err.code,
        BranchSwitchErrorCode::UnsupportedObservatoryFormat
    );
}

#[test]
#[ignore = "sky-red:4g:BS-R13"]
fn sky_red_bs_r13_returns_index_unavailable_after_interruption_until_rebuild_completes() {
    let err =
        recover_index_after_interruption("main", "aaaa1111", "feat/b", "bbbb2222", false, false)
            .expect_err("inconsistent generation must fail with index_unavailable");
    assert_eq!(err.code, BranchSwitchErrorCode::IndexUnavailable);
    assert_eq!(err.message, "The Sky index is not ready.");

    recover_index_after_interruption("main", "aaaa1111", "feat/b", "bbbb2222", false, true)
        .expect("consistent rebuild restores search");
}

#[test]
#[ignore = "sky-red:4g:BS-R14"]
fn sky_red_bs_r14_appends_publication_trailers_only_for_complete_receipts_and_formats_copy() {
    let copied = format_publication_trailer("pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A");
    assert_eq!(copied, "Ikore-Publication: pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A");

    let receipt = PublicationReceipt {
        publication_id: "pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned(),
        project_id: "proj-1".to_owned(),
        branch_ref: "main".to_owned(),
        base_oid: "aaaa1111".to_owned(),
        path_blobs: vec![
            (
                "observatory/billing/order.md".to_owned(),
                Some("blob_note".to_owned()),
            ),
            (
                "observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md".to_owned(),
                Some("blob_meta".to_owned()),
            ),
        ],
    };

    // Complete group qualifies and gets the trailer once.
    let complete_msg = append_publication_trailers(
        "Document order totals",
        &receipt.path_blobs,
        &[
            "observatory/billing/order.md".to_owned(),
            "observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md".to_owned(),
        ],
        std::slice::from_ref(&receipt),
        &[],
    );
    assert!(complete_msg.ends_with("Ikore-Publication: pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A"));

    // Partial group missing metadata file does not qualify yet.
    let partial_msg = append_publication_trailers(
        "Document order totals",
        &[(
            "observatory/billing/order.md".to_owned(),
            Some("blob_note".to_owned()),
        )],
        &["observatory/billing/order.md".to_owned()],
        &[receipt],
        &[],
    );
    assert!(!partial_msg.contains("Ikore-Publication:"));
}

#[test]
#[ignore = "sky-red:4g:BS-R15"]
fn sky_red_bs_r15_isolates_star_metadata_conflict_and_enforces_callout_metadata_coherence() {
    let dir = tempfile::tempdir().expect("tempdir");
    let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());

    let incoherent = resolve_star_metadata_conflict(dir.path(), &star_a, ConflictSide::Ours, false)
        .expect_err("divergent callout and metadata must remain isolated");
    assert_eq!(incoherent.code, BranchSwitchErrorCode::StarMetadataConflict);

    let resolved = resolve_star_metadata_conflict(dir.path(), &star_a, ConflictSide::Theirs, true)
        .expect("coherent tombstone side resolves");
    assert!(!resolved.isolated_constellation);
    assert!(
        resolved
            .star_states
            .iter()
            .any(|(id, state)| id == &star_a && *state == StarState::Tombstone)
    );
}
