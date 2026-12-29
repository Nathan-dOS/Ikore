use crate::appearance::geometry::{Side, Surface};
use std::sync::Arc;
use std::time::Instant;

use anyhow::Context as _;
use gpui::{
    AnyElement, App, Bounds, Context, Focusable, FontWeight, IntoElement, KeyBinding, KeyDownEvent,
    Modifiers, Render, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions, actions,
    div, prelude::*, px, size,
};
use ikore_core::AppCore;
use ikore_core::embedding_service::ModelPullEvent;

use crate::agents_view::agents_panel;
use crate::app_model::{AppModel, AppTab, AppView, TabBadges};
use crate::chat_view::chat_panel;
use crate::flow::FlowTarget;
use crate::hitl::register_hitl_keybindings;
use crate::icons::Icon;
use crate::motion;
use crate::native_editor::register_editor_keybindings;
use crate::pulsations_v4::view::pulsations_screen;
#[cfg(test)]
use crate::session::HeaderNoticeKind;
use crate::settings::SettingsPage;
use crate::shell_commands::{PageTransitionKind, UiCommand};
use crate::sizing::{HEADER_HEIGHT, NAV_RAIL_WIDTH, STATUS_BAR_HEIGHT};
use crate::text_input::register_text_input_keybindings;
use crate::theme;

actions!(
    navigation,
    [
        SelectHomeView,
        SelectForgeView,
        SelectPulsationsView,
        SelectVaultView,
        SelectAgentsView,
        SelectLogsView,
        SelectLearningView,
        SelectChatView,
        SelectNotesView,
        SelectCanvasView,
        SelectWorkspaceView,
        SelectSettingsView,
        OpenCommandPalette,
        NextNeedsYou,
        PreviousSection,
        NextSection,
        RunPrimaryFlowStep,
        ToggleContextRail,
        ToggleCompanionDock,
        ToggleAgentDock,
        ToggleProjectsSidebar,
        SearchProject,
        PreviousChatQuestion,
        NextChatQuestion,
        FocusNextControl,
        FocusPreviousControl
    ]
);

/// v4 nav rail order (`N305`, `F28-C4-D06`), top to bottom:
/// Home | Forge, Pulsations, Observatory | Pipelines, Logs, Learning | Companion, Notes, Workspace.
pub(crate) const RAIL_VIEWS: [AppView; 10] = [
    AppView::Home,
    AppView::Forge,
    AppView::Pulsations,
    AppView::Vault,
    AppView::Agents,
    AppView::Logs,
    AppView::Learning,
    AppView::Chat,
    AppView::Notes,
    AppView::Workspace,
];

/// Returns the 0..9 slot index of `view` on the v4 rail (`Canvas` maps to `Pipelines` in 4A).
pub(crate) fn rail_view_index(view: AppView) -> Option<usize> {
    let effective = if view == AppView::Canvas {
        AppView::Agents
    } else {
        view
    };
    RAIL_VIEWS.iter().position(|v| *v == effective)
}

/// `ctrl-N` per rail view (`ctrl-1`..`ctrl-9`, `ctrl-0`).
pub(crate) const RAIL_SHORTCUTS: [(AppView, &str); 10] = [
    (AppView::Home, "ctrl-1"),
    (AppView::Forge, "ctrl-2"),
    (AppView::Pulsations, "ctrl-3"),
    (AppView::Vault, "ctrl-4"),
    (AppView::Agents, "ctrl-5"),
    (AppView::Logs, "ctrl-6"),
    (AppView::Chat, "ctrl-7"),
    (AppView::Workspace, "ctrl-8"),
    (AppView::Notes, "ctrl-9"),
    (AppView::Learning, "ctrl-0"),
];

pub(crate) fn register_navigation_keybindings(cx: &mut App) {
    let mapper = cx.keyboard_mapper().clone();
    cx.bind_keys(section_keybindings(mapper.as_ref()));
    cx.bind_keys([
        KeyBinding::new("ctrl-1", SelectHomeView, None),
        KeyBinding::new("ctrl-2", SelectForgeView, None),
        KeyBinding::new("ctrl-3", SelectPulsationsView, None),
        KeyBinding::new("ctrl-4", SelectVaultView, None),
        KeyBinding::new("ctrl-5", SelectAgentsView, None),
        KeyBinding::new("ctrl-6", SelectLogsView, None),
        KeyBinding::new("ctrl-7", SelectChatView, None),
        KeyBinding::new("ctrl-8", SelectWorkspaceView, None),
        KeyBinding::new("ctrl-9", SelectNotesView, None),
        KeyBinding::new("ctrl-0", SelectLearningView, None),
        KeyBinding::new("ctrl-,", SelectSettingsView, None),
        // Command palette (`Ctrl+K`, `OV12`).
        KeyBinding::new("ctrl-k", OpenCommandPalette, None),
        // Next item that needs you (`Ctrl+J`, `N180`).
        KeyBinding::new("ctrl-j", NextNeedsYou, None),
        // Bottom agent console dock (`Ctrl+\``, `N180`).
        KeyBinding::new("ctrl-`", ToggleAgentDock, None),
        // Runs the flow engine's primary suggested next step.
        KeyBinding::new(
            "ctrl-enter",
            RunPrimaryFlowStep,
            Some("Shell && !CompanionDock && !NativeTextInput"),
        ),
        KeyBinding::new("ctrl-shift-c", ToggleCompanionDock, None),
        // Walks the questions of the open conversation, from the composer too.
        KeyBinding::new("alt-up", PreviousChatQuestion, None),
        KeyBinding::new("alt-down", NextChatQuestion, None),
        KeyBinding::new("ctrl-b", ToggleContextRail, None),
        KeyBinding::new("ctrl-shift-e", ToggleProjectsSidebar, None),
        // The work panel's Search tab, from any view (ADR-042).
        KeyBinding::new("ctrl-shift-f", SearchProject, None),
        // Tab walks the controls; the code editor keeps Tab for itself.
        KeyBinding::new("tab", FocusNextControl, Some("Shell && !NativeEditor")),
        KeyBinding::new(
            "shift-tab",
            FocusPreviousControl,
            Some("Shell && !NativeEditor"),
        ),
    ]);
}

/// `ctrl-shift-[` / `ctrl-shift-]` cycle the current view's own section strip.
fn section_keybindings(mapper: &dyn gpui::PlatformKeyboardMapper) -> [KeyBinding; 2] {
    let binding = |keys: &str, action: Box<dyn gpui::Action>| {
        KeyBinding::load(keys, action, None, false, None, mapper)
            .expect("the section shortcuts are valid keystrokes")
    };
    [
        binding("ctrl-shift-[", Box::new(PreviousSection)),
        binding("ctrl-shift-]", Box::new(NextSection)),
    ]
}

pub fn open_main_window(core: Arc<AppCore>, cx: &mut App) -> anyhow::Result<()> {
    crate::appearance::load_fonts(cx);
    register_editor_keybindings(cx);
    register_text_input_keybindings(cx);
    register_hitl_keybindings(cx);
    crate::failure_checkpoint::register_failure_keybindings(cx);
    register_navigation_keybindings(cx);
    crate::canvas::register_canvas_keybindings(cx);
    cx.on_window_closed(|cx| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    let (window_width, window_height) = initial_window_size();
    let bounds = Bounds::centered(None, size(px(window_width), px(window_height)), cx);
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Ikore".into()),
                    ..Default::default()
                }),
                app_id: Some(ikore_core::app_names::APP_IDENTIFIER.into()),
                window_min_size: Some(size(px(960.0), px(640.0))),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| AppModel::new(core, cx)),
        )
        .context("GPUI failed to create main window")?;
    let _ = handle.update(cx, |_model, window, cx| {
        let model = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            model
                .update(cx, |model, cx| model.request_canvas_close(window, cx))
                .unwrap_or(true)
        });
        crate::title_bar::paint(window);
        window.activate_window();
    });
    cx.activate(true);
    Ok(())
}

fn initial_window_size() -> (f32, f32) {
    if let Some(size) = crate::visual_qa::VisualQaSession::window_size_from_env() {
        return size;
    }
    if ikore_contracts::var_os_with_legacy("BENCHMARK_UI_REPORT").is_some()
        && let Ok(size_str) = ikore_contracts::var_with_legacy("BENCHMARK_UI_WINDOW_SIZE")
        && let Some(size) = parse_qa_window_size(&size_str)
    {
        return size;
    }
    #[cfg(debug_assertions)]
    if let Ok(size_str) = ikore_contracts::var_with_legacy("QA_WINDOW_SIZE")
        && let Some(size) = parse_qa_window_size(&size_str)
    {
        return size;
    }
    (1280.0, 820.0)
}

fn parse_qa_window_size(value: &str) -> Option<(f32, f32)> {
    let (width, height) = value.trim().split_once(['x', 'X'])?;
    let width = width.trim().parse::<f32>().ok()?;
    let height = height.trim().parse::<f32>().ok()?;
    (width.is_finite()
        && height.is_finite()
        && (960.0..=3840.0).contains(&width)
        && (640.0..=2160.0).contains(&height))
    .then_some((width, height))
}

impl AppModel {
    /// Centralized `Esc` priority chain (`4.6.6`, `N166`, `N189`, `N238`):
    /// menus → overlays → Home reverse zoom → read-only inspected branch → g-chord/filters.
    pub(crate) fn handle_shell_escape(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // 1. Menus & dropdowns
        if self.choice_menu.is_some() || self.active_dropdown.is_some() {
            self.choice_menu = None;
            self.active_dropdown = None;
            cx.notify();
            return true;
        }
        if self.sky.branch_switcher.dropdown_open {
            self.sky.branch_switcher.dropdown_open = false;
            cx.notify();
            return true;
        }
        // 2. Overlays & modals
        if self.command_palette.open {
            self.close_command_palette(true, window, cx);
            return true;
        }
        if self.settings_modal.open {
            self.close_settings(true, cx);
            return true;
        }
        if self.notifications.history_open {
            self.toggle_notification_history(window, cx);
            return true;
        }
        if self.quota.card.is_some() {
            self.close_quota_card(window, cx);
            return true;
        }
        if self.needs_you.open {
            self.needs_you_escape(cx);
            return true;
        }
        if self.checkpoint_review.is_some() {
            self.review_escape(window, cx);
            return true;
        }
        if self.forge.new_open {
            self.forge.new_open = false;
            cx.notify();
            return true;
        }
        if self.pipelines_v4.would_reformat.is_some() {
            self.cancel_would_reformat_v4(cx);
            return true;
        }
        if self.pipelines_v4.staged_edit_approve.is_some() {
            self.close_staged_edit_v4(cx);
            return true;
        }
        if self.pipelines_v4.run_form.is_some() {
            self.pipelines_v4.run_form = None;
            cx.notify();
            return true;
        }
        if self.pipelines_v4.resource_confirm.is_some() {
            self.pipelines_v4.resource_confirm = None;
            cx.notify();
            return true;
        }
        if self.resolution.read(cx).expanded.is_some() {
            self.resolution.update(cx, |r, _| r.expanded = None);
            cx.notify();
            return true;
        }
        // 2a. The end of a visit: back to the very place it began (`N163`).
        if self.end_visit(cx) {
            return true;
        }
        // Out of the search, a confirmation, the review, a note and the filters of Notes.
        if self.active_view() == AppView::Notes && self.escape_notes(cx) {
            return true;
        }
        // Where the Home left the developer, one step goes back to it (`N238`).
        if self.is_where_home_led() {
            self.dispatch_ui_command(UiCommand::BackToHome, "shell-escape", window, cx);
            return true;
        }
        if self.active_view() == AppView::Home && self.home_escape(cx) {
            return true;
        }
        // 2b. Zoom out of zoomed-in pipeline/drawing back to Pipelines overview (`N175`)
        if self.active_view() == AppView::Agents
            && self.pipelines_v4.active_tab == crate::pipelines_v4::PipelinesTab::Canvas
            && !matches!(
                self.pipelines_v4.zoom,
                crate::pipelines_v4::PipelinesZoom::Overview
            )
        {
            self.zoom_out_pipelines_v4(cx);
            return true;
        }
        // 2c. Out of a break, a journey or the page of a feature, folding into its card (`N232`).
        if self.active_view() == AppView::Forge && self.leave_in_forge(cx) {
            return true;
        }
        // 2d. Out of a run, of a pulse or of a grid in Pulsations, one level at a time (`N204`).
        if self.active_view() == AppView::Pulsations && self.pulsations_escape(cx) {
            return true;
        }
        // 2e. Out of a menu, a replay, a run, a pattern and then the filters of the Logs.
        if self.active_view() == AppView::Logs && self.logs_escape(cx) {
            return true;
        }
        // 2f. Out of the search, a Star, a note and then what an agent read (`R13`–`R20`).
        if self.active_view() == AppView::Vault && self.observatory_escape(window, cx) {
            return true;
        }
        // 2g. Out of a menu, a diff or the file come from, in the Workspace.
        if self.active_view() == AppView::Workspace && self.ws_escape(window, cx) {
            return true;
        }
        // 3. Home reverse zoom (`N238`)
        if self.shell_motion.entered_from_home && self.active_view() != AppView::Home {
            self.dispatch_ui_command(UiCommand::BackToHome, "shell-escape", window, cx);
            return true;
        }
        // 4. Exit read-only inspected branch
        if self.inspected_branch.is_some() {
            self.dispatch_ui_command(UiCommand::InspectBranch(None), "shell-escape", window, cx);
            return true;
        }
        // The Companion's search and project filter, the last layer of its tab (`R103`).
        if self.active_view() == AppView::Chat && self.clear_companion_narrowing(cx) {
            return true;
        }
        // 5. Pending g-chord
        if self.shell_motion.pending_g_chord.is_some() {
            self.shell_motion.clear_g_chord();
            cx.notify();
            return true;
        }
        false
    }
}

impl Render for AppModel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shell_focus_claimed {
            self.shell_focus_claimed = true;
            if window.focused(cx).is_none() {
                self.shell_focus.focus(window);
            }
        }
        self.observe_visual_qa(window, cx);
        self.observe_canvas_focus(window, cx);
        self.observe_performance_frame(window, cx);
        self.note_window_activation(window.is_window_active(), cx);
        self.follow_quota_accounts(false, cx);
        self.flush_projects_sidebar_debounce(cx);

        let now = Instant::now();
        let active_transition = self.shell_motion.sample_transition(now);
        if active_transition.is_some() {
            window.request_animation_frame();
        }
        let panel_reveal_progress = self.shell_motion.panel_collapsed_at.and_then(|at| {
            if motion::reduced_motion() {
                return None;
            }
            let elapsed = now.saturating_duration_since(at).as_secs_f32();
            let total = motion::PANEL_BUTTON_SLIDE.as_secs_f32();
            if elapsed < total {
                window.request_animation_frame();
                Some(motion::ease_out_cubic((elapsed / total).clamp(0.0, 1.0)))
            } else {
                None
            }
        });
        if panel_reveal_progress.is_none() && self.shell_motion.panel_collapsed_at.is_some() {
            self.shell_motion.panel_collapsed_at = None;
        }

        let active = self.active_view();
        let badges = self.sidebar_badges(cx);
        self.collect_notifications(cx);
        self.observe_companion_dock(cx);
        self.observe_companion_dock_focus(window, cx);
        self.observe_companion(cx);
        let projects_trigger = self.observe_projects_sidebar_focus(window, cx);
        self.observe_work_panel_focus(window, cx);
        self.observe_lost_focus(window, cx);
        let unread = self.notifications.queue.unread();
        // Rendered before the centre view: it records the height the Companion keeps clear.
        let agent_dock = crate::agent_dock_view::dock(self, window, cx);
        if self.agents.read(cx).active_model_picker.is_some()
            && matches!(active, AppView::Agents | AppView::Chat)
        {
            self.cli_model_search_input
                .read(cx)
                .focus_handle(cx)
                .focus(window);
        }

        let review_page = crate::checkpoint_review::page::page(self, window, cx);
        let screen_hidden = self
            .checkpoint_review
            .as_ref()
            .is_some_and(|review| review.hides_the_screen());
        let sidebar_el = crate::projects_sidebar::projects_sidebar(self, window, cx);
        let right_panel_el = crate::context_rail::context_rail(self, window, cx);
        let right_panel_open = right_panel_el.is_some();
        let topline_height = if window.viewport_size().height < px(700.0) {
            px(36.0)
        } else {
            px(44.0)
        };

        let transition_opacity = match active_transition {
            Some((PageTransitionKind::RailSlide { .. }, t)) => 0.85 + 0.15 * t,
            Some((PageTransitionKind::HomeZoomIn, t)) => 0.78 + 0.22 * t,
            Some((PageTransitionKind::HomeZoomOut, t)) => 0.80 + 0.20 * t,
            None => 1.0,
        };
        let transition_offset_y = if motion::reduced_motion() {
            0.0
        } else {
            match active_transition {
                Some((
                    PageTransitionKind::RailSlide {
                        from_index,
                        to_index,
                    },
                    t,
                )) => {
                    let dir = if to_index >= from_index { 1.0 } else { -1.0 };
                    dir * (1.0 - t) * 14.0
                }
                Some((PageTransitionKind::HomeZoomIn, t)) => (1.0 - t) * 10.0,
                Some((PageTransitionKind::HomeZoomOut, t)) => -(1.0 - t) * 10.0,
                None => 0.0,
            }
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::canvas())
            .text_color(theme::text())
            .font_family(theme::ui_font())
            // Named so bindings can exclude a descendant (Tab stays with the code editor).
            .key_context("Shell")
            // Where the keyboard starts: zero-size, so no click ever lands on it.
            .child(div().absolute().size_0().track_focus(&self.shell_focus))
            .on_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if key == "escape" && !event.keystroke.modifiers.modified() {
                    if model.handle_shell_escape(window, cx) {
                        cx.stop_propagation();
                    }
                    return;
                }
                // The Logs step through the runs of an agent with Alt and the arrows.
                if model.active_view() == AppView::Logs
                    && matches!(key, "left" | "right")
                    && event.keystroke.modifiers == Modifiers::alt()
                    && !model.command_palette.open
                    && !model.settings_modal.open
                    && model.logs_key(event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if model.active_view() == AppView::Workspace
                    && event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt
                    && !event.keystroke.modifiers.platform
                    && !model.command_palette.open
                    && !model.settings_modal.open
                    && model.ws_ctrl_key(event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                // `g` + letter navigation chords (only when no modifiers, no modal/palette open,
                // and focus is not inside a text input / editor).
                if event.keystroke.modifiers.modified()
                    || model.command_palette.open
                    || model.settings_modal.open
                    || model.forge.new_open
                {
                    return;
                }
                let in_text_context = window.focused(cx).is_some_and(|handle| {
                    handle != model.shell_focus
                        && handle != model.review_focus
                        && !(handle == model.canvas.focus && model.canvas.editing_label.is_none())
                        && !model.projects_sidebar.owns_focus(&handle)
                        && !model.work_panel.owns_panel_focus(&handle)
                        && !model.screen_owns_focus(window, cx)
                });
                if in_text_context {
                    return;
                }
                let now = Instant::now();
                if model.active_view() == AppView::Pulsations
                    && !model.shell_motion.is_g_chord_active(now)
                    && model.pulsations_key(event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if model.active_view() == AppView::Logs
                    && !model.shell_motion.is_g_chord_active(now)
                    && model.logs_key(event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if model.active_view() == AppView::Vault
                    && !model.shell_motion.is_g_chord_active(now)
                    && model.observatory_key(event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if model.active_view() == AppView::Workspace
                    && !model.shell_motion.is_g_chord_active(now)
                    && model.ws_key(event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if model.shell_motion.is_g_chord_active(now) {
                    if let Some(target) = model.shell_motion.consume_g_chord(key, now) {
                        model.dispatch_ui_command(
                            UiCommand::Navigate(target),
                            "g-chord",
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }
                } else if key == "g" {
                    model.shell_motion.arm_g_chord();
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|model, _: &SelectHomeView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Home),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectForgeView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Forge),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectPulsationsView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Pulsations),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectVaultView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Vault),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectAgentsView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Agents),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectLogsView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Logs),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectLearningView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Learning),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectChatView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Chat),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectNotesView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Notes),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectCanvasView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Canvas),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectWorkspaceView, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::Navigate(AppView::Workspace),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &SelectSettingsView, window, cx| {
                model.dispatch_ui_command(UiCommand::ToggleSettings, "shortcut", window, cx);
            }))
            .on_action(cx.listener(|model, _: &OpenCommandPalette, window, cx| {
                model.dispatch_ui_command(UiCommand::OpenCommandPalette, "shortcut", window, cx);
            }))
            .on_action(cx.listener(|model, _: &NextNeedsYou, window, cx| {
                model.dispatch_ui_command(UiCommand::NextNeedsYou, "shortcut", window, cx);
            }))
            .on_action(cx.listener(|model, _: &PreviousSection, _, cx| {
                if !model.covers_the_screen() {
                    model.cycle_current_section(-1, cx);
                }
            }))
            .on_action(cx.listener(|model, _: &NextSection, _, cx| {
                if !model.covers_the_screen() {
                    model.cycle_current_section(1, cx);
                }
            }))
            .capture_key_up(cx.listener(|model, event: &gpui::KeyUpEvent, _, _| {
                if event.keystroke.key == "enter" {
                    model.shell_motion.primary_down = None;
                }
            }))
            .on_action(cx.listener(|model, _: &RunPrimaryFlowStep, window, cx| {
                // Held down, it would answer the next thing before it was read.
                if !model.shell_motion.presses_primary(Instant::now()) {
                    return;
                }
                // What lies over the screen has its own answers: the ones under it stay put.
                if model.settings_modal.open
                    || model.command_palette.open
                    || model.covers_the_screen()
                {
                    return;
                }
                if model.active_view() == AppView::Canvas && model.canvas.editing_label.is_some() {
                    model.commit_canvas_label(cx);
                    if model.canvas.editing_label.is_none() {
                        model.canvas.focus.focus(window);
                    }
                    cx.stop_propagation();
                    return;
                }
                if model.active_view() == AppView::Home {
                    model.home_primary(window, cx);
                    return;
                }
                if let Some(step) = crate::flow::next_steps(model, cx).into_iter().next() {
                    model.run_next_step(step.target, window, cx);
                }
            }))
            .on_action(cx.listener(|model, _: &PreviousChatQuestion, _, cx| {
                if model.active_view() == AppView::Chat && !model.settings_modal.open {
                    model.step_chat_question(false, cx);
                }
            }))
            .on_action(cx.listener(|model, _: &NextChatQuestion, _, cx| {
                if model.active_view() == AppView::Chat && !model.settings_modal.open {
                    model.step_chat_question(true, cx);
                }
            }))
            .on_action(cx.listener(|model, _: &ToggleProjectsSidebar, window, cx| {
                model.dispatch_ui_command(UiCommand::ToggleProjectsSidebar, "shortcut", window, cx);
            }))
            .on_action(cx.listener(|model, _: &SearchProject, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::OpenWorkPanelTab(crate::work_panel::WorkPanelTab::Search),
                    "shortcut",
                    window,
                    cx,
                );
            }))
            .on_action(cx.listener(|model, _: &ToggleContextRail, window, cx| {
                model.dispatch_ui_command(UiCommand::ToggleWorkPanel, "shortcut", window, cx);
            }))
            .on_action(cx.listener(|model, _: &ToggleCompanionDock, _, cx| {
                model.toggle_companion_dock(cx);
            }))
            .on_action(cx.listener(|model, _: &ToggleAgentDock, window, cx| {
                model.dispatch_ui_command(UiCommand::ToggleAgentDock, "shortcut", window, cx);
            }))
            .on_action(cx.listener(|model, _: &FocusNextControl, window, cx| {
                model.move_keyboard_focus(true, window, cx);
            }))
            .on_action(cx.listener(|model, _: &FocusPreviousControl, window, cx| {
                model.move_keyboard_focus(false, window, cx);
            }))
            .child(header(self, unread, window, cx))
            .children(crate::sky_view::persistent_red_banner(self, cx))
            .child(
                div()
                    .id("shell-body")
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(nav_rail(
                        self,
                        active,
                        badges,
                        self.settings_modal.open,
                        (self.projects_sidebar.open, projects_trigger),
                        window,
                        now,
                        cx,
                    ))
                    .when_some(sidebar_el, |body, sidebar| body.child(sidebar))
                    .child(
                        // The screen and its panel; a review lies over both and moves neither.
                        div()
                            .id("shell-stage")
                            .relative()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(crate::checkpoint_review::covered::covered(
                                div()
                                    .id("shell-center")
                                    .debug_selector(|| "shell-center".into())
                                    .relative()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .pb(px(8.0).max(self.agent_dock_inset()))
                                    .when(!right_panel_open, |center| center.pr_2())
                                    .child(
                                        // Keep `#shell-frame` a flex row (not a column) so inner reading
                                        // columns (`chat_view::centred`) keep exact width measurement in
                                        // GPUI/Taffy; the top breadcrumb line sits in its top padding,
                                        // mirroring how the bottom agent dock sits in `#shell-center`.
                                        div()
                                            .id("shell-frame")
                                            .debug_selector(|| "shell-frame".into())
                                            .relative()
                                            .flex()
                                            .flex_1()
                                            .min_w_0()
                                            .min_h_0()
                                            .pt(topline_height)
                                            .rounded_lg()
                                            .card_corners()
                                            .border_1()
                                            .border_color(theme::border())
                                            .frame()
                                            .bg(theme::surface())
                                            .overflow_hidden()
                                            .opacity(transition_opacity)
                                            .child({
                                                // What a trip from the Home grows to.
                                                let frame = self.home_v4.frame.clone();
                                                gpui::canvas(
                                                    move |bounds, _, _| frame.set(bounds),
                                                    |_, _, _, _| {},
                                                )
                                                .absolute()
                                                .inset_0()
                                            })
                                            .child(
                                                div()
                                                    .relative()
                                                    .flex()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .min_h_0()
                                                    .when(
                                                        transition_offset_y.abs() > 0.05,
                                                        |wrap| wrap.top(px(transition_offset_y)),
                                                    )
                                                    .child(content_panel(self, active, window, cx)),
                                            )
                                            .child(top_breadcrumb_line(
                                                self,
                                                active,
                                                right_panel_open,
                                                panel_reveal_progress,
                                                topline_height,
                                                window,
                                                cx,
                                            )),
                                    )
                                    .children(agent_dock),
                                screen_hidden,
                            ))
                            .when_some(right_panel_el, |body, rail| {
                                body.child(crate::checkpoint_review::covered::covered(
                                    rail,
                                    screen_hidden,
                                ))
                            })
                            .children(review_page.map(|page| {
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .right(px(8.0))
                                    .bottom(px(8.0))
                                    .child(page)
                            })),
                    ),
            )
            .child(status_bar(self, badges, cx))
            .child(self.notification_overlay(window, cx))
            .children(crate::home_v4::trip::overlay(self, window, cx))
            .child(crate::companion_dock_view::dock(self, window, cx))
            .children(
                crate::companion_flight::overlay(self, window)
                    .map(|flight| gpui::deferred(flight).with_priority(13)),
            )
            .children(crate::quota_ring::card(self, window, cx))
            .children(crate::needs_you::card::overlay(self, window, cx))
            .when_some(self.choice_menu.clone(), |d, menu| {
                d.child(gpui::deferred(menu).with_priority(20))
            })
            .when(self.forge.new_open, |panel| {
                // The first Forge turns a task of its own into a feature.
                panel.child(if self.forge.capture_feature {
                    crate::forge_view::capture_overlay(self, cx)
                } else {
                    crate::forge_v4::capture::overlay(self, cx)
                })
            })
            .when(self.resolution.read(cx).expanded.is_some(), |panel| {
                panel.child(crate::resolution_view::expanded_conversation(self, cx))
            })
            .children(self.command_palette_overlay(window, cx))
            .children(self.settings_modal_overlay(window, cx))
            .children(crate::sky_view::branch_switcher_overlay(self, window, cx))
            // Over every sheet and menu: closing with agents at work waits for an answer.
            .children(
                self.safety_surface(cx)
                    .map(|surface| gpui::deferred(surface).with_priority(40)),
            )
            .children(crate::visual_qa::component_gallery(self, cx))
            .children(crate::visual_qa::icon_gallery(self, window))
            .children(crate::visual_qa::ring_gallery(self))
            .children(crate::visual_qa::font_specimen(self, window, cx))
    }
}

pub(crate) fn topline_show_panel_opacity(forced_collapsed: bool, reveal_opacity: f32) -> f32 {
    if forced_collapsed {
        if crate::appearance::profiles::active().is_v4() {
            0.55
        } else {
            1.0
        }
    } else {
        reveal_opacity
    }
}

/// Top breadcrumb line inside `#shell-frame` (`N304`, `R144`, `4.6.6`, `N211`, `N238`):
/// `[Back to Home]? · [Repo] project › [Branch] branch › Screen [› sub-item]    [Search] [Show panel]?`
fn top_breadcrumb_line(
    model: &AppModel,
    active: AppView,
    right_panel_open: bool,
    panel_reveal_progress: Option<f32>,
    height: gpui::Pixels,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let project_name = model
        .workspace
        .read(cx)
        .root_path
        .as_ref()
        .and_then(|root| {
            std::path::Path::new(root.as_ref())
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        });
    let branch_info = model.displayed_branch(cx);
    let is_git_repo = model.sky.is_git_repo();
    let sub_item = active_sub_item_label(model, active, cx);
    let companion = active == AppView::Chat;
    let pulsations = active == AppView::Pulsations;
    // The Home looks at every project: its filter takes the place of the open one.
    let home = active == AppView::Home;
    let observatory = active == AppView::Vault;
    let crumbs = if observatory {
        crate::observatory_v4::view::crumbs(model, cx)
    } else {
        Vec::new()
    };
    let note_crumb = (active == AppView::Notes)
        .then(|| crate::notes_v4::crumbs(model))
        .flatten();
    let has_sub_item = sub_item.is_some() || !crumbs.is_empty() || note_crumb.is_some();
    let forge = active == AppView::Forge;
    let logs = active == AppView::Logs;
    let workspace = active == AppView::Workspace;
    // Notes looks at every project too, and is not of a branch.
    let notes = active == AppView::Notes;
    // The journey a break belongs to, on the way back from its page.
    let outer_forge = forge
        .then(|| crate::forge_v4::view::place_words(model))
        .filter(|places| places.len() > 1)
        .map(|places| places[0].clone());
    // The pulse a run belongs to, on the way back from inside it.
    let outer_place = pulsations
        .then(|| crate::pulsations_v4::view::place_words(model))
        .into_iter()
        .flatten()
        .find_map(|(words, target)| Some((words, target?)));
    // Too narrow even with the projects closed.
    let forced_collapsed =
        window.viewport_size().width < crate::sizing::CONTEXT_RAIL_AUTO_COLLAPSE_BELOW;
    let reveal_opacity = panel_reveal_progress.unwrap_or(1.0);

    let separator = || crate::widgets::icon(Icon::ChevronRight, px(11.0), theme::text_subtle());
    div()
        .id("shell-topline")
        .debug_selector(|| "shell-topline".into())
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .h(height)
        .pl(px(14.0))
        .pr(px(10.0))
        .divider(Side::Bottom)
        .bg(theme::surface())
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .text_size(px(13.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(
                    model.shell_motion.entered_from_home && active != AppView::Home,
                    |row| {
                        row.child(
                            div()
                                .id("topline-back-home")
                                .debug_selector(|| "topline-back-home".into())
                                .flex_shrink_0()
                                .px_2()
                                .py(px(3.0))
                                .rounded_full()
                                .border_1()
                                .border_color(theme::border())
                                .frame()
                                .bg(theme::surface_raised())
                                .text_color(theme::text_muted())
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::surface_hover()).text_color(theme::text()))
                                .flex()
                                .items_center()
                                .gap_1()
                                .on_click(cx.listener(|model, _, window, cx| {
                                    model.dispatch_ui_command(
                                        UiCommand::BackToHome,
                                        "topline",
                                        window,
                                        cx,
                                    );
                                }))
                                .child(crate::widgets::icon(
                                    Icon::ChevronLeft,
                                    px(12.0),
                                    theme::text_muted(),
                                ))
                                .child("Back to Home"),
                        )
                    },
                )
                .children(model.visit.as_ref().map(|visit| {
                    div()
                        .id("topline-visit-back")
                        .debug_selector(|| "topline-visit-back".into())
                        .flex_shrink_0()
                        .pl(px(6.0))
                        .pr(px(10.0))
                        .py(px(3.0))
                        .rounded_full()
                        .border_1()
                        .border_color(theme::mix(theme::needs(), theme::border(), 0.45))
                        .bg(theme::needs_soft())
                        .text_size(px(12.5))
                        .text_color(theme::words(theme::needs()))
                        .cursor_pointer()
                        .hover(|s| s.border_color(theme::needs()))
                        .flex()
                        .items_center()
                        .gap_1()
                        .tooltip(crate::widgets::text_tooltip(
                            "You came from what needs you. This goes back to the same place.",
                        ))
                        .on_click(cx.listener(|model, _, _, cx| {
                            model.end_visit(cx);
                        }))
                        .child(crate::widgets::icon(
                            Icon::ChevronLeft,
                            px(12.0),
                            theme::needs(),
                        ))
                        .child(if visit.to_project.is_empty() {
                            format!("Back to {}", visit.from.view.short_label())
                        } else {
                            format!("Back to {}", visit.from.project_name)
                        })
                }))
                .when(companion, |row| row.child(companion_scope_chip(model, cx)))
                .when(home, |row| {
                    row.child(crate::home_v4::view::project_filter(model, cx))
                })
                .when(notes, |row| {
                    row.child(crate::notes_v4::project_chip(model, cx))
                })
                .when(!companion && !home && !notes, |row| {
                    row.child(
                        div()
                            .id("topline-project")
                            .debug_selector(|| "topline-project".into())
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_color(theme::text_muted())
                            .child(crate::animated_icon::AnimatedIcon::interactive(
                                "topline-repo-icon",
                                Icon::Repo,
                                px(13.0),
                                theme::text_subtle(),
                            ))
                            .child(
                                div()
                                    .max_w(px(160.0))
                                    .truncate()
                                    .child(project_name.unwrap_or_else(|| "All projects".into())),
                            ),
                    )
                })
                .when(pulsations && branch_info.is_some(), |row| {
                    row.child(separator())
                        .child(crate::pulsations_v4::view::branch_filter(model, cx))
                })
                .when(logs && branch_info.is_some(), |row| {
                    row.child(separator())
                        .child(crate::logs_v4::view::branch_filter(model, cx))
                })
                .when(workspace && branch_info.is_some(), |row| {
                    row.child(separator())
                        .child(crate::workspace_v4::view_bars::branch_filter(model, cx))
                })
                .when_some(
                    branch_info.clone().filter(|_| {
                        !companion && !pulsations && !home && !logs && !workspace && !notes
                    }),
                    |row, (branch_name, readonly)| {
                        let branch_ink = if readonly {
                            theme::accent()
                        } else {
                            theme::text_muted()
                        };
                        row.child(separator()).child(
                            div()
                                .id("topline-branch")
                                .debug_selector(|| "topline-branch".into())
                                .flex_shrink_0()
                                .py(px(2.0))
                                .rounded_md()
                                .control_corners()
                                .when(readonly, |b| {
                                    b.px(px(6.0))
                                        .bg(theme::accent_soft())
                                        .border_1()
                                        .border_color(theme::border())
                                        .frame()
                                })
                                .cursor_pointer()
                                .hover(|s| s.bg(theme::surface_hover()))
                                .flex()
                                .items_center()
                                .gap_1()
                                // An open menu speaks for itself.
                                .when(!model.sky.branch_switcher.dropdown_open, |b| {
                                    b.tooltip(crate::widgets::text_tooltip(if readonly {
                                    "You are looking at another branch. Click to go back to yours."
                                } else {
                                    "Current branch. Click to change it."
                                }))
                                })
                                .on_click(cx.listener(move |model, _, window, cx| {
                                    if readonly {
                                        model.dispatch_ui_command(
                                            UiCommand::InspectBranch(None),
                                            "topline-branch",
                                            window,
                                            cx,
                                        );
                                    } else {
                                        model.dispatch_ui_command(
                                            UiCommand::ToggleBranchDropdown,
                                            "topline-branch",
                                            window,
                                            cx,
                                        );
                                    }
                                }))
                                .relative()
                                .child({
                                    let anchor = model.sky.branch_switcher.anchor.clone();
                                    gpui::canvas(
                                        move |bounds, _, _| anchor.set(bounds),
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .inset_0()
                                })
                                .when(model.sky.branch_switcher.dropdown_open, |b| {
                                    b.bg(theme::surface_hover())
                                })
                                .child(crate::animated_icon::AnimatedIcon::interactive(
                                    "topline-branch-icon",
                                    Icon::GitBranch,
                                    px(12.0),
                                    branch_ink,
                                ))
                                .child(
                                    div()
                                        .when(is_git_repo, |el| {
                                            el.debug_selector(|| "sky-branch-selector".into())
                                        })
                                        .text_color(branch_ink)
                                        .max_w(px(160.0))
                                        .truncate()
                                        .child(branch_name),
                                )
                                .when(readonly, |b| {
                                    b.child(
                                        div()
                                            .id("topline-branch-exit-ro")
                                            .debug_selector(|| "topline-branch-exit-ro".into())
                                            .flex_shrink_0()
                                            .text_size(px(12.0))
                                            .text_color(theme::accent())
                                            .child("· read-only"),
                                    )
                                }),
                        )
                    },
                )
                .child(separator())
                .child(
                    div()
                        .id("topline-screen")
                        .debug_selector(|| "topline-screen".into())
                        .flex_shrink_0()
                        .font_weight(if has_sub_item {
                            FontWeight::NORMAL
                        } else {
                            theme::strong()
                        })
                        .text_color(if has_sub_item {
                            theme::text_muted()
                        } else {
                            theme::text()
                        })
                        .when(has_sub_item && active == AppView::Agents, |el| {
                            el.cursor_pointer()
                                .hover(|s| s.text_color(theme::text()))
                                .on_click(cx.listener(|model, _, _, cx| {
                                    model.select_pipelines_tab(
                                        crate::pipelines_v4::PipelinesTab::Canvas,
                                        cx,
                                    );
                                    model.zoom_out_pipelines_v4(cx);
                                }))
                        })
                        .when(has_sub_item && notes, |el| {
                            el.cursor_pointer()
                                .hover(|s| s.text_color(theme::text()))
                                .on_click(cx.listener(|model, _, _, cx| {
                                    crate::notes_v4::leave_to_wall(model, cx);
                                }))
                        })
                        .when(has_sub_item && logs, |el| {
                            el.cursor_pointer()
                                .hover(|s| s.text_color(theme::text()))
                                .on_click(cx.listener(|model, _, _, cx| model.close_log(cx)))
                        })
                        .when(has_sub_item && observatory, |el| {
                            el.cursor_pointer()
                                .hover(|s| s.text_color(theme::text()))
                                .on_click(cx.listener(|model, _, _, cx| model.see_whole_sky(cx)))
                        })
                        .when(has_sub_item && pulsations, |el| {
                            el.cursor_pointer()
                                .hover(|s| s.text_color(theme::text()))
                                .on_click(cx.listener(|model, _, _, cx| {
                                    model.go_in_pulsations(crate::pulsations_v4::Level::Lanes, cx);
                                }))
                        })
                        .when(
                            forge && model.forge_v4.place != crate::forge_v4::Place::Deliveries,
                            |el| {
                                el.cursor_pointer()
                                    .hover(|s| s.text_color(theme::text()))
                                    .on_click(cx.listener(|model, _, _, cx| {
                                        model.leave_forge_place(cx);
                                    }))
                            },
                        )
                        .child(active.short_label()),
                )
                .children(outer_forge.map(|words| {
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.0))
                        .child(separator())
                        .child(
                            div()
                                .id("topline-journey")
                                .debug_selector(|| "topline-journey".into())
                                .min_w_0()
                                .truncate()
                                .text_color(theme::text_muted())
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme::text()))
                                .on_click(cx.listener(|model, _, _, cx| model.close_rupture(cx)))
                                .child(words),
                        )
                }))
                .children(outer_place.map(|(words, target)| {
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(px(6.0))
                        .child(separator())
                        .child(
                            div()
                                .id("topline-pulse")
                                .debug_selector(|| "topline-pulse".into())
                                .text_color(theme::text_muted())
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme::text()))
                                .on_click(cx.listener(move |model, _, _, cx| {
                                    model.go_in_pulsations(target.clone(), cx);
                                }))
                                .child(words),
                        )
                }))
                .children(crumbs)
                .children(note_crumb.map(|words| {
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.0))
                        .child(separator())
                        .child(
                            div()
                                .debug_selector(|| "topline-note".into())
                                .min_w_0()
                                .truncate()
                                .font_weight(theme::strong())
                                .text_color(theme::text())
                                .child(words),
                        )
                }))
                .when_some(sub_item, |row, item| {
                    row.child(separator()).child(
                        div()
                            .id("topline-sub-item")
                            .debug_selector(|| "topline-sub-item".into())
                            .min_w_0()
                            .truncate()
                            .font_weight(theme::strong())
                            .text_color(theme::text())
                            .child(item),
                    )
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(active == AppView::Agents, |right| {
                    right.child(crate::pipelines_v4::canvas_view::topline_tabs(model, cx))
                })
                .when(companion, |right| right.child(companion_search(model, cx)))
                .when(pulsations, |right| {
                    right.child(crate::pulsations_v4::view::search(model, cx))
                })
                .when(home, |right| {
                    right.child(crate::home_v4::view::search(model, cx))
                })
                .when(forge, |right| {
                    right.child(crate::forge_v4::view::search(model, cx))
                })
                .when(logs, |right| {
                    right.child(crate::logs_v4::view::search(model, cx))
                })
                .when(observatory, |right| {
                    right.child(crate::observatory_v4::view::search(model, cx))
                })
                .when(workspace, |right| {
                    right.child(crate::workspace_v4::search::field(model, cx))
                })
                .when(notes, |right| {
                    right.child(crate::notes_v4::search(model, cx))
                })
                .when(
                    !companion
                        && !pulsations
                        && !home
                        && !forge
                        && !logs
                        && !observatory
                        && !workspace
                        && !notes,
                    |right| {
                        right.child(crate::widgets::small_icon_button(
                            "topline-search",
                            Icon::Search,
                            "Search commands and screens",
                            true,
                            cx,
                            |model, window, cx| {
                                model.dispatch_ui_command(
                                    UiCommand::OpenCommandPalette,
                                    "topline-search",
                                    window,
                                    cx,
                                );
                            },
                        ))
                    },
                )
                // `N211`: "Show panel" lives on the top breadcrumb line ONLY while the right panel
                // is hidden (and on views that host the work panel), keeping zero duplicate buttons.
                .when(!right_panel_open, |right| {
                    right.child(
                        div()
                            .id("topline-show-panel")
                            .debug_selector(|| "topline-show-panel".into())
                            .h(px(26.0))
                            .px(px(9.0))
                            .rounded(px(theme::RADIUS_BTN))
                            .control_corners()
                            .text_size(px(12.5))
                            .border_1()
                            .border_color(theme::border())
                            .frame()
                            .bg(theme::surface_raised())
                            .text_color(if forced_collapsed {
                                theme::text_subtle()
                            } else {
                                theme::text_muted()
                            })
                            .opacity(topline_show_panel_opacity(forced_collapsed, reveal_opacity))
                            .when(!forced_collapsed, |btn| {
                                btn.cursor_pointer()
                                    .hover(|s| {
                                        s.bg(theme::surface_hover()).text_color(theme::text())
                                    })
                                    .on_click(cx.listener(|model, _, window, cx| {
                                        model.dispatch_ui_command(
                                            UiCommand::ToggleWorkPanel,
                                            "topline-show-panel",
                                            window,
                                            cx,
                                        );
                                    }))
                            })
                            .tooltip(crate::widgets::text_tooltip(if forced_collapsed {
                                "Widen the window to show the work panel"
                            } else {
                                "Show panel"
                            }))
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                crate::animated_icon::AnimatedIcon::live(
                                    "topline-show-panel-anim",
                                    crate::live_icon::LiveIcon::PanelOpen,
                                    px(13.0),
                                    if forced_collapsed {
                                        theme::text_subtle()
                                    } else {
                                        theme::text_muted()
                                    },
                                )
                                .hover_pad(px(4.0)),
                            )
                            .child("Show panel"),
                    )
                }),
        )
        .into_any_element()
}

/// The scope of the Companion's list: every project, or one (`R103`).
fn companion_scope_chip(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let name = model
        .companion
        .project_filter
        .as_deref()
        .and_then(|id| model.companion.project_name(id))
        .map_or_else(|| "All projects".to_owned(), str::to_owned);
    let bounds = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let measured = bounds.clone();
    let key_bounds = bounds.clone();
    div()
        .id("companion-project-filter")
        .debug_selector(|| "companion-project-filter".into())
        .relative()
        .flex_shrink_0()
        .tab_index(0)
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(if model.companion.project_filter.is_some() {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_hover()))
        .focus_visible(|style| style.border_color(theme::accent()))
        .child(
            gpui::canvas(move |b, _, _| measured.set(b), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(crate::widgets::icon(
            Icon::Repo,
            px(12.0),
            theme::text_subtle(),
        ))
        .child(div().max_w(px(160.0)).truncate().child(name))
        .child(crate::widgets::icon(
            Icon::ChevronDown,
            px(11.0),
            theme::text_muted(),
        ))
        .on_click(
            cx.listener(move |model, event: &gpui::ClickEvent, window, cx| {
                if !crate::select_menu::released_key(event) {
                    model.open_select("companion-project-filter", bounds.get(), window, cx);
                }
            }),
        )
        .on_key_down(cx.listener(move |model, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space" | "down") {
                model.open_select("companion-project-filter", key_bounds.get(), window, cx);
                cx.stop_propagation();
            }
        }))
        .into_any_element()
}

/// The search over every message of every conversation (`QC2`).
fn companion_search(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(input) = model.companion.search_input.clone() else {
        return div().into_any_element();
    };
    let written = !model.companion.query.is_empty();
    div()
        .id("chat-search-field")
        .debug_selector(|| "chat-search-field".into())
        .relative()
        .w(px(240.0))
        .flex_shrink_0()
        .child(input)
        .child(
            div()
                .absolute()
                .left(px(9.0))
                .top(px(8.0))
                .child(crate::widgets::icon(
                    Icon::Search,
                    px(13.0),
                    theme::text_subtle(),
                )),
        )
        .when(written, |field| {
            field.child(div().absolute().right(px(3.0)).top(px(2.0)).child(
                crate::widgets::small_icon_button(
                    "chat-search-clear",
                    Icon::X,
                    "Clear the search",
                    true,
                    cx,
                    |model, _, cx| {
                        model.clear_companion_search(cx);
                    },
                ),
            ))
        })
        .into_any_element()
}

pub(crate) fn active_sub_item_label(model: &AppModel, active: AppView, cx: &App) -> Option<String> {
    match active {
        AppView::Chat => model
            .companion_tab_conversation(cx)
            .and_then(|id| model.companion_title(&id, cx)),
        AppView::Pulsations => crate::pulsations_v4::view::place_words(model)
            .last()
            .map(|(words, _)| words.clone()),
        AppView::Forge => crate::forge_v4::view::place_words(model).pop(),
        AppView::Logs => model.logs_v4.run().map(crate::logs_v4::data::Run::title),
        AppView::Agents => {
            if model.pipelines_v4.has_v4_workspace() {
                match model.pipelines_v4.active_tab {
                    crate::pipelines_v4::PipelinesTab::Terminals => Some("Terminals".into()),
                    crate::pipelines_v4::PipelinesTab::Resources => Some("Resources".into()),
                    crate::pipelines_v4::PipelinesTab::Canvas => match &model.pipelines_v4.zoom {
                        crate::pipelines_v4::PipelinesZoom::Overview => None,
                        crate::pipelines_v4::PipelinesZoom::InsidePipeline {
                            pipeline_id, ..
                        } => model
                            .pipelines_v4
                            .tile(pipeline_id)
                            .map(|t| t.title.clone())
                            .or_else(|| Some(pipeline_id.clone())),
                        crate::pipelines_v4::PipelinesZoom::InsideDrawing { drawing_id } => model
                            .pipelines_v4
                            .tile(drawing_id)
                            .map(|t| t.title.clone())
                            .or_else(|| Some("Architecture".into())),
                    },
                }
            } else {
                let agents = model.agents.read(cx);
                agents.selected_pipeline.as_ref().and_then(|id| {
                    agents
                        .pipelines
                        .pipelines
                        .iter()
                        .find(|p| &p.id == id)
                        .map(|p| p.name.clone())
                })
            }
        }
        AppView::Workspace => model
            .workspace_v4
            .current
            .as_ref()
            .map(|key| key.name().to_owned()),
        _ => None,
    }
}

/// The informational header: live execution readout in the centre,
/// and Needs-you + Command palette + quota + health + notifications on the right.
fn header(
    model: &AppModel,
    unread: usize,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> impl IntoElement {
    let needs_you = model.total_needs_you_count(cx);
    div()
        .id("header")
        .debug_selector(|| "header".into())
        .h(HEADER_HEIGHT)
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_3()
        .px_3()
        .bg(theme::canvas())
        // The rings keep their place and the right side its buttons; when room is short, the text in
        // the middle gives way.
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .children(crate::quota_ring::rings(model, cx)),
        )
        .child(
            div()
                .flex_initial()
                .min_w_0()
                .max_w(gpui::relative(0.55))
                .flex()
                .items_center()
                .justify_center()
                .child(header_context(model, window, cx)),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_end()
                .gap_1()
                .when(needs_you > 0 || model.needs_you.open, |right| {
                    right.child(crate::needs_you::card::counter(model, needs_you, cx))
                })
                .child(crate::widgets::icon_button(
                    "header-palette",
                    Icon::Command,
                    "Command palette",
                    model.command_palette.open,
                    None,
                    true,
                    cx,
                    |model, window, cx| {
                        model.dispatch_ui_command(
                            UiCommand::OpenCommandPalette,
                            "header-palette",
                            window,
                            cx,
                        );
                    },
                ))
                .child(header_health(model, cx))
                .child(crate::widgets::icon_button(
                    "notifications",
                    Icon::Bell,
                    "Notifications",
                    false,
                    Some(unread),
                    true,
                    cx,
                    |model, window, cx| {
                        model.dispatch_ui_command(
                            UiCommand::ToggleNotifications,
                            "header-notifications",
                            window,
                            cx,
                        );
                    },
                )),
        )
}

/// `1 needs you`, `5 need you`: the same words in the header and in the status bar.
fn needs_you_text(count: usize) -> String {
    if count == 1 {
        "1 needs you".into()
    } else {
        format!("{count} need you")
    }
}

/// Who has the turn in the pipelines of the open project: `Lince + Vidro · Tests ·
/// Implementation #43 · 18m`, and how many more run.
fn running_pipeline(model: &AppModel, cx: &App) -> Option<crate::pipeline_status::NowRunning> {
    use ikore_core::persistence_service::{SessionKind, SessionStatus};
    let open = model.open_project_id(cx)?;
    let mut running = model
        .projects_sidebar
        .projects
        .iter()
        .filter(|entry| entry.project.id == open)
        .flat_map(|entry| &entry.sessions)
        .filter(|session| {
            matches!(session.kind, SessionKind::Pipeline | SessionKind::Pulsation)
                && session.status == SessionStatus::Running
        });
    let session = running.next()?;
    let run = session.run.as_ref()?;
    let names: Vec<&str> = run
        .agents
        .iter()
        .filter_map(|agent| agent.name.as_deref())
        .collect();
    let role = run
        .agents
        .first()
        .map(|agent| crate::pipelines_v4::blocks::readable_id(&agent.id));
    let mut parts = Vec::new();
    if !names.is_empty() {
        parts.push(names.join(" + "));
    }
    parts.extend(role);
    parts.push(format!("{} #{}", session.title, run.number));
    parts.extend(crate::time::elapsed_since(&run.started_at));
    let more = running.count();
    Some(crate::pipeline_status::NowRunning {
        dot: theme::running(),
        tone: crate::pipeline_status::StatusTone::Active,
        text: parts.join(" · "),
        busy: true,
        also: (more > 0).then(|| format!("{more} more")),
    })
}

fn header_context(model: &AppModel, window: &Window, cx: &mut Context<AppModel>) -> AnyElement {
    let running = model
        .pulsations
        .read(cx)
        .active_jobs
        .is_empty()
        .then(|| running_pipeline(model, cx))
        .flatten();
    let (now, flagged) = {
        let pulsations = model.pulsations.read(cx);
        let agents = model.agents.read(cx);
        let flagged = pulsations
            .detail()
            .and_then(|detail| detail.layers.as_ref())
            .and_then(|layers| layers.worst_flagged())
            .map(|layer| (layer.state, layer.kind.title()));
        (
            running.unwrap_or_else(|| {
                crate::pipeline_status::NowRunning::derive(
                    pulsations,
                    agents.snapshot.as_ref(),
                    chrono::Local::now(),
                )
            }),
            flagged,
        )
    };
    let mut tooltip = match &now.also {
        Some(also) => format!("{} — also running: {also}", now.text),
        None => now.text.clone(),
    };
    if let Some((state, layer)) = flagged {
        tooltip = format!("{tooltip} · Layers: {layer} {}", state.label());
    }
    let tooltip = SharedString::from(tooltip);
    let compact_also = window.viewport_size().width < px(1280.0);
    div()
        .id("header-context")
        .debug_selector(|| "header-context".into())
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(8.0))
        .h(px(28.0))
        .px(px(14.0))
        .rounded_full()
        .border_1()
        .border_color(theme::border_strong())
        .bg(theme::surface())
        .tooltip(move |_, cx| {
            cx.new(|_| crate::widgets::Tooltip::new(tooltip.clone()))
                .into()
        })
        .child(crate::animated_icon::status_glyph_for_tone(
            "header-context-glyph",
            if now.busy {
                crate::pipeline_status::StatusTone::Active
            } else {
                now.tone
            },
            px(13.0),
            now.dot,
        ))
        .child(
            div()
                .min_w_0()
                .text_size(px(13.0))
                .text_color(if now.busy {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .text_ellipsis()
                .child(now.text),
        )
        .when_some(now.also, |pill, also| {
            pill.child(
                div()
                    .id("header-context-also")
                    .debug_selector(|| "header-context-also".into())
                    .flex_shrink_0()
                    .px_2()
                    .rounded_full()
                    .bg(theme::surface_raised())
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(if compact_also {
                        "+1".to_string()
                    } else {
                        format!("+ {also}")
                    }),
            )
        })
        .when_some(flagged, |pill, (state, _)| {
            pill.child(
                div()
                    .debug_selector(|| "header-layers-dot".into())
                    .flex_shrink_0()
                    .child(crate::widgets::status_dot(
                        crate::layers_view::state_style(state).1,
                    )),
            )
        })
        .into_any_element()
}

fn header_health(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let needs_resync = model.needs_resync();
    let cli_ready = model.agents.read(cx).snapshot.as_ref().map(|snapshot| {
        snapshot
            .discovery
            .iter()
            .filter(|cli| cli.state == ikore_core::terminals::CliAvailabilityState::Available)
            .count()
    });
    let providers = model
        .settings
        .read(cx)
        .snapshot
        .as_ref()
        .map(|snapshot| snapshot.connections.len());
    let mut facts = vec![format!("v{}", env!("CARGO_PKG_VERSION"))];
    if let Some(count) = cli_ready {
        facts.push(format!("CLIs ready: {count}"));
    }
    if let Some(count) = providers {
        facts.push(format!("providers: {count}"));
    }
    facts.push(if needs_resync {
        "Event stream out of sync".into()
    } else {
        "Event stream in sync".into()
    });
    let tooltip = SharedString::from(facts.join(" · "));
    let color = if needs_resync {
        theme::danger()
    } else {
        theme::success()
    };
    div()
        .id("header-health")
        .debug_selector(|| "header-health".into())
        .size(crate::widgets::ICON_BUTTON_SIZE)
        .flex()
        .items_center()
        .justify_center()
        .tooltip(move |_, cx| {
            cx.new(|_| crate::widgets::Tooltip::new(tooltip.clone()))
                .into()
        })
        .child(
            crate::animated_icon::AnimatedIcon::from_spec(
                "header-health-glyph",
                if needs_resync {
                    crate::animated_icon::IconHoverSpec::Clip(crate::animated_icon::AnimClip::Error)
                } else {
                    crate::animated_icon::IconHoverSpec::Live(crate::live_icon::LiveIcon::Health)
                },
                crate::animated_icon::PlayMode::HoverOneshot,
                crate::widgets::ICON_SIZE,
                color,
            )
            .hover_pad(px(9.0)),
        )
        .into_any_element()
}

/// Computes the exact Y top coordinate (relative to `#rail`) of the floating active marker
/// for any fractional slot index `0.0..=9.0`, spanning the 2 action buttons and 3 dividers.
pub(crate) fn rail_marker_top(
    marker_pos: f32,
    item_h: f32,
    action_h: f32,
    gap: f32,
    py: f32,
    div_my: f32,
) -> f32 {
    let div_h = 1.0 + 2.0 * div_my;
    let slot_top = |slot: usize| -> f32 {
        match slot {
            0 => py,
            1..=3 => {
                let y1 = py + item_h + 2.0 * action_h + 4.0 * gap + div_h;
                y1 + (slot - 1) as f32 * (item_h + gap)
            }
            4..=6 => {
                let y1 = py + item_h + 2.0 * action_h + 4.0 * gap + div_h;
                let y4 = y1 + 3.0 * (item_h + gap) + gap + div_h;
                y4 + (slot - 4) as f32 * (item_h + gap)
            }
            _ => {
                let y1 = py + item_h + 2.0 * action_h + 4.0 * gap + div_h;
                let y4 = y1 + 3.0 * (item_h + gap) + gap + div_h;
                let y7 = y4 + 3.0 * (item_h + gap) + gap + div_h;
                y7 + (slot.min(9) - 7) as f32 * (item_h + gap)
            }
        }
    };
    let clamped = marker_pos.clamp(0.0, 9.0);
    let lo = clamped.floor() as usize;
    let hi = clamped.ceil() as usize;
    let frac = clamped - lo as f32;
    let y_lo = slot_top(lo);
    let y_hi = slot_top(hi);
    y_lo + (y_hi - y_lo) * frac
}

/// The v4 `74 px` navigation rail (`N305`, `R141–R143`, `N201`):
/// - All 10 screens show animated Ikore Pulse icon + `10 px` label underneath (`64 × 48 px`,
///   responsive `64 × 34 px` below `740 px` window height so `960 × 640` never overflows).
/// - Action buttons (`New work`, `Projects`, `Settings`) stay icon-only (`64 × 34 px`,
///   `64 × 26 px` compact).
/// - Active screen uses a single Y-sliding neutral gray marker + `3 × 20 px` left bar that
///   glides vertically during transitions and softly illuminates passed items (`N201`).
#[allow(clippy::too_many_arguments)]
fn nav_rail(
    model: &AppModel,
    active: AppView,
    badges: TabBadges,
    settings_open: bool,
    (projects_open, projects_focus): (bool, gpui::FocusHandle),
    window: &Window,
    now: Instant,
    cx: &mut Context<AppModel>,
) -> impl IntoElement {
    let compact = window.viewport_size().height < px(740.0);
    let item_h_val = if compact { 34.0 } else { 48.0 };
    let action_h_val = if compact { 26.0 } else { 34.0 };
    let gap_val = if compact { 1.0 } else { 2.0 };
    let py_val = if compact { 4.0 } else { 8.0 };
    let div_my_val = if compact { 1.0 } else { 3.0 };
    let item_h = px(item_h_val);
    let action_h = px(action_h_val);
    let item_gap = px(gap_val);
    let active_idx = rail_view_index(active).unwrap_or(0);
    let marker_pos = model.shell_motion.rail_marker_position(active_idx, now);
    let marker_top = rail_marker_top(
        marker_pos,
        item_h_val,
        action_h_val,
        gap_val,
        py_val,
        div_my_val,
    );
    let bar_h = if compact { px(14.0) } else { px(20.0) };

    let mut rail = div()
        .id("rail")
        .debug_selector(|| "rail".into())
        .relative()
        .w(NAV_RAIL_WIDTH)
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .gap(item_gap)
        .py(px(py_val))
        .bg(theme::canvas())
        // Single floating Y-sliding elevator marker behind rail items (`N201`, `R141`, `R143`).
        .child(rail_marker_frame(marker_top, item_h, bar_h))
        .child(rail_screen_item(
            AppView::Home,
            0,
            active,
            marker_pos,
            None,
            item_h,
            compact,
            cx,
        ))
        .child(rail_action_button(
            "new-work",
            Icon::Plus,
            "New work",
            false,
            action_h,
            compact,
            None,
            cx,
            |model, window, cx| {
                model.dispatch_ui_command(UiCommand::NewWork, "rail-new-work", window, cx);
            },
        ))
        .child(rail_action_button(
            "rail-projects",
            if projects_open {
                Icon::FolderOpen
            } else {
                Icon::Folder
            },
            "Projects and branches",
            projects_open,
            action_h,
            compact,
            Some(projects_focus),
            cx,
            |model, window, cx| {
                model.dispatch_ui_command(
                    UiCommand::ToggleProjectsSidebar,
                    "rail-projects",
                    window,
                    cx,
                );
            },
        ));

    let mut slot_index = 1usize;
    for tab in AppTab::RAIL_ORDER {
        rail = rail.child(
            div()
                .w(px(36.0))
                .h_px()
                .my(px(div_my_val))
                .bg(theme::border()),
        );
        for view in tab.sub_views().iter().copied() {
            let badge = match view {
                AppView::Pulsations => Some(badges.engine_pending_decisions),
                AppView::Agents => Some(badges.agent_failed_runs),
                AppView::Chat => Some(badges.companion_streaming),
                AppView::Notes => Some(badges.notes_running),
                _ => None,
            };
            rail = rail.child(rail_screen_item(
                view, slot_index, active, marker_pos, badge, item_h, compact, cx,
            ));
            slot_index += 1;
        }
    }

    rail.child(div().flex_1()).child(rail_action_button(
        "rail-settings",
        Icon::Settings,
        "Settings",
        settings_open,
        action_h,
        compact,
        None,
        cx,
        |model, window, cx| {
            model.dispatch_ui_command(UiCommand::OpenSettings(None), "rail-settings", window, cx);
        },
    ))
}

pub(crate) fn rail_marker_frame(
    marker_top: f32,
    item_h: gpui::Pixels,
    bar_h: gpui::Pixels,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id("rail-elevator-marker")
        .debug_selector(|| "rail-elevator-marker".into())
        .absolute()
        .top(px(marker_top))
        .left(px(5.0))
        .w(px(64.0))
        .h(item_h)
        .rounded(px(theme::RADIUS_MD))
        .control_corners()
        .bg(theme::rail_marker_bg())
        .flex()
        .items_center()
        .child(
            div()
                .ml(px(1.0))
                .w(px(3.0))
                .h(bar_h)
                .rounded_full()
                .bg(theme::text()),
        )
}

/// Keep the name readable when the pointer rests on a narrow navigation button.
/// GPUI anchors a pointer tip at the cursor. Capture that same position once so
/// moving within the button cannot shift the tip while it is open.
fn rail_tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    struct RailTip {
        inset: gpui::Pixels,
        body: gpui::AnyView,
    }

    impl Render for RailTip {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().pl(self.inset).child(self.body.clone())
        }
    }

    let tip = crate::widgets::text_tooltip(text);
    move |window, cx| {
        let body = tip(window, cx);
        // Keyboard tips already open below the focused control.
        if window.focus_visible() || crate::appearance::profiles::active().is_v4() {
            return body;
        }
        let inset = (NAV_RAIL_WIDTH + px(4.0) - window.mouse_position().x).max(px(0.0));
        cx.new(|_| RailTip { inset, body }).into()
    }
}

#[allow(clippy::too_many_arguments)]
fn rail_screen_item(
    view: AppView,
    slot_index: usize,
    active: AppView,
    marker_pos: f32,
    badge_count: Option<usize>,
    height: gpui::Pixels,
    compact: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let effective_active = if active == AppView::Canvas {
        AppView::Agents
    } else {
        active
    };
    let selected = effective_active == view;
    let dist = (marker_pos - slot_index as f32).abs();
    // Smoothly illuminates items the vertical rail marker glides across (`N201`).
    let passing = !selected && dist < 0.75;
    let id = SharedString::from(format!("rail-nav-{}", view.id()));
    let debug_id = id.clone();
    let area_id = format!("rail-area-{}", view.id());
    let anim_id = format!("rail-anim-{}", view.id());
    let ink = if selected {
        theme::text()
    } else if passing {
        theme::mix(theme::text(), theme::text_muted(), 1.0 - dist)
    } else {
        theme::text_muted()
    };
    let spec = if view == AppView::Workspace {
        // The Workspace has a drawing of its own, or it would repeat the folder of Projects.
        crate::animated_icon::IconHoverSpec::Live(crate::live_icon::LiveIcon::Workspace)
    } else {
        crate::animated_icon::interactive_hover_spec(view.icon())
    };
    let has_new = badge_count.is_some_and(|c| c > 0);

    let v4 = crate::appearance::profiles::active().is_v4();
    let button = div()
        .id(id)
        .debug_selector(move || debug_id.to_string())
        .relative()
        .flex_shrink_0()
        .w(px(64.0))
        .h(height)
        .rounded(px(theme::RADIUS_MD))
        .control_corners()
        .border_1()
        .border_color(gpui::transparent_black())
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(if compact { px(1.0) } else { px(3.0) })
        .cursor_pointer()
        .tab_index(0)
        .text_color(ink)
        .when(!selected, |item| {
            item.hover(|s| s.bg(theme::rail_marker_bg()).text_color(theme::text()))
        })
        .focus_visible(move |s| {
            if v4 {
                s.border_color(theme::accent())
            } else {
                s.border_2().border_color(theme::accent())
            }
        })
        .tooltip(rail_tooltip(view.short_label()))
        .on_click(cx.listener(move |model, _, window, cx| {
            model.dispatch_ui_command(UiCommand::Navigate(view), "rail", window, cx);
        }))
        .child(
            crate::animated_icon::AnimatedIcon::from_spec(
                anim_id,
                spec,
                crate::animated_icon::PlayMode::HoverOneshot,
                if compact { px(16.0) } else { px(20.0) },
                ink,
            )
            .hover_color(theme::text()),
        )
        .child(
            div()
                .w(px(60.0))
                .text_center()
                .text_size(if compact { px(9.0) } else { px(10.0) })
                .line_height(if compact { px(10.0) } else { px(12.0) })
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .truncate()
                .child(view.short_label()),
        )
        // "Something new" indicator dot at top-right (`N305`, `R143`).
        .when(has_new, |item| {
            let count = badge_count.unwrap_or(0);
            let dot_id = SharedString::from(format!("rail-dot-{}", view.id()));
            item.child(
                div()
                    .id(dot_id)
                    .absolute()
                    .top(px(4.0))
                    .right(px(6.0))
                    .size(px(7.0))
                    .rounded_full()
                    .bg(if view == AppView::Pulsations {
                        theme::words(theme::needs())
                    } else if view == AppView::Agents {
                        theme::danger()
                    } else {
                        theme::accent()
                    })
                    .tooltip(rail_tooltip(format!("{count} item(s) needing attention"))),
            )
        });
    crate::live_icon::LiveArea::new(area_id, button, None).into_any_element()
}

/// Icon-only rail action button (`64 × 34 px`, no label underneath per `N305`).
#[allow(clippy::too_many_arguments)]
fn rail_action_button(
    id: &'static str,
    glyph: Icon,
    tooltip_text: &'static str,
    selected: bool,
    height: gpui::Pixels,
    compact: bool,
    focus_handle: Option<gpui::FocusHandle>,
    cx: &mut Context<AppModel>,
    handler: impl Fn(&mut AppModel, &mut Window, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    let anim_id = format!("rail-action-anim:{id}");
    let ink = if selected {
        theme::text()
    } else {
        theme::text_muted()
    };
    let v4 = crate::appearance::profiles::active().is_v4();
    let button = div()
        .id(id)
        .debug_selector(move || id.to_string())
        .relative()
        .flex_shrink_0()
        .w(px(64.0))
        .h(height)
        .rounded(px(theme::RADIUS_MD))
        .control_corners()
        .border_1()
        .border_color(gpui::transparent_black())
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tab_index(0)
        .text_color(ink)
        .when(selected, |b| b.bg(theme::rail_marker_bg()))
        .hover(|s| s.bg(theme::rail_marker_bg()).text_color(theme::text()))
        .focus_visible(move |s| {
            if v4 {
                s.border_color(theme::accent())
            } else {
                s.border_2().border_color(theme::accent())
            }
        })
        .tooltip(rail_tooltip(tooltip_text))
        .on_click(cx.listener(move |model, _, window, cx| {
            handler(model, window, cx);
        }))
        .child(
            crate::animated_icon::AnimatedIcon::interactive(
                anim_id,
                glyph,
                if compact { px(16.0) } else { px(20.0) },
                ink,
            )
            .hover_color(theme::text()),
        );
    crate::live_icon::LiveArea::new(format!("rail-area:{id}"), button, focus_handle)
        .into_any_element()
}

fn content_panel(
    model: &mut AppModel,
    active: AppView,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    match active {
        AppView::Home | AppView::Settings => crate::home_v4::view::home_panel(model, window, cx),
        AppView::Forge => crate::forge_v4::view::forge_panel(model, window, cx),
        AppView::Workspace => crate::workspace_v4::view::workspace_screen(model, window, cx),
        AppView::Pulsations => pulsations_screen(model, window, cx),
        AppView::Vault => crate::observatory_v4::view::observatory_screen(model, window, cx),
        AppView::Chat => chat_panel(model, cx),
        AppView::Notes => crate::notes_v4::notes_screen(model, window, cx),
        AppView::Canvas => crate::canvas_view::canvas_panel(model, cx),
        AppView::Agents => agents_panel(model, window, cx),
        AppView::Learning => crate::learning_view::learning_panel(model, cx),
        AppView::Logs => crate::logs_v4::view::logs_screen(model, window, cx),
    }
}

fn status_segment(
    id: &'static str,
    color: gpui::Rgba,
    glyph: Option<Icon>,
    content: impl IntoElement,
    target: FlowTarget,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let v4 = crate::appearance::profiles::active().is_v4();
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .text_color(theme::words(color))
        .when(v4, |segment| {
            segment.hover(|style| style.opacity(theme::HOVER_OPACITY))
        })
        .when(!v4, |segment| {
            segment
                .tab_index(0)
                .px(px(4.0))
                .rounded_sm()
                .control_corners()
                .border_1()
                .border_color(gpui::transparent_black())
                .hover(|style| style.bg(theme::surface_hover()))
                .focus_visible(|style| {
                    style
                        .bg(theme::surface_hover())
                        .border_2()
                        .border_color(theme::accent())
                        .px(px(3.0))
                })
        })
        .on_click(
            cx.listener(move |model, _, window, cx| {
                model.run_next_step(target.clone(), window, cx)
            }),
        )
        .when_some(glyph, |segment, glyph| {
            segment.child(crate::widgets::icon(glyph, px(12.0), color))
        })
        .child(content)
        .into_any_element()
}

fn status_readout(
    id: &'static str,
    glyph: Option<Icon>,
    text: impl Into<SharedString>,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .items_center()
        .gap_1()
        .font_family(theme::code_font())
        .text_color(theme::text_muted())
        .when_some(glyph, |readout, glyph| {
            readout.child(crate::widgets::icon(glyph, px(12.0), theme::text_muted()))
        })
        .child(text.into())
        .into_any_element()
}

/// Compact token count for the footer (`18.4k`, `2.1M`).
pub(crate) fn compact_count(value: u64) -> String {
    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 1_000 {
        format!("{:.1}k", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

fn status_bar(model: &AppModel, badges: TabBadges, cx: &mut Context<AppModel>) -> impl IntoElement {
    let status = model.status().clone();
    let event_count = model.event_count();
    let needs_resync = model.needs_resync();
    let hitl_count = badges.engine_awaiting_hitl;
    let needs_you = model.total_needs_you_count(cx);
    let (cli_active, cli_cap) = (
        model.pipelines_v4.cli_active_units,
        model.pipelines_v4.cli_cap,
    );
    let model_pull = match model.model_pull_status() {
        Some(ModelPullEvent::Started { .. }) => Some("Pulling embedding model".to_string()),
        Some(ModelPullEvent::Progress {
            completed, total, ..
        }) if *total > 0 => Some(format!(
            "Pulling model {}%",
            completed.saturating_mul(100) / total
        )),
        Some(ModelPullEvent::Progress { .. }) => Some("Pulling embedding model".to_string()),
        _ => None,
    };
    let tokens = model
        .pulsations
        .read(cx)
        .usage
        .summary
        .as_ref()
        .and_then(|summary| summary.totals.total_tokens)
        .map(|tokens| tokens.max(0) as u64);
    let clock = model.footer_clock().clone();
    let (status_glyph, status_dot_color) =
        crate::animated_icon::status_bar_glyph(&status, needs_resync);
    div()
        .id("status-bar")
        .debug_selector(|| "status-bar".into())
        .h(STATUS_BAR_HEIGHT)
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px_3()
        .bg(theme::canvas())
        .text_xs()
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .child(crate::animated_icon::status_glyph(
                    "status-bar-glyph",
                    status_glyph,
                    px(13.0),
                    status_dot_color,
                ))
                .child(
                    div()
                        .min_w_0()
                        .text_ellipsis()
                        .text_color(if needs_resync {
                            theme::danger()
                        } else {
                            theme::text_muted()
                        })
                        .child(status),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .when(needs_you > 0, |seg| {
                    seg.child(status_segment(
                        "status-hitl",
                        theme::needs(),
                        Some(Icon::TriangleAlert),
                        needs_you_text(needs_you),
                        FlowTarget::View(AppView::Pulsations),
                        cx,
                    ))
                })
                .when_some(model_pull, |seg, label| {
                    seg.child(status_segment(
                        "status-model-pull",
                        theme::accent(),
                        Some(Icon::Download),
                        label,
                        FlowTarget::Settings(SettingsPage::Embeddings),
                        cx,
                    ))
                })
                .when(model.active_view() == AppView::Workspace, |seg| {
                    seg.children(crate::workspace_v4::view::status_left(model))
                })
                .when(model.active_view() == AppView::Notes, |seg| {
                    seg.children(crate::notes_v4::status_segments(model))
                })
                .children(crate::notes_v4::voice_segment(model))
                .when(cli_active > 0, |seg| {
                    seg.child(status_readout(
                        "status-clis",
                        Some(Icon::Bot),
                        format!("{cli_active} of {cli_cap} CLIs"),
                    ))
                })
                .when(needs_you == 0 && cli_active == 0, |seg| {
                    seg.child(
                        div()
                            .text_color(theme::text_subtle())
                            .child("Nothing waits for you"),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(agent_console_item(model, hitl_count, cx))
                .when_some(tokens, |right, tokens| {
                    right.child(status_readout(
                        "status-tokens",
                        Some(Icon::Zap),
                        format!("{} tok", compact_count(tokens)),
                    ))
                })
                .child(status_segment(
                    "status-events",
                    theme::text_muted(),
                    None,
                    if event_count == 1 {
                        "1 event".to_owned()
                    } else {
                        format!("{event_count} events")
                    },
                    FlowTarget::View(AppView::Logs),
                    cx,
                ))
                .when(model.active_view() == AppView::Workspace, |right| {
                    right.children(crate::workspace_v4::view::status_right(model, cx))
                })
                .child(status_readout(
                    "status-version",
                    None,
                    format!("v{}", env!("CARGO_PKG_VERSION")),
                ))
                .child(status_readout("status-clock", Some(Icon::Clock), clock)),
        )
}

fn agent_console_item(
    model: &AppModel,
    hitl_count: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (color, label, attention) = model.agent_console_status(cx);
    let attention = attention + hitl_count;
    let v4 = crate::appearance::profiles::active().is_v4();
    div()
        .id("status-agent-console")
        .debug_selector(|| "status-agent-console".into())
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .rounded_sm()
        .control_corners()
        .when(!v4, |item| {
            item.tab_index(0)
                .px(px(4.0))
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(|style| {
                    style
                        .bg(theme::surface_hover())
                        .border_2()
                        .border_color(theme::accent())
                        .px(px(3.0))
                })
        })
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_hover()))
        .tooltip(crate::widgets::text_tooltip(
            "Show or hide the agent console",
        ))
        .on_click(cx.listener(|model, _, window, cx| {
            model.dispatch_ui_command(
                UiCommand::ToggleAgentDock,
                "status-agent-console",
                window,
                cx,
            );
        }))
        .when_some(color, |item, color| {
            item.child(crate::widgets::status_dot(color))
        })
        .child(
            div()
                .max_w(px(320.0))
                .truncate()
                .text_color(theme::text_muted())
                .child(label),
        )
        .when(attention > 0, |item| {
            let (ink, fill) = theme::attention_badge();
            item.child(
                div()
                    .px_1()
                    .rounded_full()
                    .bg(fill)
                    .text_color(ink)
                    .child(attention.to_string()),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[test]
    fn qa_window_size_accepts_only_supported_finite_dimensions() {
        assert_eq!(parse_qa_window_size("1024x768"), Some((1024.0, 768.0)));
        assert_eq!(
            parse_qa_window_size(" 2560 X 1440 "),
            Some((2560.0, 1440.0))
        );
        assert_eq!(parse_qa_window_size("959x768"), None);
        assert_eq!(parse_qa_window_size("1024x639"), None);
        assert_eq!(parse_qa_window_size("NaNx768"), None);
        assert_eq!(parse_qa_window_size("invalid"), None);
    }

    #[test]
    fn section_shortcuts_match_what_the_keyboard_layout_reads() {
        struct ShiftedPunctuation;
        impl gpui::PlatformKeyboardMapper for ShiftedPunctuation {
            fn map_key_equivalent(
                &self,
                mut keystroke: gpui::Keystroke,
                _use_key_equivalents: bool,
            ) -> gpui::KeybindingKeystroke {
                let shifted = match keystroke.key.as_str() {
                    "[" => Some("{"),
                    "]" => Some("}"),
                    _ => None,
                };
                if let Some(shifted) = shifted.filter(|_| keystroke.modifiers.shift) {
                    keystroke.modifiers.shift = false;
                    keystroke.key = shifted.into();
                }
                gpui::KeybindingKeystroke::from_keystroke(keystroke)
            }

            fn get_key_equivalents(&self) -> Option<&collections::HashMap<char, char>> {
                None
            }
        }

        let typed = |keys: &str| [gpui::Keystroke::parse(keys).expect("keystroke")];
        let [previous, next] = section_keybindings(&ShiftedPunctuation);
        assert_eq!(previous.match_keystrokes(&typed("ctrl-{")), Some(false));
        assert_eq!(next.match_keystrokes(&typed("ctrl-}")), Some(false));
        assert_eq!(next.match_keystrokes(&typed("ctrl-shift-]")), None);

        let [_, next] = section_keybindings(&gpui::DummyKeyboardMapper);
        assert_eq!(next.match_keystrokes(&typed("ctrl-shift-]")), Some(false));
    }

    #[gpui::test]
    fn pulsation_rail_counts_pending_failures_without_inflating_review_count(
        cx: &mut TestAppContext,
    ) {
        let model = cx.new(crate::layout_tests::fixture);
        model.update(cx, |model, cx| {
            model.pulsations.update(cx, |pulsations, _| {
                pulsations.awaiting_hitl = 0;
                pulsations.awaiting_failure = 1;
                pulsations.pulsations[0].status =
                    ikore_core::persistence_service::PulsationStatus::Checkpoint;
            });
        });
        model.read_with(cx, |model, cx| {
            let badges = model.sidebar_badges(cx);
            assert_eq!(badges.engine_awaiting_hitl, 0);
            assert_eq!(badges.engine_pending_decisions, 1);
        });
        model.update(cx, |model, cx| {
            model.pulsations.update(cx, |pulsations, _| {
                pulsations
                    .hitl_checkpoints
                    .push(ikore_core::persistence_service::HitlCheckpoint {
                        pulsation_id: pulsations.pulsations[0].id.clone(),
                        checkpoint_id: "same-pending-pulse".into(),
                        state_version: 1,
                    });
            });
        });
        model.read_with(cx, |model, cx| {
            assert_eq!(model.sidebar_badges(cx).engine_pending_decisions, 1)
        });
    }

    #[gpui::test]
    fn pulsation_rail_counts_projected_description_reviews_and_deduplicates_sources(
        cx: &mut TestAppContext,
    ) {
        use ikore_core::orchestration::decisions::{
            PendingDecision, PendingDecisionAction, PendingDecisionKind,
        };
        let model = cx.new(crate::layout_tests::fixture);
        model.update(cx, |model, cx| {
            let (project, pulse) = model.pulsations.update(cx, |pulsations, _| {
                pulsations.awaiting_hitl = 0;
                pulsations.awaiting_failure = 0;
                pulsations.hitl_checkpoints.clear();
                pulsations.failure_checkpoints.clear();
                pulsations.verification_error_checkpoints.clear();
                pulsations.pulsations[0].status =
                    ikore_core::persistence_service::PulsationStatus::Planning;
                (
                    pulsations.pulsations[0].project_id.clone(),
                    pulsations.pulsations[0].id.clone(),
                )
            });
            model
                .resolution
                .update(cx, |resolution, _| resolution.chips.clear());
            model
                .agents
                .update(cx, |agents, _| agents.fallbacks.clear());
            model.workspace.update(cx, |workspace, _| {
                workspace.project_id = Some(project.clone().into())
            });
            let decision = PendingDecision {
                id: format!("description:{pulse}:1"),
                project_id: project.clone(),
                kind: PendingDecisionKind::DescriptionReview,
                source_id: pulse.clone(),
                pulsation_id: Some(pulse),
                checkpoint_id: None,
                feature_id: None,
                input_revision: Some(1),
                state_version: 1,
                stage: None,
                title: "Review the prepared description".into(),
                description: "Confirm the request before Specification.".into(),
                actions: vec![PendingDecisionAction::OpenFullReview],
                question_set: None,
                forge_questions: None,
            };
            model.companion_dock.pending = vec![decision.clone(), decision];
        });
        model.read_with(cx, |model, cx| {
            let badges = model.sidebar_badges(cx);
            assert_eq!(badges.engine_pending_decisions, 1);
            assert_eq!(badges.engine_awaiting_hitl, 0);
        });
        model.update(cx, |model, _| {
            for decision in &mut model.companion_dock.pending {
                decision.project_id = "another-project".into();
            }
        });
        model.read_with(cx, |model, cx| {
            assert_eq!(model.sidebar_badges(cx).engine_pending_decisions, 0);
        });
    }

    #[gpui::test]
    fn preserves_collapsed_navigation_and_semantic_badges(cx: &mut TestAppContext) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            model.pulsations.update(cx, |pulsations, _| {
                pulsations.awaiting_hitl = 2;
                pulsations.running_jobs = 3;
            });
            model.toggle_context_rail(cx);
            model.select_view(AppView::Logs, cx);
        });

        cx.read(|cx| {
            let model = model.read(cx);
            assert_eq!(model.active_view(), AppView::Logs);
            assert!(model.context_rail_collapsed(cx));
            let badges = model.sidebar_badges(cx);
            assert_eq!(badges.engine_awaiting_hitl, 2);
            assert_eq!(badges.engine_running_jobs, 3);
        });
    }

    #[gpui::test]
    fn model_pull_status_reflects_the_latest_applied_event(cx: &mut TestAppContext) {
        let model = cx.new(AppModel::new_for_test);

        assert!(cx.read(|cx| model.read(cx).model_pull_status().is_none()));

        model.update(cx, |model, _| {
            model.model_pull_status = Some(ModelPullEvent::Progress {
                model: "nomic-embed-text".into(),
                status: "downloading".into(),
                completed: 50,
                total: 100,
            });
        });
        cx.read(|cx| {
            assert!(matches!(
                model.read(cx).model_pull_status(),
                Some(ModelPullEvent::Progress {
                    completed: 50,
                    total: 100,
                    ..
                })
            ));
        });
    }

    #[gpui::test]
    fn notice_queue_displays_fifo_and_advances_on_dismiss(cx: &mut TestAppContext) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            model.push_header_notice(HeaderNoticeKind::Notice, "Workspace saved", cx);
            model.push_header_notice(HeaderNoticeKind::Warning, "Database unavailable", cx);
            model.push_header_notice(HeaderNoticeKind::Error, "Runtime failure", cx);
        });

        cx.read(|cx| {
            assert_eq!(
                model.read(cx).current_notice().unwrap().message,
                "Workspace saved"
            );
        });
        model.update(cx, |model, cx| model.dismiss_header_notice(cx));
        cx.read(|cx| {
            assert_eq!(
                model.read(cx).current_notice().unwrap().message,
                "Database unavailable"
            );
        });
        model.update(cx, |model, cx| model.dismiss_header_notice(cx));
        cx.read(|cx| {
            assert_eq!(
                model.read(cx).current_notice().unwrap().message,
                "Runtime failure"
            );
        });
    }

    #[gpui::test]
    fn two_step_confirmation_flags_track_and_reset_on_navigation(cx: &mut TestAppContext) {
        let model = cx.new(AppModel::new_for_test);
        model.update(cx, |model, cx| {
            assert!(model.confirm_workspace_overwrite.is_none());
            assert!(!model.confirm_hitl_reject);
            assert!(!model.confirm_stage_reject);
            assert!(!model.confirm_brownfield_revoke);

            model.set_confirm_workspace_overwrite(Some("test.md".into()), cx);
            model.set_confirm_hitl_reject(true, cx);
            model.set_confirm_stage_reject(true, cx);
            model.set_confirm_brownfield_revoke(true, cx);

            assert_eq!(
                model.confirm_workspace_overwrite.as_deref(),
                Some("test.md")
            );
            assert!(model.confirm_hitl_reject);
            assert!(model.confirm_stage_reject);
            assert!(model.confirm_brownfield_revoke);

            model.select_view(AppView::Logs, cx);

            assert!(model.confirm_workspace_overwrite.is_none());
            assert!(!model.confirm_hitl_reject);
            assert!(!model.confirm_stage_reject);
            assert!(!model.confirm_brownfield_revoke);
        });
    }

    #[gpui::test]
    fn appearance_status_bar_keeps_hover_and_badge_contrast_and_keyboard_focus(
        cx: &mut TestAppContext,
    ) {
        use crate::appearance::profiles::{self, Look, PROFILES};
        use crate::theme::{ThemeMode, ThemeTestGuard};
        let _guard = ThemeTestGuard::new();

        fn contrast(a: gpui::Rgba, b: gpui::Rgba) -> f64 {
            let light = |c: gpui::Rgba| {
                let [r, g, b] = [c.r, c.g, c.b].map(|v| {
                    let v = f64::from(v);
                    if v <= 0.04045 {
                        v / 12.92
                    } else {
                        ((v + 0.055) / 1.055).powf(2.4)
                    }
                });
                0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
            };
            let (a, b) = (light(a), light(b));
            a.max(b) / a.min(b)
        }

        // Check attention badge contrast across all profiles and modes.
        for profile in &PROFILES {
            let limit = if profile.id() == "high-contrast" {
                7.0
            } else {
                4.5
            };
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                let look = Look { profile, mode };
                profiles::set_active(look);
                let (ink, fill) = theme::attention_badge();
                let ratio = contrast(ink, fill);
                assert!(
                    ratio >= limit,
                    "{}: attention badge contrast {ratio:.2} < {limit}",
                    look.label()
                );
            }
        }
        profiles::set_active(Look {
            profile: &profiles::V4,
            mode: ThemeMode::Light,
        });
        assert_eq!(
            theme::attention_badge(),
            (theme::on_accent(), theme::needs())
        );

        // Check keyboard focus reaches status_segment in Default Light.
        profiles::set_active(Look {
            profile: &PROFILES[0],
            mode: ThemeMode::Light,
        });
        struct Seg(gpui::Entity<AppModel>);
        impl gpui::Render for Seg {
            fn render(
                &mut self,
                _: &mut gpui::Window,
                cx: &mut gpui::Context<Self>,
            ) -> impl gpui::IntoElement {
                self.0.update(cx, |_, cx| {
                    div().p_4().child(status_segment(
                        "status-hitl",
                        theme::needs(),
                        Some(Icon::TriangleAlert),
                        "1 needs you",
                        FlowTarget::View(AppView::Pulsations),
                        cx,
                    ))
                })
            }
        }
        let (seg, visual) = cx.add_window_view(|_, cx| Seg(cx.new(AppModel::new_for_test)));
        let model = seg.read_with(visual, |s, _| s.0.clone());
        visual.run_until_parked();
        visual.update(|window, _| window.focus_next());
        visual.run_until_parked();
        visual.simulate_keystrokes("enter");
        visual.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        visual.run_until_parked();
        assert_eq!(
            model.read_with(visual, |m, _| m.active_view()),
            AppView::Pulsations,
            "status-hitl segment must be reachable and activatable via keyboard"
        );
    }
}
