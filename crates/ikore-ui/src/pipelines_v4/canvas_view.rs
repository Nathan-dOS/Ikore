//! Unified `Pipelines` screen (`N179`, `N184`, `N303`, `R146`, `N160`, `N161`, `N175`).
//!
//! Renders the 3-tab screen (`Canvas`, `Terminals`, `Resources`), 2-level zoom flight
//! (`Overview` 3-column grid ↔ free Excalidraw-like pipeline graph / native drawing),
//! 3-level agent blocks, `F28-Q56` `WouldReformat` confirmation, and `F28-Q58` human
//! `Edit and approve` staged candidate workflow.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{
    AnyElement, Bounds, Context, FontWeight, MouseButton, MouseMoveEvent, MouseUpEvent,
    SharedString, Window, canvas, div, fill, point, prelude::*, px, size,
};
use ikore_contracts::pipeline_file::{ActionNodeKind, LinkKind};

use crate::animated_icon::AnimatedIcon;
use crate::app_model::{AppModel, AppView};
use crate::icons::Icon;
use crate::motion;
use crate::pipelines_v4::{
    GridTileKind, ParallelKind, PipelineTileEntry, PipelinesTab, PipelinesZoom, PreflightSeverity,
    TileUrgency, compute_parallel_kinds, detect_write_scope_overlaps, loop_round_chip,
    resources_tab, terminals_tab, thumb,
};
use crate::shell_commands::UiCommand;
use crate::theme;
use crate::widgets::{ButtonVariant, btn, icon, info_tip, status_dot};

const TILE_WIDTH: f32 = 238.0;
const TILE_HEIGHT: f32 = 138.0;
const TILE_GAP_X: f32 = 24.0;
const TILE_GAP_Y: f32 = 28.0;
const NODE_WIDTH: f32 = 216.0;
const NODE_HEIGHT: f32 = 128.0;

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

fn kind_pill_label(kind: GridTileKind, is_default_copy: bool) -> &'static str {
    match (kind, is_default_copy) {
        (GridTileKind::DefaultPipeline, true) => "copy",
        (GridTileKind::DefaultPipeline, false) => "default",
        (GridTileKind::UserPipeline, _) => "yours",
        (GridTileKind::ArchitectureDrawing, _) => "drawing",
    }
}

/// Top-level unified `Pipelines` screen rendered inside `#agents-panel` when v4 workspace is active.
pub(crate) fn pipelines_screen(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let now = Instant::now();
    if model.pipelines_v4.tick_flight(now) || model.pipelines_v4.has_live_canvas_motion() {
        window.request_animation_frame();
    }

    let active_tab = model.pipelines_v4.active_tab;
    let term_count = model.pipelines_v4.terminal_tiles.len();
    let zoom = model.pipelines_v4.zoom.clone();
    let open_tabs = model.pipelines_v4.open_pipeline_tabs.clone();
    let inspected_branch = model.inspected_branch.clone();
    let banner_notice = model.pipelines_v4.banner_notice.clone();

    let tab_button = |tab: PipelinesTab, badge: Option<usize>, cx: &mut Context<AppModel>| {
        let selected = active_tab == tab;
        let sel = format!("pipelines-tab:{}", tab.id());
        let label = match badge {
            Some(n) if n > 0 => format!("{} ({n})", tab.label()),
            _ => tab.label().to_string(),
        };
        let glyph = match tab {
            PipelinesTab::Canvas => Icon::Grid,
            PipelinesTab::Terminals => Icon::Terminal,
            PipelinesTab::Resources => Icon::Cpu,
        };
        div()
            .id(SharedString::from(sel.clone()))
            .debug_selector(move || sel.clone())
            .tab_index(0)
            .px_3()
            .py(px(5.0))
            .rounded_md()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_xs()
            .font_weight(if selected {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            })
            .cursor_pointer()
            .text_color(if selected {
                theme::text()
            } else {
                theme::text_muted()
            })
            .when(selected, |el| {
                el.bg(theme::surface_hover())
                    .border_1()
                    .border_color(theme::border())
            })
            .when(!selected, |el| el.hover(|s| s.bg(theme::hover_bg())))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.select_pipelines_tab(tab, cx);
            }))
            .child(icon(
                glyph,
                px(13.0),
                if selected {
                    theme::accent()
                } else {
                    theme::text_subtle()
                },
            ))
            .child(label)
    };

    // Sub-strip of open pipeline tabs + execution tabs (`R4`, `R5`) when on Canvas tab.
    let mut pipeline_tab_row = div().flex().items_center().gap_1().overflow_hidden();

    let is_overview = matches!(zoom, PipelinesZoom::Overview);
    pipeline_tab_row = pipeline_tab_row.child(
        div()
            .id("pipelines-overview-tab")
            .debug_selector(|| "pipelines-overview-tab".into())
            .px_2()
            .py(px(3.0))
            .rounded_md()
            .text_xs()
            .font_weight(if is_overview {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .cursor_pointer()
            .text_color(if is_overview {
                theme::text()
            } else {
                theme::text_muted()
            })
            .when(is_overview, |el| el.bg(theme::accent_soft()))
            .when(!is_overview, |el| el.hover(|s| s.bg(theme::hover_bg())))
            .on_click(cx.listener(|model, _, window, cx| {
                let w = f32::from(window.viewport_size().width);
                model.zoom_out_pipelines_v4(w, cx);
            }))
            .child("Overview"),
    );

    for pid in &open_tabs {
        let title = model
            .pipelines_v4
            .tile(pid)
            .map(|t| t.title.clone())
            .unwrap_or_else(|| pid.clone());
        let selected = model.pipelines_v4.selected_pipeline_id() == Some(pid.as_str());
        let open_pid = pid.clone();
        let close_pid = pid.clone();
        let tab_sel = format!("pipelines-open-tab:{pid}");
        let close_sel = format!("pipelines-close-tab:{pid}");
        pipeline_tab_row = pipeline_tab_row.child(
            div()
                .id(SharedString::from(tab_sel.clone()))
                .debug_selector(move || tab_sel.clone())
                .px_2()
                .py(px(3.0))
                .rounded_md()
                .flex()
                .items_center()
                .gap_1()
                .text_xs()
                .cursor_pointer()
                .text_color(if selected {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .when(selected, |el| el.bg(theme::surface_hover()))
                .when(!selected, |el| el.hover(|s| s.bg(theme::hover_bg())))
                .on_click(cx.listener(move |model, _, window, cx| {
                    let w = f32::from(window.viewport_size().width);
                    model.open_pipeline_in_v4(open_pid.clone(), None, w, cx);
                }))
                .child(div().max_w(px(120.0)).truncate().child(title))
                .child(
                    div()
                        .id(SharedString::from(close_sel.clone()))
                        .debug_selector(move || close_sel.clone())
                        .px(px(2.0))
                        .rounded_sm()
                        .text_color(theme::text_subtle())
                        .hover(|s| s.text_color(theme::text()).bg(theme::surface_raised()))
                        .on_click(cx.listener(move |model, _, _, cx| {
                            cx.stop_propagation();
                            model.close_pipeline_tab_v4(&close_pid, cx);
                        }))
                        .child("×"),
                ),
        );
    }

    // Execution tabs (`#43`, `#42`, `#41`, `R4`/`R5`) for the zoomed-in pipeline.
    let exec_tabs: Vec<(String, String, String, TileUrgency, bool)> =
        if let PipelinesZoom::InsidePipeline {
            pipeline_id,
            execution_id,
        } = &zoom
        {
            model
                .pipelines_v4
                .tile(pipeline_id)
                .map(|tile| {
                    tile.executions
                        .iter()
                        .map(|ex| {
                            (
                                pipeline_id.clone(),
                                ex.execution_id.clone(),
                                ex.label.clone(),
                                ex.urgency,
                                execution_id.as_deref() == Some(ex.execution_id.as_str()),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };

    let body = match active_tab {
        PipelinesTab::Terminals => terminals_tab::terminals_tab_panel(model, cx),
        PipelinesTab::Resources => resources_tab::resources_tab_panel(model, cx),
        PipelinesTab::Canvas => match &zoom {
            PipelinesZoom::Overview => overview_grid(model, cx),
            PipelinesZoom::InsidePipeline { pipeline_id, .. } => {
                inside_pipeline_canvas(model, pipeline_id, now, cx)
            }
            PipelinesZoom::InsideDrawing { drawing_id } => {
                inside_drawing_canvas(model, drawing_id, cx)
            }
        },
    };

    div()
        .id("agents-panel")
        .debug_selector(|| "agents-panel".into())
        .relative()
        .overflow_hidden()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme::canvas())
        .child(
            div()
                .id("agents-header")
                .debug_selector(|| "agents-header".into())
                .px_4()
                .py_2()
                .flex_shrink_0()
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
                        .child(tab_button(PipelinesTab::Canvas, None, cx))
                        .child(tab_button(PipelinesTab::Terminals, Some(term_count), cx))
                        .child(tab_button(PipelinesTab::Resources, None, cx))
                        .when(active_tab == PipelinesTab::Canvas, |bar| {
                            bar.child(div().w(px(1.0)).h(px(16.0)).bg(theme::border()))
                                .child(pipeline_tab_row)
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(!exec_tabs.is_empty(), |right| {
                            right.child(
                                div().flex().items_center().gap_1().children(
                                    exec_tabs.into_iter().map(
                                        |(pid, eid, label, urg, selected)| {
                                            let sel = format!("pipelines-exec-tab:{eid}");
                                            div()
                                                .id(SharedString::from(sel.clone()))
                                                .debug_selector(move || sel.clone())
                                                .px_2()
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
                                                .flex()
                                                .items_center()
                                                .gap_1()
                                                .text_xs()
                                                .font_family(theme::FONT_MONO)
                                                .text_color(theme::text())
                                                .cursor_pointer()
                                                .on_click(cx.listener(
                                                    move |model, _, window, cx| {
                                                        let w =
                                                            f32::from(window.viewport_size().width);
                                                        model.open_pipeline_in_v4(
                                                            pid.clone(),
                                                            Some(eid.clone()),
                                                            w,
                                                            cx,
                                                        );
                                                    },
                                                ))
                                                .child(status_dot(urgency_color(urg)))
                                                .child(label)
                                        },
                                    ),
                                ),
                            )
                        })
                        .when_some(inspected_branch.clone(), |right, branch| {
                            right.child(
                                div()
                                    .id("pipelines-readonly-branch-tag")
                                    .debug_selector(|| "pipelines-readonly-branch-tag".into())
                                    .px_2()
                                    .py(px(3.0))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(theme::needs())
                                    .bg(theme::surface_raised())
                                    .text_xs()
                                    .text_color(theme::needs())
                                    .child(format!("Read-only · {branch}")),
                            )
                        })
                        .when(active_tab == PipelinesTab::Canvas, |right| {
                            let inside_pid = model
                                .pipelines_v4
                                .selected_pipeline_id()
                                .map(str::to_string);
                            right
                                .when_some(inside_pid, |r, pid| {
                                    r.child(btn(
                                        "pipelines-add-agent",
                                        "+ Agent",
                                        ButtonVariant::Secondary,
                                        inspected_branch.is_none(),
                                        cx,
                                        move |model, cx| model.add_agent_to_v4_pipeline(&pid, cx),
                                    ))
                                    .child(btn(
                                        "pipelines-jump-pulsations",
                                        "Pulsations",
                                        ButtonVariant::Ghost,
                                        true,
                                        cx,
                                        |model, cx| model.select_view(AppView::Pulsations, cx),
                                    ))
                                    .child(btn(
                                        "pipelines-jump-forge",
                                        "Forge",
                                        ButtonVariant::Ghost,
                                        true,
                                        cx,
                                        |model, cx| model.select_view(AppView::Forge, cx),
                                    ))
                                })
                                .child(btn(
                                    "agents-new-pipeline",
                                    "+ Pipeline",
                                    ButtonVariant::Secondary,
                                    inspected_branch.is_none(),
                                    cx,
                                    |model, cx| model.create_new_v4_pipeline(cx),
                                ))
                                .child(btn(
                                    "agents-fit",
                                    "Fit",
                                    ButtonVariant::Ghost,
                                    true,
                                    cx,
                                    |model, cx| model.fit_pipelines_v4(1000.0, cx),
                                ))
                                .child(btn(
                                    "agents-refresh",
                                    "Refresh",
                                    ButtonVariant::Ghost,
                                    true,
                                    cx,
                                    |model, cx| model.refresh_pipelines_v4(cx),
                                ))
                        }),
                ),
        )
        .when_some(banner_notice, |panel, (msg, is_error)| {
            panel.child(
                div()
                    .id("pipelines-v4-banner")
                    .debug_selector(|| "pipelines-v4-banner".into())
                    .px_4()
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(if is_error {
                        theme::danger()
                    } else {
                        theme::border()
                    })
                    .bg(theme::surface_raised())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .text_xs()
                    .text_color(if is_error {
                        theme::danger()
                    } else {
                        theme::text_muted()
                    })
                    .child(msg)
                    .child(
                        div()
                            .id("pipelines-v4-banner-dismiss")
                            .cursor_pointer()
                            .text_color(theme::text_subtle())
                            .on_click(cx.listener(|model, _, _, cx| {
                                model.pipelines_v4.banner_notice = None;
                                cx.notify();
                            }))
                            .child("×"),
                    ),
            )
        })
        .child(
            div()
                .id("agents-content")
                .debug_selector(|| "agents-content".into())
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(body),
        )
        .into_any_element()
}

/// Overview 3-column grid (`N171`, `N184`, `N303`, `R2`, `R3`, `N172`).
fn overview_grid(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let cols = 3usize;
    let layout = model.pipelines_v4.layout.clone();
    let tiles = model.pipelines_v4.tiles.clone();
    let arrows = model.pipelines_v4.inter_arrows.clone();
    let zoom = model.pipelines_v4.camera_zoom.clamp(0.45, 1.8);
    let pan = model.pipelines_v4.camera_pan;
    let zoom_pct = (zoom * 100.0).round() as i32;
    let readonly = model.inspected_branch.is_some();
    let dragging_tile = model.pipelines_v4.dragging_tile.clone();
    let app_weak = cx.entity().downgrade();

    let tile_w = TILE_WIDTH * zoom;
    let tile_h = TILE_HEIGHT * zoom;
    let gap_x = TILE_GAP_X * zoom;
    let gap_y = TILE_GAP_Y * zoom;

    let mut tile_centers: HashMap<String, [f32; 2]> = HashMap::new();
    let mut max_row = 0usize;
    let mut positioned: Vec<(PipelineTileEntry, usize, usize)> = Vec::with_capacity(tiles.len());

    for (idx, tile) in tiles.into_iter().enumerate() {
        let (col, row) = layout.cell_of(&tile.id, idx, cols);
        max_row = max_row.max(row);
        let x = 16.0 + pan[0] + col as f32 * (tile_w + gap_x);
        let y = 16.0 + pan[1] + row as f32 * (tile_h + gap_y);
        tile_centers.insert(tile.id.clone(), [x + tile_w * 0.5, y + tile_h * 0.5]);
        positioned.push((tile, col, row));
    }

    let stage_w = 16.0 * 2.0 + cols as f32 * tile_w + (cols - 1) as f32 * gap_x;
    let stage_h = 16.0 * 2.0 + (max_row + 1) as f32 * tile_h + max_row as f32 * gap_y;

    let mut stage = div()
        .id("agents-canvas")
        .debug_selector(|| "agents-canvas".into())
        .relative()
        .w(px(stage_w.max(640.0)))
        .h(px(stage_h.max(360.0)));

    // Positioned tile cards (`R2`, `R3`, `N184`, `N303`) with drag-snap-swap (`H8`).
    for (tile, col, row) in positioned {
        let x = 16.0 + pan[0] + col as f32 * (tile_w + gap_x);
        let y = 16.0 + pan[1] + row as f32 * (tile_h + gap_y);
        let tile_id = tile.id.clone();
        let open_id = tile_id.clone();
        let drag_id = tile_id.clone();
        let swap_id = tile_id.clone();
        let next_col = (col + 1) % cols;
        let next_row = if next_col == 0 {
            (row + 1) % (max_row + 1).max(1)
        } else {
            row
        };
        let card_sel = format!("pipeline-tile:{tile_id}");
        let swap_sel = format!("pipeline-tile-swap:{tile_id}");
        let is_drawing = tile.kind == GridTileKind::ArchitectureDrawing;
        let urgency_col = urgency_color(tile.urgency);
        let pill = kind_pill_label(tile.kind, tile.is_default_copy);
        let is_this_tile_dragging = dragging_tile
            .as_ref()
            .is_some_and(|(id, _, _)| id == &tile_id);
        let border_col = if is_this_tile_dragging {
            theme::accent()
        } else if readonly && tile.changed_on_branch {
            theme::needs()
        } else if is_drawing {
            theme::border_strong()
        } else {
            theme::border()
        };
        let tile_weak = app_weak.clone();

        stage = stage.child(
            div()
                .id(SharedString::from(card_sel.clone()))
                .debug_selector(move || card_sel.clone())
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(tile_w))
                .h(px(tile_h))
                .rounded_lg()
                .border_1()
                .border_color(border_col)
                .when(is_drawing, |el| el.border_dashed())
                .bg(theme::surface())
                .hover(|s| s.border_color(theme::accent()).bg(theme::surface_raised()))
                .cursor_pointer()
                .flex()
                .flex_col()
                .overflow_hidden()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |model, ev: &gpui::MouseDownEvent, _, cx| {
                        model.pipelines_v4.dragging_tile = Some((
                            drag_id.clone(),
                            [f32::from(ev.position.x), f32::from(ev.position.y)],
                            false,
                        ));
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |model, _, window, cx| {
                    let was_dragged = model
                        .pipelines_v4
                        .dragging_tile
                        .take()
                        .is_some_and(|(_, _, moved)| moved);
                    if was_dragged {
                        return;
                    }
                    let w = f32::from(window.viewport_size().width);
                    model.open_pipeline_in_v4(open_id.clone(), None, w, cx);
                }))
                .when(is_this_tile_dragging, |card| {
                    let tid = tile_id.clone();
                    let start_mouse = dragging_tile
                        .as_ref()
                        .map(|(_, m, _)| *m)
                        .unwrap_or([0.0, 0.0]);
                    let cell_step_x = tile_w + gap_x;
                    let cell_step_y = tile_h + gap_y;
                    card.child(
                        canvas(
                            |_, _, _| (),
                            move |_, _, window, _| {
                                let w_move = tile_weak.clone();
                                window.on_mouse_event(
                                    move |ev: &MouseMoveEvent, phase, _, cx| {
                                        if !phase.capture()
                                            || ev.pressed_button != Some(MouseButton::Left)
                                        {
                                            return;
                                        }
                                        let dx = f32::from(ev.position.x) - start_mouse[0];
                                        let dy = f32::from(ev.position.y) - start_mouse[1];
                                        if dx.abs() > 8.0 || dy.abs() > 8.0 {
                                            let _ = w_move.update(cx, |m, _| {
                                                if let Some((_, _, ref mut moved)) =
                                                    m.pipelines_v4.dragging_tile
                                                {
                                                    *moved = true;
                                                }
                                            });
                                        }
                                    },
                                );
                                let w_up = tile_weak.clone();
                                let tid_up = tid.clone();
                                window.on_mouse_event(
                                    move |ev: &MouseUpEvent, phase, _, cx| {
                                        if !phase.capture() || ev.button != MouseButton::Left {
                                            return;
                                        }
                                        let dx = f32::from(ev.position.x) - start_mouse[0];
                                        let dy = f32::from(ev.position.y) - start_mouse[1];
                                        let _ = w_up.update(cx, |m, cx| {
                                            let moved = m
                                                .pipelines_v4
                                                .dragging_tile
                                                .as_ref()
                                                .is_some_and(|(_, _, mv)| *mv);
                                            if moved {
                                                let dc = (dx / cell_step_x.max(1.0)).round() as isize;
                                                let dr = (dy / cell_step_y.max(1.0)).round() as isize;
                                                let target_col = (col as isize + dc)
                                                    .clamp(0, (cols - 1) as isize)
                                                    as usize;
                                                let target_row = (row as isize + dr)
                                                    .clamp(0, (max_row + 1) as isize)
                                                    as usize;
                                                if (target_col, target_row) != (col, row) {
                                                    m.swap_pipelines_tile_cell(
                                                        &tid_up,
                                                        target_col,
                                                        target_row,
                                                        cx,
                                                    );
                                                }
                                                m.pipelines_v4.dragging_tile = None;
                                                cx.notify();
                                            }
                                        });
                                    },
                                );
                            },
                        )
                        .absolute()
                        .size_0(),
                    )
                })
                .child(
                    // Header ONLY carries status (`R2`): zero execution status inside thumbnail.
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(theme::border())
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(status_dot(urgency_col))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::text())
                                        .truncate()
                                        .child(tile.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded_sm()
                                        .bg(theme::surface_raised())
                                        .text_size(px(10.0))
                                        .font_family(theme::FONT_MONO)
                                        .text_color(theme::text_subtle())
                                        .child(pill),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(swap_sel.clone()))
                                        .debug_selector(move || swap_sel.clone())
                                        .px(px(4.0))
                                        .py(px(1.0))
                                        .rounded_sm()
                                        .text_size(px(10.0))
                                        .text_color(theme::text_subtle())
                                        .hover(|s| s.bg(theme::hover_bg()).text_color(theme::text()))
                                        .tooltip(crate::widgets::text_tooltip(
                                            "Swap cell position in your personal grid layout (local only)",
                                        ))
                                        .on_click(cx.listener(move |model, _, _, cx| {
                                            cx.stop_propagation();
                                            model.swap_pipelines_tile_cell(
                                                &swap_id, next_col, next_row, cx,
                                            );
                                        }))
                                        .child("⇄"),
                                ),
                        ),
                )
                .child(
                    // Pure icon thumbnail (`N303`, `R146`, `R2`).
                    div()
                        .flex_1()
                        .min_h_0()
                        .px_2()
                        .py_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(thumb::pipeline_thumbnail(&tile, &layout)),
                )
                .child(
                    div()
                        .px_3()
                        .py(px(5.0))
                        .border_t_1()
                        .border_color(theme::border())
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.0))
                        .child(
                            div()
                                .text_color(urgency_col)
                                .truncate()
                                .child(tile.header_badge.clone()),
                        )
                        .when(readonly && tile.changed_on_branch, |footer| {
                            footer.child(
                                div()
                                    .font_family(theme::FONT_MONO)
                                    .text_color(theme::needs())
                                    .child("changed on branch"),
                            )
                        }),
                ),
        );
    }

    // Inter-pipeline overlay arrows (`N172`, `M4.3`) painted ABOVE tiles & trimmed to card borders.
    stage = stage.child(thumb::inter_pipeline_arrows_overlay(
        arrows.clone(),
        tile_centers.clone(),
    ));

    // Inter-pipeline handoff pill labels (`N172`) rendered above tiles & arrows so labels never clip.
    for (idx, arrow) in arrows.iter().enumerate() {
        if let (Some(&a), Some(&b)) = (
            tile_centers.get(&arrow.from_pipeline_id),
            tile_centers.get(&arrow.to_pipeline_id),
        ) {
            let mx = (a[0] + b[0]) * 0.5 - 44.0;
            let my = (a[1] + b[1]) * 0.5 - 10.0;
            let pill_id = format!("inter-arrow-pill:{idx}");
            stage = stage.child(
                div()
                    .id(SharedString::from(pill_id.clone()))
                    .debug_selector(move || pill_id.clone())
                    .absolute()
                    .left(px(mx.max(4.0)))
                    .top(px(my.max(4.0)))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded_full()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::surface_raised())
                    .text_size(px(10.0))
                    .font_family(theme::FONT_MONO)
                    .text_color(theme::accent())
                    .child(arrow.label.clone()),
            );
        }
    }

    div()
        .id("pipelines-v4-overview")
        .debug_selector(|| "pipelines-v4-overview".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .id("pipelines-v4-overview-scroll")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .child(stage),
        )
        .child(overview_legend_bar(zoom_pct, cx))
        .into_any_element()
}

fn overview_legend_bar(zoom_pct: i32, cx: &mut Context<AppModel>) -> AnyElement {
    let dot_legend = |label: &'static str, color: gpui::Rgba| {
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(div().size(px(7.0)).rounded_full().bg(color))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(theme::text_subtle())
                    .child(label),
            )
    };

    div()
        .id("pipelines-v4-legend")
        .debug_selector(|| "pipelines-v4-legend".into())
        .px_4()
        .py(px(6.0))
        .flex_shrink_0()
        .border_t_1()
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
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(dot_legend("Agent (circle)", theme::text_muted()))
                .child(dot_legend("Checkpoint (diamond)", theme::accent()))
                .child(dot_legend("App action (square)", theme::text_subtle()))
                .child(dot_legend("Consultation (purple)", theme::purple()))
                .child(dot_legend("Cross-project", theme::warning()))
                .child(dot_legend("Branch-only", theme::needs()))
                .child(info_tip(
                    "pipelines-overview-tip",
                    "Click any tile to zoom into its editable graph. Positions are stored locally per developer — never in repository YAML.",
                )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(btn(
                    "pipelines-zoom-out-btn",
                    "-",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, cx| {
                        model.pipelines_v4.camera_zoom =
                            (model.pipelines_v4.camera_zoom - 0.15).clamp(0.4, 2.0);
                        cx.notify();
                    },
                ))
                .child(
                    div()
                        .font_family(theme::FONT_MONO)
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(format!("{zoom_pct}%")),
                )
                .child(btn(
                    "pipelines-zoom-in-btn",
                    "+",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, cx| {
                        model.pipelines_v4.camera_zoom =
                            (model.pipelines_v4.camera_zoom + 0.15).clamp(0.4, 2.0);
                        cx.notify();
                    },
                )),
        )
        .into_any_element()
}

/// Level 2 zoomed-in free Excalidraw-like canvas for a pipeline (`N160`, `N161`, `N175`, `F28-Q56`, `F28-Q58`).
fn inside_pipeline_canvas(
    model: &AppModel,
    pipeline_id: &str,
    now: Instant,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(tile) = model.pipelines_v4.tile(pipeline_id).cloned() else {
        return div()
            .p_6()
            .text_sm()
            .text_color(theme::text_muted())
            .child("Pipeline not found.")
            .into_any_element();
    };
    let Some(file) = tile.file.clone() else {
        return div()
            .p_6()
            .text_sm()
            .text_color(theme::danger())
            .child(
                "This pipeline YAML failed strict validation; fix the syntax errors listed above.",
            )
            .into_any_element();
    };

    let layout = model.pipelines_v4.layout.clone();
    let parallel_kinds = compute_parallel_kinds(&file);
    let overlaps = detect_write_scope_overlaps(&file);
    let overlap_ids: std::collections::HashSet<String> = overlaps
        .iter()
        .flat_map(|o| [o.left_agent_id.clone(), o.right_agent_id.clone()])
        .collect();
    let selected_agent = model
        .pipelines_v4
        .selected_node
        .as_ref()
        .filter(|(p, _)| p == pipeline_id)
        .map(|(_, a)| a.clone());
    let hovered_agent = model
        .pipelines_v4
        .hovered_node
        .as_ref()
        .filter(|(p, _)| p == pipeline_id)
        .map(|(_, a)| a.clone());
    let zoom = model.pipelines_v4.camera_zoom.clamp(0.5, 1.8);
    let pan = model.pipelines_v4.camera_pan;
    let node_w = NODE_WIDTH * zoom;
    let node_h = NODE_HEIGHT * zoom;
    let elapsed_secs = now
        .saturating_duration_since(model.pipelines_v4.anim_clock_start)
        .as_secs_f32();
    let handoff_secs = now
        .saturating_duration_since(model.pipelines_v4.handoff_started_at)
        .as_secs_f32();
    let reduced = motion::reduced_motion();
    let pulse_alpha = if reduced {
        1.0
    } else {
        0.55 + 0.45 * (elapsed_secs * std::f32::consts::TAU / 1.5).sin().abs()
    };
    let handoff_active_t =
        (!reduced && handoff_secs <= 0.30).then(|| (handoff_secs / 0.30).clamp(0.0, 1.0));

    // Build node positions map for edge painting (applies camera_pan + camera_zoom for flight `N175`).
    let mut node_pos_map: HashMap<String, [f32; 2]> = HashMap::new();
    let mut max_x = 960.0f32;
    let mut max_y = 480.0f32;
    for (idx, agent) in file.agents.iter().enumerate() {
        let p = layout.node_pos(pipeline_id, agent.id.as_str(), idx);
        let scaled = [
            (p[0] * zoom + pan[0]).max(8.0),
            (p[1] * zoom + pan[1]).max(8.0),
        ];
        max_x = max_x.max(scaled[0] + node_w + 80.0);
        max_y = max_y.max(scaled[1] + node_h + 80.0);
        node_pos_map.insert(agent.id.as_str().to_string(), scaled);
    }
    let base_idx = file.agents.len();
    for (j, action) in file.actions.iter().enumerate() {
        let p = layout.node_pos(pipeline_id, action.id.as_str(), base_idx + j);
        let scaled = [
            (p[0] * zoom + pan[0]).max(8.0),
            (p[1] * zoom + pan[1]).max(8.0),
        ];
        max_x = max_x.max(scaled[0] + 180.0);
        max_y = max_y.max(scaled[1] + 120.0);
        node_pos_map.insert(action.id.as_str().to_string(), scaled);
    }

    // Cross-project downstream propagation (`N75`, `M6.1`): any node receiving from a cross-project node inherits warning color.
    let mut cross_project_nodes: std::collections::HashSet<String> = tile
        .node_runtime
        .iter()
        .filter(|(_, rt)| rt.cross_project_source.is_some())
        .map(|(id, _)| id.clone())
        .collect();
    let mut cp_stack: Vec<String> = cross_project_nodes.iter().cloned().collect();
    while let Some(curr) = cp_stack.pop() {
        for link in &file.links {
            if link.kind == LinkKind::Forward
                && link.from.as_str() == curr
                && cross_project_nodes.insert(link.to.as_str().to_string())
            {
                cp_stack.push(link.to.as_str().to_string());
            }
        }
    }

    // Prepare edge geometry data for the native GPUI canvas layer.
    let edge_links = file.links.clone();
    let consult_pairs: Vec<(String, String)> = file
        .agents
        .iter()
        .flat_map(|a| {
            let from = a.id.as_str().to_string();
            a.permissions
                .consult_agents
                .iter()
                .map(move |t| (from.clone(), t.as_str().to_string()))
        })
        .collect();
    let active_handoffs: Vec<(String, String)> = tile
        .node_runtime
        .iter()
        .filter_map(|(from, rt)| {
            rt.active_handoff_to
                .as_ref()
                .map(|to| (from.clone(), to.clone()))
        })
        .collect();
    let overlap_pairs: Vec<(String, String)> = overlaps
        .iter()
        .filter(|o| !o.left_agent_id.is_empty() && !o.right_agent_id.is_empty())
        .map(|o| (o.left_agent_id.clone(), o.right_agent_id.clone()))
        .collect();
    let edge_pos_map = node_pos_map.clone();
    let edge_cross_proj = cross_project_nodes.clone();
    let edge_color = theme::edge();
    let warning = theme::warning();
    let purple = theme::purple();
    let accent = theme::accent();
    let danger = theme::danger();
    let dot_bg = theme::border();

    let edge_canvas = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let bw = f32::from(bounds.size.width);
            let bh = f32::from(bounds.size.height);

            // Subtle Excalidraw-style dot grid (`N160`).
            let step = 28.0f32;
            let mut gx = step;
            while gx < bw {
                let mut gy = step;
                while gy < bh {
                    window.paint_quad(fill(
                        Bounds::new(point(px(ox + gx), px(oy + gy)), size(px(1.5), px(1.5))),
                        dot_bg,
                    ));
                    gy += step;
                }
                gx += step;
            }

            let center_right = |p: [f32; 2]| [ox + p[0] + node_w, oy + p[1] + node_h * 0.5];
            let center_left = |p: [f32; 2]| [ox + p[0], oy + p[1] + node_h * 0.5];
            let center_mid = |p: [f32; 2]| [ox + p[0] + node_w * 0.5, oy + p[1] + node_h * 0.5];

            // Forward & ReviewerReturn links (`R146`).
            for link in &edge_links {
                let (Some(&a), Some(&b)) = (
                    edge_pos_map.get(link.from.as_str()),
                    edge_pos_map.get(link.to.as_str()),
                ) else {
                    continue;
                };
                match link.kind {
                    LinkKind::Forward => {
                        let p0 = center_right(a);
                        let p1 = center_left(b);
                        let ctrl = [(p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5];
                        let col = if edge_cross_proj.contains(link.from.as_str())
                            || edge_cross_proj.contains(link.to.as_str())
                        {
                            warning
                        } else {
                            edge_color
                        };
                        thumb::stroke_quad_bezier(window, p0, ctrl, p1, px(1.7), col);
                        let dx = p1[0] - p0[0];
                        let dy = p1[1] - p0[1];
                        let len = (dx * dx + dy * dy).sqrt().max(1.0);
                        thumb::paint_open_chevron(window, p1, [dx / len, dy / len], 6.0, col);

                        // One-shot `~300 ms` animated handoff dot along active link (`N162`, `L2`).
                        if let Some(t) = handoff_active_t
                            && active_handoffs
                                .iter()
                                .any(|(f, to)| f == link.from.as_str() && to == link.to.as_str())
                        {
                            let dot = thumb::quad_bezier_point(p0, ctrl, p1, t);
                            window.paint_quad(
                                fill(
                                    Bounds::new(
                                        point(px(dot[0] - 4.0), px(dot[1] - 4.0)),
                                        size(px(8.0), px(8.0)),
                                    ),
                                    accent,
                                )
                                .corner_radii(px(4.0)),
                            );
                        }
                    }
                    LinkKind::ReviewerReturnsToAuthor => {
                        let p0 = [ox + a[0] + node_w * 0.5, oy + a[1] + node_h];
                        let p1 = [ox + b[0] + node_w * 0.5, oy + b[1] + node_h];
                        let ctrl = [(p0[0] + p1[0]) * 0.5, p0[1].max(p1[1]) + 54.0];
                        thumb::stroke_quad_bezier(window, p0, ctrl, p1, px(1.6), edge_color);
                        let tan = thumb::quad_bezier_tangent(p0, ctrl, p1, 0.95);
                        thumb::paint_open_chevron(window, p1, tan, 6.0, edge_color);
                    }
                }
            }

            // Purple dashed consultation arcs (`R146`).
            for (from, to) in &consult_pairs {
                if let (Some(&a), Some(&b)) = (edge_pos_map.get(from), edge_pos_map.get(to)) {
                    let p0 = center_mid(a);
                    let p1 = center_mid(b);
                    let ctrl = [(p0[0] + p1[0]) * 0.5 + 36.0, (p0[1] + p1[1]) * 0.5];
                    thumb::stroke_dashed_quad_bezier(
                        window,
                        p0,
                        ctrl,
                        p1,
                        px(1.5),
                        purple,
                        6.0,
                        4.0,
                    );
                }
            }

            // Red write-scope overlap lines (`4B` §4.3).
            for (left, right) in &overlap_pairs {
                if let (Some(&a), Some(&b)) = (edge_pos_map.get(left), edge_pos_map.get(right)) {
                    let p0 = center_mid(a);
                    let p1 = center_mid(b);
                    thumb::stroke_line(
                        window,
                        point(px(p0[0]), px(p0[1])),
                        point(px(p1[0]), px(p1[1])),
                        px(2.0),
                        danger,
                    );
                }
            }
        },
    )
    .absolute()
    .inset_0();

    let mut stage = div()
        .id("agents-canvas")
        .debug_selector(|| "agents-canvas".into())
        .relative()
        .w(px(max_x))
        .h(px(max_y))
        .child(edge_canvas);

    // 3-level Agent Blocks (`N161`).
    let app_weak = cx.entity().downgrade();
    let dragging_node = model.pipelines_v4.dragging_node.clone();
    for (agent_idx, agent) in file.agents.iter().enumerate() {
        let aid = agent.id.as_str().to_string();
        let unscaled_pos = layout.node_pos(pipeline_id, &aid, agent_idx);
        let pos = node_pos_map.get(&aid).copied().unwrap_or([40.0, 60.0]);
        let rt = tile.node_runtime.get(&aid);
        let display = agent.display_name.clone().unwrap_or_else(|| aid.clone());
        let prior_name = rt.and_then(|r| r.prior_name.clone());
        let status_label = rt
            .map(|r| r.status_label.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "ready".into());
        let urgency = rt.and_then(|r| r.urgency).unwrap_or(TileUrgency::Idle);
        let summary = rt
            .map(|r| r.summary.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Click to open Instructions & context.".into());
        let sky_count = rt.map(|r| r.sky_searches.len()).unwrap_or(0);
        let write_scope_preview = if agent.permissions.write_files.folders.is_empty() {
            "Read-only".to_string()
        } else {
            format!(
                "Writes: {}",
                agent.permissions.write_files.folders.join(", ")
            )
        };
        let has_g = rt.is_some_and(|r| !r.guaranteed_rules.is_empty())
            || !agent.permissions.write_files.folders.is_empty()
            || agent.checkpoint.is_some();
        let has_p = rt.is_some_and(|r| !r.prompt_requests.is_empty())
            || !agent.instructions.trim().is_empty();
        let cross_proj = rt.and_then(|r| r.cross_project_source.clone());
        let branch_only = rt.is_some_and(|r| r.branch_exclusive);
        let loop_chip = rt
            .and_then(|r| loop_round_chip(r.loop_round, r.loop_max))
            .or_else(|| {
                agent
                    .loop_config
                    .as_ref()
                    .filter(|l| l.enabled)
                    .map(|l| format!("loop ≤{}", l.max_auto_rounds))
            });
        let par_kind = parallel_kinds
            .get(&aid)
            .copied()
            .unwrap_or(ParallelKind::Sequential);
        let is_selected = selected_agent.as_deref() == Some(aid.as_str());
        let is_hovered = hovered_agent.as_deref() == Some(aid.as_str());
        let is_overlap = overlap_ids.contains(&aid);
        let is_pulsing = matches!(urgency, TileUrgency::Running | TileUrgency::NeedsYou);
        let model_badge = match (&agent.agent.backend, &agent.agent.model) {
            (Some(b), Some(m)) => format!("{b} · {m}"),
            (Some(b), None) => b.clone(),
            _ => "default".into(),
        };

        let base_border = if is_overlap {
            theme::danger()
        } else if is_selected {
            theme::accent()
        } else if branch_only {
            theme::needs()
        } else if is_pulsing {
            theme::mix(urgency_color(urgency), theme::border(), pulse_alpha)
        } else {
            theme::border()
        };

        let node_sel = format!("pipeline-node:{pipeline_id}:{aid}");
        let pid_click = pipeline_id.to_string();
        let aid_click = aid.clone();
        let pid_hover = pipeline_id.to_string();
        let aid_hover = aid.clone();
        let pid_drag = pipeline_id.to_string();
        let aid_drag = aid.clone();
        let is_this_dragging = dragging_node
            .as_ref()
            .is_some_and(|(p, a, _, _, _)| p == pipeline_id && a == &aid);
        let drag_weak = app_weak.clone();

        stage = stage.child(
            div()
                .id(SharedString::from(node_sel.clone()))
                .debug_selector(move || node_sel.clone())
                .absolute()
                .left(px(pos[0]))
                .top(px(pos[1]))
                .w(px(node_w))
                .min_h(px(node_h))
                .rounded_lg()
                .border_1()
                .border_color(base_border)
                .bg(if is_selected {
                    theme::surface_raised()
                } else {
                    theme::surface()
                })
                .cursor_pointer()
                .p(px(9.0))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .on_hover(cx.listener(move |model, entered: &bool, _, cx| {
                    if *entered {
                        model.pipelines_v4.hovered_node =
                            Some((pid_hover.clone(), aid_hover.clone()));
                    } else if model
                        .pipelines_v4
                        .hovered_node
                        .as_ref()
                        .is_some_and(|(p, a)| p == &pid_hover && a == &aid_hover)
                    {
                        model.pipelines_v4.hovered_node = None;
                    }
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |model, ev: &gpui::MouseDownEvent, _, cx| {
                        model.pipelines_v4.dragging_node = Some((
                            pid_drag.clone(),
                            aid_drag.clone(),
                            [f32::from(ev.position.x), f32::from(ev.position.y)],
                            unscaled_pos,
                            false,
                        ));
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |model, _, window, cx| {
                    let was_dragged = model
                        .pipelines_v4
                        .dragging_node
                        .take()
                        .is_some_and(|(_, _, _, _, moved)| moved);
                    if was_dragged {
                        return;
                    }
                    model.open_v4_agent_inspector(
                        pid_click.clone(),
                        aid_click.clone(),
                        Some(window),
                        cx,
                    );
                }))
                .when(is_this_dragging, |card| {
                    let pid_m = pipeline_id.to_string();
                    let aid_m = aid.clone();
                    let (start_mouse, orig) = dragging_node
                        .as_ref()
                        .map(|(_, _, m, o, _)| (*m, *o))
                        .unwrap_or(([0.0, 0.0], unscaled_pos));
                    card.child(
                        canvas(
                            |_, _, _| (),
                            move |_, _, window, _| {
                                let w_move = drag_weak.clone();
                                let pm = pid_m.clone();
                                let am = aid_m.clone();
                                window.on_mouse_event(
                                    move |ev: &MouseMoveEvent, phase, window, cx| {
                                        if !phase.capture() {
                                            return;
                                        }
                                        if ev.pressed_button == Some(MouseButton::Left) {
                                            let dx = f32::from(ev.position.x) - start_mouse[0];
                                            let dy = f32::from(ev.position.y) - start_mouse[1];
                                            if dx.abs() > 4.0 || dy.abs() > 4.0 {
                                                let _ = w_move.update(cx, |m, cx| {
                                                    if let Some((_, _, _, _, ref mut moved)) =
                                                        m.pipelines_v4.dragging_node
                                                    {
                                                        *moved = true;
                                                    }
                                                    m.pipelines_v4.layout.set_node_pos(
                                                        &pm,
                                                        &am,
                                                        [
                                                            (orig[0] + dx / zoom).max(16.0),
                                                            (orig[1] + dy / zoom).max(24.0),
                                                        ],
                                                    );
                                                    cx.notify();
                                                });
                                                window.refresh();
                                            }
                                        }
                                    },
                                );
                                let w_up = drag_weak.clone();
                                let pm_up = pid_m.clone();
                                let am_up = aid_m.clone();
                                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                                    if phase.capture() && ev.button == MouseButton::Left {
                                        let dx = f32::from(ev.position.x) - start_mouse[0];
                                        let dy = f32::from(ev.position.y) - start_mouse[1];
                                        let _ = w_up.update(cx, |m, cx| {
                                            let moved = m
                                                .pipelines_v4
                                                .dragging_node
                                                .as_ref()
                                                .is_some_and(|(_, _, _, _, mv)| *mv);
                                            if moved {
                                                m.move_pipeline_node_v4(
                                                    &pm_up,
                                                    &am_up,
                                                    [
                                                        (orig[0] + dx / zoom).max(16.0),
                                                        (orig[1] + dy / zoom).max(24.0),
                                                    ],
                                                    cx,
                                                );
                                                m.pipelines_v4.dragging_node = None;
                                            }
                                        });
                                    }
                                });
                            },
                        )
                        .absolute()
                        .size_0(),
                    )
                })
                // Header row: status dot + name + checkpoint/parallel badges.
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(status_dot(urgency_color(urgency)))
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::text())
                                        .truncate()
                                        .child(display),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .when(agent.checkpoint.is_some(), |r| {
                                    r.child(icon(Icon::Diamond, px(11.0), theme::accent()))
                                })
                                .when(par_kind == ParallelKind::WillRunInParallel, |r| {
                                    let tip_id = SharedString::from(format!("node-par-will:{aid}"));
                                    r.child(
                                        div()
                                            .id(tip_id)
                                            .tooltip(crate::widgets::text_tooltip(
                                                par_kind.tooltip(),
                                            ))
                                            .child(icon(Icon::Parallel, px(11.0), theme::accent())),
                                    )
                                })
                                .when(par_kind == ParallelKind::MayRunInParallel, |r| {
                                    let tip_id = SharedString::from(format!("node-par-may:{aid}"));
                                    r.child(
                                        div()
                                            .id(tip_id)
                                            .tooltip(crate::widgets::text_tooltip(
                                                par_kind.tooltip(),
                                            ))
                                            .child(icon(
                                                Icon::ParallelMaybe,
                                                px(11.0),
                                                theme::text_muted(),
                                            )),
                                    )
                                }),
                        ),
                )
                // Optional prior name (`N138`).
                .when_some(prior_name, |card, prev| {
                    card.child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme::text_subtle())
                            .truncate()
                            .child(format!("formerly {prev}")),
                    )
                })
                // Model + status line.
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_1()
                        .text_size(px(10.0))
                        .child(
                            div()
                                .font_family(theme::FONT_MONO)
                                .text_color(theme::text_subtle())
                                .truncate()
                                .child(model_badge),
                        )
                        .child(
                            div()
                                .text_color(urgency_color(urgency))
                                .truncate()
                                .child(status_label),
                        ),
                )
                // 1-line summary.
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_muted())
                        .truncate()
                        .child(summary),
                )
                // Semantic badge row: G / P (`N53`), Sky (`N5`), Loop (`N220`), Cross-project (`N75`).
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(4.0))
                        .when(has_g, |r| {
                            r.child(micro_badge(
                                &aid,
                                "G",
                                theme::success(),
                                "Host-enforced guarantees",
                            ))
                        })
                        .when(has_p, |r| {
                            r.child(micro_badge(
                                &aid,
                                "P",
                                theme::text_muted(),
                                "Prompt-level instructions",
                            ))
                        })
                        .when(sky_count > 0, |r| {
                            r.child(micro_badge(
                                &aid,
                                format!("Sky {sky_count}"),
                                theme::accent(),
                                "Sky semantic searches used by this agent",
                            ))
                        })
                        .when_some(loop_chip, |r, chip| {
                            r.child(
                                div()
                                    .px(px(4.0))
                                    .py(px(1.0))
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(theme::border())
                                    .bg(theme::surface_raised())
                                    .flex()
                                    .items_center()
                                    .gap(px(2.0))
                                    .font_family(theme::FONT_MONO)
                                    .text_size(px(10.0))
                                    .text_color(theme::text())
                                    .child(icon(Icon::Loop, px(10.0), theme::accent()))
                                    .child(chip),
                            )
                        })
                        .when_some(cross_proj, |r, proj| {
                            r.child(micro_badge(
                                &aid,
                                format!("↗ {proj}"),
                                theme::warning(),
                                "References artifact or search from another project",
                            ))
                        }),
                )
                // Level 2 hover strip (`N161`): write-scope summary + 3 animated quick-jump buttons (`N186`, `N189`, `R83`).
                .when(is_hovered || is_selected, |card| {
                    let logs_id = format!("node-jump-logs:{aid}");
                    let term_id = format!("node-jump-term:{aid}");
                    let obs_id = format!("node-jump-obs:{aid}");
                    card.child(
                        div()
                            .pt(px(4.0))
                            .border_t_1()
                            .border_color(theme::border())
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(theme::FONT_MONO)
                                    .text_size(px(10.0))
                                    .text_color(theme::text_subtle())
                                    .truncate()
                                    .child(write_scope_preview.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        div()
                                            .id(SharedString::from(logs_id.clone()))
                                            .debug_selector(move || logs_id.clone())
                                            .p(px(3.0))
                                            .rounded_sm()
                                            .hover(|s| s.bg(theme::hover_bg()))
                                            .tooltip(crate::widgets::text_tooltip(
                                                "Open agent logs",
                                            ))
                                            .on_click(cx.listener(|model, _, window, cx| {
                                                cx.stop_propagation();
                                                model.dispatch_ui_command(
                                                    UiCommand::Navigate(AppView::Logs),
                                                    "pipeline-node-jump",
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(AnimatedIcon::interactive(
                                                format!("node-icon-logs:{aid}"),
                                                Icon::ScrollText,
                                                px(12.0),
                                                theme::text_muted(),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(term_id.clone()))
                                            .debug_selector(move || term_id.clone())
                                            .p(px(3.0))
                                            .rounded_sm()
                                            .hover(|s| s.bg(theme::hover_bg()))
                                            .tooltip(crate::widgets::text_tooltip(
                                                "Toggle bottom terminal dock",
                                            ))
                                            .on_click(cx.listener(|model, _, window, cx| {
                                                cx.stop_propagation();
                                                model.dispatch_ui_command(
                                                    UiCommand::ToggleAgentDock,
                                                    "pipeline-node-jump",
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(AnimatedIcon::interactive(
                                                format!("node-icon-term:{aid}"),
                                                Icon::Terminal,
                                                px(12.0),
                                                theme::text_muted(),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(obs_id.clone()))
                                            .debug_selector(move || obs_id.clone())
                                            .p(px(3.0))
                                            .rounded_sm()
                                            .hover(|s| s.bg(theme::hover_bg()))
                                            .tooltip(crate::widgets::text_tooltip(
                                                "Open Observatory",
                                            ))
                                            .on_click(cx.listener(|model, _, window, cx| {
                                                cx.stop_propagation();
                                                model.dispatch_ui_command(
                                                    UiCommand::Navigate(AppView::Vault),
                                                    "pipeline-node-jump",
                                                    window,
                                                    cx,
                                                );
                                            }))
                                            .child(AnimatedIcon::interactive(
                                                format!("node-icon-obs:{aid}"),
                                                Icon::Vault,
                                                px(12.0),
                                                theme::text_muted(),
                                            )),
                                    ),
                            ),
                    )
                }),
        );
    }

    // Host Action Nodes (`N46`, `N303`: rounded square + dash).
    for action in &file.actions {
        let aid = action.id.as_str().to_string();
        let pos = node_pos_map.get(&aid).copied().unwrap_or([900.0, 120.0]);
        let label = match action.action {
            ActionNodeKind::Commit => "Commit",
            ActionNodeKind::PullRequest => "Pull Request",
            ActionNodeKind::WaitChecks => "Wait Checks",
        };
        let sel = format!("pipeline-action:{pipeline_id}:{aid}");
        stage = stage.child(
            div()
                .id(SharedString::from(sel.clone()))
                .debug_selector(move || sel.clone())
                .absolute()
                .left(px(pos[0]))
                .top(px(pos[1]))
                .w(px(148.0))
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(theme::border_strong())
                .bg(theme::surface_raised())
                .flex()
                .items_center()
                .gap_2()
                .child(icon(Icon::Minus, px(13.0), theme::accent()))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text())
                                .child(label),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(theme::text_subtle())
                                .child("Host action · 0 CLI"),
                        ),
                ),
        );
    }

    // Artifact labels rendered above links & cards in Z-order (`N15`) so pills never clip.
    for (idx, link) in file.links.iter().enumerate() {
        if let Some(artifact) = link.artifact.as_ref()
            && let (Some(&a), Some(&b)) = (
                node_pos_map.get(link.from.as_str()),
                node_pos_map.get(link.to.as_str()),
            )
        {
            let mx = (a[0] + node_w + b[0]) * 0.5 - 34.0;
            let my = if link.kind == LinkKind::ReviewerReturnsToAuthor {
                a[1].max(b[1]) + node_h + 18.0
            } else {
                (a[1] + b[1]) * 0.5 + node_h * 0.5 - 12.0
            };
            let sel = format!("pipeline-edge-artifact:{idx}");
            stage = stage.child(
                div()
                    .id(SharedString::from(sel.clone()))
                    .debug_selector(move || sel.clone())
                    .absolute()
                    .left(px(mx.max(6.0)))
                    .top(px(my.max(6.0)))
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded_sm()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::surface_raised())
                    .font_family(theme::FONT_MONO)
                    .text_size(px(10.0))
                    .text_color(theme::text_subtle())
                    .child(artifact.clone()),
            );
        }
    }

    // Contextual banners inside the pipeline view.
    let pid_restore = pipeline_id.to_string();
    let show_q58_banner = pipeline_id == "implementation" && tile.urgency == TileUrgency::NeedsYou;
    let yaml_problems = model.pipelines_v4.yaml_problems.clone();
    let would_reformat = model.pipelines_v4.would_reformat.clone();
    let preflight = model.pipelines_v4.preflight_items.clone();
    let staged_open = model.pipelines_v4.staged_edit_approve.is_some();

    let mut wrapper = div()
        .id("pipelines-v4-inside")
        .debug_selector(|| "pipelines-v4-inside".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col();

    // Default-copy banner + Restore (`4B` §4.1).
    if tile.is_default_copy {
        wrapper = wrapper.child(
            div()
                .id("pipelines-default-copy-banner")
                .debug_selector(|| "pipelines-default-copy-banner".into())
                .px_4()
                .py(px(6.0))
                .border_b_1()
                .border_color(theme::border())
                .bg(theme::surface_raised())
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child("Editing a project copy of a built-in default pipeline. The default remains intact."),
                )
                .child(btn(
                    "pipelines-restore-default",
                    "Restore default",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    move |model, cx| model.restore_default_pipeline_v4(&pid_restore, cx),
                )),
        );
    }

    // Strict YAML exact-line errors (`I20`).
    if !yaml_problems.is_empty() {
        wrapper = wrapper.child(
            div()
                .id("pipelines-yaml-problems-banner")
                .debug_selector(|| "pipelines-yaml-problems-banner".into())
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(theme::danger())
                .bg(theme::surface_raised())
                .flex()
                .flex_col()
                .gap_1()
                .children(yaml_problems.into_iter().take(4).map(|p| {
                    let loc = match (p.line, p.column) {
                        (Some(l), Some(c)) => format!("Line {l}:{c} · "),
                        (Some(l), None) => format!("Line {l} · "),
                        _ => String::new(),
                    };
                    div()
                        .font_family(theme::FONT_MONO)
                        .text_xs()
                        .text_color(theme::danger())
                        .child(format!("{loc}{}", p.message))
                })),
        );
    }

    // `F28-Q56` WouldReformat preview & confirmation banner.
    if let Some(prompt) = would_reformat {
        wrapper = wrapper.child(
            div()
                .id("pipelines-would-reformat-banner")
                .debug_selector(|| "pipelines-would-reformat-banner".into())
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(theme::warning())
                .bg(theme::surface_raised())
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::warning())
                                .child(prompt.reason),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(btn(
                                    "pipelines-reformat-cancel",
                                    "Cancel",
                                    ButtonVariant::Secondary,
                                    true,
                                    cx,
                                    |model, cx| model.cancel_would_reformat_v4(cx),
                                ))
                                .child(btn(
                                    "pipelines-reformat-confirm",
                                    "Confirm reformat",
                                    ButtonVariant::Primary,
                                    true,
                                    cx,
                                    |model, cx| model.confirm_would_reformat_v4(cx),
                                )),
                        ),
                )
                .child(
                    div()
                        .grid()
                        .grid_cols(2)
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::text_subtle())
                                        .child("Original YAML on disk"),
                                )
                                .child(
                                    div()
                                        .id("pipelines-reformat-original")
                                        .p_2()
                                        .max_h(px(140.0))
                                        .overflow_y_scroll()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(theme::border())
                                        .bg(theme::canvas())
                                        .font_family(theme::FONT_MONO)
                                        .text_size(px(10.0))
                                        .text_color(theme::text_muted())
                                        .child(prompt.original_yaml),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::text_subtle())
                                        .child("Canonical YAML preview"),
                                )
                                .child(
                                    div()
                                        .id("pipelines-reformat-preview")
                                        .p_2()
                                        .max_h(px(140.0))
                                        .overflow_y_scroll()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(theme::border())
                                        .bg(theme::canvas())
                                        .font_family(theme::FONT_MONO)
                                        .text_size(px(10.0))
                                        .text_color(theme::text())
                                        .child(prompt.reformatted_yaml),
                                ),
                        ),
                ),
        );
    }

    // `F28-Q58` loop_exhausted checkpoint banner + inline staged candidate editor.
    if show_q58_banner || staged_open {
        wrapper = wrapper.child(
            div()
                .id("pipelines-q58-banner")
                .debug_selector(|| "pipelines-q58-banner".into())
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(theme::needs())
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
                        .child(icon(Icon::TriangleAlert, px(14.0), theme::needs()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme::text())
                                .child("Implementation exhausted automatic rounds (3/3). Edit staged files directly and re-run host checks without calling any model."),
                        ),
                )
                .child(btn(
                    "pipelines-q58-open",
                    if staged_open { "Close editor" } else { "Edit and approve" },
                    ButtonVariant::Primary,
                    true,
                    cx,
                    move |model, cx| {
                        if model.pipelines_v4.staged_edit_approve.is_some() {
                            model.pipelines_v4.staged_edit_approve = None;
                            cx.notify();
                        } else {
                            model.open_staged_edit_approve_v4(cx);
                        }
                    },
                )),
        );
    }

    if let Some(staged) = model.pipelines_v4.staged_edit_approve.as_ref() {
        let diag = staged.diagnostic.clone();
        let selected_path = staged.selected_path.clone().unwrap_or_default();
        let file_paths: Vec<String> = staged
            .files
            .iter()
            .map(|f| f.relative_path.clone())
            .collect();
        let findings = staged.findings.clone();
        let note = staged.status_note.clone();
        let checking = staged.checking;
        let editor = staged.editor.clone();
        wrapper = wrapper.child(
            div()
                .id("pipelines-q58-editor")
                .debug_selector(|| "pipelines-q58-editor".into())
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(theme::border_strong())
                .bg(theme::surface())
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .font_family(theme::FONT_MONO)
                                .text_xs()
                                .text_color(theme::text())
                                .child(format!("Staged file: {selected_path}")),
                        )
                        .child(div().text_xs().text_color(theme::text_subtle()).child(diag)),
                )
                .when(file_paths.len() > 1, |box_el| {
                    box_el.child(div().flex().flex_wrap().items_center().gap_1().children(
                        file_paths.into_iter().map(|path| {
                            let active = path == selected_path;
                            let click_path = path.clone();
                            btn(
                                format!("pipelines-q58-file:{path}"),
                                path,
                                if active {
                                    ButtonVariant::Primary
                                } else {
                                    ButtonVariant::Ghost
                                },
                                !checking,
                                cx,
                                move |model, cx| {
                                    model.select_staged_file_v4(click_path.clone(), cx);
                                },
                            )
                        }),
                    ))
                })
                .child(editor)
                .when(!findings.is_empty(), |box_el| {
                    box_el.child(div().flex().flex_col().gap_1().children(
                        findings.into_iter().map(|f| {
                            div()
                                .font_family(theme::FONT_MONO)
                                .text_xs()
                                .text_color(theme::danger())
                                .child(f)
                        }),
                    ))
                })
                .when_some(note, |box_el, (msg, is_err)| {
                    box_el.child(
                        div()
                            .text_xs()
                            .text_color(if is_err {
                                theme::danger()
                            } else {
                                theme::success()
                            })
                            .child(msg),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .child(btn(
                            "pipelines-q58-cancel",
                            "Cancel",
                            ButtonVariant::Secondary,
                            !checking,
                            cx,
                            |model, cx| {
                                model.pipelines_v4.staged_edit_approve = None;
                                cx.notify();
                            },
                        ))
                        .child(btn(
                            "pipelines-q58-submit",
                            if checking {
                                "Checking…"
                            } else {
                                "Validate & approve (0 model calls)"
                            },
                            ButtonVariant::Primary,
                            !checking,
                            cx,
                            |model, cx| {
                                let _ = model.submit_staged_edit_approve_v4(cx);
                            },
                        )),
                ),
        );
    }

    // Pre-flight notices strip (`4B` §4.3).
    if !preflight.is_empty() {
        wrapper = wrapper.child(
            div()
                .id("pipelines-preflight-bar")
                .debug_selector(|| "pipelines-preflight-bar".into())
                .px_4()
                .py(px(5.0))
                .border_b_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .children(preflight.into_iter().take(3).map(|item| {
                    let col = match item.severity {
                        PreflightSeverity::Block => theme::danger(),
                        PreflightSeverity::Warning => theme::warning(),
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(col)
                        .child(status_dot(col))
                        .child(item.message)
                })),
        );
    }

    // Main scrollable free canvas.
    wrapper = wrapper.child(
        div()
            .id("pipelines-v4-inside-scroll")
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .child(stage),
    );

    // Generic agent usage impact preview (`N68`, `M5.3`).
    if let Some((gid, uses)) = model.pipelines_v4.generic_preview.clone() {
        let summary = if uses.is_empty() {
            format!("Generic agent `{gid}` is not yet referenced by any repository pipeline.")
        } else {
            let list = uses
                .iter()
                .map(|u| format!("{}/{}", u.pipeline_id, u.agent_id))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "Generic agent `{gid}` is used in {} place(s): {list}",
                uses.len()
            )
        };
        wrapper = wrapper.child(
            div()
                .id("pipelines-generic-uses-banner")
                .debug_selector(|| "pipelines-generic-uses-banner".into())
                .px_4()
                .py(px(6.0))
                .border_t_1()
                .border_color(theme::border())
                .bg(theme::surface_raised())
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_muted())
                        .child(summary),
                )
                .child(btn(
                    "pipelines-generic-uses-dismiss",
                    "Close",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, cx| {
                        model.pipelines_v4.generic_preview = None;
                        cx.notify();
                    },
                )),
        );
    }

    // Optional Generic Agents palette bar (`N12`, `N32`, `N68`).
    if !model.pipelines_v4.generic_agents.is_empty() {
        let generics = model.pipelines_v4.generic_agents.clone();
        let pid_gen = pipeline_id.to_string();
        wrapper = wrapper.child(
            div()
                .id("pipelines-generic-palette")
                .debug_selector(|| "pipelines-generic-palette".into())
                .px_4()
                .py(px(6.0))
                .border_t_1()
                .border_color(theme::border())
                .bg(theme::surface())
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_subtle())
                        .child("Generic agents:"),
                )
                .children(generics.into_iter().map(|g| {
                    let gid = g.id.clone();
                    let gid_preview = g.id.clone();
                    let label = g.label.clone();
                    let pid = pid_gen.clone();
                    let slug = label
                        .to_ascii_lowercase()
                        .chars()
                        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                        .collect::<String>()
                        .trim_matches('-')
                        .to_string();
                    let aid = if slug.is_empty() {
                        "generic".to_string()
                    } else {
                        slug
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(btn(
                            format!("generic-add:{gid}"),
                            format!("+ {label}"),
                            ButtonVariant::Secondary,
                            true,
                            cx,
                            move |model, cx| {
                                let _ =
                                    model.add_generic_to_v4_pipeline(&pid, &gid, &aid, false, cx);
                            },
                        ))
                        .child(btn(
                            format!("generic-uses:{gid_preview}"),
                            "Uses",
                            ButtonVariant::Ghost,
                            true,
                            cx,
                            move |model, cx| {
                                model.preview_generic_agent_uses(gid_preview.clone(), cx)
                            },
                        ))
                })),
        );
    }

    wrapper.into_any_element()
}

/// Level 2 native architecture drawing embedded cleanly inside `Pipelines` (`N184`).
fn inside_drawing_canvas(
    model: &AppModel,
    drawing_id: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let title = model
        .pipelines_v4
        .tile(drawing_id)
        .map(|t| t.title.clone())
        .unwrap_or_else(|| "Architecture Drawing".into());
    div()
        .id("pipelines-v4-drawing")
        .debug_selector(|| "pipelines-v4-drawing".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .px_4()
                .py(px(6.0))
                .border_b_1()
                .border_color(theme::border())
                .bg(theme::surface_raised())
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(btn(
                            "pipelines-drawing-back",
                            "← Overview",
                            ButtonVariant::Ghost,
                            true,
                            cx,
                            |model, cx| model.zoom_out_pipelines_v4(1000.0, cx),
                        ))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text())
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_subtle())
                        .child("Architecture drawing · native canvas tools"),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(crate::canvas_view::canvas_panel(model, cx)),
        )
        .into_any_element()
}

fn micro_badge(
    scope_id: &str,
    text: impl Into<SharedString>,
    color: gpui::Rgba,
    tip: &'static str,
) -> AnyElement {
    let label: SharedString = text.into();
    let badge_id = SharedString::from(format!("micro-badge:{scope_id}:{label}"));
    div()
        .id(badge_id)
        .px(px(4.0))
        .py(px(1.0))
        .rounded_sm()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface_raised())
        .font_family(theme::FONT_MONO)
        .text_size(px(10.0))
        .text_color(color)
        .tooltip(crate::widgets::text_tooltip(tip))
        .child(label)
        .into_any_element()
}
