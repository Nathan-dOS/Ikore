//! Simultaneous CLI terminals tab inside the unified `Pipelines` screen (`N164`, `S15`).
//!
//! Displays live CLI runs across executions side by side in a responsive 2-column grid,
//! with text search, urgency filter pills, slot capacity indicator, and one-click jumps to
//! the owning agent or bottom dock. Contains zero prototype demo controls (`4.6.1`).

use std::collections::BTreeMap;

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};

use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::pipelines_v4::{TerminalTileEntry, TileUrgency};
use crate::theme;
use crate::widgets::{ButtonVariant, btn, icon, info_tip, status_dot};

fn urgency_color(urgency: TileUrgency) -> gpui::Rgba {
    match urgency {
        TileUrgency::NeedsYou => theme::needs(),
        TileUrgency::Failed => theme::danger(),
        TileUrgency::Running => theme::running(),
        TileUrgency::WaitingQuota => theme::warning(),
        TileUrgency::Done => theme::success(),
        TileUrgency::Idle => theme::gray(),
    }
}

pub(crate) fn terminals_tab_panel(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let query = model
        .pipelines_v4
        .terminals_search
        .read(cx)
        .value()
        .trim()
        .to_ascii_lowercase();
    let filter = model.pipelines_v4.terminals_filter;
    let active_units = model.pipelines_v4.cli_active_units;
    let cap = model.pipelines_v4.cli_cap;
    let queued = model.pipelines_v4.cli_queued;

    let filtered: Vec<TerminalTileEntry> = model
        .pipelines_v4
        .terminal_tiles
        .iter()
        .filter(|tile| {
            if let Some(f) = filter
                && tile.urgency != f
            {
                return false;
            }
            if query.is_empty() {
                return true;
            }
            tile.agent_name.to_ascii_lowercase().contains(&query)
                || tile.execution_label.to_ascii_lowercase().contains(&query)
                || tile.backend_label.to_ascii_lowercase().contains(&query)
                || tile
                    .lines
                    .iter()
                    .any(|line| line.to_ascii_lowercase().contains(&query))
        })
        .cloned()
        .collect();

    // Group terminals by execution (`N164`).
    let mut grouped: BTreeMap<String, (String, Vec<TerminalTileEntry>)> = BTreeMap::new();
    for tile in filtered {
        grouped
            .entry(tile.execution_id.clone())
            .or_insert_with(|| (tile.execution_label.clone(), Vec::new()))
            .1
            .push(tile);
    }

    let filter_pill = |id: &'static str,
                       label: &'static str,
                       target: Option<TileUrgency>,
                       cx: &mut Context<AppModel>| {
        let selected = filter == target;
        div()
            .id(id)
            .debug_selector(move || id.into())
            .px(px(8.0))
            .py(px(3.0))
            .rounded_full()
            .border_1()
            .border_color(if selected {
                theme::accent()
            } else {
                theme::border()
            })
            .bg(if selected {
                theme::accent_soft()
            } else {
                theme::surface_raised()
            })
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(if selected {
                theme::text()
            } else {
                theme::text_muted()
            })
            .cursor_pointer()
            .on_click(cx.listener(move |model, _, _, cx| {
                model.pipelines_v4.terminals_filter = target;
                cx.notify();
            }))
            .child(label)
    };

    let mut body = div()
        .id("pipelines-terminals-list")
        .debug_selector(|| "pipelines-terminals-list".into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .p_4()
        .flex()
        .flex_col()
        .gap_4();

    if grouped.is_empty() {
        body = body.child(
            div()
                .p_6()
                .rounded_lg()
                .border_1()
                .border_color(theme::border())
                .bg(theme::surface_raised())
                .text_sm()
                .text_color(theme::text_muted())
                .child("No active or matching CLI terminals in this project."),
        );
    } else {
        for (exec_id, (exec_label, tiles)) in grouped {
            let group_id = format!("terminals-group:{exec_id}");
            let mut grid = div().flex().flex_wrap().gap_3();
            for tile in tiles {
                let card_id = format!("terminal-tile:{}", tile.run_id);
                let jump_pid = tile.pipeline_id.clone();
                let jump_aid = tile.agent_id.clone();
                let jump_exec = tile.execution_id.clone();
                let dot_color = urgency_color(tile.urgency);
                grid = grid.child(
                    div()
                        .id(SharedString::from(card_id.clone()))
                        .debug_selector(move || card_id.clone())
                        .w(px(420.0))
                        .min_w(px(320.0))
                        .flex_grow()
                        .rounded_lg()
                        .border_1()
                        .border_color(theme::border())
                        .bg(theme::surface())
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .px_3()
                                .py_2()
                                .border_b_1()
                                .border_color(theme::border())
                                .bg(theme::surface_raised())
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(status_dot(dot_color))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme::text())
                                                .truncate()
                                                .child(tile.agent_name.clone()),
                                        )
                                        .child(
                                            div()
                                                .font_family(theme::FONT_MONO)
                                                .text_xs()
                                                .text_color(theme::text_subtle())
                                                .truncate()
                                                .child(tile.backend_label.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(dot_color)
                                                .child(tile.status_label.clone()),
                                        )
                                        .child(btn(
                                            format!("terminal-jump:{}", tile.run_id),
                                            "Inspect agent",
                                            ButtonVariant::Ghost,
                                            true,
                                            cx,
                                            move |model, cx| {
                                                model.open_pipeline_in_v4(
                                                    jump_pid.clone(),
                                                    Some(jump_exec.clone()),
                                                    1000.0,
                                                    cx,
                                                );
                                                model.open_v4_agent_inspector(
                                                    jump_pid.clone(),
                                                    jump_aid.clone(),
                                                    None,
                                                    cx,
                                                );
                                            },
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .p_3()
                                .bg(theme::canvas())
                                .font_family(theme::FONT_MONO)
                                .text_xs()
                                .text_color(theme::text_muted())
                                .flex()
                                .flex_col()
                                .gap_1()
                                .children(
                                    tile.lines
                                        .into_iter()
                                        .map(|line| div().min_w_0().truncate().child(line)),
                                ),
                        ),
                );
            }
            body = body.child(
                div()
                    .id(SharedString::from(group_id.clone()))
                    .debug_selector(move || group_id.clone())
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(Icon::Terminal, px(13.0), theme::accent()))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text())
                                    .child(exec_label),
                            ),
                    )
                    .child(grid),
            );
        }
    }

    div()
        .id("pipelines-terminals-tab")
        .debug_selector(|| "pipelines-terminals-tab".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(theme::canvas())
        .child(
            div()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(280.0))
                                .child(model.pipelines_v4.terminals_search.clone()),
                        )
                        .child(filter_pill("terminals-filter-all", "All", None, cx))
                        .child(filter_pill(
                            "terminals-filter-running",
                            "Running",
                            Some(TileUrgency::Running),
                            cx,
                        ))
                        .child(filter_pill(
                            "terminals-filter-needs",
                            "Needs you",
                            Some(TileUrgency::NeedsYou),
                            cx,
                        ))
                        .child(filter_pill(
                            "terminals-filter-failed",
                            "Failed",
                            Some(TileUrgency::Failed),
                            cx,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .px_2()
                                .py(px(3.0))
                                .rounded_md()
                                .border_1()
                                .border_color(theme::border())
                                .bg(theme::surface_raised())
                                .font_family(theme::FONT_MONO)
                                .text_xs()
                                .text_color(theme::text_muted())
                                .child(format!(
                                    "CLI slots {active_units}/{cap} · {queued} queued"
                                )),
                        )
                        .child(info_tip(
                            "terminals-cap-tip",
                            "Unified CLI admission cap across every running pipeline. Queued steps start automatically as slots free up.",
                        )),
                ),
        )
        .child(body)
        .into_any_element()
}
