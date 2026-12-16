//! Unit tests for Sublayer 2D (`I43`, `I44`, `I50`, `N123`, `N124`, `N133`, `N138`, `N207`).

use ikore_contracts::AgentRole;
use ikore_contracts::identity::AgentLabel;

use super::agent_names::{
    AGENT_NAME_ADJECTIVES, AGENT_NAME_NOUNS, DeterministicNameRng, default_stage_agent_id,
    default_stage_label, format_agent_display_label, generate_agent_name,
};
use super::execution_summary::{format_short_hhmm, normalize_failure_signature};
use super::history_fts::{build_fts5_phrase_query, probe_bundled_fts5_support};
use super::timeline::TimelineEventKind;

#[test]
fn fts5_bundled_support_and_phrase_query_escape_paths_and_identifiers() {
    assert!(
        probe_bundled_fts5_support().expect("bundled rusqlite FTS5 probe"),
        "bundled rusqlite 0.41 must support FTS5 with unicode61 tokenchars"
    );

    assert_eq!(
        build_fts5_phrase_query("src/auth/login.rs"),
        "\"src/auth/login.rs\""
    );
    assert_eq!(build_fts5_phrase_query("cargo-test_1"), "\"cargo-test_1\"");
    assert_eq!(
        build_fts5_phrase_query("src/auth/login.rs panic+timeout"),
        "\"src/auth/login.rs\" AND \"panic+timeout\""
    );
    assert_eq!(
        build_fts5_phrase_query("  \"exact phrase\"  foo-bar.rs "),
        "\"exact phrase\" AND \"foo-bar.rs\""
    );
    assert_eq!(build_fts5_phrase_query("   "), "");
}

#[test]
fn agent_display_label_formats_english_was_history_when_renamed() {
    assert_eq!(format_agent_display_label("Cloud", "Cloud"), "Cloud");
    assert_eq!(
        format_agent_display_label("Cloud", "Cosmic Behavior"),
        "Cloud (was: Cosmic Behavior)"
    );
}

#[test]
fn deterministic_name_generator_uses_injected_rng_and_curated_wordlists() {
    let mut rng_a = DeterministicNameRng::new(0x000F_282D);
    let mut rng_b = DeterministicNameRng::new(0x000F_282D);

    let first_a = generate_agent_name(&mut rng_a);
    let first_b = generate_agent_name(&mut rng_b);
    assert_eq!(first_a, first_b);
    assert_eq!(first_a.as_str().split_whitespace().count(), 2);

    // Every combination of curated adjectives and nouns must produce a valid AgentLabel.
    for adj in AGENT_NAME_ADJECTIVES {
        assert!(!adj.trim().is_empty());
        assert!(AgentLabel::try_new(format!("{adj} {}", AGENT_NAME_NOUNS[0])).is_ok());
    }
    for noun in AGENT_NAME_NOUNS {
        assert!(!noun.trim().is_empty());
        assert!(AgentLabel::try_new(format!("{} {noun}", AGENT_NAME_ADJECTIVES[0])).is_ok());
    }
}

#[test]
fn default_stage_agent_ids_are_fixed_and_unique() {
    let mut ids = std::collections::HashSet::new();
    for role in AgentRole::ALL {
        let id = default_stage_agent_id(role);
        assert!(id.as_str().starts_with("default-"));
        assert!(!default_stage_label(role).is_empty());
        assert!(
            ids.insert(id.as_str().to_owned()),
            "duplicate default AgentId for {role:?}"
        );
    }
}

#[test]
fn failure_signature_normalizes_volatile_numbers_hashes_and_timestamps() {
    let sig_a = normalize_failure_signature(
        TimelineEventKind::Error,
        "Test auth::login_rejects_expired_token failed at 2026-12-16T10:03:00Z line 42 run a1b2c3d4e5f6",
    );
    let sig_b = normalize_failure_signature(
        TimelineEventKind::Error,
        "Test auth::login_rejects_expired_token failed at 2026-12-16T14:55:11Z line 99 run f0e1d2c3b4a5",
    );
    assert_eq!(sig_a, sig_b);
    assert_eq!(format_short_hhmm("2026-12-16T10:03:45Z"), "10:03");
    assert_eq!(format_short_hhmm("2026-12-16T15:00:00Z"), "15:00");
}

#[test]
fn g10_bound_terminal_event_content_caps_1mb_and_preserves_late_error_line() {
    let mut big = String::with_capacity(1_050_000);
    big.push_str("header line\n");
    while big.len() < 900_000 {
        big.push_str("normal compiler progress line 0123456789abcdef\n");
    }
    big.push_str("error[E0425]: late_symbol_900k missing in src/auth/login.rs\n");
    while big.len() < 1_050_000 {
        big.push_str("trailing filler line 0123456789abcdef\n");
    }
    let (bounded, errors, truncated) = crate::host::timeline::bound_terminal_event_content(&big);
    assert!(truncated);
    assert!(
        bounded.len()
            <= crate::host::timeline::TIMELINE_EVENT_CONTENT_MAX_BYTES
                + crate::host::timeline::TIMELINE_EVENT_ERROR_EXCERPT_MAX_BYTES
                + 128
    );
    assert!(errors.contains("late_symbol_900k"));
    assert!(bounded.contains("late_symbol_900k"));
    assert!(bounded.starts_with("header line\n"));
}
