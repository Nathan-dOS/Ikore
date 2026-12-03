//! Layer 3 red tests — Group 2: Fingerprint rules `F1`–`F8` (`CO-R06`–`CO-R13`).

use std::fs;
use std::path::{Path, PathBuf};

use ikore_sky::coordinates::{
    CoordinateErrorCode, CoordinateSpec, CoordinateState, CoordinatesConfig, CoordinatesEventSink,
    LanguageProfile, StarState, apply_symbol_update, check_f4_source_line, check_f5_forbidden_file,
    default_coordinates_config, record_fp_validation_attempt, resolve_coordinate,
    validate_coordinate_f1_f5, validate_fp_shape,
};
use ikore_sky::index::{
    EmbeddingModelPin, build_constellation_embedding_input, build_star_embedding_input,
};
use ikore_sky::observatory::{
    Constellation, ConstellationId, ConstellationType, Star, StarId, StarKind, StarRevisionBase,
};

#[path = "support/published_observatory.rs"]
mod published;

fn code_fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/code")
}

fn fp_config() -> CoordinatesConfig {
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
#[ignore = "sky-red:4b:CO-R06"]
fn sky_red_co_r06_f1_requires_exact_utf8_literal_without_whitespace_normalization() {
    let root = code_fixture_root();
    let config = default_coordinates_config();

    let exact = CoordinateSpec::Concrete {
        path: "src/billing/order.py".to_owned(),
        symbol: Some("billing.order.Order.total".to_owned()),
        fp: "return subtotal + shipping".to_owned(),
    };
    let resolved = validate_coordinate_f1_f5(&root, &exact, &config).expect("exact literal passes");
    assert_eq!(resolved.state, CoordinateState::Verified);
    assert!(resolved.line.is_some());

    let extra_space = CoordinateSpec::Concrete {
        path: "src/billing/order.py".to_owned(),
        symbol: Some("billing.order.Order.total".to_owned()),
        fp: "return  subtotal + shipping".to_owned(),
    };
    let err = validate_coordinate_f1_f5(&root, &extra_space, &config)
        .expect_err("whitespace mismatch must fail F1");
    assert_eq!(err.code, CoordinateErrorCode::FpNotFound);
}

#[test]
#[ignore = "sky-red:4b:CO-R07"]
fn sky_red_co_r07_f2_enforces_length_identifier_and_rejects_trivial_terminators() {
    let config = fp_config();
    validate_fp_shape("return subtotal + shipping", &config).expect("valid F2 shape");

    for bad in ["return;", "{}", "a + b", "line1\nline2", &"x".repeat(121)] {
        let err = validate_fp_shape(bad, &config).expect_err("invalid shape must fail F2");
        assert_eq!(err.code, CoordinateErrorCode::FpShape);
    }
}

#[test]
#[ignore = "sky-red:4b:CO-R08"]
fn sky_red_co_r08_f3_enforces_uniqueness_in_symbol_scope_or_whole_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
    fs::write(
        dir.path().join("src/dup.py"),
        "def first():\n    return subtotal + shipping\n\ndef second():\n    return subtotal + shipping\n\ndef repeated_inside():\n    x = total_value + total_value\n    return x\n",
    )
    .expect("write dup.py");
    let config = fp_config();

    let scoped_ok = CoordinateSpec::Concrete {
        path: "src/dup.py".to_owned(),
        symbol: Some("dup.first".to_owned()),
        fp: "return subtotal + shipping".to_owned(),
    };
    assert_eq!(
        validate_coordinate_f1_f5(dir.path(), &scoped_ok, &config)
            .expect("unique inside named symbol")
            .state,
        CoordinateState::Verified
    );

    let file_ambiguous = CoordinateSpec::Concrete {
        path: "src/dup.py".to_owned(),
        symbol: None,
        fp: "return subtotal + shipping".to_owned(),
    };
    assert_eq!(
        validate_coordinate_f1_f5(dir.path(), &file_ambiguous, &config)
            .expect_err("ambiguous across file must fail F3")
            .code,
        CoordinateErrorCode::FpNotUnique
    );

    let missing_symbol = CoordinateSpec::Concrete {
        path: "src/dup.py".to_owned(),
        symbol: Some("dup.nonexistent".to_owned()),
        fp: "return subtotal + shipping".to_owned(),
    };
    assert_eq!(
        validate_coordinate_f1_f5(dir.path(), &missing_symbol, &config)
            .expect_err("missing symbol must fail")
            .code,
        CoordinateErrorCode::SymbolNotFound
    );
}

#[test]
#[ignore = "sky-red:4b:CO-R09"]
fn sky_red_co_r09_f4_rejects_secrets_long_strings_long_digit_runs_and_credential_urls() {
    let config = fp_config();

    let long_digits = check_f4_source_line(
        "let account_id =",
        "let account_id = 123456789;",
        Some(LanguageProfile::Rust),
        &config,
    )
    .expect_err("9-digit run on source line must fail F4");
    assert_eq!(long_digits.code, CoordinateErrorCode::FpSecret);

    let long_string = check_f4_source_line(
        "let endpoint_label =",
        "let endpoint_label = \"12345678901234567\";",
        Some(LanguageProfile::Rust),
        &config,
    )
    .expect_err("17-char string literal must fail F4");
    assert_eq!(long_string.code, CoordinateErrorCode::FpSecret);

    let cred_url = check_f4_source_line(
        "let endpoint =",
        "let endpoint = \"https://user:pass@example.test/api\";",
        Some(LanguageProfile::Rust),
        &config,
    )
    .expect_err("URL with credential must fail F4");
    assert_eq!(cred_url.code, CoordinateErrorCode::FpSecret);
}

#[test]
#[ignore = "sky-red:4b:CO-R10"]
fn sky_red_co_r10_f5_blocks_sensitive_files_case_insensitively_before_fp_checks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let config = fp_config();

    for forbidden in [
        "config/.env.example",
        "certs/Server.PEM",
        "certs/private.key",
        "config/SECRETS.yaml",
    ] {
        let err =
            check_f5_forbidden_file(dir.path(), forbidden).expect_err("forbidden file must reject");
        assert_eq!(err.code, CoordinateErrorCode::FpForbiddenFile);
    }

    // F5 takes precedence even when fp shape is also invalid.
    let both_bad = CoordinateSpec::Concrete {
        path: "config/.env.example".to_owned(),
        symbol: None,
        fp: "{}".to_owned(),
    };
    let err = validate_coordinate_f1_f5(dir.path(), &both_bad, &config)
        .expect_err("F5 must take precedence over F2");
    assert_eq!(err.code, CoordinateErrorCode::FpForbiddenFile);
}

#[test]
#[ignore = "sky-red:4c:CO-R11"]
fn sky_red_co_r11_f6_excludes_fp_from_star_and_constellation_embeddings() {
    let pin = EmbeddingModelPin {
        tag: "nomic-embed-text:137m-v1.5-fp16".to_owned(),
        manifest_sha256: "0a109f422b47e3a30ba2b10eca18548e944e8a23073ee3f3e947efcf3c45e59f"
            .to_owned(),
        dimension: 768,
        max_context_tokens: 2048,
    };
    let star_a = Star {
        id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()),
        constellation_id: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()),
        heading: "Stars".to_owned(),
        kind: StarKind::Behavior,
        text: "Shipping is included in the order total.".to_owned(),
        primary_coordinate: Some(CoordinateSpec::Concrete {
            path: "src/billing/order.py".to_owned(),
            symbol: Some("billing.order.Order.total".to_owned()),
            fp: "return subtotal + shipping".to_owned(),
        }),
        also: Vec::new(),
        lines: Vec::new(),
        base: StarRevisionBase("1".repeat(64)),
    };
    let mut star_b = star_a.clone();
    star_b.primary_coordinate = Some(CoordinateSpec::Concrete {
        path: "src/billing/order.py".to_owned(),
        symbol: Some("billing.order.Order.total".to_owned()),
        fp: "let completely_different_fp_token = 42".to_owned(),
    });

    let proj_a = build_star_embedding_input("Order billing", &star_a, "proj-1", &pin, "v1")
        .expect("projection a");
    let proj_b = build_star_embedding_input("Order billing", &star_b, "proj-1", &pin, "v1")
        .expect("projection b");
    assert_eq!(proj_a.normalized_text, proj_b.normalized_text);
    assert_eq!(proj_a.cache_key_sha256, proj_b.cache_key_sha256);
    assert!(
        !proj_a
            .normalized_text
            .contains("return subtotal + shipping")
    );

    let con = Constellation {
        id: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()),
        relative_path: "billing/order.md".to_owned(),
        constellation_type: ConstellationType::Component,
        title: "Order billing".to_owned(),
        region: Some("src/billing".to_owned()),
        headings: vec!["Purpose".to_owned(), "Stars".to_owned()],
        stars: vec![star_a],
        lines: Vec::new(),
        human_notes: None,
    };
    let con_proj = build_constellation_embedding_input(&con, "proj-1", &pin, "v1")
        .expect("constellation projection")
        .expect("non-empty projection");
    assert!(
        !con_proj
            .normalized_text
            .contains("return subtotal + shipping")
    );
}

#[test]
#[ignore = "sky-red:4b:CO-R12"]
fn sky_red_co_r12_f7_relocates_renamed_symbol_without_mutating_markdown_and_guards_apply() {
    let dir = tempfile::tempdir().expect("tempdir");
    published::seed_checkout(dir.path());
    fs::write(
        dir.path().join("src/billing/order.py"),
        "class Order:\n    def amount(self, subtotal, shipping):\n        return subtotal + shipping\n",
    )
    .expect("write renamed symbol");

    let spec = CoordinateSpec::Concrete {
        path: "src/billing/order.py".to_owned(),
        symbol: Some("billing.order.Order.total".to_owned()),
        fp: "return subtotal + shipping".to_owned(),
    };
    let resolution =
        resolve_coordinate(dir.path(), &spec, &fp_config()).expect("relocate renamed symbol");
    assert_eq!(resolution.state, CoordinateState::Verified);
    assert_eq!(
        resolution.declared_symbol.as_deref(),
        Some("billing.order.Order.total")
    );
    assert_eq!(
        resolution.resolved_symbol.as_deref(),
        Some("billing.order.Order.amount")
    );
    assert_eq!(resolution.line, Some(3));
    assert!(resolution.pending_symbol_update);

    let conflict = apply_symbol_update(
        dir.path(),
        "billing/order.md",
        &StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()),
        &StarRevisionBase("0".repeat(64)),
    )
    .expect_err("stale base must return star_conflict");
    assert_eq!(conflict.code, CoordinateErrorCode::StarConflict);
}

struct RecordingFpEventSink {
    user_alerts: Vec<String>,
    quarantined: Vec<(StarId, String)>,
}

impl CoordinatesEventSink for RecordingFpEventSink {
    fn emit_user_alert(&mut self, message: &str) {
        self.user_alerts.push(message.to_owned());
    }

    fn emit_star_quarantined(&mut self, star_id: &StarId, execution_id: &str) {
        self.quarantined
            .push((star_id.clone(), execution_id.to_owned()));
    }
}

#[test]
#[ignore = "sky-red:4b:CO-R13"]
fn sky_red_co_r13_f8_quarantines_after_two_failed_attempts_and_emits_event() {
    let config = fp_config();
    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let err = ikore_sky::coordinates::CoordinateError {
        code: CoordinateErrorCode::FpNotUnique,
        message: "Fingerprint is not unique.".to_owned(),
    };
    let mut sink = RecordingFpEventSink {
        user_alerts: Vec::new(),
        quarantined: Vec::new(),
    };

    let first = record_fp_validation_attempt(
        "exec-1",
        &star_id,
        "item-a",
        Err(err.clone()),
        &config,
        &mut sink,
    );
    assert_eq!(first.attempts_used, 1);
    assert_ne!(first.state, StarState::Quarantined);
    assert!(
        sink.quarantined.is_empty(),
        "first failed attempt must not emit stars.quarantined"
    );

    let second =
        record_fp_validation_attempt("exec-1", &star_id, "item-a", Err(err), &config, &mut sink);
    assert_eq!(second.attempts_used, 2);
    assert_eq!(second.state, StarState::Quarantined);
    assert_eq!(
        sink.quarantined,
        vec![(star_id, "exec-1".to_owned())],
        "second failed attempt must emit stars.quarantined through the event sink"
    );
}
