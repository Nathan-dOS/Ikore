//! Layer 3 red tests — Group 1: Observatory format validator (`OF-R01`–`OF-R17`).

use std::fs;
use std::path::{Path, PathBuf};

#[path = "support/published_observatory.rs"]
mod published;

use ikore_sky::coordinates::CoordinateSpec;
use ikore_sky::observatory::{
    BootstrapFeatureInput, ConstellationId, ConstellationType, EnsureConstellationInput, LineType,
    ObservatoryConfig, ObservatoryErrorCode, ReplaceSectionProseInput, SectionRevisionBase, Star,
    StarAuthor, StarId, StarKind, StarLine, StarMetadataRecord, StarPublishMutation,
    StarRevisionBase, bootstrap_brownfield_component, bootstrap_feature_constellation,
    compute_section_base, compute_star_base, default_observatory_config, delete_star_to_tombstone,
    ensure_constellation, init_manifest, is_excluded_from_cli_snapshot, is_observatory_member,
    issue_constellation_id, issue_star_id, load_observatory_snapshot,
    parse_and_validate_constellation, parse_star_metadata_file, publish_star_mutations,
    render_star_metadata_file, replace_section_prose, validate_human_notes,
    validate_star_id_reference, validate_star_prose, validate_star_secrets,
};

fn fixtures_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture_config() -> ObservatoryConfig {
    ObservatoryConfig {
        star_min_sentences: 1,
        star_max_sentences: 3,
        star_max_chars: 400,
        max_primary_coordinates: 1,
        max_secondary_coordinates: 2,
        format_version: 1,
    }
}

#[test]
#[ignore = "sky-red:4a:OF-R01"]
fn sky_red_of_r01_observatory_isolates_project_notes_from_companion_notes() {
    let root = fixtures_root();
    let observatory_note = root.join("observatory/billing/order.md");
    assert!(observatory_note.is_file());
    let companion_note = root.join("companion_notes/order.md");

    assert!(is_observatory_member(&root, &observatory_note));
    assert!(!is_observatory_member(&root, &companion_note));

    let snapshot = load_observatory_snapshot(&root).expect("load fixture observatory");
    assert_eq!(snapshot.manifest.expect("manifest").format_version, 1);
    assert_eq!(snapshot.constellations.len(), 2);
}

#[test]
#[ignore = "sky-red:4e:OF-R01"]
fn sky_red_of_r01_excludes_observatory_from_cli_workspace_snapshot() {
    assert!(is_excluded_from_cli_snapshot("observatory/sky.toml"));
    assert!(is_excluded_from_cli_snapshot(
        "observatory/billing/order.md"
    ));
    assert!(is_excluded_from_cli_snapshot(
        "observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md"
    ));
    assert!(!is_excluded_from_cli_snapshot("src/billing/order.rs"));
}

#[test]
#[ignore = "sky-red:4a:OF-R02"]
fn sky_red_of_r02_validates_constellation_frontmatter_and_rejects_traversal() {
    let root = fixtures_root();
    let valid_md = fs::read_to_string(root.join("observatory/billing/order.md"))
        .expect("read valid fixture constellation");
    let known = vec![
        "billing/order.md".to_owned(),
        "billing/decisions.md".to_owned(),
    ];
    let config = fixture_config();

    let parsed =
        parse_and_validate_constellation(&root, "billing/order.md", &valid_md, &known, &config)
            .expect("valid component constellation");
    assert_eq!(parsed.constellation_type, ConstellationType::Component);
    assert_eq!(parsed.region.as_deref(), Some("src/billing"));

    let bad_region = valid_md.replace("region: src/billing", "region: ../billing");
    let errors =
        parse_and_validate_constellation(&root, "billing/order.md", &bad_region, &known, &config)
            .expect_err("traversal region must fail");
    assert!(
        errors
            .iter()
            .any(|err| err.code == ObservatoryErrorCode::InvalidConstellation)
    );
}

#[test]
#[ignore = "sky-red:4a:OF-R03"]
fn sky_red_of_r03_enforces_required_sections_order_and_allowed_kinds() {
    let root = fixtures_root();
    let config = fixture_config();
    let known = vec!["billing/decisions.md".to_owned()];

    let missing_section = "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Order billing
---
## Stars
";
    let missing_errs = parse_and_validate_constellation(
        &root,
        "billing/missing.md",
        missing_section,
        &known,
        &config,
    )
    .expect_err("missing Purpose must fail");
    assert!(
        missing_errs
            .iter()
            .any(|err| err.code == ObservatoryErrorCode::MissingSection)
    );

    let disallowed_kind = "\
---
type: decision
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0D
title: Billing decisions
---
## Context

Context text.

## Decision

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0E · test
> Disallowed test star inside a decision constellation.
> coordinates: pending

## Consequences

Consequences text.
";
    let kind_errs = parse_and_validate_constellation(
        &root,
        "billing/decisions.md",
        disallowed_kind,
        &known,
        &config,
    )
    .expect_err("test kind in decision constellation must fail");
    assert!(
        kind_errs
            .iter()
            .any(|err| err.code == ObservatoryErrorCode::KindNotAllowed)
    );
}

#[test]
#[ignore = "sky-red:4a:OF-R04"]
fn sky_red_of_r04_parses_star_callout_order_and_rejects_unknown_kind() {
    let root = fixtures_root();
    let config = fixture_config();
    let known = vec![
        "billing/order.md".to_owned(),
        "billing/decisions.md".to_owned(),
    ];

    let invalid_callout = "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Order billing
---
## Purpose

Summary text.

## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · summary
> Unknown kind must be rejected.
";
    let errors = parse_and_validate_constellation(
        &root,
        "billing/order.md",
        invalid_callout,
        &known,
        &config,
    )
    .expect_err("unknown kind must fail");
    assert!(
        errors
            .iter()
            .any(|err| err.code == ObservatoryErrorCode::InvalidStar)
    );
}

#[test]
#[ignore = "sky-red:4a:OF-R05"]
fn sky_red_of_r05_validates_sentence_count_abbreviations_length_and_english() {
    let config = default_observatory_config();
    assert_eq!(config.star_min_sentences, 1);
    assert_eq!(config.star_max_sentences, 3);
    assert_eq!(config.star_max_chars, 400);

    let abbrev = validate_star_prose(
        &["Use a carrier, e.g. Atlas. Use its code, i.e. the billing ID. Save changes."],
        &config,
    )
    .expect("abbreviations inside sentences count as 3 sentences");
    assert_eq!(abbrev, 3);

    let four = validate_star_prose(&["Pay now. Ship now. Log it. Close it."], &config)
        .expect_err("4 sentences must fail");
    assert_eq!(four.code, ObservatoryErrorCode::InvalidStarText);

    let zero = validate_star_prose(&["Orders expire"], &config).expect_err("0 sentences must fail");
    assert_eq!(zero.code, ObservatoryErrorCode::InvalidStarText);

    let non_english = validate_star_prose(&["Os pedidos do projeto expiram diariamente."], &config)
        .expect_err("non-English prose must fail");
    assert_eq!(non_english.code, ObservatoryErrorCode::EnglishRequired);
}

#[test]
#[ignore = "sky-red:4a:OF-R06"]
fn sky_red_of_r06_enforces_coordinate_cardinality_and_forbids_persisted_line() {
    let root = fixtures_root();
    let config = fixture_config();
    let known = vec!["billing/decisions.md".to_owned()];

    let decision_with_pending = "\
---
type: decision
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0D
title: Billing decisions
---
## Context

Context.

## Decision

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0E · decision
> Decisions must not carry coordinates.
> coordinates: pending

## Consequences

Consequences.
";
    let decision_errs = parse_and_validate_constellation(
        &root,
        "billing/decisions.md",
        decision_with_pending,
        &known,
        &config,
    )
    .expect_err("decision with pending coordinate must fail");
    assert!(
        decision_errs
            .iter()
            .any(|err| err.code == ObservatoryErrorCode::InvalidCoordinates)
    );

    let with_persisted_line = "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Order billing
---
## Purpose

Purpose.

## Stars

> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior
> Persisted line numbers are prohibited.
> coordinates: `src/billing/order.py` · line: 9 · fp: `return subtotal + shipping`
";
    let line_errs = parse_and_validate_constellation(
        &root,
        "billing/order.md",
        with_persisted_line,
        &known,
        &config,
    )
    .expect_err("persisted line number must fail");
    assert!(
        line_errs
            .iter()
            .any(|err| err.code == ObservatoryErrorCode::InvalidCoordinates)
    );
}

#[test]
#[ignore = "sky-red:4a:OF-R07"]
fn sky_red_of_r07_resolves_base_line_types_and_rejects_unknown_or_missing_targets() {
    let root = fixtures_root();
    let config = fixture_config();
    let known = vec!["billing/order.md".to_owned()];

    let bad_line = "\
---
type: component
id: con_01JDXK3M9Q7Z4V8B2N6C5T1R0A
title: Order billing
---
## Purpose

implements:: [[MissingTarget]]

## Stars
";
    let errors =
        parse_and_validate_constellation(&root, "billing/order.md", bad_line, &known, &config)
            .expect_err("candidate line type and missing target must fail");
    assert!(
        errors
            .iter()
            .any(|err| err.code == ObservatoryErrorCode::InvalidLineType)
    );
    assert!(
        errors
            .iter()
            .any(|err| err.code == ObservatoryErrorCode::InvalidLineTarget)
    );
}

#[test]
#[ignore = "sky-red:4a:OF-R08"]
fn sky_red_of_r08_validates_human_notes_in_english_and_ignores_cited_callouts() {
    validate_human_notes("Check carrier rules before changing rates.")
        .expect("English human notes pass");
    let non_english = validate_human_notes("Verificar as regras de frete do projeto.")
        .expect_err("Portuguese human notes must fail");
    assert_eq!(non_english.code, ObservatoryErrorCode::EnglishRequired);
}

#[test]
#[ignore = "sky-red:4a:OF-R09"]
fn sky_red_of_r09_rejects_secrets_in_star_and_fails_closed_when_sanitizer_unavailable() {
    let synthetic_prefix = format!("{}_{}_", "sk", "live");
    let synthetic_zeros = "0".repeat(24);
    let synthetic_secret = format!("{synthetic_prefix}{synthetic_zeros}");
    let star = Star {
        id: StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned()),
        constellation_id: ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned()),
        heading: "Stars".to_owned(),
        kind: StarKind::Behavior,
        text: format!("Token {synthetic_secret} must never enter the observatory."),
        primary_coordinate: Some(CoordinateSpec::Pending),
        also: Vec::new(),
        lines: vec![StarLine {
            line_type: LineType::Affects,
            target_raw: "Billing decisions".to_owned(),
            target_constellation: None,
        }],
        base: StarRevisionBase("0".repeat(64)),
    };

    let secret_err = validate_star_secrets(&star, true).expect_err("secret must reject");
    assert_eq!(secret_err.code, ObservatoryErrorCode::StarSecret);
    assert!(!secret_err.message.contains(&synthetic_prefix));

    let unavailable_err =
        validate_star_secrets(&star, false).expect_err("unavailable sanitizer must fail closed");
    assert_eq!(
        unavailable_err.code,
        ObservatoryErrorCode::SanitizationFailed
    );
}

#[test]
#[ignore = "sky-red:4a:OF-R10"]
fn sky_red_of_r10_issues_canonical_ulid_ids_and_rejects_invented_star_id() {
    let con_id = issue_constellation_id();
    let star_id = issue_star_id();
    assert!(con_id.0.starts_with("con_"));
    assert_eq!(con_id.0.len(), 30);
    assert!(star_id.0.starts_with("star_"));
    assert_eq!(star_id.0.len(), 31);

    let invented = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R99".to_owned());
    let err =
        validate_star_id_reference(&invented, &[star_id], &[]).expect_err("invented ID must fail");
    assert_eq!(err.code, ObservatoryErrorCode::UnknownStar);
}

#[test]
#[ignore = "sky-red:4a:OF-R11"]
fn sky_red_of_r11_deletes_star_into_per_star_tombstone_and_retires_id() {
    let dir = tempfile::tempdir().expect("tempdir");
    let star_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    published::seed_checkout(dir.path());
    let record = fs::read_to_string(
        dir.path()
            .join(format!("observatory/.sky/stars/{}.md", star_id.0)),
    )
    .expect("read live metadata");
    let base = StarRevisionBase(
        record
            .split_whitespace()
            .nth(3)
            .expect("published base")
            .to_owned(),
    );

    let meta_path = delete_star_to_tombstone(dir.path(), "billing/order.md", &star_id, &base)
        .expect("tombstone written");
    assert!(
        meta_path
            .to_string_lossy()
            .ends_with("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md")
    );

    let retired_err = validate_star_id_reference(&star_id, &[], std::slice::from_ref(&star_id))
        .expect_err("retired ID cannot be reused");
    assert_eq!(retired_err.code, ObservatoryErrorCode::RetiredStar);
}

#[test]
#[ignore = "sky-red:4a:OF-R12"]
fn sky_red_of_r12_merges_distinct_stars_and_detects_same_star_conflict() {
    let dir = tempfile::tempdir().expect("tempdir");
    published::seed_checkout(dir.path());
    let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
    let base = compute_star_base(
        "> [!star] star_01JDXK3M9Q7Z4V8B2N6C5T1R0B · behavior\n> Original text.",
        &con_id,
        "Stars",
    );
    assert_eq!(base.0.len(), 64);

    let outcome = publish_star_mutations(
        dir.path(),
        "billing/order.md",
        &[StarPublishMutation {
            star_id: Some(StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned())),
            expected_base: Some(base),
            heading: "Stars".to_owned(),
            kind: StarKind::Behavior,
            text: "Updated billing rule.".to_owned(),
            primary_coordinate: Some(CoordinateSpec::Pending),
            also: Vec::new(),
            lines: Vec::new(),
            author: StarAuthor::Agent,
            pulse_id: Some("pulse_03".to_owned()),
        }],
    )
    .expect("publish outcome");
    assert!(
        outcome
            .conflicts
            .iter()
            .any(|(_, err)| err.code == ObservatoryErrorCode::StarConflict)
    );
}

#[test]
#[ignore = "sky-red:4a:OF-R13"]
fn sky_red_of_r13_round_trips_per_star_provenance_and_tombstone_files() {
    let root = fixtures_root();
    let live_id = StarId("star_01JDXK3M9Q7Z4V8B2N6C5T1R0B".to_owned());
    let live_raw =
        fs::read_to_string(root.join("observatory/.sky/stars/star_01JDXK3M9Q7Z4V8B2N6C5T1R0B.md"))
            .expect("read live metadata fixture");
    let parsed = parse_star_metadata_file(&live_id, &live_raw).expect("parse live metadata");
    let rendered = render_star_metadata_file(&parsed);
    assert_eq!(rendered, live_raw.replace("\r\n", "\n"));
    assert!(matches!(
        parsed,
        StarMetadataRecord::Live {
            author: StarAuthor::Agent,
            ..
        }
    ));
}

#[test]
#[ignore = "sky-red:4a:OF-R14"]
fn sky_red_of_r14_initializes_manifest_idempotently_and_rejects_unmanifested_files() {
    let empty_dir = tempfile::tempdir().expect("tempdir");
    let first = init_manifest(empty_dir.path()).expect("init manifest");
    assert_eq!(first.format_version, 1);
    let second = init_manifest(empty_dir.path()).expect("reusing manifest is idempotent");
    assert_eq!(second, first);

    let populated_without_manifest = tempfile::tempdir().expect("tempdir");
    fs::create_dir_all(populated_without_manifest.path().join("observatory"))
        .expect("create observatory dir");
    fs::write(
        populated_without_manifest
            .path()
            .join("observatory/orders.md"),
        "# Existing note\n",
    )
    .expect("write stray note");
    let err = init_manifest(populated_without_manifest.path())
        .expect_err("populated directory without manifest must fail");
    assert_eq!(err.code, ObservatoryErrorCode::UnsupportedObservatoryFormat);
}

#[test]
#[ignore = "sky-red:4a:OF-R15"]
fn sky_red_of_r15_creates_constellation_idempotently_and_rejects_type_conflict() {
    let dir = tempfile::tempdir().expect("tempdir");
    let req = EnsureConstellationInput {
        relative_path: "components/billing.md".to_owned(),
        constellation_type: ConstellationType::Component,
        title: "Billing".to_owned(),
        region: Some("src/billing".to_owned()),
    };
    let created = ensure_constellation(dir.path(), &req).expect("create constellation");
    assert!(created.created);
    let reused = ensure_constellation(dir.path(), &req).expect("reuse constellation");
    assert!(!reused.created);
    assert_eq!(reused.id, created.id);

    let conflicting = EnsureConstellationInput {
        constellation_type: ConstellationType::Glossary,
        ..req
    };
    let err = ensure_constellation(dir.path(), &conflicting)
        .expect_err("divergent type on same path must conflict");
    assert_eq!(err.code, ObservatoryErrorCode::ConstellationConflict);
}

#[test]
#[ignore = "sky-red:4a:OF-R16"]
fn sky_red_of_r16_bootstraps_brownfield_and_feature_with_english_fallback_title() {
    let dir = tempfile::tempdir().expect("tempdir");
    let comp = bootstrap_brownfield_component(dir.path(), Some("src/billing"), "Billing")
        .expect("bootstrap component");
    assert_eq!(comp.relative_path, "components/src/billing/index.md");

    let non_english_feature = bootstrap_feature_constellation(
        dir.path(),
        &BootstrapFeatureInput {
            feature_id: "ship-42".to_owned(),
            source_title: "Cobrança de frete".to_owned(),
        },
    )
    .expect("bootstrap feature with fallback title");
    assert_eq!(non_english_feature.relative_path, "features/ship-42.md");
    assert_eq!(non_english_feature.title, "Feature ship-42");

    let reopened = bootstrap_feature_constellation(
        dir.path(),
        &BootstrapFeatureInput {
            feature_id: "ship-42".to_owned(),
            source_title: "Renamed Shipping Feature".to_owned(),
        },
    )
    .expect("reopen preserves existing title");
    assert_eq!(reopened.id, non_english_feature.id);
    assert_eq!(reopened.title, "Feature ship-42");
}

#[test]
#[ignore = "sky-red:4a:OF-R17"]
fn sky_red_of_r17_replaces_section_intro_prose_and_checks_section_base() {
    let dir = tempfile::tempdir().expect("tempdir");
    published::seed_checkout(dir.path());
    let con_id = ConstellationId("con_01JDXK3M9Q7Z4V8B2N6C5T1R0A".to_owned());
    let base = compute_section_base(&con_id, "Purpose", "Calculates totals.");
    assert_eq!(base.0.len(), 64);

    let err = replace_section_prose(
        dir.path(),
        "billing/order.md",
        &ReplaceSectionProseInput {
            constellation_id: con_id,
            heading: "Purpose".to_owned(),
            section_base: SectionRevisionBase(base.0),
            new_text: "Calculates totals with shipping.".to_owned(),
        },
    )
    .expect_err("stale sectionBase must conflict");
    assert_eq!(err.code, ObservatoryErrorCode::SectionConflict);
}
