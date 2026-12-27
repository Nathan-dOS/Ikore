//! The plan quota at the top of the window: one ring for each CLI, and its card (F28 4F).
//!
//! Everything here shows what is **left**, never what was spent, and nothing here is ever red: a
//! quota that is over is a wait, not a failure. The core validates every number; this module only
//! draws it.

mod card;
mod draw;
mod face;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod gallery;
mod reading;
mod rows;
#[cfg(test)]
mod tests;

pub(crate) use card::{card, rings};
pub(crate) use draw::{Ring, load_asset};
pub(crate) use face::LOW_PERCENT;
pub(crate) use reading::{Account, Bar, Reading};
pub(crate) use rows::parts;

/// How many frames the rings and bars have asked for. At rest they ask for none.
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) fn frames_asked() -> u64 {
    draw::frames_asked()
}
