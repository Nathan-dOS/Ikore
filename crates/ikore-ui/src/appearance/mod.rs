//! What gives Ikore its look, chosen as a whole (Feature 28, sublayer 4G). Today this holds the
//! typefaces; the palettes and the shapes of the six profiles follow.

pub(crate) mod font_catalog;
#[cfg(all(test, windows))]
mod font_tests;
pub(crate) mod geometry;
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
    if let Some(asked) = crate::visual_qa::VisualQaSession::typography_from_env() {
        // A pair with a file missing would show another typeface under its name.
        assert!(
            font_catalog::ready(asked, cx),
            "the typefaces of {} are not all here",
            asked.id
        );
        typography::set_active(asked);
    }
}
