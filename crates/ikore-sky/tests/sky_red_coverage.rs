//! Layer 3 red tests — Group 11: Sky line-weighted coverage and milestones (`SS-R15`, `SS-R16`).

use ikore_sky::search::{PublicSymbolSpan, check_coverage_milestone, compute_sky_coverage};

#[test]
#[ignore = "sky-red:4d:SS-R15"]
fn sky_red_ss_r15_computes_line_weighted_public_symbol_coverage_by_region_and_empty_denominator() {
    let spans = vec![
        PublicSymbolSpan {
            region: "src/billing".to_owned(),
            symbol_locator: "crate::billing::Order::total".to_owned(),
            physical_lines: 30,
            has_verified_star: true,
        },
        PublicSymbolSpan {
            region: "src/billing".to_owned(),
            symbol_locator: "crate::billing::Order::apply_discount".to_owned(),
            physical_lines: 70,
            has_verified_star: false,
        },
    ];
    let report = compute_sky_coverage(&spans);
    assert!((report.overall.expect("overall coverage") - 0.30).abs() < 1e-6);
    assert!((report.by_region["src/billing"] - 0.30).abs() < 1e-6);
    assert_eq!(report.ui_label, "Sky: 30% charted");
    assert_eq!(
        report.guidance_message,
        "The more of your Sky is charted, the better Ikore works."
    );

    let empty = compute_sky_coverage(&[]);
    assert_eq!(empty.overall, None);
    assert!(empty.by_region.is_empty());
}

#[test]
#[ignore = "sky-red:4d:SS-R16"]
fn sky_red_ss_r16_emits_coverage_milestone_only_on_upward_crossing() {
    let milestones = [25u8, 50, 75, 100];
    assert_eq!(
        check_coverage_milestone(24, 25, &milestones).as_deref(),
        Some("Sky: 25% charted")
    );
    assert_eq!(
        check_coverage_milestone(25, 25, &milestones),
        None,
        "staying at milestone must not re-emit"
    );
    assert_eq!(
        check_coverage_milestone(30, 24, &milestones),
        None,
        "crossing downward must not emit"
    );
}
