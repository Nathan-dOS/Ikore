//! "New task", over any screen: one task or a few, in the look of the sheets. A feature does not
//! begin here: it begins in the journey, with the first words.

use gpui::{
    AnyElement, Context, Div, KeyDownEvent, MouseButton, SharedString, Window, div, prelude::*, px,
};
use ikore_core::feature_forge::TaskKind;

use super::desk::kind_words;
use super::view::button;
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::forge::ForgeAction;
use crate::icons::Icon;
use crate::sheet;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, small_icon_button};

const KINDS: [TaskKind; 6] = [
    TaskKind::Bug,
    TaskKind::Adjustment,
    TaskKind::Improvement,
    TaskKind::Feature,
    TaskKind::Refactor,
    TaskKind::Foundation,
];

pub(crate) fn overlay(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let editing = model.forge.editing_task.is_some();
    let number = model.forge.drafts.len();
    let title = match (editing, number) {
        (true, _) => "Edit the task",
        (_, 1) => "New task",
        _ => "New tasks",
    };
    let head = sheet::head(title)
        .when(!editing, |head| {
            head.child(button(
                "capture-feature-option",
                None,
                "New feature instead",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| model.forge_action(ForgeAction::New(true), cx),
            ))
        })
        .child(small_icon_button(
            "close-capture",
            Icon::X,
            "Close",
            true,
            cx,
            |model, _, cx| model.forge_action(ForgeAction::Close, cx),
        ));
    let drafts: Vec<Div> = (0..number)
        .map(|index| draft(model, index, number > 1, cx))
        .collect();
    let ready = !model.forge.busy
        && model
            .forge
            .drafts
            .iter()
            .all(|draft| !draft.title.read(cx).value().trim().is_empty());
    let body = div()
        .id("capture-body")
        .debug_selector(|| "forge-capture-body".into())
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .children(drafts);
    let foot = div()
        .flex_shrink_0()
        .px(px(16.0))
        .py(px(11.0))
        .divider(Side::Top)
        .flex()
        .items_center()
        .gap(px(7.0))
        .when(!editing, |foot| {
            foot.child(button(
                "add-task-draft",
                Some(Icon::Plus),
                "Another task",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, window, cx| {
                    model.forge_action(ForgeAction::AddDraft, cx);
                    model.write_last_draft(window, cx);
                },
            ))
        })
        .child(div().flex_1())
        .child(button(
            "save-task-drafts",
            Some(Icon::Check),
            match (editing, number) {
                (true, _) => "Save the changes".to_owned(),
                (_, 1) => "Save the task".to_owned(),
                _ => format!("Save {number} tasks"),
            },
            ButtonVariant::Primary,
            ready,
            cx,
            |model, _, cx| model.forge_action(ForgeAction::SaveTasks, cx),
        ));
    let content = sheet::look(div())
        .debug_selector(|| "forge-capture-content".into())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .w(px(600.0))
        .max_w(gpui::relative(0.92))
        .max_h(gpui::relative(0.86))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(head)
        .child(body)
        .child(foot);
    gpui::deferred(
        div()
            .debug_selector(|| "forge-capture-overlay".into())
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(gpui::rgba(0x0000_008c))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|model, _, _, cx| {
                    model.forge_action(ForgeAction::Close, cx);
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(|model, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    model.forge_action(ForgeAction::Close, cx);
                    cx.stop_propagation();
                }
            }))
            .child(content),
    )
    .with_priority(20)
    .into_any_element()
}

impl AppModel {
    /// The keys go to the title of the last task of the window.
    pub(crate) fn write_last_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.forge.drafts.last() {
            gpui::Focusable::focus_handle(draft.title.read(cx), cx).focus(window);
        }
    }
}

fn draft(model: &AppModel, index: usize, several: bool, cx: &mut Context<AppModel>) -> Div {
    let Some(draft) = model.forge.drafts.get(index) else {
        return div();
    };
    let kinds: Vec<AnyElement> = KINDS
        .into_iter()
        .map(|kind| {
            let on = draft.kind == kind;
            let selector = format!("draft-kind-{index}:{}", kind_words(kind));
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .h(px(25.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .control_corners()
                .flex()
                .items_center()
                .text_size(px(12.5))
                .text_color(if on {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .when(on, |chip| chip.bg(theme::accent_soft()))
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover_bg()).text_color(theme::text()))
                .focus_visible(|style| style.bg(theme::hover_bg()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    if let Some(draft) = model.forge.drafts.get_mut(index) {
                        draft.kind = kind;
                    }
                    cx.notify();
                }))
                .child(kind_words(kind))
                .into_any_element()
        })
        .collect();
    div()
        .flex_shrink_0()
        .px(px(16.0))
        .py(px(14.0))
        .when(index > 0, |draft| draft.divider(Side::Top))
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.0))
                .children(kinds)
                .child(div().flex_1())
                .when(several, |line| {
                    line.child(small_icon_button(
                        format!("remove-draft-{index}"),
                        Icon::X,
                        "Take this one out",
                        true,
                        cx,
                        move |model, window, cx| {
                            model.forge_action(ForgeAction::RemoveDraft(index), cx);
                            // The button goes away with it, and the keys with the button.
                            model.write_last_draft(window, cx);
                        },
                    ))
                }),
        )
        .child(draft.title.clone())
        .child(draft.description.clone())
        .child(draft.criteria.clone())
        .child(after(model, index, cx))
}

/// The tasks that come first, folded until they are asked for.
fn after(model: &AppModel, index: usize, cx: &mut Context<AppModel>) -> Div {
    let Some(draft) = model.forge.drafts.get(index) else {
        return div();
    };
    let editing = model.forge.editing_task.as_ref().map(|(id, _)| id.as_str());
    let others: Vec<_> = model
        .forge
        .snapshot
        .tasks
        .iter()
        .filter(|task| Some(task.id.as_str()) != editing)
        .filter(|task| {
            let chosen = draft.dependencies.contains(&task.id);
            chosen || matches!(task.state.as_str(), "ready" | "queued")
        })
        .collect();
    if others.is_empty() {
        return div();
    }
    let open = model.forge_v4.after_open == Some(index);
    let chosen: Vec<&str> = others
        .iter()
        .filter(|task| draft.dependencies.contains(&task.id))
        .map(|task| task.draft.title.as_str())
        .collect();
    let words = if chosen.is_empty() {
        "Comes after nothing".to_owned()
    } else {
        format!("Comes after {}", chosen.join(", "))
    };
    let selector = format!("draft-after-{index}");
    let head = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .h(px(26.0))
        .flex()
        .items_center()
        .gap(px(7.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .cursor_pointer()
        .hover(|style| style.text_color(theme::text()))
        .focus_visible(|style| style.text_color(theme::text()))
        .on_click(cx.listener(move |model, _, _, cx| {
            let state = &mut model.forge_v4;
            state.after_open = (state.after_open != Some(index)).then_some(index);
            cx.notify();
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
        .child(div().min_w_0().truncate().child(words));
    if !open {
        return div().child(head);
    }
    let rows: Vec<AnyElement> = others
        .into_iter()
        .map(|task| {
            let on = draft.dependencies.contains(&task.id);
            let id = task.id.clone();
            super::view::line(format!("task-dependency-{index}-{id}"))
                .mx_0()
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.forge_action(ForgeAction::TaskDependency(index, id.clone()), cx);
                }))
                .child(
                    div()
                        .flex_shrink_0()
                        .size(px(15.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if on {
                            theme::accent()
                        } else {
                            theme::border_strong()
                        })
                        .when(on, |square| square.bg(theme::accent()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(on, |square| {
                            square.child(icon(Icon::Check, px(11.0), theme::on_accent()))
                        }),
                )
                .child(div().min_w_0().truncate().child(task.draft.title.clone()))
                .into_any_element()
        })
        .collect();
    div().child(head).child(
        div()
            .id(SharedString::from(format!("draft-after-list-{index}")))
            .max_h(px(150.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .children(rows),
    )
}
