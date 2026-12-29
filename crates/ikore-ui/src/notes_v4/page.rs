//! The page of a note (`R119`, `R120`): what the Scribe wrote, the developer's own words, the
//! actions and the conversation that changes this note only, with what changed lit for a while
//! and Undo on the last answer.

use std::time::{Duration, Instant};

use gpui::{AnyElement, Bounds, Context, Div, Hsla, Pixels, SharedString, div, prelude::*, px};
use ikore_core::companion_notes::{
    CompanionNote, NoteSource, NoteStatus, NoteTurn, NoteTurnKind, explain_note_failure,
};
use ikore_core::feature_forge::TurnFailureKind;

use super::{
    CLOSES, Changed, GHOST_FADES, HIGHLIGHT_FADES, HIGHLIGHT_HOLDS, NotesAction, OPENS, WORDS_COME,
    WORDS_LEAVE, Zoom, content_lines, count, when_long,
};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::coded_text::CodedText;
use crate::forge_v4::view::button;
use crate::icons::Icon;
use crate::motion;
use crate::selectable_message::SelectableMessage;
use crate::sizing::{StyledExt, with_rem};
use crate::theme;
use crate::widgets::{ButtonVariant, StateMark, icon, info_tip, state_mark};

/// The widest the page of a note reads.
const PAGE_WIDTH: f32 = 760.0;

/// Text the developer can select and copy, without the margin a message leaves under it.
///
/// A message sizes its words by the rem and not by the text around it, so it is given the rem
/// that makes them `size`.
fn selectable(id: impl Into<SharedString>, text: impl Into<String>, size: f32) -> Div {
    let rem = size / 0.875;
    div()
        .min_w_0()
        .mb(px(-0.75 * rem))
        .child(with_rem(px(rem), SelectableMessage::new(id, text)))
}

/// A note between its card and its page (`R119`). The note itself grows out of the card and
/// folds back into it, so it is there when the growth ends and the wall never shows through it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Unfold {
    /// Where the card or the page is, in the stage.
    pub place: Bounds<Pixels>,
    /// How far left the page sits inside it: its column starts at the edge of the card.
    pub shift: Pixels,
    /// How much of the words shows.
    pub words: f32,
    /// What is left of the card's own face, and of its outline.
    pub face: f32,
    pub outline: f32,
    /// The folded card giving way to the one on the wall.
    pub solid: f32,
}

pub(crate) fn unfold(zoom: &Zoom, stage: Bounds<Pixels>, at: Instant) -> Unfold {
    let passed = at.saturating_duration_since(zoom.since);
    let over = |after: Duration, length: Duration| {
        (passed.saturating_sub(after).as_secs_f32() / length.as_secs_f32()).min(1.0)
    };
    let length = if zoom.back { CLOSES } else { OPENS };
    let t = motion::ease_page(over(Duration::ZERO, length));
    // 0 is the card, 1 is the page.
    let grown = if zoom.back { 1.0 - t } else { t };
    let card = zoom.from.origin - stage.origin;
    let mix = |from: Pixels, to: Pixels| from + (to - from) * grown;
    let column = ((stage.size.width - px(PAGE_WIDTH)) / 2.0).max(px(0.0));
    Unfold {
        place: Bounds::new(
            gpui::point(mix(card.x, px(0.0)), mix(card.y, px(0.0))),
            gpui::size(
                mix(zoom.from.size.width, stage.size.width),
                mix(zoom.from.size.height, stage.size.height),
            ),
        ),
        shift: column * (1.0 - grown),
        words: if zoom.back {
            1.0 - over(Duration::ZERO, WORDS_LEAVE)
        } else {
            over(Duration::ZERO, WORDS_COME)
        },
        face: (1.0 - grown).clamp(0.0, 1.0),
        outline: if zoom.back {
            over(Duration::ZERO, WORDS_LEAVE)
        } else {
            1.0 - over(OPENS * 3 / 5, OPENS * 2 / 5)
        },
        solid: if zoom.back {
            1.0 - over(CLOSES, GHOST_FADES)
        } else {
            1.0
        },
    }
}

pub(crate) fn page(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    if model.notes.review.is_some() {
        return None;
    }
    // The note on screen: the one folding back into its card, or the open one.
    let open = model.notes.open.as_deref();
    let zoom = model.notes.zoom.as_ref().filter(|zoom| {
        if zoom.back {
            open.is_none()
        } else {
            open == Some(zoom.note.as_str())
        }
    });
    let id = zoom.map(|zoom| zoom.note.as_str()).or(open)?;
    let note = model.notes.note(id)?.clone();
    let stage = model.notes.stage.get();
    let moving = zoom
        .filter(|_| stage.size.width > px(1.0))
        .map(|zoom| (unfold(zoom, stage, Instant::now()), zoom.back));
    let words = moving.map_or(1.0, |(unfold, _)| unfold.words);
    // Words that have left the folding card are not worked out again.
    let content = (words > 0.0 || moving.is_none_or(|(_, back)| !back)).then(|| {
        div()
            .w_full()
            .max_w(px(PAGE_WIDTH))
            .flex_shrink_0()
            .px(px(24.0))
            .pt(px(16.0))
            .pb(px(34.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(body(model, &note, cx))
    });
    // The page keeps the size of the stage while its frame grows, so no line wraps anew.
    let sheet = div()
        .id("notes-page")
        .debug_selector(|| "notes-page".into())
        .absolute()
        .overflow_y_scroll()
        .track_scroll(&model.notes.page_scroll)
        .flex()
        .flex_col()
        .items_center()
        .opacity(words)
        .children(content);
    let frame = div().absolute().overflow_hidden().bg(theme::bg());
    let frame = match moving {
        None => frame.inset_0().occlude().child(sheet.inset_0()),
        Some((unfold, back)) => {
            let corner = px(crate::appearance::geometry::card_radius(12.) * unfold.face);
            let over_it = || div().absolute().inset_0().rounded(corner);
            frame
                .debug_selector(|| "notes-zoom".into())
                .left(unfold.place.origin.x)
                .top(unfold.place.origin.y)
                .w(unfold.place.size.width)
                .h(unfold.place.size.height)
                .rounded(corner)
                .opacity(unfold.solid)
                // A folding card lets the pointer through to the wall it goes back to.
                .when(!back, InteractiveElement::occlude)
                .child(over_it().bg(theme::surface()).opacity(unfold.face))
                .child(
                    sheet
                        .top_0()
                        .left(-unfold.shift)
                        .w(stage.size.width)
                        .h(stage.size.height),
                )
                .child(
                    over_it()
                        .border_1()
                        .border_color(theme::accent())
                        .opacity(unfold.outline),
                )
        }
    };
    Some(frame.into_any_element())
}

/// What the last adjustment changed in this note, and how strongly it is still lit.
fn lit<'a>(model: &'a AppModel, note: &str, at: Instant) -> Option<(&'a Changed, f32)> {
    let (changed, since) = model.notes.changed.as_ref()?;
    if changed.note != note {
        return None;
    }
    let passed = at.saturating_duration_since(*since);
    let fading = passed.saturating_sub(HIGHLIGHT_HOLDS).as_secs_f32();
    let strength = if motion::reduced_motion() {
        if passed < HIGHLIGHT_HOLDS { 1.0 } else { 0.0 }
    } else {
        1.0 - (fading / HIGHLIGHT_FADES.as_secs_f32()).min(1.0)
    };
    (strength > 0.0).then_some((changed, strength))
}

fn glow_of(strength: f32) -> Hsla {
    let mut color: Hsla = theme::accent_soft().into();
    color.a = strength;
    color
}

/// A block lit because the last adjustment changed it.
fn marked(content: Div, strength: Option<f32>) -> Div {
    match strength {
        Some(strength) => content.rounded(px(4.0)).bg(glow_of(strength)),
        None => content,
    }
}

fn body(model: &AppModel, note: &CompanionNote, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let at = Instant::now();
    let ready = note.status == NoteStatus::Ready;
    let lit = lit(model, &note.id, at);
    let mut blocks = vec![
        div()
            .child(
                button(
                    "note-back",
                    Some(Icon::ChevronLeft),
                    "Back to the wall",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    |model, _, cx| model.notes_action(NotesAction::Close, cx),
                )
                .self_start(),
            )
            .flex()
            .into_any_element(),
    ];
    let title = if ready {
        marked(
            div()
                .text_size(px(19.0))
                .line_height(px(25.0))
                .font_weight(theme::strong()),
            lit.and_then(|(c, s)| c.title.then_some(s)),
        )
    } else {
        div()
            .italic()
            .text_size(px(17.0))
            .line_height(px(24.0))
            .text_color(theme::text_muted())
    };
    let words = if ready {
        super::title_of(note)
    } else {
        super::card::raw_words(note)
    };
    blocks.push(
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pb(px(2.0))
            .child(title.debug_selector(|| "note-title".into()).child(words))
            .child(meta(model, note, lit.is_some_and(|(c, _)| c.tags)))
            .into_any_element(),
    );
    blocks.extend(feature_box(model, note, cx));
    blocks.extend(state_box(model, note, cx));
    if ready {
        blocks.extend(summary_block(
            note,
            lit.and_then(|(c, s)| c.summary.then_some(s)),
            theme::surface(),
        ));
        blocks.extend(bullets(note, lit));
        blocks.extend(notices(model, &note.id));
    }
    blocks.push(raw_words_section(model, note, !ready, cx));
    blocks.push(actions(model, note, cx));
    if model.notes.confirm_delete.as_deref() == Some(note.id.as_str()) {
        blocks.push(confirm_delete(NotesAction::ConfirmDelete, cx));
    }
    if ready {
        blocks.push(conversation(model, note, cx));
    }
    blocks
}

/// Where it came from, the project, when and the tags.
pub(crate) fn meta(model: &AppModel, note: &CompanionNote, tags_lit: bool) -> AnyElement {
    let spoken = note.source_type == NoteSource::Voice;
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.0))
        .text_color(theme::text_muted())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon(
                    if spoken { Icon::Mic } else { Icon::Keyboard },
                    px(13.0),
                    theme::text_muted(),
                ))
                .child(if spoken { "spoken" } else { "typed" }),
        )
        .child(super::card::project_pill(
            model
                .note_project_name(&note.project_id)
                .unwrap_or_default(),
        ))
        .child(when_long(&note.created_at, model.notes.now()))
        .children(
            note.tags
                .iter()
                .map(|tag| super::card::tag_chip(tag.label(), tags_lit)),
        )
        .into_any_element()
}

fn feature_box(
    model: &AppModel,
    note: &CompanionNote,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let feature = model.notes.snapshot.features.get(&note.id)?;
    let id = note.id.clone();
    Some(
        div()
            .debug_selector(|| "note-feature-box".into())
            .flex()
            .items_center()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(9.0))
            .card_corners()
            .border_1()
            .border_color(theme::mix(theme::purple(), theme::border(), 0.45))
            .frame()
            .text_size(px(12.8))
            .child(icon(Icon::Hammer, px(14.0), theme::purple()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap(px(4.0))
                    .child(div().flex_shrink_0().child("Became the feature"))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(theme::strong())
                            .child(feature.title.clone()),
                    ),
            )
            .child(button(
                "note-open-feature",
                None,
                "Open in Forge",
                ButtonVariant::Secondary,
                true,
                cx,
                move |model, _, cx| {
                    model.notes_action(NotesAction::OpenFeature(id.clone()), cx);
                },
            ))
            .into_any_element(),
    )
}

/// Organizing, or why it could not be, with what can be done.
fn state_box(
    model: &AppModel,
    note: &CompanionNote,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let running = model.notes.running_turn(&note.id).cloned();
    if note.status == NoteStatus::Structuring {
        return Some(
            working_line(
                "note-working",
                "The Notes Scribe is organizing this note…",
                running,
                cx,
            )
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(9.0))
            .card_corners()
            .border_1()
            .border_color(theme::mix(theme::running(), theme::border(), 0.45))
            .frame()
            .bg(theme::running_soft())
            .into_any_element(),
        );
    }
    if note.status != NoteStatus::Failed {
        return None;
    }
    let latest = model
        .notes
        .history
        .iter()
        .rev()
        .find(|turn| turn.note_id == note.id && turn.kind == NoteTurnKind::Structure);
    let failure = latest.and_then(|turn| turn.failure.clone());
    let explanation = failure.as_ref().map(explain_note_failure);
    let technical = failure
        .as_ref()
        .filter(|f| f.kind != TurnFailureKind::Cancelled)
        .map(|f| f.technical.clone());
    let retry = note.id.clone();
    Some(
        div()
            .debug_selector(|| "note-failed".into())
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(9.0))
            .card_corners()
            .border_1()
            .border_color(theme::mix(theme::danger(), theme::border(), 0.45))
            .frame()
            .bg(theme::danger_soft())
            .text_size(px(12.8))
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(icon(Icon::TriangleAlert, px(14.0), theme::danger()))
                    .child(div().flex_1().min_w_0().child(format!(
                        "{} Your text is kept.",
                        explanation.as_ref().map_or_else(
                            || "This note could not be organized.".to_owned(),
                            |e| e.summary.clone()
                        )
                    ))),
            )
            .children(
                explanation
                    .filter(|_| technical.is_some())
                    .map(|e| div().text_color(theme::text_muted()).child(e.remedy)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(button(
                        "note-retry-structure",
                        Some(Icon::RotateCw),
                        "Organize again",
                        ButtonVariant::Primary,
                        !model.notes.busy,
                        cx,
                        move |model, _, cx| {
                            model.notes_action(NotesAction::Retry(retry.clone()), cx);
                        },
                    ))
                    .children(technical.as_ref().map(|_| {
                        button(
                            "note-failure-detail",
                            None,
                            if model.notes.failure_open {
                                "Hide technical detail"
                            } else {
                                "Technical detail"
                            },
                            ButtonVariant::Ghost,
                            true,
                            cx,
                            |model, _, cx| model.notes_action(NotesAction::ToggleFailure, cx),
                        )
                    })),
            )
            .children(
                technical
                    .filter(|_| model.notes.failure_open)
                    .map(|detail| {
                        div().text_color(theme::text_subtle()).child(selectable(
                            format!("note-technical:{}", note.id),
                            detail,
                            12.0,
                        ))
                    }),
            )
            .into_any_element(),
    )
}

/// The spinner, the words and, when there is a turn to stop, Cancel.
fn working_line(
    id: &'static str,
    words: &'static str,
    running: Option<String>,
    cx: &mut Context<AppModel>,
) -> Div {
    div()
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.8))
        .text_color(theme::running())
        .child(state_mark(id, StateMark::Running, px(13.0)))
        .child(div().flex_1().min_w_0().child(words))
        .children(running.map(|turn| {
            button(
                "note-cancel",
                None,
                "Cancel",
                ButtonVariant::Ghost,
                true,
                cx,
                move |model, _, cx| model.notes_action(NotesAction::Cancel(turn.clone()), cx),
            )
        }))
}

/// `ground` is a step from what the summary stands on, so it reads as a part of its own.
pub(crate) fn summary_block(
    note: &CompanionNote,
    strength: Option<f32>,
    ground: gpui::Rgba,
) -> Option<AnyElement> {
    let summary = note.summary.clone()?;
    Some(
        div()
            .debug_selector(|| "note-summary".into())
            .px(px(14.0))
            .py(px(10.0))
            .border_l_3()
            .border_color(theme::accent())
            .rounded_r(px(9.0))
            .bg(ground)
            .relative()
            .children(strength.map(|strength| {
                div()
                    .absolute()
                    .inset_0()
                    .rounded_r(px(9.0))
                    .bg(glow_of(strength))
            }))
            .child(selectable(
                format!("note-summary:{}", note.id),
                summary,
                14.0,
            ))
            .into_any_element(),
    )
}

/// The points of the content, with `code` set apart.
pub(crate) fn bullets(note: &CompanionNote, lit: Option<(&Changed, f32)>) -> Option<AnyElement> {
    let lines = content_lines(note.content_markdown.as_deref()?);
    if lines.is_empty() {
        return None;
    }
    let rows = lines.into_iter().enumerate().map(|(at, line)| {
        let strength = lit.and_then(|(c, s)| c.lines.contains(&at).then_some(s));
        div()
            .flex()
            .gap(px(8.0))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(theme::text_muted())
                    .child("•"),
            )
            .child(marked(div().min_w_0().flex_1(), strength).child(CodedText::quoted(&line)))
    });
    Some(
        div()
            .debug_selector(|| "note-content".into())
            .pl(px(6.0))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .text_size(px(13.6))
            .line_height(px(22.0))
            .children(rows)
            .into_any_element(),
    )
}

/// What the host accepted the latest structuring with a reservation about.
fn notices(model: &AppModel, note: &str) -> Vec<AnyElement> {
    model
        .notes
        .history
        .iter()
        .rev()
        .find(|turn| {
            turn.note_id == note
                && turn.kind == NoteTurnKind::Structure
                && turn.status == "completed"
        })
        .map(|turn| {
            turn.notices
                .iter()
                .map(|notice| {
                    crate::widgets::inline_banner(
                        notice.clone(),
                        crate::widgets::BannerKind::Warning,
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// "Your words": folded once organized, and always open while they are all there is.
pub(crate) fn raw_words_section(
    model: &AppModel,
    note: &CompanionNote,
    forced: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let open = forced || model.notes.raw_open;
    let removed = match note.raw_redactions as usize {
        0 => String::new(),
        n => format!(" · {}", count(n, "secret removed", "secrets removed")),
    };
    let head = div()
        .id("note-raw-toggle")
        .debug_selector(|| "note-raw-toggle".into())
        .flex()
        .items_center()
        .gap(px(6.0))
        .py(px(2.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .tab_index(0)
        .cursor_pointer()
        .hover(|style| style.text_color(theme::text()))
        .focus_visible(|style| style.text_color(theme::text()).underline())
        .on_click(cx.listener(|model, _, _, cx| model.notes_action(NotesAction::ToggleRaw, cx)))
        .child(icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            px(12.0),
            theme::text_subtle(),
        ))
        .child(format!("Your words{removed}"));
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(head)
        .when(open, |section| {
            section.child(
                div()
                    .debug_selector(|| "note-raw".into())
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .card_corners()
                    .border_1()
                    .border_color(theme::border())
                    .frame()
                    .bg(theme::surface_raised())
                    .text_color(theme::text_muted())
                    .child(selectable(
                        format!("note-raw:{}", note.id),
                        super::readable(&note.raw_input),
                        13.0,
                    )),
            )
        })
        .into_any_element()
}

fn actions(model: &AppModel, note: &CompanionNote, cx: &mut Context<AppModel>) -> AnyElement {
    let (pin, archive, feature, delete) = (
        note.id.clone(),
        note.id.clone(),
        note.id.clone(),
        note.id.clone(),
    );
    let busy = model.notes.running_turn(&note.id).is_some();
    div()
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .pt(px(2.0))
        .child(button(
            "note-pin",
            Some(Icon::Pin),
            if note.pinned { "Unpin" } else { "Pin" },
            ButtonVariant::Secondary,
            true,
            cx,
            move |model, _, cx| model.notes_action(NotesAction::Pin(pin.clone()), cx),
        ))
        .child(button(
            "note-archive",
            Some(Icon::Archive),
            if note.archived {
                "Unarchive"
            } else {
                "Archive"
            },
            ButtonVariant::Secondary,
            true,
            cx,
            move |model, _, cx| model.notes_action(NotesAction::Archive(archive.clone()), cx),
        ))
        .when(super::wall::can_start_feature(model, &note.id), |row| {
            row.child(button(
                "note-start-feature",
                Some(Icon::Hammer),
                "Start a feature",
                ButtonVariant::Secondary,
                true,
                cx,
                move |model, _, cx| {
                    model.notes_action(NotesAction::StartFeature(feature.clone()), cx);
                },
            ))
        })
        .child(button(
            "note-delete",
            Some(Icon::Trash),
            "Delete…",
            ButtonVariant::Secondary,
            !busy,
            cx,
            move |model, _, cx| model.notes_action(NotesAction::ArmDelete(delete.clone()), cx),
        ))
        .into_any_element()
}

/// The confirmation of a delete (`UF7`): the safe choice first under the keyboard.
pub(crate) fn confirm_delete(yes: NotesAction, cx: &mut Context<AppModel>) -> AnyElement {
    div()
        .debug_selector(|| "note-confirm-delete".into())
        .flex()
        .flex_col()
        .gap(px(8.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(8.0))
        .card_corners()
        .bg(theme::danger_soft())
        .text_size(px(12.5))
        .child(
            "Deleting removes the note and your words for good. Archiving only takes it off the \
             wall.",
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(button(
                    "note-delete-no",
                    None,
                    "Not now",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    |model, _, cx| model.notes_action(NotesAction::DisarmDelete, cx),
                ))
                .child(button(
                    "note-delete-yes",
                    None,
                    "Delete for good",
                    ButtonVariant::Danger,
                    true,
                    cx,
                    move |model, _, cx| model.notes_action(yes.clone(), cx),
                )),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ the conversation

/// The two adjustments offered before the first one.
pub(crate) fn suggestions(note: &CompanionNote) -> [&'static str; 2] {
    use ikore_core::companion_notes::NoteTag;
    let other = if note.tags.contains(&NoteTag::Bug) {
        "Also tag it as Performance"
    } else {
        "Also tag it as Bug"
    };
    ["Make the note shorter", other]
}

/// The conversation reads a little smaller than the summary of the note.
const TALK: f32 = 13.0;

fn scribe_name() -> Div {
    div()
        .flex_shrink_0()
        .text_size(px(12.0))
        .font_weight(theme::strong())
        .text_color(theme::words(theme::purple()))
        .child("Notes Scribe")
}

/// One exchange: what the developer asked and what the Scribe answered, or why it did not.
fn exchange(
    model: &AppModel,
    note: &CompanionNote,
    turn: &NoteTurn,
    last: bool,
    cx: &mut Context<AppModel>,
) -> Div {
    let mut block = div().flex().flex_col().gap(px(8.0));
    if let Some(message) = &turn.user_message {
        block = block.child(
            div().flex().justify_end().child(
                div()
                    .max_w(gpui::relative(0.8))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(10.0))
                    .card_corners()
                    .rounded_br(px(3.0))
                    .border_1()
                    .border_color(theme::mix(theme::accent(), theme::border(), 0.3))
                    .frame()
                    .bg(theme::accent_soft())
                    .child(selectable(
                        format!("note-you:{}", turn.id),
                        message.clone(),
                        TALK,
                    )),
            ),
        );
    }
    if turn.status == "running" {
        return block.child(working_line(
            "note-rewriting",
            "The Notes Scribe is rewriting the note…",
            Some(turn.id.clone()),
            cx,
        ));
    }
    if let Some(reply) = &turn.assistant_message {
        let can_undo = last
            && !turn.undone
            && turn.previous.is_some()
            && turn.note_revision + 1 == note.revision;
        let time = chrono::DateTime::parse_from_rfc3339(&turn.created_at)
            .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();
        block = block.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .text_size(px(TALK))
                .child(scribe_name())
                .child(selectable(
                    format!("note-scribe:{}", turn.id),
                    reply.clone(),
                    TALK,
                ))
                .when(can_undo, |line| {
                    line.child(button(
                        "note-undo",
                        Some(Icon::Undo),
                        "Undo",
                        ButtonVariant::Secondary,
                        !model.notes.busy,
                        cx,
                        |model, _, cx| model.notes_action(NotesAction::Undo, cx),
                    ))
                })
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(time),
                ),
        );
    }
    for notice in &turn.notices {
        block = block.child(crate::widgets::inline_banner(
            notice.clone(),
            crate::widgets::BannerKind::Warning,
        ));
    }
    if let Some(failure) = &turn.failure {
        let explanation = explain_note_failure(failure);
        let cancelled = failure.kind == TurnFailureKind::Cancelled;
        block = block.child(
            div()
                .debug_selector(|| "note-turn-failed".into())
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .card_corners()
                .bg(if cancelled {
                    theme::surface_raised()
                } else {
                    theme::danger_soft()
                })
                .flex()
                .flex_col()
                .gap(px(2.0))
                .text_size(px(12.5))
                .child(
                    div()
                        .font_weight(theme::strong())
                        .child(explanation.summary),
                )
                .when(!cancelled, |card| {
                    card.child(
                        div()
                            .text_color(theme::text_muted())
                            .child(format!("{} {}", explanation.cause, explanation.remedy)),
                    )
                }),
        );
    }
    if turn.undone {
        block = block.child(
            div()
                .debug_selector(|| "note-undone".into())
                .flex()
                .gap(px(8.0))
                .text_size(px(TALK))
                .child(scribe_name())
                .child("Back to the previous version."),
        );
    }
    block
}

fn conversation(model: &AppModel, note: &CompanionNote, cx: &mut Context<AppModel>) -> AnyElement {
    let turns: Vec<&NoteTurn> = model
        .notes
        .history
        .iter()
        .filter(|turn| turn.note_id == note.id && turn.kind == NoteTurnKind::Refine)
        .collect();
    // Undo sits on the last adjustment that answered; a failed one after it changes nothing.
    let last = turns.iter().rposition(|turn| turn.status == "completed");
    let exchanges: Vec<Div> = turns
        .iter()
        .enumerate()
        .map(|(at, turn)| exchange(model, note, turn, Some(at) == last, cx))
        .collect();
    let running = model.notes.running_turn(&note.id).is_some();
    let written = !model.notes.refine.read(cx).value().trim().is_empty();
    let ready = written && !running && !model.notes.busy;
    let send = div()
        .id("notes-refine-send")
        .debug_selector(|| "notes-refine-send".into())
        .flex_shrink_0()
        .size(px(36.0))
        .rounded(px(9.0))
        .control_corners()
        .bg(theme::accent())
        .flex()
        .items_center()
        .justify_center()
        .tab_index(0)
        .border_2()
        .border_color(gpui::transparent_black())
        .focus_visible(|style| style.border_color(theme::text()))
        .tooltip(crate::widgets::text_tooltip("Send"))
        .when(ready, |button| {
            button
                .cursor_pointer()
                .hover(|style| style.bg(theme::accent_hover()))
        })
        .on_click(cx.listener(|model, _, _, cx| {
            model.notes_action(NotesAction::SendRefine, cx);
        }))
        .child(icon(Icon::Send, px(16.0), theme::on_accent()));
    let mut section = div()
        .debug_selector(|| "note-conversation".into())
        .mt(px(4.0))
        .pt(px(12.0))
        .divider(Side::Top)
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child(icon(Icon::MessageSquare, px(14.0), theme::text_muted()))
                .child("Talk with the Notes Scribe")
                .child(info_tip(
                    "notes-conversation",
                    "It changes only this note, in your language, without reading the repository \
                     or your other notes. What an answer changed stays lit for a few seconds, and \
                     Undo goes back to the version before.",
                )),
        )
        .children(exchanges)
        .child(
            div()
                .debug_selector(|| "notes-refine".into())
                .pt(px(2.0))
                .flex()
                .items_end()
                .gap(px(8.0))
                .child(div().flex_1().min_w_0().child(model.notes.refine.clone()))
                .child(send),
        );
    if turns.is_empty() {
        section = section.child(
            div()
                .debug_selector(|| "note-suggestions".into())
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(
                    suggestions(note)
                        .into_iter()
                        .enumerate()
                        .map(|(at, words)| {
                            div()
                                .id(SharedString::from(format!("note-suggestion:{at}")))
                                .debug_selector(move || format!("note-suggestion:{at}"))
                                .h(px(26.0))
                                .px(px(10.0))
                                .rounded(px(13.0))
                                .control_corners()
                                .border_1()
                                .border_dashed()
                                .border_color(theme::border_strong())
                                .flex()
                                .items_center()
                                .text_size(px(12.0))
                                .text_color(theme::text_muted())
                                .tab_index(0)
                                .cursor_pointer()
                                .hover(|style| {
                                    style.text_color(theme::text()).bg(theme::surface_hover())
                                })
                                .focus_visible(|style| style.border_color(theme::accent()))
                                .control_space(10.0, 0.0, theme::accent())
                                .on_click(cx.listener(move |model, _, _, cx| {
                                    model.notes_action(NotesAction::Suggest(words.into()), cx);
                                }))
                                .child(words)
                        }),
                ),
        );
    }
    section
        .child(
            div()
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(
                    "The Notes Scribe is the Notes pipeline: one agent, no checkpoint, in \
                     silence.",
                ),
        )
        .into_any_element()
}
