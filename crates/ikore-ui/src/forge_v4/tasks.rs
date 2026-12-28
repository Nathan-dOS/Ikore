//! Every task of the project (`R67`): what is ready is chosen here and implemented, with the check
//! of the dependencies and of the limit before anything starts (ADR-016).

use std::time::Instant;

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px, uniform_list};

use super::acts::Act;
use super::desk::{Batch, TaskFilter, TaskRow, TaskState, kind_words};
use super::view::{PAD, button, mono, task_chip};
use super::{Look, Tab};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::icons::Icon;
use crate::needs_you::words::count;
use crate::pipelines_v4::thumb::faded;
use crate::theme;
use crate::widgets::{ButtonVariant, icon};

const ROW: f32 = 36.0;
const FEATURE: f32 = 230.0;
const KIND: f32 = 92.0;
const STATE: f32 = 84.0;
const WAITS: f32 = 190.0;

pub(crate) fn tasks(model: &AppModel, _: Instant, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.forge_v4;
    let desk = state.desk.clone();
    let filter = state.filter;
    let rows: Vec<usize> = desk
        .tasks
        .iter()
        .enumerate()
        .filter(|(_, task)| filter.keeps(task))
        .map(|(index, _)| index)
        .collect();
    let number = rows.len();
    // Narrow, the kind and what it waits for leave the words of the task alone.
    let room = f32::from(state.frame.get().size.width);
    let wide = room <= 1.0 || room > 880.0;
    let list = uniform_list(
        "forge-tasks",
        number,
        cx.processor(move |model, range: std::ops::Range<usize>, _, cx| {
            let desk = model.forge_v4.desk.clone();
            range
                .filter_map(|index| {
                    let task = desk.tasks.get(*rows.get(index)?)?;
                    Some(row(model, task, wide, cx))
                })
                .collect::<Vec<_>>()
        }),
    )
    .track_scroll(state.task_scroll.clone())
    .size_full();
    div()
        .debug_selector(|| "forge-tasks".into())
        .size_full()
        .flex()
        .flex_col()
        .child(filters(model, cx))
        .child(names(wide))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .when(number > 0, |body| body.child(list))
                .when(number == 0, |body| body.child(empty(model, cx))),
        )
        .children((!state.chosen.is_empty()).then(|| batch_bar(model, cx)))
        .into_any_element()
}

fn empty(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let none = model.forge_v4.desk.tasks.is_empty();
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .text_size(px(13.0))
        .text_color(theme::text_muted())
        .child(if none {
            "No tasks yet. A feature brings its own; a bug or an adjustment can be loose."
        } else {
            "No task with this filter."
        })
        .when(none, |body| {
            body.child(button(
                "forge-first-task",
                Some(Icon::Plus),
                "New task",
                ButtonVariant::Secondary,
                true,
                cx,
                |model, _, cx| model.forge_action(crate::forge::ForgeAction::New(false), cx),
            ))
        })
        .into_any_element()
}

fn filters(model: &AppModel, cx: &mut Context<AppModel>) -> Div {
    let state = &model.forge_v4;
    let ready = state
        .desk
        .tasks
        .iter()
        .filter(|task| state.filter.keeps(task) && task.state == TaskState::Ready)
        .count();
    div()
        .flex_shrink_0()
        .h(px(42.0))
        .px(px(PAD))
        .flex()
        .items_center()
        .gap(px(3.0))
        .children(TaskFilter::ALL.into_iter().map(|each| {
            let on = state.filter == each;
            let number = state
                .desk
                .tasks
                .iter()
                .filter(|task| each.keeps(task))
                .count();
            let selector = format!("forge-filter:{}", each.words());
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .flex_shrink_0()
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .control_corners()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .text_color(if on {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .when(on, |chip| {
                    if crate::appearance::profiles::active().is_v4() {
                        chip.bg(theme::surface_hover())
                            .font_weight(FontWeight::MEDIUM)
                    } else {
                        chip.bg(theme::accent_soft()).font_weight(theme::strong())
                    }
                })
                .cursor_pointer()
                .hover(|style| style.text_color(theme::text()))
                .focus_visible(|style| {
                    if crate::appearance::profiles::active().is_v4() {
                        style.bg(theme::hover_bg())
                    } else {
                        style
                            .bg(theme::accent_soft())
                            .border_2()
                            .border_color(theme::accent())
                            .px(px(7.0))
                    }
                })
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.forge_v4.filter = each;
                    model
                        .forge_v4
                        .task_scroll
                        .scroll_to_item(0, gpui::ScrollStrategy::Top);
                    cx.notify();
                }))
                .child(each.words())
                .child(mono(number.to_string()))
        }))
        .child(div().flex_1())
        .when(ready > 0, |bar| {
            bar.child(button(
                "forge-choose-ready",
                None,
                format!("Choose {ready} ready"),
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| {
                    let state = &mut model.forge_v4;
                    let desk = state.desk.clone();
                    let filter = state.filter;
                    state.chosen.extend(
                        desk.tasks
                            .iter()
                            .filter(|task| filter.keeps(task) && task.state == TaskState::Ready)
                            .map(|task| task.id.clone()),
                    );
                    cx.notify();
                },
            ))
        })
}

fn names(wide: bool) -> Div {
    let name = |words: &'static str| {
        div()
            .text_size(px(11.5))
            .text_color(theme::text_subtle())
            .child(words)
    };
    div()
        .flex_shrink_0()
        .h(px(26.0))
        .pl(px(PAD + 28.0))
        .pr(px(PAD))
        .divider(Side::Bottom)
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(name("Task").flex_1())
        .child(name("Feature").w(px(FEATURE)))
        .when(wide, |row| row.child(name("Kind").w(px(KIND))))
        .child(name("State").w(px(STATE)))
        .when(wide, |row| row.child(name("Waits for").w(px(WAITS))))
}

fn row(model: &AppModel, task: &TaskRow, wide: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.forge_v4;
    let chosen = state.chosen.contains(&task.id);
    let picked = state.task.as_deref() == Some(task.id.as_str());
    let ready = task.state == TaskState::Ready;
    let selector = format!("forge-task:{}", task.id);
    let (id, box_id) = (task.id.clone(), task.id.clone());
    let check = format!("forge-choose:{}", task.id);
    let lit = state.light_of(&format!("task:{}", task.id), Instant::now());
    let waits = if task.waits.is_empty() {
        task.after.first().map(|first| format!("“{first}”"))
    } else {
        Some(task.waits.join(", "))
    };
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .w_full()
        .h(px(ROW))
        .px(px(PAD))
        .divider(Side::Bottom)
        .when(picked, |row| row.bg(theme::surface_hover()))
        .when(chosen, |row| row.bg(theme::accent_soft()))
        .when(lit > 0.0, |row| row.bg(faded(theme::success(), 0.22 * lit)))
        .flex()
        .items_center()
        .gap(px(12.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .tab_index(0)
        .hover(|style| style.bg(theme::hover_bg()))
        .focus_visible(|style| style.bg(theme::hover_bg()))
        .on_click(cx.listener(move |model, _, _, cx| {
            model.forge_v4.task = Some(id.clone());
            model.forge_v4.tab = Tab::Task;
            cx.notify();
        }))
        .child(
            div()
                .id(SharedString::from(check.clone()))
                .debug_selector(move || check.clone())
                .flex_shrink_0()
                .size(px(16.0))
                .rounded(px(4.0))
                .row_corners()
                .border(px(1.5))
                .border_color(if chosen {
                    theme::accent()
                } else {
                    theme::border_strong()
                })
                .when(chosen, |mark| mark.bg(theme::accent()))
                .flex()
                .items_center()
                .justify_center()
                .when(!ready, |mark| {
                    mark.opacity(0.35).tooltip(super::view::whole_words(format!(
                        "Only ready tasks go in a batch. This one is {}.",
                        task.state.words()
                    )))
                })
                .when(ready, |mark| {
                    mark.tab_index(0)
                        .focus_visible(|style| style.border_color(theme::accent()))
                        .hover(|style| style.border_color(theme::accent()))
                        .on_click(cx.listener(move |model, _, _, cx| {
                            cx.stop_propagation();
                            let chosen = &mut model.forge_v4.chosen;
                            if !chosen.remove(&box_id) {
                                chosen.insert(box_id.clone());
                            }
                            cx.notify();
                        }))
                })
                .when(chosen, |mark| {
                    mark.child(icon(Icon::Check, px(11.0), theme::on_accent()))
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(task.state == TaskState::Done, |words| {
                    words.text_color(theme::text_muted())
                })
                .child(task.title.clone()),
        )
        .child(
            div()
                .w(px(FEATURE))
                .flex()
                .items_center()
                .gap(px(7.0))
                .text_color(theme::text_muted())
                .map(|cell| match &task.feature {
                    Some((_, title, column)) => cell
                        .child(div().min_w_0().truncate().child(title.clone()))
                        .child(mono(column.words())),
                    None => cell.text_color(theme::text_subtle()).child("loose"),
                }),
        )
        .when(wide, |row| {
            row.child(
                div()
                    .w(px(KIND))
                    .text_color(theme::text_muted())
                    .child(kind_words(task.kind)),
            )
        })
        .child(div().w(px(STATE)).flex().child(task_chip(task.state)))
        .when(wide, |row| {
            row.child(
                div()
                    .w(px(WAITS))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .text_color(theme::words(theme::amber()))
                    .children(waits.map(|waits| {
                        div()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(icon(Icon::Lock, px(11.0), theme::amber()))
                            .child(div().min_w_0().truncate().child(waits))
                    })),
            )
        })
        .into_any_element()
}

/// What is chosen, whether it may start, and the button that starts it.
fn batch_bar(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.forge_v4;
    let batch = state.desk.check(&state.chosen);
    let ok = batch.trouble.is_empty() && state.busy.is_none();
    div()
        .debug_selector(|| "forge-batch".into())
        .flex_shrink_0()
        .min_h(px(54.0))
        .px(px(PAD))
        .py(px(9.0))
        .border_t_1()
        .border_color(theme::border_strong())
        .bg(theme::surface())
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .child(batch_words(&batch)),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(16.0))
                        .text_color(if batch.trouble.is_empty() {
                            theme::text_muted()
                        } else {
                            theme::danger()
                        })
                        .child(match batch.trouble.first() {
                            Some(trouble) => trouble.clone(),
                            None if batch.entering.is_empty() => {
                                "The app checked the dependencies and the limit: it can start."
                                    .into()
                            }
                            None => format!(
                                "The app checked it: {} goes in Now, and it can start.",
                                batch
                                    .entering
                                    .iter()
                                    .filter_map(|id| state.desk.card(id))
                                    .map(|card| card.title.clone())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        }),
                ),
        )
        .child(button(
            "forge-batch-clear",
            None,
            "Clear",
            ButtonVariant::Ghost,
            true,
            cx,
            |model, _, cx| {
                model.forge_v4.chosen.clear();
                cx.notify();
            },
        ))
        .child(button(
            "forge-implement",
            Some(Icon::Play),
            "Implement",
            ButtonVariant::Primary,
            ok,
            cx,
            |model, _, cx| model.implement_chosen(cx),
        ))
        .into_any_element()
}

pub(crate) fn batch_words(batch: &Batch) -> String {
    let tasks = count(batch.tasks, "task", "tasks");
    match (batch.features.len(), batch.loose) {
        (0, _) => format!("{tasks}, loose"),
        (features, 0) => format!("{tasks} of {}", count(features, "feature", "features")),
        (features, loose) => format!(
            "{tasks} of {}, {loose} of them loose",
            count(features, "feature", "features")
        ),
    }
}

impl AppModel {
    /// Starts what is chosen, after the same check the bar shows.
    pub(crate) fn implement_chosen(&mut self, cx: &mut Context<Self>) {
        let state = &self.forge_v4;
        let desk = state.desk.clone();
        let batch = desk.check(&state.chosen);
        if let Some(trouble) = batch.trouble.first() {
            self.forge_trouble(trouble.clone(), cx);
            return;
        }
        let tasks: Vec<(String, u64)> = desk
            .tasks
            .iter()
            .filter(|task| state.chosen.contains(&task.id))
            .map(|task| (task.id.clone(), task.revision))
            .collect();
        if tasks.is_empty() {
            return;
        }
        let title = match batch.features.as_slice() {
            [one] => desk.card(one).map(|card| card.title.clone()),
            _ => None,
        }
        .or_else(|| {
            let first = desk.task(&tasks[0].0)?;
            Some(if tasks.len() == 1 {
                first.title.clone()
            } else {
                format!("{} and {} more", first.title, tasks.len() - 1)
            })
        })
        .unwrap_or_else(|| "Selected tasks".into());
        self.do_in_forge(
            Act::Implement {
                title: title.chars().take(200).collect(),
                tasks,
                entering: batch.entering,
            },
            cx,
        );
    }

    /// "Implement now" of a delivery: everything of it that is ready.
    pub(crate) fn implement_feature(&mut self, feature: &str, cx: &mut Context<Self>) {
        let state = &mut self.forge_v4;
        let ready: Vec<String> = state
            .desk
            .tasks
            .iter()
            .filter(|task| {
                task.state == TaskState::Ready
                    && task
                        .feature
                        .as_ref()
                        .is_some_and(|(id, _, _)| id == feature)
            })
            .map(|task| task.id.clone())
            .collect();
        if ready.is_empty() {
            self.forge_trouble("No task of this feature is ready.".into(), cx);
            return;
        }
        state.chosen = ready.into_iter().collect();
        let batch = state.desk.check(&state.chosen);
        if !batch.trouble.is_empty() {
            // The bar says what is in the way, with the tasks at hand.
            self.look_in_forge(Look::Tasks, cx);
            return;
        }
        self.implement_chosen(cx);
    }
}
