//! Line-weighted public-symbol coverage and coverage milestones (`SS-R15`, `SS-R16`, `4-Q46`).

use std::collections::BTreeMap;

use super::{CoverageReport, PublicSymbolSpan};

const GUIDANCE_MESSAGE: &str = "The more of your Sky is charted, the better Ikore works.";

/// Documented and total physical lines of a set of public symbols.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct LineTotals {
    pub(super) documented: u64,
    pub(super) total: u64,
}

impl LineTotals {
    pub(super) fn add(&mut self, span: &PublicSymbolSpan) {
        let lines = span.physical_lines as u64;
        self.total += lines;
        if span.has_verified_star {
            self.documented += lines;
        }
    }

    /// Coverage as a fraction. An empty denominator has no coverage, never zero.
    pub(super) fn fraction(self) -> Option<f64> {
        (self.total > 0).then(|| self.documented as f64 / self.total as f64)
    }
}

/// Whole percent of documented lines, rounded down, from the integer line counts (`4-Q46`).
///
/// The percentage is never derived from a floating-point fraction: `0.29 * 100.0` is
/// `28.999999999999996`, which would show 28%. An empty denominator has no percentage.
pub fn coverage_percent(documented_lines: u64, total_lines: u64) -> Option<u8> {
    if total_lines == 0 {
        return None;
    }
    let percent = u128::from(documented_lines) * 100 / u128::from(total_lines);
    u8::try_from(percent.min(100)).ok()
}

/// Computes line-weighted public-symbol coverage overall and per Region (`SS-R15`).
///
/// Each span is one definition counted once with its inclusive line interval. Nested symbols
/// are separate spans. The caller passes each definition only once (the union of symbols).
pub fn compute_sky_coverage(spans: &[PublicSymbolSpan]) -> CoverageReport {
    let mut overall = LineTotals::default();
    let mut regions: BTreeMap<&str, LineTotals> = BTreeMap::new();
    for span in spans {
        overall.add(span);
        regions.entry(span.region.as_str()).or_default().add(span);
    }
    let by_region = regions
        .into_iter()
        .filter_map(|(region, totals)| totals.fraction().map(|value| (region.to_owned(), value)))
        .collect();
    CoverageReport {
        overall: overall.fraction(),
        by_region,
        ui_label: coverage_label(overall.documented, overall.total),
        guidance_message: GUIDANCE_MESSAGE.to_owned(),
    }
}

/// `"Sky: N% charted"` from the integer line counts, or no text without a denominator.
///
/// An empty denominator has no percentage, so the label is empty and the interface (slice `4h`)
/// decides how to show the absence. The search response keeps `coverage: null` for it.
pub(super) fn coverage_label(documented_lines: u64, total_lines: u64) -> String {
    coverage_percent(documented_lines, total_lines)
        .map(|percent| format!("Sky: {percent}% charted"))
        .unwrap_or_default()
}

/// Checks whether crossing from `previous_pct` to `current_pct` emits a milestone notice (`SS-R16`).
///
/// A milestone `m` is crossed upwards when `previous < m <= current`. When one change crosses
/// several milestones, only the message of the largest appears.
pub fn check_coverage_milestone(
    previous_pct: u8,
    current_pct: u8,
    milestones: &[u8],
) -> Option<String> {
    milestones
        .iter()
        .copied()
        .filter(|milestone| previous_pct < *milestone && *milestone <= current_pct)
        .max()
        .map(|milestone| format!("Sky: {milestone}% charted"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(region: &str, name: &str, lines: usize, documented: bool) -> PublicSymbolSpan {
        PublicSymbolSpan {
            region: region.to_owned(),
            symbol_locator: name.to_owned(),
            physical_lines: lines,
            has_verified_star: documented,
        }
    }

    #[test]
    fn coverage_is_weighted_by_lines_overall_and_by_region() {
        let report = compute_sky_coverage(&[
            span("src/billing", "a", 30, true),
            span("src/billing", "b", 10, false),
            span("src/shipping", "c", 20, true),
            span("src/shipping", "d", 40, false),
        ]);
        assert_eq!(report.overall, Some(0.5));
        assert_eq!(report.by_region["src/billing"], 0.75);
        assert!((report.by_region["src/shipping"] - 20.0 / 60.0).abs() < 1e-12);
        assert_eq!(report.ui_label, "Sky: 50% charted");
    }

    #[test]
    fn nested_symbols_count_as_separate_units_and_zero_documented_is_zero_not_null() {
        let report = compute_sky_coverage(&[
            span("r", "outer", 10, false),
            span("r", "outer::inner", 4, false),
        ]);
        assert_eq!(report.overall, Some(0.0));
        assert_eq!(report.ui_label, "Sky: 0% charted");
        assert_eq!(compute_sky_coverage(&[]).overall, None);
    }

    #[test]
    fn an_empty_denominator_yields_no_coverage_and_never_claims_zero_percent() {
        let report = compute_sky_coverage(&[]);
        assert_eq!(report.overall, None);
        assert!(report.by_region.is_empty());
        // Without a denominator there is no percentage and no text: the interface (slice 4h)
        // decides how to present the absence.
        assert_eq!(report.ui_label, "");
        assert_eq!(coverage_percent(0, 0), None);
        assert_eq!(coverage_label(0, 0), "");
        // Measured lines with nothing documented are 0%, a number, not an absence.
        assert_eq!(coverage_label(0, 12), "Sky: 0% charted");
    }

    #[test]
    fn the_percent_rounds_down_from_the_integer_line_counts() {
        assert_eq!(coverage_percent(295, 1000), Some(29));
        assert_eq!(coverage_percent(29, 100), Some(29));
        assert_eq!(coverage_percent(1, 3), Some(33));
        assert_eq!(coverage_percent(2, 3), Some(66));
        assert_eq!(coverage_percent(99, 100), Some(99));
        assert_eq!(coverage_percent(100, 100), Some(100));
        assert_eq!(coverage_percent(0, 7), Some(0));
        // The trap: multiplying the fraction would show 28 for 29 out of 100.
        assert_eq!((0.29_f64 * 100.0).floor() as u8, 28);
        let report = compute_sky_coverage(&[
            span("r", "documented", 29, true),
            span("r", "other", 71, false),
        ]);
        assert_eq!(report.ui_label, "Sky: 29% charted");
    }

    #[test]
    fn only_an_upward_crossing_emits_and_it_names_the_largest_milestone() {
        let milestones = [25, 50, 75, 100];
        assert_eq!(
            check_coverage_milestone(24, 25, &milestones).as_deref(),
            Some("Sky: 25% charted")
        );
        assert_eq!(check_coverage_milestone(25, 25, &milestones), None);
        assert_eq!(check_coverage_milestone(30, 24, &milestones), None);
        assert_eq!(check_coverage_milestone(26, 49, &milestones), None);
        assert_eq!(
            check_coverage_milestone(10, 80, &milestones).as_deref(),
            Some("Sky: 75% charted")
        );
        assert_eq!(
            check_coverage_milestone(0, 100, &milestones).as_deref(),
            Some("Sky: 100% charted")
        );
        assert_eq!(check_coverage_milestone(0, 100, &[]), None);
    }
}
