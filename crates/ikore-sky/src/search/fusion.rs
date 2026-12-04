//! Stage 3: Reciprocal Rank Fusion and the cosine cuts (`SS-R09`, `SS-R10`, `D10`).

use std::collections::HashSet;

use crate::observatory::StarId;

use super::{CutOutcome, RankedStarCandidate, SearchConfig};

/// Stage 3 `RRF` fusion across routed, flat, and BM25 lists (`SS-R09`, `D10`).
///
/// `RRF = Σ 1 / (rrf_k + position)` over the lists where the Star appears, with positions
/// counted from 1. The result is ordered by score, then by ID.
pub fn fuse_three_lists_rrf(
    routed: &[StarId],
    flat: &[StarId],
    lexical: &[StarId],
    rrf_k: usize,
) -> Vec<(StarId, f64)> {
    fuse_rrf(&[routed, flat, lexical], rrf_k)
}

/// `RRF` over any number of ranked lists of comparable keys.
pub(super) fn fuse_rrf<K: Ord + Clone + std::hash::Hash>(
    lists: &[&[K]],
    rrf_k: usize,
) -> Vec<(K, f64)> {
    let mut scores: std::collections::HashMap<K, f64> = std::collections::HashMap::new();
    for list in lists {
        let mut seen: HashSet<&K> = HashSet::new();
        for (index, key) in list.iter().enumerate() {
            if seen.insert(key) {
                *scores.entry(key.clone()).or_insert(0.0) += 1.0 / (rrf_k + index + 1) as f64;
            }
        }
    }
    let mut fused: Vec<(K, f64)> = scores.into_iter().collect();
    fused.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    fused
}

/// A candidate entering the cosine cuts, keyed by anything orderable.
pub(super) struct CutItem<K> {
    pub(super) key: K,
    pub(super) cosine: f64,
    pub(super) rrf_score: f64,
}

pub(super) struct Cut<K> {
    pub(super) selected: Vec<CutItem<K>>,
    pub(super) below_threshold: usize,
    pub(super) truncated: bool,
}

/// Applies real cosine absolute + relative cuts, selects top `max_stars` by `RRF`, and sorts by cosine desc (`SS-R10`, `C7`).
///
/// A candidate stays when its cosine reaches both `absolute_cosine_nomic` and
/// `relative_cut × highest cosine`. Both comparisons are inclusive and use no tolerance:
/// `0.8 × 0.85` is exactly `0.68` in `f64`, so `0.68` stays and `0.67` goes.
///
/// Here the highest cosine is the best of the candidates given. The search uses
/// [`apply_similarity_cuts_with_reference`], whose reference is the best eligible Star.
pub fn apply_similarity_cuts(
    candidates: &[RankedStarCandidate],
    config: &SearchConfig,
) -> CutOutcome {
    apply_similarity_cuts_with_reference(candidates, None, config)
}

/// Like [`apply_similarity_cuts`], with the cosine of the best eligible Star as the reference
/// of the relative cut (`SS-R10`).
///
/// `universe_best` is the highest cosine over the whole eligible universe of the query, which
/// can exceed every candidate: a list that was switched off, or an approximate search, may not
/// retrieve the best Star. The reference never lowers the floor below the best candidate, and
/// the absolute cut, the cap, the ties and the order do not change. The best Star is not added to
/// the candidates, so it takes no position in the fusion.
pub fn apply_similarity_cuts_with_reference(
    candidates: &[RankedStarCandidate],
    universe_best: Option<f64>,
    config: &SearchConfig,
) -> CutOutcome {
    let items: Vec<CutItem<StarId>> = candidates
        .iter()
        .map(|candidate| CutItem {
            key: candidate.star_id.clone(),
            cosine: candidate.cosine,
            rrf_score: candidate.rrf_score,
        })
        .collect();
    let cut = cut_candidates(items, config, universe_best);
    CutOutcome {
        selected: cut
            .selected
            .into_iter()
            .map(|item| RankedStarCandidate {
                star_id: item.key,
                cosine: item.cosine,
                rrf_score: item.rrf_score,
            })
            .collect(),
        below_threshold: cut.below_threshold,
        truncated: cut.truncated,
    }
}

pub(super) fn cut_candidates<K: Ord + Clone + std::hash::Hash>(
    candidates: Vec<CutItem<K>>,
    config: &SearchConfig,
    universe_best: Option<f64>,
) -> Cut<K> {
    let mut seen: HashSet<K> = HashSet::new();
    let unique: Vec<CutItem<K>> = candidates
        .into_iter()
        .filter(|item| seen.insert(item.key.clone()))
        .collect();
    let best_candidate = unique
        .iter()
        .map(|item| item.cosine)
        .fold(f64::NEG_INFINITY, f64::max);
    let best = universe_best.map_or(best_candidate, |reference| reference.max(best_candidate));
    let relative_floor = config.relative_cut * best;
    let (mut kept, dropped): (Vec<_>, Vec<_>) = unique.into_iter().partition(|item| {
        item.cosine >= config.absolute_cosine_nomic && item.cosine >= relative_floor
    });
    kept.sort_by(|a, b| {
        b.rrf_score
            .total_cmp(&a.rrf_score)
            .then_with(|| b.cosine.total_cmp(&a.cosine))
            .then_with(|| a.key.cmp(&b.key))
    });
    let truncated = kept.len() > config.max_stars;
    kept.truncate(config.max_stars);
    kept.sort_by(|a, b| {
        b.cosine
            .total_cmp(&a.cosine)
            .then_with(|| b.rrf_score.total_cmp(&a.rrf_score))
            .then_with(|| a.key.cmp(&b.key))
    });
    Cut {
        selected: kept,
        below_threshold: dropped.len(),
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::default_search_config;

    fn star(name: &str) -> StarId {
        StarId(format!("star_{name}"))
    }

    fn candidate(name: &str, cosine: f64, rrf_score: f64) -> RankedStarCandidate {
        RankedStarCandidate {
            star_id: star(name),
            cosine,
            rrf_score,
        }
    }

    #[test]
    fn rrf_sums_only_over_the_lists_where_a_star_appears() {
        let (a, b, c) = (star("A"), star("B"), star("C"));
        let fused = fuse_three_lists_rrf(
            &[b.clone(), a.clone()],
            &[a.clone(), c.clone(), b.clone()],
            std::slice::from_ref(&c),
            60,
        );
        let score = |id: &StarId| fused.iter().find(|(key, _)| key == id).map(|(_, s)| *s);
        assert!((score(&a).unwrap_or_default() - (1.0 / 62.0 + 1.0 / 61.0)).abs() < 1e-12);
        assert!((score(&b).unwrap_or_default() - (1.0 / 61.0 + 1.0 / 63.0)).abs() < 1e-12);
        assert!((score(&c).unwrap_or_default() - (1.0 / 62.0 + 1.0 / 61.0)).abs() < 1e-12);
        // A and C tie exactly and the smaller ID goes first; B (1/61 + 1/63) comes last.
        let order: Vec<_> = fused.iter().map(|(id, _)| id.clone()).collect();
        assert_eq!(order, [a, c, b]);
    }

    #[test]
    fn rrf_uses_the_first_position_of_a_repeated_star_and_the_requested_constant() {
        let a = star("A");
        let fused = fuse_three_lists_rrf(&[star("X"), a.clone(), a.clone()], &[], &[], 10);
        let score = fused.iter().find(|(id, _)| id == &a).map(|(_, s)| *s);
        assert_eq!(score, Some(1.0 / 12.0));
        assert!(fuse_three_lists_rrf(&[], &[], &[], 60).is_empty());
    }

    #[test]
    fn the_relative_cut_uses_the_best_cosine_and_stays_inclusive() {
        let config = default_search_config();
        let cut = apply_similarity_cuts(
            &[
                candidate("1", 0.80, 0.04),
                candidate("2", 0.68, 0.05),
                candidate("3", 0.67, 0.06),
            ],
            &config,
        );
        let kept: Vec<_> = cut.selected.iter().map(|c| c.star_id.clone()).collect();
        assert_eq!(kept, [star("1"), star("2")]);
        assert_eq!(cut.below_threshold, 1);
        assert!(!cut.truncated);
    }

    #[test]
    fn the_absolute_minimum_cuts_everything_when_even_the_best_is_below_it() {
        let config = default_search_config();
        let cut = apply_similarity_cuts(
            &[candidate("1", 0.34, 0.9), candidate("2", 0.30, 0.8)],
            &config,
        );
        assert!(cut.selected.is_empty());
        assert_eq!(cut.below_threshold, 2);
        assert!(!cut.truncated);
        let empty = apply_similarity_cuts(&[], &config);
        assert!(empty.selected.is_empty() && empty.below_threshold == 0 && !empty.truncated);
    }

    #[test]
    fn the_cap_picks_by_rrf_then_presents_by_cosine_and_reports_truncation() {
        let mut config = default_search_config();
        config.max_stars = 2;
        let cut = apply_similarity_cuts(
            &[
                candidate("1", 0.90, 0.01),
                candidate("2", 0.80, 0.09),
                candidate("3", 0.85, 0.08),
                candidate("4", 0.84, 0.02),
            ],
            &config,
        );
        // All four pass 0.765; the best two by RRF are 2 and 3; presented by cosine: 3, 2.
        let kept: Vec<_> = cut.selected.iter().map(|c| c.star_id.clone()).collect();
        assert_eq!(kept, [star("3"), star("2")]);
        assert!(cut.truncated);
        assert_eq!(cut.below_threshold, 0);
    }

    #[test]
    fn cosine_ties_present_by_rrf_and_then_by_identifier() {
        let config = default_search_config();
        let cut = apply_similarity_cuts(
            &[
                candidate("C", 0.8, 0.03),
                candidate("B", 0.8, 0.03),
                candidate("A", 0.8, 0.04),
            ],
            &config,
        );
        let kept: Vec<_> = cut.selected.iter().map(|c| c.star_id.clone()).collect();
        assert_eq!(kept, [star("A"), star("B"), star("C")]);
    }

    #[test]
    fn a_repeated_candidate_counts_once_in_the_dropped_total() {
        let config = default_search_config();
        let cut = apply_similarity_cuts(
            &[
                candidate("1", 0.9, 0.1),
                candidate("2", 0.1, 0.1),
                candidate("2", 0.1, 0.1),
            ],
            &config,
        );
        assert_eq!(cut.below_threshold, 1);
    }

    fn kept(outcome: &CutOutcome) -> Vec<StarId> {
        outcome.selected.iter().map(|c| c.star_id.clone()).collect()
    }

    #[test]
    fn a_reference_above_every_candidate_raises_the_relative_floor() {
        let config = default_search_config();
        let candidates = [candidate("1", 0.75, 0.04), candidate("2", 0.60, 0.05)];
        let plain = apply_similarity_cuts(&candidates, &config);
        assert_eq!(
            kept(&plain),
            [star("1")],
            "the best candidate sets the floor alone"
        );
        // The best eligible Star was not retrieved: 0.85 × 0.95 = 0.8075 cuts both.
        let referenced = apply_similarity_cuts_with_reference(&candidates, Some(0.95), &config);
        assert!(referenced.selected.is_empty());
        assert_eq!(referenced.below_threshold, 2);
        assert!(!referenced.truncated);
    }

    #[test]
    fn the_reference_floor_is_inclusive_and_the_absolute_cut_still_applies() {
        let config = default_search_config();
        let candidates = [
            candidate("1", 0.68, 0.04),
            candidate("2", 0.67, 0.05),
            candidate("3", 0.30, 0.06),
        ];
        // 0.8 × 0.85 is exactly 0.68: the reference keeps it and drops 0.67.
        let outcome = apply_similarity_cuts_with_reference(&candidates, Some(0.8), &config);
        assert_eq!(kept(&outcome), [star("1")]);
        assert_eq!(outcome.below_threshold, 2);
        // A low reference changes nothing below the absolute floor of 0.35.
        let low = apply_similarity_cuts_with_reference(&candidates, Some(0.3), &config);
        assert_eq!(kept(&low), [star("1"), star("2")]);
    }

    #[test]
    fn a_reference_below_the_best_candidate_never_lowers_the_floor() {
        let config = default_search_config();
        let candidates = [candidate("1", 0.90, 0.04), candidate("2", 0.70, 0.05)];
        let outcome = apply_similarity_cuts_with_reference(&candidates, Some(0.50), &config);
        assert_eq!(kept(&outcome), [star("1")]);
        let missing = apply_similarity_cuts_with_reference(&candidates, None, &config);
        assert_eq!(kept(&missing), kept(&outcome));
        let not_a_number =
            apply_similarity_cuts_with_reference(&candidates, Some(f64::NAN), &config);
        assert_eq!(kept(&not_a_number), kept(&outcome));
    }

    #[test]
    fn the_cap_the_ties_and_the_order_do_not_change_under_a_reference() {
        let mut config = default_search_config();
        config.max_stars = 2;
        let candidates = [
            candidate("C", 0.90, 0.03),
            candidate("B", 0.90, 0.03),
            candidate("A", 0.90, 0.04),
            candidate("D", 0.86, 0.09),
        ];
        let plain = apply_similarity_cuts(&candidates, &config);
        let referenced = apply_similarity_cuts_with_reference(&candidates, Some(0.90), &config);
        assert_eq!(kept(&plain), kept(&referenced));
        assert_eq!(plain.truncated, referenced.truncated);
        assert_eq!(plain.below_threshold, referenced.below_threshold);
        // D (0.86) has the best RRF and 0.86 ≥ 0.765, so it and A fill the two places;
        // they present by cosine, A first.
        assert_eq!(kept(&referenced), [star("A"), star("D")]);
        assert!(referenced.truncated);
    }
}
