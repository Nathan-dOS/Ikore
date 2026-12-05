//! Layer 3 red tests — Group 10: Branch switching and Git arrivals (`BS-R01`–`BS-R15`).
//!
//! `BS-R04`, `BS-R06`, `BS-R09`, `BS-R10`, `BS-R11`, and `BS-R15` run against real
//! temporary Git repositories created with the system `git` binary, checking real
//! Git state (`HEAD`, `rev-list`, `reflog`), injected host collaborators, runtime
//! state APIs, and bytes on disk.

use std::fs;
use std::path::Path;
use std::process::Command;

use ikore_sky::coordinates::StarState;
use ikore_sky::git_branch::{
    BranchNotifier, BranchSwitchErrorCode, ChangeOriginClass, ConflictSide,
    ConstellationIsolationStatus, DirtyWorktreeAction, ExternalHeadChangeInput, PublicationReceipt,
    PulsationControl, WatcherControl, append_publication_trailers, check_manifest_format_version,
    classify_change_origin, execute_branch_switch, format_publication_trailer,
    handle_external_head_change, import_git_commit, is_pending_repair_eligible,
    list_branches_grouped, prepare_branch_switch, read_constellation_runtime_state,
    read_star_runtime_state, recover_index_after_interruption,
    resolve_constellation_merge_conflict, resolve_duplicate_star_id,
    resolve_star_metadata_conflict, validate_new_branch_name,
};
use ikore_sky::observatory::{ConstellationId, StarId, compute_star_base};

struct FakeWatcherControl {
    events: Vec<&'static str>,
}

impl FakeWatcherControl {
    fn new() -> Self {
        Self { events: Vec::new() }
    }
}

impl WatcherControl for FakeWatcherControl {
    fn pause_watchers(&mut self) {
        self.events.push("pause");
    }

    fn resume_watchers(&mut self) {
        self.events.push("resume");
    }
}

struct FakePulsationControl {
    paused_count: usize,
}

impl FakePulsationControl {
    fn new() -> Self {
        Self { paused_count: 0 }
    }
}

impl PulsationControl for FakePulsationControl {
    fn pause_active_pulsation(&mut self) {
        self.paused_count += 1;
    }
}

struct FakeBranchNotifier {
    messages: Vec<String>,
}

impl FakeBranchNotifier {
    fn new() -> Self {
        Self {
            messages: Vec::new(),
        }
    }
}

impl BranchNotifier for FakeBranchNotifier {
    fn notify(&mut self, message: &str) {
        self.messages.push(message.to_owned());
    }
}

fn git_cmd(repo: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .args([
            "-c",
            "user.name=Sky Fixture",
            "-c",
            "user.email=sky-fixture@example.test",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .output()
        .expect("spawn system git binary")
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

fn write_repo_file(repo: &Path, rel: &str, content: &str) {
    let path = repo.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write fixture file");
}

const VALID_ORDER_NOTE: &str = "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Order billing
region: src/billing
---
## Purpose

Calculates order totals with shipping.

## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior
> Shipping is added to the subtotal when calculating an order total.
> coordinates: `src/billing/order.rs` · symbol: `crate::billing::order::total` · fp: `subtotal + shipping`
";

const VALID_DECISIONS_NOTE: &str = "\
---
type: decision
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0D
title: Billing decisions
---
## Context

Monetary amounts are stored in integer cents.

## Decision

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0E · decision
> Billing amounts use integer cents to avoid floating-point rounding drift.

## Consequences

All totals serialize as integers.
";

const ORDER_CON_ID: &str = "con_01JDXK3M9Q7Z4V8B2N6C5T1R0A";
const ORDER_STAR_ID: &str = "star_01JDXK3M9Q7Z4V8B2N6C5T1R0B";
const TOMBSTONE_STAR_META: &str =
    "tombstone star_01JDXK3M9Q7Z4V8B2N6C5T1R0B con_01JDXK3M9Q7Z4V8B2N6C5T1R0A\n";

fn extract_callout(markdown: &str, star_id: &str) -> String {
    let prefix = format!("> [!star] {star_id} ");
    let mut lines = markdown.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with(&prefix) {
            let mut callout = line.to_owned();
            while lines.peek().is_some_and(|next| next.starts_with('>')) {
                callout.push('\n');
                callout.push_str(lines.next().expect("peeked callout line"));
            }
            return callout;
        }
    }
    panic!("star callout {star_id} not found in fixture note");
}

fn live_star_meta_for(
    markdown: &str,
    star_id: &str,
    con_id: &str,
    heading: &str,
    author: &str,
    origin_pulse: &str,
    last_pulse: &str,
) -> String {
    let callout = extract_callout(markdown, star_id);
    let base = compute_star_base(&callout, &ConstellationId(con_id.to_owned()), heading);
    format!(
        "live {star_id} {con_id} {} {author} {origin_pulse} {last_pulse}\n",
        base.0
    )
}

fn init_sky_git_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir for git repo");
    git_ok(dir.path(), &["init", "-b", "main"]);
    write_repo_file(dir.path(), "observatory/sky.toml", "format_version = 1\n");
    write_repo_file(dir.path(), "observatory/billing/order.md", VALID_ORDER_NOTE);
    write_repo_file(
        dir.path(),
        "observatory/billing/decisions.md",
        VALID_DECISIONS_NOTE,
    );
    let order_meta = live_star_meta_for(
        VALID_ORDER_NOTE,
        ORDER_STAR_ID,
        ORDER_CON_ID,
        "Stars",
        "agent",
        "pulse_initial",
        "pulse_initial",
    );
    write_repo_file(
        dir.path(),
        "observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md",
        &order_meta,
    );
    write_repo_file(
        dir.path(),
        "src/billing/order.rs",
        "pub fn total(subtotal: i64, shipping: i64) -> i64 {\n    subtotal + shipping\n}\n",
    );
    git_ok(dir.path(), &["add", "."]);
    git_ok(dir.path(), &["commit", "-m", "Initial Sky fixture"]);
    dir
}

#[test]
#[ignore = "sky-red:4g:BS-R01"]
fn sky_red_bs_r01_groups_local_and_remote_branches_and_validates_new_branch_names() {
    let repo = init_sky_git_repo();
    let inventory = list_branches_grouped(repo.path()).expect("grouped branches");
    assert!(inventory.offers_new_branch);
    assert!(
        inventory
            .local_branches
            .iter()
            .all(|b| !b.starts_with("origin/"))
    );

    let err = validate_new_branch_name(repo.path(), "new branch?", &["main".to_owned()])
        .expect_err("invalid git ref must fail");
    assert_eq!(err.code, BranchSwitchErrorCode::InvalidBranch);
}

#[test]
#[ignore = "sky-red:4g:BS-R02"]
fn sky_red_bs_r02_blocks_switch_during_active_pulsation_and_counts_distinct_impact() {
    let repo = init_sky_git_repo();
    git_ok(repo.path(), &["branch", "feat/orders"]);
    let blocked = prepare_branch_switch(repo.path(), "feat/orders", true)
        .expect_err("active pulsation must block switch");
    assert_eq!(blocked.code, BranchSwitchErrorCode::PulsationRunning);
    assert_eq!(
        blocked.message,
        "Pause the running pulsation before switching branches."
    );

    let preview = prepare_branch_switch(repo.path(), "feat/orders", false).expect("preview");
    assert!(preview.summary_message.contains("files"));
    assert!(preview.summary_message.contains("Stars"));
}

#[test]
#[ignore = "sky-red:4g:BS-R03"]
fn sky_red_bs_r03_never_auto_stashes_and_rejects_switch_when_checkout_changes() {
    let repo = init_sky_git_repo();
    git_ok(repo.path(), &["branch", "feat/orders"]);
    write_repo_file(
        repo.path(),
        "src/billing/order.rs",
        "pub fn total(subtotal: i64, shipping: i64) -> i64 {\n    subtotal + shipping + 1\n}\n",
    );
    let preview = prepare_branch_switch(repo.path(), "feat/orders", false).expect("preview");
    assert!(preview.dirty_worktree);

    write_repo_file(
        repo.path(),
        "src/billing/extra.rs",
        "pub fn extra() -> i64 {\n    1\n}\n",
    );

    let mut watchers = FakeWatcherControl::new();
    let changed = execute_branch_switch(
        repo.path(),
        &preview,
        Some(DirtyWorktreeAction::StashAndSwitch),
        &mut watchers,
    )
    .expect_err("checkout modified while confirmation open must fail");
    assert_eq!(changed.code, BranchSwitchErrorCode::SwitchContextChanged);
    assert!(
        git_ok(repo.path(), &["stash", "list"]).is_empty(),
        "rejected switch must leave git stash list empty"
    );
}

#[test]
#[ignore = "sky-red:4g:BS-R04"]
fn sky_red_bs_r04_pauses_and_resumes_watchers_and_tracks_renames_across_head_switch() {
    // Real Git repo with a rename between `main` and `feat/orders`.
    let repo = init_sky_git_repo();
    git_ok(repo.path(), &["checkout", "-b", "feat/orders"]);
    git_ok(
        repo.path(),
        &["mv", "src/billing/order.rs", "src/billing/order_total.rs"],
    );
    git_ok(repo.path(), &["commit", "-m", "Rename order.rs"]);
    let target_oid = git_ok(repo.path(), &["rev-parse", "HEAD"]);
    git_ok(repo.path(), &["checkout", "main"]);

    let preview = prepare_branch_switch(repo.path(), "feat/orders", false).expect("preview");

    let mut watchers = FakeWatcherControl::new();
    let outcome = execute_branch_switch(repo.path(), &preview, None, &mut watchers)
        .expect("controlled branch switch");

    assert_eq!(
        watchers.events,
        vec!["pause", "resume"],
        "branch switch must pause watchers before git switch and resume them afterwards"
    );
    assert_eq!(outcome.target_branch, "feat/orders");
    assert_eq!(
        git_ok(repo.path(), &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feat/orders",
        "real Git checkout must be on target branch"
    );
    assert_eq!(git_ok(repo.path(), &["rev-parse", "HEAD"]), target_oid);
    assert!(
        outcome.renamed_paths.contains(&(
            "src/billing/order.rs".to_owned(),
            "src/billing/order_total.rs".to_owned()
        )),
        "rename across HEAD switch must be recorded in state"
    );
}

#[test]
#[ignore = "sky-red:4g:BS-R05"]
fn sky_red_bs_r05_invalidates_only_diff_paths_and_preserves_untouched_coordinates() {
    let repo = init_sky_git_repo();
    let charges_note = "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0F
title: Billing charges
region: src
---
## Purpose

Calculates bills and taxes separately.

## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0G · behavior
> Bill totals include the processing fee.
> coordinates: `src/bill.rs` · symbol: `crate::bill::compute_bill` · fp: `amount + fee`

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0H · behavior
> Tax uses integer division over the base rate.
> coordinates: `src/tax.rs` · symbol: `crate::tax::compute_tax` · fp: `amount * rate / 100`
";
    write_repo_file(
        repo.path(),
        "src/bill.rs",
        "pub fn compute_bill(amount: i64, fee: i64) -> i64 {\n    amount + fee\n}\n",
    );
    write_repo_file(
        repo.path(),
        "src/tax.rs",
        "pub fn compute_tax(amount: i64, rate: i64) -> i64 {\n    amount * rate / 100\n}\n",
    );
    write_repo_file(repo.path(), "observatory/billing/charges.md", charges_note);
    let bill_meta = live_star_meta_for(
        charges_note,
        "star_01JDXK3M9Q7Z4V8B2N6C5T1R0G",
        "con_01JDXK3M9Q7Z4V8B2N6C5T1R0F",
        "Stars",
        "agent",
        "pulse_initial",
        "pulse_initial",
    );
    let tax_meta = live_star_meta_for(
        charges_note,
        "star_01JDXK3M9Q7Z4V8B2N6C5T1R0H",
        "con_01JDXK3M9Q7Z4V8B2N6C5T1R0F",
        "Stars",
        "agent",
        "pulse_initial",
        "pulse_initial",
    );
    write_repo_file(
        repo.path(),
        "observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0G.md",
        &bill_meta,
    );
    write_repo_file(
        repo.path(),
        "observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0H.md",
        &tax_meta,
    );
    git_ok(repo.path(), &["add", "."]);
    git_ok(repo.path(), &["commit", "-m", "Add bill and tax stars"]);

    git_ok(repo.path(), &["checkout", "-b", "feat/orders"]);
    write_repo_file(
        repo.path(),
        "src/bill.rs",
        "pub fn compute_bill(amount: i64, fee: i64, handling: i64) -> i64 {\n    amount + fee + handling\n}\n",
    );
    git_ok(repo.path(), &["add", "src/bill.rs"]);
    git_ok(repo.path(), &["commit", "-m", "Change bill calculation"]);
    git_ok(repo.path(), &["checkout", "main"]);

    let preview = prepare_branch_switch(repo.path(), "feat/orders", false).expect("preview");

    let mut watchers = FakeWatcherControl::new();
    let outcome =
        execute_branch_switch(repo.path(), &preview, None, &mut watchers).expect("switch");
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
    // Real Git repo: create branch `feat/same-oid` at the same OID and switch externally.
    let repo = init_sky_git_repo();
    let shared_oid = git_ok(repo.path(), &["rev-parse", "HEAD"]);
    git_ok(repo.path(), &["branch", "feat/same-oid"]);
    git_ok(repo.path(), &["checkout", "feat/same-oid"]);
    let head_before = git_ok(repo.path(), &["rev-parse", "HEAD"]);
    let reflog_before = git_ok(repo.path(), &["reflog", "-n", "5", "--format=%H:%gs"]);

    let mut watchers = FakeWatcherControl::new();
    let mut pulsation = FakePulsationControl::new();
    let mut notifier = FakeBranchNotifier::new();

    let input = ExternalHeadChangeInput {
        old_branch: "main".to_owned(),
        old_oid: shared_oid.clone(),
        new_branch: "feat/same-oid".to_owned(),
        new_oid: shared_oid,
        pulsation_active: true,
    };
    let outcome = handle_external_head_change(
        repo.path(),
        &input,
        &mut watchers,
        &mut pulsation,
        &mut notifier,
    )
    .expect("external same-OID switch detected");

    assert!(
        watchers.events.contains(&"pause"),
        "watcher fake must record pause on external HEAD switch"
    );
    assert_eq!(
        pulsation.paused_count, 1,
        "pulsation fake must record pause when pulsation is active"
    );
    assert!(
        !notifier.messages.is_empty(),
        "notifier fake must record user warning"
    );
    assert_eq!(
        git_ok(repo.path(), &["rev-parse", "HEAD"]),
        head_before,
        "Sky must not move HEAD on external switch"
    );
    assert_eq!(
        git_ok(repo.path(), &["reflog", "-n", "5", "--format=%H:%gs"]),
        reflog_before,
        "Sky must not run git switch on external HEAD change"
    );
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
    // Real Git repo with a commit authored by Alex introducing an invalid Star.
    let repo = init_sky_git_repo();
    let invalid_note = VALID_ORDER_NOTE.replace(
        "Shipping is added to the subtotal when calculating an order total.",
        "Broken git arrival missing terminal punctuation",
    );
    write_repo_file(repo.path(), "observatory/billing/order.md", &invalid_note);
    git_ok(repo.path(), &["add", "observatory/billing/order.md"]);
    let msg = "Update billing docs\n\nIkore-Publication: pub_01JDXK3M9Q7Z4V8B2N6C5T1R0A\n";
    git_ok(
        repo.path(),
        &[
            "-c",
            "user.name=Alex",
            "-c",
            "user.email=alex@example.test",
            "commit",
            "-m",
            msg,
        ],
    );

    let report = import_git_commit(
        repo.path(),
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

    // Verify observable state via runtime state API and disk bytes.
    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let status = read_star_runtime_state(repo.path(), &star_id).expect("read star runtime state");
    assert_eq!(
        status.state,
        StarState::Quarantined,
        "invalid Git arrival Star must be quarantined in state"
    );
    assert_eq!(
        status.human_attempt_count, 0,
        "Git arrival must not increment human-edit failure counter"
    );
    assert_eq!(
        fs::read_to_string(repo.path().join("observatory/billing/order.md"))
            .expect("read order.md"),
        invalid_note,
        "invalid Git arrival must never be auto-reverted on disk"
    );
}

#[test]
#[ignore = "sky-red:4g:BS-R10"]
fn sky_red_bs_r10_isolates_conflicted_constellation_and_never_creates_resolution_commit() {
    // Real Git merge conflict in `observatory/billing/order.md` while `decisions.md` stays clean.
    let repo = init_sky_git_repo();
    git_ok(repo.path(), &["checkout", "-b", "feat/conflict"]);
    let theirs_note = VALID_ORDER_NOTE.replace(
        "Shipping is added to the subtotal when calculating an order total.",
        "Shipping is waived for express member orders in the total calculation.",
    );
    write_repo_file(repo.path(), "observatory/billing/order.md", &theirs_note);
    git_ok(repo.path(), &["add", "observatory/billing/order.md"]);
    git_ok(repo.path(), &["commit", "-m", "Theirs edit to order star"]);

    git_ok(repo.path(), &["checkout", "main"]);
    let ours_note = VALID_ORDER_NOTE.replace(
        "Shipping is added to the subtotal when calculating an order total.",
        "Shipping plus tax is added to the subtotal when calculating an order total.",
    );
    write_repo_file(repo.path(), "observatory/billing/order.md", &ours_note);
    git_ok(repo.path(), &["add", "observatory/billing/order.md"]);
    git_ok(repo.path(), &["commit", "-m", "Ours edit to order star"]);

    // Trigger a genuine merge conflict; non-zero exit is expected here.
    let merge_out = git_cmd(repo.path(), &["merge", "feat/conflict"]);
    assert!(
        !merge_out.status.success(),
        "divergent edits to the same Star line must produce a real Git merge conflict"
    );
    let conflicted_disk = fs::read_to_string(repo.path().join("observatory/billing/order.md"))
        .expect("read conflicted order.md");
    assert!(
        conflicted_disk.contains("<<<<<<<"),
        "conflicted Constellation must contain real Git conflict markers"
    );

    let commit_count_before = git_ok(repo.path(), &["rev-list", "--count", "HEAD"]);
    let head_before = git_ok(repo.path(), &["rev-parse", "HEAD"]);

    // Before resolution: conflicted Constellation is isolated; sibling stays searchable.
    let order_status =
        read_constellation_runtime_state(repo.path(), "observatory/billing/order.md")
            .expect("read conflicted constellation state");
    assert_eq!(
        order_status.status,
        ConstellationIsolationStatus::IsolatedConflict
    );
    let decisions_status =
        read_constellation_runtime_state(repo.path(), "observatory/billing/decisions.md")
            .expect("read clean sibling constellation state");
    assert_eq!(
        decisions_status.status,
        ConstellationIsolationStatus::Searchable
    );

    // Resolve conflict choosing Ours for star_a; Sky must never create a resolution commit.
    let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let _outcome = resolve_constellation_merge_conflict(
        repo.path(),
        "observatory/billing/order.md",
        &[(star_a, ConflictSide::Ours)],
    )
    .expect("constellation merge resolution");

    assert_eq!(
        git_ok(repo.path(), &["rev-list", "--count", "HEAD"]),
        commit_count_before,
        "conflict resolution must never create a new Git commit"
    );
    assert_eq!(
        git_ok(repo.path(), &["rev-parse", "HEAD"]),
        head_before,
        "HEAD must not advance on conflict resolution"
    );
    let resolved_disk = fs::read_to_string(repo.path().join("observatory/billing/order.md"))
        .expect("read resolved order.md");
    assert!(
        !resolved_disk.contains("<<<<<<<"),
        "resolved Constellation on disk must have conflict markers removed"
    );
}

#[test]
#[ignore = "sky-red:4g:BS-R11"]
fn sky_red_bs_r11_isolates_duplicate_star_id_and_honors_existing_tombstone() {
    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());

    // Case 1: duplicate live Star ID across two Constellations on disk.
    let repo_dup = init_sky_git_repo();
    write_repo_file(
        repo_dup.path(),
        "observatory/billing/a.md",
        VALID_ORDER_NOTE,
    );
    write_repo_file(
        repo_dup.path(),
        "observatory/billing/z.md",
        VALID_ORDER_NOTE,
    );

    let dup = resolve_duplicate_star_id(
        repo_dup.path(),
        &star_id,
        &[
            ("observatory/billing/a.md".to_owned(), 1),
            ("observatory/billing/z.md".to_owned(), 1),
        ],
        Some("observatory/billing/a.md"),
    )
    .expect("resolve duplicate Star ID");
    assert_eq!(dup.kept_path, "observatory/billing/a.md");
    assert_eq!(dup.quarantined_path, "observatory/billing/z.md");
    assert!(dup.proposed_new_id.is_some());
    assert_eq!(dup.error_code, BranchSwitchErrorCode::DuplicateStarId);
    let kept_disk = fs::read_to_string(repo_dup.path().join("observatory/billing/a.md"))
        .expect("read kept note");
    assert!(kept_disk.contains(&star_id.0));

    // Case 2: existing tombstone on disk prevails over any live duplicate copy.
    let repo_tomb = init_sky_git_repo();
    write_repo_file(
        repo_tomb.path(),
        "observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md",
        TOMBSTONE_STAR_META,
    );
    write_repo_file(
        repo_tomb.path(),
        "observatory/billing/a.md",
        VALID_ORDER_NOTE,
    );
    write_repo_file(
        repo_tomb.path(),
        "observatory/billing/z.md",
        VALID_ORDER_NOTE,
    );

    let _tomb_outcome = resolve_duplicate_star_id(
        repo_tomb.path(),
        &star_id,
        &[
            ("observatory/billing/a.md".to_owned(), 1),
            ("observatory/billing/z.md".to_owned(), 1),
        ],
        None,
    )
    .expect("resolve duplicate with tombstone on disk");
    let meta_disk = fs::read_to_string(
        repo_tomb
            .path()
            .join("observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md"),
    )
    .expect("read tombstone metadata file on disk");
    assert!(
        meta_disk.contains("tombstone"),
        "existing tombstone file on disk must prevail"
    );
    let runtime_status =
        read_star_runtime_state(repo_tomb.path(), &star_id).expect("read tombstone runtime state");
    assert_eq!(runtime_status.state, StarState::Tombstone);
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
    fs::create_dir_all(dir.path().join("observatory")).expect("mkdir observatory");
    fs::write(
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
    // Real Git merge conflict isolated to `observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md`.
    let repo = init_sky_git_repo();
    let meta_rel = "observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md";

    git_ok(repo.path(), &["checkout", "-b", "feat/retire"]);
    write_repo_file(repo.path(), meta_rel, TOMBSTONE_STAR_META);
    git_ok(repo.path(), &["add", meta_rel]);
    git_ok(repo.path(), &["commit", "-m", "Retire star to tombstone"]);

    git_ok(repo.path(), &["checkout", "main"]);
    let divergent_note = VALID_ORDER_NOTE.replace(
        "Shipping is added to the subtotal when calculating an order total.",
        "Shipping metadata points to a different revision than disk.",
    );
    let ours_meta = live_star_meta_for(
        &divergent_note,
        ORDER_STAR_ID,
        ORDER_CON_ID,
        "Stars",
        "human",
        "pulse_initial",
        "-",
    );
    write_repo_file(repo.path(), meta_rel, &ours_meta);
    git_ok(repo.path(), &["add", meta_rel]);
    git_ok(
        repo.path(),
        &["commit", "-m", "Update live metadata author"],
    );

    let merge_out = git_cmd(repo.path(), &["merge", "feat/retire"]);
    assert!(
        !merge_out.status.success(),
        "divergent metadata updates must produce a real Git conflict in .sky/stars/"
    );
    let conflicted_meta =
        fs::read_to_string(repo.path().join(meta_rel)).expect("read conflicted metadata file");
    assert!(conflicted_meta.contains("<<<<<<<"));

    let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());

    let incoherent = resolve_star_metadata_conflict(repo.path(), &star_a, ConflictSide::Ours)
        .expect_err("divergent callout and metadata must remain isolated");
    assert_eq!(incoherent.code, BranchSwitchErrorCode::StarMetadataConflict);

    let resolved = resolve_star_metadata_conflict(repo.path(), &star_a, ConflictSide::Theirs)
        .expect("coherent tombstone side resolves");
    assert!(
        resolved
            .star_states
            .iter()
            .any(|(id, state)| id == &star_a && *state == StarState::Tombstone)
    );

    // Check Constellation state via runtime API and callout + metadata bytes on disk.
    let con_status = read_constellation_runtime_state(repo.path(), "observatory/billing/order.md")
        .expect("read constellation state after metadata resolution");
    assert_eq!(con_status.status, ConstellationIsolationStatus::Searchable);

    let resolved_meta =
        fs::read_to_string(repo.path().join(meta_rel)).expect("read resolved metadata on disk");
    assert!(resolved_meta.contains("tombstone"));
    assert!(!resolved_meta.contains("<<<<<<<"));

    let order_disk = fs::read_to_string(repo.path().join("observatory/billing/order.md"))
        .expect("read order.md after tombstone resolution");
    assert!(
        !order_disk.contains(&star_a.0),
        "choosing coherent tombstone must remove the retired Star callout from the Constellation on disk"
    );
}
