//! Live per-owner `Resources` tab inside the unified `Pipelines` screen (`I38–I40`, `N119`).
//!
//! Strictly enforces:
//! - Detailed sampling ONLY while this tab holds a live [`ikore_core::host::resources::ResourceView`] (`I39`).
//! - RAM & CPU displayed **per owner** — NEVER summed into an app-wide grand total (`N119`).
//! - `Project → Branch → Executions/Agents` hierarchy (`Subcamada-4B` §4.5).
//! - Safe `Cancel run` / `Restart` confirmation banner (`I40`, `UF7`: `Enter` never destructive).

use std::collections::BTreeMap;

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use ikore_core::host::resources::{OwnerKind, OwnerResourceUsage, ResourceBand, SubsystemKind};

use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::pipelines_v4::ResourceConfirmKind;
use crate::theme;
use crate::widgets::{ButtonVariant, btn, icon, info_tip, status_dot};

fn band_color(band: ResourceBand) -> gpui::Rgba {
    match band {
        ResourceBand::Green => theme::success(),
        ResourceBand::Amber => theme::warning(),
        ResourceBand::Red => theme::danger(),
    }
}

fn band_label(band: ResourceBand) -> &'static str {
    match band {
        ResourceBand::Green => "Healthy",
        ResourceBand::Amber => "Elevated",
        ResourceBand::Red => "Pressure",
    }
}

fn format_mib(bytes: u64) -> String {
    let mib = bytes as f64 / (1024.0 * 1024.0);
    if mib >= 1024.0 {
        format!("{:.2} GiB", mib / 1024.0)
    } else {
        format!("{mib:.0} MiB")
    }
}

fn owner_icon(kind: OwnerKind) -> Icon {
    match kind {
        OwnerKind::App => Icon::Cpu,
        OwnerKind::Execution => Icon::Terminal,
        OwnerKind::Sky => Icon::Database,
        OwnerKind::Ollama => Icon::Sparkles,
        OwnerKind::McpBridge => Icon::Plug,
    }
}

fn subsystem_for_owner(kind: OwnerKind) -> Option<SubsystemKind> {
    match kind {
        OwnerKind::Sky => Some(SubsystemKind::Sky),
        OwnerKind::Ollama => Some(SubsystemKind::Ollama),
        OwnerKind::McpBridge => Some(SubsystemKind::McpBridge),
        OwnerKind::App | OwnerKind::Execution => None,
    }
}

pub(crate) fn resources_tab_panel(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(snap) = model.pipelines_v4.resource_snapshot.clone() else {
        return div()
            .id("pipelines-resources-empty")
            .debug_selector(|| "pipelines-resources-empty".into())
            .size_full()
            .p_6()
            .text_sm()
            .text_color(theme::text_muted())
            .child("Opening live resource telemetry…")
            .into_any_element();
    };

    let sys = snap.light.system_memory;
    let avail_gib = sys.available_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let total_gib = sys.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let ram_color = band_color(snap.light.ram_band);
    let load_color = band_color(snap.light.load_band);
    let metric_header = snap.light.memory_metric_header.clone();
    let confirm = model.pipelines_v4.resource_confirm.clone();

    // Build Project -> Branch -> Execution Owners hierarchy (`Subcamada-4B` §4.5).
    let active_branch = model
        .active_branch_name(cx)
        .unwrap_or_else(|| "main".to_string());
    let project_names: BTreeMap<String, String> = model
        .projects_sidebar
        .projects
        .iter()
        .map(|p| (p.project.id.clone(), p.project.name.clone()))
        .collect();
    let mut tree: BTreeMap<(String, String), Vec<OwnerResourceUsage>> = BTreeMap::new();
    for owner in snap.light.owners {
        let proj_id = owner
            .project_id
            .clone()
            .unwrap_or_else(|| "workspace".to_string());
        let proj_label = project_names
            .get(&proj_id)
            .cloned()
            .unwrap_or(proj_id.clone());
        let branch_label = model
            .projects_sidebar
            .branches_by_project
            .get(&proj_id)
            .and_then(|branches| {
                owner.execution_id.as_ref().and_then(|eid| {
                    branches
                        .iter()
                        .find(|b| b.execution_ids.iter().any(|x| x == eid))
                        .map(|b| b.name.clone())
                })
            })
            .unwrap_or_else(|| active_branch.clone());
        tree.entry((proj_label, branch_label))
            .or_default()
            .push(owner);
    }

    let render_owner_row = |owner: OwnerResourceUsage, cx: &mut Context<AppModel>| -> AnyElement {
        let row_id = format!("resource-owner:{}", owner.owner_id);
        let action_id = owner.owner_id.clone();
        let action_label = owner.label.clone();
        let action_exec = owner.execution_id.clone();
        let action_proc = owner.processes.first().map(|p| p.identity.clone());
        let subsystem = subsystem_for_owner(owner.kind);
        let can_cancel = owner.kind == OwnerKind::Execution;

        div()
            .id(SharedString::from(row_id.clone()))
            .debug_selector(move || row_id.clone())
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon(owner_icon(owner.kind), px(14.0), theme::accent()))
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text())
                                    .truncate()
                                    .child(owner.label.clone()),
                            )
                            .child(div().text_xs().text_color(theme::text_subtle()).child(
                                format!(
                                    "{} process(es){}",
                                    owner.active_processes,
                                    if owner.background {
                                        " · EcoQoS background"
                                    } else {
                                        ""
                                    }
                                ),
                            )),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap_4()
                    .font_family(theme::FONT_MONO)
                    .text_xs()
                    .child(
                        div()
                            .w(px(64.0))
                            .text_color(theme::text())
                            .child(format!("{:.1}% CPU", owner.cpu_percent)),
                    )
                    .child(
                        div()
                            .w(px(118.0))
                            .text_color(theme::text())
                            .child(format!("WS {}", format_mib(owner.working_set_bytes))),
                    )
                    .child(
                        div()
                            .w(px(118.0))
                            .text_color(theme::text_muted())
                            .child(format!("Priv {}", format_mib(owner.private_bytes))),
                    )
                    .when(can_cancel, |right| {
                        let cid = action_id.clone();
                        let clabel = action_label.clone();
                        let cexec = action_exec.clone();
                        let cproc = action_proc.clone();
                        right.child(btn(
                            format!("resource-cancel:{}", owner.owner_id),
                            "Cancel run",
                            ButtonVariant::Ghost,
                            true,
                            cx,
                            move |model, cx| {
                                model.request_resource_action_confirm(
                                    cid.clone(),
                                    clabel.clone(),
                                    cexec.clone(),
                                    cproc.clone(),
                                    None,
                                    ResourceConfirmKind::CancelRun,
                                    cx,
                                );
                            },
                        ))
                    })
                    .when_some(subsystem, |right, sub| {
                        let rid = action_id.clone();
                        let rlabel = action_label.clone();
                        right.child(btn(
                            format!("resource-restart:{}", owner.owner_id),
                            "Restart",
                            ButtonVariant::Ghost,
                            true,
                            cx,
                            move |model, cx| {
                                model.request_resource_action_confirm(
                                    rid.clone(),
                                    rlabel.clone(),
                                    None,
                                    None,
                                    Some(sub),
                                    ResourceConfirmKind::RestartOwner,
                                    cx,
                                );
                            },
                        ))
                    }),
            )
            .into_any_element()
    };

    div()
        .id("pipelines-resources-tab")
        .debug_selector(|| "pipelines-resources-tab".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .p_4()
        .bg(theme::canvas())
        .flex()
        .flex_col()
        .gap_4()
        .child(
            // System headroom summary strip (NO summed app grand total, `N119`).
            div()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(status_dot(ram_color))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::text())
                                        .child(format!(
                                            "System RAM free: {avail_gib:.1} / {total_gib:.1} GiB ({})",
                                            band_label(snap.light.ram_band)
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(status_dot(load_color))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::text())
                                        .child(format!(
                                            "CLI admission: {}/{} active ({})",
                                            snap.light.active_cli_units,
                                            snap.light.global_cli_cap,
                                            band_label(snap.light.load_band)
                                        )),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text_subtle())
                                .child(format!(
                                    "{metric_header} · per owner only, never summed across shared pages."
                                )),
                        )
                        .child(info_tip(
                            "resources-per-owner-tip",
                            "Windows Working Set shares OS DLL pages between processes, so Ikore reports each owner independently instead of a misleading grand total.",
                        ))
                        .child(btn(
                            "resources-refresh",
                            "Refresh",
                            ButtonVariant::Secondary,
                            true,
                            cx,
                            |model, cx| model.open_pipelines_resource_view(cx),
                        )),
                ),
        )
        .when_some(confirm, |page, pending| {
            let is_restart = pending.action == ResourceConfirmKind::RestartOwner;
            let prompt_msg = if is_restart {
                format!(
                    "Confirm restarting `{}`? In-flight work in other owners stays untouched.",
                    pending.label
                )
            } else {
                format!(
                    "Confirm stopping `{}` via its Job Object? Repository files and undo history remain intact.",
                    pending.label
                )
            };
            page.child(
                div()
                    .id("resources-confirm-banner")
                    .debug_selector(|| "resources-confirm-banner".into())
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(if is_restart {
                        theme::warning()
                    } else {
                        theme::danger()
                    })
                    .bg(theme::surface_raised())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(
                                Icon::TriangleAlert,
                                px(15.0),
                                if is_restart {
                                    theme::warning()
                                } else {
                                    theme::danger()
                                },
                            ))
                            .child(div().text_xs().text_color(theme::text()).child(prompt_msg)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(btn(
                                "resources-confirm-cancel",
                                if is_restart { "Cancel" } else { "Keep running" },
                                ButtonVariant::Secondary,
                                true,
                                cx,
                                |model, cx| {
                                    model.pipelines_v4.resource_confirm = None;
                                    cx.notify();
                                },
                            ))
                            .child(btn(
                                "resources-confirm-stop",
                                if is_restart {
                                    "Restart service"
                                } else {
                                    "Stop execution"
                                },
                                ButtonVariant::Danger,
                                true,
                                cx,
                                |model, cx| model.confirm_resource_action(cx),
                            )),
                    ),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child("Active executions & agents by project and branch (per owner)"),
                )
                .when(tree.is_empty(), |col| {
                    col.child(
                        div()
                            .p_3()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::border())
                            .text_xs()
                            .text_color(theme::text_muted())
                            .child("No active execution processes."),
                    )
                })
                .children(tree.into_iter().map(|((proj_name, branch_name), owners)| {
                    let group_id = format!("resource-tree:{proj_name}:{branch_name}");
                    div()
                        .id(SharedString::from(group_id.clone()))
                        .debug_selector(move || group_id.clone())
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_1()
                                .text_xs()
                                .text_color(theme::text_subtle())
                                .child(icon(Icon::Repo, px(12.0), theme::text_subtle()))
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme::text())
                                        .child(proj_name),
                                )
                                .child("›")
                                .child(icon(Icon::GitBranch, px(12.0), theme::text_subtle()))
                                .child(
                                    div()
                                        .font_family(theme::FONT_MONO)
                                        .child(branch_name),
                                ),
                        )
                        .child(
                            div()
                                .pl_4()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(owners.into_iter().map(|o| render_owner_row(o, cx))),
                        )
                })),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_muted())
                        .child("Host & support services (per owner)"),
                )
                .children(
                    snap.external_owners
                        .into_iter()
                        .map(|o| render_owner_row(o, cx)),
                ),
        )
        .into_any_element()
}
