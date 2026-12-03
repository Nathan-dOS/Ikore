//! Layer 3 red tests — Group 9: Human edits in the Observatory (`HE-R01`–`HE-R13`).

use std::fs;
use std::path::Path;

#[path = "support/published_observatory.rs"]
mod published;

use ikore_sky::coordinates::StarState;
use ikore_sky::human_edits::{
    EditorLifecycleEvent, EditorLifecycleObserver, HumanEditActionButton, HumanEditErrorCode,
    HumanEditsConfig, LocalRevisionClassification, apply_companion_fix,
    build_human_edit_notification, classify_local_revision, default_human_edits_config,
    evaluate_grace_period, initial_english_notice, open_observatory_editor_session,
    prepare_companion_fix_context, process_human_edit, reconcile_before_pulsation,
    revert_human_edit,
};
use ikore_sky::index::{EmbeddingProvider, IndexError};
use ikore_sky::observatory::StarId;

fn default_he_cfg() -> HumanEditsConfig {
    HumanEditsConfig {
        quiet_seconds: 30,
        revert_after_failures: 2,
    }
}

fn observe_publication(checkout: &Path, path: &str) {
    process_human_edit(
        checkout,
        path,
        0,
        &default_he_cfg(),
        &mut RecordingHumanEditEmbedder::new(),
    )
    .expect("observe the last valid published revision");
}

struct RecordingHumanEditEmbedder {
    batches: Vec<Vec<String>>,
}

impl RecordingHumanEditEmbedder {
    fn new() -> Self {
        Self {
            batches: Vec::new(),
        }
    }
}

impl EmbeddingProvider for RecordingHumanEditEmbedder {
    fn embed_batch(
        &mut self,
        inputs: &[String],
        _keep_alive: &str,
    ) -> Result<Vec<Vec<f32>>, IndexError> {
        self.batches.push(inputs.to_vec());
        Ok(inputs.iter().map(|_| vec![1.0_f32, 0.0]).collect())
    }

    fn check_model_digest(&mut self) -> Result<String, IndexError> {
        Ok("0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f".to_owned())
    }
}

struct RecordingEditorObserver {
    events: Vec<EditorLifecycleEvent>,
}

impl RecordingEditorObserver {
    fn new() -> Self {
        Self { events: Vec::new() }
    }
}

impl EditorLifecycleObserver for RecordingEditorObserver {
    fn on_event(&mut self, event: EditorLifecycleEvent) {
        self.events.push(event);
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
    let valid_note = published::seed_checkout(dir.path());
    observe_publication(dir.path(), "billing/order.md");
    let content = fs::read_to_string(&valid_note)
        .expect("read fixture note")
        .replace(
            "Shipping is added to the item subtotal when calculating an order total.",
            "Shipping is included in the final order total.",
        );
    fs::write(&valid_note, &content).expect("write English edit");
    let mut embedder = RecordingHumanEditEmbedder::new();

    let outcome = process_human_edit(
        dir.path(),
        "billing/order.md",
        0,
        &default_he_cfg(),
        &mut embedder,
    )
    .expect("valid English human edit accepted");
    assert!(!outcome.accepted_stars.is_empty());
    assert!(outcome.quarantined_stars.is_empty());

    let non_english = content.replace(
        "Shipping is included in the final order total.",
        "O frete do projeto é somado ao subtotal do pedido.",
    );
    fs::write(dir.path().join("observatory/billing/order.md"), non_english)
        .expect("write non-english edit");
    let err = process_human_edit(
        dir.path(),
        "billing/order.md",
        0,
        &default_he_cfg(),
        &mut embedder,
    )
    .expect_err("non-English edit must fail");
    assert_eq!(err.code, HumanEditErrorCode::EnglishRequired);
}

#[test]
#[ignore = "sky-red:4a:HE-R04"]
fn sky_red_he_r04_quarantines_only_broken_star_while_siblings_remain_searchable() {
    let dir = tempfile::tempdir().expect("tempdir");
    published::seed_checkout(dir.path());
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
    let valid = note.replace(
        "Broken star missing terminal punctuation",
        "The approved rule has terminal punctuation.",
    );
    let path = dir.path().join("observatory/billing/decisions.md");
    fs::write(&path, &valid).expect("write published siblings");
    published::seed_records(dir.path(), &valid);
    observe_publication(dir.path(), "billing/decisions.md");
    fs::write(&path, note).expect("write note");
    let mut embedder = RecordingHumanEditEmbedder::new();
    let outcome = process_human_edit(
        dir.path(),
        "billing/decisions.md",
        0,
        &default_he_cfg(),
        &mut embedder,
    )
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
    // Section 3.9: verify observable bytes on disk inside the Constellation file and in the
    // out-of-Git local preservation directory.
    let checkout = tempfile::tempdir().expect("checkout tempdir");
    let local_preserve = tempfile::tempdir().expect("out-of-git local preservation tempdir");
    let _ = published::seed_checkout(checkout.path());
    let note_path = checkout.path().join("observatory/billing/decisions.md");
    observe_publication(checkout.path(), "billing/decisions.md");

    let valid_text = "Billing stores all monetary amounts as integer minor units.";
    let invalid_human_edit = "Billing also handles gift cards without punctuation";
    let broken_note = fs::read_to_string(&note_path)
        .expect("read fixture note")
        .replace(valid_text, invalid_human_edit);
    fs::write(&note_path, broken_note).expect("write broken human edit");
    let revision = published::hash(&fs::read(&note_path).expect("read observed revision"));

    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0E".to_owned());

    let first = revert_human_edit(
        checkout.path(),
        local_preserve.path(),
        "billing/decisions.md",
        &star_id,
        &revision,
        true,
    )
    .expect("safe English edit reverts into Human notes");
    assert_eq!(first.star_state, StarState::Verified);

    // Idempotent replay with the same incident revision hash must not duplicate the Human notes entry.
    let _replay = revert_human_edit(
        checkout.path(),
        local_preserve.path(),
        "billing/decisions.md",
        &star_id,
        &revision,
        true,
    )
    .expect("idempotent replay avoids duplicate append");

    // 1. Verify Constellation file on disk: Star reverted to valid text and Human notes has the
    //    preserved English edit exactly once.
    let disk_note = fs::read_to_string(&note_path).expect("read reverted note from disk");
    assert!(
        disk_note.contains(valid_text),
        "reverted Star on disk must restore the last valid text"
    );
    let human_notes_idx = disk_note
        .find("## Human notes")
        .expect("Constellation on disk must contain ## Human notes");
    let human_notes_section = &disk_note[human_notes_idx..];
    assert_eq!(
        human_notes_section.matches(invalid_human_edit).count(),
        1,
        "safe English edit must be preserved in ## Human notes exactly once"
    );

    // 2. Verify local preservation file outside Git exists on disk with the preserved edit content.
    let preserved_path = first
        .local_preservation_path
        .expect("revert must write a local preservation file outside Git");
    assert!(
        preserved_path.starts_with(local_preserve.path()),
        "local preservation file must live outside the Git checkout"
    );
    assert!(
        preserved_path.exists(),
        "local preservation file must exist on disk"
    );
    let preserved_content =
        fs::read_to_string(&preserved_path).expect("read local preservation file");
    assert!(
        preserved_content.contains(invalid_human_edit),
        "local preservation file on disk must contain the preserved edit text"
    );
}

#[test]
#[ignore = "sky-red:4a:HE-R08"]
fn sky_red_he_r08_second_distinct_failure_auto_reverts_with_non_modal_red_banner() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = published::seed_checkout(dir.path());
    observe_publication(dir.path(), "billing/order.md");
    let valid = fs::read_to_string(&path).expect("read published note");
    let original = "Shipping is added to the item subtotal when calculating an order total.";
    fs::write(&path, valid.replace(original, "First unfinished edit")).expect("write invalid edit");
    let mut embedder = RecordingHumanEditEmbedder::new();
    process_human_edit(
        dir.path(),
        "billing/order.md",
        0,
        &default_he_cfg(),
        &mut embedder,
    )
    .expect("record the first invalid revision");
    fs::write(&path, valid.replace(original, "Second unfinished edit"))
        .expect("write invalid edit");
    let outcome = process_human_edit(
        dir.path(),
        "billing/order.md",
        1,
        &default_he_cfg(),
        &mut embedder,
    )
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
    // Section 3.9: verify tombstone file written on disk for human Star deletion, and verify via
    // injected fake EmbeddingProvider that editing only ## Human notes triggers zero embeddings.
    let dir = tempfile::tempdir().expect("tempdir");
    published::seed_checkout(dir.path());
    observe_publication(dir.path(), "billing/order.md");

    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let meta_path = dir
        .path()
        .join("observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md");

    // Part 1: human deletes Star callout from Constellation -> tombstone written on disk.
    let deleted_note = "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Order billing
region: src/billing
---
## Purpose

Calculates order totals with shipping.

## Stars

## Human notes

Removed obsolete billing behavior.
";
    let note_path = dir.path().join("observatory/billing/order.md");
    fs::write(&note_path, deleted_note).expect("write note with deleted star");

    let mut embedder = RecordingHumanEditEmbedder::new();
    let delete_outcome = process_human_edit(
        dir.path(),
        "billing/order.md",
        0,
        &default_he_cfg(),
        &mut embedder,
    )
    .expect("human deletion processed");
    assert!(delete_outcome.retired_stars.contains(&star_id));
    let tombstone_disk =
        fs::read_to_string(&meta_path).expect("read retired star metadata on disk");
    assert!(
        tombstone_disk.contains("tombstone"),
        "human Star deletion must retire the ID into a tombstone file on disk"
    );

    // Part 2: editing only ## Human notes triggers zero calls to the fake EmbeddingProvider.
    embedder.batches.clear();
    let notes_only_edit = deleted_note.replace(
        "Removed obsolete billing behavior.",
        "Updated human reminder note in English.",
    );
    fs::write(&note_path, notes_only_edit).expect("write Human notes only edit");
    let notes_outcome = process_human_edit(
        dir.path(),
        "billing/order.md",
        0,
        &default_he_cfg(),
        &mut embedder,
    )
    .expect("Human notes edit processed");
    assert!(notes_outcome.reembedded_stars.is_empty());
    assert!(
        embedder.batches.is_empty(),
        "editing ## Human notes only must not invoke EmbeddingProvider"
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
    let local_preserve = tempfile::tempdir().expect("local preserve");
    let path = published::seed_checkout(dir.path());
    observe_publication(dir.path(), "billing/order.md");
    let note = fs::read_to_string(&path)
        .expect("read published note")
        .replace(
            "Shipping is added to the item subtotal when calculating an order total.",
            &format!("Key {synthetic_secret}."),
        );
    fs::write(&path, &note).expect("write protected edit");
    let revision = published::hash(note.as_bytes());
    let err = revert_human_edit(
        dir.path(),
        local_preserve.path(),
        "billing/order.md",
        &star_id,
        &revision,
        true,
    )
    .expect_err("Revert on credential edit must fail with preservation_blocked");
    assert_eq!(err.code, HumanEditErrorCode::PreservationBlocked);
}

#[test]
#[ignore = "sky-red:4a:HE-R11"]
fn sky_red_he_r11_returns_valid_base_unavailable_without_overwriting_local_edit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let local_preserve = tempfile::tempdir().expect("local preserve");
    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let err = revert_human_edit(
        dir.path(),
        local_preserve.path(),
        "billing/order.md",
        &star_id,
        "rev-2",
        false,
    )
    .expect_err("missing valid base must fail safely");
    assert_eq!(err.code, HumanEditErrorCode::ValidBaseUnavailable);
}

#[test]
#[ignore = "sky-red:4h:HE-R12"]
fn sky_red_he_r12_displays_fixed_upfront_english_instruction_before_first_edit() {
    // Section 3.9: verify exact upfront notice text AND observe via fake EditorLifecycleObserver
    // that the notice is shown strictly before the first edit starts.
    let expected = "Write all Observatory documentation in English, including Human notes.";
    assert_eq!(initial_english_notice(), expected);

    let mut observer = RecordingEditorObserver::new();
    open_observatory_editor_session("billing/order.md", true, &mut observer);
    assert_eq!(
        observer.events,
        vec![
            EditorLifecycleEvent::NoticeShown(expected.to_owned()),
            EditorLifecycleEvent::EditStarted("billing/order.md".to_owned()),
        ],
        "upfront English instruction must be displayed strictly before the first edit"
    );
}

#[test]
#[ignore = "sky-red:4a:HE-R13"]
fn sky_red_he_r13_direct_purpose_edit_updates_section_base_without_mutating_stars() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = published::seed_checkout(dir.path());
    observe_publication(dir.path(), "billing/order.md");
    let edited_note = fs::read_to_string(&path)
        .expect("read published note")
        .replace(
            "Order billing calculates the final amount due including shipping.",
            "Order billing calculates totals with shipping.",
        );
    fs::write(path, edited_note).expect("edit section prose");
    let mut embedder = RecordingHumanEditEmbedder::new();
    let outcome = process_human_edit(
        dir.path(),
        "billing/order.md",
        0,
        &default_he_cfg(),
        &mut embedder,
    )
    .expect("valid Purpose edit accepted");
    assert!(outcome.updated_section_base.is_some());
    assert!(outcome.quarantined_stars.is_empty());
    let _keep_state_import = StarState::Verified;
}
