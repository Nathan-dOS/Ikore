//! Settings pages that do not edit the provider configuration: General, Usage, Keyboard
//! shortcuts and About, plus `page_content`, which picks the renderer for the current page.

use gpui::{AnyElement, ClipboardItem, Context, SharedString, div, prelude::*, px};

use crate::app_model::AppModel;
use crate::settings::SettingsPage;
use crate::settings_ui::{
    PageContent, key_line, keycaps, note, readout, row, row_with, section, stacked_row, switch,
};
use crate::settings_view::action_with;
use crate::theme;
use crate::widgets::ButtonVariant;

/// The body of the modal's content pane for `page`. Pages that edit the provider configuration
/// wait for its snapshot and offer Reload when it could not be read.
pub(crate) fn page_content(
    model: &AppModel,
    page: SettingsPage,
    hl: Option<&str>,
    cx: &mut Context<AppModel>,
) -> PageContent {
    let settings = model.settings.read(cx);
    if page.needs_snapshot() && settings.snapshot.is_none() {
        let loading = settings.loading;
        return PageContent::new(page.label())
            .description(page.description())
            .action(crate::settings_view::reload_action(model, cx))
            .section(
                "Status",
                section(
                    "Status",
                    None,
                    vec![note(if loading {
                        "Loading the LLM configuration…"
                    } else {
                        "The configuration could not be read. Use Reload to try again."
                    })],
                ),
            );
    }
    match page {
        SettingsPage::General => general_page(model, hl, cx),
        SettingsPage::Usage => usage_page(model, cx),
        SettingsPage::Projects => crate::settings_view::projects_page(model, cx),
        SettingsPage::Shortcuts => shortcuts_page(),
        SettingsPage::Connections => crate::settings_view::connections_page(model, hl, cx),
        SettingsPage::Models => crate::settings_models::models_page(model, hl, cx),
        SettingsPage::Routes => crate::settings_view::routes_page(model, hl, cx),
        SettingsPage::Embeddings => crate::settings_view::embeddings_page(model, hl, cx),
        SettingsPage::Voice => crate::voice_ui::voice_page(model, hl, cx),
        SettingsPage::Mcp => crate::mcp_settings::mcp_page(model, hl, cx),
        SettingsPage::Companion => crate::settings_host::companion_page(model, hl, cx),
        SettingsPage::Permissions => crate::settings_host::permissions_page(model, hl, cx),
        SettingsPage::Runtime => crate::settings_host::runtime_page(model, hl, cx),
        SettingsPage::Machine => crate::settings_host::machine_page(model, hl, cx),
        SettingsPage::Preparation => crate::settings_view::preparation_page(model, hl, cx),
        SettingsPage::Composition => crate::composition_ui::composition_page(model, hl, cx),
        SettingsPage::Git => crate::git_settings_ui::git_page(model, hl, cx),
        SettingsPage::Timeouts => crate::settings_view::timeouts_page(hl),
        SettingsPage::Labs => crate::composition_ui::labs_page(model, hl, cx),
        SettingsPage::Security => crate::attestation_view::security_page(model, hl, cx),
        SettingsPage::About => about_page(model, hl, cx),
    }
}

// ---------------------------------------------------------------------------------------------
// General

fn general_page(model: &AppModel, hl: Option<&str>, cx: &mut Context<AppModel>) -> PageContent {
    let rail_visible = !model.context_rail_collapsed(cx);
    let reduced_motion = model.app_reduced_motion || crate::motion::os_reduced_motion();
    let current_theme = model.theme_mode;
    // The dock's switch says whether it shows on the views that have it.
    let dock_shown = model.agent_dock.mode != Some(crate::agent_dock::DockMode::Hidden);
    let dock_follows = model.agent_dock.follow.enabled;
    PageContent::new(SettingsPage::General.label())
        .description(SettingsPage::General.description())
        .section(
            "Appearance",
            section(
                "Appearance",
                None,
                vec![row(
                    "theme-mode",
                    hl,
                    crate::widgets::segment_track(div())
                        .child(
                            crate::widgets::ringed(
                                div()
                                    .id("settings-theme-dark")
                                    .debug_selector(|| "settings-theme-dark".into()),
                                current_theme == theme::ThemeMode::Dark,
                            )
                            .on_click(cx.listener(|model, _, window, cx| {
                                model.dispatch_ui_command(
                                    crate::shell_commands::UiCommand::SetTheme(
                                        theme::ThemeMode::Dark,
                                    ),
                                    "settings-appearance",
                                    window,
                                    cx,
                                );
                            }))
                            .child("Dark"),
                        )
                        .child(
                            crate::widgets::ringed(
                                div()
                                    .id("settings-theme-light")
                                    .debug_selector(|| "settings-theme-light".into()),
                                current_theme == theme::ThemeMode::Light,
                            )
                            .on_click(cx.listener(|model, _, window, cx| {
                                model.dispatch_ui_command(
                                    crate::shell_commands::UiCommand::SetTheme(
                                        theme::ThemeMode::Light,
                                    ),
                                    "settings-appearance",
                                    window,
                                    cx,
                                );
                            }))
                            .child("Light"),
                        ),
                )],
            ),
        )
        .section(
            "Workflow",
            section(
                "Workflow",
                None,
                vec![row(
                    "auto-open-review",
                    hl,
                    switch(
                        "settings-auto-open-review",
                        model.auto_open_review,
                        true,
                        cx,
                        |model, cx| model.set_auto_open_review(!model.auto_open_review, cx),
                    ),
                )],
            ),
        )
        .section(
            "Layout",
            section(
                "Layout",
                None,
                vec![row(
                    "context-rail",
                    hl,
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(keycaps("ctrl-b"))
                        .child(switch(
                            "settings-context-rail",
                            rail_visible,
                            true,
                            cx,
                            |model, cx| model.toggle_context_rail(cx),
                        )),
                )],
            ),
        )
        .section(
            "Agent console",
            section(
                "Agent console",
                None,
                vec![
                    row(
                        "agent-console",
                        hl,
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(keycaps("ctrl-`"))
                            .child(switch(
                                "settings-agent-console",
                                dock_shown,
                                true,
                                cx,
                                move |model, cx| {
                                    let mode = if dock_shown {
                                        crate::agent_dock::DockMode::Hidden
                                    } else {
                                        model
                                            .agent_dock
                                            .last_visible
                                            .unwrap_or(crate::agent_dock::DockMode::Strip)
                                    };
                                    model.set_agent_dock_mode(mode, cx);
                                },
                            )),
                    ),
                    row(
                        "agent-console-follow",
                        hl,
                        switch(
                            "settings-agent-console-follow",
                            dock_follows,
                            true,
                            cx,
                            move |model, cx| model.set_agent_dock_follow(!dock_follows, cx),
                        ),
                    ),
                ],
            ),
        )
        .section(
            "Accessibility",
            section(
                "Accessibility",
                None,
                vec![row(
                    "reduced-motion",
                    hl,
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        // The switch says what the app does; Windows may ask for it by itself.
                        .when(reduced_motion && !model.app_reduced_motion, |control| {
                            control.child(readout("on in Windows"))
                        })
                        .child(switch(
                            "settings-reduced-motion",
                            model.app_reduced_motion,
                            true,
                            cx,
                            |model, cx| {
                                model.dispatch_ui_command_no_window(
                                    crate::shell_commands::UiCommand::SetReducedMotion(
                                        !model.app_reduced_motion,
                                    ),
                                    "settings-accessibility",
                                    cx,
                                );
                            },
                        )),
                )],
            ),
        )
        .section("Sounds", sounds_section(model, hl, cx))
}

/// The three sounds of the app (`N116`): one switch for all, the volume, and each by itself.
fn sounds_section(model: &AppModel, hl: Option<&str>, cx: &mut Context<AppModel>) -> AnyElement {
    use ikore_core::app_sounds::{AppSound, SoundVolume};
    let sounds = model.needs_you.sounds;
    let volume = crate::widgets::segment_track(div()).children(SoundVolume::ALL.map(|level| {
        let id = match level {
            SoundVolume::Low => "settings-sounds-low",
            SoundVolume::Medium => "settings-sounds-medium",
            SoundVolume::High => "settings-sounds-high",
        };
        crate::widgets::ringed(
            div().id(id).debug_selector(move || id.into()),
            sounds.volume == level,
        )
        .on_click(cx.listener(move |model, _, _, cx| {
            let mut sounds = model.needs_you.sounds;
            sounds.volume = level;
            model.set_sound_settings(sounds, cx);
            // The volume is heard as it is chosen.
            model.play_app_sound(AppSound::Checkpoint);
        }))
        .child(level.label())
    }));
    let each = AppSound::ALL.map(|sound| {
        let (id, listen, title, info) = match sound {
            AppSound::Checkpoint => (
                "settings-sound-checkpoint",
                "settings-sound-checkpoint-listen",
                "Something needs you",
                "A checkpoint, a question or a failure appeared in any project.",
            ),
            AppSound::Finished => (
                "settings-sound-finished",
                "settings-sound-finished-listen",
                "A run finished",
                "The last agent of a pipeline delivered.",
            ),
            AppSound::Handoff => (
                "settings-sound-handoff",
                "settings-sound-handoff-listen",
                "A pipeline passed something on",
                "One pipeline started another, or answered it.",
            ),
        };
        row_with(
            id,
            title.into(),
            Some(info.into()),
            None,
            false,
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(crate::widgets::small_icon_button(
                    listen,
                    crate::icons::Icon::Play,
                    "Listen",
                    true,
                    cx,
                    move |model, _, _| model.play_app_sound(sound),
                ))
                .child(switch(
                    id,
                    sounds.plays(sound),
                    sounds.enabled,
                    cx,
                    move |model, cx| {
                        let mut sounds = model.needs_you.sounds;
                        sounds.set(sound, !sounds.plays(sound));
                        model.set_sound_settings(sounds, cx);
                    },
                )),
        )
    });
    let mut rows = vec![row(
        "sounds",
        hl,
        div()
            .flex()
            .items_center()
            .gap_3()
            .when(sounds.enabled, |control| control.child(volume))
            .child(switch(
                "settings-sounds",
                sounds.enabled,
                true,
                cx,
                |model, cx| {
                    let mut sounds = model.needs_you.sounds;
                    sounds.enabled = !sounds.enabled;
                    model.set_sound_settings(sounds, cx);
                },
            )),
    )];
    rows.extend(each);
    section("Sounds", None, rows)
}

// ---------------------------------------------------------------------------------------------
// Usage

fn usage_page(model: &AppModel, cx: &mut Context<AppModel>) -> PageContent {
    let loading = model.settings.read(cx).usage.loading;
    PageContent::new(SettingsPage::Usage.label())
        .description(crate::settings_search::entry_by_id("usage-dashboard").description)
        .action(action_with(
            "usage-refresh",
            if loading { "Refreshing…" } else { "Refresh" },
            ButtonVariant::Secondary,
            !loading,
            cx,
            |model, cx| model.refresh_usage(cx),
        ))
        // No heading of its own: the page title already says Usage.
        .section(
            "Token usage",
            div()
                .debug_selector(|| "settings-section:Token usage".into())
                .child(crate::usage::usage_panel(model, cx)),
        )
}

// ---------------------------------------------------------------------------------------------
// Keyboard shortcuts

/// One line of the shortcuts page. `bound` shortcuts are key bindings registered with GPUI (a
/// test checks each one exists); the others are handled by the overlays themselves.
#[derive(Debug, Clone)]
pub(crate) struct Shortcut {
    pub(crate) section: &'static str,
    pub(crate) keys: String,
    pub(crate) action: String,
    /// Read by the catalog test, which checks every bound shortcut is registered.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) bound: bool,
}

fn shortcut(section: &'static str, keys: &str, action: &str, bound: bool) -> Shortcut {
    Shortcut {
        section,
        keys: keys.to_owned(),
        action: action.to_owned(),
        bound,
    }
}

/// The catalog, in page order. Section titles match the search index entries.
pub(crate) fn shortcut_catalog() -> Vec<Shortcut> {
    const NAV: &str = "Navigation";
    const REVIEW: &str = "Review & failure";
    const EDIT: &str = "Editor & text";
    const OVERLAYS: &str = "Overlays & menus";
    let mut catalog: Vec<Shortcut> = crate::shell::RAIL_SHORTCUTS
        .iter()
        .map(|(view, keys)| shortcut(NAV, keys, &format!("Go to {}", view.short_label()), true))
        .collect();
    catalog.extend([
        shortcut(NAV, "ctrl-k", "Open the command palette", true),
        shortcut(NAV, "ctrl-j", "Jump to the next item that needs you", true),
        shortcut(NAV, "ctrl-`", "Show or hide the agent console", true),
        shortcut(NAV, "ctrl-,", "Open or close Settings", true),
        shortcut(
            NAV,
            "ctrl-shift-[",
            "Previous section of the view, or previous Settings page",
            true,
        ),
        shortcut(
            NAV,
            "ctrl-shift-]",
            "Next section of the view, or next Settings page",
            true,
        ),
        shortcut(NAV, "ctrl-enter", "Run the suggested next step", true),
        shortcut(NAV, "ctrl-b", "Show or hide the work panel", true),
        shortcut(
            NAV,
            "ctrl-shift-c",
            "Open, minimize or bring back the floating Companion",
            true,
        ),
        shortcut(
            NAV,
            "ctrl-shift-e",
            "Show or hide the projects sidebar",
            true,
        ),
        shortcut(
            NAV,
            "ctrl-shift-f",
            "Search the project in the work panel",
            true,
        ),
        shortcut(NAV, "g h", "Go to Home (chord)", false),
        shortcut(NAV, "g f", "Go to Forge (chord)", false),
        shortcut(NAV, "g u", "Go to Pulsations (chord)", false),
        shortcut(NAV, "g o", "Go to Observatory (chord)", false),
        shortcut(NAV, "g p", "Go to Pipelines (chord)", false),
        shortcut(NAV, "g l", "Go to Logs (chord)", false),
        shortcut(NAV, "g e", "Go to Learning (chord)", false),
        shortcut(NAV, "g c", "Go to Companion (chord)", false),
        shortcut(NAV, "g n", "Go to Notes (chord)", false),
        shortcut(NAV, "g w", "Go to Workspace (chord)", false),
        shortcut(
            NAV,
            "alt-up",
            "Previous question of the open Companion conversation",
            true,
        ),
        shortcut(
            NAV,
            "alt-down",
            "Next question of the open Companion conversation",
            true,
        ),
        shortcut(
            NAV,
            "/",
            "Find a run in Pulsations, or search the Logs",
            false,
        ),
        shortcut(
            NAV,
            "space",
            "Play or pause the replay of a pulsation, or of a run in the Logs",
            false,
        ),
        shortcut(
            NAV,
            "left",
            "Pulsation before, earlier on the lanes, or the step before of a run in the Logs",
            false,
        ),
        shortcut(
            NAV,
            "right",
            "Next pulsation, later on the lanes, or the next step of a run in the Logs",
            false,
        ),
        shortcut(
            NAV,
            "alt-left",
            "Run before of the same agent, in the Logs",
            false,
        ),
        shortcut(
            NAV,
            "alt-right",
            "Next run of the same agent, in the Logs",
            false,
        ),
        shortcut(NAV, "+", "Bring the time closer in Pulsations", false),
        shortcut(NAV, "-", "Take the time further away in Pulsations", false),
        shortcut(NAV, "tab", "Next control; its tooltip opens under it", true),
        shortcut(NAV, "shift-tab", "Previous control", true),
        shortcut(
            NAV,
            "enter",
            "Press the focused control (space works too)",
            false,
        ),
        shortcut(
            REVIEW,
            "enter",
            "Approve the checkpoint open in Review",
            true,
        ),
        shortcut(REVIEW, "r", "Request a revision of the checkpoint", true),
        shortcut(REVIEW, "d", "Reject the checkpoint", true),
        shortcut(REVIEW, "c", "Confirm the brief item in focus", true),
        shortcut(REVIEW, "f", "Flag the brief item in focus", true),
        shortcut(REVIEW, "tab", "Next brief item", true),
        shortcut(REVIEW, "shift-tab", "Previous brief item", true),
        shortcut(REVIEW, "enter", "Retry a failed stage", true),
        shortcut(REVIEW, "r", "Revise a failed stage", true),
        shortcut(REVIEW, "d", "Abort a failed stage", true),
        shortcut(
            REVIEW,
            "g",
            "Grant a failed stage's scope request and retry",
            true,
        ),
        shortcut(EDIT, "ctrl-z", "Undo in the editor", true),
        shortcut(EDIT, "ctrl-y", "Redo in the editor", true),
        shortcut(EDIT, "ctrl-a", "Select all", true),
        shortcut(EDIT, "ctrl-c", "Copy", true),
        shortcut(EDIT, "ctrl-x", "Cut", true),
        shortcut(EDIT, "ctrl-v", "Paste", true),
        shortcut(
            EDIT,
            "ctrl-backspace",
            "Delete the previous word in a field",
            true,
        ),
        shortcut(EDIT, "enter", "Send in the Companion composer", true),
        shortcut(
            EDIT,
            "shift-enter",
            "New line in the Companion composer",
            true,
        ),
        shortcut(
            OVERLAYS,
            "escape",
            "Close a menu, an overlay or Settings",
            false,
        ),
        shortcut(
            OVERLAYS,
            "escape",
            "In Settings: clear the search first, then close",
            false,
        ),
        shortcut(
            OVERLAYS,
            "escape",
            "In the Companion: clear the search and the project filter",
            false,
        ),
        shortcut(
            OVERLAYS,
            "enter",
            "In Settings search: open the first result",
            false,
        ),
        shortcut(OVERLAYS, "down", "Open a focused picker", false),
        shortcut(EDIT, "ctrl-s", "Save a canvas label", true),
        shortcut(EDIT, "escape", "Leave a canvas label as it was", true),
    ]);
    catalog
}

fn shortcuts_page() -> PageContent {
    let catalog = shortcut_catalog();
    let mut page = PageContent::new(SettingsPage::Shortcuts.label())
        .description(SettingsPage::Shortcuts.description());
    let mut sections: Vec<&'static str> = Vec::new();
    for shortcut in &catalog {
        if !sections.contains(&shortcut.section) {
            sections.push(shortcut.section);
        }
    }
    for title in sections {
        let description = crate::settings_search::ENTRIES
            .iter()
            .find(|entry| entry.page == SettingsPage::Shortcuts && entry.section == title)
            .map(|entry| entry.description);
        let rows = catalog
            .iter()
            .enumerate()
            .filter(|(_, shortcut)| shortcut.section == title)
            .map(|(index, shortcut)| {
                key_line(
                    &format!("shortcut-{index}"),
                    shortcut.action.clone(),
                    &shortcut.keys,
                )
            })
            .collect();
        page = page.section(title, section(title, description, rows));
    }
    page
}

// ---------------------------------------------------------------------------------------------
// About

fn about_page(model: &AppModel, hl: Option<&str>, cx: &mut Context<AppModel>) -> PageContent {
    let build = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let (data_dir, database) = match model.core.as_ref() {
        Some(core) => (
            crate::widgets::display_path(&core.paths().data_dir().to_string_lossy()),
            crate::widgets::display_path(&core.paths().database_path().to_string_lossy()),
        ),
        None => (
            "Not available in this session".to_string(),
            "Not available in this session".to_string(),
        ),
    };
    let copied = |key: &str| model.notifications.copied.contains_key(key);
    let data_copied = copied("about-data-dir");
    let diagnostics_copied = copied("about-diagnostics");
    let health: Vec<AnyElement> = crate::context_rail::health_lines(model, cx)
        .into_iter()
        .enumerate()
        .map(|(idx, (_, color, text))| {
            // The rail paints healthy lines in plain text colour; here the icon says "fine".
            let dot = if color == theme::text() {
                theme::success()
            } else {
                color
            };
            let glyph = if dot == theme::danger() {
                crate::animated_icon::StatusGlyph::Error
            } else if dot == theme::warning() {
                crate::animated_icon::StatusGlyph::Attention
            } else {
                crate::animated_icon::StatusGlyph::Success
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(crate::animated_icon::status_glyph(
                    format!("about-health-glyph-{idx}"),
                    glyph,
                    px(13.0),
                    dot,
                ))
                .child(readout(text))
                .into_any_element()
        })
        .collect();
    let copy_path = data_dir.clone();
    PageContent::new(SettingsPage::About.label())
        .description(SettingsPage::About.description())
        .section(
            "Application",
            section(
                "Application",
                None,
                vec![
                    row(
                        "about-version",
                        hl,
                        readout(format!("v{} · {build}", env!("CARGO_PKG_VERSION"))),
                    ),
                    stacked_row(
                        "about-data-dir",
                        hl,
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .font_family(theme::code_font())
                                    .text_sm()
                                    .child(SharedString::from(data_dir)),
                            )
                            .child(action_with(
                                "about-copy-data-dir",
                                if data_copied { "Copied" } else { "Copy" },
                                ButtonVariant::Ghost,
                                model.core.is_some(),
                                cx,
                                move |model, cx| {
                                    model.copy_to_clipboard("about-data-dir", copy_path.clone(), cx)
                                },
                            )),
                    ),
                    stacked_row(
                        "about-database",
                        hl,
                        div()
                            .font_family(theme::code_font())
                            .text_sm()
                            .child(SharedString::from(database)),
                    ),
                    row_with(
                        "about-icons",
                        "Icons".into(),
                        None,
                        None,
                        false,
                        readout(
                            "Ikore Pulse unified monochrome vector icon set (24×24, 1.7 stroke)",
                        ),
                    ),
                ],
            ),
        )
        .section(
            "Runtime",
            section(
                "Runtime",
                None,
                vec![stacked_row(
                    "about-runtime",
                    hl,
                    div().flex().flex_col().gap_1().children(health),
                )],
            ),
        )
        .section(
            "Diagnostics",
            section(
                "Diagnostics",
                None,
                vec![row(
                    "about-diagnostics",
                    hl,
                    action_with(
                        "about-copy-diagnostics",
                        if diagnostics_copied { "Copied" } else { "Copy" },
                        ButtonVariant::Secondary,
                        true,
                        cx,
                        |model, cx| {
                            let text = model.diagnostics_text(cx);
                            model.copy_to_clipboard("about-diagnostics", text, cx)
                        },
                    ),
                )],
            ),
        )
}

impl AppModel {
    /// Plain-text facts for a bug report: version, build, OS, data directory and the runtime
    /// counts the context rail shows. No keys, prompts or project content.
    pub(crate) fn diagnostics_text(&self, cx: &gpui::App) -> String {
        let data_dir = self
            .core
            .as_ref()
            .map(|core| crate::widgets::display_path(&core.paths().data_dir().to_string_lossy()))
            .unwrap_or_else(|| "unavailable".into());
        let mut lines = vec![
            format!(
                "Ikore v{} ({})",
                env!("CARGO_PKG_VERSION"),
                if cfg!(debug_assertions) {
                    "debug"
                } else {
                    "release"
                }
            ),
            format!("OS: {} {}", std::env::consts::OS, std::env::consts::ARCH),
            format!("Data directory: {data_dir}"),
        ];
        lines.extend(
            crate::context_rail::health_lines(self, cx)
                .into_iter()
                .map(|(_, _, text)| text.split_whitespace().collect::<Vec<_>>().join(" ")),
        );
        lines.join("\n")
    }

    /// Writes `text` to the clipboard and marks `key` as copied for three seconds (the notice
    /// clock already wakes the window to clear it).
    pub(crate) fn copy_to_clipboard(&mut self, key: &str, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.notifications
            .copied
            .insert(key.to_owned(), std::time::Instant::now());
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::shortcut_catalog;

    #[gpui::test]
    fn every_bound_shortcut_on_the_page_is_a_registered_key_binding(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            crate::native_editor::register_editor_keybindings(cx);
            crate::text_input::register_text_input_keybindings(cx);
            crate::hitl::register_hitl_keybindings(cx);
            crate::failure_checkpoint::register_failure_keybindings(cx);
            crate::shell::register_navigation_keybindings(cx);
            crate::canvas::register_canvas_keybindings(cx);
            for shortcut in shortcut_catalog().into_iter().filter(|s| s.bound) {
                let keystroke = gpui::Keystroke::parse(&shortcut.keys).unwrap();
                assert!(
                    !cx.all_bindings_for_input(&[keystroke]).is_empty(),
                    "`{}` ({}) is listed but not bound",
                    shortcut.keys,
                    shortcut.action
                );
            }
        });
        // Existing ctrl-1..9 stay stable; Canvas uses ctrl-0.
        let catalog = shortcut_catalog();
        for (index, (view, keys)) in crate::shell::RAIL_SHORTCUTS.iter().enumerate() {
            assert_eq!(catalog[index].keys, format!("ctrl-{}", (index + 1) % 10));
            assert_eq!(catalog[index].keys, *keys);
            assert!(catalog[index].action.ends_with(view.short_label()));
        }
        for view in crate::shell::RAIL_VIEWS {
            assert!(
                crate::shell::RAIL_SHORTCUTS.iter().any(|(v, _)| *v == view),
                "{view:?} has no shortcut"
            );
        }
    }
}
