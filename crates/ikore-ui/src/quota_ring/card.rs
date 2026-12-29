//! The rings of the plan quota, at the left of the top line, and the card each one opens
//! (F28 4F). A click opens the card; another click on the ring, `Esc` or a click outside close it.
//! The pointer alone opens nothing and moves nothing (`F28-C4-4F-39`).

use chrono::Utc;
use gpui::{AnyElement, ClickEvent, Context, FontWeight, Window, deferred, div, prelude::*, px};
use ikore_core::terminals::CliBackend;

use super::draw::{RING, Ring};
use super::reading::{Centre, Reading, shows};
use super::rows;
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::appearance::profiles;
use crate::icons::Icon;
use crate::theme;

/// The button is a little larger than its ring: the halo and the mark of the focus go around it.
const BUTTON: f32 = RING + 6.0;
/// Between the rings themselves there are 8 px.
const GAP: f32 = 8.0 - (BUTTON - RING);
/// The first ring stands over the icon of Home, 37 px from the edge (`F28-C4-4F-20`).
const LEFT: f32 = 37.0 - BUTTON / 2.0;
const CARD_WIDTH: f32 = 348.0;

impl AppModel {
    fn quota_readings(&self) -> Vec<Reading> {
        let now = Utc::now();
        self.quota
            .overview
            .iter()
            .flat_map(|overview| &overview.backends)
            .filter(|quota| shows(quota))
            .map(|quota| Reading::new(quota, &self.quota.account(quota.backend), now))
            .collect()
    }

    pub(crate) fn open_quota_card(&mut self, backend: CliBackend, cx: &mut Context<Self>) {
        self.quota.card = Some(backend);
        cx.notify();
    }

    fn quota_ring_clicked(
        &mut self,
        backend: CliBackend,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keyboard = matches!(event, ClickEvent::Keyboard(_));
        // The press of a pointer is outside the card and already closed it.
        let was_open = if keyboard {
            self.quota.card == Some(backend)
        } else {
            self.quota.pressed_open
        };
        if was_open {
            self.close_quota_card(window, cx);
            return;
        }
        self.close_dropdown(cx);
        self.notifications.history_open = false;
        self.quota.return_focus = window.focused(cx);
        self.open_quota_card(backend, cx);
        if keyboard {
            self.quota
                .focus
                .get_or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true))
                .focus(window);
        }
    }

    /// Closes the card and gives the focus back to the ring, if the card had it.
    pub(crate) fn close_quota_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quota.card = None;
        let back = self.quota.return_focus.take();
        let inside = self
            .quota
            .panel
            .as_ref()
            .is_some_and(|panel| panel.contains_focused(window, cx));
        if let Some(back) = back.filter(|_| inside) {
            back.focus(window);
        }
        cx.notify();
    }
}

fn name(backend: CliBackend) -> &'static str {
    match backend {
        CliBackend::Claude => "Claude Code",
        other => other.label(),
    }
}

/// The ring with what its centre says. The `first` time it has numbers, it comes down to them.
pub(super) fn face(id: String, reading: &Reading, side: f32, first: bool) -> gpui::Div {
    let rings = reading.rings();
    let single = rings.len() == 1;
    let left = rings
        .iter()
        .map(|bar| bar.left.unwrap_or(0.0) as f32)
        .collect();
    let scale = side / RING;
    let warn_ink = theme::words(theme::warning());
    let centre = match reading.centre() {
        Centre::Empty => None,
        Centre::Count(count) => Some(
            div()
                .text_size(px(if single { 13.0 } else { 10.0 } * scale))
                .font_weight(FontWeight::BOLD)
                .text_color(warn_ink)
                .child(count)
                .into_any_element(),
        ),
        Centre::Clock => Some(
            gpui::svg()
                .path("ring/clock.svg")
                .size(px(if single { RING * 1.35 } else { RING } * scale))
                .flex_shrink_0()
                .text_color(warn_ink)
                .into_any_element(),
        ),
        Centre::Dot => Some(
            div()
                .size(px(6.0 * scale))
                .rounded_full()
                .bg(warn_ink)
                .into_any_element(),
        ),
    };
    div()
        .relative()
        .size(px(side))
        .flex_shrink_0()
        .child(
            Ring::new(id, reading.backend, left, reading.stale)
                .side(side)
                .first(first),
        )
        .children(centre.map(|centre| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(centre)
        }))
        .when(reading.notice, |ring| {
            ring.child(
                div()
                    .absolute()
                    .top(px(0.3 * scale))
                    .right(px(0.3 * scale))
                    .size(px(9.0 * scale))
                    .rounded_full()
                    .bg(theme::canvas())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size(px(5.5 * scale))
                            .rounded_full()
                            .bg(theme::accent()),
                    ),
            )
        })
}

/// The rings, over the rail.
pub(crate) fn rings(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let readings = model.quota_readings();
    if readings.is_empty() {
        return None;
    }
    let row = readings.into_iter().map(|reading| {
        let backend = reading.backend;
        let id = format!("quota-ring:{}", backend.as_str());
        let selector = id.clone();
        let open = model.quota.card == Some(backend);
        let first = !reading.rings().is_empty() && model.quota.greeted.borrow_mut().insert(backend);
        let halo = theme::rail_marker_bg();
        let v4 = profiles::active().is_v4();
        div()
            .id(gpui::SharedString::from(id.clone()))
            .debug_selector(move || selector.clone())
            .size(px(BUTTON))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border(px(1.5))
            .border_color(gpui::transparent_black())
            .cursor_pointer()
            .tab_index(0)
            .when(open, |ring| ring.bg(halo))
            .hover(|ring| ring.bg(halo))
            .focus_visible(move |ring| {
                if v4 {
                    ring.border_color(theme::accent())
                } else {
                    ring.border_2().border_color(theme::accent())
                }
            })
            // Before the card takes the same press as one outside of it, and closes.
            .capture_any_mouse_down(cx.listener(move |model, _, _, _| {
                model.quota.pressed_open = model.quota.card == Some(backend);
            }))
            .on_click(cx.listener(move |model, event: &ClickEvent, window, cx| {
                model.quota_ring_clicked(backend, event, window, cx);
            }))
            .child(face(format!("{id}:bars"), &reading, RING, first))
    });
    Some(
        div()
            .debug_selector(|| "quota-rings".into())
            .flex_shrink_0()
            // The top line already keeps 12 px.
            .ml(px(LEFT - 12.0))
            .flex()
            .items_center()
            .gap(px(GAP))
            .children(row)
            .into_any_element(),
    )
}

/// The card of the ring that was clicked.
pub(crate) fn card(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let open = model.quota.card?;
    let covered = model.active_dropdown.is_some()
        || model.forge.new_open
        || model.settings_modal.open
        || model.command_palette.open
        || model.notifications.history_open;
    let readings = model.quota_readings();
    let place = readings.iter().position(|reading| reading.backend == open);
    let (Some(place), false) = (place, covered) else {
        model.quota.card = None;
        return None;
    };
    let reading = &readings[place];
    let backend = reading.backend;
    let now = Utc::now();
    let viewport = window.viewport_size();
    let top = crate::notifications::overlay_top();
    let width = px(CARD_WIDTH).min(viewport.width - px(24.0));
    let left = px(LEFT + place as f32 * (BUTTON + GAP))
        .min(viewport.width - width - px(12.0))
        .max(px(12.0));
    let panel = model
        .quota
        .panel
        .get_or_insert_with(|| cx.focus_handle())
        .clone();
    let first = model
        .quota
        .focus
        .get_or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true))
        .clone();
    let loading = model.quota.loading;

    let mut aside = Vec::new();
    aside.extend(reading.plan.clone());
    aside.extend(
        reading
            .account
            .as_ref()
            .map(|account| format!("account “{account}”")),
    );
    let refresh = crate::widgets::icon_button_div(
        "quota-refresh",
        Icon::RotateCw,
        if loading {
            "Reading…"
        } else {
            "Read again now"
        },
        false,
        None,
        !loading,
        cx,
        |model, _, cx| model.refresh_quota(true, cx),
    )
    .track_focus(&first);
    let head = div()
        .flex_shrink_0()
        .h(px(42.0))
        .pl(px(16.0))
        .pr(px(8.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(13.5))
                .font_weight(theme::strong())
                .child(name(backend)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child(aside.join(" · ")),
        )
        .when(!reading.bars.is_empty(), |head| {
            head.child(crate::widgets::info_tip(
                "quota-info",
                "A bar is what is still left. The mark on it is how much would be left now if the \
                 plan were spent evenly until the reset.",
            ))
        })
        .child(refresh);
    let part = || {
        div()
            .flex_shrink_0()
            .px(px(16.0))
            .py(px(12.0))
            .divider(Side::Top)
    };
    let notice = model
        .quota
        .backend(backend)
        .and_then(|quota| quota.disclosure.clone());
    let mut body = div()
        .id("quota-card-body")
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col();
    if let Some(disclosure) = &notice {
        body = body.child(part().child(crate::quota_bar::disclosure_banner(disclosure, cx)));
    }
    body = body.children(
        rows::parts(
            &format!("quota-card:{}", backend.as_str()),
            reading,
            now,
            true,
        )
        .into_iter()
        .map(|content| part().child(content)),
    );
    let mut said = Vec::new();
    if let Some(at) = reading.observed_at {
        let age = crate::quota_bar::updated(at, now);
        said.push(if reading.stale {
            format!("Stale · {age}")
        } else {
            age
        });
    }
    said.extend(reading.source.map(str::to_owned));
    let v4 = profiles::active().is_v4();
    let foot = div()
        .flex_shrink_0()
        .min_h(px(34.0))
        .px(px(16.0))
        .py(px(6.0))
        .divider(Side::Top)
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(px(11.5))
        .text_color(theme::text_subtle())
        .child(div().flex_1().min_w_0().truncate().child(said.join(" · ")))
        .child(
            div()
                .id("quota-connections")
                .debug_selector(|| "quota-connections".into())
                .flex_shrink_0()
                .cursor_pointer()
                .tab_index(0)
                .text_color(theme::text_muted())
                .hover(|link| link.text_color(theme::text()))
                .when(v4, |link| {
                    link.focus_visible(|link| link.text_color(theme::accent()))
                })
                .when(!v4, |link| {
                    link.mx(px(-5.0))
                        .my(px(-3.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .rounded_sm()
                        .control_corners()
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .focus_visible(|link| {
                            link.bg(theme::accent_soft())
                                .border_2()
                                .border_color(theme::accent())
                                .px(px(3.0))
                                .py(px(1.0))
                        })
                })
                .on_click(cx.listener(|model, _, window, cx| {
                    model.close_quota_card(window, cx);
                    model.open_settings(Some(crate::settings::SettingsPage::Connections), cx);
                }))
                .child("Connections"),
        );
    let sheet = crate::sheet::look(div())
        .debug_selector(|| "quota-card".into())
        .track_focus(&panel)
        .w(width)
        .max_h((viewport.height - top - px(40.0)).max(px(120.0)))
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down_out(cx.listener(|model, _, window, cx| {
            model.close_quota_card(window, cx);
        }))
        .on_key_down(
            cx.listener(|model, event: &gpui::KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    model.close_quota_card(window, cx);
                    cx.stop_propagation();
                }
            }),
        )
        .child(head)
        .child(body)
        .child(foot);
    let sheet = div()
        .occlude()
        .child(crate::sheet::arrive("quota-card-arrives", sheet));
    Some(
        deferred(div().absolute().top(top).left(left).child(sheet))
            .with_priority(15)
            .into_any_element(),
    )
}
