//! The embedded typefaces as Windows serves them. The tests of a screen use a text system that
//! knows no typeface, so these open a real one, in a window nobody sees.

#![allow(
    clippy::unwrap_used,
    reason = "Test-only: a typeface that is not there must fail the test at once"
)]

use std::borrow::Cow;

use gpui::{
    App, Application, Empty, Font, FontId, FontStyle, FontWeight, SharedString, TextRun,
    TextSystem, Window, WindowOptions, font, prelude::*, px,
};

use super::font_catalog::{self, FAMILIES, Face, Family};
use super::typography::PROFILES;

/// Each nextest test is a process, so each has its own app.
fn native(check: impl FnOnce(&mut Window, &mut App) + 'static) {
    Application::new().run(move |cx| {
        super::load_fonts(cx);
        assert!(cx.global::<font_catalog::Fonts>().missing.is_empty());
        cx.open_window(
            WindowOptions {
                show: false,
                focus: false,
                ..Default::default()
            },
            |window, cx| {
                check(window, cx);
                cx.new(|_| Empty)
            },
        )
        .unwrap();
        cx.quit();
    });
}

fn face_of(family: &'static str, weight: f32, italic: bool) -> Font {
    Font {
        weight: FontWeight(weight),
        style: if italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        },
        ..font(family)
    }
}

/// The advance and the ink of a letter in the file itself, per 1000 units of the em.
fn in_file(face: &ttf_parser::Face, letter: char) -> [f32; 3] {
    let scale = 1000.0 / f32::from(face.units_per_em());
    let glyph = face.glyph_index(letter).unwrap();
    let ink = face.glyph_bounding_box(glyph).unwrap();
    [
        f32::from(face.glyph_hor_advance(glyph).unwrap()) * scale,
        f32::from(ink.width()) * scale,
        f32::from(ink.height()) * scale,
    ]
}

/// The same three numbers as the app gets them.
fn served(text: &TextSystem, id: FontId, letter: char) -> [f32; 3] {
    let ink = text.typographic_bounds(id, px(1000.0), letter).unwrap();
    [
        text.advance(id, px(1000.0), letter).unwrap().width.into(),
        ink.size.width.into(),
        ink.size.height.into(),
    ]
}

fn far(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).any(|(a, b)| (a - b).abs() > 2.5)
}

fn parsed(face: &Face, weight: f32) -> ttf_parser::Face<'static> {
    let mut parsed = ttf_parser::Face::parse(face.bytes, 0).unwrap();
    if parsed.is_variable() {
        parsed
            .set_variation(ttf_parser::Tag::from_bytes(b"wght"), weight)
            .unwrap();
    }
    parsed
}

#[test]
fn every_weight_comes_from_its_embedded_file() {
    native(|window, cx| {
        let text = cx.text_system();
        for family in FAMILIES {
            let mut inks: Vec<[f32; 3]> = Vec::new();
            for (weight, italic) in [
                (400.0, false),
                (500.0, false),
                (600.0, false),
                (700.0, false),
                (400.0, true),
            ] {
                let Some(face) = family.faces.iter().find(|face| {
                    let file = ttf_parser::Face::parse(face.bytes, 0).unwrap();
                    file.is_italic() == italic
                        && (file.is_variable() || f32::from(file.weight().to_number()) == weight)
                }) else {
                    // Space Grotesk has no italic, and Comfortable goes from 500 to 700.
                    assert!(
                        (italic && family.name == "Space Grotesk")
                            || (weight == 600.0
                                && ["Nunito Sans", "Source Code Pro"].contains(&family.name)),
                        "{} has no {weight} italic={italic}",
                        family.name
                    );
                    continue;
                };
                if family.name == "Cascadia Mono" && weight == 500.0 {
                    // The file lists no 500; Windows answers with a neighbour, as it always did.
                    continue;
                }
                let file = parsed(face, weight);
                let id = text.resolve_font(&face_of(family.name, weight, italic));
                for letter in ['H', 'a', 'm', 'g', '0', '@'] {
                    let (want, got) = (in_file(&file, letter), served(text, id, letter));
                    assert!(
                        !far(want, got),
                        "{} {letter}: the file says {want:?}, Windows serves {got:?}",
                        face.file
                    );
                }
                // The weights are told apart, so one of them is not standing in for another.
                let ink = served(text, id, 'm');
                assert!(!inks.contains(&ink), "{} {weight}", family.name);
                inks.push(ink);
                // A line on screen asks Windows again, by name and weight: it is the same file.
                let line = shape_in(window, face_of(family.name, weight, italic), "Hamburg 0@");
                assert_eq!(line.runs.len(), 1, "{} {weight}", family.name);
                assert_eq!(line.runs[0].font_id, id, "{} {weight}", family.name);
            }
        }
    });
}

/// The UTF-16 name of a family changed for another of the same length, as an installed file with
/// the name of one of ours would have it.
fn renamed(bytes: &[u8], from: &str, to: &str) -> &'static [u8] {
    let wide = |name: &str| -> Vec<u8> { name.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    let (from, to) = (wide(from), wide(to));
    assert_eq!(from.len(), to.len());
    let mut bytes = bytes.to_vec();
    let mut at = 0;
    while let Some(next) = bytes[at..]
        .windows(from.len())
        .position(|part| part == from)
    {
        at += next;
        bytes[at..at + to.len()].copy_from_slice(&to);
    }
    assert!(at > 0);
    bytes.leak()
}

#[test]
fn an_embedded_file_wins_over_an_installed_one_of_the_same_name() {
    let iosevka = FAMILIES.iter().find(|f| f.name == "Iosevka").unwrap();
    // Verdana is on every Windows, and is far wider than Iosevka.
    let file = renamed(iosevka.faces[0].bytes, "Iosevka", "Verdana");
    Application::new().run(move |cx| {
        let text = cx.text_system();
        assert!(text.all_font_names().iter().any(|name| name == "Verdana"));
        text.add_fonts(vec![Cow::Borrowed(file)]).unwrap();
        let id = text.resolve_font(&font("Verdana"));
        assert_eq!(served(text, id, 'm')[0], 500.0);
        cx.quit();
    });
}

#[test]
fn a_bad_file_costs_only_its_own_family() {
    static BROKEN: &[Family] = &[Family {
        name: "Broken",
        faces: &[Face {
            file: "broken.ttf",
            bytes: b"not a typeface",
        }],
    }];
    Application::new().run(|cx| {
        let broken = font_catalog::register(cx.text_system(), BROKEN);
        assert_eq!(broken.missing, ["Broken"]);
        let compact = &PROFILES[3];
        cx.set_global(font_catalog::Fonts {
            missing: vec!["Iosevka"],
        });
        assert!(!font_catalog::ready(compact, cx));
        assert!(font_catalog::ready(&PROFILES[0], cx));

        // What comes after it still loads.
        let good = font_catalog::register(cx.text_system(), FAMILIES);
        assert!(good.missing.is_empty());
        let id = cx.text_system().resolve_font(&font("Iosevka"));
        assert_eq!(served(cx.text_system(), id, '0')[0], 500.0);
        cx.quit();
    });
}

fn shape(window: &Window, family: &'static str, text: &str) -> gpui::ShapedLine {
    shape_in(window, font(family), text)
}

fn shape_in(window: &Window, font: Font, text: &str) -> gpui::ShapedLine {
    let run = TextRun {
        len: text.len(),
        font,
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(SharedString::from(text.to_owned()), px(13.0), &[run], None)
}

#[test]
fn code_keeps_one_cell_per_letter_and_no_sign_is_joined_to_another() {
    native(|window, _| {
        let line = "Il1 O0 rn m {} [] () != == -> => :: <= >= && || www fi fl // --";
        for look in &PROFILES {
            let shaped = shape(window, look.code, line);
            let cell = f32::from(shaped.width) / line.len() as f32;
            for at in 0..=line.len() {
                let x = f32::from(shaped.x_for_index(at));
                assert!(
                    (x - cell * at as f32).abs() < 0.05,
                    "{} breaks the grid at {:?}",
                    look.code,
                    &line[at..]
                );
            }
            // Boxes of a terminal and accents take one cell too.
            for one in [
                "\u{e7}", "\u{e3}", "e\u{301}", "\u{2502}", "\u{2500}", "\u{2588}",
            ] {
                let width = f32::from(shape(window, look.code, one).width);
                assert!(
                    (width - cell).abs() < 0.05,
                    "{} draws {one:?} in {width} px, not {cell}",
                    look.code
                );
            }
        }
    });
}

#[test]
fn the_caret_stops_at_every_letter_in_every_typeface() {
    native(|window, _| {
        // An accent of its own, an emoji and wide letters come from other typefaces of Windows.
        let words = [
            "Il1",
            " ",
            "office",
            " ",
            "fluffy",
            " ",
            "\u{e7}\u{e3}",
            "e\u{301}",
            " ",
            "->",
            "=>",
            "\u{1f600}",
            " ",
            "\u{6f22}\u{5b57}",
            " ",
            "end",
        ];
        let line = words.concat();
        let stops: Vec<usize> = line
            .char_indices()
            .filter(|(_, letter)| *letter != '\u{301}')
            .map(|(at, _)| at)
            .chain([line.len()])
            .collect();
        for family in FAMILIES {
            let shaped = shape(window, family.name, &line);
            assert_eq!(shaped.text.as_ref(), line);
            for pair in stops.windows(2) {
                let (x, next) = (shaped.x_for_index(pair[0]), shaped.x_for_index(pair[1]));
                assert!(
                    next > x,
                    "{}: the caret does not move past {:?}",
                    family.name,
                    &line[pair[0]..pair[1]]
                );
                assert_eq!(
                    shaped.index_for_x(x + (next - x) / 4.0),
                    Some(pair[0]),
                    "{}: a click on {:?}",
                    family.name,
                    &line[pair[0]..pair[1]]
                );
            }
        }
    });
}

#[test]
fn going_back_and_forth_between_the_widest_and_the_narrowest_mixes_nothing() {
    native(|window, _| {
        let path = "src/logs/filters.rs";
        let width = |family| f32::from(shape(window, family, path).width);
        for _ in 0..100 {
            assert!((width("Iosevka") - 19.0 * 0.5 * 13.0).abs() < 0.05);
            assert!((width("IBM Plex Mono") - 19.0 * 0.6 * 13.0).abs() < 0.05);
            assert!((width("Cascadia Mono") - 19.0 * 0.5859 * 13.0).abs() < 0.1);
        }
    });
}
