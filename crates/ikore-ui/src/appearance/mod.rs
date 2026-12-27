//! What gives Ikore its look, chosen as a whole (Feature 28, sublayer 4G): the six profiles, the
//! typefaces they write with, how a choice is saved and the one place that changes it.

pub(crate) mod font_catalog;
#[cfg(all(test, windows))]
mod font_tests;
pub(crate) mod geometry;
mod palettes;
pub(crate) mod preferences;
pub(crate) mod preview;
#[cfg(test)]
mod profile_tests;
pub(crate) mod profiles;
pub(crate) mod service;
#[cfg(test)]
pub(crate) mod service_tests;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod shots;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod specimen;
pub(crate) mod typography;

/// Hands the embedded typefaces to the app. It has to run before anything is written on screen:
/// GPUI remembers the first answer it gets for a family, even a wrong one.
pub(crate) fn load_fonts(cx: &mut gpui::App) {
    let fonts = font_catalog::register(cx.text_system(), font_catalog::FAMILIES);
    for family in &fonts.missing {
        eprintln!("The embedded typeface {family} could not be loaded.");
    }
    cx.set_global(fonts);
}
