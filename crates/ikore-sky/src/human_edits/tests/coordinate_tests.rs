use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

use super::DummyEmbedder;
use crate::coordinates::StarState;
use crate::human_edits::{
    HumanEditCheckpoint, HumanEditErrorCode, HumanEditStore, HumanEditsConfig, PREPARED_EDIT_HOOK,
    apply_companion_fix_with_store, default_human_edits_config, prepare_companion_fix_context,
    process_human_edit_with_store, revert_human_edit_with_store, sha256_hex,
};
use crate::observatory::{
    ConstellationId, StarAuthor, StarId, StarMetadataRecord, checkout_guard, compute_star_base,
    render_star_metadata_file,
};

const NOTE: &str = "billing/order.md";
const SOURCE: &str = "src/billing/order.rs";
const DECLARED_SYMBOL: &str = "crate::billing::order::old_total";
const ORIGINAL_TEXT: &str = "Shipping is included in the total.";
const SAME_SIZE_CHANGED_CODE: &str =
    "pub fn new_total(subtotal: i32, shipping: i32) -> i32 {\n    subtotal - shipping\n}\n";
const ORIGINAL_CODE: &str =
    "pub fn new_total(subtotal: i32, shipping: i32) -> i32 {\n    subtotal + shipping\n}\n";

struct Fixture {
    checkout: tempfile::TempDir,
    note: PathBuf,
    source: PathBuf,
    star_id: StarId,
    sibling_id: StarId,
    valid: String,
    valid_callout: String,
    store: HumanEditStore,
    embedder: DummyEmbedder,
}

impl Fixture {
    fn new() -> Self {
        let checkout = tempfile::tempdir().expect("checkout");
        let obs = checkout.path().join("observatory");
        let note = obs.join(NOTE);
        let source = checkout.path().join(SOURCE);
        fs::create_dir_all(obs.join("billing")).expect("notes");
        fs::create_dir_all(obs.join(".sky/stars")).expect("metadata");
        fs::create_dir_all(checkout.path().join("src/billing")).expect("code");
        fs::write(obs.join("sky.toml"), "format_version = 1\n").expect("observatory manifest");
        fs::write(&source, ORIGINAL_CODE).expect("write source");
        let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
        let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
        let sibling_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned());
        let valid_callout = format!(
            "> [!star] {} · behavior\n> {ORIGINAL_TEXT}\n> coordinates: `{SOURCE}` · symbol: `{DECLARED_SYMBOL}` · fp: `subtotal + shipping`",
            star_id.0,
        );
        let sibling = format!(
            "> [!star] {} · decision\n> Store all amounts as cents.",
            sibling_id.0,
        );
        let valid = format!(
            "---\ntype: component\nid: {}\ntitle: Order billing\n---\n## Purpose\n\nCalculates the amount due.\n\n## Stars\n\n{valid_callout}\n\n{sibling}\n",
            con_id.0,
        );
        fs::write(&note, &valid).expect("write note");
        for (id, callout) in [(&star_id, &valid_callout), (&sibling_id, &sibling)] {
            fs::write(
                obs.join(format!(".sky/stars/{}.md", id.0)),
                render_star_metadata_file(&StarMetadataRecord::Live {
                    star_id: id.clone(),
                    constellation_id: con_id.clone(),
                    base: compute_star_base(callout, &con_id, "Stars"),
                    author: StarAuthor::Agent,
                    origin_pulse: None,
                    last_pulse: None,
                }),
            )
            .expect("publish metadata");
        }
        let mut store = HumanEditStore::new();
        let mut embedder = DummyEmbedder { calls: 0 };
        process_human_edit_with_store(
            &mut store,
            "proj",
            checkout.path(),
            NOTE,
            &default_human_edits_config(),
            &mut embedder,
        )
        .expect("observe publication");
        assert_eq!(
            store
                .last_valid_star("proj", NOTE, &star_id)
                .expect("valid snapshot")
                .star_state,
            StarState::Verified,
        );
        Self {
            checkout,
            note,
            source,
            star_id,
            sibling_id,
            valid,
            valid_callout,
            store,
            embedder,
        }
    }

    fn process(&mut self) -> crate::human_edits::HumanEditOutcome {
        process_human_edit_with_store(
            &mut self.store,
            "proj",
            self.checkout.path(),
            NOTE,
            &default_human_edits_config(),
            &mut self.embedder,
        )
        .expect("process note")
    }
}

#[test]
fn prose_edit_relocates_unchanged_coordinate_and_preserves_declared_symbol() {
    let mut fixture = Fixture::new();
    let note = fixture
        .valid
        .replace(ORIGINAL_TEXT, "Shipping contributes to the amount due.");
    fs::write(&fixture.note, &note).expect("write edited prose");
    let result = fixture.process();
    assert_eq!(result.accepted_stars, [fixture.star_id.clone()]);
    assert!(result.quarantined_stars.is_empty());
    assert_eq!(
        fixture
            .store
            .last_valid_star("proj", NOTE, &fixture.star_id)
            .expect("valid snapshot")
            .star_state,
        StarState::Verified,
    );
    assert_eq!(fs::read_to_string(&fixture.note).expect("note bytes"), note);
    assert!(note.contains(DECLARED_SYMBOL));
    assert!(!note.contains("::new_total"));

    fs::write(&fixture.source, SAME_SIZE_CHANGED_CODE).expect("remove fingerprint");
    let result = fixture.process();
    assert!(result.quarantined_stars.is_empty());
    assert!(result.searchable_sibling_stars.contains(&fixture.star_id));
    assert_eq!(
        fixture
            .store
            .last_valid_star("proj", NOTE, &fixture.star_id)
            .expect("stale snapshot")
            .star_state,
        StarState::Stale,
    );
}

#[test]
fn ambiguous_changed_fingerprint_quarantines_only_target_and_apply_returns_f1_f5_error() {
    let mut fixture = Fixture::new();
    fs::write(
        &fixture.source,
        format!("{ORIGINAL_CODE}\nfn first(base: i32, fee: i32) -> i32 {{ base + fee }}\nfn second(base: i32, fee: i32) -> i32 {{ base + fee }}\n"),
    ).expect("write duplicate occurrences");
    let changed_coordinate = format!("> coordinates: `{SOURCE}` · fp: `base + fee`");
    let original_coordinate = fixture.valid_callout.lines().last().expect("coordinate");
    let amended = fixture
        .valid_callout
        .replace(original_coordinate, &changed_coordinate);
    let edited_note = fixture.valid.replace(&fixture.valid_callout, &amended);
    fs::write(&fixture.note, &edited_note).expect("edit coordinate");
    let result = fixture.process();
    assert_eq!(result.quarantined_stars, [fixture.star_id.clone()]);
    assert_eq!(
        result.searchable_sibling_stars,
        [fixture.sibling_id.clone()]
    );

    let hash = sha256_hex(edited_note.as_bytes());
    let error = apply_companion_fix_with_store(
        &mut fixture.store,
        "proj",
        fixture.checkout.path(),
        NOTE,
        &fixture.star_id,
        &hash,
        &hash,
        &amended,
    )
    .expect_err("Apply must reject an ambiguous fingerprint");
    assert_eq!(error.code, HumanEditErrorCode::FpNotUnique);
    assert_eq!(
        fs::read_to_string(&fixture.note).expect("untouched note"),
        edited_note
    );
}

#[test]
fn a_secret_in_origin_blocks_automatic_and_manual_preservation_and_companion() {
    let mut fixture = Fixture::new();
    let secret = "ghp_syntheticabcdefghijklmnop";
    fs::write(
        &fixture.source,
        ORIGINAL_CODE.replace(
            "subtotal + shipping",
            &format!("subtotal + shipping // {secret}"),
        ),
    )
    .expect("write protected origin line");
    let rejected = fixture.valid.replace(
        ORIGINAL_TEXT,
        "The updated description is missing its period",
    );
    fs::write(&fixture.note, &rejected).expect("write attempted edit");
    let config = HumanEditsConfig {
        revert_after_failures: 1,
        ..default_human_edits_config()
    };
    let error = process_human_edit_with_store(
        &mut fixture.store,
        "proj",
        fixture.checkout.path(),
        NOTE,
        &config,
        &mut fixture.embedder,
    )
    .expect_err("protected origin must fail before auto-revert");
    assert_eq!(error.code, HumanEditErrorCode::FpSecret);
    assert!(!error.message.contains(secret));

    let preserve = tempfile::tempdir().expect("outside preservation directory");
    let hash = sha256_hex(rejected.as_bytes());
    let error = revert_human_edit_with_store(
        &mut fixture.store,
        "proj",
        fixture.checkout.path(),
        preserve.path(),
        NOTE,
        &fixture.star_id,
        &hash,
        true,
    )
    .expect_err("protected origin must block Revert");
    assert_eq!(error.code, HumanEditErrorCode::PreservationBlocked);
    assert_eq!(
        fs::read_dir(preserve.path())
            .expect("preservation contents")
            .count(),
        0
    );
    assert_eq!(
        fs::read_to_string(&fixture.note).expect("untouched note"),
        rejected
    );
    assert!(
        !fixture
            .checkout
            .path()
            .join("observatory/.sky/recovery")
            .exists()
    );
    let companion = prepare_companion_fix_context(
        &fixture.star_id,
        &fixture.valid_callout,
        &rejected,
        HumanEditErrorCode::FpSecret,
    )
    .expect("local decision");
    assert!(companion.send_blocked_for_secret);
    assert!(companion.sanitized_edit.is_none());
}

struct HookReset;

impl Drop for HookReset {
    fn drop(&mut self) {
        PREPARED_EDIT_HOOK.with(|hook| hook.borrow_mut().take());
    }
}

#[test]
fn edit_validation_runs_before_guard_and_apply_rechecks_source_hash() {
    let mut fixture = Fixture::new();
    let hash = sha256_hex(fixture.valid.as_bytes());
    let proposed = fixture
        .valid_callout
        .replace(ORIGINAL_TEXT, "Shipping contributes to the amount due.");
    assert_eq!(ORIGINAL_CODE.len(), SAME_SIZE_CHANGED_CODE.len());

    let prepared = Rc::new(Cell::new((false, false)));
    let seen = Rc::clone(&prepared);
    let source = fixture.source.clone();
    let checkout = fixture.checkout.path().to_path_buf();
    let _hook_reset = HookReset;
    PREPARED_EDIT_HOOK.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move |phase| {
            let lock = checkout_guard(&checkout);
            let _guard = lock
                .try_lock()
                .expect("checkout guard must be free during preparation");
            let (markdown, code) = seen.get();
            match phase {
                HumanEditCheckpoint::Scan => seen.set((true, code)),
                HumanEditCheckpoint::Code => seen.set((markdown, true)),
                HumanEditCheckpoint::Commit => {
                    assert_eq!(seen.get(), (true, true));
                    fs::write(&source, SAME_SIZE_CHANGED_CODE)
                        .expect("simulate external code edit");
                }
            }
        }));
    });
    let error = apply_companion_fix_with_store(
        &mut fixture.store,
        "proj",
        fixture.checkout.path(),
        NOTE,
        &fixture.star_id,
        &hash,
        &hash,
        &proposed,
    )
    .expect_err("changed source must invalidate the prepared Apply");
    assert_eq!(error.code, HumanEditErrorCode::HumanEditChanged);
    assert_eq!(prepared.get(), (true, true));
    assert_eq!(
        fs::read_to_string(&fixture.note).expect("untouched note"),
        fixture.valid
    );
}
