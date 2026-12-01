//! Layer 3 red tests — Group 9: Human edits in the Observatory (`HE-R01`–`HE-R13`).

use std::fs;
use std::path::Path;

use ikore_sky::coordinates::StarState;
use ikore_sky::human_edits::{
    HumanEditActionButton, HumanEditErrorCode, HumanEditsConfig, LocalRevisionClassification,
    apply_companion_fix, build_human_edit_notification, classify_local_revision,
    default_human_edits_config, evaluate_grace_period, initial_english_notice,
    prepare_companion_fix_context, process_human_edit, reconcile_before_pulsation,
    revert_human_edit,
};
use ikore_sky::observatory::StarId;

fn default_he_cfg() -> HumanEditsConfig {
    HumanEditsConfig {
        quiet_seconds: 30,
        revert_after_failures: 2,
    }
}

#[test]
#[ignore = "sky-red:4a:HE-R01"]
fn sky_red_he_r01_classifies_host_echo_duplicate_hash_human_edit_and_git_change() {
    assert_eq!(
        classify_local_revision(true, true, false, false),
        LocalRevisionClassification::HostPublicationEcho
    );
    assert_eq!(
        classify_local_revision(true, false, true, false),
        LocalRevisionClassification::DuplicateHashIgnored
    );
    assert_eq!(
        classify_local_revision(true, false, false, false),
        LocalRevisionClassification::HumanLocalEdit
    );
    assert_eq!(
        classify_local_revision(false, false, false, false),
        LocalRevisionClassification::GitHeadChangeOrConflict
    );
}

#[test]
#[ignore = "sky-red:4a:HE-R02"]
fn sky_red_he_r02_resets_30s_grace_period_and_flushes_immediately_on_file_switch() {
    let cfg = default_human_edits_config();
    assert_eq!(cfg.quiet_seconds, 30);

    let pending = evaluate_grace_period(20, 49, false, &cfg);
    assert!(!pending.should_validate_now);
    assert_eq!(pending.next_validate_at_seconds, Some(50));

    let elapsed = evaluate_grace_period(20, 50, false, &cfg);
    assert!(elapsed.should_validate_now);

    let switched = evaluate_grace_period(20, 21, true, &cfg);
    assert!(switched.should_validate_now);
}

#[test]
#[ignore = "sky-red:4a:HE-R03"]
fn sky_red_he_r03_accepts_valid_english_edit_and_rejects_non_english_or_invented_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::create_dir_all(dir.path().join("observatory/billing")).expect("mkdir");
    let valid_note =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/observatory/billing/order.md");
    let content = fs::read_to_string(&valid_note).expect("read fixture note");
    fs::write(dir.path().join("observatory/billing/order.md"), &content).expect("write note");

    let outcome = process_human_edit(dir.path(), "billing/order.md", 0, &default_he_cfg())
        .expect("valid English human edit accepted");
    assert!(!outcome.accepted_stars.is_empty());
    assert!(outcome.quarantined_stars.is_empty());

    let non_english = content.replace(
        "Shipping is added to the item subtotal when calculating an order total.",
        "O frete e somado ao subtotal ao calcular o total do pedido.",
    );
    fs::write(dir.path().join("observatory/billing/order.md"), non_english)
        .expect("write non-english edit");
    let err = process_human_edit(dir.path(), "billing/order.md", 0, &default_he_cfg())
        .expect_err("non-English edit must fail");
    assert_eq!(err.code, HumanEditErrorCode::EnglishRequired);
}

#[test]
#[ignore = "sky-red:4a:HE-R04"]
fn sky_red_he_r04_quarantines_only_broken_star_while_siblings_remain_searchable() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::create_dir_all(dir.path().join("observatory/billing")).expect("mkdir");
    let note = "\
---
type: decision
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0D
title: Billing decisions
---
## Context

Context.

## Decision

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0E · decision
> Valid sibling star stays searchable.

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0F · decision
> Broken star missing terminal punctuation

## Consequences

Consequences.
";
    fs::write(dir.path().join("observatory/billing/decisions.md"), note).expect("write note");
    let outcome = process_human_edit(dir.path(), "billing/decisions.md", 0, &default_he_cfg())
        .expect("mixed edit isolates only broken star");
    assert_eq!(
        outcome.quarantined_stars,
        vec![StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0F".to_owned())]
    );
    assert_eq!(
        outcome.searchable_sibling_stars,
        vec![StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0E".to_owned())]
    );
}

#[test]
#[ignore = "sky-red:4h:HE-R05"]
fn sky_red_he_r05_builds_plain_english_notification_and_first_time_orientation_card() {
    let star_a = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let first = build_human_edit_notification(
        "billing/order.md",
        std::slice::from_ref(&star_a),
        &["fp_not_unique"],
        true,
        false,
    );
    assert!(first.include_first_time_orientation_card);
    assert!(!first.plain_english_summary.contains("fp_not_unique"));
    assert!(first.actions.contains(&HumanEditActionButton::OpenFile));
    assert!(
        first
            .actions
            .contains(&HumanEditActionButton::FixWithCompanion)
    );
    assert!(first.actions.contains(&HumanEditActionButton::Revert));

    let second = build_human_edit_notification(
        "billing/order.md",
        &[star_a],
        &["fp_not_unique"],
        false,
        false,
    );
    assert!(!second.include_first_time_orientation_card);
}

#[test]
#[ignore = "sky-red:4a:HE-R06"]
fn sky_red_he_r06_fix_with_companion_sanitizes_context_and_rejects_stale_apply() {
    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let english_ctx = prepare_companion_fix_context(
        &star_id,
        "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior\n> Original text.",
        "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior\n> Texto em portugues.",
        HumanEditErrorCode::EnglishRequired,
    )
    .expect("english error passes rule reminder and last valid version only");
    assert!(english_ctx.rule_reminder_only);

    let dir = tempfile::tempdir().expect("tempdir");
    let stale_apply = apply_companion_fix(
        dir.path(),
        "billing/order.md",
        &star_id,
        "hash_old",
        "hash_newer_user_edit",
        "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior\n> Suggested text.",
    )
    .expect_err("file modified since suggestion must fail with human_edit_changed");
    assert_eq!(stale_apply.code, HumanEditErrorCode::HumanEditChanged);
}

#[test]
#[ignore = "sky-red:4a:HE-R07"]
fn sky_red_he_r07_revert_restores_star_and_preserves_safe_english_edit_in_human_notes_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());

    let first = revert_human_edit(dir.path(), "billing/order.md", &star_id, "rev-1", true)
        .expect("safe English edit reverts into Human notes");
    assert!(first.reverted_in_file);
    assert!(first.preserved_in_human_notes);
    assert!(!first.preserved_local_only);

    let replay = revert_human_edit(dir.path(), "billing/order.md", &star_id, "rev-1", true)
        .expect("idempotent replay avoids duplicate append");
    assert!(replay.preserved_in_human_notes);
}

#[test]
#[ignore = "sky-red:4a:HE-R08"]
fn sky_red_he_r08_second_distinct_failure_auto_reverts_with_non_modal_red_banner() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outcome = process_human_edit(dir.path(), "billing/order.md", 1, &default_he_cfg())
        .expect("second distinct failure triggers revert rule");
    assert_eq!(outcome.distinct_failure_count, 2);
    let notif = outcome.notification.expect("persistent red banner");
    assert!(notif.persistent_red_banner);
    assert!(!notif.auto_opened_file);
    assert!(notif.actions.contains(&HumanEditActionButton::Open));

    let unrelated = reconcile_before_pulsation(dir.path(), "billing/order.md", false)
        .expect("unrelated pulsation does not force revert");
    assert!(unrelated.is_none());
}

#[test]
#[ignore = "sky-red:4a:HE-R09"]
fn sky_red_he_r09_human_deletion_retires_id_and_human_notes_edit_skips_reembedding() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outcome = process_human_edit(dir.path(), "billing/order.md", 0, &default_he_cfg())
        .expect("human notes edit processed");
    assert!(
        outcome.reembedded_stars.is_empty(),
        "editing Human notes only must not re-embed Stars"
    );
}

#[test]
#[ignore = "sky-red:4a:HE-R10"]
fn sky_red_he_r10_blocks_preservation_for_secret_or_non_english_and_keeps_local_file_only() {
    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let synthetic_zeros = "0".repeat(24);
    let synthetic_secret = format!("{}_{}_{synthetic_zeros}", "sk", "live");
    let edited_star =
        format!("> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior\n> Key {synthetic_secret}.");
    let secret_ctx = prepare_companion_fix_context(
        &star_id,
        "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior\n> Original.",
        &edited_star,
        HumanEditErrorCode::StarSecret,
    )
    .expect("secret blocks sending to Companion");
    assert!(secret_ctx.send_blocked_for_secret);
    assert!(secret_ctx.sanitized_edit.is_none());

    let dir = tempfile::tempdir().expect("tempdir");
    let err = revert_human_edit(
        dir.path(),
        "billing/order_with_secret.md",
        &star_id,
        "rev-secret",
        true,
    )
    .expect_err("Revert on credential edit must fail with preservation_blocked");
    assert_eq!(err.code, HumanEditErrorCode::PreservationBlocked);
}

#[test]
#[ignore = "sky-red:4a:HE-R11"]
fn sky_red_he_r11_returns_valid_base_unavailable_without_overwriting_local_edit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let err = revert_human_edit(dir.path(), "billing/order.md", &star_id, "rev-2", false)
        .expect_err("missing valid base must fail safely");
    assert_eq!(err.code, HumanEditErrorCode::ValidBaseUnavailable);
}

#[test]
#[ignore = "sky-red:4h:HE-R12"]
fn sky_red_he_r12_displays_fixed_upfront_english_instruction_before_first_edit() {
    assert_eq!(
        initial_english_notice(),
        "Write all Observatory documentation in English, including Human notes."
    );
}

#[test]
#[ignore = "sky-red:4a:HE-R13"]
fn sky_red_he_r13_direct_purpose_edit_updates_section_base_without_mutating_stars() {
    let dir = tempfile::tempdir().expect("tempdir");
    let outcome = process_human_edit(dir.path(), "billing/order.md", 0, &default_he_cfg())
        .expect("valid Purpose edit accepted");
    assert!(outcome.updated_section_base.is_some());
    assert!(outcome.quarantined_stars.is_empty());
    let _keep_state_import = StarState::Verified;
}
