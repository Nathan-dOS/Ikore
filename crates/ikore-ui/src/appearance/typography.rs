//! Which typeface writes what. A screen asks for the family of a role and never names one, so a
//! profile changes them all at once.

use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::FontWeight;

/// The two typefaces of a look, and how heavy its emphasis is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Typography {
    pub(crate) id: &'static str,
    pub(crate) title: &'static str,
    /// Titles, text, controls and details.
    pub(crate) interface: &'static str,
    /// Code, paths, symbols, hashes and terminals.
    pub(crate) code: &'static str,
    /// The weight of a name that stands out. Nunito Sans gains little ink at 600.
    pub(crate) strong: FontWeight,
}

const fn pair(
    id: &'static str,
    title: &'static str,
    interface: &'static str,
    code: &'static str,
) -> Typography {
    Typography {
        id,
        title,
        interface,
        code,
        strong: FontWeight::SEMIBOLD,
    }
}

/// The look of the v4, in use until the profiles arrive.
pub(crate) const V4: Typography = pair("v4", "v4", "Segoe UI Variable Text", "Cascadia Mono");

/// The six pairs Nathan approved (`F28-C4-4G-1`), in the order of the list.
pub(crate) const PROFILES: [Typography; 6] = [
    pair(
        "ikore-default",
        "Ikore Default",
        "Space Grotesk",
        "IBM Plex Mono",
    ),
    // The JetBrains Mono that never joins `=>` or `!=` into one drawing.
    pair(
        "industrial",
        "Industrial",
        "IBM Plex Sans",
        "JetBrains Mono NL",
    ),
    pair("modern", "Modern", "Geist", "Geist Mono"),
    pair("compact", "Compact", "Source Sans 3", "Iosevka"),
    Typography {
        strong: FontWeight::BOLD,
        ..pair(
            "comfortable",
            "Comfortable",
            "Nunito Sans",
            "Source Code Pro",
        )
    },
    pair(
        "high-contrast",
        "High Contrast",
        "Atkinson Hyperlegible Next",
        "Cascadia Mono",
    ),
];

/// 0 is the v4, and `n` the profile `n - 1`.
#[cfg(not(test))]
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

// A test that changes the look keeps it to itself: others read it at the same time.
#[cfg(test)]
thread_local! {
    static ACTIVE: AtomicUsize = const { AtomicUsize::new(0) };
}

pub(crate) fn active() -> &'static Typography {
    #[cfg(not(test))]
    let index = ACTIVE.load(Ordering::Relaxed);
    #[cfg(test)]
    let index = ACTIVE.with(|active| active.load(Ordering::Relaxed));
    match index {
        0 => &V4,
        index => &PROFILES[index - 1],
    }
}

pub(crate) fn set_active(chosen: &'static Typography) {
    let index = PROFILES
        .iter()
        .position(|profile| profile.id == chosen.id)
        .map_or(0, |index| index + 1);
    #[cfg(not(test))]
    ACTIVE.store(index, Ordering::Relaxed);
    #[cfg(test)]
    ACTIVE.with(|active| active.store(index, Ordering::Relaxed));
}

pub(crate) fn by_id(id: &str) -> Option<&'static Typography> {
    PROFILES.iter().find(|profile| profile.id == id.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::font_catalog::FAMILIES;

    #[test]
    fn the_v4_stays_in_use_and_a_profile_changes_every_role_at_once() {
        assert_eq!(active(), &V4);
        assert_eq!(crate::theme::ui_font(), "Segoe UI Variable Text");
        assert_eq!(crate::theme::code_font(), "Cascadia Mono");
        assert_eq!(crate::theme::strong(), FontWeight::SEMIBOLD);

        set_active(by_id("comfortable").unwrap());
        assert_eq!(crate::theme::ui_font(), "Nunito Sans");
        assert_eq!(crate::theme::code_font(), "Source Code Pro");
        assert_eq!(crate::theme::strong(), FontWeight::BOLD);

        set_active(&V4);
        assert_eq!(active(), &V4);
    }

    #[test]
    fn the_six_pairs_are_the_approved_ones_and_every_typeface_of_theirs_is_embedded() {
        let pairs: Vec<_> = PROFILES
            .iter()
            .map(|p| (p.title, p.interface, p.code, p.strong.0))
            .collect();
        assert_eq!(
            pairs,
            [
                ("Ikore Default", "Space Grotesk", "IBM Plex Mono", 600.0),
                ("Industrial", "IBM Plex Sans", "JetBrains Mono NL", 600.0),
                ("Modern", "Geist", "Geist Mono", 600.0),
                ("Compact", "Source Sans 3", "Iosevka", 600.0),
                ("Comfortable", "Nunito Sans", "Source Code Pro", 700.0),
                (
                    "High Contrast",
                    "Atkinson Hyperlegible Next",
                    "Cascadia Mono",
                    600.0
                ),
            ]
        );
        for profile in &PROFILES {
            assert_eq!(by_id(profile.id), Some(profile));
            for name in [profile.interface, profile.code] {
                assert!(FAMILIES.iter().any(|family| family.name == name), "{name}");
            }
        }
        assert_eq!(by_id("v4"), None);
        // And nothing is carried that no profile uses.
        for family in FAMILIES {
            assert!(
                PROFILES
                    .iter()
                    .any(|p| [p.interface, p.code].contains(&family.name)),
                "{}",
                family.name
            );
        }
    }
}
