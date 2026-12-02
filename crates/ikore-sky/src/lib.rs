//! Public contract surface for the Sky knowledge layer (`Observatory`, `Coordinates`,
//! `Sky` index and search, tools/transports, human edits, branch switching, and events).
//!
//! Layer 3 defines types, errors, traits, and function signatures with `todo!("sky:<slice>")`
//! bodies only. Production logic is implemented in Layer 4 slices `4.0` and `4a`–`4i`.

pub mod coordinates;
pub mod events;
pub mod git_branch;
pub mod human_edits;
pub mod index;
pub mod observatory;
pub mod search;
/// Provisional Layer `4.0` walking-skeleton path. Replaced progressively by
/// slices `4a`–`4e` and removed at the end of slice `4e`.
pub mod skeleton;
pub mod tools;
