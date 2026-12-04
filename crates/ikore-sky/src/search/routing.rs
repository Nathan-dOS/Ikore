//! Stage 1: route a query to ordinary seeds and pinned Constellations (`SS-R05`, `2-Q6`, `4-Q46`).

use std::collections::{BTreeSet, HashSet};

use crate::observatory::ConstellationId;

use super::{HostSearchContext, RoutingResult, SearchConfig, SearchQueryType};

/// Splits text into lower-case terms at every non-alphanumeric character (`4-Q46`).
pub(super) fn search_terms(text: &str) -> BTreeSet<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|term| !term.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Share of the distinct query terms that appear among the title terms (`4-Q46`).
///
/// A query without terms has no share, so the reinforcement is zero.
fn title_share(query_terms: &BTreeSet<String>, title: &str) -> f64 {
    if query_terms.is_empty() {
        return 0.0;
    }
    let title_terms = search_terms(title);
    let present = query_terms
        .iter()
        .filter(|term| title_terms.contains(*term))
        .count();
    present as f64 / query_terms.len() as f64
}

/// Routing score: cosine plus `title_boost` times the share of query terms in the title (`4-Q46`).
pub(super) fn routing_score(
    cosine: f64,
    query_terms: &BTreeSet<String>,
    title: &str,
    title_boost: f64,
) -> f64 {
    cosine + title_boost * title_share(query_terms, title)
}

/// Stage 1 routing: cosine + lexical `title_boost` -> top ordinary seeds + conditional pins (`SS-R05`, `2-Q6`).
///
/// This signature sees only IDs and titles, so it pins only the active feature Constellation.
/// [`route_constellations_with_paths`] also pins the `required_context_paths`.
pub fn route_constellations(
    query_type: SearchQueryType,
    query_tokens: &[&str],
    candidates: &[(ConstellationId, String, f64)],
    context: &HostSearchContext,
    config: &SearchConfig,
) -> RoutingResult {
    route_constellations_with_paths(query_type, query_tokens, candidates, &[], context, config)
}

/// Like [`route_constellations`], with the Constellation paths of the source so the valid
/// `required_context_paths` are pinned too (`SS-R05`).
///
/// A path is valid when it names a Constellation of the generation. A path may be written with
/// or without the leading `observatory/` folder. Pins exist only for `feature` and `stage`
/// queries and leave the ordinary competition, which frees their seed slot.
pub fn route_constellations_with_paths(
    query_type: SearchQueryType,
    query_tokens: &[&str],
    candidates: &[(ConstellationId, String, f64)],
    constellation_paths: &[(ConstellationId, String)],
    context: &HostSearchContext,
    config: &SearchConfig,
) -> RoutingResult {
    route_scored(
        query_type,
        query_tokens,
        candidates,
        constellation_paths,
        context,
        config,
        true,
    )
}

pub(super) fn route_scored(
    query_type: SearchQueryType,
    query_tokens: &[&str],
    candidates: &[(ConstellationId, String, f64)],
    constellation_paths: &[(ConstellationId, String)],
    context: &HostSearchContext,
    config: &SearchConfig,
    title_boost_enabled: bool,
) -> RoutingResult {
    let pinned = pinned_constellations(query_type, candidates, constellation_paths, context);
    let pinned_set: HashSet<&ConstellationId> = pinned.iter().collect();
    let query_terms: BTreeSet<String> = query_tokens
        .iter()
        .flat_map(|token| search_terms(token))
        .collect();
    let boost = if title_boost_enabled {
        config.title_boost
    } else {
        0.0
    };
    let mut seen: HashSet<&ConstellationId> = HashSet::new();
    let mut scored: Vec<(ConstellationId, f64)> = candidates
        .iter()
        .filter(|(id, _, _)| !pinned_set.contains(id) && seen.insert(id))
        .map(|(id, title, cosine)| {
            (
                id.clone(),
                routing_score(*cosine, &query_terms, title, boost),
            )
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    scored.truncate(config.seeds);
    RoutingResult {
        ordinary_seeds: scored,
        pinned_constellations: pinned,
    }
}

/// Feature and required-context Constellations pinned for `feature` and `stage` queries.
pub(super) fn pinned_constellations(
    query_type: SearchQueryType,
    candidates: &[(ConstellationId, String, f64)],
    constellation_paths: &[(ConstellationId, String)],
    context: &HostSearchContext,
) -> Vec<ConstellationId> {
    if !matches!(
        query_type,
        SearchQueryType::Feature | SearchQueryType::Stage
    ) {
        return Vec::new();
    }
    let exists = |id: &ConstellationId| {
        candidates.iter().any(|(candidate, _, _)| candidate == id)
            || constellation_paths
                .iter()
                .any(|(candidate, _)| candidate == id)
    };
    let mut pinned: Vec<ConstellationId> = Vec::new();
    if let Some(feature) = &context.active_feature_constellation
        && exists(feature)
    {
        pinned.push(feature.clone());
    }
    for required in &context.required_context_paths {
        let wanted = required.replace('\\', "/");
        let bare = wanted.strip_prefix("observatory/").unwrap_or(&wanted);
        let found = constellation_paths
            .iter()
            .find(|(_, path)| path == &wanted || path == bare);
        if let Some((id, _)) = found
            && !pinned.contains(id)
        {
            pinned.push(id.clone());
        }
    }
    pinned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(suffix: &str) -> ConstellationId {
        ConstellationId(format!("con_{suffix}"))
    }

    fn context(feature: Option<&str>, required: &[&str]) -> HostSearchContext {
        HostSearchContext {
            project_id: "proj".to_owned(),
            branch_ref: "main".to_owned(),
            head_oid: "head".to_owned(),
            execution_id: "exec".to_owned(),
            active_feature_constellation: feature.map(id),
            required_context_paths: required.iter().map(|path| (*path).to_owned()).collect(),
            active_stage_role: None,
            stage_allowed_kinds: None,
        }
    }

    fn candidate(suffix: &str, title: &str, cosine: f64) -> (ConstellationId, String, f64) {
        (id(suffix), title.to_owned(), cosine)
    }

    fn config() -> SearchConfig {
        super::super::default_search_config()
    }

    #[test]
    fn terms_are_lower_case_and_split_on_every_non_alphanumeric_character() {
        let terms: Vec<_> = search_terms("Order_billing, v2-API!").into_iter().collect();
        assert_eq!(terms, ["api", "billing", "order", "v2"]);
    }

    #[test]
    fn title_boost_is_proportional_to_the_share_of_distinct_query_terms() {
        let terms = search_terms("order billing order");
        let full = routing_score(0.5, &terms, "Order billing", 0.05);
        let half = routing_score(0.5, &terms, "Order tests", 0.05);
        let none = routing_score(0.5, &terms, "Carrier rates", 0.05);
        assert!((full - 0.55).abs() < 1e-12);
        assert!((half - 0.525).abs() < 1e-12);
        assert!((none - 0.5).abs() < 1e-12);
        assert_eq!(routing_score(0.5, &BTreeSet::new(), "Order", 0.05), 0.5);
    }

    #[test]
    fn title_boost_can_reorder_seeds_and_ablation_turns_it_off() {
        let candidates = vec![
            candidate("A", "Carrier rates", 0.80),
            candidate("B", "Order billing", 0.78),
        ];
        let ctx = context(None, &[]);
        let boosted = route_constellations(
            SearchQueryType::Project,
            &["order", "billing"],
            &candidates,
            &ctx,
            &config(),
        );
        assert_eq!(boosted.ordinary_seeds[0].0, id("B"));
        assert!((boosted.ordinary_seeds[0].1 - 0.83).abs() < 1e-12);
        let plain = route_scored(
            SearchQueryType::Project,
            &["order", "billing"],
            &candidates,
            &[],
            &ctx,
            &config(),
            false,
        );
        assert_eq!(plain.ordinary_seeds[0].0, id("A"));
        assert!((plain.ordinary_seeds[0].1 - 0.80).abs() < 1e-12);
    }

    #[test]
    fn ties_go_to_the_smaller_identifier_and_only_three_seeds_are_kept() {
        let candidates = vec![
            candidate("D", "d", 0.5),
            candidate("B", "b", 0.5),
            candidate("A", "a", 0.5),
            candidate("C", "c", 0.5),
            candidate("E", "e", 0.9),
        ];
        let route = route_constellations(
            SearchQueryType::Project,
            &[],
            &candidates,
            &context(None, &[]),
            &config(),
        );
        let seeds: Vec<_> = route
            .ordinary_seeds
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        assert_eq!(seeds, [id("E"), id("A"), id("B")]);
    }

    #[test]
    fn a_feature_that_would_rank_among_the_top_three_enters_once_and_frees_its_slot() {
        let candidates = vec![
            candidate("F", "Shipping feature", 0.95),
            candidate("A", "a", 0.90),
            candidate("B", "b", 0.80),
            candidate("C", "c", 0.70),
            candidate("D", "d", 0.60),
        ];
        let route = route_constellations(
            SearchQueryType::Feature,
            &[],
            &candidates,
            &context(Some("F"), &[]),
            &config(),
        );
        assert_eq!(route.pinned_constellations, [id("F")]);
        let seeds: Vec<_> = route
            .ordinary_seeds
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        assert_eq!(seeds, [id("A"), id("B"), id("C")]);
    }

    #[test]
    fn required_paths_pin_only_constellations_that_exist_and_never_twice() {
        let candidates = vec![
            candidate("F", "Feature", 0.1),
            candidate("A", "a", 0.9),
            candidate("B", "b", 0.8),
            candidate("C", "c", 0.7),
            candidate("D", "d", 0.6),
        ];
        let paths = vec![
            (id("F"), "features/shipping.md".to_owned()),
            (id("A"), "billing/order.md".to_owned()),
            (id("D"), "billing/tax.md".to_owned()),
        ];
        let ctx = context(
            Some("F"),
            &[
                "observatory/billing/order.md",
                "billing/tax.md",
                "observatory/missing/note.md",
                "observatory/features/shipping.md",
                "billing\\order.md",
            ],
        );
        let stage = route_constellations_with_paths(
            SearchQueryType::Stage,
            &[],
            &candidates,
            &paths,
            &ctx,
            &config(),
        );
        assert_eq!(stage.pinned_constellations, [id("F"), id("A"), id("D")]);
        let seeds: Vec<_> = stage
            .ordinary_seeds
            .iter()
            .map(|(id, _)| id.clone())
            .collect();
        assert_eq!(seeds, [id("B"), id("C")]);

        let project = route_constellations_with_paths(
            SearchQueryType::Project,
            &[],
            &candidates,
            &paths,
            &ctx,
            &config(),
        );
        assert!(project.pinned_constellations.is_empty());
        assert_eq!(project.ordinary_seeds.len(), 3);
    }

    #[test]
    fn the_frozen_signature_pins_only_the_feature() {
        let candidates = vec![candidate("F", "f", 0.1), candidate("A", "a", 0.9)];
        let route = route_constellations(
            SearchQueryType::Stage,
            &[],
            &candidates,
            &context(Some("F"), &["observatory/billing/order.md"]),
            &config(),
        );
        assert_eq!(route.pinned_constellations, [id("F")]);
        let unknown = route_constellations(
            SearchQueryType::Feature,
            &[],
            &candidates,
            &context(Some("MISSING"), &[]),
            &config(),
        );
        assert!(unknown.pinned_constellations.is_empty());
    }
}
