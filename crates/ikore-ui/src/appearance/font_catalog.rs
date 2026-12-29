//! The typefaces Ikore carries. Where each file comes from, its version, its license and its
//! SHA-256 are in `assets/fonts/README.md`; a test compares them with the bytes embedded here.

use std::borrow::Cow;

use gpui::{App, Global, TextSystem};

use super::typography::Typography;

pub(crate) struct Family {
    /// The name the files give themselves, and the one a screen asks for.
    pub(crate) name: &'static str,
    pub(crate) faces: &'static [Face],
}

pub(crate) struct Face {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) file: &'static str,
    pub(crate) bytes: &'static [u8],
}

macro_rules! family {
    ($name:literal: $($file:literal),+ $(,)?) => {
        Family {
            name: $name,
            faces: &[$(Face {
                file: $file,
                bytes: include_bytes!(concat!("../../assets/fonts/", $file)),
            }),+],
        }
    };
}

/// Only the weights the app writes with: 400, 500, 600 and 700, and the italic of 400. The rare
/// words in both bold and italic lean on it, and Windows thickens them.
/// Space Grotesk and Cascadia Mono bring every weight in one file, and Space Grotesk has no
/// italic. Comfortable goes from 500 to 700, so its two families have no 600.
pub(crate) static FAMILIES: &[Family] = &[
    family!("Space Grotesk": "space-grotesk/SpaceGrotesk[wght].ttf"),
    family!("IBM Plex Mono":
        "ibm-plex-mono/IBMPlexMono-Regular.ttf",
        "ibm-plex-mono/IBMPlexMono-Italic.ttf",
        "ibm-plex-mono/IBMPlexMono-Medium.ttf",
        "ibm-plex-mono/IBMPlexMono-SemiBold.ttf",
        "ibm-plex-mono/IBMPlexMono-Bold.ttf",
    ),
    family!("IBM Plex Sans":
        "ibm-plex-sans/IBMPlexSans-Regular.ttf",
        "ibm-plex-sans/IBMPlexSans-Italic.ttf",
        "ibm-plex-sans/IBMPlexSans-Medium.ttf",
        "ibm-plex-sans/IBMPlexSans-SemiBold.ttf",
        "ibm-plex-sans/IBMPlexSans-Bold.ttf",
    ),
    family!("JetBrains Mono NL":
        "jetbrains-mono/JetBrainsMonoNL-Regular.ttf",
        "jetbrains-mono/JetBrainsMonoNL-Italic.ttf",
        "jetbrains-mono/JetBrainsMonoNL-Medium.ttf",
        "jetbrains-mono/JetBrainsMonoNL-SemiBold.ttf",
        "jetbrains-mono/JetBrainsMonoNL-Bold.ttf",
    ),
    family!("Geist":
        "geist/Geist-Regular.ttf",
        "geist/Geist-Italic.ttf",
        "geist/Geist-Medium.ttf",
        "geist/Geist-SemiBold.ttf",
        "geist/Geist-Bold.ttf",
    ),
    family!("Geist Mono":
        "geist/GeistMono-Regular.ttf",
        "geist/GeistMono-Italic.ttf",
        "geist/GeistMono-Medium.ttf",
        "geist/GeistMono-SemiBold.ttf",
        "geist/GeistMono-Bold.ttf",
    ),
    family!("Source Sans 3":
        "source-sans/SourceSans3-Regular.ttf",
        "source-sans/SourceSans3-It.ttf",
        "source-sans/SourceSans3-Medium.ttf",
        "source-sans/SourceSans3-Semibold.ttf",
        "source-sans/SourceSans3-Bold.ttf",
    ),
    family!("Iosevka":
        "iosevka/Iosevka-Regular.ttf",
        "iosevka/Iosevka-Italic.ttf",
        "iosevka/Iosevka-Medium.ttf",
        "iosevka/Iosevka-SemiBold.ttf",
        "iosevka/Iosevka-Bold.ttf",
    ),
    family!("Nunito Sans":
        "nunito-sans/NunitoSans-Regular.ttf",
        "nunito-sans/NunitoSans-Italic.ttf",
        "nunito-sans/NunitoSans-Medium.ttf",
        "nunito-sans/NunitoSans-Bold.ttf",
    ),
    family!("Source Code Pro":
        "source-code-pro/SourceCodePro-Regular.ttf",
        "source-code-pro/SourceCodePro-It.ttf",
        "source-code-pro/SourceCodePro-Medium.ttf",
        "source-code-pro/SourceCodePro-Bold.ttf",
    ),
    family!("Atkinson Hyperlegible Next":
        "atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Regular.ttf",
        "atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Italic.ttf",
        "atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Medium.ttf",
        "atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-SemiBold.ttf",
        "atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-Bold.ttf",
    ),
    family!("Cascadia Mono":
        "cascadia-mono/CascadiaMono.ttf",
        "cascadia-mono/CascadiaMonoItalic.ttf",
    ),
];

/// What was not loaded, so a profile that needs it is not offered.
pub(crate) struct Fonts {
    pub(crate) missing: Vec<&'static str>,
}

impl Global for Fonts {}

/// A family goes in alone, so a bad file costs only its own.
pub(crate) fn register(text: &TextSystem, families: &[Family]) -> Fonts {
    let missing = families
        .iter()
        .filter(|family| {
            let files = family.faces.iter().map(|face| Cow::Borrowed(face.bytes));
            text.add_fonts(files.collect()).is_err()
        })
        .map(|family| family.name)
        .collect();
    Fonts { missing }
}

/// Whether the two typefaces of a look are the embedded ones.
pub(crate) fn ready(look: &Typography, cx: &App) -> bool {
    cx.try_global::<Fonts>().is_some_and(|fonts| {
        !fonts
            .missing
            .iter()
            .any(|m| [look.interface, look.code].contains(m))
    })
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    use super::*;

    #[test]
    fn the_embedded_bytes_are_the_ones_the_record_of_origins_names() {
        let record = include_str!("../../assets/fonts/README.md");
        let mut files = 0;
        for face in FAMILIES.iter().flat_map(|family| family.faces) {
            let hash: String = Sha256::digest(face.bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            let row = format!("| `{}` | `{hash}` |", face.file);
            assert!(record.contains(&row), "{}", face.file);
            files += 1;
        }
        // And nothing in the folder goes unused.
        assert_eq!(record.matches(".ttf` | `").count(), files);
    }

    #[test]
    fn every_file_names_its_own_family_and_may_be_embedded() {
        for family in FAMILIES {
            for face in family.faces {
                let file = ttf_parser::Face::parse(face.bytes, 0).unwrap();
                let name = |id| {
                    file.names()
                        .into_iter()
                        .find(|name| name.name_id == id && name.is_unicode())
                        .and_then(|name| name.to_string())
                };
                let named = name(ttf_parser::name_id::TYPOGRAPHIC_FAMILY)
                    .or_else(|| name(ttf_parser::name_id::FAMILY));
                assert_eq!(named.as_deref(), Some(family.name), "{}", face.file);
                assert_eq!(
                    file.permissions(),
                    Some(ttf_parser::Permissions::Installable),
                    "{}",
                    face.file
                );
                let license = name(ttf_parser::name_id::LICENSE).unwrap_or_default();
                let license = license.to_lowercase();
                assert!(license.contains("sil open font license"), "{}", face.file);
            }
        }
    }
}
