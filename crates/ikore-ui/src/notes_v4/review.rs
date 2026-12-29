//! "Review new" (`R121`): a layer over the wall that goes through the new notes one at a time.
//! What is kept or pinned leaves upwards, what is archived goes down, and the next one comes in
//! from the right. The notes that arrive meanwhile wait for the next review.

use std::time::Instant;

use gpui::{AnyElement, Context, Div, div, prelude::*, px};
use ikore_core::companion_notes::{CompanionNote, NoteStatus};

use super::page::{bullets, confirm_delete, meta, raw_words_section, summary_block};
use super::{CARD_COMES, CARD_LEAVES, NotesAction, REVIEW_OPENS, Review, Tally, Verdict, count};
use crate::app_model::AppModel;
use crate::appearance::geometry::Surface;
use crate::forge_v4::view::button;
use crate::icons::Icon;
use crate::motion;
use crate::theme;
use crate::widgets::{ButtonVariant, StateMark, icon, info_tip, state_mark};

const REVIEW_WIDTH: f32 = 660.0;
/// Up to this many notes, one dot each; more, a bar.
const DOTS: usize = 24;

pub(crate) fn review(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let review = model.notes.review.as_ref()?;
    let at = Instant::now();
    let part = if motion::reduced_motion() {
        1.0
    } else {
        let passed = at.saturating_duration_since(review.opened);
        motion::ease_page((passed.as_secs_f32() / REVIEW_OPENS.as_secs_f32()).min(1.0))
    };
    let body = match review.current().and_then(|id| model.notes.note(id)) {
        Some(note) => vec![head(review, cx), card(model, review, note, at, cx)],
        None => vec![done(review, cx)],
    };
    Some(
        div()
            .id("notes-review-layer")
            .debug_selector(|| "notes-review-layer".into())
            .absolute()
            .inset_0()
            .top(px(10.0 * (1.0 - part)))
            .opacity(part)
            .bg(theme::bg())
            .occlude()
            .overflow_y_scroll()
            .track_scroll(&model.notes.review_scroll)
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(REVIEW_WIDTH))
                    .flex_shrink_0()
                    .px(px(24.0))
                    .pt(px(18.0))
                    .pb(px(30.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .children(body),
            )
            .into_any_element(),
    )
}

fn head(review: &Review, cx: &mut Context<AppModel>) -> AnyElement {
    let total = review.ids.len();
    let at = review.at.min(total.saturating_sub(1));
    let progress = if total <= DOTS {
        div().flex().gap(px(5.0)).children((0..total).map(|n| {
            let dot = div().size(px(8.0)).rounded_full();
            if n < at {
                dot.bg(theme::accent())
            } else if n == at {
                dot.bg(theme::text())
            } else {
                dot.unfilled(theme::border_strong(), theme::border_strong())
            }
        }))
    } else {
        div()
            .w(px(120.0))
            .h(px(4.0))
            .rounded_full()
            .track(theme::border_strong())
            .child(
                div()
                    .h_full()
                    .rounded_full()
                    .bg(theme::accent())
                    .w(px(120.0 * at as f32 / total as f32)),
            )
    };
    div()
        .debug_selector(|| "notes-review-head".into())
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .child(button(
            "notes-review-leave",
            Some(Icon::ChevronLeft),
            "Leave",
            ButtonVariant::Secondary,
            true,
            cx,
            |model, _, cx| model.notes_action(NotesAction::LeaveReview, cx),
        ))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(theme::strong())
                .text_color(theme::text())
                .child("Review new"),
        )
        .child(
            div()
                .debug_selector(move || format!("notes-review-at:{}-of-{total}", at + 1))
                .child(format!("{} of {total}", at + 1)),
        )
        .child(info_tip(
            "notes-review-head",
            "One note at a time, in the order of the wall. Leaving keeps what you decided, and \
             the others stay new.",
        ))
        .child(div().flex_1())
        .child(progress)
        .into_any_element()
}

/// Where the card is: coming in from the right, or leaving as it was decided.
fn moved(review: &Review, at: Instant) -> (f32, f32, f32) {
    if motion::reduced_motion() {
        return (1.0, 0.0, 0.0);
    }
    if let Some((verdict, since)) = review.leaving {
        let passed = at.saturating_duration_since(since);
        let t = (passed.as_secs_f32() / CARD_LEAVES.as_secs_f32()).min(1.0);
        let t = t * t;
        let down = match verdict {
            Verdict::Keep | Verdict::Pin | Verdict::Feature => -18.0,
            Verdict::Archive => 22.0,
            Verdict::Delete => 0.0,
        };
        return (1.0 - t, 0.0, down * t);
    }
    if review.at == 0 {
        return (1.0, 0.0, 0.0);
    }
    let passed = at.saturating_duration_since(review.entered);
    let t = motion::ease_page((passed.as_secs_f32() / CARD_COMES.as_secs_f32()).min(1.0));
    (t, 24.0 * (1.0 - t), 0.0)
}

fn card(
    model: &AppModel,
    review: &Review,
    note: &CompanionNote,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (opacity, left, top) = moved(review, at);
    let ready = note.status == NoteStatus::Ready;
    let title = if ready {
        super::title_of(note)
    } else {
        super::card::raw_words(note)
    };
    let mut blocks = vec![
        meta(model, note, false),
        div()
            .debug_selector(|| "notes-review-title".into())
            .text_size(px(18.0))
            .line_height(px(24.0))
            .font_weight(theme::strong())
            .when(!ready, |title| {
                title.italic().text_color(theme::text_muted())
            })
            .child(title)
            .into_any_element(),
    ];
    match note.status {
        NoteStatus::Ready => {
            blocks.extend(summary_block(note, None, theme::surface_raised()));
            blocks.extend(bullets(note, None));
        }
        NoteStatus::Failed => {
            let retry = note.id.clone();
            blocks.push(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(9.0))
                    .card_corners()
                    .bg(theme::danger_soft())
                    .text_size(px(12.8))
                    .child("The Notes Scribe could not organize this note. Your text is kept.")
                    .child(button(
                        "notes-review-retry",
                        Some(Icon::RotateCw),
                        "Organize again",
                        ButtonVariant::Secondary,
                        !model.notes.busy,
                        cx,
                        move |model, _, cx| {
                            model.notes_action(NotesAction::Retry(retry.clone()), cx);
                        },
                    ))
                    .into_any_element(),
            );
        }
        NoteStatus::Structuring => blocks.push(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .text_color(theme::running())
                .child(state_mark(
                    "notes-review-working",
                    StateMark::Running,
                    px(13.0),
                ))
                .child("Notes Scribe organizing…")
                .into_any_element(),
        ),
    }
    blocks.push(raw_words_section(model, note, !ready, cx));
    blocks.push(if review.confirming {
        confirm_delete(NotesAction::Decide(Verdict::Delete), cx)
    } else {
        choices(model, note, cx)
    });
    div()
        .debug_selector(|| "notes-review-card".into())
        .relative()
        .left(px(left))
        .top(px(top))
        .opacity(opacity)
        .rounded(px(14.0))
        .card_corners()
        .border_1()
        .border_color(theme::border_strong())
        .frame()
        .bg(theme::surface())
        .shadow(theme::card_shadow())
        .px(px(20.0))
        .py(px(18.0))
        .flex()
        .flex_col()
        .gap(px(10.0))
        .children(blocks)
        .into_any_element()
}

fn choices(model: &AppModel, note: &CompanionNote, cx: &mut Context<AppModel>) -> AnyElement {
    let choice = |id: &'static str,
                  glyph: Icon,
                  words: &'static str,
                  variant: ButtonVariant,
                  verdict: Verdict,
                  cx: &mut Context<AppModel>| {
        button(
            id,
            Some(glyph),
            words,
            variant,
            true,
            cx,
            move |model, _, cx| model.notes_action(NotesAction::Decide(verdict), cx),
        )
    };
    let busy = model.notes.running_turn(&note.id).is_some();
    let mut row = div()
        .debug_selector(|| "notes-review-choices".into())
        .mt(px(6.0))
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .child(choice(
            "notes-review-keep",
            Icon::Check,
            "Keep",
            ButtonVariant::Primary,
            Verdict::Keep,
            cx,
        ))
        .child(choice(
            "notes-review-pin",
            Icon::Pin,
            "Pin",
            ButtonVariant::Secondary,
            Verdict::Pin,
            cx,
        ))
        .child(choice(
            "notes-review-archive",
            Icon::Archive,
            "Archive",
            ButtonVariant::Secondary,
            Verdict::Archive,
            cx,
        ));
    if super::wall::can_start_feature(model, &note.id) {
        row = row.child(choice(
            "notes-review-feature",
            Icon::Hammer,
            "Start a feature",
            ButtonVariant::Secondary,
            Verdict::Feature,
            cx,
        ));
    }
    row.child(button(
        "notes-review-delete",
        Some(Icon::Trash),
        "Delete…",
        ButtonVariant::Secondary,
        !busy,
        cx,
        |model, _, cx| model.notes_action(NotesAction::Decide(Verdict::Delete), cx),
    ))
    .into_any_element()
}

fn summary_words(tally: &Tally) -> String {
    let parts: Vec<String> = [
        (tally.kept, "kept", "kept"),
        (tally.pinned, "pinned", "pinned"),
        (tally.archived, "archived", "archived"),
        (tally.features, "became a feature", "became features"),
        (tally.deleted, "deleted", "deleted"),
    ]
    .into_iter()
    .filter(|(n, ..)| *n > 0)
    .map(|(n, one, many)| count(n, one, many))
    .collect();
    if parts.is_empty() {
        "nothing changed".into()
    } else {
        parts.join(" · ")
    }
}

fn done(review: &Review, cx: &mut Context<AppModel>) -> AnyElement {
    let total = review.ids.len();
    let mut block: Div = div()
        .debug_selector(|| "notes-review-done".into())
        .pt(px(72.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .text_size(px(13.0))
        .text_color(theme::text_muted())
        .child(icon(Icon::Check, px(30.0), theme::success()))
        .child(
            div()
                .pt(px(6.0))
                .text_size(px(15.0))
                .font_weight(theme::strong())
                .text_color(theme::text())
                .child(format!(
                    "Done: {}",
                    count(total, "note reviewed", "notes reviewed")
                )),
        )
        .child(summary_words(&review.tally));
    block = block.child(div().pt(px(12.0)).child(button(
        "notes-review-back",
        None,
        "Back to the wall",
        ButtonVariant::Primary,
        true,
        cx,
        |model, _, cx| model.notes_action(NotesAction::LeaveReview, cx),
    )));
    block.into_any_element()
}
