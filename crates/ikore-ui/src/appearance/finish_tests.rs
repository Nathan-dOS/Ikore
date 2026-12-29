//! What the third finish of the profiles (4G, 12I) set right, on the pieces the screens use.

use gpui::{
    Bounds, Context, Fill, Pixels, Refineable, Render, Rgba, Style, Styled, TestAppContext, Window,
    div, prelude::*, px,
};

use super::geometry::Surface;
use super::profiles::{self, Look, PROFILES};
use super::surface_tests::contrast;
use crate::theme::{self, ThemeMode, ThemeTestGuard};

fn style(mut view: impl Styled) -> Style {
    let mut style = Style::default();
    style.refine(view.style());
    style
}

fn ground(view: impl Styled) -> Option<Rgba> {
    let Fill::Color(ground) = style(view).background?;
    let solid = gpui::solid_background(gpui::black());
    // The palettes have no gradient: a ground is one of their colours.
    let colors = [
        theme::canvas(),
        theme::bg(),
        theme::surface(),
        theme::surface_raised(),
        theme::surface_hover(),
        theme::accent_soft(),
        theme::border(),
        theme::border_strong(),
        theme::rail_marker_bg(),
        theme::accent(),
    ];
    assert_ne!(ground, solid);
    let found = colors
        .into_iter()
        .find(|color| ground == gpui::solid_background(*color));
    Some(found.unwrap_or_else(|| panic!("a ground out of the palette: {ground:?}")))
}

fn every_look(mut see: impl FnMut(Look)) {
    for profile in &PROFILES {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let look = Look { profile, mode };
            profiles::set_active(look);
            see(look);
        }
    }
}

/// How far two colours are, as the eye takes a flat area: by channel, from 0 to 441.
fn apart(a: Rgba, b: Rgba) -> f32 {
    let part = |a: f32, b: f32| ((a - b) * 255.0).powi(2);
    (part(a.r, b.r) + part(a.g, b.g) + part(a.b, b.b)).sqrt()
}

/// In High Contrast the divider is nearly as strong as a mark: a card with no task done had a bar
/// as dark as the one of a card that was done.
#[test]
fn finish3_an_empty_meter_never_reads_as_a_full_one() {
    let _guard = ThemeTestGuard::new();
    let mut wrong = Vec::new();
    every_look(|look| {
        let Some(track) = ground(crate::forge_v4::view::meter(0.0, 4.0)) else {
            return;
        };
        for fill in [theme::running(), theme::success(), theme::danger()] {
            let ratio = contrast(track, fill);
            if ratio < 2.5 {
                wrong.push(format!("{}: {ratio:.2}", look.label()));
            }
        }
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

struct Answers;

impl Render for Answers {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let answer = |name: &'static str, width: f32| {
            div()
                .debug_selector(move || name.into())
                .w(px(width))
                .h(px(26.0))
        };
        let line = |width: f32| {
            div()
                .w(px(width))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
        };
        div()
            .child(
                line(312.0)
                    .child(answer("open", 100.0))
                    .child(answer("ask-for-more", 100.0))
                    .child(super::geometry::spring(6.0))
                    .child(answer("companion", 100.0)),
            )
            .child(
                line(400.0)
                    .child(answer("wide-open", 100.0))
                    .child(super::geometry::spring(6.0))
                    .child(answer("wide-companion", 100.0)),
            )
    }
}

/// The answers of a decision that fit exactly stay on one line, each with its gap, and the last
/// one goes to the end.
#[gpui::test]
fn finish3_a_line_of_answers_takes_no_more_than_it_needs(cx: &mut TestAppContext) {
    let (_, visual) = cx.add_window_view(|_, _| Answers);
    visual.run_until_parked();
    let left = |visual: &mut gpui::VisualTestContext, name: &'static str| {
        let place = visual.debug_bounds(name).unwrap();
        (f32::from(place.left()), f32::from(place.top()))
    };
    assert_eq!(left(visual, "open"), (0.0, 0.0));
    assert_eq!(left(visual, "ask-for-more"), (106.0, 0.0));
    assert_eq!(left(visual, "companion"), (212.0, 0.0));
    assert_eq!(left(visual, "wide-companion"), (300.0, 26.0));
}

struct Meter;

impl Render for Meter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(200.0))
            .child(crate::forge_v4::view::meter(0.0, 4.0).debug_selector(|| "meter".into()))
    }
}

/// There the rest of the way is a line across the middle, and only there.
#[gpui::test]
fn finish3_the_rest_of_a_meter_is_a_line_in_high_contrast(cx: &mut TestAppContext) {
    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        profiles::set_active(Look {
            profile,
            mode: ThemeMode::Light,
        });
        let (_, visual) = cx.add_window_view(|_, _| Meter);
        visual.run_until_parked();
        let meter = visual.debug_bounds("meter").unwrap();
        let line = visual.debug_bounds("track-line");
        if profile.id() == "high-contrast" {
            let line = line.unwrap();
            assert_eq!(line.size, gpui::size(px(200.0), px(1.0)));
            assert!(line.top() > meter.top() && line.bottom() < meter.bottom());
        } else {
            assert!(line.is_none(), "{}", profile.id());
        }
    }
}

/// The list of projects stands on the canvas, where the soft fill of four light looks is all but
/// the canvas itself: the row under the pointer showed more than the chosen one.
#[test]
fn finish3_the_chosen_run_shows_more_than_the_one_under_the_pointer() {
    let _guard = ThemeTestGuard::new();
    let mut wrong = Vec::new();
    every_look(|look| {
        let row = crate::projects_sidebar::selectable_row("run".into(), true);
        let chosen = ground(row).unwrap();
        let (chosen_by, hovered_by) = (
            apart(chosen, theme::canvas()),
            apart(theme::surface_hover(), theme::canvas()),
        );
        // A tie is told by the hue and by the bar on the edge.
        if chosen_by + 1.0 < hovered_by {
            wrong.push(format!(
                "{}: {chosen_by:.0} of {hovered_by:.0}",
                look.label()
            ));
        }
        let least = if look.profile.id() == "high-contrast" {
            7.0
        } else {
            4.5
        };
        for ink in [
            theme::text(),
            theme::text_muted(),
            theme::text_subtle(),
            theme::words(theme::needs()),
            theme::words(theme::warning()),
            theme::running(),
            theme::success(),
            theme::danger(),
        ] {
            let ratio = contrast(ink, chosen);
            assert!(ratio >= least, "{} {ink:?}: {ratio:.2}", look.label());
        }
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The lines of the source that are not a comment nor a test, with where they are.
fn product_lines() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut folders = vec![root.clone()];
    let mut lines = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            // What a demonstration shows of a program is the output of that program.
            if !name.ends_with(".rs") || name.contains("test") || name.starts_with("demo") {
                continue;
            }
            let text = std::fs::read_to_string(&path)
                .unwrap()
                .replace("\r\n", "\n");
            let product = text.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
            let place = path.strip_prefix(&root).unwrap().to_string_lossy();
            for (number, line) in product.lines().enumerate() {
                let line = line.trim();
                if !line.starts_with("//") {
                    lines.push((format!("{place}:{}", number + 1), line.to_owned()));
                }
            }
        }
    }
    lines
}

/// "1 file(s) removed" makes the reader do the sum the app already did.
#[test]
fn finish3_a_count_says_one_or_many() {
    let found: Vec<String> = product_lines()
        .into_iter()
        .filter(|(_, line)| {
            let counts = |(at, _): (usize, &str)| {
                line[..at].ends_with(|letter: char| letter.is_lowercase())
                    && !line[..at].ends_with("Some")
            };
            line.contains('"') && line.match_indices("(s)").any(counts)
        })
        .map(|(place, line)| format!("{place}: {line}"))
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// Behind every window the app goes as dark as behind the others.
#[test]
fn finish3_one_scrim_behind_every_window() {
    let found: Vec<String> = product_lines()
        .into_iter()
        .filter(|(place, line)| {
            !place.starts_with("theme.rs")
                && line.replace('_', "").contains(".bg(gpui::rgba(0x000000")
        })
        .map(|(place, line)| format!("{place}: {line}"))
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// The tasks of the Forge had round boxes in three looks, and a round box holds one choice.
#[test]
fn finish3_a_checkbox_is_square_in_every_look() {
    let _guard = ThemeTestGuard::new();
    every_look(|look| {
        let corner = style(div().size(px(11.0)).mark_corners())
            .corner_radii
            .top_left;
        let gpui::AbsoluteLength::Pixels(corner) = corner else {
            panic!("a corner in pixels");
        };
        assert!(corner <= px(4.0), "{}: {corner:?}", look.label());
    });
}

/// Rows, lines and icons as the screens have them: the insets that give room to the ring, the
/// ones that do not, a bar on the edge, and a square with its icon in the middle.
struct Rows;

const ROWS: [&str; 12] = [
    "insets", "rems", "thin", "bare", "square", "bar", "fixed", "bordered", "least", "most",
    "lined", "node",
];

impl Render for Rows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let ground = theme::accent_soft();
        let row = |name: &'static str| {
            div()
                .id(name)
                .debug_selector(move || name.into())
                .tab_index(0)
        };
        let word = |name: &'static str| {
            div()
                .debug_selector(move || format!("{name}-word"))
                .w(px(40.0))
                .h(px(14.0))
        };
        div()
            .size_full()
            .p(px(30.0))
            .flex()
            .flex_col()
            .items_start()
            .child(
                row("insets")
                    .px(px(9.0))
                    .py(px(7.0))
                    .focus_row(ground)
                    .relative()
                    .child(
                        div()
                            .debug_selector(|| "edge".into())
                            .absolute()
                            .left_0()
                            .top(px(6.0))
                            .w(px(3.0))
                            .h(px(8.0)),
                    )
                    .child(word("insets")),
            )
            .child(
                row("rems")
                    .px_2()
                    .py_1()
                    .focus_row(ground)
                    .child(word("rems")),
            )
            .child(
                row("thin")
                    .px(px(6.0))
                    .py(px(1.0))
                    .focus_row(ground)
                    .child(word("thin")),
            )
            .child(row("bare").focus_row(ground).child(word("bare")))
            .child(
                row("square")
                    .size(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .focus_row(ground)
                    .child(div().debug_selector(|| "square-word".into()).size(px(13.0))),
            )
            .child(
                row("bar")
                    .border_l_2()
                    .pl(px(32.0))
                    .pr(px(10.0))
                    .py(px(5.0))
                    .focus_row(ground)
                    .child(word("bar")),
            )
            .child(
                row("fixed")
                    .h(px(30.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .focus_row(ground)
                    .child(word("fixed")),
            )
            .child(
                row("bordered")
                    .h(px(24.0))
                    .px(px(9.0))
                    .border_1()
                    .flex()
                    .items_center()
                    .focus_row(ground)
                    .child(word("bordered")),
            )
            .child(
                row("least")
                    .min_h(px(18.0))
                    .py(px(2.0))
                    .flex()
                    .items_center()
                    .focus_row(ground)
                    .child(word("least")),
            )
            .child(
                div().h(px(40.0)).flex().flex_col().justify_center().child(
                    row("most")
                        .flex_1()
                        .max_h(px(20.0))
                        .flex()
                        .items_center()
                        .focus_row(ground)
                        .child(word("most")),
                ),
            )
            .child(
                row("lined")
                    .h(px(34.0))
                    .px(px(15.0))
                    .divider(super::geometry::Side::Top)
                    .flex()
                    .items_center()
                    .focus_row(ground)
                    .child(word("lined")),
            )
            .child(
                crate::sheet::row("node", crate::sheet::Node::Choice, (true, true), false)
                    .tab_index(0)
                    .focus_row(ground)
                    .child(word("node")),
            )
            // What every row above pushes, if it grows.
            .child(div().debug_selector(|| "end-word".into()).size(px(10.0)))
    }
}

/// Forty rows told the keyboard focus by a ground that was all but the one around it. They have
/// the ring of the design now, and neither they nor their words move for it.
#[gpui::test]
fn finish3_the_focus_ring_of_a_row_moves_nothing(cx: &mut TestAppContext) {
    let _guard = ThemeTestGuard::new();
    for profile in &PROFILES {
        profiles::set_active(Look {
            profile,
            mode: ThemeMode::Light,
        });
        let (_, visual) = cx.add_window_view(|_, _| Rows);
        visual.run_until_parked();
        let place = |visual: &mut gpui::VisualTestContext, name: String| -> Bounds<Pixels> {
            let name: &'static str = Box::leak(name.into_boxed_str());
            visual.debug_bounds(name).unwrap()
        };
        let words = |visual: &mut gpui::VisualTestContext| {
            let mut all = ROWS
                .map(|name| place(visual, format!("{name}-word")))
                .to_vec();
            all.push(place(visual, "end-word".into()));
            all.push(place(visual, "sheet-node".into()));
            all
        };
        let resting = words(visual);
        let edge = place(visual, "edge".into());
        assert_eq!(place(visual, "sheet-node".into()).size.height, px(34.0));
        for name in ROWS {
            visual.update(|window, _| window.focus_next());
            visual.simulate_keystrokes("shift");
            visual.run_until_parked();
            assert_eq!(words(visual), resting, "{} {name}", profile.id());
            // The ring is there: a mark on the very edge of the first row stands inside it.
            let inside = if name == ROWS[0] { px(2.0) } else { px(0.0) };
            assert_eq!(
                place(visual, "edge".into()).left() - edge.left(),
                inside,
                "{} {name}",
                profile.id()
            );
        }
    }
}

/// The ring is told apart from what is around the row, and from what is in it.
#[test]
fn finish3_the_focus_ring_of_a_row_is_seen() {
    let _guard = ThemeTestGuard::new();
    every_look(|look| {
        for ground in [
            theme::canvas(),
            theme::bg(),
            theme::surface(),
            theme::accent_soft(),
            theme::surface_hover(),
        ] {
            let ratio = contrast(theme::accent(), ground);
            assert!(ratio >= 3.0, "{} {ground:?}: {ratio:.2}", look.label());
        }
    });
}

/// The rounds of an agent were written on a grey cell at 2.3 to 3.1 to one.
#[test]
fn finish3_the_rounds_on_a_cell_are_readable() {
    use crate::pulsations_v4::history::State;
    let _guard = ThemeTestGuard::new();
    let mut hard = Vec::new();
    every_look(|look| {
        let least = if look.profile.id() == "high-contrast" {
            7.0
        } else {
            4.5
        };
        for state in [
            State::Done,
            State::Failed,
            State::Running,
            State::NeedsYou,
            State::WaitingQuota,
            State::Asking,
            State::Cancelled,
        ] {
            let fill = crate::pulsations_v4::grid::cell_fill(state);
            let number = crate::pulsations_v4::grid::number_on(state);
            let solid = Rgba { a: 1.0, ..fill };
            let cell = Rgba {
                a: 1.0,
                ..theme::mix(solid, theme::bg(), fill.a)
            };
            let ratio = contrast(number, cell);
            if ratio < least {
                hard.push(format!("{} {state:?}: {ratio:.2}", look.label()));
            }
        }
    });
    assert_eq!(hard, Vec::<String>::new());
}
