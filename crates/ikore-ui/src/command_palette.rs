//! `Ctrl+K` Command Palette with tiered matching (`OV12`) and unified [`UiCommand`] dispatch.
//!
//! Matching priority (`OV12`, highest wins):
//! 1. Exact title match (case-insensitive)
//! 2. Title prefix match
//! 3. Word-prefix match (any word in title or subtitle)
//! 4. Contiguous substring match
//! 5. Ordered fuzzy subsequence match
//!
//! Items are grouped into Commands, Screens, Projects, Pipelines, Executions, and Agents.

use crate::appearance::geometry::{Side, Surface};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, SharedString, Window, div, prelude::*, px,
};

use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::settings::SettingsPage;
use crate::shell_commands::UiCommand;
use crate::text_input::NativeTextInput;
use crate::theme::{self, ThemeMode};
use crate::widgets::{icon, info_tip};
use crate::work_panel::WorkPanelTab;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum PaletteGroup {
    Commands,
    Screens,
    Projects,
    Pipelines,
    Executions,
    Agents,
}

impl PaletteGroup {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Commands => "Command",
            Self::Screens => "Screen",
            Self::Projects => "Project",
            Self::Pipelines => "Pipeline",
            Self::Executions => "Run",
            Self::Agents => "Agent",
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PaletteItem {
    pub(crate) id: String,
    pub(crate) group: PaletteGroup,
    pub(crate) title: String,
    pub(crate) subtitle: String,
    pub(crate) keywords: String,
    pub(crate) icon: Icon,
    pub(crate) command: UiCommand,
}

/// Match tier (`OV12`), strictly ordered so stronger match types always outrank weaker ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum MatchTier {
    Fuzzy = 1,
    Substring = 2,
    WordPrefix = 3,
    Prefix = 4,
    Exact = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MatchScore {
    pub(crate) tier: MatchTier,
    pub(crate) detail: i32,
}

/// Scores `query` against `(title, subtitle, keywords)` following `OV12`.
pub(crate) fn match_score(
    query: &str,
    title: &str,
    subtitle: &str,
    keywords: &str,
) -> Option<MatchScore> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(MatchScore {
            tier: MatchTier::Exact,
            detail: 0,
        });
    }
    let title_l = title.to_ascii_lowercase();
    if title_l == q {
        return Some(MatchScore {
            tier: MatchTier::Exact,
            detail: 1000,
        });
    }
    if title_l.starts_with(&q) {
        return Some(MatchScore {
            tier: MatchTier::Prefix,
            detail: 900 - (title_l.len() as i32).min(400),
        });
    }

    let haystack_words = |text: &str| {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .any(|w| w.starts_with(&q))
    };

    if haystack_words(&title_l) {
        return Some(MatchScore {
            tier: MatchTier::WordPrefix,
            detail: 800 - (title_l.len() as i32).min(300),
        });
    }

    let subtitle_l = subtitle.to_ascii_lowercase();
    let keywords_l = keywords.to_ascii_lowercase();
    if haystack_words(&subtitle_l) || haystack_words(&keywords_l) {
        return Some(MatchScore {
            tier: MatchTier::WordPrefix,
            detail: 600,
        });
    }

    if let Some(pos) = title_l.find(&q) {
        return Some(MatchScore {
            tier: MatchTier::Substring,
            detail: 500 - pos as i32,
        });
    }
    if let Some(pos) = subtitle_l.find(&q) {
        return Some(MatchScore {
            tier: MatchTier::Substring,
            detail: 350 - pos as i32,
        });
    }
    if let Some(pos) = keywords_l.find(&q) {
        return Some(MatchScore {
            tier: MatchTier::Substring,
            detail: 250 - pos as i32,
        });
    }

    fuzzy_subsequence_score(&q, &title_l).map(|bonus| MatchScore {
        tier: MatchTier::Fuzzy,
        detail: bonus,
    })
}

fn fuzzy_subsequence_score(query: &str, text: &str) -> Option<i32> {
    let q_chars: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    if q_chars.is_empty() {
        return Some(0);
    }
    let mut qi = 0usize;
    let mut score = 0i32;
    let mut prev_matched = false;
    let mut prev_sep = true;
    for (idx, ch) in text.chars().enumerate() {
        if qi < q_chars.len() && ch == q_chars[qi] {
            score += 10;
            if prev_matched {
                score += 6;
            }
            if prev_sep {
                score += 8;
            }
            if idx < 16 {
                score += (16 - idx as i32) / 2;
            }
            qi += 1;
            prev_matched = true;
        } else {
            prev_matched = false;
        }
        prev_sep = !ch.is_ascii_alphanumeric();
    }
    (qi == q_chars.len()).then_some(score)
}

/// Filters and ranks palette entries according to `OV12`.
pub(crate) fn rank_items(items: Vec<PaletteItem>, query: &str) -> Vec<PaletteItem> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return items;
    }
    let mut scored: Vec<(MatchScore, usize, PaletteItem)> = items
        .into_iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let score = match_score(trimmed, &item.title, &item.subtitle, &item.keywords)?;
            Some((score, idx, item))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.tier
            .cmp(&a.0.tier)
            .then_with(|| b.0.detail.cmp(&a.0.detail))
            .then_with(|| a.2.group.cmp(&b.2.group))
            .then_with(|| a.1.cmp(&b.1))
    });
    scored.into_iter().map(|(_, _, item)| item).collect()
}

pub(crate) struct CommandPaletteState {
    pub(crate) open: bool,
    pub(crate) input: Entity<NativeTextInput>,
    pub(crate) selected_index: usize,
    pub(crate) previous_focus: Option<FocusHandle>,
}

impl CommandPaletteState {
    pub(crate) fn new(cx: &mut Context<AppModel>) -> Self {
        let input = cx.new(|cx| {
            NativeTextInput::new(
                "Jump to a screen, project, pipeline, execution, or command…",
                cx,
            )
            .bare()
        });
        Self {
            open: false,
            input,
            selected_index: 0,
            previous_focus: None,
        }
    }
}

/// Collects live catalog items across Commands, Screens, Projects, Pipelines, Executions, Agents.
pub(crate) fn catalog_items(model: &AppModel, cx: &gpui::App) -> Vec<PaletteItem> {
    let mut items = Vec::with_capacity(48);

    // 1. Commands
    let next_theme = model.mode_in_sight(cx).toggle();
    items.push(PaletteItem {
        id: "cmd:toggle-theme".into(),
        group: PaletteGroup::Commands,
        title: format!("Switch to {} theme", next_theme.label()),
        subtitle: "Appearance".into(),
        keywords: "dark light theme appearance color".into(),
        icon: if next_theme == ThemeMode::Light {
            Icon::Sun
        } else {
            Icon::Moon
        },
        command: UiCommand::ToggleTheme,
    });
    items.push(PaletteItem {
        id: "cmd:next-needs-you".into(),
        group: PaletteGroup::Commands,
        title: "Next that needs you".into(),
        subtitle: "Jump to the highest-priority review, failure, or clarification".into(),
        keywords: "needs you attention review hitl checkpoint failure".into(),
        icon: Icon::TriangleAlert,
        command: UiCommand::NextNeedsYou,
    });
    items.push(PaletteItem {
        id: "cmd:toggle-sidebar".into(),
        group: PaletteGroup::Commands,
        title: "Toggle projects sidebar".into(),
        subtitle: "Show or hide the Projects → Branches → Executions tree".into(),
        keywords: "projects sidebar tree branches".into(),
        icon: Icon::Folder,
        command: UiCommand::ToggleProjectsSidebar,
    });
    items.push(PaletteItem {
        id: "cmd:toggle-work-panel".into(),
        group: PaletteGroup::Commands,
        title: "Toggle right work panel".into(),
        subtitle: "Show or hide Execution, History, Files, and Search".into(),
        keywords: "panel right work panel context rail inspector".into(),
        icon: Icon::PanelRightOpen,
        command: UiCommand::ToggleWorkPanel,
    });
    items.push(PaletteItem {
        id: "cmd:toggle-agent-dock".into(),
        group: PaletteGroup::Commands,
        title: "Toggle agent terminal dock".into(),
        subtitle: "Show or hide the bottom CLI console".into(),
        keywords: "terminal dock console cli output".into(),
        icon: Icon::Terminal,
        command: UiCommand::ToggleAgentDock,
    });
    items.push(PaletteItem {
        id: "cmd:search-project".into(),
        group: PaletteGroup::Commands,
        title: "Search project files".into(),
        subtitle: "Open Search in the right panel".into(),
        keywords: "find grep text search files".into(),
        icon: Icon::Search,
        command: UiCommand::OpenWorkPanelTab(WorkPanelTab::Search),
    });
    items.push(PaletteItem {
        id: "cmd:reduced-motion".into(),
        group: PaletteGroup::Commands,
        title: if model.app_reduced_motion {
            "Disable forced reduced motion".into()
        } else {
            "Enable reduced motion".into()
        },
        subtitle: "Accessibility".into(),
        keywords: "animation motion accessibility reduced".into(),
        icon: Icon::SlidersHorizontal,
        command: UiCommand::SetReducedMotion(!model.app_reduced_motion),
    });
    items.push(PaletteItem {
        id: "cmd:settings".into(),
        group: PaletteGroup::Commands,
        title: "Open Settings".into(),
        subtitle: "Preferences, providers, keyboard shortcuts, and diagnostics".into(),
        keywords: "preferences config shortcuts keyboard".into(),
        icon: Icon::Settings,
        command: UiCommand::OpenSettings(None),
    });
    items.push(PaletteItem {
        id: "cmd:shortcuts".into(),
        group: PaletteGroup::Commands,
        title: "View Keyboard shortcuts".into(),
        subtitle: "Settings → Keyboard shortcuts".into(),
        keywords: "keys keybindings hotkeys chords".into(),
        icon: Icon::Keyboard,
        command: UiCommand::OpenSettings(Some(SettingsPage::Shortcuts)),
    });

    // 2. Screens (exact v4 rail order)
    for view in crate::shell::RAIL_VIEWS {
        items.push(PaletteItem {
            id: format!("screen:{}", view.id()),
            group: PaletteGroup::Screens,
            title: view.short_label().to_string(),
            subtitle: view.description().to_string(),
            keywords: format!("go to screen view {} {}", view.id(), view.label()),
            icon: view.icon(),
            command: UiCommand::Navigate(view),
        });
    }

    // 3. Projects
    for project in &model.projects_sidebar.projects {
        items.push(PaletteItem {
            id: format!("project:{}", project.project.id),
            group: PaletteGroup::Projects,
            title: project.project.name.clone(),
            subtitle: crate::widgets::display_path(&project.project.workspace_path),
            keywords: format!("project repo workspace {}", project.project.id),
            icon: Icon::Repo,
            command: UiCommand::SelectProject {
                project_id: project.project.id.clone(),
                workspace_path: project.project.workspace_path.clone(),
            },
        });
    }

    // 4. Pipelines
    let agents = model.agents.read(cx);
    for pipeline in &agents.pipelines.pipelines {
        items.push(PaletteItem {
            id: format!("pipeline:{}", pipeline.id),
            group: PaletteGroup::Pipelines,
            title: pipeline.name.clone(),
            subtitle: format!(
                "Pipeline · {}",
                crate::widgets::plural(pipeline.definition.steps.len(), "stage", "stages")
            ),
            keywords: format!("pipeline workflow {}", pipeline.id),
            icon: Icon::Workflow,
            command: UiCommand::SelectPipeline(pipeline.id.clone()),
        });
    }

    // 5. Executions (pulsations)
    let pulsations = model.pulsations.read(cx);
    let active_project = model
        .workspace
        .read(cx)
        .project_id
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_default();
    for pulse in pulsations.pulsations.iter().take(12) {
        let title = if pulse.feature_name.trim().is_empty() {
            format!("Execution {}", pulse.id)
        } else {
            pulse.feature_name.clone()
        };
        items.push(PaletteItem {
            id: format!("exec:{}", pulse.id),
            group: PaletteGroup::Executions,
            title,
            subtitle: format!("{:?} · {}", pulse.status, pulse.id),
            keywords: format!("execution pulsation run {}", pulse.id),
            icon: Icon::Activity,
            command: UiCommand::SelectExecution {
                project_id: if pulse.project_id.is_empty() {
                    active_project.clone()
                } else {
                    pulse.project_id.clone()
                },
                execution_id: pulse.id.clone(),
            },
        });
    }

    // 6. Agents (canonical roles)
    for role in ikore_core::llm::AgentRole::ALL {
        let desc = ikore_core::terminals::canonical_agent(role);
        items.push(PaletteItem {
            id: format!("agent:{}", desc.name.to_ascii_lowercase()),
            group: PaletteGroup::Agents,
            title: desc.name.to_string(),
            subtitle: format!("Canonical agent · {:?}", desc.stage),
            keywords: format!("agent role inspector {}", desc.name),
            icon: Icon::Bot,
            command: UiCommand::OpenAgentInspectorTab {
                key: format!("role:{role:?}"),
                label: desc.name.to_string(),
            },
        });
    }

    items
}

impl AppModel {
    pub(crate) fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.command_palette.open {
            self.command_palette
                .input
                .read(cx)
                .focus_handle(cx)
                .focus(window);
            return;
        }
        self.command_palette.previous_focus = window.focused(cx);
        self.command_palette.open = true;
        self.command_palette.selected_index = 0;
        self.command_palette.input.update(cx, |input, cx| {
            input.set_value("", cx);
        });
        self.command_palette
            .input
            .read(cx)
            .focus_handle(cx)
            .focus(window);
        cx.notify();
    }

    pub(crate) fn close_command_palette(
        &mut self,
        restore_focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.command_palette.open {
            return;
        }
        self.command_palette.open = false;
        self.command_palette.selected_index = 0;
        let prev = self.command_palette.previous_focus.take();
        if restore_focus {
            if let Some(handle) = prev {
                handle.focus(window);
            } else {
                self.shell_focus.focus(window);
            }
        }
        cx.notify();
    }

    pub(crate) fn palette_results(&self, cx: &gpui::App) -> Vec<PaletteItem> {
        let query = self.command_palette.input.read(cx).value().to_string();
        rank_items(catalog_items(self, cx), &query)
    }

    pub(crate) fn palette_move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.palette_results(cx).len();
        if len == 0 {
            self.command_palette.selected_index = 0;
            return;
        }
        let current = self.command_palette.selected_index.min(len - 1) as isize;
        let next = (current + delta).rem_euclid(len as isize) as usize;
        self.command_palette.selected_index = next;
        cx.notify();
    }

    pub(crate) fn palette_execute_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let results = self.palette_results(cx);
        if results.is_empty() {
            return;
        }
        let idx = self.command_palette.selected_index.min(results.len() - 1);
        let cmd = results[idx].command.clone();
        self.close_command_palette(false, window, cx);
        self.dispatch_ui_command(cmd, "command-palette", window, cx);
    }

    pub(crate) fn command_palette_overlay(
        &self,
        _window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.command_palette.open {
            return None;
        }
        let results = self.palette_results(cx);
        let selected_idx = if results.is_empty() {
            0
        } else {
            self.command_palette.selected_index.min(results.len() - 1)
        };

        let mut list = div()
            .id("command-palette-list")
            .debug_selector(|| "command-palette-list".into())
            .max_h(px(360.0))
            .overflow_y_scroll()
            .p_2()
            .flex()
            .flex_col()
            .gap(px(2.0));

        if results.is_empty() {
            list = list.child(
                div()
                    .debug_selector(|| "command-palette-empty".into())
                    .py_6()
                    .px_3()
                    .text_center()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child("No matching commands, screens, or items."),
            );
        } else {
            let query_empty = self
                .command_palette
                .input
                .read(cx)
                .value()
                .trim()
                .is_empty();
            let mut last_group: Option<PaletteGroup> = None;
            for (idx, item) in results.into_iter().enumerate() {
                if query_empty && last_group != Some(item.group) {
                    last_group = Some(item.group);
                    list = list.child(
                        div()
                            .px_2()
                            .pt_2()
                            .pb_1()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text_subtle())
                            .child(item.group.label()),
                    );
                }
                let is_selected = idx == selected_idx;
                let row_id = SharedString::from(format!("palette-item:{}", item.id));
                let selector = row_id.clone();
                let cmd = item.command.clone();
                let group_badge = item.group.label();
                list = list.child(
                    div()
                        .id(row_id)
                        .debug_selector(move || selector.to_string())
                        .px_2()
                        .py(px(7.0))
                        .rounded(px(9.0))
                        .row_corners()
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .when(is_selected, |row| {
                            row.bg(if crate::appearance::profiles::active().is_v4() {
                                theme::surface_hover()
                            } else {
                                theme::accent_soft()
                            })
                        })
                        .when(!is_selected, |row| {
                            row.hover(|s| {
                                s.bg(theme::mix(
                                    theme::surface_hover(),
                                    theme::surface_raised(),
                                    0.5,
                                ))
                            })
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |model, _, window, cx| {
                                cx.stop_propagation();
                                model.close_command_palette(false, window, cx);
                                model.dispatch_ui_command(
                                    cmd.clone(),
                                    "command-palette",
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .child(icon(
                            item.icon,
                            px(15.0),
                            if is_selected {
                                theme::accent()
                            } else {
                                theme::text_muted()
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(
                                            if is_selected
                                                && !crate::appearance::profiles::active().is_v4()
                                            {
                                                theme::strong()
                                            } else {
                                                FontWeight::MEDIUM
                                            },
                                        )
                                        .text_color(theme::text())
                                        .truncate()
                                        .child(item.title),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_subtle())
                                        .truncate()
                                        .child(item.subtitle),
                                ),
                        )
                        .when(!query_empty, |row| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.5))
                                    .text_color(theme::text_subtle())
                                    .child(group_badge),
                            )
                        }),
                );
            }
        }

        // Over Settings (18), where it is opened from too, and under the menus (20).
        Some(
            gpui::deferred(
            div()
                .id("command-palette-backdrop")
                .debug_selector(|| "command-palette-backdrop".into())
                // What is behind neither scrolls nor zooms while the palette is open.
                .occlude()
                .absolute()
                .inset_0()
                .bg(theme::scrim())
                .flex()
                .items_start()
                .justify_center()
                .pt(px(72.0))
                .px_4()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|model, _, window, cx| {
                        model.close_command_palette(true, window, cx);
                    }),
                )
                .on_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" => {
                            model.close_command_palette(true, window, cx);
                            cx.stop_propagation();
                        }
                        "down" => {
                            model.palette_move_selection(1, cx);
                            cx.stop_propagation();
                        }
                        "up" => {
                            model.palette_move_selection(-1, cx);
                            cx.stop_propagation();
                        }
                        "enter" if !event.keystroke.modifiers.modified() => {
                            model.palette_execute_selected(window, cx);
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                }))
                .child(
                    div()
                        .id("command-palette")
                        .debug_selector(|| "command-palette".into())
                        .w_full()
                        .max_w(px(560.0))
                        .map(crate::sheet::look)
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .h(px(46.0))
                                .pl(px(16.0))
                                .pr_3()
                                .divider(Side::Bottom)
                                .flex()
                                .items_center()
                                .child(icon(Icon::Search, px(15.0), theme::text_muted()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(self.command_palette.input.clone()),
                                )
                                .child(info_tip(
                                    "command-palette-help",
                                    "Type to filter commands, screens, projects, pipelines, executions, and agents. Exact, prefix, word-prefix, substring, and fuzzy matches are ranked automatically.",
                                )),
                        )
                        .child(list),
                ))
                .with_priority(19)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_model::AppView;

    #[test]
    fn ov12_tiered_matcher_orders_exact_prefix_word_substring_and_fuzzy() {
        let exact = match_score("forge", "Forge", "", "").unwrap();
        let prefix = match_score("forge", "Forge Backlog", "", "").unwrap();
        let word_prefix = match_score("forge", "Open Forge", "", "").unwrap();
        let substring = match_score("forge", "Reforged Pipeline", "", "").unwrap();
        let fuzzy = match_score("forge", "Fast Orchestration Engine", "", "").unwrap();

        assert_eq!(exact.tier, MatchTier::Exact);
        assert_eq!(prefix.tier, MatchTier::Prefix);
        assert_eq!(word_prefix.tier, MatchTier::WordPrefix);
        assert_eq!(substring.tier, MatchTier::Substring);
        assert_eq!(fuzzy.tier, MatchTier::Fuzzy);

        assert!(exact.tier > prefix.tier);
        assert!(prefix.tier > word_prefix.tier);
        assert!(word_prefix.tier > substring.tier);
        assert!(substring.tier > fuzzy.tier);
        assert!(match_score("zzzzz", "Forge", "Backlog", "tasks").is_none());
    }

    #[gpui::test]
    fn command_palette_navigates_and_executes_via_keyboard(cx: &mut gpui::TestAppContext) {
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual.update(|window, cx| {
            model.update(cx, |m, cx| {
                m.open_command_palette(window, cx);
                m.command_palette.input.update(cx, |input, cx| {
                    input.set_value("Learning", cx);
                });
            });
        });
        visual.run_until_parked();
        assert!(visual.debug_bounds("command-palette").is_some());

        visual.update(|window, cx| {
            model.update(cx, |m, cx| {
                m.palette_execute_selected(window, cx);
            });
        });
        visual.run_until_parked();
        model.read_with(visual, |m, _| {
            assert!(!m.command_palette.open);
            assert_eq!(m.active_view(), AppView::Learning);
        });
    }
}
