//! Revalidation of Coordinates in files that changed since the generation (`SS-R14`, `ST-R02`, `CO-R15`).

use std::collections::{HashMap, HashSet};

use crate::coordinates::{
    CoordinateState, StarState, aggregate_star_state, default_coordinates_config,
    resolve_coordinate,
};
use crate::index::SnapshotCoordinate;

use super::source::SearchSource;

/// The Stars whose Coordinates were resolved again against the current checkout.
#[derive(Debug, Default)]
pub(super) struct Overlay {
    pub(super) changed: HashMap<usize, Revalidated>,
    /// Stars that can no longer be served, such as one whose fingerprint became protected content.
    pub(super) dropped: HashSet<usize>,
}

#[derive(Debug)]
pub(super) struct Revalidated {
    pub(super) state: StarState,
    pub(super) coordinates: Vec<SnapshotCoordinate>,
}

fn normalized(path: &str) -> String {
    path.replace('\\', "/")
}

/// Resolves again every Coordinate that points at a changed file.
///
/// Nothing happens without a checkout root: a source without code has nothing to resolve.
/// The new state, line, and resolved symbol replace the stored ones for this search only, and
/// the Star state is aggregated again. A resolution error removes the Star from the results,
/// so the next eligible Star takes its place before the cap.
pub(super) fn revalidate(source: &SearchSource) -> Overlay {
    let mut overlay = Overlay::default();
    let Some(root) = source.checkout_root.as_deref() else {
        return overlay;
    };
    if source.changed_files.is_empty() {
        return overlay;
    }
    let changed: HashSet<String> = source
        .changed_files
        .iter()
        .map(|path| normalized(path))
        .collect();
    let config = default_coordinates_config();
    for (index, star) in source.snapshot.rows.stars.iter().enumerate() {
        let touched = star.coordinates.iter().any(|coordinate| {
            coordinate
                .path
                .as_deref()
                .is_some_and(|path| changed.contains(path))
        });
        if !touched {
            continue;
        }
        let mut coordinates = Vec::with_capacity(star.coordinates.len());
        let mut failed = false;
        for coordinate in &star.coordinates {
            let stale = coordinate
                .path
                .as_deref()
                .is_some_and(|path| changed.contains(path));
            let spec = coordinate.spec();
            match (stale, spec) {
                (true, Some(spec)) => match resolve_coordinate(root, &spec, &config) {
                    Ok(resolution) => {
                        let mut updated = coordinate.clone();
                        updated.state = resolution.state;
                        updated.line = resolution.line;
                        updated.resolved_symbol = resolution.resolved_symbol;
                        coordinates.push(updated);
                    }
                    Err(_) => {
                        failed = true;
                        break;
                    }
                },
                _ => coordinates.push(coordinate.clone()),
            }
        }
        if failed {
            overlay.dropped.insert(index);
            continue;
        }
        let states: Vec<CoordinateState> = coordinates
            .iter()
            .map(|coordinate| coordinate.state)
            .collect();
        overlay.changed.insert(
            index,
            Revalidated {
                state: aggregate_star_state(false, false, &states),
                coordinates,
            },
        );
    }
    overlay
}
