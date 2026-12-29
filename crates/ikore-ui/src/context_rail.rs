//! The single right work panel (v4 spec: `N181`, `N211`, `N236`, `UF9`).
//!
//! When open, renders the right column with tabs `Execution`, `History`, accumulable `Agent`
//! tabs, `Files`, `Search`, and transient `Diff`, plus a single `"Hide panel"` button in the
//! panel header. When collapsed or on narrow viewports (`N211`), returns `None` so the centre
//! view takes 100% of the width and the top breadcrumb line exposes `"Show panel"`.
//! Home, the Companion and Pulsations have panels of their own in the same frame.

use gpui::{
    AnyElement, App, Context, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px,
};
use ikore_core::terminals::CliAvailabilityState;

use crate::app_model::{AppModel, AppView};
use crate::appearance::geometry::{Side, Surface};
use crate::flow::FlowTarget;
use crate::icons::Icon;
use crate::pipeline_status::PipelineStatus;
use crate::sizing::{CONTEXT_RAIL_AUTO_COLLAPSE_BELOW, CONTEXT_RAIL_WIDTH};
use crate::theme;
use crate::widgets::{badge, icon, pipeline_stepper, small_icon_button};
use crate::work_panel::WorkPanelTab;

/// `(collapsed, forced)`: the panel is hidden when the developer collapsed it or when the
/// window is too narrow for the centre column to keep its minimum width alongside the sidebar.
pub(crate) fn effective_collapsed(model: &AppModel, window: &Window, cx: &App) -> (bool, bool) {
    let sidebar = if crate::projects_sidebar::sidebar_shown(model, window) {
        crate::projects_sidebar::PROJECTS_SIDEBAR_WIDTH
    } else {
        gpui::px(0.0)
    };
    let forced = window.viewport_size().width < CONTEXT_RAIL_AUTO_COLLAPSE_BELOW + sidebar;
    (forced || model.context_rail_collapsed(cx), forced)
}

/// The foot of the panel, where the Companion button rests.
pub(crate) const COMPANION_STRIP: f32 = 44.0;

/// The single right panel, or `None` whenever collapsed (`N211`: zero 48px strip).
pub(crate) fn context_rail(
    model: &AppModel,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let (collapsed, _forced) = effective_collapsed(model, window, cx);
    if collapsed {
        return None;
    }

    let toggle = small_icon_button(
        "context-rail-toggle",
        Icon::PanelRightClose,
        crate::widgets::Tooltip::new("Hide panel"),
        true,
        cx,
        |model, window, cx| {
            model.dispatch_ui_command(
                crate::shell_commands::UiCommand::ToggleWorkPanel,
                "context-rail-toggle",
                window,
                cx,
            );
        },
    );

    // The Companion tab has its own panel: the conversation and the scope.
    if model.active_view() == AppView::Chat {
        return Some(frame(
            model,
            crate::companion_panel::panel(model, toggle, cx),
        ));
    }

    if model.active_view() == AppView::Workspace {
        return Some(frame(
            model,
            crate::workspace_v4::panel::panel(model, toggle, cx),
        ));
    }

    if model.active_view() == AppView::Home {
        return Some(frame(
            model,
            crate::home_v4::panel::panel(model, toggle, cx),
        ));
    }

    if model.active_view() == AppView::Pulsations {
        return Some(frame(
            model,
            crate::pulsations_v4::panel::panel(model, toggle, cx),
        ));
    }

    if model.active_view() == AppView::Forge {
        return Some(frame(
            model,
            crate::forge_v4::panel::panel(model, toggle, cx),
        ));
    }

    if model.active_view() == AppView::Logs {
        return Some(frame(
            model,
            crate::logs_v4::panel::panel(model, toggle, cx),
        ));
    }

    if model.active_view() == AppView::Vault {
        return Some(frame(
            model,
            crate::observatory_v4::panel::panel(model, toggle, cx),
        ));
    }

    if model.active_view() == AppView::Notes {
        return Some(frame(model, crate::notes_v4::panel(model, toggle, cx)));
    }

    let shown = crate::pipelines_v4::run_panel::shown_run(model, cx);
    let body = match model.work_panel.tab {
        WorkPanelTab::Execution => match &shown {
            Some(shown) => crate::pipelines_v4::run_panel::execution(
                model,
                shown,
                project_cards(model, cx),
                cx,
            ),
            None => overview(model, cx),
        },
        WorkPanelTab::History => crate::work_panel::history_tab(model, cx),
        WorkPanelTab::Agent => crate::pipelines_v4::agent_panel::agent_tab(model, cx),
        WorkPanelTab::Files => crate::work_panel::files_tab(model, cx),
        WorkPanelTab::Search => crate::work_panel::search_tab(model, cx),
        WorkPanelTab::Diff => crate::run_changes::diff_tab(model, cx),
    };
    // The run on screen heads the panel, and the button that hides the panel stays in the head
    // (`N211`): on the tabs line when there is no run.
    let (head, tabs_toggle) = match &shown {
        Some(shown) => (
            Some(crate::pipelines_v4::run_panel::header(
                model, shown, toggle, cx,
            )),
            None,
        ),
        None => (None, Some(toggle)),
    };

    Some(frame(
        model,
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(head)
            .child(crate::work_panel::tab_strip(model, tabs_toggle, cx))
            .child(body)
            .into_any_element(),
    ))
}

/// The panel's own frame, with the strip the Companion button rests on.
fn frame(model: &AppModel, content: AnyElement) -> AnyElement {
    div()
        .flex_shrink_0()
        .min_h_0()
        .w(CONTEXT_RAIL_WIDTH + px(12.0))
        .pl(px(4.0))
        .pr(px(8.0))
        .pb(px(8.0))
        .flex()
        .child(
            div()
                .id("context-rail")
                .debug_selector(|| "context-rail".into())
                .when_some(model.work_panel.focus_handle(), |rail, focus| {
                    rail.track_focus(focus)
                })
                .flex_1()
                .min_w_0()
                .min_h_0()
                .rounded_lg()
                .card_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::surface())
                .overflow_hidden()
                .flex()
                .flex_col()
                .child(content)
                // The Companion button sits on this strip, and covers nothing.
                .child(
                    div()
                        .flex_shrink_0()
                        .h(px(COMPANION_STRIP))
                        .divider(Side::Top),
                ),
        )
        .into_any_element()
}

/// What the panel says about the project when no run is on screen.
fn overview(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let content = div()
        .id("context-rail-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .child(actions_card(model, cx))
        .child(pipeline_card(model, cx))
        .children(project_cards(model, cx));
    crate::steady::steady("overview-steady", "overview", content).into_any_element()
}

/// The decisions that wait and the state of the runtime, under whatever the panel shows.
fn project_cards(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let mut cards = vec![waiting_card(model, cx), health_card(model, cx)];
    cards.extend(usage_card(model, cx));
    cards
}

fn card(id: &'static str, title: &'static str) -> gpui::Stateful<gpui::Div> {
    crate::pipelines_v4::run_panel::section(title, None)
        .id(id)
        .debug_selector(move || id.into())
}

fn active_status(model: &AppModel, cx: &App) -> Option<(SharedString, PipelineStatus)> {
    let pulsations = model.pulsations.read(cx);
    let agents = model.agents.read(cx);
    pulsations.active().map(|active| {
        (
            SharedString::from(active.feature_name.trim().to_string()),
            PipelineStatus::derive(active, agents.snapshot.as_ref()),
        )
    })
}

/// Where the active pulsation is. Clicking anywhere on the card opens Pulsations.
fn pipeline_card(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let card = card("rail-card-pipeline", "Current run")
        .cursor_pointer()
        .hover(|style| style.bg(theme::hover_bg()))
        .on_click(cx.listener(|model, _, window, cx| {
            model.dispatch_ui_command(
                crate::shell_commands::UiCommand::Navigate(AppView::Pulsations),
                "context-rail-pipeline",
                window,
                cx,
            );
        }));
    match active_status(model, cx) {
        Some((feature, status)) => card
            .child(
                div()
                    .text_sm()
                    .font_weight(theme::strong())
                    .text_ellipsis()
                    .child(if feature.is_empty() {
                        SharedString::from("Untitled run")
                    } else {
                        feature
                    }),
            )
            .child(pipeline_stepper(&status, "rail-pipeline", true))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(crate::animated_icon::status_glyph_for_tone(
                        "context-rail-status",
                        status.tone,
                        px(13.0),
                        status.tone.color(),
                    ))
                    .child(format!(
                        "{} · {}",
                        crate::pipeline_status::step_label(status.stage),
                        status.state
                    )),
            )
            .into_any_element(),
        None => card
            .child(
                div()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child("Nothing runs in this project."),
            )
            .into_any_element(),
    }
}

/// One line per kind of decision the runtime is parked on. Only non-zero rows render.
fn waiting_rows(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let (hitl, failures, active_id) = {
        let pulsations = model.pulsations.read(cx);
        (
            pulsations.awaiting_hitl,
            pulsations.awaiting_failure,
            pulsations.active_id(),
        )
    };
    let clarifications = model.resolution.read(cx).chips.len();
    let first_chip = model
        .resolution
        .read(cx)
        .chips
        .first()
        .map(|chip| chip.id.clone());
    let fallbacks = model.agents.read(cx).fallbacks.len();

    let review_target = match active_id {
        Some(id) => {
            FlowTarget::PulsationSection(id, crate::pulsations::PulsationDetailSection::Review)
        }
        None => FlowTarget::View(AppView::Pulsations),
    };
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut push =
        |id: &'static str, count: usize, label: &'static str, color, target: WaitingTarget| {
            if count == 0 {
                return;
            }
            let id = SharedString::from(format!("rail-waiting-{id}"));
            let selector = id.clone();
            let row = div()
                .id(id)
                .debug_selector(move || selector.to_string())
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .row_corners()
                .cursor_pointer()
                .hover(|style| style.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, window, cx| match &target {
                    WaitingTarget::Flow(target) => model.run_next_step(target.clone(), window, cx),
                    WaitingTarget::Chip(id) => model.toggle_resolution_chip(id.clone(), cx),
                    WaitingTarget::NextRun => {
                        if let Some((project, kind, id)) = model.waiting_runs(cx).into_iter().next()
                        {
                            model.open_sidebar_session(&project, kind, id, Some(window), cx);
                        }
                    }
                }))
                .child(badge(count, theme::surface_raised(), color))
                .child(div().text_color(theme::text()).text_xs().child(label));
            rows.push(row.into_any_element());
        };
    push(
        "hitl",
        hitl,
        if hitl == 1 {
            "review to approve"
        } else {
            "reviews to approve"
        },
        theme::needs(),
        WaitingTarget::Flow(review_target),
    );
    push(
        "failures",
        failures,
        if failures == 1 {
            "failure to resolve"
        } else {
            "failures to resolve"
        },
        theme::danger(),
        WaitingTarget::Flow(FlowTarget::View(AppView::Pulsations)),
    );
    push(
        "clarifications",
        clarifications,
        if clarifications == 1 {
            "question from Specification"
        } else {
            "questions from Specification"
        },
        theme::accent(),
        match first_chip {
            Some(id) => WaitingTarget::Chip(id),
            None => WaitingTarget::Flow(FlowTarget::View(AppView::Pulsations)),
        },
    );
    push(
        "fallbacks",
        fallbacks,
        if fallbacks == 1 {
            "CLI to replace"
        } else {
            "CLIs to replace"
        },
        theme::warning(),
        WaitingTarget::Flow(FlowTarget::View(AppView::Agents)),
    );
    push(
        "runs",
        model.waiting_runs(cx).len(),
        if model.waiting_runs(cx).len() == 1 {
            "run waits for you"
        } else {
            "runs wait for you"
        },
        theme::needs(),
        WaitingTarget::NextRun,
    );
    rows
}

#[derive(Clone)]
enum WaitingTarget {
    Flow(FlowTarget),
    Chip(String),
    /// The first run that waits, in whatever project it is.
    NextRun,
}

fn waiting_card(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let rows = waiting_rows(model, cx);
    let card = card("rail-card-waiting", "Waits for you");
    if rows.is_empty() {
        card.child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child("Nothing."),
        )
        .into_any_element()
    } else {
        card.children(rows).into_any_element()
    }
}

pub(crate) fn step_row_frame(
    id: SharedString,
    selector: SharedString,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    let v4 = crate::appearance::profiles::active().is_v4();
    let ink = if primary {
        theme::accent()
    } else {
        theme::text()
    };
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .tab_index(0)
        .h(px(30.0))
        .rounded(px(theme::RADIUS_BTN))
        .control_corners()
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(13.0))
        .text_color(ink)
        .cursor_pointer()
        .when(v4, |row| {
            row.px(px(8.0))
                .focus_visible(|style| style.bg(theme::accent_soft()))
                .when(primary, |row| {
                    row.bg(theme::accent_soft())
                        .font_weight(FontWeight::MEDIUM)
                        .border_1()
                        .border_color(theme::accent_soft())
                        .hover(|style| style.border_color(theme::accent()))
                })
                .when(!primary, |row| {
                    row.hover(|style| style.bg(theme::surface_hover()))
                })
        })
        .when(!v4, |row| {
            row.when(primary, |row| {
                row.px(px(8.0))
                    .bg(theme::accent_soft())
                    .font_weight(theme::strong())
                    .border_1()
                    .border_color(theme::accent_soft())
                    .hover(|style| style.border_color(theme::accent()))
                    .focus_visible(|style| {
                        style
                            .bg(theme::accent_soft())
                            .border_2()
                            .border_color(theme::accent())
                            .px(px(7.0))
                    })
            })
            .when(!primary, |row| {
                row.px(px(7.0))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .hover(|style| style.bg(theme::surface_hover()))
                    .focus_visible(|style| {
                        style
                            .bg(theme::accent_soft())
                            .border_2()
                            .border_color(theme::accent())
                            .px(px(6.0))
                    })
            })
        })
}

/// What to do next: the most useful step stands out and the others follow (`UF9`).
fn actions_card(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let steps = crate::flow::next_steps(model, cx);
    let card = card("rail-card-actions", "Next step");
    if steps.is_empty() {
        return card
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child("Nothing to do right now."),
            )
            .into_any_element();
    }
    card.children(steps.into_iter().enumerate().map(|(index, step)| {
        let primary = index == 0;
        let target = step.target.clone();
        let id = SharedString::from(format!("rail-step-{}", step.id));
        let selector = id.clone();
        let ink = if primary {
            theme::accent()
        } else {
            theme::text()
        };
        step_row_frame(id, selector, primary)
            .on_click(cx.listener(move |model, _, window, cx| {
                model.run_next_step(target.clone(), window, cx);
            }))
            .child(icon(step.icon, px(14.0), ink))
            .child(div().min_w_0().truncate().child(step.label.clone()))
    }))
    .into_any_element()
}

/// Three monospace facts about the runtime, plus background work when there is any.
pub(crate) fn health_lines(model: &AppModel, cx: &App) -> Vec<(Icon, gpui::Rgba, String)> {
    let mut lines = Vec::new();

    let cli = model.agents.read(cx).snapshot.as_ref().map(|snapshot| {
        let ready = snapshot
            .discovery
            .iter()
            .filter(|cli| cli.state == CliAvailabilityState::Available)
            .count();
        (ready, snapshot.discovery.len())
    });
    lines.push(match cli {
        Some((ready, total)) if total > 0 => (
            Icon::Cpu,
            if ready > 0 {
                theme::text()
            } else {
                theme::warning()
            },
            format!("CLIs  {ready} of {total} ready"),
        ),
        Some(_) => (Icon::Cpu, theme::text_muted(), "CLIs  none found".into()),
        None => (Icon::Cpu, theme::text_muted(), "CLIs  not checked".into()),
    });

    let settings = model.settings.read(cx);
    lines.push(match settings.snapshot.as_ref() {
        Some(snapshot) => {
            let providers = snapshot.connections.iter().filter(|c| c.enabled).count();
            let cooling = snapshot
                .resilience
                .states
                .iter()
                .filter(|state| state.state != "closed")
                .count();
            (
                Icon::Zap,
                if cooling > 0 {
                    theme::warning()
                } else {
                    theme::text()
                },
                if cooling > 0 {
                    format!("Providers  {providers} · {cooling} cooling down")
                } else {
                    format!("Providers  {providers}")
                },
            )
        }
        None => (
            Icon::Zap,
            theme::text_muted(),
            "Providers  not checked".into(),
        ),
    });

    lines.push(match &settings.embedding_readiness {
        Some(report) => {
            let ok = report.ollama_reachable && report.model_installed && report.embedding_call_ok;
            (
                Icon::Database,
                if ok { theme::text() } else { theme::warning() },
                if ok {
                    format!("Embeddings  {}", report.model)
                } else if !report.ollama_reachable {
                    "Embeddings  Ollama does not answer".into()
                } else if !report.model_installed {
                    format!("Embeddings  {} is missing", report.model)
                } else {
                    "Embeddings  the test call failed".into()
                },
            )
        }
        None => (
            Icon::Database,
            theme::text_muted(),
            "Embeddings  not checked".into(),
        ),
    });

    if let Some(ikore_core::embedding_service::ModelPullEvent::Progress {
        completed, total, ..
    }) = model.model_pull_status()
        && *total > 0
    {
        lines.push((
            Icon::Download,
            theme::accent(),
            format!(
                "Downloading the model  {}%",
                completed.saturating_mul(100) / total
            ),
        ));
    }
    lines
}

fn health_card(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let lines = health_lines(model, cx);
    card("rail-card-health", "Runtime")
        .cursor_pointer()
        .hover(|style| style.bg(theme::hover_bg()))
        .on_click(cx.listener(|model, _, _, cx| {
            let page = model.settings_health_page(cx);
            model.open_settings(Some(page), cx);
        }))
        .children(lines.into_iter().map(|(glyph, color, text)| {
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(12.5))
                .text_color(theme::words(color))
                .child(icon(glyph, px(12.0), color))
                .child(div().flex_1().min_w_0().text_ellipsis().child(text))
        }))
        .into_any_element()
}

/// Token totals of the active pulsation, or nothing when no summary has been read yet.
fn usage_card(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let totals = model
        .pulsations
        .read(cx)
        .usage
        .summary
        .as_ref()
        .map(|summary| summary.totals.clone())?;
    let input = totals.input_tokens.unwrap_or(0).max(0) as u64;
    let output = totals.output_tokens.unwrap_or(0).max(0) as u64;
    Some(
        card("rail-card-usage", "Tokens of this run")
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .font_family(theme::code_font())
                    .text_xs()
                    .child(icon(Icon::Zap, px(12.0), theme::text_muted()))
                    .child(format!(
                        "in {} · out {}",
                        crate::shell::compact_count(input),
                        crate::shell::compact_count(output)
                    )),
            )
            .into_any_element(),
    )
}
