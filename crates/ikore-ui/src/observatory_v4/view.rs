//! The screen: the stage where the Sky is drawn and the few controls that float over it. The Sky
//! is always night, in both themes, and so is what floats over it.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    SharedString, Window, canvas, div, linear_color_stop, linear_gradient, prelude::*, px,
};
use ikore_core::sky_survey::{NoteChange, SurveySource};
use ikore_core::sky_ui::SkyStarState;

use super::charge::counted;
use super::chart::{Galaxy, Note, Reader, RegionId, broken, percent};
use super::nav::CHIP;
use super::{DAWN, Found, Hover, ObservatoryV4, VEIL, fade};
use crate::app_model::AppModel;
use crate::appearance::geometry::Surface;
use crate::appearance::profiles;
use crate::icons::Icon;
use crate::motion;
use crate::pulsations_v4::pen::Pen;
use crate::theme::{self, night};
use crate::widgets::{icon, small_icon_button, text_tooltip};

const TIP_WIDTH: f32 = 316.0;
/// In a note the path takes the room the search does not need.
const SEARCH_WIDTH: f32 = 270.0;
const NARROW_SEARCH: f32 = 196.0;

/// How long ago, as a person says it.
pub(crate) fn ago(at: i64, now: i64) -> String {
    let minutes = ((now - at).max(0) + 30_000) / 60_000;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes} min ago"),
        60..1_440 => format!("{} h ago", minutes / 60),
        1_440..2_880 => "yesterday".into(),
        _ => format!("{} days ago", minutes / 1_440),
    }
}

fn night_look() -> profiles::Look {
    profiles::active().in_mode(theme::ThemeMode::Dark)
}

/// Accent ink over the always-night Sky: preserves v4 in v4 and uses the active profile's dark
/// accent in profiles so Light mode never puts a dark accent on the black night plate.
pub(crate) fn night_accent() -> gpui::Rgba {
    let look = profiles::active();
    if look.is_v4() {
        theme::accent()
    } else {
        gpui::rgb(look.profile.dark.accent)
    }
}

fn night_edge() -> gpui::Rgba {
    let look = profiles::active();
    if look.is_v4() {
        night::edge()
    } else {
        night_look().sheet_edge()
    }
}

/// What floats over the Sky. Always night-themed, using the active profile's dark elevation
/// and edge treatment.
fn floats(element: gpui::Div) -> gpui::Div {
    let look = profiles::active();
    let shadow = if look.is_v4() {
        theme::floating_shadow()
    } else {
        night_look().floating_shadow()
    };
    element
        .bg(night::plate())
        .border_1()
        .border_color(night_edge())
        .shadow(shadow)
        .text_color(night::text())
}

pub(crate) fn observatory_screen(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    if model.sees_vault_files() {
        return files(model, cx);
    }
    model.advance_observatory(window, cx);
    let at = Instant::now();
    let (no_panel, _) = crate::context_rail::effective_collapsed(model, window, cx);
    model.observatory_v4.bare = no_panel;
    let focus = model.observatory_v4.focus_handles.screen(cx);
    let state = &model.observatory_v4;
    let scene = state.scene(at);
    let plates = state.plates(at);
    let backdrop = state.backdrop.clone();
    let camera = state.pilot.camera;
    let bounds = state.bounds.clone();
    let bounds_before = state.bounds_before.clone();
    let app = cx.entity().downgrade();
    let dragging = state.drag.is_some_and(|drag| drag.moved);
    let points = state.hover.is_some() && !dragging;
    // The Sky of another branch comes through a veil, and the first one out of the dark.
    let veil = state.veil.map_or(1.0, |since| {
        let part = fade(since, VEIL, at);
        0.2 + 0.8 * (part * 2.0 - 1.0).abs()
    });
    let dawn = state
        .dawn
        .map_or(1.0, |since| motion::ease_out_cubic(fade(since, DAWN, at)));
    let there = veil.min(dawn);
    let has_sky = scene.is_some();

    div()
        .id("observatory-panel")
        .debug_selector(|| "observatory-panel".into())
        .track_focus(&focus)
        .relative()
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .bg(night::ground())
        .child(
            div()
                .id("observatory-sky")
                .debug_selector(|| "observatory-sky".into())
                .absolute()
                .inset_0()
                .when(points, |stage| stage.cursor_pointer())
                .when(dragging, |stage| stage.cursor_grabbing())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|model, event: &MouseDownEvent, window, _| {
                        model.shell_focus.focus(window);
                        model.press_on_sky(event.position);
                    }),
                )
                .on_mouse_move(cx.listener(|model, event: &MouseMoveEvent, _, cx| {
                    if model.observatory_v4.drag.is_none() {
                        model.point_at_sky(event.position, cx);
                    } else if event.pressed_button == Some(MouseButton::Left) {
                        model.drag_sky(event.position, cx);
                    } else {
                        model.release_sky(event.position, false, cx);
                    }
                }))
                .on_hover(cx.listener(|model, inside: &bool, _, cx| {
                    if !inside {
                        model.leave_sky(cx);
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|model, event: &MouseUpEvent, _, cx| {
                        model.release_sky(event.position, event.click_count > 1, cx);
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|model, event: &MouseUpEvent, _, cx| {
                        if model.observatory_v4.drag.is_some_and(|drag| drag.moved) {
                            model.release_sky(event.position, false, cx);
                        }
                        model.observatory_v4.drag = None;
                    }),
                )
                .on_scroll_wheel(cx.listener(|model, event, _, cx| model.scroll_sky(event, cx)))
                .child(
                    canvas(
                        move |area, _, cx| {
                            let last = bounds.get();
                            if last == area {
                                return;
                            }
                            bounds.set(area);
                            // The same view in two windows would go from one size to the other
                            // forever.
                            let echo = bounds_before
                                .get()
                                .is_some_and(|(before, until)| before == area && at < until);
                            bounds_before.set(Some((last, at + Duration::from_millis(400))));
                            if !echo {
                                cx.defer(move |cx| {
                                    app.update(cx, |_, cx| cx.notify()).ok();
                                });
                            }
                        },
                        move |area, _, window, _| {
                            if let Some(backdrop) = &backdrop {
                                super::paint::paint_backdrop(backdrop, camera, area, window);
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .children(plates.into_iter().map(|plate| {
                    let alpha = plate.alpha * there;
                    div().absolute().inset_0().opacity(alpha).child(
                        canvas(
                            |_, _, _| {},
                            move |area, _, window, _| plate.paint(area, window),
                        )
                        .absolute()
                        .inset_0(),
                    )
                }))
                .children(scene.map(|scene| {
                    div().absolute().inset_0().opacity(there).child(
                        canvas(
                            |_, _, _| {},
                            move |area, _, window, cx| scene.paint(&mut Pen::new(window, cx, area)),
                        )
                        .absolute()
                        .inset_0(),
                    )
                })),
        )
        .when(has_sky, |screen| {
            screen
                .child(ways_back(model, cx))
                .children(banner(model, cx))
                .children(reading_now(model, cx))
                .children(no_panel.then(|| aside(model, cx)).flatten())
                .child(counts(model))
                .child(zoom_box(model, cx))
                .children(tip(model))
        })
        .children(nothing(model, cx))
        .children(chip(model, at))
        .into_any_element()
}

/// The files and the links of the workspace, as they were before the Sky had this screen.
fn files(model: &mut AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    div()
        .id("observatory-files")
        .debug_selector(|| "observatory-files".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(theme::bg())
        .child(
            div()
                .flex_shrink_0()
                .px(px(12.0))
                .pt(px(10.0))
                .flex()
                .items_center()
                .child(
                    crate::widgets::small_btn(
                        "observatory-back-to-sky",
                        "Back to the Sky",
                        crate::widgets::ButtonVariant::Secondary,
                        true,
                        cx,
                        |model, _, cx| {
                            model.select_vault_section(crate::sky::VaultSection::Sky, cx);
                        },
                    )
                    .child(icon(Icon::ChevronLeft, px(12.0), theme::text_muted()))
                    .flex_row_reverse(),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(crate::vault_view::vault_panel(model, cx)),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ over the Sky

fn pill(
    id: &'static str,
    label: impl Into<SharedString>,
    cx: &mut Context<AppModel>,
    pick: impl Fn(&mut AppModel, &mut Window, &mut Context<AppModel>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let v4 = profiles::active().is_v4();
    let focus_ink = night_accent();
    floats(div())
        .id(id)
        .debug_selector(move || id.into())
        .tab_index(0)
        .occlude()
        .h(px(30.0))
        .pl(px(9.0))
        .pr(px(12.0))
        .rounded_full()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .hover(|style| style.bg(night::hover()))
        .focus_visible(move |style| {
            if v4 {
                style.border_color(theme::accent())
            } else {
                style
                    .border_2()
                    .border_color(focus_ink)
                    .pl(px(8.0))
                    .pr(px(11.0))
            }
        })
        .on_click(cx.listener(move |model, _, window, cx| pick(model, window, cx)))
        .child(icon(Icon::ChevronLeft, px(13.0), night::text_muted()))
        .child(label.into())
}

/// The way back to the block of an agent, and out of a note.
fn ways_back(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.observatory_v4;
    let flying = state.chip.is_some();
    let bounds = state.back_bounds.clone();
    div()
        .absolute()
        .left(px(12.0))
        .top(px(12.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .children(state.visit.as_ref().map(|visit| {
            pill(
                "observatory-visit",
                format!("Back to Pipelines · {}", visit.agent),
                cx,
                |model, window, cx| model.leave_observatory_visit(window, cx),
            )
            .relative()
            .border_color(theme::mix(night::live(), night::edge(), 0.5))
            .opacity(if flying { 0.0 } else { 1.0 })
            .child(
                canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
        }))
        .when(state.open_note().is_some(), |ways| {
            ways.child(pill(
                "observatory-whole",
                "Whole sky",
                cx,
                |model, _, cx| {
                    model.leave_sky_note(cx);
                },
            ))
        })
        .into_any_element()
}

/// The name of the agent on its way from its block to the way back (`R20`).
fn chip(model: &AppModel, at: Instant) -> Option<AnyElement> {
    let state = &model.observatory_v4;
    let (chip, visit) = state.chip.zip(state.visit.as_ref())?;
    let stage = state.bounds.get();
    let part = at.saturating_duration_since(chip.since).as_secs_f32() / CHIP.as_secs_f32();
    let eased = motion::ease_fly(part.clamp(0.0, 1.0));
    let from = chip.from - stage.origin;
    let mix = |a: f32, b: f32| a + (b - a) * eased;
    let x = mix(f32::from(from.x) - 40.0, 12.0);
    let rise = (eased * std::f32::consts::PI).sin() * 40.0;
    let y = mix(f32::from(from.y) - 15.0, 12.0) - rise;
    Some(
        floats(div())
            .debug_selector(|| "observatory-chip".into())
            .absolute()
            .left(px(x))
            .top(px(y))
            .h(px(30.0))
            .px(px(12.0))
            .rounded_full()
            .border_color(night::live())
            .flex()
            .items_center()
            .text_size(px(12.5))
            .opacity(1.0 - ((part - 0.85) / 0.15).clamp(0.0, 1.0))
            .child(visit.agent.clone())
            .into_any_element(),
    )
}

/// The Sky on screen is not the one of the branch the developer is on.
fn banner(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.observatory_v4;
    let branch = state.branch.clone()?;
    let galaxy = state.galaxy.as_ref().filter(|_| state.travel.is_none())?;
    let there = galaxy.branch.as_ref() == Some(&branch);
    let own = model
        .active_branch_name(cx)
        .unwrap_or_else(|| "your branch".into());
    let words = if !there {
        "reading it".to_owned()
    } else {
        changes(galaxy)
    };
    let v4 = profiles::active().is_v4();
    let accent = night_accent();
    let edge = night_edge();
    Some(
        div()
            .absolute()
            .top(px(12.0))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                floats(div())
                    .debug_selector(|| "observatory-banner".into())
                    .occlude()
                    .h(px(34.0))
                    .pl(px(12.0))
                    .pr(px(5.0))
                    .rounded(px(9.0))
                    .card_corners()
                    .border_dashed()
                    .border_color(if v4 {
                        theme::mix(theme::accent(), night::edge(), 0.6)
                    } else {
                        accent
                    })
                    .frame()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(px(12.5))
                    .child(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .child("Read-only:")
                            .child(
                                div()
                                    .max_w(px(180.0))
                                    .truncate()
                                    .font_weight(theme::strong())
                                    .text_color(accent)
                                    .child(branch),
                            )
                            .child(
                                div()
                                    .text_color(night::text_muted())
                                    .child(format!("· {words}")),
                            ),
                    )
                    .child(
                        div()
                            .id("observatory-own-branch")
                            .debug_selector(|| "observatory-own-branch".into())
                            .tab_index(0)
                            .h(px(24.0))
                            .rounded(px(6.0))
                            .control_corners()
                            .border_1()
                            .border_color(edge)
                            .control_space(9.0, 0.0, accent)
                            .when(v4, |style| {
                                style.focus_visible(|style| style.border_color(theme::accent()))
                            })
                            .flex()
                            .items_center()
                            .text_size(px(12.0))
                            .cursor_pointer()
                            .hover(|style| style.bg(night::hover()))
                            .on_click(cx.listener(|model, _, _, cx| {
                                model.set_inspected_branch(None, cx);
                            }))
                            .child(format!("Back to {own}")),
                    ),
            )
            .into_any_element(),
    )
}

/// `4 new notes and 2 changed, marked · 1 removed`, or that the two are the same.
fn changes(galaxy: &Galaxy) -> String {
    let count = |change| {
        galaxy
            .notes
            .iter()
            .filter(|note| note.change == change)
            .count()
    };
    let (new, changed) = (count(NoteChange::New), count(NoteChange::Changed));
    let mut parts = Vec::new();
    if new > 0 {
        parts.push(counted(new, "new note", "new notes"));
    }
    if changed > 0 && new > 0 {
        parts.push(format!("{changed} changed"));
    } else if changed > 0 {
        parts.push(counted(changed, "changed note", "changed notes"));
    }
    let marked = !parts.is_empty();
    let mut words = parts.join(" and ");
    if marked {
        words.push_str(", marked");
    }
    if galaxy.gone > 0 {
        let separator = if marked { " · " } else { "" };
        words.push_str(&format!("{separator}{} removed", galaxy.gone));
    }
    if words.is_empty() {
        words.push_str("the same as your branch");
    }
    words
}

/// What waits for an answer, while the panel that has it is not on screen: a narrow window has
/// no room for it (`N211`), and a load must never wait for a yes nobody can give.
fn aside(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    use super::charge::Stage;
    let state = &model.observatory_v4;
    let empty = state
        .galaxy
        .as_ref()
        .is_none_or(|galaxy| galaxy.notes.is_empty());
    if state.branch.is_some() || state.travel.is_some() {
        return None;
    }
    let mut cards = crate::sky_view::attention(model, cx);
    let waiting = model.sky.attention_count();
    let stage = model.charge_stage();
    let quiet = matches!(stage, Stage::Ready | Stage::Unknown | Stage::Consent);
    if !empty && !quiet {
        cards.extend(super::charge::card(model, cx));
    }
    let label = match stage {
        _ if waiting > 0 => counted(waiting, "thing waits for you", "things wait for you"),
        _ if cards.is_empty() || empty || quiet => return None,
        Stage::Sample { .. } | Stage::Layer(_) | Stage::Quota { .. } => {
            "The project is being loaded".into()
        }
        _ => "The load waits for you".into(),
    };
    let open = state.aside;
    let room = (state.screen()[1] - 150.0).max(160.0);
    let v4 = profiles::active().is_v4();
    let focus_ink = night_accent();
    let button = floats(div())
        .id("observatory-aside")
        .debug_selector(|| "observatory-aside".into())
        .tab_index(0)
        .occlude()
        .h(px(30.0))
        .pl(px(12.0))
        .pr(px(9.0))
        .rounded_full()
        .flex()
        .items_center()
        .gap(px(7.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .hover(|style| style.bg(night::hover()))
        .focus_visible(move |style| {
            if v4 {
                style.border_color(theme::accent())
            } else {
                style
                    .border_2()
                    .border_color(focus_ink)
                    .pl(px(11.0))
                    .pr(px(8.0))
            }
        })
        .on_click(cx.listener(|model, _, _, cx| {
            model.observatory_v4.aside = !model.observatory_v4.aside;
            cx.notify();
        }))
        .child(label)
        .child(icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronUp
            },
            px(12.0),
            night::text_muted(),
        ));
    Some(
        div()
            .absolute()
            .left(px(12.0))
            .bottom(px(40.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(8.0))
            .when(open, |aside| {
                aside.child(
                    div()
                        .id("observatory-aside-cards")
                        .debug_selector(|| "observatory-aside-cards".into())
                        .occlude()
                        .w(px(330.0))
                        .max_h(px(room))
                        .overflow_y_scroll()
                        .text_color(theme::text())
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .children(cards),
                )
            })
            .child(button)
            .into_any_element(),
    )
}

/// Who reads the Sky at this moment, and what.
fn reading_now(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.observatory_v4;
    let galaxy = state
        .galaxy
        .as_ref()
        .filter(|_| state.branch.is_none() && state.travel.is_none())?;
    let now = state.now();
    let (reader, note) = state.readers.iter().find_map(|reader| {
        let mark = reader.reading_now(now)?;
        Some((mark.agent.clone(), galaxy.find(&mark.note)?))
    })?;
    if state.open_note() == Some(note) {
        return None;
    }
    let title = galaxy.notes[note].title.clone();
    let v4 = profiles::active().is_v4();
    let focus_ink = night_accent();
    Some(
        floats(div())
            .id("observatory-now")
            .debug_selector(|| "observatory-now".into())
            .tab_index(0)
            .occlude()
            .absolute()
            .right(px(12.0))
            .top(px(12.0))
            .max_w(px(300.0))
            .h(px(30.0))
            .px(px(11.0))
            .rounded_full()
            .flex()
            .items_center()
            .gap(px(7.0))
            .text_size(px(12.5))
            .cursor_pointer()
            .hover(|style| style.bg(night::hover()))
            .focus_visible(move |style| {
                if v4 {
                    style.border_color(theme::accent())
                } else {
                    style.border_2().border_color(focus_ink).px(px(10.0))
                }
            })
            .on_click(cx.listener(move |model, _, _, cx| model.open_sky_note(note, cx)))
            .child(
                div()
                    .size(px(7.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(night::live()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(format!("{reader} is reading {title}")),
            )
            .into_any_element(),
    )
}

/// How much is charted, and how many there are.
fn counts(model: &AppModel) -> AnyElement {
    let state = &model.observatory_v4;
    let galaxy = state.galaxy.as_ref();
    let part = galaxy.and_then(|galaxy| galaxy.charted());
    let text = galaxy.map(|galaxy| {
        format!(
            "{} · {} · {}",
            counted(galaxy.notes.len(), "note", "notes"),
            counted(galaxy.stars, "Star", "Stars"),
            counted(galaxy.land.tops.len(), "region", "regions"),
        )
    });
    div()
        .debug_selector(|| "observatory-counts".into())
        .absolute()
        .left(px(12.0))
        .bottom(px(12.0))
        .flex()
        .items_center()
        .gap(px(12.0))
        .font_family(theme::code_font())
        .text_size(px(11.5))
        .text_color(night::text_code())
        .whitespace_nowrap()
        .when(state.travel.is_none(), |line| {
            line.children(part.map(|part| {
                div()
                    .flex()
                    .child("Sky: ")
                    .child(div().text_color(night::trail_text()).child(part))
                    .child(" charted")
            }))
            .children(text)
        })
        .into_any_element()
}

fn zoom_box(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let zoom = model.observatory_v4.zoom();
    let label = if zoom < 10.0 {
        format!("{}%", (zoom * 100.0).round())
    } else {
        format!("×{}", zoom.round())
    };
    let v4 = profiles::active().is_v4();
    let focus_ink = night_accent();
    let button = |id: &'static str,
                  glyph: Icon,
                  words: &'static str,
                  cx: &mut Context<AppModel>,
                  act: fn(&mut ObservatoryV4)| {
        div()
            .id(id)
            .debug_selector(move || id.into())
            .tab_index(0)
            .size(px(28.0))
            .rounded(px(6.0))
            .control_corners()
            .border_1()
            .border_color(gpui::transparent_black())
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|style| style.bg(night::hover()))
            .focus_visible(move |style| {
                if v4 {
                    style.border_color(theme::accent())
                } else {
                    style.border_2().border_color(focus_ink)
                }
            })
            .tooltip(text_tooltip(words))
            .on_click(cx.listener(move |model, _, _, cx| {
                act(&mut model.observatory_v4);
                cx.notify();
            }))
            .child(icon(glyph, px(14.0), night::text_muted()))
    };
    floats(div())
        .debug_selector(|| "observatory-zoom".into())
        .occlude()
        .absolute()
        .right(px(12.0))
        .bottom(px(if model.observatory_v4.bare {
            58.0
        } else {
            12.0
        }))
        .p(px(3.0))
        .rounded(px(9.0))
        .card_corners()
        .frame()
        .flex()
        .items_center()
        .gap(px(2.0))
        .child(button(
            "sky-zoom-out",
            Icon::Minus,
            "Farther",
            cx,
            |state| state.zoom_by(1.0 / 1.6, None),
        ))
        .child(
            div()
                .w(px(50.0))
                .text_center()
                .font_family(theme::code_font())
                .text_size(px(11.0))
                .text_color(night::text_code())
                .child(label),
        )
        .child(button("sky-zoom-in", Icon::Plus, "Closer", cx, |state| {
            state.zoom_by(1.6, None);
        }))
        .child(button(
            "sky-zoom-whole",
            Icon::Maximize,
            "The whole Sky",
            cx,
            |state| state.see_whole(Instant::now()),
        ))
        .into_any_element()
}

// ------------------------------------------------------------------ what the pointer says

pub(crate) fn state_words(state: SkyStarState) -> &'static str {
    match state {
        SkyStarState::Verified => "verified",
        SkyStarState::Pending => "planned",
        SkyStarState::Unverified => "not verified",
        SkyStarState::Stale => "stale",
        SkyStarState::Quarantined => "set aside",
    }
}

/// The first line of the card, and the others under it.
struct Card {
    title: Option<String>,
    lines: Vec<AnyElement>,
}

fn line(text: impl Into<SharedString>) -> gpui::Div {
    div().text_color(night::text_muted()).child(text.into())
}

fn code_line(text: impl Into<SharedString>) -> AnyElement {
    div()
        .mt(px(5.0))
        .truncate()
        .font_family(theme::code_font())
        .text_size(px(11.0))
        .text_color(night::text_code())
        .child(text.into())
        .into_any_element()
}

fn note_card(state: &ObservatoryV4, galaxy: &Galaxy, index: usize) -> Card {
    let note = &galaxy.notes[index];
    let region = &galaxy.land.leaves[note.leaf].path;
    let mut parts: Vec<AnyElement> = vec![
        div()
            .child(counted(note.stars.len(), "Star", "Stars"))
            .into_any_element(),
    ];
    let amber = |text: String| {
        div()
            .text_color(night::amber())
            .child(text)
            .into_any_element()
    };
    if note.stale > 0 {
        parts.push(amber(format!("{} stale", note.stale)));
    }
    if note.quarantined > 0 {
        parts.push(amber(format!("{} set aside", note.quarantined)));
    }
    if note.pending > 0 {
        parts.push(line(format!("{} planned", note.pending)).into_any_element());
    }
    parts.push(line(counted(note.ties.len(), "Line", "Lines")).into_any_element());
    let mut lines = vec![
        line(format!("{} · {region}", note.kind.words()))
            .truncate()
            .into_any_element(),
        div()
            .mt(px(5.0))
            .flex()
            .flex_wrap()
            .gap(px(8.0))
            .children(parts)
            .into_any_element(),
    ];
    let now = state.now();
    let live = state.readers.iter().find_map(|reader| {
        let mark = reader.reading_now(now)?;
        (mark.note == note.id).then(|| (mark.agent.clone(), reader.title.clone()))
    });
    let last = last_reader(state, note);
    if let Some((agent, title)) = live {
        lines.push(
            div()
                .mt(px(6.0))
                .text_color(night::live())
                .child(format!("Being read now by {agent} · {title}"))
                .into_any_element(),
        );
    } else if let Some((reader, agent, at)) = last {
        lines.push(
            div()
                .mt(px(6.0))
                .text_color(night::text_soft())
                .child(format!(
                    "Read by {agent} · {} · {}",
                    reader.title,
                    ago(at, now)
                ))
                .into_any_element(),
        );
    }
    if let (Some(branch), change) = (&state.branch, note.change)
        && change != NoteChange::Same
    {
        let words = if change == NoteChange::New {
            format!("New on {branch}")
        } else {
            format!("Changed on {branch}")
        };
        lines.push(
            div()
                .mt(px(6.0))
                .text_color(night::text_soft())
                .child(words)
                .into_any_element(),
        );
    }
    Card {
        title: Some(note.title.clone()),
        lines,
    }
}

/// The last execution that read a note, with its agent and when.
pub(crate) fn last_reader<'a>(
    state: &'a ObservatoryV4,
    note: &Note,
) -> Option<(&'a Reader, String, i64)> {
    state
        .readers
        .iter()
        .filter_map(|reader| {
            let mark = reader.marks.iter().find(|mark| mark.note == note.id)?;
            Some((reader, mark.agent.clone(), mark.at))
        })
        .max_by_key(|(_, _, at)| *at)
}

fn star_card(state: &ObservatoryV4, galaxy: &Galaxy, note: &Note, star: usize) -> Option<Card> {
    let star = note.stars.get(star)?;
    let mut lines = vec![
        div()
            .flex()
            .gap(px(5.0))
            .child(line(format!("{} ·", star.kind)))
            .child(
                div()
                    .text_color(if broken(star.state) {
                        night::amber()
                    } else {
                        night::text_muted()
                    })
                    .child(state_words(star.state)),
            )
            .into_any_element(),
        div()
            .mt(px(5.0))
            .text_color(night::text())
            .line_height(gpui::relative(1.4))
            .child(state.words_of(note, star).to_owned())
            .into_any_element(),
    ];
    lines.push(code_line(match (&star.path, star.line) {
        (Some(path), Some(line)) => format!("{path}:{line}"),
        (Some(path), None) => path.clone(),
        (None, _) => "no place in the code".into(),
    }));
    lines.extend(star.lines.iter().take(3).filter_map(|(kind, to)| {
        let title = &galaxy.notes.get(*to as usize)?.title;
        Some(code_line(format!("{kind} → {title}")))
    }));
    Some(Card { title: None, lines })
}

fn region_card(galaxy: &Galaxy, region: RegionId) -> Card {
    let known = match region {
        RegionId::Top(top) => &galaxy.land.tops[top],
        RegionId::Leaf(leaf) => &galaxy.land.leaves[leaf],
    };
    let part = known.charted.map_or_else(
        || "not measured".to_owned(),
        |part| format!("{} charted", percent(part)),
    );
    let notes = counted(galaxy.notes_in(region), "note", "notes");
    Card {
        title: Some(known.path.clone()),
        lines: vec![line(format!("{part} · {notes}")).into_any_element()],
    }
}

fn tip(model: &AppModel) -> Option<AnyElement> {
    let state = &model.observatory_v4;
    let galaxy = state.galaxy.as_ref().filter(|_| {
        state.drag.is_none_or(|drag| !drag.moved) && state.travel.is_none() && !state.pilot.moving()
    })?;
    let open = state.open_note();
    let card = match state.hover? {
        Hover::Note(note) if Some(note) == open => return None,
        Hover::Note(note) => note_card(state, galaxy, note),
        Hover::Star(star) => star_card(state, galaxy, &galaxy.notes[open?], star)?,
        Hover::Region(region) => region_card(galaxy, region),
    };
    let [x, y] = state.pointer;
    let [width, height] = state.screen();
    // On the other side of the pointer when there is no room at its right.
    let back = x + 16.0 + TIP_WIDTH > width - 8.0;
    // Whole over the pointer when there is no room under it.
    let up = y + 160.0 > height - 8.0;
    Some(
        floats(div())
            .debug_selector(|| "observatory-tip".into())
            .absolute()
            .map(|tip| {
                if back {
                    tip.right(px(width - x + 14.0))
                } else {
                    tip.left(px(x + 16.0))
                }
            })
            .map(|tip| {
                if up {
                    tip.bottom(px((height - y + 12.0).max(8.0)))
                } else {
                    tip.top(px(y + 14.0))
                }
            })
            .min_w(px(180.0))
            .max_w(px(TIP_WIDTH))
            .rounded(px(10.0))
            .card_corners()
            .frame()
            .px(px(11.0))
            .py(px(9.0))
            .flex()
            .flex_col()
            .text_size(px(12.0))
            .children(card.title.map(|title| {
                div()
                    .mb(px(2.0))
                    .text_size(px(14.0))
                    .line_height(gpui::relative(1.3))
                    .font_weight(theme::strong())
                    .child(title)
            }))
            .children(card.lines)
            .into_any_element(),
    )
}

// ------------------------------------------------------------------ nothing to draw

/// What the Sky says while it has nothing: it is being read, it could not be, or the project was
/// never charted, and how that begins (`N260`).
fn nothing(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.observatory_v4;
    let galaxy = state.galaxy.as_ref();
    let empty = galaxy.is_some_and(|galaxy| galaxy.notes.is_empty()) && state.travel.is_none();
    if galaxy.is_some() && !empty && state.error.is_none() {
        return None;
    }
    let no_project = model.open_project_id(cx).is_none();
    let words = |title: &str, text: &str| (title.to_owned(), text.to_owned());
    let mut act: Option<AnyElement> = None;
    let (title, text) = if no_project {
        words(
            "Open a project to see its Sky",
            "Each folder of its code is a region, and each note a star in it.",
        )
    } else if let Some(error) = &state.error {
        act = Some(
            crate::widgets::small_btn(
                "observatory-retry",
                "Read again",
                crate::widgets::ButtonVariant::Secondary,
                true,
                cx,
                |model, _, cx| {
                    model.observatory_v4.error = None;
                    model.refresh_observatory(cx);
                    cx.notify();
                },
            )
            .into_any_element(),
        );
        ("The Sky could not be read".into(), error.clone())
    } else if galaxy.is_none() && !state.loaded {
        if state.travel.is_some() {
            return None;
        }
        words(
            "Reading the Sky…",
            "Its notes, and what the agents read of them.",
        )
    } else if state.indexing {
        words(
            "The Sky is being indexed",
            "It comes up here by itself when it is ready.",
        )
    } else if state.branch.is_some() {
        words("This branch has no notes", "Nothing was charted on it.")
    } else {
        match model.charge_stage() {
            super::charge::Stage::Consent if model.is_not_mapped() => {
                act = Some(super::charge::choose_again("observatory", cx));
                words(
                    "This project is not mapped",
                    "Nothing of its code is read, so its Sky stays empty.",
                )
            }
            super::charge::Stage::Consent => {
                act = Some(
                    div()
                        .w(px(440.0))
                        .p(px(6.0))
                        .rounded(px(10.0))
                        .card_corners()
                        .border_1()
                        .border_color(theme::border_strong())
                        .frame()
                        .bg(theme::surface())
                        .text_color(theme::text())
                        .child(super::charge::onboarding(model, "empty", cx))
                        .into_any_element(),
                );
                words(
                    "This Sky was not charted yet",
                    "The Stars come from the code. Choose how it begins.",
                )
            }
            super::charge::Stage::Ready | super::charge::Stage::Unknown => {
                if galaxy.is_none_or(|galaxy| galaxy.source == SurveySource::Nothing) {
                    act = Some(
                        crate::widgets::small_btn(
                            "observatory-load",
                            "Load the entire project",
                            crate::widgets::ButtonVariant::Primary,
                            !state.charge.busy,
                            cx,
                            // The count comes before anything is spent (`N262`).
                            |model, _, cx| model.open_charge(cx),
                        )
                        .into_any_element(),
                    );
                }
                words(
                    "The first Stars come with the next run",
                    "Each run charts the part of the code it touched.",
                )
            }
            stage => {
                act = super::charge::card(model, cx).map(|card| {
                    div()
                        .w(px(400.0))
                        .text_color(theme::text())
                        .child(card)
                        .into_any_element()
                });
                let asks = matches!(
                    stage,
                    super::charge::Stage::Branch(_)
                        | super::charge::Stage::Uncounted { .. }
                        | super::charge::Stage::Count(_)
                        | super::charge::Stage::Confirm(_)
                        | super::charge::Stage::Paused { .. }
                );
                if asks {
                    words(
                        "This Sky was not charted yet",
                        "Its load waits for your answer.",
                    )
                } else {
                    words(
                        "The first Stars are on their way",
                        "They come up here as the project is loaded.",
                    )
                }
            }
        }
    };
    // Something to read stays readable over a Sky that is only regions.
    let ground = |alpha: f32| crate::pipelines_v4::thumb::faded(night::ground(), alpha);
    Some(
        div()
            .id("observatory-empty")
            .debug_selector(|| "observatory-empty".into())
            .absolute()
            .inset_0()
            .bg(linear_gradient(
                180.0,
                linear_color_stop(ground(0.35), 0.0),
                linear_color_stop(ground(0.8), 1.0),
            ))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(14.0))
            .text_color(night::text())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(17.0))
                            .font_weight(theme::strong())
                            .child(title),
                    )
                    .child(
                        div()
                            .max_w(px(460.0))
                            .text_center()
                            .text_size(px(13.0))
                            .text_color(night::text_muted())
                            .child(text),
                    ),
            )
            .children(act)
            .into_any_element(),
    )
}

// ------------------------------------------------------------------ the top line

/// Where the developer is in the Sky, after the name of the screen (`R144`).
pub(crate) fn crumbs(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.observatory_v4;
    if model.sees_vault_files() {
        return vec![crumb(
            "files",
            "Files and links".into(),
            true,
            cx,
            |_, _| {},
        )];
    }
    let Some(galaxy) = &state.galaxy else {
        return Vec::new();
    };
    if let Some(note) = state.open_note() {
        let known = &galaxy.notes[note];
        let top = galaxy.top_of(note);
        let leaf = known.leaf;
        let region = &galaxy.land.tops[top];
        let inner = &galaxy.land.leaves[leaf];
        let mut path = vec![crumb(
            "region",
            region.name.clone(),
            false,
            cx,
            move |model, cx| model.go_to_sky_region(RegionId::Top(top), cx),
        )];
        let star = state.star.and_then(|star| known.stars.get(star));
        if inner.name != region.name {
            // A Star takes the room of the region: the folder says it.
            if star.is_some() {
                path.clear();
            }
            path.push(crumb(
                "folder",
                inner.name.clone(),
                false,
                cx,
                move |model, cx| model.go_to_sky_region(RegionId::Leaf(leaf), cx),
            ));
        }
        path.push(crumb(
            "note",
            known.title.clone(),
            star.is_none(),
            cx,
            |model, cx| model.choose_sky_star(None, cx),
        ));
        if let Some(star) = star {
            path.push(crumb("star", star.kind.clone(), true, cx, |_, _| {}));
        }
        return path;
    }
    if let Some(reader) = state.reader() {
        let who = if reader.agents.len() == 1 {
            reader.agents[0].as_str()
        } else {
            "its agents"
        };
        let words = format!("What {who} read · {}", reader.title);
        return vec![crumb("reading", words, true, cx, |_, _| {})];
    }
    if let Some(kind) = state.kind {
        let words = format!("{} notes", kind.words());
        return vec![crumb("kind", words, true, cx, |_, _| {})];
    }
    Vec::new()
}

fn crumb(
    id: &'static str,
    words: String,
    last: bool,
    cx: &mut Context<AppModel>,
    pick: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    let selector = format!("sky-crumb:{id}");
    div()
        .flex()
        .min_w_0()
        .when(!last, |crumb| crumb.flex_shrink_0())
        .items_center()
        .gap(px(6.0))
        .child(icon(Icon::ChevronRight, px(11.0), theme::text_subtle()))
        .child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .min_w_0()
                .max_w(px(if last { 340.0 } else { 220.0 }))
                .truncate()
                .map(|words| {
                    if last {
                        words.font_weight(theme::strong()).text_color(theme::text())
                    } else {
                        words
                            .text_color(theme::text_muted())
                            .cursor_pointer()
                            .hover(|style| style.text_color(theme::text()))
                            .on_click(cx.listener(move |model, _, _, cx| pick(model, cx)))
                    }
                })
                .child(words),
        )
        .into_any_element()
}

/// The search that points the telescope, with what it finds under it.
pub(crate) fn search(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.observatory_v4;
    let Some(input) = state
        .search
        .input
        .clone()
        .filter(|_| !model.sees_vault_files())
    else {
        return div().into_any_element();
    };
    let written = !state.search.query.is_empty();
    let narrow = state.open_note().is_some() || state.reading.is_some();
    div()
        .id("sky-search")
        .debug_selector(|| "sky-search".into())
        .relative()
        .w(px(if narrow { NARROW_SEARCH } else { SEARCH_WIDTH }))
        .flex_shrink_0()
        .capture_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
            let search = &mut model.observatory_v4.search;
            let last = search.results.len().saturating_sub(1);
            match event.keystroke.key.as_str() {
                "escape" => {
                    model.clear_sky_search(cx);
                    model.shell_focus.focus(window);
                }
                "down" => search.pick = (search.pick + 1).min(last),
                "up" => search.pick = search.pick.saturating_sub(1),
                "enter" => {
                    let pick = search.pick;
                    model.pick_in_sky(pick, cx);
                    model.shell_focus.focus(window);
                }
                _ => return,
            }
            cx.notify();
            cx.stop_propagation();
        }))
        .child(input)
        .child(div().absolute().left(px(9.0)).top(px(8.0)).child(icon(
            Icon::Search,
            px(13.0),
            theme::text_subtle(),
        )))
        .when(written, |field| {
            field.child(
                div()
                    .absolute()
                    .right(px(3.0))
                    .top(px(2.0))
                    .child(small_icon_button(
                        "sky-search-clear",
                        Icon::X,
                        "Clear the search",
                        true,
                        cx,
                        |model, _, cx| model.clear_sky_search(cx),
                    )),
            )
        })
        .when(state.search.open && written, |field| {
            field.child(gpui::deferred(found(model, cx)).with_priority(3))
        })
        .into_any_element()
}

fn found(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.observatory_v4;
    let Some(galaxy) = &state.galaxy else {
        return div().into_any_element();
    };
    let results = &state.search.results;
    let hits = state.search.hits.len();
    let rows = results.iter().enumerate().map(|(place, found)| {
        let (mark, name, about) = match found {
            Found::Region(region) => {
                let known = match region {
                    RegionId::Top(top) => &galaxy.land.tops[*top],
                    RegionId::Leaf(leaf) => &galaxy.land.leaves[*leaf],
                };
                let mark = div()
                    .size(px(9.0))
                    .rounded(px(3.0))
                    .border_1()
                    .border_dashed()
                    .border_color(theme::text_muted());
                let about = known.charted.map_or_else(
                    || "region".to_owned(),
                    |part| format!("region · {}", percent(part)),
                );
                (mark, known.path.clone(), about)
            }
            Found::Note(note) => {
                let known = &galaxy.notes[*note];
                let mark = div().size(px(7.0)).rounded_full().bg(if known.needs() > 0 {
                    theme::amber()
                } else {
                    theme::text()
                });
                let leaf = &galaxy.land.leaves[known.leaf].name;
                (
                    mark,
                    known.title.clone(),
                    format!("{} · {leaf}", known.kind.words()),
                )
            }
        };
        let selector = format!("sky-found:{place}");
        let v4 = profiles::active().is_v4();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .row_corners()
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.5))
            .cursor_pointer()
            .when(place == state.search.pick, |row| {
                row.bg(if v4 {
                    theme::surface_hover()
                } else {
                    theme::accent_soft()
                })
            })
            .hover(|style| style.bg(theme::surface_hover()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |model, _, window, cx| {
                    model.pick_in_sky(place, cx);
                    model.shell_focus.focus(window);
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .w(px(9.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_center()
                    .child(mark),
            )
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(
                div()
                    .flex_shrink_0()
                    .font_family(theme::code_font())
                    .text_size(px(11.0))
                    .text_color(theme::text_subtle())
                    .child(about),
            )
    });
    let hint = if results.is_empty() {
        Some("Nothing has that name in this Sky.".to_owned())
    } else {
        (hits > 7).then(|| format!("{} light up in the Sky", counted(hits, "note", "notes")))
    };
    let look = profiles::active();
    div()
        .debug_selector(|| "sky-search-results".into())
        .occlude()
        .absolute()
        .top(px(34.0))
        .right_0()
        .w(px(360.0))
        .p(px(4.0))
        .rounded(px(9.0))
        .card_corners()
        .border_1()
        .border_color(if look.is_v4() {
            theme::border_strong()
        } else {
            look.sheet_edge()
        })
        .frame()
        .bg(theme::surface())
        .shadow(theme::floating_shadow())
        .children(rows)
        .children(hint.map(|hint| {
            div()
                .debug_selector(|| "sky-search-hint".into())
                .px(px(8.0))
                .py(px(6.0))
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(hint)
        }))
        .into_any_element()
}

#[cfg(test)]
mod appearance_tests {
    use gpui::{Refineable, Style, Styled};

    use super::*;
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::appearance::surface_tests::contrast;
    use crate::theme::{ThemeMode, ThemeTestGuard};

    fn style(mut view: impl Styled) -> Style {
        let mut style = Style::default();
        style.refine(view.style());
        style
    }

    #[test]
    fn observatory_floating_controls_keep_night_shadow_and_profile_edges() {
        let _guard = ThemeTestGuard::new();
        for profile in &PROFILES {
            let dark_look = Look {
                profile,
                mode: ThemeMode::Dark,
            };
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                let look = Look { profile, mode };
                profiles::set_active(look);
                let s = style(floats(div()));
                assert_eq!(
                    s.background,
                    Some(gpui::Fill::Color(night::plate().into())),
                    "{}",
                    look.label()
                );
                assert_eq!(s.text.color, Some(night::text().into()), "{}", look.label());
                // Floating controls over the night Sky always cast the dark shadow (or none in flat profiles).
                assert_eq!(
                    s.box_shadow,
                    dark_look.floating_shadow(),
                    "{}: floats over night sky must keep dark-mode shadow",
                    look.label()
                );
                if profile.id() == "high-contrast" {
                    let edge: gpui::Rgba = s.border_color.expect("floats has border color").into();
                    let ratio = contrast(edge, night::ground());
                    assert!(
                        ratio >= 4.5,
                        "{}: High Contrast floating border over night sky gave {ratio:.2} < 4.5",
                        look.label()
                    );
                }
            }
        }
    }
}
