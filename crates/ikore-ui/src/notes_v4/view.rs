//! The screen and what it gives to the shell: the path and the search of the top line, the part of
//! the status bar, and the card that grows between the wall and the page.

use std::time::Instant;

use gpui::{
    AnyElement, Context, FontWeight, HighlightStyle, KeyDownEvent, StyledText, Window, canvas,
    deferred, div, prelude::*, px,
};
use ikore_core::companion_notes::{CompanionNote, NoteSource};
use ikore_core::voice::Dictation;

use super::{
    ARRIVAL_STEP, ARRIVES, CARD_COMES, CARD_GAP, CARD_LEAVES, CARD_MIN, CLOSES, GHOST_FADES, GLOWS,
    HIGHLIGHT_FADES, HIGHLIGHT_HOLDS, OPENS, PAGE_APPEARS, POPS, REFILTER_STEP, REFILTERS,
    REVIEW_OPENS, STAGGERED, Spoken, TAB_COMES, TAB_STEP, WALL_PAD, count,
};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::motion;
use crate::theme;
use crate::widgets::{icon, small_icon_button};

pub(crate) const PAGE_FADES_OUT: std::time::Duration = std::time::Duration::from_millis(200);
const SEARCH_ROWS: usize = 9;
const SEARCH_WIDTH: f32 = 300.0;

pub(crate) fn notes_screen(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    model.advance_notes(window, cx);
    model.focus_capture(window, cx);
    let stage = model.notes.stage.clone();
    div()
        .id("notes-screen")
        .debug_selector(|| "notes-screen".into())
        .relative()
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .bg(theme::bg())
        .child(
            canvas(
                move |area, window, _| {
                    let before = stage.replace(area);
                    // The wall counts its columns from the width: a new width draws again.
                    if before.size.width != area.size.width {
                        window.refresh();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .child(super::wall::wall(model, cx))
        .children(super::page::page(model, cx))
        .children(super::review::review(model, cx))
        .children(zoom_card(model))
        .into_any_element()
}

impl AppModel {
    /// What moves asks for frames; what rests asks for none.
    pub(crate) fn advance_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let notes = &mut self.notes;
        let width = f32::from(notes.stage.get().size.width);
        if width > 1.0 {
            let inner = width - 2.0 * WALL_PAD;
            let columns = ((inner + CARD_GAP) / (CARD_MIN + CARD_GAP))
                .floor()
                .max(1.0);
            notes.columns = columns as usize;
        }
        super::wall::follow(self, cx);
        let notes = &mut self.notes;
        notes
            .popped
            .retain(|_, since| now.duration_since(*since) < POPS);
        notes
            .glow
            .retain(|_, since| now.duration_since(*since) < GLOWS);
        if notes.arrived.is_some_and(|since| {
            now.duration_since(since) >= ARRIVES + ARRIVAL_STEP * STAGGERED as u32
        }) {
            notes.arrived = None;
        }
        if notes.refiltered.is_some_and(|since| {
            now.duration_since(since) >= REFILTERS + REFILTER_STEP * STAGGERED as u32
        }) {
            notes.refiltered = None;
        }
        if notes
            .tab_since
            .is_some_and(|since| now.duration_since(since) >= TAB_COMES + TAB_STEP * 8)
        {
            notes.tab_since = None;
        }
        if let Some(zoom) = &notes.zoom {
            let passed = now.duration_since(zoom.since);
            let length = if zoom.back {
                CLOSES + GHOST_FADES
            } else {
                OPENS + PAGE_APPEARS.max(GHOST_FADES)
            };
            if zoom.back && passed >= CLOSES && !notes.glow.contains_key(&zoom.note) {
                notes.glow.insert(zoom.note.clone(), now);
            }
            if passed >= length {
                notes.zoom = None;
            }
        }
        if notes.changed.as_ref().is_some_and(|(_, since)| {
            now.duration_since(*since) >= HIGHLIGHT_HOLDS + HIGHLIGHT_FADES
        }) {
            notes.changed = None;
        }
        let fading = notes
            .changed
            .as_ref()
            .is_some_and(|(_, since)| now.duration_since(*since) >= HIGHLIGHT_HOLDS);
        let reviewing = notes.review.as_ref().is_some_and(|review| {
            review.leaving.is_some()
                || now.duration_since(review.opened) < REVIEW_OPENS
                || now.duration_since(review.entered) < CARD_COMES + CARD_LEAVES
        });
        let moving = !notes.popped.is_empty()
            || !notes.glow.is_empty()
            || notes.arrived.is_some()
            || notes.refiltered.is_some()
            || notes.tab_since.is_some()
            || notes.zoom.is_some()
            || fading
            || (reviewing && !motion::reduced_motion());
        if moving {
            window.request_animation_frame();
        }
    }
}

/// The card that grows from the wall into the page, or folds back into its place (`R119`).
fn zoom_card(model: &AppModel) -> Option<AnyElement> {
    let zoom = model.notes.zoom.as_ref()?;
    let stage = model.notes.stage.get();
    if stage.size.width <= px(1.0) {
        return None;
    }
    let passed = Instant::now().saturating_duration_since(zoom.since);
    let length = if zoom.back { CLOSES } else { OPENS };
    let t = motion::ease_page((passed.as_secs_f32() / length.as_secs_f32()).clamp(0.0, 1.0));
    let card = (zoom.from.origin - stage.origin, zoom.from.size);
    let full = (gpui::point(px(0.0), px(0.0)), stage.size);
    let (from, to) = if zoom.back {
        (full, card)
    } else {
        (card, full)
    };
    let mix = |a: gpui::Pixels, b: gpui::Pixels| a + (b - a) * t;
    let gone =
        (passed.saturating_sub(length).as_secs_f32() / GHOST_FADES.as_secs_f32()).clamp(0.0, 1.0);
    Some(
        div()
            .debug_selector(|| "notes-zoom".into())
            .absolute()
            .left(mix(from.0.x, to.0.x))
            .top(mix(from.0.y, to.0.y))
            .w(mix(from.1.width, to.1.width))
            .h(mix(from.1.height, to.1.height))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme::accent())
            .bg(theme::surface())
            .opacity((1.0 - gone) * if zoom.back { 0.92 } else { 1.0 })
            .into_any_element(),
    )
}

// ------------------------------------------------------------------ the top line

/// The project the wall shows, before "Notes" (`N187`, `R118`).
pub(crate) fn project_chip(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let only = model
        .notes
        .filter
        .as_deref()
        .and_then(|id| model.note_project_name(id));
    let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let (measured, keyed) = (bounds.clone(), bounds.clone());
    let ink = if only.is_some() {
        theme::accent()
    } else {
        theme::text_muted()
    };
    div()
        .id("notes-filter")
        .debug_selector(|| "notes-filter".into())
        .relative()
        .flex_shrink_0()
        .tab_index(0)
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(if only.is_some() {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.5))
        .text_color(if only.is_some() {
            theme::accent()
        } else {
            theme::text()
        })
        .cursor_pointer()
        .hover(|chip| chip.bg(theme::surface_hover()))
        .focus_visible(|chip| chip.border_color(theme::accent()))
        .child(
            canvas(move |area, _, _| measured.set(area), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(icon(
            if only.is_some() {
                Icon::Folder
            } else {
                Icon::Network
            },
            px(12.0),
            ink,
        ))
        .child(
            div()
                .max_w(px(180.0))
                .truncate()
                .child(only.unwrap_or_else(|| "All projects".into())),
        )
        .child(icon(Icon::ChevronDown, px(11.0), ink))
        .on_click(
            cx.listener(move |model, event: &gpui::ClickEvent, window, cx| {
                if !crate::select_menu::released_key(event) {
                    model.open_select("notes-filter", bounds.get(), window, cx);
                }
            }),
        )
        .on_key_down(cx.listener(move |model, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space" | "down") {
                model.open_select("notes-filter", keyed.get(), window, cx);
                cx.stop_propagation();
            }
        }))
        .into_any_element()
}

/// What comes after "Notes" on the top line: the review, or the open note.
pub(crate) fn crumbs(model: &AppModel) -> Option<String> {
    if model.notes.review.is_some() {
        return Some("Review new".into());
    }
    model
        .notes
        .open
        .as_deref()
        .and_then(|id| model.notes.note(id))
        .map(CompanionNote::display_title)
}

/// "Notes" on the top line: out of the review or the page, back to the wall.
pub(crate) fn leave_to_wall(model: &mut AppModel, cx: &mut Context<AppModel>) {
    if model.notes.review.is_some() {
        model.leave_review(cx);
    } else {
        model.close_note(cx);
    }
}

// ------------------------------------------------------------------ the search

/// What a search finds in a note: the field and the text around the word.
struct Found {
    note: String,
    voice: bool,
    title: String,
    field: &'static str,
    snippet: String,
    matched: std::ops::Range<usize>,
    project: String,
}

fn find(model: &AppModel) -> Vec<Found> {
    let query = model.notes.query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    for note in &model.notes.snapshot.notes {
        let fields: [(&str, Option<&str>); 4] = [
            ("title", note.title.as_deref()),
            ("summary", note.summary.as_deref()),
            ("text", note.content_markdown.as_deref()),
            ("your words", Some(note.raw_input.as_str())),
        ];
        let hit = fields.iter().find_map(|(name, value)| {
            let value = value.as_ref()?.replace(['*', '`', '\n'], " ");
            let at = find_folded(&value, &query)?;
            Some((*name, value, at))
        });
        if let Some((field, value, at)) = hit {
            let (snippet, matched) = snippet(&value, at);
            found.push(Found {
                note: note.id.clone(),
                voice: note.source_type == NoteSource::Voice,
                title: note.display_title(),
                field,
                snippet,
                matched,
                project: model
                    .note_project_name(&note.project_id)
                    .unwrap_or_default(),
            });
            if found.len() == SEARCH_ROWS {
                break;
            }
        }
    }
    found
}

/// The byte range of `query` (already lowercase) in `text`, whatever its case.
fn find_folded(text: &str, query: &str) -> Option<std::ops::Range<usize>> {
    let wanted: Vec<char> = query.chars().collect();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    if wanted.is_empty() || chars.len() < wanted.len() {
        return None;
    }
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    (0..=chars.len() - wanted.len()).find_map(|start| {
        let same = wanted
            .iter()
            .enumerate()
            .all(|(i, c)| lower(chars[start + i].1) == *c);
        same.then(|| {
            let end = chars
                .get(start + wanted.len())
                .map_or(text.len(), |(at, _)| *at);
            chars[start].0..end
        })
    })
}

/// About thirty characters before the word and forty after it.
fn snippet(text: &str, at: std::ops::Range<usize>) -> (String, std::ops::Range<usize>) {
    let before: Vec<char> = text[..at.start].chars().collect();
    let cut_before = before.len() > 30;
    let head: String = before[before.len().saturating_sub(30)..].iter().collect();
    let after: Vec<char> = text[at.end..].chars().collect();
    let tail: String = after.iter().take(40).collect();
    let cut_after = after.len() > 40;
    let mut words = String::new();
    if cut_before {
        words.push('…');
    }
    words.push_str(&head);
    let start = words.len();
    words.push_str(&text[at.clone()]);
    let end = words.len();
    words.push_str(&tail);
    if cut_after {
        words.push('…');
    }
    (words, start..end)
}

/// The search of the top line, over the newest notes of every project (`R118`).
pub(crate) fn search(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let written = !model.notes.query.is_empty();
    let found = model.notes.search_open.then(|| results(model, cx));
    div()
        .id("notes-search")
        .debug_selector(|| "notes-search".into())
        .relative()
        .w(px(SEARCH_WIDTH))
        .flex_shrink_0()
        .capture_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
            match event.keystroke.key.as_str() {
                "escape" => {
                    model.clear_note_search(cx);
                    model.shell_focus.focus(window);
                }
                "enter" if model.notes.search_open => {
                    let pick = model.notes.search_pick;
                    if let Some(found) = find(model).into_iter().nth(pick) {
                        model.shell_focus.focus(window);
                        model.open_found_note(&found.note, cx);
                    }
                }
                "down" | "up" if model.notes.search_open => {
                    let down = event.keystroke.key == "down";
                    let total = find(model).len();
                    if total > 0 {
                        let pick = &mut model.notes.search_pick;
                        *pick = (*pick + if down { 1 } else { total - 1 }) % total;
                    }
                }
                _ => return,
            }
            cx.notify();
            cx.stop_propagation();
        }))
        .child(model.notes.search.clone())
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
                        "notes-search-clear",
                        Icon::X,
                        "Clear the search",
                        true,
                        cx,
                        |model, _, cx| model.clear_note_search(cx),
                    )),
            )
        })
        .children(found)
        .into_any_element()
}

fn results(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let found = find(model);
    let nothing = found.is_empty();
    let lit = model.notes.search_pick;
    let rows: Vec<AnyElement> = found
        .into_iter()
        .enumerate()
        .map(|(index, found)| {
            let note = found.note.clone();
            let title = (found.field != "title").then(|| found.title.clone());
            let highlight = HighlightStyle {
                color: Some(theme::text().into()),
                font_weight: Some(FontWeight::BOLD),
                background_color: Some(theme::accent_soft().into()),
                ..Default::default()
            };
            div()
                .id(gpui::SharedString::from(format!(
                    "notes-found:{}",
                    found.note
                )))
                .debug_selector(move || format!("notes-found:{index}"))
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .when(index == lit, |row| row.bg(theme::surface_hover()))
                .hover(|row| row.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, window, cx| {
                    model.shell_focus.focus(window);
                    model.open_found_note(&note, cx);
                }))
                .child(icon(
                    if found.voice {
                        Icon::Mic
                    } else {
                        Icon::NotebookPen
                    },
                    px(13.0),
                    theme::text_muted(),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .children(title.map(|title| {
                            div()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(theme::text())
                                .child(title)
                        }))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.5))
                                .text_color(theme::text_muted())
                                .child(
                                    StyledText::new(found.snippet)
                                        .with_highlights([(found.matched, highlight)]),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(theme::FONT_MONO)
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(format!("{} · {}", found.project, found.field)),
                )
                .into_any_element()
        })
        .collect();
    deferred(
        div()
            .debug_selector(|| "notes-results".into())
            .absolute()
            .top(px(33.0))
            .right_0()
            .w(px(SEARCH_WIDTH + 120.0))
            .p(px(4.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(theme::border_strong())
            .bg(theme::surface())
            .shadow(theme::floating_shadow())
            .occlude()
            .children(rows)
            .when(nothing, |list| {
                list.child(
                    div()
                        .px(px(8.0))
                        .py(px(6.0))
                        .text_size(px(11.5))
                        .text_color(theme::text_subtle())
                        .child("Nothing found in the notes."),
                )
            }),
    )
    .with_priority(16)
    .into_any_element()
}

// ------------------------------------------------------------------ the status bar

fn segment(id: &'static str, glyph: Option<Icon>, words: String) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .gap_1()
        .text_color(theme::text_muted())
        .children(glyph.map(|glyph| icon(glyph, px(12.0), theme::text_muted())))
        .child(words)
        .into_any_element()
}

/// What the wall holds, while it is on screen.
pub(crate) fn status_segments(model: &AppModel) -> Vec<AnyElement> {
    let notes = &model.notes;
    let project = notes
        .filter
        .as_deref()
        .and_then(|id| model.note_project_name(id))
        .unwrap_or_else(|| "All projects".into());
    let kept = notes
        .snapshot
        .notes
        .iter()
        .filter(|note| notes.in_scope(note) && !note.archived)
        .count();
    vec![
        segment("status-notes-scope", Some(Icon::NotebookPen), project),
        segment("status-notes-count", None, count(kept, "note", "notes")),
        segment(
            "status-notes-new",
            None,
            format!("{} new", notes.new_notes().len()),
        ),
    ]
}

/// The microphone while the developer speaks, on every screen (`R123`): no window opens.
pub(crate) fn voice_segment(model: &AppModel) -> Option<AnyElement> {
    let listening = model
        .voice_status
        .as_ref()
        .map(|status| status.dictation.clone())
        .unwrap_or_default();
    let (words, dot, pulses) = match (&listening, &model.notes.spoken) {
        (Dictation::Recording, _) => ("Recording · start sound", theme::danger(), true),
        (Dictation::Transcribing, _) => ("Transcribing…", theme::running(), true),
        (_, Some(Spoken::Organizing(_))) => ("Notes Scribe organizing…", theme::running(), true),
        (_, Some(Spoken::Saved(_))) => ("Note saved · saved sound", theme::success(), false),
        _ => return None,
    };
    let dot = div().size(px(8.0)).flex_shrink_0().rounded_full().bg(dot);
    let dot = if pulses && !motion::reduced_motion() {
        use gpui::AnimationExt as _;
        dot.with_animation("notes-voice-pulse", motion::pulse(), |dot, part| {
            dot.opacity(part)
        })
        .into_any_element()
    } else {
        dot.into_any_element()
    };
    let ink = if matches!(model.notes.spoken, Some(Spoken::Saved(_))) {
        theme::success()
    } else {
        theme::text()
    };
    Some(
        div()
            .id("status-voice")
            .debug_selector(|| "status-voice".into())
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_color(ink)
            .child(icon(Icon::Mic, px(12.0), ink))
            .child(dot)
            .child(words)
            .into_any_element(),
    )
}
