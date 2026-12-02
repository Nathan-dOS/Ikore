//! Layer 3 red tests — Group 3: Coordinates resolution, states, and shared cache (`CO-R01`, `CO-R14`, `CO-R15`, `CO-R16`, `E6`).

use std::fs;
use std::path::{Path, PathBuf};

use ikore_sky::coordinates::{
    CoordinateErrorCode, CoordinateSpec, CoordinateState, CoordinatesConfig, StarState,
    StarStateTransition, aggregate_star_state, resolve_coordinate, resolve_with_shared_cache,
    suggest_replacement_fp, validate_coordinate_f1_f5,
};
use ikore_sky::events::{
    SkyEventCause, SkyEventCauseKind, SkyEventKind, build_generation_event_envelopes,
};
use ikore_sky::observatory::{ConstellationId, StarId};

fn code_fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/code")
}

fn default_cfg() -> CoordinatesConfig {
    CoordinatesConfig {
        fp_min_chars: 8,
        fp_max_chars: 120,
        fp_min_identifier_chars: 3,
        fp_max_string_chars: 16,
        fp_max_digit_run: 8,
        fp_attempts: 2,
        max_parse_error_fraction: 0.05,
        cache_mb: 64,
    }
}

#[test]
#[ignore = "sky-red:4b:CO-R01"]
fn sky_red_co_r01_accepts_generic_path_fp_for_unknown_language_and_rejects_traversal() {
    let root = code_fixture_root();
    let cfg = default_cfg();

    let lua_spec = CoordinateSpec::Concrete {
        path: "src/billing/order.lua".to_owned(),
        symbol: None,
        fp: "return subtotal + shipping".to_owned(),
    };
    let resolved =
        validate_coordinate_f1_f5(&root, &lua_spec, &cfg).expect("unsupported language uses F1-F5");
    assert_eq!(resolved.state, CoordinateState::Verified);
    assert_eq!(resolved.resolved_symbol, None);
    assert_eq!(resolved.line, Some(2));

    let traversal = CoordinateSpec::Concrete {
        path: "../outside.lua".to_owned(),
        symbol: None,
        fp: "return subtotal + shipping".to_owned(),
    };
    let err =
        validate_coordinate_f1_f5(&root, &traversal, &cfg).expect_err("path traversal must fail");
    assert_eq!(err.code, CoordinateErrorCode::InvalidCoordinates);
}

#[test]
#[ignore = "sky-red:4b:CO-R14"]
fn sky_red_co_r14_suggests_unambiguous_body_fp_and_suppresses_ties_or_headers() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::create_dir_all(dir.path().join("src")).expect("mkdir");
    fs::write(
        dir.path().join("src/pay.py"),
        "def pay(amount, shipping):\n    audit.record()\n    return amount + shipping\n",
    )
    .expect("write pay.py");

    let suggested = suggest_replacement_fp(
        dir.path(),
        "src/pay.py",
        "pay.pay",
        "return subtotal + shipping",
        &default_cfg(),
    );
    assert_eq!(suggested.as_deref(), Some("return amount + shipping"));

    // Tie: two body lines share `shipping` -> must return None (remains stale without suggestion).
    fs::write(
        dir.path().join("src/pay_tie.py"),
        "def pay(amount, shipping):\n    audit.record(shipping)\n    return amount + shipping\n",
    )
    .expect("write pay_tie.py");
    assert_eq!(
        suggest_replacement_fp(
            dir.path(),
            "src/pay_tie.py",
            "pay_tie.pay",
            "return subtotal + shipping",
            &default_cfg(),
        ),
        None
    );

    // Body has only header + comment + pass -> never suggest `def pay():`.
    fs::write(
        dir.path().join("src/pay_empty.py"),
        "def pay():\n    # placeholder\n    pass\n",
    )
    .expect("write pay_empty.py");
    assert_eq!(
        suggest_replacement_fp(
            dir.path(),
            "src/pay_empty.py",
            "pay_empty.pay",
            "return subtotal + shipping",
            &default_cfg(),
        ),
        None
    );
}

#[test]
#[ignore = "sky-red:4b:CO-R15"]
fn sky_red_co_r15_preserves_pending_and_marks_missing_file_stale_without_line() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cfg = default_cfg();

    let pending = resolve_coordinate(dir.path(), &CoordinateSpec::Pending, &cfg)
        .expect("pending never resolves by presumption");
    assert_eq!(pending.state, CoordinateState::Pending);
    assert_eq!(pending.line, None);

    let missing = resolve_coordinate(
        dir.path(),
        &CoordinateSpec::Concrete {
            path: "src/deleted_file.rs".to_owned(),
            symbol: None,
            fp: "return subtotal + shipping".to_owned(),
        },
        &cfg,
    )
    .expect("missing file resolves to stale");
    assert_eq!(missing.state, CoordinateState::Stale);
    assert_eq!(missing.line, None);
}

#[test]
#[ignore = "sky-red:4b:CO-R16"]
fn sky_red_co_r16_aggregates_star_state_by_contract_precedence() {
    assert_eq!(
        aggregate_star_state(
            false,
            false,
            &[CoordinateState::Verified, CoordinateState::Stale]
        ),
        StarState::Stale
    );
    assert_eq!(
        aggregate_star_state(
            false,
            false,
            &[CoordinateState::Verified, CoordinateState::Unverified]
        ),
        StarState::Unverified
    );
    assert_eq!(
        aggregate_star_state(false, false, &[CoordinateState::Pending]),
        StarState::Pending
    );
    assert_eq!(aggregate_star_state(false, false, &[]), StarState::Verified);
    assert_eq!(
        aggregate_star_state(false, true, &[CoordinateState::Verified]),
        StarState::Quarantined
    );
    assert_eq!(
        aggregate_star_state(true, true, &[CoordinateState::Stale]),
        StarState::Tombstone
    );
}

#[test]
#[ignore = "sky-red:4f:CO-R16"]
fn sky_red_co_r16_emits_single_batch_envelope_per_event_type_and_branch() {
    let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
    let transitions = vec![
        StarStateTransition {
            star_id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()),
            constellation_id: con_id.clone(),
            previous_state: StarState::Verified,
            state: StarState::Stale,
        },
        StarStateTransition {
            star_id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0C".to_owned()),
            constellation_id: con_id,
            previous_state: StarState::Verified,
            state: StarState::Stale,
        },
    ];
    let envelopes = build_generation_event_envelopes(
        "proj-1",
        "main",
        "deadbeef",
        4,
        SkyEventCause {
            kind: SkyEventCauseKind::Reindex,
            paths: vec!["src/billing/order.py".to_owned()],
        },
        &transitions,
    );
    assert_eq!(envelopes.len(), 1);
    assert_eq!(envelopes[0].event, SkyEventKind::StarsStale);
    assert_eq!(envelopes[0].stars.len(), 2);
}

#[test]
#[ignore = "sky-red:4b:E6"]
fn sky_red_e6_shared_coordinates_cache_deduplicates_concurrent_parses_with_single_flight() {
    let root = code_fixture_root();
    let stats = resolve_with_shared_cache(&root, "src/billing/order.rs", 15, 64)
        .expect("shared cache resolution");
    assert_eq!(stats.parse_invocations, 1);
    assert_eq!(stats.cache_hits, 14);
    assert!(stats.bytes_resident <= stats.max_bytes);
}
