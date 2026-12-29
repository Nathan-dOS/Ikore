//! The quick card (`N163`, `N243`): what waits, over the screen, hanging from the counter of the
//! header. The one the keyboard is on opens with what is needed to decide; the others stay in
//! two lines, with their answers.

use std::sync::Arc;

use gpui::{
    AnimationExt, AnyElement, Context, Div, FontWeight, KeyDownEvent, SharedString, Window, div,
    prelude::*, px,
};
use ikore_core::persistence_service::{Need, NeedsYouItem, ReviewSize};

use super::words::{self, Act, Choice, Writing, choices};
use super::{GLOW, NeedsYouState};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::component_tree::{TreeAction, TreeStyle, option_row, path_text, render_tree};
use crate::icons::Icon;
use crate::shell_commands::UiCommand;
use crate::theme;
use crate::time::elapsed_since;
use crate::widgets::{ButtonVariant, icon, info_tip, small_btn, state_mark, text_tooltip};

/// The card works from about 400 px, so the same answer fits a phone later (`N167`).
pub(crate) const WIDTH: f32 = 452.0;
const MIN_WIDTH: f32 = 380.0;
/// Where the words start, after the mark.
const TEXT_X: f32 = 40.0;
const PAD_R: f32 = 16.0;

/// The counter of the header. It glows once when the card closes over things that still wait,
/// and when something new arrives.
pub(crate) fn counter(model: &AppModel, count: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.needs_you;
    let anchor = state.anchor.clone();
    let open = state.open;
    // Everything was answered while the card is open: the counter says so, without the colour of
    // what waits.
    let done = count == 0;
    let ink = if done {
        theme::text_muted()
    } else {
        theme::needs()
    };
    let pill = div()
        .id("header-needs-you")
        .debug_selector(|| "header-needs-you".into())
        .relative()
        .tab_index(0)
        .flex_shrink_0()
        .h(px(28.0))
        .rounded(px(theme::RADIUS_BTN))
        .control_corners()
        .border_1()
        .border_color(match (done, open) {
            (true, _) => theme::border_strong(),
            (false, true) => theme::needs(),
            (false, false) => theme::mix(theme::needs(), theme::border(), 0.55),
        })
        .bg(if done {
            theme::surface_raised()
        } else {
            theme::needs_soft()
        })
        .text_size(px(13.0))
        .text_color(theme::words(ink))
        .cursor_pointer()
        .hover(move |pill| pill.border_color(ink))
        .focus_visible(|pill| pill.border_color(theme::accent()))
        .button_space(10., 0.)
        .flex()
        .items_center()
        .gap(px(7.0))
        .when(!open, |pill| {
            pill.tooltip(text_tooltip("What needs you, in every project"))
        })
        .on_click(cx.listener(|model, _, window, cx| {
            model.dispatch_ui_command(UiCommand::ToggleNeedsYou, "header-needs-you", window, cx);
        }))
        .child(
            gpui::canvas(move |bounds, _, _| anchor.set(bounds), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
        .child(state_mark(
            "header-needs-you-mark",
            if done {
                crate::widgets::StateMark::Done
            } else {
                crate::widgets::StateMark::NeedsYou
            },
            px(14.0),
        ))
        .child(match count {
            0 => "All answered".to_owned(),
            1 => "1 needs you".to_owned(),
            count => format!("{count} need you"),
        });
    let glowing = state
        .glow
        .filter(|at| at.elapsed() < GLOW && !crate::motion::reduced_motion());
    match glowing {
        None => pill.into_any_element(),
        Some(at) => pill
            .with_animation(
                SharedString::from(format!("needs-glow:{:?}", at)),
                gpui::Animation::new(GLOW).with_easing(crate::motion::ease_out_cubic),
                |pill, part| {
                    let mut color = gpui::Hsla::from(theme::needs());
                    color.a = 0.55 * (1.0 - part);
                    pill.shadow(vec![gpui::BoxShadow {
                        color,
                        offset: gpui::point(px(0.0), px(0.0)),
                        blur_radius: px(2.0),
                        spread_radius: px(10.0 * part),
                    }])
                },
            )
            .into_any_element(),
    }
}

pub(crate) fn overlay(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    model.settle_needs_you_focus(window, cx);
    if !model.needs_you.open {
        return None;
    }
    let model = &*model;
    let state = &model.needs_you;
    let view = window.viewport_size();
    let width = px(WIDTH.min(f32::from(view.width) - 24.0).max(MIN_WIDTH));
    let anchor = state.anchor.get();
    let measured = anchor.size.width > px(0.0);
    let top = if measured {
        anchor.bottom() + px(6.0)
    } else {
        crate::sizing::HEADER_HEIGHT + px(4.0)
    };
    let right = if measured {
        (view.width - anchor.right()).max(px(12.0))
    } else {
        px(180.0)
    };
    // The left edge never leaves a narrow window.
    let right = right.min(view.width - width - px(12.0)).max(px(12.0));
    let waiting: Vec<&NeedsYouItem> = state.waiting().collect();
    let last = waiting.len().saturating_sub(1);
    let list = div()
        .id("needs-list")
        .debug_selector(|| "needs-list".into())
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .children(
            waiting
                .iter()
                .enumerate()
                .map(|(index, item)| entry(model, item, index == last, f32::from(width), cx)),
        );
    let list = crate::steady::steady("needs-steady", "needs", list).scroll(&state.scroll);
    let sheet = crate::sheet::look(div())
        .debug_selector(|| "needs-card".into())
        .key_context("NeedsYou")
        .track_focus(&state.focus)
        .w(width)
        .max_h(view.height * 0.74)
        .overflow_hidden()
        .occlude()
        .flex()
        .flex_col()
        .on_mouse_down_out(cx.listener(|model, event: &gpui::MouseDownEvent, _, cx| {
            // The counter opens and closes the card by itself.
            if !model.needs_you.anchor.get().contains(&event.position) {
                model.close_needs_you(cx);
            }
        }))
        .on_key_down(cx.listener(on_key))
        .child(header(state, waiting.len()))
        .when(waiting.is_empty(), |card| card.child(nothing(model)))
        .when(!waiting.is_empty(), |card| card.child(list))
        .children(unread(model));
    Some(
        div()
            .absolute()
            .top(top)
            .right(right)
            .child(crate::sheet::arrive("needs-card-arrives", sheet))
            .into_any_element(),
    )
}

pub(crate) fn on_key(
    model: &mut AppModel,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) {
    let stroke = &event.keystroke;
    if stroke.modifiers.modified() {
        return;
    }
    let key = stroke.key.as_str();
    if key == "escape" {
        // On the Home there is no card to close: with nothing asked, the key is the screen's.
        let asks = model.needs_you.asking.is_some() || model.needs_you.draft.is_some();
        if !model.needs_you.open && !asks {
            return;
        }
        model.needs_you_escape(cx);
        cx.stop_propagation();
        return;
    }
    // The safe answer of a question takes Enter as it goes down, so nothing is left to the up.
    if key == "enter" && model.needs_you.safe_focus.is_focused(window) {
        model.needs_you_escape(cx);
        cx.stop_propagation();
        return;
    }
    // A text keeps its keys, and a focused button keeps Enter: it is the developer's choice.
    if model.needs_you.draft.is_some() || !model.needs_you.focus.is_focused(window) {
        return;
    }
    // A key held down walks the list, but answers only once: the next entry was not read yet.
    let answers = key == "enter" || key.parse::<usize>().is_ok();
    if event.is_held && answers {
        cx.stop_propagation();
        return;
    }
    let handled = match key {
        "down" => {
            model.step_needs_you(true, cx);
            true
        }
        "up" => {
            model.step_needs_you(false, cx);
            true
        }
        "enter" => {
            model.needs_you_enter(window, cx);
            true
        }
        _ => key
            .parse::<usize>()
            .ok()
            .filter(|digit| (1..=9).contains(digit))
            .is_some_and(|digit| model.needs_you_digit(digit, window, cx)),
    };
    if handled {
        cx.stop_propagation();
    }
}

const RECEIPT_WIDTH: f32 = 250.0;
/// The suggestions of a question are read as text, however wide their place is.
const OPTIONS: f32 = 660.0;

fn header(state: &NeedsYouState, count: usize) -> Div {
    crate::sheet::head(match count {
        0 => "Nothing needs you".to_owned(),
        1 => "1 thing needs you".to_owned(),
        count => format!("{count} things need you"),
    })
    .pr(px(12.0))
    .when_some(state.receipt.clone(), |header, receipt| {
        header.child(
            div()
                .id("needs-receipt")
                .debug_selector(|| "needs-receipt".into())
                // The count stays whole; the receipt is cut and says the rest under the pointer.
                .max_w(px(RECEIPT_WIDTH))
                .min_w_0()
                .tooltip(text_tooltip(receipt.clone()))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(icon(Icon::Check, px(13.0), theme::success()))
                .child(div().min_w_0().truncate().child(receipt)),
        )
    })
    .when(state.receipt.is_none() && count > 0, |header| {
        header.child(info_tip(
            "needs-card",
            "What holds more runs comes first, then what waits the longest. The first answer counts, wherever it is given.",
        ))
    })
}

/// A project that cannot be read keeps what it had, and says so.
pub(crate) fn unread(model: &AppModel) -> Option<Div> {
    let unread = &model.needs_you.unread;
    let names: Vec<&str> = model
        .projects_sidebar
        .projects
        .iter()
        .filter(|entry| unread.contains(&entry.project.id))
        .map(|entry| entry.project.name.as_str())
        .collect();
    (!unread.is_empty()).then(|| {
        div()
            .debug_selector(|| "needs-unread".into())
            .flex_shrink_0()
            .px(px(16.0))
            .py(px(9.0))
            .divider(Side::Top)
            .flex()
            .items_center()
            .gap(px(7.0))
            .text_size(px(12.0))
            .text_color(theme::text_muted())
            .child(icon(Icon::TriangleAlert, px(13.0), theme::warning()))
            .child(match names.as_slice() {
                [] => "A project could not be read now. Trying again.".to_owned(),
                names => format!("{} could not be read now. Trying again.", names.join(", ")),
            })
    })
}

/// Nothing waits: what runs now is the next thing to expect.
fn nothing(model: &AppModel) -> Div {
    use ikore_core::persistence_service::SessionStatus;
    let running = model
        .projects_sidebar
        .projects
        .iter()
        .flat_map(|entry| &entry.sessions)
        .filter(|session| session.run.is_some() && session.status == SessionStatus::Running)
        .count();
    div()
        .debug_selector(|| "needs-nothing".into())
        .px(px(16.0))
        .py(px(16.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .child(icon(Icon::Check, px(15.0), theme::success()))
        .child(match running {
            0 => "Everything is answered, and nothing runs now.".to_owned(),
            1 => "Everything is answered. 1 run goes on.".to_owned(),
            running => format!("Everything is answered. {running} runs go on."),
        })
}

fn entry(
    model: &AppModel,
    item: &NeedsYouItem,
    last: bool,
    width: f32,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.needs_you;
    let lit = state.lit.as_deref() == Some(item.id.as_str());
    let selector = format!("need:{}", item.id);
    let (id, hovered) = (item.id.clone(), item.id.clone());
    let row = div()
        .id(SharedString::from(selector.clone()))
        .child(crate::steady::mark(selector.clone()))
        .debug_selector(move || selector.clone())
        .relative()
        .flex_shrink_0()
        .w_full()
        .pl(px(TEXT_X))
        .pr(px(PAD_R))
        .pt(px(if lit { 13.0 } else { 11.0 }))
        .pb(px(if lit { 14.0 } else { 11.0 }))
        .when(!last, |row| row.divider(Side::Bottom))
        .when(lit, |row| {
            row.bg(if crate::appearance::profiles::active().is_v4() {
                theme::mix(
                    theme::surface_hover(),
                    theme::surface_raised(),
                    if theme::is_dark() { 0.55 } else { 0.4 },
                )
            } else {
                theme::accent_soft()
            })
        })
        // The ground of the last one follows the corners of the sheet.
        .when(last, |row| {
            row.rounded_b(px(crate::appearance::geometry::sheet_radius() - 1.0))
        })
        .when(!lit, |row| {
            row.cursor_pointer()
                .hover(|row| {
                    row.bg(if crate::appearance::profiles::active().is_v4() {
                        theme::mix(theme::surface_hover(), theme::surface_raised(), 0.5)
                    } else {
                        theme::surface_hover()
                    })
                })
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.light_need(&hovered, cx);
                }))
        })
        .flex()
        .flex_col()
        // The one that is open is held by a line, as the current stage of a pipeline is.
        .when(lit, |row| {
            row.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(12.0))
                    .bottom(px(12.0))
                    .w(px(2.5))
                    .rounded_r(px(2.0))
                    .bg(match words::mark(item) {
                        crate::widgets::StateMark::Failed => theme::danger(),
                        crate::widgets::StateMark::WaitingQuota => theme::warning(),
                        _ => theme::needs(),
                    }),
            )
        })
        .child(
            div()
                .absolute()
                .left(px(15.0))
                .top(px(if lit { 14.0 } else { 13.0 }))
                .child(match words::mark(item) {
                    crate::widgets::StateMark::Failed => {
                        icon(Icon::TriangleAlert, px(14.0), theme::danger()).into_any_element()
                    }
                    mark => state_mark(format!("need-mark:{}", item.id), mark, px(14.0)),
                }),
        )
        .child(place_line(item, lit))
        .child(title_line(item, lit))
        .children((!lit).then(|| quiet_facts(item)).flatten())
        .when(lit, |row| {
            row.child(open_part(model, item, width - TEXT_X - PAD_R, cx))
        })
        .when(!lit, |row| row.child(answers(model, item, false, true, cx)));
    if state.is_fresh(&id) && !lit && !crate::motion::reduced_motion() {
        return fresh(row, &id, theme::surface_raised());
    }
    row.into_any_element()
}

/// Something new is lit for a moment, on the card and on the Home (`R71`).
pub(crate) fn fresh(row: gpui::Stateful<Div>, id: &str, ground: gpui::Rgba) -> AnyElement {
    row.with_animation(
        SharedString::from(format!("need-fresh:{id}")),
        gpui::Animation::new(super::FRESH).with_easing(crate::motion::ease_out_cubic),
        move |row, part| row.bg(fresh_ground(ground, part)),
    )
    .into_any_element()
}

/// The entry as a shortcut inside a Companion conversation (`N129`): the same answers, the same
/// confirmation, the same command.
pub(crate) fn shortcut(
    model: &AppModel,
    item: &NeedsYouItem,
    floating: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let tone = match words::mark(item) {
        crate::widgets::StateMark::Failed => theme::danger(),
        crate::widgets::StateMark::WaitingQuota => theme::warning(),
        _ => theme::needs(),
    };
    let selector = format!("companion-shortcut:{}", item.id);
    let card = div()
        .px(px(12.0))
        .py(px(9.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .min_w_0()
                .text_size(px(12.5))
                .child(icon(Icon::TriangleAlert, px(13.0), tone))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(theme::strong())
                        .child(words::title(item)),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child("shortcut"),
                )
                .child(info_tip(
                    format!("companion-shortcut-info:{}", item.id),
                    "The same button as the original, with the same confirmation. The Companion never acts by itself.",
                )),
        )
        // Already in the conversation: there is nothing to ask the Companion from here.
        .child(answers(model, item, true, false, cx));
    let card = if floating {
        // The floating window is a sheet: the shortcut hangs across it, without a box.
        crate::sheet::entry(tone, card.mx(px(-12.0)).px(px(14.0)))
    } else {
        crate::widgets::edged(tone, card.bg(theme::surface()))
    };
    card.debug_selector(move || selector.clone())
        .into_any_element()
}

/// Which project and run, and since when.
fn place_line(item: &NeedsYouItem, lit: bool) -> Div {
    let branch = item
        .run
        .as_ref()
        .and_then(|run| run.branch.clone())
        .filter(|_| lit);
    let since = item.since.as_deref().and_then(elapsed_since);
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(11.5))
        .text_color(theme::text_subtle())
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(150.0))
                .truncate()
                .text_color(theme::text_muted())
                .font_weight(FontWeight::MEDIUM)
                .child(item.project_name.clone()),
        )
        .child("·")
        .child(div().min_w_0().truncate().child(words::place(item)))
        .children(branch.map(|branch| {
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon(Icon::GitBranch, px(11.0), theme::text_subtle()))
                .child(div().min_w_0().truncate().child(branch))
        }))
        .child(div().flex_1())
        .children(since.map(|since| {
            div()
                .flex_shrink_0()
                .font_family(theme::code_font())
                .text_size(px(11.0))
                .child(since)
        }))
}

fn title_line(item: &NeedsYouItem, lit: bool) -> Div {
    div()
        .pt(px(2.0))
        .min_w_0()
        .text_size(px(if lit { 14.0 } else { 13.0 }))
        .line_height(px(if lit { 20.0 } else { 18.5 }))
        .when(lit, |title| title.font_weight(theme::strong()))
        .when(!lit, |title| title.line_clamp(2))
        .text_color(theme::text())
        .child(words::title(item))
}

/// The one fact that helps to pick from the closed entries.
fn quiet_facts(item: &NeedsYouItem) -> Option<Div> {
    let text = match &item.need {
        Need::Review { size, .. } if !size.files.is_empty() => words::size_text(size),
        // The rule is what the answer is about.
        Need::Quota(_) | Need::Architecture { .. } => words::summary(item)?,
        _ => return None,
    };
    Some(
        div()
            .min_w_0()
            .truncate()
            .text_size(px(12.0))
            .line_height(px(17.0))
            .text_color(theme::text_muted())
            .child(text),
    )
}

/// What is needed to decide, then the answers.
pub(crate) fn open_part(
    model: &AppModel,
    item: &NeedsYouItem,
    width: f32,
    cx: &mut Context<AppModel>,
) -> Div {
    let held = words::held_text(&item.held);
    let summary = words::summary(item);
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .when(summary.is_some() || held.is_some(), |part| {
            part.child(
                div()
                    .pt(px(3.0))
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .text_color(theme::text_muted())
                    .children(summary)
                    .children(held.map(|held| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_color(theme::text())
                            .child(icon(Icon::FileText, px(12.0), theme::text_subtle()))
                            .child(first_upper(&held))
                    })),
            )
        })
        .children(detail(model, item, width, cx))
        .children(
            model
                .needs_you
                .error
                .as_ref()
                .filter(|(id, _)| *id == item.id)
                .map(|(_, reason)| {
                    div()
                        .debug_selector(|| "needs-error".into())
                        .pt(px(8.0))
                        .flex()
                        .items_start()
                        .gap(px(6.0))
                        .text_size(px(12.5))
                        .text_color(theme::danger())
                        .child(div().pt(px(2.0)).child(icon(
                            Icon::TriangleAlert,
                            px(13.0),
                            theme::danger(),
                        )))
                        .child(div().min_w_0().child(reason.clone()))
                }),
        )
        .child(answers(model, item, true, true, cx))
}

fn first_upper(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

fn detail(
    model: &AppModel,
    item: &NeedsYouItem,
    width: f32,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    match &item.need {
        Need::Review { size, .. } if !size.files.is_empty() => Some(
            small_diff(size)
                .pt(px(9.0))
                .max_w(px(width))
                .into_any_element(),
        ),
        // No file changed: the agent's own words are what there is to read.
        Need::Review { checkpoint, .. } => {
            let style = tree_style(model, &item.id, width);
            let tree = checkpoint
                .agent_tree
                .as_ref()
                .unwrap_or(&checkpoint.host_tree);
            Some(
                div()
                    .pt(px(10.0))
                    .child(render_tree(tree, &style, cx))
                    .into_any_element(),
            )
        }
        Need::LoopExhausted { failure, .. } if !failure.lines.is_empty() => Some(
            div()
                .debug_selector(|| "needs-failure".into())
                .mt(px(9.0))
                .pl(px(11.0))
                .border_l_2()
                .border_color(theme::mix(theme::danger(), theme::border_strong(), 0.6))
                .flex()
                .flex_col()
                .font_family(theme::code_font())
                .text_size(px(11.5))
                .line_height(px(17.0))
                .children(failure.lines.iter().map(|line| {
                    div()
                        .truncate()
                        .text_color(if line.starts_with("FAIL") {
                            theme::danger()
                        } else {
                            theme::text_muted()
                        })
                        .child(line.clone())
                }))
                .into_any_element(),
        ),
        Need::ObservedDecision { proposal, .. } => {
            let files: Vec<&String> = proposal.decision.exceptions.iter().take(3).collect();
            (!files.is_empty()).then(|| {
                div()
                    .pt(px(8.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme::text_subtle())
                            .child("Outside it today"),
                    )
                    .children(files.into_iter().map(|file| {
                        div()
                            .h(px(20.0))
                            .flex()
                            .items_center()
                            .child(path_text(file))
                    }))
                    .into_any_element()
            })
        }
        _ => None,
    }
}

pub(crate) fn tree_style<'a>(model: &'a AppModel, id: &'a str, width: f32) -> TreeStyle<'a> {
    TreeStyle {
        id,
        width,
        open: &model.needs_you.unfolded,
        skip_title: true,
        act: Arc::new(|model, action, _, cx| match action {
            TreeAction::Fold(key) => {
                let open = &mut model.needs_you.unfolded;
                if !open.remove(&key) {
                    open.insert(key);
                }
                cx.notify();
            }
            TreeAction::OpenFile { path, .. } => {
                if let Some(id) = model.needs_you.lit.clone() {
                    model.open_need_review(&id, cx);
                    model.select_review_path(&path, cx);
                }
            }
            TreeAction::Choose { .. } => {}
        }),
    }
}

/// The files of a change, the largest first, with what each gained and lost.
fn small_diff(size: &ReviewSize) -> Div {
    let (files, more) = words::listed_files(size);
    let number = |text: String, color| {
        div()
            .w(px(46.0))
            .flex_shrink_0()
            .text_right()
            .font_family(theme::code_font())
            .text_size(px(11.5))
            .text_color(theme::words(color))
            .child(text)
    };
    let row = |name: Div, added: usize, removed: usize, uncounted: bool| {
        div()
            .h(px(19.0))
            .flex()
            .items_center()
            .child(name)
            .when(uncounted, |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .text_color(theme::text_subtle())
                        .child("too large to count"),
                )
            })
            .when(!uncounted, |row| {
                row.child(number(format!("+{added}"), theme::success()))
                    .child(number(
                        if removed > 0 {
                            format!("−{removed}")
                        } else {
                            String::new()
                        },
                        theme::danger(),
                    ))
            })
    };
    div()
        .debug_selector(|| "needs-files".into())
        .flex()
        .flex_col()
        .children(files.iter().map(|file| {
            row(
                path_text(&file.path),
                file.added,
                file.removed,
                file.uncounted,
            )
        }))
        .children(more.map(|(count, added, removed)| {
            row(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child(format!(
                        "and {}",
                        words::count(count, "more file", "more files")
                    )),
                added,
                removed,
                false,
            )
        }))
}

/// The answers, or what one of them asks for before it goes.
fn answers(
    model: &AppModel,
    item: &NeedsYouItem,
    lit: bool,
    ask: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.needs_you;
    if state.is_busy(&item.id) {
        return div()
            .pt(px(10.0))
            .h(px(36.0))
            .flex()
            .items_center()
            .gap(px(7.0))
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child(crate::animated_icon::status_glyph(
                SharedString::from(format!("need-busy:{}", item.id)),
                crate::animated_icon::StatusGlyph::Loading,
                px(14.0),
                theme::running(),
            ))
            .child("Sending your answer…")
            .into_any_element();
    }
    if let Some(asking) = state
        .asking
        .as_ref()
        .filter(|asking| asking.item == item.id)
    {
        return confirmation(state, &asking.choice, cx);
    }
    if let Some(draft) = state.draft.as_ref().filter(|draft| draft.item == item.id) {
        return written(draft, cx);
    }
    let list = choices(item);
    // The suggestions of a question are read one under the other when it is open.
    let numbered = lit && matches!(item.need, Need::Question { .. });
    let (options, buttons): (Vec<Choice>, Vec<Choice>) = list
        .into_iter()
        .partition(|choice| numbered && matches!(choice.act, Act::Choose(_)));
    let count = buttons.len();
    // A quiet entry shows its two first answers; the rest come when it opens.
    let shown = if lit { buttons.len() } else { 2 };
    let v4 = crate::appearance::profiles::active().is_v4();
    div()
        .pt(px(if lit { 11.0 } else { 8.0 }))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .children(options.into_iter().enumerate().map(|(index, choice)| {
            let id = item.id.clone();
            let recommended = choice.variant == ButtonVariant::Primary;
            option_row(
                format!("need-option:{}:{index}", item.id),
                index,
                &choice.label,
                recommended,
                recommended,
            )
            .max_w(px(OPTIONS))
            .on_click(cx.listener(move |model, _, window, cx| {
                cx.stop_propagation();
                model.choose_need(&id, choice.clone(), window, cx);
            }))
        }))
        .child(
            div()
                .when(numbered, |line| line.pt(px(3.0)))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(
                    buttons
                        .into_iter()
                        .take(shown)
                        .map(|choice| answer_button(item, choice, lit, cx)),
                )
                // An empty piece that pushes takes a gap of its own, and that was the room the last
                // word needed.
                .when(v4, |line| line.child(div().flex_1()))
                .when(ask, |line| {
                    let companion = ask_companion(item, lit && (count < 3 || !state.open), cx);
                    line.child(div().when(!v4, |end| end.ml_auto()).child(companion))
                }),
        )
        .into_any_element()
}

fn answer_button(
    item: &NeedsYouItem,
    choice: Choice,
    lit: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = item.id.clone();
    let selector = match choice.act {
        Act::Choose(index) => format!("need-act:{}:option-{index}", item.id),
        _ => format!("need-act:{}:{}", item.id, choice.slug),
    };
    // Only the open entry shows which answer Enter gives: one accent on screen at a time.
    let variant = match choice.variant {
        ButtonVariant::Primary if !lit => ButtonVariant::Secondary,
        ButtonVariant::Danger if !lit => ButtonVariant::Secondary,
        variant => variant,
    };
    let label = if !lit && choice.label.chars().count() > 26 {
        format!(
            "{}…",
            choice.label.chars().take(25).collect::<String>().trim_end()
        )
    } else {
        choice.label.clone()
    };
    let whole = (label != choice.label).then(|| choice.label.clone());
    small_btn(
        selector,
        label,
        variant,
        true,
        cx,
        move |model, window, cx| {
            cx.stop_propagation();
            model.choose_need(&id, choice.clone(), window, cx);
        },
    )
    .when_some(whole, |button, whole| button.tooltip(text_tooltip(whole)))
    .into_any_element()
}

/// The Companion has its name where there is room for it. It never opens by itself.
fn ask_companion(item: &NeedsYouItem, named: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let id = item.id.clone();
    let selector = format!("need-act:{}:companion", item.id);
    if !named {
        return crate::widgets::small_icon_button(
            selector,
            Icon::MessageSquare,
            "Ask Companion",
            true,
            cx,
            move |model, _, cx| {
                cx.stop_propagation();
                model.ask_companion_about_need(&id, cx);
            },
        );
    }
    small_btn(
        selector,
        "Ask Companion",
        ButtonVariant::Ghost,
        true,
        cx,
        move |model, _, cx| {
            cx.stop_propagation();
            model.ask_companion_about_need(&id, cx);
        },
    )
    // It stays on the line of the answers with the widest letters of the looks.
    .when(!crate::appearance::profiles::active().is_v4(), |button| {
        button.button_space(5.0, 0.0)
    })
    .flex_row_reverse()
    .child(div().size(px(7.0)).rounded_full().bg(gpui::linear_gradient(
        135.0,
        gpui::linear_color_stop(theme::accent(), 0.0),
        gpui::linear_color_stop(theme::purple(), 1.0),
    )))
    .into_any_element()
}

/// The question before something that cannot be taken back. The safe answer has the keyboard.
fn confirmation(state: &NeedsYouState, choice: &Choice, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(confirm) = &choice.confirm else {
        return div().into_any_element();
    };
    div()
        .debug_selector(|| "needs-confirm".into())
        .pt(px(11.0))
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(theme::text())
                .child(confirm.question.clone()),
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(
                    small_btn(
                        "needs-confirm-no",
                        confirm.no,
                        ButtonVariant::Secondary,
                        true,
                        cx,
                        |model, _, cx| model.needs_you_escape(cx),
                    )
                    .track_focus(&state.safe_focus)
                    // It has the keyboard even when the mouse opened the question.
                    .focus(|button| button.border_color(theme::accent())),
                )
                .child(small_btn(
                    "needs-confirm-yes",
                    confirm.yes,
                    ButtonVariant::Danger,
                    true,
                    cx,
                    |model, window, cx| model.confirm_need(window, cx),
                )),
        )
        .into_any_element()
}

fn written(draft: &super::Draft, cx: &mut Context<AppModel>) -> AnyElement {
    let (send, hint) = match draft.writing {
        Writing::Adjustment => ("Request adjustment", None),
        Writing::Answer => ("Answer", None),
        Writing::Result => (
            "Approve my version",
            Some("Your version goes on in place of the agent's, marked as yours."),
        ),
        Writing::Decision => ("Save the text", None),
    };
    let ready = !draft.input.read(cx).value().trim().is_empty();
    div()
        .debug_selector(|| "needs-draft".into())
        .pt(px(10.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(draft.input.clone())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(small_btn(
                    "needs-draft-send",
                    send,
                    ButtonVariant::Primary,
                    ready,
                    cx,
                    |model, _, cx| model.send_need_draft(cx),
                ))
                .child(small_btn(
                    "needs-draft-cancel",
                    "Cancel",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| model.needs_you_escape(cx),
                ))
                .children(hint.map(|hint| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.5))
                        .text_color(theme::text_subtle())
                        .child(hint)
                })),
        )
        .into_any_element()
}

pub(crate) fn fresh_ground(ground: gpui::Rgba, part: f32) -> gpui::Rgba {
    // A direct mix with the decision mark washes out dates and branches.
    // Start within the approved soft surface and keep the existing easing.
    if crate::appearance::profiles::active().is_v4() {
        theme::mix(theme::needs(), ground, 0.18 * (1.0 - part))
    } else {
        theme::mix(theme::needs_soft(), ground, 0.8 * (1.0 - part))
    }
}
