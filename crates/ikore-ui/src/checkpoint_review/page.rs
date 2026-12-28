//! The page of a review: what the change is on the left, the diff on the right, the answers
//! below. See [`super`] for what it does.

use std::sync::Arc;

use gpui::{
    AnimationExt, AnyElement, Context, Div, KeyDownEvent, Rgba, SharedString, Window, div, list,
    prelude::*, px,
};
use ikore_contracts::component_tree::{ComponentTreeV1, ComponentV1};
use ikore_core::mediated_writes::Author;
use ikore_core::persistence_service::{CheckpointDecision, CheckpointNoteView};

use super::lines::{Body, FileDiff, Line, Row, Side, author_detail, author_name};
use super::{CheckpointReview, ReviewAsk, earlier_notes, has_diff};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side as Join, Surface};
use crate::component_tree::{TreeAction, TreeStyle, path_text, render_tree};
use crate::icons::Icon;
use crate::needs_you::words;
use crate::theme;
use crate::time::elapsed_since;
use crate::widgets::{ButtonVariant, icon, info_tip, small_btn, small_icon_button, text_tooltip};

const SIDE_WIDTH: f32 = 316.0;
const SIDE_PAD: f32 = 16.0;
const NAME_WIDTH: f32 = 74.0;
const NUMBER_WIDTH: f32 = 46.0;
const SIGN_WIDTH: f32 = 18.0;
const LINE_HEIGHT: f32 = 19.0;

/// How long the page takes to come up.
pub(super) const ARRIVES: std::time::Duration = std::time::Duration::from_millis(200);

fn author_role(id: &str, name: &str) -> ikore_core::llm::AgentRole {
    use crate::pipelines_v4::blocks::role_of;
    let by_id = role_of(id);
    // An agent whose id says nothing of its role may say it in its name.
    if by_id == role_of("") {
        role_of(name)
    } else {
        by_id
    }
}

pub(crate) fn author_color(author: &Author) -> Rgba {
    match author {
        Author::Before => theme::border_strong(),
        Author::Developer => theme::needs(),
        Author::Agent { id, name, .. } => theme::agent_color(author_role(id, name)),
    }
}

fn author_words(who: &Author) -> Rgba {
    if crate::appearance::profiles::active().is_v4() {
        return theme::mix(author_color(who), theme::text_muted(), 0.6);
    }
    match who {
        Author::Before => theme::text_muted(),
        Author::Developer => theme::words(theme::needs()),
        Author::Agent { id, name, .. } => theme::agent_words(author_role(id, name)),
    }
}

pub(crate) fn page(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    model.settle_review_focus(window, cx);
    let visiting = {
        let review = model.checkpoint_review.as_ref()?;
        model.open_project_id(cx).as_deref() != Some(review.item.project_id.as_str())
    };
    let model = &*model;
    let review = model.checkpoint_review.as_ref()?;
    let body = div()
        .flex_1()
        .min_h_0()
        .flex()
        .child(side(model, review, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .divider(Join::Left)
                .child(main_part(review, cx)),
        );
    let page = div()
        .id("checkpoint-review")
        .debug_selector(|| "checkpoint-review".into())
        .key_context("CheckpointReview")
        .track_focus(&review.focus)
        .absolute()
        .inset_0()
        .occlude()
        .rounded_lg()
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface())
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_key_down(cx.listener(on_key))
        .child(top_line(model, review, visiting, cx))
        .child(body)
        .child(answer_bar(review, cx));
    if crate::motion::reduced_motion() {
        return Some(page.into_any_element());
    }
    Some(
        page.with_animation(
            "checkpoint-review-arrives",
            gpui::Animation::new(ARRIVES).with_easing(crate::motion::ease_out_cubic),
            |page, part| page.opacity(part),
        )
        .into_any_element(),
    )
}

fn on_key(
    model: &mut AppModel,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    let stroke = &event.keystroke;
    let modifiers = stroke.modifiers;
    let key = stroke.key.as_str();
    if modifiers.control || modifiers.alt || modifiers.platform {
        return;
    }
    if key == "escape" {
        model.review_escape(window, cx);
        cx.stop_propagation();
        return;
    }
    let Some(review) = &model.checkpoint_review else {
        return;
    };
    if key == "enter" && review.safe_focus.is_focused(window) {
        model.review_escape(window, cx);
        cx.stop_propagation();
        return;
    }
    // A field keeps its keys, and so does a focused button.
    if !review.focus.is_focused(window) {
        return;
    }
    match key {
        "down" | "j" => model.step_review_line(true, modifiers.shift, cx),
        "up" | "k" => model.step_review_line(false, modifiers.shift, cx),
        "right" => model.step_review_file(true, cx),
        "left" => model.step_review_file(false, cx),
        "n" | "enter" => model.note_on_line(cx),
        _ => return,
    }
    cx.stop_propagation();
}

fn top_line(
    model: &AppModel,
    review: &CheckpointReview,
    visiting: bool,
    cx: &mut Context<AppModel>,
) -> Div {
    let item = &review.item;
    let separator = || icon(Icon::ChevronRight, px(11.0), theme::text_subtle());
    let quiet = |text: String| {
        div()
            .min_w_0()
            .truncate()
            .text_color(theme::text_muted())
            .child(text)
    };
    let back = match model.open_project_name(cx) {
        Some(name) if visiting => format!("Back to {name}"),
        _ => "Back".into(),
    };
    div()
        .flex_shrink_0()
        .h(px(44.0))
        .pl(px(10.0))
        .pr(px(8.0))
        .divider(Join::Bottom)
        .flex()
        .items_center()
        .gap(px(7.0))
        .text_size(px(13.0))
        .child(
            div()
                .id("review-back")
                .debug_selector(|| "review-back".into())
                .tab_index(0)
                .flex_shrink_0()
                .h(px(26.0))
                .pl(px(6.0))
                .pr(px(10.0))
                .rounded_full()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface_raised())
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .cursor_pointer()
                .hover(|back| back.bg(theme::surface_hover()).text_color(theme::text()))
                .focus_visible(|back| back.border_color(theme::accent()))
                .control_insets(6.0, 10.0, 0.0, theme::accent())
                .flex()
                .items_center()
                .gap(px(4.0))
                .on_click(cx.listener(|model, _, window, cx| {
                    model.close_checkpoint_review(window, cx);
                }))
                .child(icon(Icon::ChevronLeft, px(13.0), theme::text_muted()))
                .child(back),
        )
        .child(div().w(px(3.0)))
        .child(icon(
            Icon::Repo,
            px(13.0),
            if visiting {
                theme::needs()
            } else {
                theme::text_subtle()
            },
        ))
        .child(
            div()
                .debug_selector(move || {
                    if visiting {
                        "review-visiting".into()
                    } else {
                        "review-project".into()
                    }
                })
                .flex_shrink_0()
                .max_w(px(180.0))
                .truncate()
                .text_color(if visiting {
                    theme::words(theme::needs())
                } else {
                    theme::text_muted()
                })
                .child(item.project_name.clone()),
        )
        .children(
            item.run
                .as_ref()
                .and_then(|run| run.branch.clone())
                .into_iter()
                .flat_map(|branch| {
                    [
                        separator().into_any_element(),
                        quiet(branch).into_any_element(),
                    ]
                }),
        )
        .child(separator())
        .child(quiet(words::place(item)))
        .child(separator())
        .child(
            div()
                .flex_shrink_0()
                .font_weight(theme::strong())
                .text_color(theme::text())
                .child("Review"),
        )
        .child(div().flex_1())
        .children(item.since.as_deref().and_then(elapsed_since).map(|since| {
            div()
                .flex_shrink_0()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(format!("waits for {since}"))
        }))
        .child(small_icon_button(
            "review-companion",
            Icon::Sparkles,
            "Ask Companion",
            true,
            cx,
            |model, _, cx| {
                if let Some(id) = model
                    .checkpoint_review
                    .as_ref()
                    .map(|review| review.item.id.clone())
                {
                    model.ask_companion_about_need(&id, cx);
                }
            },
        ))
}

/// The change in words: who did it, its files, what the app counted and what the agent wrote.
fn side(model: &AppModel, review: &CheckpointReview, cx: &mut Context<AppModel>) -> AnyElement {
    let item = &review.item;
    let checkpoint = item.checkpoint();
    let host = checkpoint.map(|checkpoint| facts(&checkpoint.host_tree, has_diff(review)));
    let written = checkpoint.and_then(|checkpoint| checkpoint.agent_tree.as_ref());
    let writing = checkpoint.is_some_and(|checkpoint| {
        matches!(checkpoint.visualizer_state.as_str(), "queued" | "running")
    });
    let width = SIDE_WIDTH - 2.0 * SIDE_PAD;
    let earlier = earlier_notes(review);
    let held = words::held_text(&item.held);
    let style = |id: &'static str| TreeStyle {
        id,
        width,
        open: &model.needs_you.unfolded,
        // The host's title is the title of the page.
        skip_title: id == "review-host",
        act: Arc::new(|model, action, _, cx| match action {
            TreeAction::Fold(key) => {
                let open = &mut model.needs_you.unfolded;
                if !open.remove(&key) {
                    open.insert(key);
                }
                cx.notify();
            }
            TreeAction::OpenFile { path, line } => model.show_review_line(&path, line, cx),
            TreeAction::Choose { .. } => {}
        }),
    };
    div()
        .id("review-side")
        .debug_selector(|| "review-side".into())
        .w(px(SIDE_WIDTH))
        .flex_shrink_0()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(SIDE_PAD))
                .pt(px(16.0))
                .pb(px(12.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .debug_selector(||"review-title".into())
                        .text_size(px(15.5))
                        .line_height(px(21.0))
                        .font_weight(theme::strong())
                        .text_color(theme::text())
                        .child(words::title(item)),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .text_color(theme::text_muted())
                        .debug_selector(||"review-summary".into()).children(words::summary(item))
                        .children(held.map(|held| {
                            div().text_color(theme::text()).child(format!("It {held}."))
                        })),
                ),
        )
        .when(!review.files.is_empty(), |side| {
            side.child(files(review, cx))
        })
        .children(host.filter(|tree| !tree.root.is_empty()).map(|tree| {
            div()
                .mx(px(SIDE_PAD))
                .py(px(14.0))
                .when(!review.files.is_empty(), |part| {
                    part.divider(Join::Top)
                })
                .child(render_tree(&tree, &style("review-host"), cx))
        }))
        .children(written.map(|tree| {
            let part = div()
                .mx(px(SIDE_PAD))
                .py(px(14.0))
                .divider(Join::Top)
                .child(render_tree(tree, &style("review-agent"), cx));
            // It joins below what is already read, once, and moves nothing.
            if crate::motion::reduced_motion() {
                part.into_any_element()
            } else {
                part.with_animation(
                    SharedString::from(format!("review-written:{}", item.id)),
                    gpui::Animation::new(std::time::Duration::from_millis(240)),
                    |part, shown| part.opacity(shown),
                )
                .into_any_element()
            }
        }))
        .when(writing && written.is_none(), |side| {
            side.child(
                div()
                    .debug_selector(|| "review-writing".into())
                    .mx(px(SIDE_PAD))
                    .py(px(12.0))
                    .divider(Join::Top)
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child(crate::animated_icon::status_glyph(
                        "review-writing-glyph",
                        crate::animated_icon::StatusGlyph::Loading,
                        px(13.0),
                        theme::purple(),
                    ))
                    .child("A presentation is on its way. You can answer now."),
            )
        })
        .when(!earlier.is_empty(), |side| {
            side.child(
                div()
                    .debug_selector(|| "review-earlier-notes".into())
                    .mx(px(SIDE_PAD))
                    .py(px(14.0))
                    .divider(Join::Top)
                    .flex()
                    .flex_col()
                    .gap(px(9.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(px(12.0))
                            .text_color(theme::text_subtle())
                            .child("Earlier notes")
                            .child(info_tip(
                                "review-earlier",
                                "Notes the agent already got. The lines they were about changed since.",
                            )),
                    )
                    .children(earlier.into_iter().map(|note| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(
                                div()
                                    .truncate()
                                    .font_family(theme::code_font())
                                    .text_size(px(11.5))
                                    .text_color(theme::text_muted())
                                    .child(note_place(note)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .line_height(px(18.0))
                                    .text_color(theme::text())
                                    .child(note.comment.clone()),
                            )
                    })),
            )
        })
        .into_any_element()
}

fn note_place(note: &CheckpointNoteView) -> String {
    let name = note.path.rsplit('/').next().unwrap_or(&note.path);
    if note.line_start == note.line_end {
        format!("{name}:{}", note.line_start)
    } else {
        format!("{name}:{}–{}", note.line_start, note.line_end)
    }
}

/// The host's tree without what the page already says by itself: the files, with their counts,
/// and the rounds.
fn facts(tree: &ComponentTreeV1, listed: bool) -> ComponentTreeV1 {
    fn keep(nodes: &[ComponentV1], listed: bool) -> Vec<ComponentV1> {
        nodes
            .iter()
            .filter_map(|node| match node {
                ComponentV1::FileList { .. } if listed => None,
                // The summary under the title says how many rounds it took.
                ComponentV1::Metric { label, .. } if label == "Return rounds" => None,
                ComponentV1::CheckpointCard {
                    title,
                    summary,
                    tone,
                    children,
                } => {
                    let children = keep(children, listed);
                    (!children.is_empty() || summary.is_some()).then(|| {
                        ComponentV1::CheckpointCard {
                            title: title.clone(),
                            summary: summary.clone(),
                            tone: *tone,
                            children,
                        }
                    })
                }
                other => Some(other.clone()),
            })
            .collect()
    }
    ComponentTreeV1 {
        root: keep(&tree.root, listed),
        ..tree.clone()
    }
}

fn files(review: &CheckpointReview, cx: &mut Context<AppModel>) -> Div {
    div()
        .pb(px(10.0))
        .px(px(8.0))
        .flex()
        .flex_col()
        .children(review.files.iter().enumerate().map(|(index, file)| {
            let selector = format!("review-file:{index}");
            let selected = index == review.selected;
            let notes = review.notes_in(&file.path);
            let count = |text: String, color| {
                div()
                    .flex_shrink_0()
                    .font_family(theme::code_font())
                    .text_size(px(11.0))
                    .text_color(theme::words(color))
                    .child(text)
            };
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .relative()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(7.0))
                .row_corners()
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|row| {
                    if crate::appearance::profiles::active().is_v4() {
                        row.bg(theme::surface_hover())
                    } else {
                        row.border_2().border_color(theme::accent()).px(px(6.0))
                    }
                })
                .when(selected, |row| {
                    row.bg(if crate::appearance::profiles::active().is_v4() {
                        theme::surface_hover()
                    } else {
                        theme::accent_soft()
                    })
                })
                .hover(|row| row.bg(theme::surface_hover()))
                .tooltip(text_tooltip(file.path.clone()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.select_review_file(index, cx);
                }))
                .flex()
                .items_center()
                .gap(px(7.0))
                .when(selected, |row| {
                    row.child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(7.0))
                            .bottom(px(7.0))
                            .w(px(2.5))
                            .rounded_full()
                            .bg(theme::accent()),
                    )
                })
                .child(path_text(&file.path))
                .when(notes > 0, |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .min_w(px(16.0))
                            .h(px(16.0))
                            .px(px(4.0))
                            .rounded_full()
                            .bg(theme::needs_soft())
                            .text_color(theme::words(theme::needs()))
                            .text_size(px(10.5))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(notes.to_string()),
                    )
                })
                .map(|row| match &file.body {
                    Body::Guarded(None) => row.child(count("large".into(), theme::text_subtle())),
                    _ => row
                        .when(file.added > 0, |row| {
                            row.child(count(format!("+{}", file.added), theme::success()))
                        })
                        .when(file.removed > 0, |row| {
                            row.child(count(format!("−{}", file.removed), theme::danger()))
                        }),
                })
        }))
}

fn main_part(review: &CheckpointReview, cx: &mut Context<AppModel>) -> AnyElement {
    if let Some(result) = &review.result {
        return div()
            .debug_selector(|| "review-result".into())
            .flex_1()
            .min_h_0()
            .p(px(16.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child("What you leave here goes on in place of the agent's result, marked as yours. The files stay as they are."),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(result.clone()),
            )
            .into_any_element();
    }
    if let Some(error) = &review.load_error {
        return message(
            Icon::TriangleAlert,
            theme::danger(),
            "The change could not be read",
            error.clone(),
        )
        .child(small_btn(
            "review-retry",
            "Try again",
            ButtonVariant::Secondary,
            true,
            cx,
            |model, _, cx| model.retry_checkpoint_review(cx),
        ))
        .into_any_element();
    }
    if review.loading
        || review.opening && matches!(review.file(), Some(file) if file.lines().is_empty())
    {
        return div()
            .debug_selector(|| "review-loading".into())
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child(crate::animated_icon::status_glyph(
                "review-loading-glyph",
                crate::animated_icon::StatusGlyph::Loading,
                px(15.0),
                theme::running(),
            ))
            .child("Reading the change…")
            .into_any_element();
    }
    let Some(file) = review.file() else {
        return result_text(review);
    };
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(file_header(file))
        .child(match &file.body {
            Body::Guarded(lines) => guard(file, *lines, cx),
            Body::Ready(_) if review.rows.is_empty() => message(
                Icon::FileText,
                theme::text_subtle(),
                "No line changed",
                "Only what surrounds the lines did, such as their endings.".into(),
            )
            .into_any_element(),
            Body::Ready(_) => list(
                review.list.clone(),
                cx.processor(|model: &mut AppModel, index: usize, _, cx| row(model, index, cx)),
            )
            .flex_1()
            .min_h_0()
            .pb(px(12.0))
            .into_any_element(),
        })
        .into_any_element()
}

fn message(mark: Icon, color: Rgba, title: &'static str, detail: SharedString) -> Div {
    div()
        .flex_1()
        .px(px(40.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(icon(mark, px(20.0), color))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(theme::strong())
                .text_color(theme::text())
                .child(title),
        )
        .child(
            div()
                .max_w(px(420.0))
                .text_center()
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(theme::text_muted())
                .child(detail),
        )
}

/// A file too large to open by itself keeps the page quick (`OV11`).
fn guard(file: &FileDiff, lines: Option<usize>, cx: &mut Context<AppModel>) -> AnyElement {
    let detail = match lines {
        Some(lines) => format!(
            "{} changed {}. It opens when you ask, so the rest of the review stays quick.",
            file.path.rsplit('/').next().unwrap_or(&file.path),
            words::count(lines, "line", "lines")
        ),
        None => format!(
            "{} is too large for a line by line comparison. It opens as one block that left and one that came.",
            file.path.rsplit('/').next().unwrap_or(&file.path)
        ),
    };
    message(
        Icon::FileText,
        theme::text_subtle(),
        "This file is large",
        detail.into(),
    )
    .debug_selector(|| "review-guard".into())
    .child(div().pt(px(4.0)).child(small_btn(
        "review-guard-open",
        "Open it",
        ButtonVariant::Secondary,
        true,
        cx,
        |model, _, cx| model.open_guarded_file(cx),
    )))
    .into_any_element()
}

/// No file changed: the result is what the agent wrote.
fn result_text(review: &CheckpointReview) -> AnyElement {
    div()
        .id("review-output")
        .debug_selector(|| "review-output".into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(28.0))
        .py(px(22.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child("No file changed. This is the result that goes on."),
        )
        .child(
            div()
                .max_w(px(720.0))
                .text_size(px(13.5))
                .line_height(px(21.0))
                .text_color(theme::text())
                .child(if review.output.trim().is_empty() {
                    "The agent delivered an empty result.".to_owned()
                } else {
                    review.output.clone()
                }),
        )
        .into_any_element()
}

fn file_header(file: &FileDiff) -> Div {
    let state = match (file.created, file.deleted) {
        (true, _) => Some(("new file", theme::success())),
        (_, true) => Some(("deleted", theme::danger())),
        _ => None,
    };
    let people = file
        .authors
        .iter()
        .filter(|author| **author != Author::Before);
    div()
        .flex_shrink_0()
        .h(px(38.0))
        .px(px(14.0))
        .divider(Join::Bottom)
        .flex()
        .items_center()
        .gap(px(9.0))
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(theme::code_font())
                .text_size(px(12.0))
                .text_color(theme::text())
                .child(file.path.clone()),
        )
        .children(state.map(|(text, color)| {
            div()
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(theme::words(color))
                .child(text)
        }))
        .child(div().flex_1())
        .child(
            div()
                .debug_selector(|| "review-authors".into())
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(12.0))
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .children(people.enumerate().map(|(index, author)| {
                    div()
                        .id(SharedString::from(format!("review-author:{index}")))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .tooltip(text_tooltip(author_detail(author)))
                        .child(
                            div()
                                .w(px(3.0))
                                .h(px(12.0))
                                .rounded_full()
                                .bg(author_color(author)),
                        )
                        .child(author_name(author))
                }))
                .when(file.unknown_authors, |line| {
                    line.child("The record does not say who wrote these lines")
                })
                .child(info_tip(
                    "review-authors",
                    "The strip shows who wrote each line last in this run. Every commit still goes out in your name.",
                )),
        )
}

fn row(model: &AppModel, index: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(review) = &model.checkpoint_review else {
        return div().into_any_element();
    };
    let (Some(file), Some(row)) = (review.file(), review.rows.get(index)) else {
        return div().into_any_element();
    };
    match row {
        Row::Line(line) => match &file.lines()[*line] {
            Line::Gap(count) => gap(*count),
            line => code(review, file, line, index, cx),
        },
        Row::Note(note) => review.notes.get(*note).map_or_else(
            || div().into_any_element(),
            |note| note_row(review, note, cx),
        ),
        Row::Draft => draft_row(review, cx),
    }
}

fn gap(count: usize) -> AnyElement {
    div()
        .h(px(26.0))
        .pl(px(3.0 + NAME_WIDTH + NUMBER_WIDTH + SIGN_WIDTH))
        .flex()
        .items_center()
        .text_size(px(11.5))
        .text_color(theme::text_subtle())
        .child(words::count(count, "unchanged line", "unchanged lines"))
        .into_any_element()
}

fn code(
    review: &CheckpointReview,
    file: &FileDiff,
    line: &Line,
    index: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Line::Code {
        side,
        number,
        text,
        author,
        names,
    } = line
    else {
        return div().into_any_element();
    };
    let who = file.authors.get(*author).unwrap_or(&Author::Before);
    let held = review.holds(index);
    let can_note = *side != Side::Removed && review.can_answer();
    let (sign, sign_color, ground) = match side {
        Side::Context => ("", theme::text_subtle(), None),
        Side::Added => (
            "+",
            theme::success(),
            Some(theme::mix(theme::success(), theme::surface(), 0.085)),
        ),
        Side::Removed => (
            "−",
            theme::danger(),
            Some(theme::mix(theme::danger(), theme::surface(), 0.085)),
        ),
    };
    let look = crate::appearance::profiles::active();
    let ground = if !look.is_v4() {
        match side {
            _ if held => Some(theme::accent_soft()),
            Side::Added => Some(gpui::rgb(look.palette().added)),
            Side::Removed => Some(gpui::rgb(look.palette().removed)),
            Side::Context => None,
        }
    } else if held {
        Some(theme::mix(
            theme::accent(),
            ground.unwrap_or_else(theme::surface),
            0.16,
        ))
    } else {
        ground
    };
    let group = SharedString::from(format!("review-line:{index}"));
    let selector = format!("review-line:{index}");
    let named = *names && *who != Author::Before;
    div()
        .id(group.clone())
        .debug_selector(move || selector.clone())
        .group(group.clone())
        .w_full()
        .min_h(px(LINE_HEIGHT))
        .flex()
        .font_family(theme::code_font())
        .text_size(px(12.0))
        .line_height(px(LINE_HEIGHT))
        .when_some(ground, |row, ground| row.bg(ground))
        .child(
            div()
                .id(SharedString::from(format!("review-strip:{index}")))
                .w(px(3.0 + NAME_WIDTH))
                .when(!look.is_v4(), |s| s.bg(theme::surface()))
                .flex_shrink_0()
                .flex()
                .tooltip(text_tooltip(author_detail(who)))
                .child(
                    div()
                        .w(px(3.0))
                        .flex_shrink_0()
                        .when(*who != Author::Before, |strip| strip.bg(author_color(who))),
                )
                .when(named, |cell| {
                    cell.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pl(px(8.0))
                            .truncate()
                            .font_family(theme::ui_font())
                            .text_size(px(11.5))
                            .text_color(author_words(who))
                            .child(author_name(who)),
                    )
                }),
        )
        .child(
            div()
                .id(SharedString::from(format!("review-number:{index}")))
                .debug_selector({
                    let selector = format!("review-number:{index}");
                    move || selector.clone()
                })
                .relative()
                .w(px(NUMBER_WIDTH))
                .flex_shrink_0()
                .pr(px(10.0))
                .text_right()
                .text_size(px(11.0))
                .text_color(theme::text_subtle())
                .child(number.to_string())
                .when(can_note, |cell| {
                    cell.cursor_pointer()
                        .hover(|cell| cell.text_color(theme::accent()))
                        .on_click(cx.listener(move |model, event: &gpui::ClickEvent, _, cx| {
                            model.note_on_row(index, event.modifiers().shift, cx);
                        }))
                        .child(
                            // The way to a note shows on the line the mouse is on.
                            div()
                                .absolute()
                                .left(px(2.0))
                                .top(px(2.0))
                                .size(px(15.0))
                                .rounded(px(4.0))
                                .bg(theme::accent())
                                .flex()
                                .items_center()
                                .justify_center()
                                .opacity(0.0)
                                .group_hover(group, |plus| plus.opacity(1.0))
                                .child(icon(Icon::Plus, px(11.0), theme::on_accent())),
                        )
                }),
        )
        .child(
            div()
                .w(px(SIGN_WIDTH))
                .flex_shrink_0()
                .text_color(sign_color)
                .when(held && !look.is_v4(), |s| s.font_weight(theme::strong()))
                .child(sign),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pr(px(14.0))
                .text_color(match side {
                    Side::Context => theme::text_muted(),
                    _ => theme::text(),
                })
                .child(SharedString::from(text.replace('\t', "    "))),
        )
        .into_any_element()
}

/// Where a note starts: under the code of its line.
fn under_line() -> Div {
    div()
        .w_full()
        .pl(px(3.0 + NAME_WIDTH + NUMBER_WIDTH))
        .pr(px(18.0))
        .py(px(7.0))
        .font_family(theme::ui_font())
}

fn note_row(
    review: &CheckpointReview,
    note: &CheckpointNoteView,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let group = SharedString::from(format!("review-note:{}", note.id));
    let selector = format!("review-note:{}", note.id);
    let (edit, remove) = (note.id.clone(), note.id.clone());
    let ink = if note.sent {
        theme::border_strong()
    } else {
        theme::needs()
    };
    let range = (note.line_start != note.line_end)
        .then(|| format!("lines {}–{}", note.line_start, note.line_end));
    let state = if note.sent { "sent" } else { "not sent yet" };
    under_line()
        .child(
            div()
                .debug_selector(move || selector.clone())
                .group(group.clone())
                .max_w(px(640.0))
                .pl(px(11.0))
                .border_l_2()
                .border_color(ink)
                .flex()
                .items_start()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .line_height(px(18.0))
                                .text_color(theme::text())
                                .child(note.comment.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme::text_subtle())
                                .child(match range {
                                    Some(range) => format!("{range} · {state}"),
                                    None => state.to_owned(),
                                }),
                        ),
                )
                .when(review.can_answer(), |line| {
                    line.child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .when(crate::appearance::profiles::active().is_v4(), |actions| {
                                actions
                                    .opacity(0.0)
                                    .group_hover(group.clone(), |actions| actions.opacity(1.0))
                            })
                            .child(
                                crate::widgets::small_icon_control(
                                    format!("review-note-edit:{edit}"),
                                    Icon::Pencil,
                                    if note.sent {
                                        "Change it and send it again"
                                    } else {
                                        "Change it"
                                    },
                                    true,
                                    cx,
                                    move |model, _, cx| model.edit_review_note(&edit, cx),
                                )
                                .reveal_action(group.clone()),
                            )
                            .when(!note.sent, |actions| {
                                actions.child(
                                    crate::widgets::small_icon_control(
                                        format!("review-note-remove:{remove}"),
                                        Icon::Trash,
                                        "Take it back",
                                        true,
                                        cx,
                                        move |model, _, cx| model.remove_review_note(&remove, cx),
                                    )
                                    .reveal_action(group.clone()),
                                )
                            }),
                    )
                }),
        )
        .into_any_element()
}

fn draft_row(review: &CheckpointReview, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(draft) = &review.draft else {
        return div().into_any_element();
    };
    let ready = !draft.input.read(cx).value().trim().is_empty();
    under_line()
        .child(
            div()
                .debug_selector(|| "review-note-draft".into())
                .max_w(px(640.0))
                .pl(px(11.0))
                .border_l_2()
                .border_color(theme::needs())
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(draft.input.clone())
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(small_btn(
                            "review-note-save",
                            "Keep the note",
                            ButtonVariant::Primary,
                            ready,
                            cx,
                            |model, _, cx| model.save_review_note(cx),
                        ))
                        .child(small_btn(
                            "review-note-cancel",
                            "Cancel",
                            ButtonVariant::Ghost,
                            true,
                            cx,
                            |model, window, cx| model.review_escape(window, cx),
                        )),
                ),
        )
        .into_any_element()
}

fn bar() -> Div {
    div()
        .debug_selector(|| "review-bar".into())
        .flex_shrink_0()
        .min_h(px(54.0))
        .px(px(14.0))
        .py(px(10.0))
        .divider(Join::Top)
        .bg(theme::surface())
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
}

fn answer_bar(review: &CheckpointReview, cx: &mut Context<AppModel>) -> Div {
    if let Some(closed) = &review.closed {
        return bar()
            .child(icon(Icon::Check, px(14.0), theme::success()))
            .child(
                div()
                    .debug_selector(|| "review-closed".into())
                    .flex_1()
                    .text_color(theme::text_muted())
                    .child(format!("{closed}. You can still read it.")),
            )
            .child(small_btn(
                "review-close",
                "Close",
                ButtonVariant::Secondary,
                true,
                cx,
                |model, window, cx| model.close_checkpoint_review(window, cx),
            ));
    }
    let error = |bar: Div| {
        bar.when_some(review.error.clone(), |bar, error| {
            bar.child(icon(Icon::TriangleAlert, px(14.0), theme::danger()))
                .child(
                    div()
                        .debug_selector(|| "review-error".into())
                        .max_w(px(320.0))
                        .text_color(theme::danger())
                        .child(error),
                )
        })
    };
    if let Some(asking) = review.asking {
        let notes = review.unsent();
        let (question, yes, no): (String, &str, &str) = match asking {
            ReviewAsk::Stop => (
                format!(
                    "Stop {}?{} The files stay as they are.",
                    words::place(&review.item),
                    match review.item.held.files {
                        0 => String::new(),
                        files =>
                            format!(" It lets go of {}.", words::count(files, "file", "files")),
                    }
                ),
                "Stop it",
                "Not now",
            ),
            ReviewAsk::ApproveWithNotes => (
                match notes {
                    0 => "What you wrote was never sent. Approve anyway?".to_owned(),
                    1 => "1 note was never sent. Approve anyway?".to_owned(),
                    notes => format!("{notes} notes were never sent. Approve anyway?"),
                },
                "Approve anyway",
                "Not now",
            ),
        };
        return bar()
            .child(
                div()
                    .debug_selector(|| "review-confirm".into())
                    .flex_1()
                    .text_color(theme::text())
                    .child(question),
            )
            .child(
                small_btn(
                    "review-confirm-no",
                    no,
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    |model, window, cx| model.review_escape(window, cx),
                )
                .track_focus(&review.safe_focus)
                .focus(|button| button.border_color(theme::accent())),
            )
            .child(small_btn(
                "review-confirm-yes",
                yes,
                if asking == ReviewAsk::Stop {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Primary
                },
                true,
                cx,
                move |model, _, cx| {
                    model.decide_review(
                        match asking {
                            ReviewAsk::Stop => CheckpointDecision::Stop,
                            ReviewAsk::ApproveWithNotes => CheckpointDecision::Approve,
                        },
                        cx,
                    );
                },
            ));
    }
    if let Some(result) = &review.result {
        let ready = !result.read(cx).value().trim().is_empty() && review.can_answer();
        return error(bar())
            .child(div().flex_1())
            .child(small_btn(
                "review-result-cancel",
                "Cancel",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, window, cx| model.review_escape(window, cx),
            ))
            .child(small_btn(
                "review-result-approve",
                "Approve my version",
                ButtonVariant::Primary,
                ready,
                cx,
                |model, _, cx| model.approve_edited_result(cx),
            ));
    }
    let notes = review.unsent();
    let general = review.is_writing(cx);
    let can = review.can_answer();
    // With something to send, sending it is the next step; without, approving is.
    let sends = notes > 0 || general;
    error(bar())
        .child(
            div()
                .flex_1()
                .min_w(px(160.0))
                .max_w(px(460.0))
                .child(review.general.clone()),
        )
        .child(div().flex_1())
        .when(review.sending, |bar| {
            bar.child(
                div()
                    .text_color(theme::text_muted())
                    .child("Sending your answer…"),
            )
        })
        .child(small_btn(
            "review-stop",
            "Stop",
            ButtonVariant::Danger,
            can,
            cx,
            |model, _, cx| model.ask_in_review(ReviewAsk::Stop, cx),
        ))
        .child(small_btn(
            "review-edit",
            "Edit and approve",
            ButtonVariant::Secondary,
            can && !review.loading,
            cx,
            |model, _, cx| model.edit_review_result(cx),
        ))
        .child(small_btn(
            "review-adjust",
            match notes {
                0 => "Request adjustment".to_owned(),
                notes => format!(
                    "Request adjustment · {}",
                    words::count(notes, "note", "notes")
                ),
            },
            if sends {
                ButtonVariant::Primary
            } else {
                ButtonVariant::Secondary
            },
            can && sends,
            cx,
            |model, _, cx| model.send_review_notes(cx),
        ))
        .child(small_btn(
            "review-approve",
            "Approve",
            if sends {
                ButtonVariant::Secondary
            } else {
                ButtonVariant::Primary
            },
            can,
            cx,
            |model, _, cx| model.approve_review(cx),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::theme::{ThemeMode, ThemeTestGuard};

    #[test]
    fn appearance_review_reads_the_agent_role_even_when_marks_coincide() {
        let _guard = ThemeTestGuard::new();
        profiles::set_active(Look {
            profile: &PROFILES[1],
            mode: ThemeMode::Light,
        });
        let agent = |id: &str, name: &str| Author::Agent {
            id: id.into(),
            name: name.into(),
            version: "v1".into(),
        };
        let reviewer = agent("contract", "Contract");
        let tester = agent("a-9", "Tests");
        assert_eq!(author_color(&reviewer), theme::warning());
        assert_eq!(author_color(&tester), theme::needs());
        assert_eq!(author_words(&reviewer), gpui::rgb(0x805a00));
        assert_eq!(author_words(&tester), gpui::rgb(0xa14500));
        assert_eq!(author_words(&Author::Developer), gpui::rgb(0xa14600));
        assert_ne!(author_words(&reviewer), theme::words(theme::warning()));
    }
}
