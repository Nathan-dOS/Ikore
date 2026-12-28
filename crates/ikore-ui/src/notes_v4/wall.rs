//! The wall (`R116–R118`): the capture box, the review button and the filters, then the cards of
//! every project by time, virtualized by rows with as many columns as the width takes.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, Context, Div, KeyDownEvent, SharedString, Window, canvas, div, prelude::*, px,
};
use ikore_core::companion_notes::{LIST_LIMIT, NoteSource, NoteStatus, NoteTag};
use ikore_core::voice::Dictation;

use super::{CARD_GAP, Group, NotesAction, WALL_PAD, count};
use crate::app_model::AppModel;
use crate::appearance::geometry::Surface;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, info_tip};

/// The card that stands for a voice note still being transcribed: it is not stored yet.
pub(crate) const TRANSCRIBING: &str = "voice:transcribing";
/// The room a field keeps before its words.
const FIELD_INSET: f32 = 9.0;
/// Under this width, the sources are told by their drawings.
const NARROW: f32 = 900.0;
/// The widest the capture box goes.
const CAPTURE_WIDTH: f32 = 900.0;

/// One row of the wall. A row carries what would change its height, so only it is measured again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Row {
    Capture,
    Tools,
    Empty(Empty),
    Header {
        group: Group,
        count: usize,
        open: bool,
    },
    Cards {
        ids: Vec<String>,
        /// Place of the first card among the cards of the wall, for the order they come in.
        first: usize,
        columns: usize,
        stamp: u64,
    },
    Truncated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Empty {
    Loading,
    /// The notes could not be read, and there are none from before.
    Unread,
    NoNotes,
    NoMatches,
}

/// The rows of what the wall shows now.
pub(crate) fn rows(model: &AppModel, open_project: Option<&str>) -> Vec<Row> {
    let notes = &model.notes;
    if !notes.known() && notes.error.is_some() {
        // Nothing to review or to filter; a note can still be written.
        return vec![Row::Capture, Row::Empty(Empty::Unread)];
    }
    let mut rows = vec![Row::Capture, Row::Tools];
    let now = notes.now();
    let listed: Vec<_> = notes.listed().collect();
    let transcribing = model
        .voice_status
        .as_ref()
        .is_some_and(|status| status.dictation == Dictation::Transcribing)
        && notes
            .filter
            .as_deref()
            .is_none_or(|project| open_project == Some(project));
    if listed.is_empty() && !transcribing {
        rows.push(Row::Empty(if !notes.known() {
            Empty::Loading
        } else if notes.filtering() {
            Empty::NoMatches
        } else {
            Empty::NoNotes
        }));
        return rows;
    }
    let columns = notes.columns.max(1);
    let mut first = 0;
    for group in Group::ALL {
        let mut of_group: Vec<_> = listed
            .iter()
            .filter(|note| Group::of(note, now) == group)
            .copied()
            .collect();
        of_group.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        let mut ids: Vec<(String, u64)> = of_group
            .iter()
            .map(|note| {
                let mut hasher = DefaultHasher::new();
                note.revision.hash(&mut hasher);
                (note.status as u8).hash(&mut hasher);
                notes.running_turn(&note.id).is_some().hash(&mut hasher);
                notes
                    .snapshot
                    .features
                    .contains_key(&note.id)
                    .hash(&mut hasher);
                (note.id.clone(), hasher.finish())
            })
            .collect();
        if group == Group::Today && transcribing {
            ids.insert(0, (TRANSCRIBING.to_owned(), 0));
        }
        if ids.is_empty() {
            continue;
        }
        let open = group != Group::Archived || notes.archived_open;
        rows.push(Row::Header {
            group,
            count: ids.len(),
            open,
        });
        if !open {
            continue;
        }
        for chunk in ids.chunks(columns) {
            let mut hasher = DefaultHasher::new();
            chunk.hash(&mut hasher);
            rows.push(Row::Cards {
                ids: chunk.iter().map(|(id, _)| id.clone()).collect(),
                first,
                columns,
                stamp: hasher.finish(),
            });
            first += chunk.len();
        }
    }
    if notes.snapshot.truncated {
        rows.push(Row::Truncated);
    }
    rows
}

/// Keeps the list in step with what it shows: only the rows that changed are measured again, so
/// the place the developer reads stays where it is.
pub(crate) fn follow(model: &mut AppModel, cx: &mut Context<AppModel>) {
    let open = model.open_project_id(cx);
    let rows = rows(model, open.as_deref());
    let notes = &mut model.notes;
    if *notes.rows == rows {
        return;
    }
    if notes.rows.len() == rows.len() {
        for (at, (old, new)) in notes.rows.iter().zip(&rows).enumerate() {
            if old != new {
                notes.wall.splice(at..at + 1, 1);
            }
        }
    } else {
        let top = notes.wall.logical_scroll_top();
        notes.wall.reset(rows.len());
        notes.wall.scroll_to(top);
    }
    notes.rows = Rc::new(rows);
}

pub(crate) fn wall(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    div()
        .id("notes-wall")
        .debug_selector(|| "notes-wall".into())
        .size_full()
        .flex()
        .flex_col()
        .child(gpui::list(model.notes.wall.clone(), cx.processor(row)).flex_1())
        .into_any_element()
}

fn row(
    model: &mut AppModel,
    index: usize,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let rows = Rc::clone(&model.notes.rows);
    let Some(row) = rows.get(index) else {
        return div().into_any_element();
    };
    let last = index + 1 == rows.len();
    // Cards leave the room between them below; what follows a group counts it.
    let after_cards = index > 0 && matches!(rows.get(index - 1), Some(Row::Cards { .. }));
    let body = match row {
        Row::Capture => capture(model, window, cx),
        Row::Tools => tools(model, cx),
        Row::Empty(empty) => nothing(*empty, model, cx),
        Row::Header { group, count, open } => header(*group, *count, *open, after_cards, cx),
        Row::Cards {
            ids,
            first,
            columns,
            ..
        } => cards(model, ids, *first, *columns, cx),
        Row::Truncated => div()
            .pt(px(14.0))
            .flex()
            .justify_center()
            .text_size(px(11.5))
            .text_color(theme::text_subtle())
            .child(format!(
                "Showing the newest {LIST_LIMIT} notes and the pinned ones."
            ))
            .into_any_element(),
    };
    div()
        .w_full()
        .px(px(WALL_PAD))
        .when(index == 0, |row| row.pt(px(16.0)))
        .when(last, |row| row.pb(px(34.0)))
        .child(body)
        .into_any_element()
}

// ------------------------------------------------------------------ the capture

fn capture(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> AnyElement {
    let focused =
        gpui::Focusable::focus_handle(model.notes.capture.read(cx), cx).is_focused(window);
    let written = !model.notes.capture.read(cx).value().trim().is_empty();
    let project = model
        .capture_project(cx)
        .and_then(|id| model.note_project_name(&id))
        .unwrap_or_else(|| "No project".into());
    let send = div()
        .id("notes-capture-save")
        .debug_selector(|| "notes-capture-save".into())
        .flex_shrink_0()
        .size(px(32.0))
        .rounded(px(8.0))
        .control_corners()
        .bg(theme::accent())
        .flex()
        .items_center()
        .justify_center()
        .tab_index(0)
        .border_2()
        .border_color(gpui::transparent_black())
        .focus_visible(|style| style.border_color(theme::text()))
        .tooltip(crate::widgets::text_tooltip("Save the note"))
        .when(written, |button| {
            button
                .cursor_pointer()
                .hover(|style| style.bg(theme::accent_hover()))
        })
        .on_click(cx.listener(|model, _, _, cx| {
            model.notes_action(NotesAction::Capture, cx);
        }))
        .child(icon(Icon::Send, px(16.0), theme::on_accent()));
    let bounds = Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let (measured, keyed) = (bounds.clone(), bounds.clone());
    let chip = div()
        .id("notes-capture-project")
        .debug_selector(|| "notes-capture-project".into())
        .relative()
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(12.0))
        .control_corners()
        .border_1()
        .border_color(theme::border_strong())
        .flex()
        .items_center()
        .gap(px(5.0))
        .tab_index(0)
        .cursor_pointer()
        .text_color(theme::text())
        .hover(|style| style.bg(theme::surface_hover()))
        .focus_visible(|style| style.border_color(theme::accent()))
        .control_space(9., 0., theme::accent())
        .tooltip(crate::widgets::text_tooltip("The project the note goes to"))
        .child(
            canvas(move |area, _, _| measured.set(area), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(icon(Icon::Folder, px(12.0), theme::text_muted()))
        .child(div().max_w(px(180.0)).truncate().child(project))
        .child(icon(Icon::ChevronDown, px(11.0), theme::text_muted()))
        .on_click(
            cx.listener(move |model, event: &gpui::ClickEvent, window, cx| {
                if !crate::select_menu::released_key(event) {
                    model.open_select("notes-capture-project", bounds.get(), window, cx);
                }
            }),
        )
        .on_key_down(cx.listener(move |model, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space" | "down") {
                model.open_select("notes-capture-project", keyed.get(), window, cx);
                cx.stop_propagation();
            }
        }));
    let bar = div()
        .mt(px(6.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.0))
        .text_size(px(12.0))
        .text_color(theme::text_muted())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(chip)
                .child(info_tip(
                    "notes-capture-project",
                    "The note goes to this project: the one of the screen you were on. Click to \
                     change it. Each note stays in its project.",
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(icon(Icon::Mic, px(14.0), theme::text_muted()))
                .child("You can also speak")
                .child(info_tip(
                    "notes-capture-voice",
                    "From any screen, hold the voice shortcut and speak: one sound marks the \
                     start, another the saved note, and no window opens. The note lands here, in \
                     the open project. The shortcut is in Settings → Voice.",
                )),
        )
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_color(theme::text_subtle())
                .child("The note is in right away, before the model")
                .child(info_tip(
                    "notes-capture-kept",
                    "Your words are kept before any call to the model, and secrets are removed \
                     right there. Then the Notes Scribe writes the title, the summary and the \
                     tags, in your language.",
                )),
        );
    div()
        .flex()
        .justify_center()
        .pb(px(10.0))
        .child(
            div()
                .debug_selector(|| "notes-capture".into())
                .w_full()
                .max_w(px(CAPTURE_WIDTH))
                .rounded(px(12.0))
                .control_corners()
                .border_1()
                .border_color(if focused {
                    theme::accent()
                } else {
                    theme::border_strong()
                })
                .inner_edge(
                    if focused && !crate::appearance::profiles::active().is_v4() {
                        2.
                    } else {
                        crate::appearance::profiles::active().profile.shape.outline
                    },
                    None,
                )
                .bg(theme::surface())
                .shadow(theme::card_shadow())
                .px(px(12.0))
                .pt(px(10.0))
                .pb(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                // The words stand on the edge of what is under them.
                                .ml(px(-FIELD_INSET))
                                .text_size(px(14.0))
                                .child(model.notes.capture.clone()),
                        )
                        .child(send),
                )
                .child(bar),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ the tools

fn chip(
    id: impl Into<SharedString>,
    on: bool,
    cx: &mut Context<AppModel>,
    action: NotesAction,
) -> gpui::Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(12.0))
        .control_corners()
        .border_1()
        .border_color(if on {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .when(on, |chip| chip.bg(theme::accent_soft()))
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.0))
        .text_color(if on {
            theme::accent()
        } else {
            theme::text_muted()
        })
        .tab_index(0)
        .cursor_pointer()
        .hover(|chip| chip.bg(theme::surface_hover()))
        .focus_visible(|chip| chip.border_color(theme::accent()))
        .control_space(9., 0., theme::accent())
        .on_click(cx.listener(move |model, _, _, cx| model.notes_action(action.clone(), cx)))
}

fn separator() -> Div {
    div()
        .w(px(1.0))
        .h(px(20.0))
        .mx(px(4.0))
        .bg(theme::border_strong())
}

fn tools(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let notes = &model.notes;
    let new = notes.new_notes().len();
    let base: Vec<_> = notes
        .snapshot
        .notes
        .iter()
        .filter(|note| notes.in_scope(note) && !note.archived)
        .collect();
    let review = div()
        .id("notes-review")
        .debug_selector(|| "notes-review".into())
        .h(px(28.0))
        .px(px(12.0))
        .rounded(px(14.0))
        .control_corners()
        .border_1()
        .flex()
        .items_center()
        .gap(px(7.0))
        .text_size(px(12.5))
        .tab_index(0)
        .cursor_pointer()
        .focus_visible(|style| style.border_color(theme::text()))
        .map(|button| {
            if new > 0 {
                button
                    .border_color(theme::accent())
                    .bg(theme::accent_soft())
                    .text_color(theme::accent())
                    .font_weight(theme::strong())
            } else {
                button
                    .border_color(theme::border_strong())
                    .text_color(theme::text_muted())
            }
        })
        .control_space(
            12.,
            0.,
            if new > 0 {
                theme::text()
            } else {
                theme::accent()
            },
        )
        .hover(|style| {
            if crate::appearance::profiles::active().is_v4() {
                style.opacity(theme::HOVER_OPACITY)
            } else {
                style.bg(theme::surface_hover())
            }
        })
        .on_click(cx.listener(|model, _, _, cx| model.notes_action(NotesAction::StartReview, cx)))
        .child(icon(
            Icon::Layers,
            px(14.0),
            if new > 0 {
                theme::accent()
            } else {
                theme::text_muted()
            },
        ))
        .child(if new > 0 {
            format!("Review new ({new})")
        } else {
            "Review new".into()
        });
    let tags: Vec<AnyElement> = NoteTag::ALL
        .into_iter()
        .filter_map(|tag| {
            let with = base
                .iter()
                .filter(|note| {
                    note.tags.contains(&tag)
                        && notes.source.is_none_or(|source| note.source_type == source)
                })
                .count();
            let on = notes.tag == Some(tag);
            (with > 0 || on).then(|| {
                chip(
                    format!("notes-tag-{}", tag.id()),
                    on,
                    cx,
                    NotesAction::ToggleTag(tag),
                )
                .child(tag.label())
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(if on {
                            theme::accent()
                        } else {
                            theme::text_subtle()
                        })
                        .child(with.to_string()),
                )
                .into_any_element()
            })
        })
        .collect();
    // With the panel open in a small window, the drawing of each source says it by itself, so the
    // filters stay on one line.
    let narrow = (1.0..NARROW).contains(&f32::from(notes.stage.get().size.width));
    let sources = [
        (NoteSource::Voice, "voice", "Voice", Icon::Mic),
        (NoteSource::Text, "text", "Text", Icon::Keyboard),
    ]
    .map(|(source, id, label, glyph)| {
        let with = base
            .iter()
            .filter(|note| {
                note.source_type == source && notes.tag.is_none_or(|t| note.tags.contains(&t))
            })
            .count();
        let on = notes.source == Some(source);
        chip(
            format!("notes-source-{id}"),
            on,
            cx,
            NotesAction::ToggleSource(source),
        )
        .child(icon(
            glyph,
            px(12.0),
            if on {
                theme::accent()
            } else {
                theme::text_muted()
            },
        ))
        .map(|chip| {
            if narrow {
                chip.tooltip(crate::widgets::text_tooltip(label))
            } else {
                chip.child(label)
            }
        })
        .child(
            div()
                .text_size(px(11.0))
                .text_color(if on {
                    theme::accent()
                } else {
                    theme::text_subtle()
                })
                .child(with.to_string()),
        )
    });
    let tagged = !tags.is_empty();
    div()
        .debug_selector(|| "notes-tools".into())
        .pt(px(2.0))
        .pb(px(2.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(review)
        .child(info_tip(
            "notes-review",
            "A new note has a dot until you open it. Review new goes through them one at a time: \
             keep, pin, archive, start a feature or delete.",
        ))
        .when(tagged, |row| {
            row.child(separator()).children(tags).child(info_tip(
                "notes-tags",
                "The tags are a fixed list: the Notes Scribe picks one to three for each note. \
                 The number counts the notes with that tag, archived ones aside. Click again to \
                 drop the filter; Esc drops it too.",
            ))
        })
        .child(separator())
        .children(sources)
        .into_any_element()
}

// ------------------------------------------------------------------ the groups

fn header(
    group: Group,
    total: usize,
    open: bool,
    after_cards: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let words = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(group.words())
        .child(div().child(total.to_string()));
    let row = div()
        .pt(px(if after_cards { 18.0 - CARD_GAP } else { 18.0 }))
        .pb(px(8.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(px(12.0))
        .text_color(theme::text_subtle());
    if group != Group::Archived {
        return row.child(words).into_any_element();
    }
    row.child(
        div()
            .id("notes-archived")
            .debug_selector(|| "notes-archived".into())
            .ml(px(-4.0))
            .px(px(4.0))
            .py(px(2.0))
            .rounded(px(6.0))
            .row_corners()
            .flex()
            .items_center()
            .gap(px(6.0))
            .tab_index(0)
            .cursor_pointer()
            .hover(|style| {
                style
                    .text_color(theme::text_muted())
                    .bg(theme::surface_hover())
            })
            .focus_visible(|style| style.bg(theme::surface_hover()))
            .on_click(cx.listener(|model, _, _, cx| {
                model.notes_action(NotesAction::ToggleArchived, cx);
            }))
            .child(icon(
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                px(12.0),
                theme::text_subtle(),
            ))
            .child(words),
    )
    .child(info_tip(
        "notes-archived",
        "Archiving takes a note off the wall without deleting anything; it comes back when you \
         unarchive it.",
    ))
    .into_any_element()
}

fn cards(
    model: &mut AppModel,
    ids: &[String],
    first: usize,
    columns: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let at = Instant::now();
    let mut row = div()
        .flex()
        .items_start()
        .gap(px(CARD_GAP))
        .pb(px(CARD_GAP));
    for (offset, id) in ids.iter().enumerate() {
        let element = if id == TRANSCRIBING {
            Some(super::card::transcribing())
        } else {
            super::card::card(model, id, first + offset, at, cx)
        };
        row = row.child(div().flex_1().min_w_0().children(element));
    }
    for _ in ids.len()..columns {
        row = row.child(div().flex_1().min_w_0());
    }
    row.into_any_element()
}

fn nothing(empty: Empty, model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let (title, words) = match empty {
        Empty::Loading => ("", "Reading the notes…".to_owned()),
        Empty::Unread => (
            "The notes could not be read.",
            model.notes.error.clone().unwrap_or_default(),
        ),
        Empty::NoNotes => (
            "No notes yet.",
            "Write an idea in the box above and press Enter, or hold the voice shortcut on any \
             screen and speak."
                .to_owned(),
        ),
        Empty::NoMatches => (
            "",
            format!(
                "No note matches these filters. Esc clears them. {} without them.",
                count(
                    model
                        .notes
                        .snapshot
                        .notes
                        .iter()
                        .filter(|note| model.notes.in_scope(note))
                        .count(),
                    "note",
                    "notes"
                )
            ),
        ),
    };
    div()
        .debug_selector(move || {
            match empty {
                Empty::Loading => "notes-loading",
                Empty::Unread => "notes-unread",
                Empty::NoNotes => "notes-empty",
                Empty::NoMatches => "notes-no-matches",
            }
            .into()
        })
        .pt(px(64.0))
        .flex()
        .justify_center()
        .child(
            div()
                .max_w(px(520.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .text_size(px(13.0))
                .line_height(px(20.0))
                .text_color(theme::text_muted())
                .when(!title.is_empty(), |block| {
                    block.child(
                        div()
                            .font_weight(theme::strong())
                            .text_color(theme::text())
                            .child(title),
                    )
                })
                .child(div().text_center().child(words))
                .when(empty == Empty::Unread, |block| {
                    block.child(div().pt(px(8.0)).child(crate::forge_v4::view::button(
                        "notes-read-again",
                        Some(Icon::RotateCw),
                        "Try again",
                        ButtonVariant::Secondary,
                        true,
                        cx,
                        |model, _, cx| model.refresh_notes(cx),
                    )))
                }),
        )
        .into_any_element()
}

/// A note that is waiting for the Scribe, or failed, is not one to start a feature from.
pub(crate) fn can_start_feature(model: &AppModel, id: &str) -> bool {
    model.notes.note(id).is_some_and(|note| {
        note.status == NoteStatus::Ready && !model.notes.snapshot.features.contains_key(id)
    })
}
