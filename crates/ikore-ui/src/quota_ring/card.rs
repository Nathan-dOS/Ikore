//! The rings of the plan quota, at the left of the top line, and the card each one opens
//! (F28 4F). Hovering opens the card, a click keeps it, and `Esc`, a click outside or another click
//! on the ring close it.

use std::time::Duration;

use chrono::Utc;
use gpui::{AnyElement, ClickEvent, Context, FontWeight, Window, deferred, div, prelude::*, px};
use ikore_core::terminals::CliBackend;

use super::draw::{RING, Ring};
use super::reading::{Centre, Reading, shows};
use super::rows;
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::theme;

const OPEN_AFTER: Duration = Duration::from_millis(150);
const CLOSE_AFTER: Duration = Duration::from_millis(200);
/// The button is a little larger than its ring: the halo and the mark of the focus go around it.
const BUTTON: f32 = RING + 6.0;
/// Between the rings themselves there are 8 px.
const GAP: f32 = 8.0 - (BUTTON - RING);
/// The first ring stands over the icon of Home, 37 px from the edge (`F28-C4-4F-20`).
const LEFT: f32 = 37.0 - BUTTON / 2.0;
const CARD_WIDTH: f32 = 348.0;

/// The card that is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OpenCard {
    pub(crate) backend: CliBackend,
    /// Stays until it is closed, whatever the pointer does.
    pub(crate) pinned: bool,
}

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

    /// The pointer came to a ring or left it.
    fn quota_ring_hovered(&mut self, backend: CliBackend, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.quota.over_ring = Some(backend);
            self.quota.card_timer = None;
            match self.quota.card {
                // A card that was kept is changed only by a click (`F28-C4-4F-16`).
                Some(card) if card.pinned || card.backend == backend => {}
                Some(_) => self.open_quota_card(backend, false, cx),
                None => self.quota_card_later(OPEN_AFTER, cx, move |model, cx| {
                    if model.quota.over_ring == Some(backend) {
                        model.open_quota_card(backend, false, cx);
                    }
                }),
            }
        } else {
            if self.quota.over_ring == Some(backend) {
                self.quota.over_ring = None;
            }
            self.leave_quota_card(cx);
        }
    }

    fn quota_card_hovered(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.quota.over_card = hovered;
        if hovered {
            self.quota.card_timer = None;
        } else {
            self.leave_quota_card(cx);
        }
    }

    /// Closes in a moment, unless the pointer gets to the card or to another ring first. One move
    /// can reach the new place and leave the old one, and says so in any order.
    fn leave_quota_card(&mut self, cx: &mut Context<Self>) {
        if self.quota.over_card || self.quota.over_ring.is_some() {
            return;
        }
        self.quota.card_timer = None;
        if self.quota.card.is_some_and(|card| !card.pinned) {
            self.quota_card_later(CLOSE_AFTER, cx, |model, cx| {
                model.quota.drop_card();
                cx.notify();
            });
        }
    }

    fn quota_card_later(
        &mut self,
        after: Duration,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let timer = cx.background_executor().timer(after);
        self.quota.card_timer = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |model, cx| act(model, cx));
        }));
    }

    pub(crate) fn open_quota_card(
        &mut self,
        backend: CliBackend,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        self.quota.card_timer = None;
        self.quota.card = Some(OpenCard { backend, pinned });
        cx.notify();
    }

    fn quota_ring_clicked(
        &mut self,
        backend: CliBackend,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kept = OpenCard {
            backend,
            pinned: true,
        };
        if self.quota.card == Some(kept) {
            self.close_quota_card(window, cx);
            return;
        }
        self.close_dropdown(cx);
        self.notifications.history_open = false;
        self.quota.return_focus = window.focused(cx);
        self.open_quota_card(backend, true, cx);
        if matches!(event, ClickEvent::Keyboard(_)) {
            self.quota
                .focus
                .get_or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true))
                .focus(window);
        }
    }

    /// Closes the card and gives the focus back to the ring, if the card had it.
    pub(crate) fn close_quota_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quota.drop_card();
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

/// The ring with what its centre says.
pub(super) fn face(id: String, reading: &Reading, side: f32) -> gpui::Div {
    let rings = reading.rings();
    let single = rings.len() == 1;
    let left = rings
        .iter()
        .map(|bar| bar.left.unwrap_or(0.0) as f32)
        .collect();
    let scale = side / RING;
    let centre = match reading.centre() {
        Centre::Empty => None,
        Centre::Count(count) => Some(
            div()
                .text_size(px(if single { 13.0 } else { 10.0 } * scale))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::warning())
                .child(count)
                .into_any_element(),
        ),
        Centre::Clock => Some(
            gpui::svg()
                .path("ring/clock.svg")
                .size(px(if single { RING * 1.35 } else { RING } * scale))
                .flex_shrink_0()
                .text_color(theme::warning())
                .into_any_element(),
        ),
        Centre::Dot => Some(
            div()
                .size(px(6.0 * scale))
                .rounded_full()
                .bg(theme::warning())
                .into_any_element(),
        ),
    };
    div()
        .relative()
        .size(px(side))
        .flex_shrink_0()
        .child(Ring::new(id, reading.backend, left, reading.stale).side(side))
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
        let open = model.quota.card.is_some_and(|card| card.backend == backend);
        let halo = theme::mix(theme::text(), theme::canvas(), 0.1);
        let button = div()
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
            .focus_visible(|ring| ring.border_color(theme::accent()))
            .on_hover(cx.listener(move |model, hovered: &bool, _, cx| {
                model.quota_ring_hovered(backend, *hovered, cx);
            }))
            // A held button counts as not hovered. The press itself says where the pointer is, and
            // it says so before the card takes the press as one outside of it.
            .capture_any_mouse_down(cx.listener(move |model, _, _, _| {
                model.quota.over_ring = Some(backend);
            }))
            .on_click(cx.listener(move |model, event: &ClickEvent, window, cx| {
                model.quota_ring_clicked(backend, event, window, cx);
            }))
            .child(face(format!("{id}:bars"), &reading, RING));
        crate::live_icon::LiveArea::new(format!("{id}:area"), button, None)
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

/// The card of the ring under the pointer, or of the one that was clicked.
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
    let place = readings
        .iter()
        .position(|reading| reading.backend == open.backend);
    let (Some(place), false) = (place, covered) else {
        model.quota.drop_card();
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
                .font_weight(FontWeight::SEMIBOLD)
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
            .border_t_1()
            .border_color(theme::border())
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
        rows::parts(&format!("quota-card:{}", backend.as_str()), reading, now)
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
    let foot = div()
        .flex_shrink_0()
        .min_h(px(34.0))
        .px(px(16.0))
        .py(px(6.0))
        .border_t_1()
        .border_color(theme::border())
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
                .focus_visible(|link| link.text_color(theme::accent()))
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
            // A press on a ring is for the ring: it closes, or changes, the card itself.
            if model.quota.over_ring.is_none() {
                model.close_quota_card(window, cx);
            }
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
    let over = div()
        .id("quota-card-area")
        // Here and not on the sheet: a sheet that covers what is behind it covers this too.
        .occlude()
        .on_hover(cx.listener(|model, hovered: &bool, _, cx| {
            model.quota_card_hovered(*hovered, cx);
        }))
        .child(crate::sheet::arrive("quota-card-arrives", sheet));
    Some(
        deferred(div().absolute().top(top).left(left).child(over))
            .with_priority(15)
            .into_any_element(),
    )
}
