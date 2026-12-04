//! Deduplication of Stars across the query groups of one batch (`SS-R14`, `ST-R05`, `4-Q42`).

use std::collections::{HashMap, HashSet};

use crate::observatory::StarId;

use super::{QueryResultGroup, ResultOrigin};

/// Deduplicates Stars across batch query groups keeping full Star in first match and `alsoFoundBy`/`sharedStarIds` (`SS-R14`).
///
/// The full hit stays in the first group that holds it and lists the later query indexes in
/// `also_found_by`. Each later group drops the hit and records its ID in `shared_star_ids`.
/// A Star is identified by its origin and its ID, so two sources never merge.
///
/// `shared_star_ids` carries only the ID, so an ID goes there only when it is unique in the
/// response (`4-Q51`). When two sources hold the same Star ID (a fork, for example), every
/// group delivers that Star in full with its `origin`, and no group refers to it by ID.
pub fn deduplicate_batch_groups(mut groups: Vec<QueryResultGroup>) -> Vec<QueryResultGroup> {
    let mut origins: HashMap<StarId, HashSet<ResultOrigin>> = HashMap::new();
    for star in groups.iter().flat_map(|group| &group.stars) {
        origins
            .entry(star.id.clone())
            .or_default()
            .insert(star.origin.clone());
    }
    let ambiguous = |id: &StarId| origins.get(id).is_some_and(|set| set.len() > 1);
    let mut first: HashMap<(ResultOrigin, StarId), (usize, usize)> = HashMap::new();
    for position in 0..groups.len() {
        let query_index = groups[position].query_index;
        let candidates = std::mem::take(&mut groups[position].stars);
        let mut kept = Vec::with_capacity(candidates.len());
        for star in candidates {
            if ambiguous(&star.id) {
                kept.push(star);
                continue;
            }
            let key = (star.origin.clone(), star.id.clone());
            if let Some(&(owner, slot)) = first.get(&key) {
                let holder = &mut groups[owner].stars[slot];
                if !holder.also_found_by.contains(&query_index) {
                    holder.also_found_by.push(query_index);
                }
                if !groups[position].shared_star_ids.contains(&star.id) {
                    groups[position].shared_star_ids.push(star.id);
                }
            } else {
                first.insert(key, (position, kept.len()));
                kept.push(star);
            }
        }
        groups[position].stars = kept;
    }
    groups
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::coordinates::StarState;
    use crate::observatory::{ConstellationId, StarKind, StarRevisionBase};
    use crate::search::StarHit;

    use super::*;

    fn hit(id: &str, origin: &str) -> StarHit {
        StarHit {
            id: StarId(id.to_owned()),
            origin: ResultOrigin::project(origin),
            base: StarRevisionBase("a".repeat(64)),
            kind: StarKind::Behavior,
            state: StarState::Verified,
            constellation: "observatory/note.md".to_owned(),
            constellation_id: ConstellationId("con_1".to_owned()),
            heading: "Stars".to_owned(),
            text: "text".to_owned(),
            coordinates: None,
            also: Vec::new(),
            lines: Vec::new(),
            similarity: None,
            also_found_by: Vec::new(),
        }
    }

    fn group(query_index: usize, stars: Vec<StarHit>) -> QueryResultGroup {
        QueryResultGroup {
            query_index,
            coverage: None,
            coverage_by_region: BTreeMap::new(),
            below_threshold: 0,
            truncated: false,
            stars,
            shared_star_ids: Vec::new(),
        }
    }

    fn ids(group: &QueryResultGroup) -> Vec<&str> {
        group.stars.iter().map(|s| s.id.0.as_str()).collect()
    }

    #[test]
    fn the_first_group_keeps_the_full_hit_and_every_later_group_references_it() {
        let deduped = deduplicate_batch_groups(vec![
            group(0, vec![hit("S1", "p"), hit("S2", "p")]),
            group(1, vec![hit("S3", "p"), hit("S1", "p")]),
            group(2, vec![hit("S1", "p"), hit("S2", "p"), hit("S4", "p")]),
        ]);
        assert_eq!(ids(&deduped[0]), ["S1", "S2"]);
        assert_eq!(deduped[0].stars[0].also_found_by, [1, 2]);
        assert_eq!(deduped[0].stars[1].also_found_by, [2]);
        assert_eq!(ids(&deduped[1]), ["S3"]);
        assert_eq!(deduped[1].shared_star_ids, [StarId("S1".to_owned())]);
        assert_eq!(ids(&deduped[2]), ["S4"]);
        assert_eq!(
            deduped[2].shared_star_ids,
            [StarId("S1".to_owned()), StarId("S2".to_owned())]
        );
        assert!(deduped[0].shared_star_ids.is_empty());
    }

    #[test]
    fn an_id_held_by_two_origins_is_always_delivered_in_full_and_never_shared() {
        let deduped = deduplicate_batch_groups(vec![
            group(0, vec![hit("S1", "project-a"), hit("S2", "project-a")]),
            group(
                1,
                vec![
                    hit("S1", "project-b"),
                    hit("S1", "project-a"),
                    hit("S2", "project-a"),
                ],
            ),
        ]);
        let origins: Vec<&str> = deduped[1]
            .stars
            .iter()
            .map(|star| star.origin.id.as_str())
            .collect();
        assert_eq!(
            ids(&deduped[1]),
            ["S1", "S1"],
            "ambiguous ID stays full (4-Q51)"
        );
        assert_eq!(origins, ["project-b", "project-a"]);
        assert_eq!(deduped[1].shared_star_ids, [StarId("S2".to_owned())]);
        assert!(deduped[0].stars[0].also_found_by.is_empty());
        assert_eq!(
            deduped[0].stars[1].also_found_by,
            [1],
            "a unique ID is still shared"
        );
    }

    #[test]
    fn groups_without_overlap_and_empty_batches_pass_through_unchanged() {
        assert!(deduplicate_batch_groups(Vec::new()).is_empty());
        let deduped = deduplicate_batch_groups(vec![
            group(0, vec![hit("S1", "p")]),
            group(1, Vec::new()),
            group(2, vec![hit("S2", "p")]),
        ]);
        assert_eq!(ids(&deduped[0]), ["S1"]);
        assert!(deduped[1].stars.is_empty() && deduped[1].shared_star_ids.is_empty());
        assert_eq!(ids(&deduped[2]), ["S2"]);
        assert!(deduped[0].stars[0].also_found_by.is_empty());
    }
}
