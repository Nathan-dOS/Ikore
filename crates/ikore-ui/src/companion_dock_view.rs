//! The floating chat (`N176`, `QC4`, `R106`–`R108`): one window over the screen, a row of
//! bubbles once there is a second conversation, a second window only when one is pulled out, and
//! the corner button. It never opens by itself (`N242`).

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnimationExt, AnyElement, Bounds, Context, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, SharedString, Window, canvas, deferred, div, prelude::*, px,
};
use ikore_core::companion_dock::CompanionFrame;
use ikore_core::orchestration::decisions::{PendingDecision, PendingDecisionAction};

use crate::appearance::geometry::{Side, Surface as _};
use crate::companion_dock::{DockWindow, FLOAT_WIDTH, FloatDrag, clamped};
use crate::companion_reading::{self, Surface, companion_dot};
use crate::icons::Icon;
use crate::widgets::{Tooltip, icon};
use crate::{AppModel, app_model::AppView, theme};

fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    enabled: bool,
    cx: &mut Context<AppModel>,
    click: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .tab_index(0)
        .px_2()
        .py_1()
        .rounded_md()
        .control_corners()
        .text_xs()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface_raised())
        .text_color(if enabled {
            theme::text()
        } else {
            theme::text_subtle()
        })
        .focus_visible(|style| style.border_color(theme::accent()))
        .control_space(8.0, 4.0, theme::accent())
        .when(enabled, |control| {
            control
                .cursor_pointer()
                .hover(|style| style.border_color(theme::accent()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    click(model, cx);
                    cx.stop_propagation();
                }))
        })
        .child(label.into())
        .into_any_element()
}

/// A 26 px icon of the window's title bar.
fn head_button(
    id: String,
    glyph: Icon,
    tip: &'static str,
    cx: &mut Context<AppModel>,
    click: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .flex_shrink_0()
        .size(px(26.0))
        .rounded(px(6.0))
        .control_corners()
        .border_1()
        .border_color(gpui::transparent_black())
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_hover()))
        .focus_visible(|style| style.border_color(theme::accent()))
        .control_space(0., 0., theme::accent())
        .tooltip(move |_, cx| cx.new(|_| Tooltip::new(tip)).into())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |model, _, _, cx| {
            click(model, cx);
            cx.stop_propagation();
        }))
        .child(icon(glyph, px(14.0), theme::text_muted()))
        .into_any_element()
}

/// The one control a floating window has room for: `model · effort · route` of its conversation.
/// It opens a single menu that changes any of the three.
fn target_control(
    conversation_id: &str,
    line: String,
    deferred: bool,
    enabled: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let selector = format!("dock-target-{conversation_id}");
    let click_id = conversation_id.to_owned();
    let key_id = conversation_id.to_owned();
    let bounds = Rc::new(Cell::new(Bounds::default()));
    let measured = bounds.clone();
    let key_bounds = bounds.clone();
    let tip = SharedString::from(if deferred {
        "Model, effort and route. This choice applies to the next message."
    } else {
        "Model, effort and route of this chat."
    });
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .relative()
        .min_w_0()
        .max_w(px(200.0))
        .h(px(20.0))
        .px(px(4.0))
        .rounded(px(5.0))
        .control_corners()
        .border_1()
        .border_color(if deferred {
            theme::accent().into()
        } else {
            gpui::transparent_black()
        })
        .flex()
        .items_center()
        .gap_1()
        .text_color(if enabled {
            theme::text_muted()
        } else {
            theme::text_subtle()
        })
        .hover(|style| style.bg(theme::surface_hover()))
        .focus_visible(|style| style.border_color(theme::accent()))
        .control_space(4., 0., theme::accent())
        .child(
            canvas(move |b, _, _| measured.set(b), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(div().min_w_0().truncate().child(if deferred {
            format!("Next: {line}")
        } else {
            line
        }))
        .tooltip(move |_, cx| cx.new(|_| Tooltip::new(tip.clone())).into())
        .when(enabled, |control| {
            control
                .cursor_pointer()
                .on_click(cx.listener(move |model, _, window, cx| {
                    model.open_conversation_target_menu(&click_id, bounds.get(), window, cx);
                    cx.stop_propagation();
                }))
                .on_key_down(
                    cx.listener(move |model, event: &gpui::KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space" | "down") {
                            model.open_conversation_target_menu(
                                &key_id,
                                key_bounds.get(),
                                window,
                                cx,
                            );
                            cx.stop_propagation();
                        }
                    }),
                )
        })
        .into_any_element()
}

/// The layer of the floating chat: its windows and the corner button.
pub(crate) fn dock(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> AnyElement {
    let dock = &model.companion_dock;
    let width = f32::from(window.viewport_size().width);
    let height = f32::from(window.viewport_size().height);
    let panel_open = !crate::context_rail::effective_collapsed(model, window, cx).0;
    let inset = if panel_open {
        px(2.0)
    } else {
        model.agent_dock_inset()
    };
    let persistence_failed = dock.persistence_error.is_some();
    let error = match (&dock.persistence_error, &dock.error) {
        (Some(persistence), Some(other)) => Some(format!("{persistence}\n{other}")),
        (Some(persistence), None) => Some(persistence.clone()),
        (None, other) => other.clone(),
    };
    if gives_way_to_dialog(model, panel_open) {
        return div().into_any_element();
    }
    let visible = dock.visible_windows(width);
    let shown_main = dock.open && !dock.collapsed;
    let drag = dock.drag.clone();
    // The layer spans the window to place its parts from the edges. It takes no focus itself:
    // a focusable element this large would take the focus of every click under it.
    let mut layer = div()
        .id("companion-dock-layer")
        .absolute()
        .top_0()
        .left_0()
        .w(px(width))
        .h(px(height));

    // The windows, measured from the app window's right and bottom edges.
    if shown_main {
        let main = visible.first().cloned();
        let frame = clamped(dock.frame, (width, height));
        layer = layer.child(float_window(model, main, frame, false, cx));
        if let Some(second) = visible.get(1).cloned() {
            let fallback = CompanionFrame {
                right: frame.right + frame.width as i32 + 10,
                ..frame
            };
            let second_frame = clamped(dock.second_frame.unwrap_or(fallback), (width, height));
            layer = layer.child(float_window(model, Some(second), second_frame, true, cx));
        }
    }

    // Without the panel the corner is the canvas's: it rests above the zoom controls there.
    let over_zoom = !panel_open
        && model.active_view() == AppView::Agents
        && model.pipelines_v4.active_tab == crate::pipelines_v4::PipelinesTab::Canvas;
    // What the app just did, and what could not be saved, above the corner button.
    let mut corner = div()
        .debug_selector(|| "companion-dock".into())
        .absolute()
        .right(if panel_open { px(18.0) } else { px(12.0) })
        .bottom(if panel_open {
            px(35.0 + (crate::context_rail::COMPANION_STRIP - LAUNCHER_HEIGHT) / 2.0) + inset
        } else {
            px(if over_zoom { 86.0 } else { 38.0 }) + inset
        })
        .max_w(px((width - 24.0).max(100.0)))
        .flex()
        .flex_col()
        .items_end()
        .gap_2();
    if let Some(fix_card) =
        crate::sky_view::companion_fix_card(model, "dock", cx).filter(|_| shown_main)
    {
        corner = corner.child(div().w(px(360.0)).max_w_full().occlude().child(fix_card));
    }
    if let Some(notice) = model.companion.notice.clone() {
        corner = corner.child(
            div()
                .debug_selector(|| "companion-notice".into())
                .max_w(px(360.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(9.0))
                .control_corners()
                .border_1()
                .border_color(theme::border_strong())
                .control_edge(None)
                .bg(theme::surface_raised())
                .shadow(theme::floating_shadow())
                .text_size(px(12.0))
                .child(notice),
        );
    }
    if let Some(error) = error {
        corner = corner.child(
            div()
                .max_w(px(360.0))
                .p_2()
                .rounded_md()
                .control_corners()
                .bg(theme::surface())
                .border_1()
                .border_color(theme::danger())
                .control_edge(None)
                .text_xs()
                .text_color(theme::danger())
                .occlude()
                .child(error)
                .when(persistence_failed, |panel| {
                    panel.child(button(
                        "dock-retry-save",
                        "Retry save",
                        true,
                        cx,
                        |model, cx| model.retry_companion_persistence(cx),
                    ))
                }),
        );
    }
    // Hidden while the window is open, as in the prototype; the minimized bar brings it back.
    if !shown_main {
        corner = corner.child(launcher(model, cx));
    }
    layer = layer.child(corner);

    // While something is being dragged, the pointer is followed over the whole window.
    if let Some(drag) = drag {
        layer = layer.child(drag_layer(model, drag, (width, height), cx));
    }

    // What holds the Companion's focus and keys has no area of its own.
    let root = div()
        .id("companion-dock")
        .absolute()
        .top_0()
        .left_0()
        .size_0()
        .key_context("CompanionDock")
        .when_some(dock.focus.clone(), |root, focus| root.track_focus(&focus))
        .child(layer);

    // A dialog covers the Companion too, and keeps its own buttons in reach.
    if model.command_palette.open || model.settings_modal.open || canvas_dialog(model) {
        return root.into_any_element();
    }
    deferred(root).with_priority(12).into_any_element()
}

fn canvas_dialog(model: &AppModel) -> bool {
    model.active_view() == AppView::Agents && model.pipelines_v4.has_dialog()
}

/// Without the right panel the button rests on the canvas, where the dialogs have their own
/// buttons: it leaves until the dialog closes. A review covers the panel too, and has its own way
/// to the Companion.
pub(crate) fn gives_way_to_dialog(model: &AppModel, panel_open: bool) -> bool {
    !model.companion_dock.open
        && (model.checkpoint_review.is_some() || canvas_dialog(model) && !panel_open)
}

const LAUNCHER_HEIGHT: f32 = 30.0;

/// The way to the Companion from every screen: closed, replying, with a reply to read, or the
/// bar of the minimized chat (`QC7`).
fn launcher(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let dock = &model.companion_dock;
    let minimized = dock.open && dock.collapsed && !dock.windows.is_empty();
    let replying = dock.windows.iter().any(|item| {
        item.conversation_id
            .as_ref()
            .is_some_and(|id| model.chat.read(cx).is_streaming(id))
    }) || model
        .companion
        .conversations
        .iter()
        .any(|item| item.replying);
    // On the Companion itself the list beside has the dot, and the corner is the composer's.
    let unread = model.active_view() != AppView::Chat
        && model.companion.conversations.iter().any(|item| item.unread);
    let decisions = dock.pending.len();
    let status = if replying {
        Some(("replying", theme::text_muted()))
    } else if unread {
        Some(("new reply", theme::accent()))
    } else {
        None
    };
    let label = if minimized {
        format!(
            "Companion \u{b7} {}",
            companion_reading::plural(dock.windows.len(), "conversation", "conversations")
        )
    } else if decisions > 0 {
        format!("Companion \u{b7} {decisions}")
    } else {
        "Companion".to_owned()
    };
    div()
        .id("dock-launcher")
        .debug_selector(|| "dock-launcher".into())
        .tab_index(0)
        .h(px(LAUNCHER_HEIGHT))
        .px(px(12.0))
        .when(minimized, |bar| bar.min_w(px(240.0)).pr(px(8.0)))
        .rounded(px(9.0))
        .control_corners()
        .border_1()
        .border_color(theme::border_strong())
        .bg(theme::surface_raised())
        .shadow(theme::card_shadow())
        .flex()
        .items_center()
        .gap(px(7.0))
        .text_size(px(12.5))
        .text_color(theme::text())
        .cursor_pointer()
        .occlude()
        .hover(|style| style.border_color(theme::accent()))
        .focus_visible(|style| style.border_color(theme::accent()))
        .control_insets(
            12.0,
            if minimized { 8.0 } else { 12.0 },
            0.0,
            theme::accent(),
        )
        .on_click(cx.listener(|model, _, _, cx| {
            model.toggle_companion_dock(cx);
            cx.stop_propagation();
        }))
        .child(
            div()
                .debug_selector(|| "companion-launcher-dot".into())
                .child(companion_dot(8.0)),
        )
        .child(label)
        .when_some(status, |button, (text, color)| {
            button.child(
                div()
                    .debug_selector(|| "companion-launcher-status".into())
                    .text_size(px(12.0))
                    .text_color(theme::words(color))
                    .child(text),
            )
        })
        .when(minimized, |button| {
            button.child(div().flex_1()).child(
                div()
                    .debug_selector(|| "companion-launcher-chevron".into())
                    .child(icon(Icon::ChevronUp, px(13.0), theme::text_muted())),
            )
        })
        .into_any_element()
}

/// Follows the pointer while a window moves, grows, or a bubble is pulled out.
fn drag_layer(
    model: &AppModel,
    drag: FloatDrag,
    viewport: (f32, f32),
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let ghost = match &drag {
        FloatDrag::Bubble { key, from, at } => {
            let moved = (at.0 - from.0).abs() + (at.1 - from.1).abs() > 6.0;
            moved.then(|| {
                let label = model
                    .companion_dock
                    .windows
                    .iter()
                    .find(|item| &item.key == key)
                    .map(|item| bubble_label(model, item, cx))
                    .unwrap_or_default();
                div()
                    .absolute()
                    .left(px(at.0 + 6.0))
                    .top(px(at.1 + 6.0))
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(14.0))
                    .border_1()
                    .border_color(theme::accent())
                    .bg(theme::surface())
                    .shadow(theme::floating_shadow())
                    .flex()
                    .items_center()
                    .text_size(px(12.0))
                    .child(label)
            })
        }
        _ => None,
    };
    div()
        .id("companion-drag")
        .debug_selector(|| "companion-drag".into())
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .occlude()
        .on_mouse_move(cx.listener(move |model, event: &MouseMoveEvent, _, cx| {
            model.drag_companion_to(
                (f32::from(event.position.x), f32::from(event.position.y)),
                viewport,
                event.pressed_button,
                cx,
            );
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |model, event: &MouseUpEvent, _, cx| {
                model.drop_companion_drag(
                    (f32::from(event.position.x), f32::from(event.position.y)),
                    viewport,
                    cx,
                );
            }),
        )
        .children(ghost)
        .into_any_element()
}

fn title_for(model: &AppModel, item: &DockWindow, cx: &Context<AppModel>) -> String {
    item.decision_id
        .as_ref()
        .and_then(|id| {
            model
                .companion_dock
                .pending
                .iter()
                .find(|decision| &decision.id == id)
                .map(|decision| decision.title.clone())
        })
        .or_else(|| {
            item.conversation_id
                .as_ref()
                .and_then(|id| model.companion_title(id, cx))
        })
        .unwrap_or_else(|| "Companion".into())
}

/// What a bubble says: what is attached, or the start of the title.
fn bubble_label(model: &AppModel, item: &DockWindow, cx: &Context<AppModel>) -> String {
    let attached = item
        .conversation_id
        .as_ref()
        .and_then(|id| model.companion.summary(id))
        .and_then(|summary| summary.attachments.first())
        .map(|attachment| {
            attachment
                .label
                .split(" \u{b7} ")
                .next()
                .unwrap_or_default()
                .to_owned()
        });
    attached.unwrap_or_else(|| title_for(model, item, cx).chars().take(20).collect())
}

fn bubbles(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let dock = &model.companion_dock;
    let active = dock.active.clone();
    let mut row = div()
        .debug_selector(|| "companion-bubbles".into())
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(5.0))
        .px(px(8.0))
        .py(px(6.0))
        .divider(Side::Bottom)
        .overflow_hidden();
    for item in &dock.windows {
        if Some(&item.key) == dock.second.as_ref() {
            continue;
        }
        let shown = active.as_deref() == Some(item.key.as_str());
        let unread = item
            .conversation_id
            .as_ref()
            .and_then(|id| model.companion.summary(id))
            .is_some_and(|summary| summary.unread);
        let replying = item
            .conversation_id
            .as_ref()
            .is_some_and(|id| model.chat.read(cx).is_streaming(id));
        let glyph = item
            .conversation_id
            .as_ref()
            .and_then(|id| model.companion.summary(id))
            .and_then(|summary| summary.attachments.first())
            .map_or(
                if item.decision_id.is_some() {
                    Icon::Flag
                } else {
                    Icon::MessageSquare
                },
                |attachment| companion_reading::attachment_icon(attachment.kind),
            );
        let label = bubble_label(model, item, cx);
        let key = item.key.clone();
        let pulled = item.key.clone();
        let selector = format!("companion-bubble:{key}");
        row =
            row.child(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .tab_index(0)
                    .relative()
                    .h(px(26.0))
                    .min_w_0()
                    .max_w(px(150.0))
                    .pl(px(4.0))
                    .pr(px(9.0))
                    .rounded(px(13.0))
                    .border_1()
                    .border_color(if shown {
                        theme::accent()
                    } else {
                        theme::border_strong()
                    })
                    .bg(if shown {
                        theme::accent_soft()
                    } else {
                        theme::surface_raised()
                    })
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.5))
                    .text_color(if shown {
                        theme::text()
                    } else {
                        theme::text_muted()
                    })
                    .cursor_pointer()
                    .hover(|style| style.text_color(theme::text()))
                    .focus_visible(|style| style.border_color(theme::accent()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                            let at = (f32::from(event.position.x), f32::from(event.position.y));
                            model.companion_dock.drag = Some(FloatDrag::Bubble {
                                key: pulled.clone(),
                                from: at,
                                at,
                            });
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.show_companion_bubble(key.clone(), cx)
                    }))
                    .child(
                        div()
                            .flex_shrink_0()
                            .size(px(19.0))
                            .rounded_full()
                            .bg(theme::surface())
                            .when(replying, |circle| {
                                circle.border_2().border_color(theme::running())
                            })
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(
                                glyph,
                                px(11.0),
                                if shown {
                                    theme::accent()
                                } else {
                                    theme::text_muted()
                                },
                            )),
                    )
                    .child(div().min_w_0().truncate().child(label))
                    .when(unread, |bubble| {
                        bubble.child(
                            div()
                                .absolute()
                                .top(px(-2.0))
                                .right(px(-2.0))
                                .size(px(9.0))
                                .rounded_full()
                                .border_2()
                                .border_color(theme::surface())
                                .bg(theme::accent()),
                        )
                    }),
            );
    }
    row.child(div().flex_1())
        .child(crate::widgets::info_tip(
            "companion-bubbles-info",
            "Up to four conversations. A fifth sends the oldest one back to the tab. Drag a bubble out for a second window.",
        ))
        .into_any_element()
}

/// One floating window: its title, the bubbles, the conversation and the composer.
fn float_window(
    model: &AppModel,
    item: Option<DockWindow>,
    frame: CompanionFrame,
    second: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let dock = &model.companion_dock;
    let key = item
        .as_ref()
        .map_or_else(|| "new".to_owned(), |item| item.key.clone());
    let title = item
        .as_ref()
        .map_or_else(|| "Companion".to_owned(), |item| title_for(model, item, cx));
    let replying = item
        .as_ref()
        .and_then(|item| item.conversation_id.as_ref())
        .is_some_and(|id| model.chat.read(cx).is_streaming(id));
    let minimize = key.clone();
    let close = key.clone();
    let expand = item.as_ref().and_then(|item| item.conversation_id.clone());
    let bubble_row = !second
        && dock
            .windows
            .iter()
            .filter(|window| Some(&window.key) != dock.second.as_ref())
            .count()
            > 1;
    let header = div()
        .id(SharedString::from(format!("companion-float-head:{key}")))
        .debug_selector({
            let key = key.clone();
            move || format!("companion-float-head:{key}")
        })
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .h(px(42.0))
        .pl(px(14.0))
        .pr(px(6.0))
        .divider(Side::Bottom)
        .cursor_move()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                let at = (f32::from(event.position.x), f32::from(event.position.y));
                model.companion_dock.drag = Some(FloatDrag::Move {
                    second,
                    from: at,
                    frame,
                });
                cx.notify();
            }),
        )
        .child(companion_dot(9.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.0))
                .font_weight(theme::strong())
                .child(title),
        )
        .when(replying, |header| {
            header.child(
                div()
                    .debug_selector(|| "companion-float-replying".into())
                    .text_size(px(11.0))
                    .text_color(theme::running())
                    .child("replying"),
            )
        })
        .when(!second, |header| {
            header.child(head_button(
                "companion-float-new".into(),
                Icon::Plus,
                "New conversation",
                cx,
                |model, cx| model.new_companion_chat(cx),
            ))
        })
        .when(second, |header| {
            header.child(head_button(
                "companion-float-join".into(),
                Icon::Layers,
                "Back into the row of bubbles",
                cx,
                |model, cx| model.dock_companion_second(cx),
            ))
        })
        .when_some(expand, |header, conversation| {
            header.child(head_button(
                format!("dock-expand-{conversation}"),
                Icon::Maximize,
                "Open in tab",
                cx,
                move |model, cx| model.expand_companion_chat(conversation.clone(), cx),
            ))
        })
        .child(head_button(
            format!("dock-minimize-{key}"),
            Icon::Minus,
            "Minimize",
            cx,
            move |model, cx| model.close_companion_topic(minimize.clone(), true, cx),
        ))
        .child(head_button(
            format!("dock-close-{key}"),
            Icon::X,
            "Close. Nothing is deleted and a reply goes on.",
            cx,
            move |model, cx| {
                if second {
                    model.close_companion_topic(close.clone(), false, cx)
                } else {
                    model.close_companion_window(cx)
                }
            },
        ));
    let selector = format!("dock-topic-{key}");
    let mut panel = div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .when_some(dock.focus.clone(), |panel, focus| {
            panel.on_mouse_down(MouseButton::Left, move |_, window, _| {
                if !window.default_prevented() {
                    window.focus(&focus);
                    window.prevent_default();
                }
            })
        })
        .absolute()
        .right(px(frame.right as f32))
        .bottom(px(frame.bottom as f32))
        .w(px(frame.width as f32))
        .h(px(frame.height as f32))
        .min_h_0()
        .flex()
        .flex_col()
        .occlude()
        .overflow_hidden()
        .map(crate::sheet::look)
        .child(header)
        .when(bubble_row, |panel| panel.child(bubbles(model, cx)));
    panel = match item {
        Some(item) => window_body(model, panel, item, cx),
        None => panel.child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child("Ask about any execution, agent or project.")
                .child(button(
                    "dock-new-chat",
                    "New conversation",
                    true,
                    cx,
                    |model, cx| model.new_companion_chat(cx),
                )),
        ),
    };
    // The top-left corner grows the window; the bottom-right one stays put.
    panel = panel.child(
        div()
            .id(SharedString::from(format!("companion-resize:{key}")))
            .debug_selector(|| "companion-resize".into())
            .absolute()
            .top_0()
            .left_0()
            .size(px(14.0))
            .cursor(gpui::CursorStyle::ResizeUpLeftDownRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                    let at = (f32::from(event.position.x), f32::from(event.position.y));
                    model.companion_dock.drag = Some(FloatDrag::Resize {
                        second,
                        from: at,
                        frame,
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left(px(4.0))
                    .top(px(4.0))
                    .size(px(7.0))
                    .border_l_2()
                    .border_t_2()
                    .border_color(theme::border_strong()),
            ),
    );
    if crate::motion::reduced_motion() {
        return panel.into_any_element();
    }
    panel
        .with_animation(
            SharedString::from(format!("companion-open:{key}:{second}")),
            gpui::Animation::new(std::time::Duration::from_millis(220))
                .with_easing(crate::motion::ease_page),
            |panel, progress| panel.opacity(0.35 + 0.65 * progress),
        )
        .into_any_element()
}

fn window_body(
    model: &AppModel,
    mut panel: gpui::Stateful<gpui::Div>,
    item: DockWindow,
    cx: &mut Context<AppModel>,
) -> gpui::Stateful<gpui::Div> {
    let key = item.key.clone();
    let decision = item
        .decision_id
        .as_ref()
        .and_then(|id| {
            model
                .companion_dock
                .pending
                .iter()
                .find(|decision| &decision.id == id)
        })
        .cloned();
    let mut scroll = div()
        .id(SharedString::from(format!("dock-scroll-{key}")))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(12.0))
        .pt(px(8.0))
        .pb(px(10.0))
        .flex()
        .flex_col()
        .gap(px(12.0));
    if let Some((handle, _)) = item
        .conversation_id
        .as_ref()
        .and_then(|id| model.companion.float_scrolls.get(id))
    {
        scroll = scroll.track_scroll(handle);
    }
    if let Some(id) = &item.conversation_id {
        let attached = companion_reading::attachments(model, id, Surface::Float, cx);
        if !attached.is_empty() {
            // Across the whole sheet, against the line under the title.
            scroll = scroll.child(
                div()
                    .flex_shrink_0()
                    .mx(px(-12.0))
                    .mt(px(-8.0))
                    .flex()
                    .flex_col()
                    .children(attached),
            );
        }
    }
    if let Some(decision) = decision {
        scroll = scroll.child(decision_card(
            model,
            &decision,
            item.conversation_id.as_deref(),
            cx,
        ));
    } else if item.decision_id.is_some() {
        scroll = scroll.child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child("This decision has been resolved. Conversation history is preserved."),
        );
    }
    let Some(id) = &item.conversation_id else {
        panel = panel.child(scroll);
        if let Some(id) = item.decision_id {
            panel = panel.child(div().p_2().child(button(
                format!("dock-help-{id}"),
                "Ask Companion",
                true,
                cx,
                move |model, cx| model.ask_companion_about_decision(id.clone(), cx),
            )));
        }
        return panel;
    };
    let empty_conversation = model.chat.read(cx).messages_for(id).is_empty();
    scroll = scroll
        .children(companion_reading::messages(model, id, Surface::Float, cx))
        .children(
            empty_conversation
                .then(|| companion_reading::suggestions(model, id, cx))
                .flatten(),
        )
        .children(companion_reading::shortcuts(model, id, Surface::Float, cx));
    let chat = model.chat.read(cx);
    let streaming = chat.is_streaming(id);
    let busy = chat.is_busy(id);
    // Messages written here while it replied (PD11); the tab orders and removes them.
    let queued = chat.queued(id).len();
    let error = chat.error_for(id).map(|error| error.presentable());
    let accepted = model.companion.settings.disclosed || chat.disclosure_accepted_for(id);
    let conversation = chat.record(id);
    let available = conversation.is_some_and(|conversation| conversation.connection_available);
    // A target chosen during a reply is shown at once and applied when the reply ends.
    let target_deferred = chat.target_deferred_for(id);
    let target_line = if target_deferred {
        chat.shown_target(id)
            .map(|target| crate::chat_view::target_request_line(chat, &target))
    } else {
        conversation.map(crate::chat_view::conversation_target_line)
    }
    .unwrap_or_default();
    let target_known = conversation.is_some();
    let retargeting = chat.is_retargeting(id);
    let in_full_chat = model.active_view() == AppView::Chat
        && model.companion.selected.as_deref() == Some(id.as_str())
        && !model.floating(id);
    if let Some(error) = error {
        scroll = scroll.child(div().text_xs().text_color(theme::danger()).child(error));
    }
    panel = panel.child(scroll);
    if in_full_chat {
        let id = id.clone();
        return panel.child(div().p_2().child(button(
            format!("dock-continue-{id}"),
            "Continue in the tab",
            true,
            cx,
            move |model, cx| model.expand_companion_chat(id.clone(), cx),
        )));
    }
    let Some(input) = model.chat_composer_for(id) else {
        return panel;
    };
    let empty = input.read(cx).value().trim().is_empty();
    let send_id = id.clone();
    let cancel_id = id.clone();
    let target = target_control(id, target_line, target_deferred, target_known && !busy, cx);
    let line = companion_reading::reach_line(model, id, target, Surface::Float, cx);
    let disclosure = companion_reading::disclosure(model, id, cx);
    let send_input = input.clone();
    let can_send = !empty && accepted && (!busy || retargeting || streaming) && available;
    let selector = format!("dock-composer-{id}");
    panel.child(
        div()
            .debug_selector(move || selector.clone())
            .flex_shrink_0()
            .px(px(10.0))
            .pt(px(8.0))
            .pb(px(9.0))
            .divider(Side::Top)
            .when(queued > 0, |composer| {
                let selector = format!("dock-queued-{id}");
                composer.child(
                    div()
                        .debug_selector(move || selector.clone())
                        .mb_1()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(format!(
                            "{queued} queued \u{b7} they leave one per reply. Open in tab to reorder or remove them."
                        )),
                )
            })
            .children(disclosure)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().child(input.clone()))
                    // Stopping stays in reach while the next message is written.
                    .when(streaming, |row| {
                        row.child(companion_reading::send_button(
                            format!("dock-cancel-{id}"),
                            true,
                            true,
                            34.0,
                            cx,
                            move |model, cx| model.cancel_chat_turn_for(cancel_id.clone(), cx),
                        ))
                    })
                    .when(!streaming || !empty, |row| {
                        row.child(companion_reading::send_button(
                            format!("dock-send-{id}"),
                            false,
                            can_send,
                            34.0,
                            cx,
                            move |model, cx| {
                                let content = send_input.read(cx).value().to_owned();
                                if streaming {
                                    model.queue_chat_message(
                                        send_id.clone(),
                                        content,
                                        Some(send_input.clone()),
                                        cx,
                                    );
                                } else {
                                    model.send_chat_message_to(send_id.clone(), content, cx);
                                }
                            },
                        ))
                    }),
            )
            .child(line.mt(px(5.0))),
    )
}

fn decision_card(
    model: &AppModel,
    decision: &PendingDecision,
    conversation: Option<&str>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    if decision.forge_questions.is_some() {
        return crate::companion_forge::question_card(model, decision, conversation, cx);
    }
    if decision.kind == ikore_core::orchestration::decisions::PendingDecisionKind::CliFallback {
        let (fallback, cancel_armed, busy) = {
            let agents = model.agents.read(cx);
            (
                agents
                    .fallbacks
                    .iter()
                    .find(|fallback| {
                        Some(&fallback.checkpoint_id) == decision.checkpoint_id.as_ref()
                    })
                    .cloned(),
                agents.pending_fallback_cancel.clone(),
                agents.busy,
            )
        };
        if let Some(fallback) = fallback {
            return crate::agents_view::fallback_panel(
                &fallback,
                cancel_armed.as_deref() == Some(fallback.checkpoint_id.as_str()),
                busy,
                cx,
            );
        }
    }
    let mut card = div()
        .mx(px(-12.0))
        .px(px(14.0))
        .py(px(8.0))
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_weight(theme::strong())
                .child("Host decision"),
        )
        .child(div().text_sm().child(decision.description.clone()));
    if let Some(scope) = model
        .pulsations
        .read(cx)
        .failure_checkpoints
        .iter()
        .find(|checkpoint| Some(&checkpoint.checkpoint_id) == decision.checkpoint_id.as_ref())
        .and_then(|checkpoint| checkpoint.scope_request.as_ref())
    {
        card = card.child(crate::scope_request_view::scope_request_card(scope));
    }
    if let Some(set) = &decision.question_set {
        for question in &set.questions {
            let key = format!("answer:{}:{}", decision.id, question.id);
            card = card.child(div().text_xs().child(question.question.clone()));
            if model
                .companion_dock
                .form_draft_is_stale(&key, decision.state_version)
            {
                card = card.child(stale_draft_warning(&key));
            }
            if let Some(input) = model.companion_dock.forms.get(&key) {
                card = card.child(input.clone());
            }
            if let Some(conversation) = conversation {
                let conversation = conversation.to_owned();
                card = card.child(button(
                    format!("dock-use-{key}"),
                    "Use latest reply as draft",
                    true,
                    cx,
                    move |model, cx| model.use_companion_answer(&conversation, &key, cx),
                ));
            }
        }
    }
    let feedback_key = format!("feedback:{}", decision.id);
    if let Some(input) = model.companion_dock.forms.get(&feedback_key)
        && decision.question_set.is_none()
    {
        if model
            .companion_dock
            .form_draft_is_stale(&feedback_key, decision.state_version)
        {
            card = card.child(stale_draft_warning(&feedback_key));
        }
        card = card.child(input.clone());
    }
    let busy = model.companion_dock.action_busy.contains(&decision.id);
    let mut actions = div().flex().flex_wrap().gap_1();
    for action in &decision.actions {
        let (label, verb) = match action {
            PendingDecisionAction::Approve => ("Approve", Some("approve")),
            PendingDecisionAction::RequestRevision => ("Request changes", Some("revision")),
            PendingDecisionAction::Reject => ("Reject", Some("reject")),
            PendingDecisionAction::AnswerQuestions => ("Submit answers", Some("answer")),
            PendingDecisionAction::Retry => ("Retry", Some("retry")),
            PendingDecisionAction::ContinueAnyway => ("Continue anyway", Some("continue_anyway")),
            PendingDecisionAction::RetryVerifier => ("Retry verifier", Some("retry_verifier")),
            PendingDecisionAction::SkipVerifier => ("Skip verifier", Some("skip_verifier")),
            PendingDecisionAction::Abort => ("Abort", Some("abort")),
            PendingDecisionAction::GrantScope => ("Grant and retry", Some("grant")),
            PendingDecisionAction::OpenAgents => ("Open provider actions", None),
            PendingDecisionAction::OpenForge => ("Open Feature Forge", None),
            PendingDecisionAction::OpenDelivery => ("Open Delivery", None),
            PendingDecisionAction::OpenReconciliation => ("Open reconciliation", None),
            PendingDecisionAction::OpenFullReview => ("Open full review", None),
        };
        let decision = decision.clone();
        let confirming = verb.is_some_and(|verb| {
            model.companion_dock.confirming.as_deref() == Some(&format!("{}:{verb}", decision.id))
        });
        actions = actions.child(button(
            format!("dock-action-{}-{action:?}", decision.id),
            if confirming {
                format!("Confirm {label}")
            } else {
                label.into()
            },
            !busy,
            cx,
            move |model, cx| {
                if let Some(verb) = verb {
                    model.resolve_companion_decision(decision.clone(), verb, cx);
                } else {
                    model.open_companion_decision_detail(decision.clone(), cx);
                }
            },
        ));
    }
    // In the floating sheet: across it, without a box.
    crate::sheet::entry(theme::needs(), card.child(actions)).into_any_element()
}

fn stale_draft_warning(key: &str) -> AnyElement {
    let key = key.to_owned();
    div().debug_selector(move || format!("dock-stale-draft-{key}"))
        .text_xs().text_color(theme::words(theme::warning()))
        .child("This draft was written for an earlier decision. Review the current context before submitting.")
        .into_any_element()
}

/// Where a window goes when a bubble is dropped: its header under the pointer.
pub(crate) fn frame_at(point: (f32, f32), viewport: (f32, f32)) -> CompanionFrame {
    clamped(
        CompanionFrame {
            right: (viewport.0 - point.0 - FLOAT_WIDTH as f32 / 2.0) as i32,
            bottom: (viewport.1 - point.1 - 440.0) as i32,
            width: FLOAT_WIDTH,
            height: 460,
        },
        viewport,
    )
}

#[cfg(test)]
mod appearance_tests {
    use super::*;
    use crate::appearance::profiles::{self, Look, PROFILES};
    use crate::theme::{ThemeMode, ThemeTestGuard};
    use gpui::{Entity, Render, TestAppContext, Window};

    struct Bar(Entity<AppModel>);

    impl Render for Bar {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0
                .update(cx, |m, cx| div().p_4().child(launcher(m, cx)))
        }
    }

    #[gpui::test]
    fn appearance_minimized_launcher_preserves_asymmetric_right_inset(cx: &mut TestAppContext) {
        let _guard = ThemeTestGuard::new();
        let (bar, visual) = cx.add_window_view(|_, cx| {
            let model = cx.new(|cx| {
                let mut m = AppModel::new_for_test(cx);
                crate::companion_demo::seed(&mut m, 0, cx);
                m.companion_dock.open = true;
                m.companion_dock.collapsed = true;
                m.companion_dock
                    .windows
                    .push(crate::companion_dock::DockWindow {
                        key: "conv-1".into(),
                        conversation_id: Some("conv-1".into()),
                        decision_id: None,
                        minimized: false,
                    });
                m
            });
            Bar(model)
        });
        let looks = std::iter::once(Look {
            profile: &profiles::V4,
            mode: ThemeMode::Dark,
        })
        .chain(PROFILES.iter().map(|profile| Look {
            profile,
            mode: ThemeMode::Light,
        }));
        for look in looks {
            profiles::set_active(look);
            bar.update(visual, |_, cx| cx.notify());
            visual.run_until_parked();
            let bar_bounds = visual.debug_bounds("dock-launcher").unwrap();
            let dot = visual.debug_bounds("companion-launcher-dot").unwrap();
            let chevron = visual.debug_bounds("companion-launcher-chevron").unwrap();
            let left_gap = f32::from(dot.left() - bar_bounds.left());
            let right_gap = f32::from(bar_bounds.right() - chevron.right());
            assert!(
                (left_gap - right_gap - 4.0).abs() < 0.25,
                "{}: expected 4 px asymmetry (12 left vs 8 right), got left={left_gap}, right={right_gap}",
                look.label()
            );
        }
    }
}
