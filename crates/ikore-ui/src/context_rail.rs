//! The single right work panel (v4 spec: `N181`, `N211`, `N236`, `UF9`).
//!
//! When open, renders the right column with tabs `Execution`, `History`, accumulable `Agent`
//! tabs, `Files`, `Search`, and transient `Diff`, plus a single `"Hide panel"` button in the
//! panel header. When collapsed or on narrow viewports (`N211`), returns `None` so the centre
//! view takes 100% of the width and the top breadcrumb line exposes `"Show panel"`.
//! Home never renders it: Home *is* the work overview unfolded.

use gpui::{
    AnyElement, App, Context, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px,
};
use ikore_core::terminals::CliAvailabilityState;

use crate::app_model::{AppModel, AppView};
use crate::flow::FlowTarget;
use crate::icons::Icon;
use crate::pipeline_status::PipelineStatus;
use crate::sizing::{CONTEXT_RAIL_AUTO_COLLAPSE_BELOW, CONTEXT_RAIL_WIDTH};
use crate::theme;
use crate::widgets::{badge, icon, icon_button, info_tip, pipeline_stepper};
use crate::work_panel::WorkPanelTab;

/// How much room a card has: the rail's compact column or Home's wide cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Density {
    Compact,
    #[allow(dead_code)]
    Hero,
}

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

/// The single right panel, or `None` on Home and whenever collapsed (`N211`: zero 48px strip).
pub(crate) fn context_rail(
    model: &AppModel,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    if model.active_view() == AppView::Home {
        return None;
    }
    let (collapsed, _forced) = effective_collapsed(model, window, cx);
    if collapsed {
        return None;
    }

    let toggle = icon_button(
        "context-rail-toggle",
        Icon::PanelRightClose,
        crate::widgets::Tooltip::new("Hide panel"),
        false,
        None,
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

    let body = match model.work_panel.tab {
        WorkPanelTab::Execution => div()
            .id("context-rail-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(next_step_strip(model, cx))
            .child(pipeline_card(model, cx))
            .child(waiting_card(model, cx))
            .child(actions_card(model, cx))
            .child(health_card(model, cx))
            .when_some(usage_card(model, cx), |column, card| column.child(card))
            .into_any_element(),
        WorkPanelTab::History => crate::work_panel::history_tab(model, cx),
        WorkPanelTab::Agent => crate::work_panel::agent_tab(model, cx),
        WorkPanelTab::Files => crate::work_panel::files_tab(model, cx),
        WorkPanelTab::Search => crate::work_panel::search_tab(model, cx),
        WorkPanelTab::Diff => crate::run_changes::diff_tab(model, cx),
    };

    Some(
        div()
            .id("context-rail")
            .debug_selector(|| "context-rail".into())
            .when_some(model.work_panel.focus_handle(), |rail, focus| {
                rail.track_focus(focus)
            })
            .w(CONTEXT_RAIL_WIDTH)
            .flex_shrink_0()
            .min_h_0()
            .flex()
            .flex_col()
            .bg(theme::canvas())
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_2()
                    .pr_1()
                    .py_1()
                    .child(crate::work_panel::tab_strip(model, cx))
                    .child(div().flex_shrink_0().child(toggle)),
            )
            .child(body)
            .into_any_element(),
    )
}

/// Prominent Next Step strip (`UF9`) at the top of the `Execution` tab.
fn next_step_strip(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let primary = crate::flow::next_steps(model, cx).into_iter().next();
    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_subtle())
                        .child("NEXT STEP"),
                )
                .child(info_tip(
                    "work-next-step",
                    "Shows the single highest-priority action waiting for you across active executions.",
                )),
        );

    match primary {
        Some(step) => {
            let target = step.target.clone();
            div()
                .id("rail-next-step")
                .debug_selector(|| "rail-next-step".into())
                .flex_shrink_0()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .flex()
                .flex_col()
                .gap_2()
                .child(header)
                .child(
                    div()
                        .id("rail-next-step-action")
                        .debug_selector(|| "rail-next-step-action".into())
                        .px_2()
                        .py(px(6.0))
                        .rounded_md()
                        .bg(theme::accent_soft())
                        .border_1()
                        .border_color(theme::border())
                        .cursor_pointer()
                        .hover(|s| s.border_color(theme::accent()))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::accent())
                        .on_click(cx.listener(move |model, _, window, cx| {
                            model.run_next_step(target.clone(), window, cx);
                        }))
                        .child(icon(step.icon, px(14.0), theme::accent()))
                        .child(div().flex_1().min_w_0().truncate().child(step.label)),
                )
                .into_any_element()
        }
        None => div()
            .id("rail-next-step")
            .debug_selector(|| "rail-next-step".into())
            .flex_shrink_0()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .flex()
            .flex_col()
            .gap_1()
            .child(header)
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("All caught up — no pending human action."),
            )
            .into_any_element(),
    }
}

fn card(id: &'static str, eyebrow: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex_shrink_0()
        .p_3()
        .rounded_lg()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_subtle())
                .child(eyebrow),
        )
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
    let card = card("rail-card-pipeline", "PIPELINE")
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface()))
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
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_ellipsis()
                    .child(if feature.is_empty() {
                        SharedString::from("Untitled pulsation")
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
                    .child(format!("{} · {}", status.agent_name, status.state)),
            )
            .into_any_element(),
        None => card
            .child(
                div()
                    .text_sm()
                    .text_color(theme::text_muted())
                    .child("No active pulsation"),
            )
            .into_any_element(),
    }
}

/// One line per kind of decision the runtime is parked on. Only non-zero rows render.
pub(crate) fn waiting_rows(
    model: &AppModel,
    density: Density,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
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
    let prefix = match density {
        Density::Compact => "rail-waiting-",
        Density::Hero => "home-waiting-",
    };
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut push =
        |id: &'static str, count: usize, label: &'static str, color, target: WaitingTarget| {
            if count == 0 {
                return;
            }
            let id = SharedString::from(format!("{prefix}{id}"));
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
                .cursor_pointer()
                .hover(|style| style.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, window, cx| match &target {
                    WaitingTarget::Flow(target) => model.run_next_step(target.clone(), window, cx),
                    WaitingTarget::Chip(id) => model.toggle_resolution_chip(id.clone(), cx),
                }))
                .child(badge(count, theme::surface_raised(), color))
                .child(
                    div()
                        .text_color(theme::text())
                        .when(density == Density::Compact, |label| label.text_xs())
                        .when(density == Density::Hero, |label| label.text_sm())
                        .child(label),
                );
            rows.push(row.into_any_element());
        };
    push(
        "hitl",
        hitl,
        "review(s) waiting for approval",
        theme::needs(),
        WaitingTarget::Flow(review_target),
    );
    push(
        "failures",
        failures,
        "stage failure(s) to resolve",
        theme::danger(),
        WaitingTarget::Flow(FlowTarget::View(AppView::Pulsations)),
    );
    push(
        "clarifications",
        clarifications,
        "clarification(s) from Specification",
        theme::accent(),
        match first_chip {
            Some(id) => WaitingTarget::Chip(id),
            None => WaitingTarget::Flow(FlowTarget::View(AppView::Pulsations)),
        },
    );
    push(
        "fallbacks",
        fallbacks,
        "CLI fallback decision(s)",
        theme::warning(),
        WaitingTarget::Flow(FlowTarget::View(AppView::Agents)),
    );
    rows
}

#[derive(Clone)]
enum WaitingTarget {
    Flow(FlowTarget),
    Chip(String),
}

fn waiting_card(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let rows = waiting_rows(model, Density::Compact, cx);
    let card = card("rail-card-waiting", "WAITING ON YOU");
    if rows.is_empty() {
        card.child(
            div()
                .text_xs()
                .text_color(theme::text_muted())
                .child("Nothing waiting on you"),
        )
        .into_any_element()
    } else {
        card.children(rows).into_any_element()
    }
}

/// The flow engine's next steps as icon rows.
fn actions_card(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let steps = crate::flow::next_steps(model, cx);
    let card = card("rail-card-actions", "NEXT");
    if steps.is_empty() {
        return card
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child("Nothing to do right now"),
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
        div()
            .id(id)
            .debug_selector(move || selector.to_string())
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py(px(6.0))
            .rounded_md()
            .cursor_pointer()
            .when(primary, |row| {
                row.bg(theme::accent_soft())
                    .border_1()
                    .border_color(theme::accent_soft())
                    .hover(|style| style.border_color(theme::accent()))
            })
            .when(!primary, |row| {
                row.hover(|style| style.bg(theme::surface_hover()))
            })
            .text_color(ink)
            .on_click(cx.listener(move |model, _, window, cx| {
                model.run_next_step(target.clone(), window, cx);
            }))
            .child(icon(step.icon, px(14.0), ink))
            .child(div().text_xs().child(step.label.clone()))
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
            format!("CLI  {ready} of {total} ready"),
        ),
        Some(_) => (Icon::Cpu, theme::text_muted(), "CLI  none detected".into()),
        None => (Icon::Cpu, theme::text_muted(), "CLI  not checked".into()),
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
                    format!("LLM  {providers} provider(s) · {cooling} cooling")
                } else {
                    format!("LLM  {providers} provider(s)")
                },
            )
        }
        None => (Icon::Zap, theme::text_muted(), "LLM  not checked".into()),
    });

    lines.push(match &settings.embedding_readiness {
        Some(report) => {
            let ok = report.ollama_reachable && report.model_installed && report.embedding_call_ok;
            (
                Icon::Database,
                if ok { theme::text() } else { theme::warning() },
                if ok {
                    format!("EMB  ready · {}", report.model)
                } else if !report.ollama_reachable {
                    "EMB  Ollama unreachable".into()
                } else if !report.model_installed {
                    format!("EMB  {} missing", report.model)
                } else {
                    "EMB  embedding call failed".into()
                },
            )
        }
        None => (
            Icon::Database,
            theme::text_muted(),
            "EMB  not checked".into(),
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
            format!("PULL {}%", completed.saturating_mul(100) / total),
        ));
    }
    lines
}

fn health_card(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let lines = health_lines(model, cx);
    card("rail-card-health", "RUNTIME")
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface()))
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
                .font_family(theme::FONT_MONO)
                .text_xs()
                .text_color(color)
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
        card("rail-card-usage", "PULSATION TOKENS")
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .font_family(theme::FONT_MONO)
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
