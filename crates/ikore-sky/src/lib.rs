//! Public contract surface for the Sky knowledge layer (`Observatory`, `Coordinates`,
//! `Sky` index and search, tools/transports, human edits, branch switching, and events).
//!
//! Layer 3 defined types, errors, traits, and function signatures with `todo!("sky:<slice>")`
//! bodies; the Layer 4 slices fill them in order (`4a`–`4i`).

pub mod coordinates;
pub mod events;
pub mod git_branch;
pub mod human_edits;
pub mod index;
pub mod observatory;
pub mod search;
pub mod tools;

#[cfg(test)]
mod test_support;
