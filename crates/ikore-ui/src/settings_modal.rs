//! The Settings modal: a centred panel over the whole window with a searchable, grouped page
//! list on the left and the selected page on the right. It replaces the former Settings view;
//! `AppView::Settings` survives only as a navigation target that opens this modal.
//!
//! Layering: priority 18, below the shared select menu (20) so pickers inside a page open on
//! top of it. Focus: opening focuses the search box and remembers the previous focus; Escape
//! clears a search first and closes on the second press.

use crate::appearance::geometry::{Side, Surface};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, Entity, FocusHandle, Focusable, IntoElement,
    KeyDownEvent, MouseButton, Pixels, ScrollHandle, SharedString, Size, Window, deferred, div,
    ease_out_quint, point, prelude::*, px, size,
};

use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::settings::{SettingsGroup, SettingsPage, StatusTone};
use crate::settings_search::{EntryScope, MAX_ENTRIES_PER_PAGE, SearchHit, SettingsEntry};
use crate::settings_ui::PageContent;
use crate::text_input::NativeTextInput;
use crate::theme;

const NAV_WIDTH: f32 = 224.0;
/// Readable width of a page's sections; the pane itself may be wider.
const CONTENT_MAX_WIDTH: f32 = 720.0;
/// The scale of everything measured in rems inside Settings: text of 13 px, as in the panels.
const REM: f32 = 15.0;

/// A segmented choice sized for the modal's [`REM`], so its 2 px focus ring never widens the row.
pub(crate) fn ringed(
    element: gpui::Stateful<gpui::Div>,
    chosen: bool,
) -> gpui::Stateful<gpui::Div> {
    crate::widgets::ringed_in_rem(element, chosen, REM)
}
/// The corners of the sheet, for the column that paints its own ground.
fn inner_corner() -> f32 {
    crate::appearance::geometry::sheet_radius() - 1.0
}

pub(crate) struct SettingsModalState {
    pub(crate) open: bool,
    pub(crate) search: Entity<NativeTextInput>,
    /// Last search value seen, so caret moves in the box do not re-run the search.
    query: String,
    results: Option<Vec<SearchHit>>,
    /// Row (or section) a deep link pointed at; painted with the accent tint.
    pub(crate) highlight: Option<&'static str>,
    pending_anchor: Option<&'static str>,
    scroll: ScrollHandle,
    nav_scroll: ScrollHandle,
    /// Frames in which the open page is still to be brought into view in the list: GPUI only
    /// knows that a list scrolls after drawing it once.
    nav_reveal: u8,
    /// One for each page of the list, in the order of [`SettingsPage::ALL`].
    nav: [FocusHandle; SettingsPage::ALL.len()],
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    focus_pending: bool,
    restore_pending: bool,
    /// Sampled once per opening; reading it is a system call.
    reduced_motion: bool,
}

impl SettingsModalState {
    pub(crate) fn new(cx: &mut Context<AppModel>) -> Self {
        Self {
            open: false,
            search: cx.new(|cx| {
                NativeTextInput::new("Search settings", cx)
                    .compact()
                    .leading_inset(px(20.0))
            }),
            query: String::new(),
            results: None,
            highlight: None,
            pending_anchor: None,
            scroll: ScrollHandle::new(),
            nav_scroll: ScrollHandle::new(),
            nav_reveal: 0,
            nav: std::array::from_fn(|_| cx.focus_handle()),
            focus: cx.focus_handle(),
            return_focus: None,
            focus_pending: false,
            restore_pending: false,
            reduced_motion: false,
        }
    }

    #[allow(dead_code)]
    pub(crate) fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    /// The page of the list that has the keyboard.
    pub(crate) fn page_in_focus(&self, window: &Window) -> Option<SettingsPage> {
        let at = self.nav.iter().position(|page| page.is_focused(window))?;
        Some(SettingsPage::ALL[at])
    }

    #[cfg(test)]
    pub(crate) fn results(&self) -> Option<&[SearchHit]> {
        self.results.as_deref()
    }
}

/// Panel size for a window: generous on a large screen, never touching the window edges.
pub(crate) fn modal_size(viewport: Size<Pixels>) -> Size<Pixels> {
    let width = f32::from(viewport.width);
    let height = f32::from(viewport.height);
    size(
        px((width - 64.0).clamp(320.0, 960.0)),
        px((height - 48.0).clamp(320.0, 700.0)),
    )
}

impl AppModel {
    /// Opens Settings (on `page`, or where it was last left) over whatever view is active.
    pub(crate) fn open_settings(&mut self, page: Option<SettingsPage>, cx: &mut Context<Self>) {
        self.close_dropdown(cx);
        self.notifications.history_open = false;
        self.close_cli_model_picker(cx);
        if self.forge.new_open {
            self.forge_action(crate::forge::ForgeAction::Close, cx);
        }
        if let Some(expanded) = self.resolution.read(cx).expanded.clone() {
            self.toggle_resolution_chip(expanded, cx);
        }
        if let Some(page) = page {
            self.set_settings_page(page, cx);
        }
        if !self.settings_modal.open {
            let state = &mut self.settings_modal;
            state.open = true;
            // From the top, with the names of the groups, and down only as far as the page is.
            state.nav_scroll.set_offset(gpui::Point::default());
            state.nav_reveal = 2;
            // The page too: the details that had scrolled it are closed by now.
            state.scroll.set_offset(gpui::Point::default());
            state.focus_pending = true;
            state.restore_pending = false;
            state.reduced_motion = crate::motion::reduced_motion();
            state.highlight = None;
            state.results = None;
            state.query.clear();
            self.settings_modal
                .search
                .update(cx, |input, cx| input.clear(cx));
            self.begin_appearance_draft(cx);
        }
        if self.settings.read(cx).page == SettingsPage::Git {
            self.refresh_git_settings(cx);
        }
        // A second click that was waiting when Settings closed does not wait any more.
        self.host_settings.confirm = None;
        if Self::is_host_page(self.settings.read(cx).page) {
            self.refresh_host_settings(cx);
        }
        self.refresh_settings(cx);
        cx.notify();
    }

    /// Closes Settings. `restore_focus` gives focus back to what had it before opening (Escape,
    /// the X, the backdrop); navigating elsewhere does not.
    pub(crate) fn close_settings(&mut self, restore_focus: bool, cx: &mut Context<Self>) {
        if self.settings.read(cx).deletion_busy {
            return;
        }
        if !self.settings_modal.open {
            return;
        }
        let state = &mut self.settings_modal;
        state.open = false;
        state.highlight = None;
        state.pending_anchor = None;
        state.restore_pending = restore_focus;
        if !restore_focus {
            state.return_focus = None;
        }
        if !state.query.is_empty() {
            self.settings_modal
                .search
                .update(cx, |input, cx| input.clear(cx));
        }
        self.settings
            .update(cx, |settings, _| settings.status_line = None);
        self.close_dropdown(cx);
        cx.notify();
    }

    pub(crate) fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings_modal.open {
            self.close_settings(true, cx);
        } else {
            self.open_settings(None, cx);
        }
    }

    pub(crate) fn set_settings_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        if self.settings.read(cx).deletion_busy {
            return;
        }
        let previous = self.settings.read(cx).page;
        self.settings.update(cx, |settings, _| settings.page = page);
        let state = &mut self.settings_modal;
        state.highlight = None;
        state.pending_anchor = None;
        state.nav_reveal = 2;
        state.scroll.set_offset(point(px(0.0), px(0.0)));
        if page == SettingsPage::Usage && previous != page && self.settings_modal.open {
            self.refresh_usage(cx);
        }
        if page == SettingsPage::Connections && previous != page && self.settings_modal.open {
            self.refresh_cli_connections(false, cx);
        }
        if page == SettingsPage::Git && previous != page && self.settings_modal.open {
            self.refresh_git_settings(cx);
        }
        if Self::is_host_page(page) && previous != page && self.settings_modal.open {
            self.host_settings.message = None;
            self.host_settings.error = None;
            self.host_settings.confirm = None;
            self.refresh_host_settings(cx);
        }
        cx.notify();
    }

    /// A sidebar click. Another page keeps whatever detail (or unsaved "New …" form) this one
    /// had open; clicking the page already shown goes back to its list.
    pub(crate) fn select_settings_nav(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        if self.settings.read(cx).page == page {
            if matches!(page, SettingsPage::Connections | SettingsPage::Routes) {
                self.close_settings_detail(cx);
            }
            return;
        }
        self.set_settings_page(page, cx);
    }

    /// A search result: its page, the list or detail it lives in, then scroll to its section
    /// with the row tinted.
    pub(crate) fn open_settings_entry(
        &mut self,
        entry: &'static SettingsEntry,
        cx: &mut Context<Self>,
    ) {
        if self.settings.read(cx).page != entry.page {
            self.set_settings_page(entry.page, cx);
        }
        self.settings.update(cx, |settings, _| match entry.scope {
            EntryScope::Page => match entry.page {
                SettingsPage::Connections => settings.connection_detail = false,
                SettingsPage::Routes => settings.route_detail = false,
                _ => {}
            },
            EntryScope::ConnectionDetail => {
                settings.connection_detail =
                    settings.selected_connection_id.is_some() || settings.creating_connection
            }
            EntryScope::RouteDetail => {
                settings.route_detail =
                    settings.selected_route_id.is_some() || settings.creating_route
            }
        });
        self.settings_modal.highlight = Some(entry.id);
        self.settings_modal.pending_anchor = Some(entry.section);
        cx.notify();
    }

    pub(crate) fn open_connection_detail(&mut self, id: String, cx: &mut Context<Self>) {
        self.select_settings_connection(id, cx);
        self.settings
            .update(cx, |settings, _| settings.connection_detail = true);
        self.settings_modal.highlight = None;
        self.settings_modal
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    /// Opens a route; its first target becomes the target being edited, with its model.
    pub(crate) fn open_route_detail(&mut self, id: String, cx: &mut Context<Self>) {
        self.select_settings_route(id, cx);
        let first_target = self
            .settings
            .read(cx)
            .route()
            .and_then(|route| route.targets.first().cloned());
        if let Some(target) = first_target {
            self.select_settings_connection(target.connection_id, cx);
            self.settings_connection_model_input
                .update(cx, |input, cx| input.set_value(target.model_id, cx));
        }
        self.settings
            .update(cx, |settings, _| settings.route_detail = true);
        self.settings_modal.highlight = None;
        self.settings_modal
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    /// Back to the list. A "New …" form left unsaved is dropped, and the first item is selected
    /// again so later detail rows have something to act on.
    pub(crate) fn close_settings_detail(&mut self, cx: &mut Context<Self>) {
        let (first_connection, first_route, connection, route) = {
            let settings = self.settings.read(cx);
            let snapshot = settings.snapshot.as_ref();
            (
                snapshot.and_then(|s| s.connections.first().map(|c| c.id.clone())),
                snapshot.and_then(|s| s.routes.first().map(|r| r.id.clone())),
                settings.selected_connection_id.clone(),
                settings.selected_route_id.clone(),
            )
        };
        self.settings.update(cx, |settings, _| {
            settings.connection_detail = false;
            settings.route_detail = false;
            settings.creating_connection = false;
            settings.creating_route = false;
        });
        if connection.is_none()
            && let Some(id) = first_connection
        {
            self.select_settings_connection(id, cx);
        }
        if route.is_none()
            && let Some(id) = first_route
        {
            self.select_settings_route(id, cx);
        }
        self.settings_modal.highlight = None;
        self.settings_modal
            .scroll
            .set_offset(point(px(0.0), px(0.0)));
        cx.notify();
    }

    pub(crate) fn settings_page_visible(&self, page: SettingsPage, cx: &App) -> bool {
        self.settings_modal.open && self.settings.read(cx).page == page
    }

    /// The page a runtime-health shortcut should open: embeddings trouble first, then provider
    /// cooldowns, else the connections list.
    pub(crate) fn settings_health_page(&self, cx: &App) -> SettingsPage {
        use ikore_core::embedding_service::ModelPullEvent;
        let settings = self.settings.read(cx);
        let readiness_failed = settings.embedding_readiness.as_ref().is_some_and(|report| {
            !(report.ollama_reachable && report.model_installed && report.embedding_call_ok)
        });
        let pulling = matches!(
            self.model_pull_status(),
            Some(ModelPullEvent::Started { .. } | ModelPullEvent::Progress { .. })
        );
        if pulling || readiness_failed {
            return SettingsPage::Embeddings;
        }
        let cooling = settings.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot
                .resilience
                .states
                .iter()
                .any(|state| state.state != "closed")
        });
        if cooling {
            SettingsPage::Routes
        } else {
            SettingsPage::Connections
        }
    }

    pub(crate) fn settings_search_changed(&mut self, cx: &mut Context<Self>) {
        let value = self.settings_modal.search.read(cx).value().to_owned();
        if value == self.settings_modal.query {
            return;
        }
        let profiles = crate::settings_appearance::offered(cx);
        self.settings_modal.results = crate::settings_search::search(&value, profiles);
        self.settings_modal.query = value;
        cx.notify();
    }

    /// The arrows walk the list of pages; only a press opens one. A search lists other rows, and
    /// Tab stops at each of those.
    fn walk_settings_nav(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &self.settings_modal;
        let Some(page) = state.page_in_focus(window) else {
            return;
        };
        if state.results.is_some() {
            return;
        }
        let count = SettingsPage::ALL.len();
        let at = page_index(page);
        let to = match event.keystroke.key.as_str() {
            "up" => (at + count - 1) % count,
            "down" => (at + 1) % count,
            "home" => 0,
            "end" => count - 1,
            _ => return,
        };
        focus_seen(&state.nav[to], window);
        state
            .nav_scroll
            .scroll_to_item(nav_place(SettingsPage::ALL[to]));
        cx.stop_propagation();
        cx.notify();
    }

    fn settings_modal_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "escape" => {
                if self.settings_modal.query.is_empty() {
                    self.close_settings(true, cx);
                } else {
                    let search = self.settings_modal.search.clone();
                    search.update(cx, |input, cx| input.clear(cx));
                    // The result that had the keyboard goes away with the others.
                    search.read(cx).focus_handle(cx).focus(window);
                }
                cx.stop_propagation();
            }
            // From the search alone: on a button, Enter is that button's.
            "enter"
                if !self.settings_modal.query.is_empty()
                    && self
                        .settings_modal
                        .search
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window) =>
            {
                let first = self
                    .settings_modal
                    .results
                    .as_ref()
                    .and_then(|hits| hits.first())
                    .map(|hit| (hit.page, hit.entries.first().copied()));
                match first {
                    Some((_, Some(entry))) => self.open_settings_entry(entry, cx),
                    Some((page, None)) => self.select_settings_nav(page, cx),
                    None => {}
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    /// Tab / Shift-Tab: the next or previous control in paint order. While Settings is open the
    /// walk stays inside it (the view behind is covered, so its controls must not take focus).
    pub(crate) fn move_keyboard_focus(
        &mut self,
        forward: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The palette lies over Settings: its field keeps the keyboard.
        if self.settings_modal.open && self.command_palette.open {
            return;
        }
        let trap = self
            .settings_modal
            .open
            .then(|| self.settings_modal.focus.clone());
        let left = self.list_in_focus(window, cx).map(|(list, _)| list);
        // Bounded: a frame never has more stops than this, and a trap with no stop inside must
        // not spin.
        for _ in 0..256 {
            if forward {
                window.focus_next();
            } else {
                window.focus_prev();
            }
            match &trap {
                Some(modal) if !modal.contains_focused(window, cx) => continue,
                Some(_) => match self.list_in_focus(window, cx) {
                    // A list is one stop, at what is chosen in it; the arrows walk the rest.
                    Some((list, chosen)) if left == Some(list) || !chosen => continue,
                    _ => break,
                },
                None => break,
            }
        }
        cx.notify();
    }

    /// The list of Settings that has the keyboard, and whether it is on what is chosen there.
    fn list_in_focus(&self, window: &Window, cx: &App) -> Option<(List, bool)> {
        if let Some(chosen) = self.appearance_editor.chosen_in_focus(window) {
            return Some((List::Profiles, chosen));
        }
        if self.settings_modal.results.is_some() {
            return None;
        }
        let page = self.settings_modal.page_in_focus(window)?;
        Some((List::Pages, page == self.settings.read(cx).page))
    }

    #[cfg(test)]
    pub(crate) fn settings_modal_scroll(&self) -> &ScrollHandle {
        &self.settings_modal.scroll
    }

    /// Whether keyboard focus is somewhere inside the Settings modal.
    #[cfg(test)]
    pub(crate) fn settings_focus_contains(&self, window: &Window, cx: &App) -> bool {
        self.settings_modal.focus.contains_focused(window, cx)
    }

    /// Mounted by the shell after its other overlays; also restores focus after a close.
    pub(crate) fn settings_modal_overlay(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.settings_modal.restore_pending && !self.settings_modal.open {
            self.settings_modal.restore_pending = false;
            if let Some(focus) = self.settings_modal.return_focus.take() {
                focus.focus(window);
            }
        }
        if !self.settings_modal.open {
            return None;
        }
        if self.settings_modal.focus_pending {
            self.settings_modal.focus_pending = false;
            self.settings_modal.return_focus = window.focused(cx);
            self.settings_modal
                .search
                .read(cx)
                .focus_handle(cx)
                .focus(window);
        }
        self.settle_appearance(window);
        let scroll = self.settings_modal.scroll.clone();
        self.reveal_appearance_details(&scroll, window, cx);
        let panel_size = modal_size(window.viewport_size());
        let (page, status_line) = {
            let settings = self.settings.read(cx);
            (settings.page, settings.status_line.clone())
        };
        let highlight = self.settings_modal.highlight;
        let content = crate::settings_pages::page_content(self, page, highlight, cx);
        if let Some(anchor) = self.settings_modal.pending_anchor.take()
            && let Some(index) = content
                .sections
                .iter()
                .position(|(title, _)| *title == anchor)
        {
            // Child 0 of the scroll container is the title block, unless it stays in sight.
            let first = usize::from(content.footer.is_none());
            self.settings_modal
                .scroll
                .scroll_to_top_of_item(index + first);
        }
        // The list of every page is there: a search lists other rows.
        if self.settings_modal.results.is_none() && self.settings_modal.nav_reveal > 0 {
            self.settings_modal.nav_reveal -= 1;
            self.settings_modal
                .nav_scroll
                .scroll_to_item(nav_place(page));
            // A notice given while drawing is lost; this one comes after.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
        let nav = settings_nav(self, page, cx);
        let pane = content_pane(content, &self.settings_modal.scroll, status_line, cx);
        let focus = self.settings_modal.focus.clone();
        let panel = div()
            .id("settings-modal")
            .debug_selector(|| "settings-modal".into())
            .w(panel_size.width)
            .h(panel_size.height)
            .map(crate::sheet::look)
            .bg(theme::surface())
            .overflow_hidden()
            // Clicks inside the panel never reach the backdrop behind it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(crate::sizing::with_rem(
                px(REM),
                div()
                    .id("settings-modal-body")
                    .track_focus(&focus)
                    .size_full()
                    .flex()
                    .on_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
                        model.settings_modal_key_down(event, window, cx)
                    }))
                    .child(nav)
                    .child(pane),
            ));
        let panel = if self.settings_modal.reduced_motion {
            panel.into_any_element()
        } else {
            panel
                .with_animation(
                    "settings-modal-fade",
                    Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                    |panel, delta| panel.opacity(delta),
                )
                .into_any_element()
        };
        Some(
            deferred(
                div()
                    .id("settings-modal-backdrop")
                    .debug_selector(|| "settings-modal-backdrop".into())
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .bg(theme::scrim())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|model, _, _, cx| {
                            model.close_settings(true, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(panel),
            )
            .with_priority(18)
            .into_any_element(),
        )
    }
}

/// The lists of Settings that Tab takes as one stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    Pages,
    Profiles,
}

/// Gives the keyboard to a stop of the frame on screen, with its ring. GPUI takes the ring away
/// when the focus is given by code, and only its own two steps bring it back.
pub(crate) fn focus_seen(stop: &FocusHandle, window: &mut Window) {
    stop.focus(window);
    window.focus_next();
    window.focus_prev();
}

fn page_index(page: SettingsPage) -> usize {
    SettingsPage::ALL
        .iter()
        .position(|each| *each == page)
        .unwrap_or(0)
}

/// Where a page stands among the rows of the list, the names of the groups included.
fn nav_place(page: SettingsPage) -> usize {
    let mut place = 0;
    let mut group = None;
    for each in SettingsPage::ALL {
        if group != Some(each.group()) {
            group = Some(each.group());
            place += 1;
        }
        if each == page {
            break;
        }
        place += 1;
    }
    place
}

fn settings_nav(model: &AppModel, current: SettingsPage, cx: &mut Context<AppModel>) -> AnyElement {
    let query = model.settings_modal.query.clone();
    let results = model.settings_modal.results.clone();
    let mut list = div()
        .id("settings-nav-list")
        .debug_selector(|| "settings-nav-list".into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&model.settings_modal.nav_scroll)
        .on_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
            model.walk_settings_nav(event, window, cx)
        }))
        .px(px(8.0))
        .pb(px(8.0))
        .flex()
        .flex_col()
        .gap(px(1.0));
    match results {
        None => {
            let mut group: Option<SettingsGroup> = None;
            for page in SettingsPage::ALL {
                if group != Some(page.group()) {
                    group = Some(page.group());
                    list = list.child(
                        div()
                            .flex_shrink_0()
                            .px(px(9.0))
                            .pt(px(if group == Some(SettingsGroup::General) {
                                2.0
                            } else {
                                12.0
                            }))
                            .pb(px(3.0))
                            .text_size(px(11.5))
                            .text_color(theme::text_subtle())
                            .child(page.group().label()),
                    );
                }
                list = list.child(nav_item(model, page, current, cx));
            }
        }
        Some(hits) if hits.is_empty() => {
            list = list.child(
                div()
                    .id("settings-search-empty")
                    .debug_selector(|| "settings-search-empty".into())
                    .px_2()
                    .py_3()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child(format!(
                        "No settings match \u{201c}{}\u{201d}.",
                        query.trim()
                    )),
            );
        }
        Some(hits) => {
            for hit in hits {
                list = list.child(nav_item(model, hit.page, current, cx));
                let more = hit.entries.len().saturating_sub(MAX_ENTRIES_PER_PAGE);
                for entry in hit.entries.into_iter().take(MAX_ENTRIES_PER_PAGE) {
                    list = list.child(result_item(entry, cx));
                }
                if more > 0 {
                    list = list.child(
                        div()
                            .pl(px(33.0))
                            .py(px(2.0))
                            .text_size(px(11.5))
                            .text_color(theme::text_subtle())
                            .child(format!("{more} more on this page")),
                    );
                }
            }
        }
    }
    div()
        .id("settings-nav")
        .debug_selector(|| "settings-nav".into())
        .w(px(NAV_WIDTH))
        .flex_shrink_0()
        .h_full()
        .flex()
        .flex_col()
        .bg(theme::surface_raised())
        // Overflow clips to a rectangle: the column rounds the corners it paints.
        .rounded_tl(px(inner_corner()))
        .rounded_bl(px(inner_corner()))
        .divider(Side::Right)
        .child(
            div()
                .flex_shrink_0()
                .px(px(10.0))
                .pt(px(12.0))
                .pb(px(8.0))
                .child(
                    div()
                        .debug_selector(|| "settings-search".into())
                        .relative()
                        .child(model.settings_modal.search.clone())
                        .child(div().absolute().left(px(9.0)).top(px(8.0)).child(
                            crate::widgets::icon(Icon::Search, px(13.0), theme::text_subtle()),
                        )),
                ),
        )
        .child(list)
        .child(
            div()
                .flex_shrink_0()
                .px(px(8.0))
                .py(px(6.0))
                .divider(Side::Top)
                .child(
                    div()
                        .id("settings-version-chip")
                        .debug_selector(|| "settings-version-chip".into())
                        .tab_index(0)
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(9.0))
                        .h(px(26.0))
                        .rounded(px(7.0))
                        .row_corners()
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .text_color(theme::text_subtle())
                        .hover(|style| style.bg(theme::surface_hover()).text_color(theme::text()))
                        .focus_row(theme::surface_hover())
                        .on_click(cx.listener(|model, _, _, cx| {
                            model.select_settings_nav(SettingsPage::About, cx)
                        }))
                        .child(crate::widgets::icon(
                            Icon::Info,
                            px(14.0),
                            theme::text_subtle(),
                        ))
                        .child(
                            div()
                                .font_family(theme::code_font())
                                .child(format!("Ikore v{}", env!("CARGO_PKG_VERSION"))),
                        ),
                ),
        )
        .into_any_element()
}

fn nav_item(
    model: &AppModel,
    page: SettingsPage,
    current: SettingsPage,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let selected = page == current;
    let state = &model.settings_modal;
    let focus = state.nav[page_index(page)].clone().tab_stop(true);
    let id = format!("settings-nav:{}", page.id());
    let selector = id.clone();
    let ink = if selected {
        theme::accent()
    } else {
        theme::text_muted()
    };
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .track_focus(&focus)
        .flex_shrink_0()
        .h(px(28.0))
        .flex()
        .items_center()
        .gap(px(9.0))
        .px(px(9.0))
        .rounded(px(7.0))
        .row_corners()
        .text_size(px(13.0))
        .cursor_pointer()
        .text_color(ink)
        .tooltip(crate::widgets::text_tooltip(page.description()))
        .when(selected, |item| {
            item.bg(theme::accent_soft())
                .when(!crate::appearance::profiles::active().is_v4(), |s| {
                    s.font_weight(theme::strong())
                })
        })
        .when(!selected, |item| {
            item.hover(|style| style.bg(theme::surface_hover()).text_color(theme::text()))
        })
        .focus_row(if selected {
            theme::accent_soft()
        } else {
            theme::surface_hover()
        })
        .on_click(cx.listener(move |model, _, _, cx| model.select_settings_nav(page, cx)))
        .child(crate::widgets::icon(page.icon(), px(15.0), ink))
        .child(div().flex_1().min_w_0().truncate().child(page.label()))
        .into_any_element()
}

fn result_item(entry: &'static SettingsEntry, cx: &mut Context<AppModel>) -> AnyElement {
    let id = format!("settings-result:{}", entry.id);
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .tab_index(0)
        .pl(px(33.0))
        .pr(px(9.0))
        .py(px(4.0))
        .rounded(px(7.0))
        .row_corners()
        .text_size(px(12.0))
        .text_color(theme::text_muted())
        .cursor_pointer()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .hover(|style| style.bg(theme::surface_hover()).text_color(theme::text()))
        .focus_row(theme::surface_hover())
        .on_click(cx.listener(move |model, _, _, cx| model.open_settings_entry(entry, cx)))
        .child(entry.title)
        .into_any_element()
}

fn content_pane(
    content: PageContent,
    scroll: &ScrollHandle,
    status_line: Option<(StatusTone, SharedString)>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let PageContent {
        back,
        title,
        description,
        meta,
        actions,
        sections,
        footer,
    } = content;
    let title_block = div()
        .w_full()
        .max_w(px(CONTENT_MAX_WIDTH))
        // The button that closes stands at the end of this line.
        .pr(px(34.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .when_some(back, |block, back| block.child(back))
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .debug_selector(|| "settings-page-title".into())
                                        .text_size(px(17.0))
                                        .line_height(px(26.0))
                                        .font_weight(theme::strong())
                                        .child(title),
                                )
                                .when_some(description, |line, description| {
                                    line.child(crate::widgets::info_tip("page", description))
                                }),
                        )
                        .when_some(meta, |text, meta| {
                            text.child(div().text_sm().text_color(theme::text_muted()).child(meta))
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .children(actions),
                ),
        );
    // A page with a foot keeps its title in sight too, so what scrolls never goes under the
    // button that closes.
    let (above, title_block) = if footer.is_some() {
        let above = div()
            .flex_shrink_0()
            .px(px(28.0))
            .pt(px(17.0))
            .pb(px(12.0))
            .child(title_block);
        (Some(above), None)
    } else {
        (None, Some(title_block))
    };
    div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .children(above)
        .child(
            div()
                .id("settings-content-scroll")
                .debug_selector(|| "settings-content-scroll".into())
                .track_scroll(scroll)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(28.0))
                .pt(px(if title_block.is_some() { 17.0 } else { 6.0 }))
                .pb(px(30.0))
                .flex()
                .flex_col()
                .gap(px(22.0))
                .children(title_block)
                .children(
                    sections
                        .into_iter()
                        // A flex column, not a block: a block wrapper grew to its `w_full`
                        // child's available width and ignored the cap.
                        .map(|(_, body)| {
                            div()
                                .w_full()
                                .max_w(px(CONTENT_MAX_WIDTH))
                                .flex()
                                .flex_col()
                                .child(body)
                        }),
                ),
        )
        .children(footer)
        .when_some(status_line, |pane, (tone, text)| {
            let (color, glyph) = match tone {
                StatusTone::Working => (
                    theme::text_muted(),
                    crate::animated_icon::StatusGlyph::Loading,
                ),
                StatusTone::Saved => {
                    use std::hash::{Hash as _, Hasher as _};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    text.as_ref().hash(&mut hasher);
                    (
                        theme::success(),
                        crate::animated_icon::StatusGlyph::Saved {
                            key: hasher.finish() | 1,
                        },
                    )
                }
                StatusTone::Failed => (theme::danger(), crate::animated_icon::StatusGlyph::Error),
            };
            pane.child(
                div()
                    .id("settings-status-line")
                    .debug_selector(|| "settings-status-line".into())
                    .flex_shrink_0()
                    .px(px(28.0))
                    .py(px(8.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .divider(Side::Top)
                    .text_sm()
                    .text_color(theme::words(color))
                    .child(crate::animated_icon::status_glyph(
                        "settings-status-glyph",
                        glyph,
                        px(13.0),
                        color,
                    ))
                    .child(div().min_w_0().overflow_hidden().child(text)),
            )
        })
        .child(div().absolute().top(px(17.0)).right(px(22.0)).child(
            crate::widgets::small_icon_button(
                "settings-close",
                Icon::X,
                "Close",
                true,
                cx,
                |model, _, cx| model.close_settings(true, cx),
            ),
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{modal_size, nav_place};
    use crate::settings::SettingsPage;
    use gpui::{px, size};

    #[test]
    fn each_group_is_named_once_in_the_list() {
        let mut named = Vec::new();
        for page in SettingsPage::ALL {
            if named.last() != Some(&page.group()) {
                assert!(!named.contains(&page.group()), "{:?} twice", page.group());
                named.push(page.group());
            }
        }
        // The first page stands under the name of its group, the last under all four.
        assert_eq!(nav_place(SettingsPage::General), 1);
        assert_eq!(
            nav_place(SettingsPage::About),
            SettingsPage::ALL.len() + named.len() - 1
        );
    }

    #[test]
    fn the_modal_stays_inside_small_windows_and_stops_growing_on_large_ones() {
        assert_eq!(
            modal_size(size(px(960.0), px(640.0))),
            size(px(896.0), px(592.0))
        );
        assert_eq!(
            modal_size(size(px(1920.0), px(1080.0))),
            size(px(960.0), px(700.0))
        );
    }
}
