//! A card of the wall (`R117`, `R123`): the title and the summary cut to two and three lines, the
//! tags, where it came from, and what can be done with it under the pointer.

use std::time::Instant;

use gpui::{AnyElement, Context, Div, SharedString, canvas, div, prelude::*, px};
use ikore_core::companion_notes::{CompanionNote, NoteSource, NoteStatus};

use super::{
    ARRIVAL_STEP, ARRIVES, GLOWS, NotesAction, POPS, REFILTER_STEP, REFILTERS, STAGGERED, count,
    when_words,
};
use crate::app_model::AppModel;
use crate::appearance::geometry::Surface;
use crate::forge_v4::view::button;
use crate::icons::Icon;
use crate::motion;
use crate::sizing::StyledExt;
use crate::theme;
use crate::widgets::{ButtonVariant, StateMark, icon, state_mark};

/// Where the card is in its coming in: how visible and how far below its place.
fn coming_in(model: &AppModel, id: &str, order: usize, at: Instant) -> (f32, f32) {
    let notes = &model.notes;
    let step = |since: Instant, step: std::time::Duration, length: std::time::Duration| {
        let delay = step * order.min(STAGGERED) as u32;
        let passed = at.saturating_duration_since(since).saturating_sub(delay);
        motion::ease_page((passed.as_secs_f32() / length.as_secs_f32()).min(1.0))
    };
    let part = match (notes.popped.get(id), notes.refiltered, notes.arrived) {
        (Some(since), ..) => {
            let passed = at.saturating_duration_since(*since);
            motion::ease_page((passed.as_secs_f32() / POPS.as_secs_f32()).min(1.0))
        }
        (None, Some(since), _) => step(since, REFILTER_STEP, REFILTERS),
        (None, None, Some(since)) => step(since, ARRIVAL_STEP, ARRIVES),
        (None, None, None) => return (1.0, 0.0),
    };
    let rise = if notes.refiltered.is_some() { 6.0 } else { 8.0 };
    (part, rise * (1.0 - part))
}

/// How much is left of the ring of a card that just changed: it fades in `1.2 s`.
fn glow(model: &AppModel, id: &str, at: Instant) -> Option<f32> {
    let since = *model.notes.glow.get(id)?;
    let part = at.saturating_duration_since(since).as_secs_f32() / GLOWS.as_secs_f32();
    let left = 1.0 - motion::ease_out_cubic(part.min(1.0));
    (left > 0.0).then_some(left)
}

fn radius() -> f32 {
    crate::appearance::geometry::card_radius(11.0)
}

fn frame() -> Div {
    card_frame(false).frame()
}

fn card_frame(archived: bool) -> Div {
    let v4 = crate::appearance::profiles::active().is_v4();
    let archived_look = archived && !v4;
    div()
        .relative()
        .w_full()
        .rounded(px(radius()))
        .border_1()
        .when(archived_look, |card| card.border_dashed())
        .border_color(if archived_look {
            theme::border_strong()
        } else {
            theme::border()
        })
        .bg(if archived_look {
            theme::bg()
        } else {
            theme::surface()
        })
        .px(px(12.0))
        .pt(px(11.0))
        .pb(px(9.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
}

fn archived_opacity(archived: bool, shown: f32) -> f32 {
    if archived && crate::appearance::profiles::active().is_v4() {
        0.7 * shown
    } else {
        shown
    }
}

/// The voice note the computer is still transcribing: it has no words yet.
pub(crate) fn transcribing() -> AnyElement {
    frame()
        .debug_selector(|| "note-card:transcribing".into())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .text_color(theme::running())
                .child(state_mark(
                    "note-transcribing",
                    StateMark::Running,
                    px(13.0),
                ))
                .child("Transcribing your voice…"),
        )
        .into_any_element()
}

/// The words of a note that has no title yet: the start of the capture.
pub(crate) fn raw_words(note: &CompanionNote) -> String {
    let line = super::readable(&note.raw_input).replace('\n', " ");
    if line.chars().count() <= 90 {
        line
    } else {
        line.chars().take(89).collect::<String>() + "…"
    }
}

pub(crate) fn tag_chip(label: &'static str, lit: bool) -> Div {
    div()
        .px(px(6.0))
        .h(px(19.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(if lit {
            theme::accent_soft()
        } else {
            theme::surface_raised()
        })
        .flex()
        .items_center()
        .text_size(px(11.0))
        .text_color(theme::text_muted())
        .child(label)
}

pub(crate) fn project_pill(name: String) -> Div {
    div()
        .px(px(5.0))
        .h(px(17.0))
        .max_w(px(120.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface_raised())
        .flex()
        .items_center()
        .text_size(px(10.5))
        .text_color(theme::text_muted())
        .child(div().truncate().child(name))
}

/// The status of a note that is not organized yet, or could not be.
fn state_line(
    model: &AppModel,
    note: &CompanionNote,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let id = note.id.clone();
    if note.status == NoteStatus::Failed {
        let line = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(12.5))
            .text_color(theme::danger())
            .child(icon(Icon::TriangleAlert, px(13.0), theme::danger()))
            .child("Couldn't organize this note")
            .into_any_element();
        let again = id.clone();
        let retry = button(
            format!("note-retry:{id}"),
            None,
            "Organize again",
            ButtonVariant::Secondary,
            !model.notes.busy,
            cx,
            move |model, _, cx| {
                cx.stop_propagation();
                model.notes_action(NotesAction::Retry(again.clone()), cx);
            },
        )
        .self_start()
        .into_any_element();
        return vec![line, retry];
    }
    vec![
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(12.5))
            .text_color(theme::running())
            .child(state_mark(
                format!("note-organizing:{id}"),
                StateMark::Running,
                px(13.0),
            ))
            .child("Notes Scribe organizing…")
            .into_any_element(),
    ]
}

fn footer(model: &AppModel, note: &CompanionNote) -> Div {
    let notes = &model.notes;
    let mut line = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .min_w_0()
        .text_size(px(11.5))
        .text_color(theme::text_subtle())
        .child(icon(
            if note.source_type == NoteSource::Voice {
                Icon::Mic
            } else {
                Icon::Keyboard
            },
            px(13.0),
            theme::text_subtle(),
        ))
        .child(project_pill(
            model
                .note_project_name(&note.project_id)
                .unwrap_or_default(),
        ));
    if let Some(feature) = notes.snapshot.features.get(&note.id) {
        line = line.child(
            div()
                .debug_selector({
                    let id = note.id.clone();
                    move || format!("note-feature:{id}")
                })
                .flex()
                .items_center()
                .gap(px(4.0))
                .min_w_0()
                .text_color(theme::words(theme::purple()))
                .child(icon(Icon::Hammer, px(12.0), theme::purple()))
                .child(div().min_w_0().truncate().child(feature.title.clone())),
        );
    }
    if note.raw_redactions > 0 {
        let words = count(
            note.raw_redactions as usize,
            "secret removed",
            "secrets removed",
        );
        line = line.child(
            div()
                .id(SharedString::from(format!("note-secret:{}", note.id)))
                .tooltip(crate::widgets::text_tooltip(words))
                .child(icon(Icon::TriangleAlert, px(12.0), theme::warning())),
        );
    }
    line.child(div().flex_1()).child(
        div()
            .flex_shrink_0()
            .child(when_words(&note.created_at, notes.now())),
    )
}

/// Pin, archive and start a feature, under the pointer or the keyboard.
fn actions(model: &AppModel, note: &CompanionNote, cx: &mut Context<AppModel>) -> Div {
    let group = SharedString::from(format!("note-card:{}", note.id));
    let action = |glyph: Icon,
                  name: &'static str,
                  tip: &'static str,
                  act: NotesAction,
                  cx: &mut Context<AppModel>| {
        let id = format!("note-{name}:{}", note.id);
        let selector = id.clone();
        div()
            .id(SharedString::from(id))
            .debug_selector(move || selector.clone())
            .size(px(24.0))
            .rounded(px(5.0))
            .control_corners()
            .flex()
            .items_center()
            .justify_center()
            .tab_index(0)
            .cursor_pointer()
            .hover(|style| style.bg(theme::surface_raised()))
            .focus_visible(|style| style.bg(theme::surface_raised()))
            .reveal_action(group.clone())
            .tooltip(crate::widgets::text_tooltip(tip))
            .on_click(cx.listener(move |model, _, _, cx| {
                cx.stop_propagation();
                model.notes_action(act.clone(), cx);
            }))
            .child(icon(glyph, px(13.0), theme::text_muted()))
    };
    let mut bar = div()
        .absolute()
        .top(px(6.0))
        .right(px(6.0))
        .p(px(1.0))
        .rounded(px(7.0))
        .control_corners()
        .border_1()
        .when(crate::appearance::profiles::active().is_v4(), |bar| {
            bar.border_color(theme::border_strong())
                .bg(theme::surface_hover())
                .invisible()
                .group_hover(group.clone(), |s| s.visible())
        })
        .when(!crate::appearance::profiles::active().is_v4(), |bar| {
            bar.border_color(gpui::transparent_black())
                .group_hover(group.clone(), |s| {
                    s.border_color(theme::border_strong())
                        .bg(theme::surface_hover())
                })
        })
        .flex()
        .gap(px(1.0))
        .child(action(
            Icon::Pin,
            "pin",
            if note.pinned { "Unpin" } else { "Pin" },
            NotesAction::Pin(note.id.clone()),
            cx,
        ))
        .child(action(
            Icon::Archive,
            "archive",
            if note.archived {
                "Unarchive"
            } else {
                "Archive"
            },
            NotesAction::Archive(note.id.clone()),
            cx,
        ));
    if super::wall::can_start_feature(model, &note.id) {
        bar = bar.child(action(
            Icon::Hammer,
            "feature",
            "Start a feature with this note",
            NotesAction::StartFeature(note.id.clone()),
            cx,
        ));
    }
    bar
}

pub(crate) fn card(
    model: &mut AppModel,
    id: &str,
    order: usize,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let note = model.notes.note(id)?.clone();
    let selected = model.notes.selected.as_deref() == Some(id);
    let (shown, rise) = coming_in(model, id, order, at);
    let glow = glow(model, id, at);
    let group = SharedString::from(format!("note-card:{id}"));
    let places = model.notes.places.clone();
    let place = id.to_owned();
    let mut body = Vec::new();
    if note.status == NoteStatus::Ready {
        body.push(
            div()
                .pr(px(14.0))
                .text_size(px(13.4))
                .line_height(px(18.0))
                .font_weight(theme::strong())
                .overflow_hidden()
                .line_clamp(2)
                .child(super::title_of(&note))
                .into_any_element(),
        );
        if let Some(summary) = note.summary.clone() {
            body.push(
                div()
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .text_color(theme::text_muted())
                    .overflow_hidden()
                    .line_clamp(3)
                    .child(summary)
                    .into_any_element(),
            );
        }
        if !note.tags.is_empty() {
            body.push(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.0))
                    .children(note.tags.iter().map(|tag| tag_chip(tag.label(), false)))
                    .into_any_element(),
            );
        }
    } else {
        body.push(
            div()
                .pr(px(14.0))
                .italic()
                .text_size(px(13.0))
                .line_height(px(18.0))
                .text_color(theme::text_muted())
                .overflow_hidden()
                .line_clamp(2)
                .child(raw_words(&note))
                .into_any_element(),
        );
        body.extend(state_line(model, &note, cx));
    }
    let open = id.to_owned();
    let v4 = crate::appearance::profiles::active().is_v4();
    let divider = crate::appearance::profiles::active().profile.shape.divider;
    let card = card_frame(note.archived)
        .id(group.clone())
        .debug_selector({
            let id = group.clone();
            move || id.to_string()
        })
        .group(group.clone())
        .top(px(rise))
        .opacity(archived_opacity(note.archived, shown))
        .when(selected, |card| card.border_color(theme::accent()))
        .when(!v4 && divider > 1.0, |card| {
            card.border(px(divider))
                .px(px((12.0 + 1.0 - divider).max(0.0)))
                .pt(px((11.0 + 1.0 - divider).max(0.0)))
                .pb(px((9.0 + 1.0 - divider).max(0.0)))
        })
        .when_some(glow, |card, left| {
            let rest = if selected {
                theme::accent()
            } else {
                theme::border()
            };
            card.border_color(theme::mix(theme::accent(), rest, left))
                .child(crate::widgets::ring(
                    gpui::Hsla::from(theme::accent()).opacity(left),
                    3.0,
                    1.0,
                    radius(),
                ))
        })
        .cursor_pointer()
        .tab_index(0)
        .hover(move |style| {
            style.border_color(if selected {
                theme::accent()
            } else {
                theme::border_strong()
            })
        })
        .focus_visible(move |style| {
            if v4 {
                style.border_color(theme::accent())
            } else {
                style
                    .border_2()
                    .border_color(if selected {
                        theme::text()
                    } else {
                        theme::accent()
                    })
                    .px(px(11.0))
                    .pt(px(10.0))
                    .pb(px(8.0))
            }
        })
        .on_click(cx.listener(move |model, _, _, cx| {
            model.notes_action(NotesAction::Open(open.clone()), cx);
        }))
        .child(
            canvas(
                move |area, _, _| {
                    places.borrow_mut().insert(place, area);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .children(body)
        .child(footer(model, &note))
        .when(note.status == NoteStatus::Failed, |card| {
            // It follows the corners, as the edge of the card itself.
            card.child(
                div()
                    .absolute()
                    .inset(px(-1.0))
                    .rounded(px(radius()))
                    .border_l_3()
                    .border_color(theme::danger()),
            )
        })
        .when(note.is_new, |card| {
            card.child(
                div()
                    .debug_selector({
                        let id = id.to_owned();
                        move || format!("note-new:{id}")
                    })
                    .absolute()
                    .top(px(12.0))
                    .right(px(11.0))
                    .size(px(8.0))
                    .rounded_full()
                    .bg(theme::accent())
                    .group_hover(group.clone(), |dot| dot.invisible()),
            )
        })
        .child(actions(model, &note, cx));
    Some(card.into_any_element())
}

#[cfg(test)]
mod appearance_tests {
    use super::*;
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::theme::{ThemeMode, ThemeTestGuard};
    use gpui::{BorderStyle, Refineable, Style};

    fn style_of(mut el: impl Styled) -> Style {
        let mut s = Style::default();
        s.refine(el.style());
        s
    }

    fn contrast(a: gpui::Rgba, b: gpui::Rgba) -> f64 {
        let light = |c: gpui::Rgba| {
            let [r, g, b] = [c.r, c.g, c.b].map(|v| {
                let v = f64::from(v);
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    #[test]
    fn appearance_archived_note_keeps_full_opacity_and_readable_timestamp_in_profiles() {
        let _guard = ThemeTestGuard::new();
        for profile in &PROFILES {
            let limit = if profile.id() == "high-contrast" {
                7.0
            } else {
                4.5
            };
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                let look = Look { profile, mode };
                profiles::set_active(look);
                let opacity = archived_opacity(true, 1.0);
                assert_eq!(
                    opacity,
                    1.0,
                    "{}: archived note must keep full opacity",
                    look.label()
                );
                let s = style_of(card_frame(true));
                assert_eq!(
                    s.background,
                    Some(gpui::Fill::Color(theme::bg().into())),
                    "{}: archived note should sit on theme::bg()",
                    look.label()
                );
                assert_eq!(
                    s.border_style,
                    BorderStyle::Dashed,
                    "{}: archived note should use a dashed border",
                    look.label()
                );
                assert!(
                    contrast(theme::text_subtle(), theme::bg()) >= limit,
                    "{}: timestamp on bg() below {limit}",
                    look.label()
                );
            }
        }
        // v4 keeps its 0.7 opacity and solid surface frame.
        profiles::set_active(Look {
            profile: &profiles::V4,
            mode: ThemeMode::Light,
        });
        assert_eq!(archived_opacity(true, 1.0), 0.7);
        let s = style_of(card_frame(true));
        assert_eq!(
            s.background,
            Some(gpui::Fill::Color(theme::surface().into()))
        );
        assert_eq!(s.border_style, BorderStyle::Solid);
    }
}
