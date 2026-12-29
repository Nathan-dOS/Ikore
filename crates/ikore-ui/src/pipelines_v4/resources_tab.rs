//! What each owner uses right now (`I38`–`I40`): the app and its services, then the runs under
//! their project. Memory is always shown by owner and never added up (`N119`), and it is only
//! measured while this tab is open (`I39`).

use std::collections::BTreeMap;

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use ikore_core::host::resources::{OwnerKind, OwnerResourceUsage, SubsystemKind};

use super::terminals_tab::{capacity_bar, machine_capacity, memory};
use super::{ResourceActionConfirm, ResourceConfirmKind, TileUrgency, canvas_view::state_of};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::theme;
use crate::widgets::{ButtonVariant, info_tip, small_btn, state_mark};

const CPU: f32 = 64.0;
const MEMORY: f32 = 88.0;
const PROCESSES: f32 = 84.0;
const ACTION: f32 = 84.0;

fn subsystem(kind: OwnerKind) -> Option<SubsystemKind> {
    match kind {
        OwnerKind::Sky => Some(SubsystemKind::Sky),
        OwnerKind::Ollama => Some(SubsystemKind::Ollama),
        OwnerKind::McpBridge => Some(SubsystemKind::McpBridge),
        OwnerKind::App | OwnerKind::Execution => None,
    }
}

fn service_note(kind: OwnerKind) -> &'static str {
    match kind {
        OwnerKind::App => "the window and the engine",
        OwnerKind::Sky => "index and search",
        OwnerKind::Ollama => "local embeddings",
        OwnerKind::McpBridge => "one per agent that searches",
        OwnerKind::Execution => "",
    }
}

struct Row {
    selector: String,
    depth: u8,
    name: String,
    detail: Option<String>,
    mark: Option<TileUrgency>,
    /// Processor share, memory and process count; a project line has none.
    usage: Option<(f64, u64, u32)>,
    note: String,
    action: Option<ResourceActionConfirm>,
}

pub(crate) fn resources_tab_panel(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let page = div()
        .id("pipelines-resources-tab")
        .debug_selector(|| "pipelines-resources-tab".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(14.0));
    let Some(snapshot) = &model.pipelines_v4.resource_snapshot else {
        return page
            .child(
                div()
                    .debug_selector(|| "pipelines-resources-empty".into())
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child("Measuring…"),
            )
            .into_any_element();
    };

    let mut rows = Vec::new();
    let mut services: Vec<&OwnerResourceUsage> = snapshot.external_owners.iter().collect();
    services.sort_by_key(|owner| owner.kind != OwnerKind::App);
    for owner in services {
        let confirm = subsystem(owner.kind).map(|kind| ResourceActionConfirm {
            owner_id: owner.owner_id.clone(),
            label: owner.label.clone(),
            execution_id: None,
            process_identity: None,
            subsystem: Some(kind),
            action: ResourceConfirmKind::RestartOwner,
        });
        rows.push(Row {
            selector: format!("resource-owner:{}", owner.owner_id),
            depth: u8::from(owner.kind != OwnerKind::App),
            name: owner.label.clone(),
            detail: None,
            mark: None,
            usage: Some((
                owner.cpu_percent,
                owner.working_set_bytes,
                owner.active_processes,
            )),
            note: service_note(owner.kind).into(),
            action: confirm,
        });
    }

    // Project, then run, then the agents of the run.
    let mut projects: BTreeMap<String, BTreeMap<String, Vec<&OwnerResourceUsage>>> =
        BTreeMap::new();
    for owner in &snapshot.light.owners {
        let project = owner.project_id.clone().unwrap_or_default();
        let run = owner
            .execution_id
            .clone()
            .unwrap_or_else(|| owner.owner_id.clone());
        projects
            .entry(project)
            .or_default()
            .entry(run)
            .or_default()
            .push(owner);
    }
    // The project on screen first, then the others by name.
    let open = model.open_project_id(cx);
    let mut projects: Vec<_> = projects.into_iter().collect();
    projects.sort_by_cached_key(|(project, _)| {
        (
            Some(project) != open.as_ref(),
            model.sidebar_project_name(project, cx).0,
        )
    });
    for (project, runs) in projects {
        let (name, branch) = model.sidebar_project_name(&project, cx);
        rows.push(Row {
            selector: format!("resource-project:{project}"),
            depth: 0,
            name,
            detail: branch,
            mark: None,
            usage: None,
            note: String::new(),
            action: None,
        });
        for (run, agents) in runs {
            let (title, urgency, elapsed) = model.sidebar_run_name(&run, &agents[0].label);
            let sum = |value: fn(&OwnerResourceUsage) -> f64| {
                agents.iter().map(|agent| value(agent)).sum::<f64>()
            };
            rows.push(Row {
                selector: format!("resource-run:{run}"),
                depth: 1,
                name: title.clone(),
                detail: None,
                mark: Some(urgency),
                usage: Some((
                    sum(|agent| agent.cpu_percent),
                    agents.iter().map(|agent| agent.working_set_bytes).sum(),
                    agents.iter().map(|agent| agent.active_processes).sum(),
                )),
                note: elapsed.unwrap_or_default(),
                action: Some(ResourceActionConfirm {
                    owner_id: run.clone(),
                    label: title,
                    execution_id: Some(run.clone()),
                    process_identity: agents
                        .iter()
                        .find_map(|agent| agent.processes.first())
                        .map(|process| process.identity.clone()),
                    subsystem: None,
                    action: ResourceConfirmKind::CancelRun,
                }),
            });
            for agent in agents {
                rows.push(Row {
                    selector: format!("resource-owner:{}", agent.owner_id),
                    depth: 2,
                    name: agent.label.clone(),
                    detail: None,
                    mark: None,
                    usage: Some((
                        agent.cpu_percent,
                        agent.working_set_bytes,
                        agent.active_processes,
                    )),
                    note: if agent.background {
                        "in the background".into()
                    } else {
                        String::new()
                    },
                    action: None,
                });
            }
        }
    }

    let count = rows.len();
    let rows: Vec<AnyElement> = rows
        .into_iter()
        .enumerate()
        .map(|(index, row)| table_row(row, index + 1 == count, cx))
        .collect();
    let mut bar = capacity_bar("resources-capacity").children(machine_capacity(model, cx));
    if let Some((free, total)) = model.free_disk() {
        let low = free < 50 * (1 << 30) || (free as f64) < total as f64 * 0.15;
        bar = bar.child(super::terminals_tab::capacity(
            "capacity-disk",
            "Free disk",
            super::terminals_tab::gigabytes(free),
            Some(1.0 - free as f32 / total.max(1) as f32),
            if low {
                theme::warning()
            } else {
                theme::running()
            },
            format!("of {}", super::terminals_tab::gigabytes(total)),
        ));
    }
    let page = page.child(bar).child(
        div()
            .flex_shrink_0()
            .rounded(px(theme::RADIUS_CARD))
            .card_corners()
            .border_1()
            .border_color(theme::border())
            .frame()
            .bg(theme::surface())
            .overflow_hidden()
            .child(header())
            .children(rows),
    );
    crate::steady::steady("resources-steady", "resources", page).into_any_element()
}

fn header() -> AnyElement {
    let cell = |width: f32, text: &'static str| {
        div()
            .w(px(width))
            .flex_shrink_0()
            .flex()
            .justify_end()
            .child(text)
    };
    div()
        .h(px(29.0))
        .px(px(12.0))
        .bg(theme::surface_raised())
        .flex()
        .items_center()
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::text_muted())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child("Owner")
                .child(info_tip(
                    "resources-owner",
                    "Each line is measured on its own. Memory that two owners share would count twice, so the app never shows a total.",
                )),
        )
        .child(cell(CPU, "CPU"))
        .child(cell(MEMORY, "Memory"))
        .child(cell(PROCESSES, "Processes"))
        .child(div().flex_1().min_w_0().pl(px(20.0)).child("State"))
        .child(div().w(px(ACTION)).flex_shrink_0())
        .into_any_element()
}

fn table_row(row: Row, last: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let Row {
        selector,
        depth,
        name,
        detail,
        mark,
        usage,
        note,
        action,
    } = row;
    let number = |width: f32, text: String| {
        div()
            .w(px(width))
            .flex_shrink_0()
            .flex()
            .justify_end()
            .font_family(theme::code_font())
            .text_size(px(12.0))
            .text_color(theme::text())
            .child(text)
    };
    let (cpu, bytes, processes) = match usage {
        Some((cpu, bytes, processes)) => {
            (format!("{cpu:.0}%"), memory(bytes), processes.to_string())
        }
        None => Default::default(),
    };
    let mark_id = format!("{selector}:mark");
    let action_id = action.as_ref().map(|confirm| match confirm.action {
        ResourceConfirmKind::CancelRun => (
            format!("resource-cancel:{}", confirm.owner_id),
            "Stop…",
            true,
        ),
        // No row of this table restores a pipeline.
        ResourceConfirmKind::RestartOwner | ResourceConfirmKind::RestoreDefault => (
            format!("resource-restart:{}", confirm.owner_id),
            "Restart…",
            false,
        ),
    });
    div()
        .id(SharedString::from(selector.clone()))
        .child(crate::steady::mark(selector.clone()))
        .debug_selector(move || selector.clone())
        .h(px(31.0))
        .px(px(12.0))
        .when(!last, |row| row.divider(Side::Bottom))
        .hover(|style| style.bg(theme::surface_raised()))
        .flex()
        .items_center()
        .text_size(px(12.5))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(7.0))
                // The indent is a child: padding here would push the numbers of this row.
                .when(depth > 0, |cell| {
                    cell.child(div().flex_shrink_0().w(px(18.0 * f32::from(depth) - 7.0)))
                })
                .when_some(mark, |cell, urgency| {
                    cell.child(state_mark(mark_id, state_of(urgency), px(13.0)))
                })
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .when(depth == 0, |name| name.font_weight(theme::strong()))
                        .text_color(if depth == 2 {
                            theme::text_muted()
                        } else {
                            theme::text()
                        })
                        .child(name),
                )
                .when_some(detail, |cell, detail| {
                    cell.child(
                        div()
                            .flex_shrink_0()
                            .text_color(theme::text_subtle())
                            .child(detail),
                    )
                }),
        )
        .child(number(CPU, cpu))
        .child(number(MEMORY, bytes))
        .child(number(PROCESSES, processes))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl(px(20.0))
                .truncate()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(note),
        )
        .child(
            div()
                .w(px(ACTION))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .when_some(
                    action.zip(action_id),
                    |cell, (confirm, (id, text, stop))| {
                        let debug = id.clone();
                        cell.child(
                            div()
                                .id(SharedString::from(id))
                                .debug_selector(move || debug.clone())
                                .tab_index(0)
                                .px(px(7.0))
                                .h(px(22.0))
                                .rounded(px(5.0))
                                .control_corners()
                                .border_1()
                                .border_color(gpui::transparent_black())
                                .flex()
                                .items_center()
                                .text_size(px(12.0))
                                .text_color(if stop {
                                    theme::danger()
                                } else {
                                    theme::text_muted()
                                })
                                .cursor_pointer()
                                .hover(move |style| {
                                    style.bg(if stop {
                                        theme::danger_soft()
                                    } else {
                                        theme::surface_hover()
                                    })
                                })
                                .focus_visible(|style| style.border_color(theme::accent()))
                                .on_click(cx.listener(move |model, _, _, cx| {
                                    model.pipelines_v4.resource_confirm = Some(confirm.clone());
                                    cx.notify();
                                }))
                                .child(text),
                        )
                    },
                ),
        )
        .into_any_element()
}

/// Stopping asks once more, and the key that confirms by habit is on the safe answer (`UF7`).
pub(crate) fn confirm_dialog(
    confirm: &ResourceActionConfirm,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (title, detail, keep, go) = match confirm.action {
        ResourceConfirmKind::CancelRun => (
            format!("Stop {}?", confirm.label),
            "It counts as a cancelled run. The files it already wrote stay as they are.",
            "Keep running",
            "Stop the run",
        ),
        ResourceConfirmKind::RestartOwner => (
            format!("Restart {}?", confirm.label),
            "Agents that use it wait a few seconds and go on.",
            "Leave it",
            "Restart",
        ),
        ResourceConfirmKind::RestoreDefault => (
            format!("Go back to the default {}?", confirm.label),
            "The file of your copy leaves the project. Commit it first if you may want it again.",
            "Keep my copy",
            "Remove my copy",
        ),
    };
    gpui::deferred(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::scrim())
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("resources-confirm-banner")
                    .debug_selector(|| "resources-confirm-banner".into())
                    .w(px(400.0))
                    .p(px(16.0))
                    .rounded(px(if crate::appearance::profiles::active().is_v4() {
                        theme::RADIUS_MODAL
                    } else {
                        crate::appearance::geometry::sheet_radius()
                    }))
                    .border_1()
                    .border_color(if crate::appearance::profiles::active().is_v4() {
                        theme::border_strong()
                    } else {
                        crate::appearance::profiles::active().sheet_edge()
                    })
                    .control_edge(None)
                    .bg(theme::surface())
                    .shadow(theme::floating_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(theme::strong())
                            .text_color(theme::text())
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme::text_muted())
                            .child(detail),
                    )
                    .child(
                        div()
                            .mt(px(8.0))
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .child(small_btn(
                                "resources-confirm-keep",
                                keep,
                                ButtonVariant::Primary,
                                true,
                                cx,
                                |model, _, cx| {
                                    model.pipelines_v4.resource_confirm = None;
                                    cx.notify();
                                },
                            ))
                            .child(small_btn(
                                "resources-confirm-go",
                                go,
                                if confirm.action != ResourceConfirmKind::RestartOwner {
                                    ButtonVariant::Danger
                                } else {
                                    ButtonVariant::Secondary
                                },
                                true,
                                cx,
                                |model, _, cx| model.confirm_resource_action(cx),
                            )),
                    ),
            ),
    )
    .with_priority(10)
    .into_any_element()
}
