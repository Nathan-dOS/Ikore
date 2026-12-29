//! Every command line at once (`N164`, `S15`): what the machine can take, then the terminals in
//! groups by run, the ones that need the developer first.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use ikore_core::host::resources::ResourceBand;

use super::canvas_view::state_of;
use super::{PipelinesTab, TerminalTileEntry, TerminalsFilter, TileUrgency};
use crate::app_model::AppModel;
use crate::appearance::geometry::Surface;
use crate::theme;
use crate::widgets::{ButtonVariant, small_btn, state_mark};

/// Rows of output a terminal card keeps on screen; every card has the same height.
const CARD_LINES: usize = 6;

/// One measure of what the machine or an account can still take, with its bar.
pub(crate) fn capacity(
    id: &'static str,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    used: Option<f32>,
    ink: gpui::Rgba,
    note: impl Into<SharedString>,
) -> AnyElement {
    let note = note.into();
    div()
        .debug_selector(move || id.into())
        .min_w(px(168.0))
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .child(label.into()),
        )
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(theme::strong())
                .text_color(if ink == theme::running() {
                    theme::text()
                } else {
                    theme::words(ink)
                })
                .child(value.into()),
        )
        .when_some(used, |measure, used| {
            measure.child(
                div()
                    .mt(px(4.0))
                    .w(px(160.0))
                    .h(px(6.0))
                    .rounded_full()
                    .track(theme::border())
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(used.clamp(0.0, 1.0)))
                            .rounded_full()
                            .bg(ink),
                    ),
            )
        })
        .when(!note.is_empty(), |measure| {
            measure.child(
                div()
                    .mt(px(3.0))
                    .text_size(px(11.0))
                    .text_color(theme::text_subtle())
                    .child(note),
            )
        })
        .into_any_element()
}

pub(crate) fn capacity_bar(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(11.0))
        .rounded(px(theme::RADIUS_CARD))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .flex()
        .flex_wrap()
        .items_start()
        .gap_x(px(26.0))
        .gap_y(px(10.0))
}

pub(crate) fn band_ink(band: ResourceBand) -> gpui::Rgba {
    match band {
        ResourceBand::Green => theme::running(),
        ResourceBand::Amber => theme::warning(),
        ResourceBand::Red => theme::danger(),
    }
}

pub(crate) fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / f64::from(1 << 30))
}

pub(crate) fn memory(bytes: u64) -> String {
    let megabytes = bytes as f64 / f64::from(1 << 20);
    if megabytes >= 10_240.0 {
        gigabytes(bytes)
    } else {
        format!("{megabytes:.0} MB")
    }
}

/// What a line of a terminal means, read from how command lines write (`N164`).
pub(crate) fn line_ink(line: &str) -> gpui::Rgba {
    let text = line.trim_start();
    let lower = text.to_ascii_lowercase();
    if text.starts_with("$ ") {
        theme::text()
    } else if text.starts_with("· ") {
        theme::accent()
    } else if lower.starts_with("error") || lower.contains("failed") || lower.contains("panicked") {
        theme::danger()
    } else if text.starts_with('!') || lower.starts_with("warning") {
        theme::warning()
    } else if lower.ends_with(" ok") || lower.starts_with("pass") || lower.contains(" passed") {
        theme::success()
    } else {
        theme::text_muted()
    }
}

/// The CLIs, the memory and the tightest account, as this machine and the plans allow.
pub(crate) fn machine_capacity(model: &AppModel, cx: &Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.pipelines_v4;
    let mut measures = vec![capacity(
        "capacity-clis",
        "CLIs at once",
        format!("{} of {}", state.cli_active_units, state.cli_cap),
        Some(state.cli_active_units as f32 / state.cli_cap.max(1) as f32),
        if state.cli_active_units >= state.cli_cap {
            theme::warning()
        } else {
            theme::running()
        },
        match state.cli_queued {
            0 => "measured for this computer".to_owned(),
            1 => "1 waiting for a place".to_owned(),
            many => format!("{many} waiting for a place"),
        },
    )];
    if let Some(snapshot) = &state.resource_snapshot {
        let memory = snapshot.light.system_memory;
        let total = memory.total_bytes.max(1);
        measures.push(capacity(
            "capacity-memory",
            "Free memory",
            gigabytes(memory.available_bytes),
            Some(1.0 - memory.available_bytes as f32 / total as f32),
            band_ink(snapshot.light.ram_band),
            format!("of {}", gigabytes(memory.total_bytes)),
        ));
    }
    if let Some((name, percent, back)) = model.tightest_quota(cx) {
        // An account at its limit waits, it did not fail: amber, never red (`N165`), and from the
        // same point as its ring. The words say what is left; the bar fills with the use, like the
        // CLIs and the memory beside it (`F28-C4-4F-11`).
        let left = 100.0 - percent;
        let ink = if left < crate::quota_ring::LOW_PERCENT {
            theme::warning()
        } else {
            theme::running()
        };
        measures.push(capacity(
            "capacity-quota",
            format!("{name} quota"),
            format!("{} left", ikore_core::quota::left_text(left)),
            Some(percent as f32 / 100.0),
            ink,
            back.map(|time| format!("back at {time}"))
                .unwrap_or_default(),
        ));
    }
    measures
}

pub(crate) fn terminals_tab_panel(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let query = model
        .pipelines_v4
        .terminals_search
        .read(cx)
        .value()
        .trim()
        .to_lowercase();
    let filter = model.pipelines_v4.terminals_filter;
    let shown: Vec<&TerminalTileEntry> = model
        .pipelines_v4
        .terminal_tiles
        .iter()
        .filter(|tile| filter.takes(tile))
        .filter(|tile| {
            query.is_empty()
                || [
                    &tile.agent_name,
                    &tile.role,
                    &tile.execution_label,
                    &tile.project,
                    &tile.model,
                ]
                .into_iter()
                .chain(&tile.lines)
                .any(|text| text.to_lowercase().contains(&query))
        })
        .collect();

    // Groups by run, in the order of what they ask from the developer, then as they arrived.
    let mut groups: Vec<(&str, Vec<&TerminalTileEntry>)> = Vec::new();
    for tile in shown {
        match groups.iter_mut().find(|(run, _)| *run == tile.execution_id) {
            Some((_, tiles)) => tiles.push(tile),
            None => groups.push((&tile.execution_id, vec![tile])),
        }
    }
    let urgency = |tiles: &[&TerminalTileEntry]| {
        tiles
            .iter()
            .map(|tile| tile.urgency)
            .min()
            .unwrap_or(TileUrgency::Idle)
    };
    groups.sort_by_key(|(_, tiles)| urgency(tiles));

    let pill = |target: TerminalsFilter, cx: &mut Context<AppModel>| {
        let selected = target == filter;
        let selector = format!("terminals-filter-{}", target.id());
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .tab_index(0)
            .h(px(24.0))
            .px(px(10.0))
            .rounded_full()
            .border_1()
            .border_color(if selected {
                theme::mix(theme::accent(), theme::border(), 0.6)
            } else {
                theme::border_strong()
            })
            .when(selected, |pill| pill.bg(theme::accent_soft()))
            .flex()
            .items_center()
            .text_size(px(12.0))
            .text_color(if selected {
                theme::accent()
            } else {
                theme::text_muted()
            })
            .cursor_pointer()
            .hover(|style| style.border_color(theme::text_subtle()))
            .focus_visible(|style| style.border_color(theme::accent()))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.pipelines_v4.terminals_filter = target;
                cx.notify();
            }))
            .child(target.label())
    };

    let empty = groups.is_empty();
    let has_any = !model.pipelines_v4.terminal_tiles.is_empty();
    let selected_run = model.pipelines_v4.selected_terminal.as_deref();
    let groups: Vec<AnyElement> = groups
        .into_iter()
        .map(|(run, tiles)| group(run, urgency(&tiles), &tiles, selected_run, cx))
        .collect();

    let page = div()
        .id("pipelines-terminals-tab")
        .debug_selector(|| "pipelines-terminals-tab".into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            capacity_bar("terminals-capacity")
                .children(machine_capacity(model, cx))
                .child(div().flex_1())
                .child(div().flex_shrink_0().child(small_btn(
                    "terminals-open-resources",
                    "Resources",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    |model, _, cx| model.select_pipelines_tab(PipelinesTab::Resources, cx),
                ))),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .children(TerminalsFilter::ALL.map(|target| pill(target, cx)))
                .child(div().flex_1())
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(240.0))
                        .child(model.pipelines_v4.terminals_search.clone()),
                ),
        )
        .children(groups)
        .when(empty, |body| {
            body.child(
                div()
                    .debug_selector(|| "terminals-empty".into())
                    .py(px(48.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text())
                            .child(if has_any {
                                "No terminal matches"
                            } else {
                                "No agent is at a terminal"
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme::text_muted())
                            .child(if has_any {
                                "Try another filter or a shorter search."
                            } else {
                                "The terminal of each agent shows here while a pipeline runs."
                            }),
                    ),
            )
        });
    crate::steady::steady("terminals-steady", "terminals", page).into_any_element()
}

fn group(
    run: &str,
    urgency: TileUrgency,
    tiles: &[&TerminalTileEntry],
    selected: Option<&str>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let first = tiles[0];
    let selector = format!("terminals-group:{run}");
    let count = match tiles.len() {
        1 => "1 CLI".to_owned(),
        many => format!("{many} CLIs"),
    };
    let detail = match &first.elapsed {
        Some(elapsed) => format!("{count} · {elapsed}"),
        None => count,
    };
    let title = if first.project.is_empty() {
        first.execution_label.clone()
    } else {
        format!("{} / {}", first.project, first.execution_label)
    };
    div()
        .id(SharedString::from(selector.clone()))
        .child(crate::steady::mark(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(state_mark(
                    format!("terminals-group-state:{run}"),
                    state_of(urgency),
                    px(14.0),
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.0))
                        .font_weight(theme::strong())
                        .text_color(theme::text())
                        .child(title),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.0))
                        .text_color(theme::text_muted())
                        .child(detail),
                ),
        )
        .child(
            div().grid().grid_cols(2).gap(px(10.0)).children(
                tiles
                    .iter()
                    .map(|tile| card(tile, selected == Some(tile.run_id.as_str()), cx)),
            ),
        )
        .into_any_element()
}

fn card(tile: &TerminalTileEntry, selected: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let selector = format!("terminal-tile:{}", tile.run_id);
    let (select, open) = (tile.run_id.clone(), tile.run_id.clone());
    let skip = tile.lines.len().saturating_sub(CARD_LINES);
    let border = if selected {
        theme::accent()
    } else if tile.urgency == TileUrgency::NeedsYou {
        theme::mix(theme::needs(), theme::border(), 0.7)
    } else {
        theme::border()
    };
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .min_w_0()
        .h(px(170.0))
        .rounded(px(theme::RADIUS_CARD))
        .border_1()
        .border_color(border)
        .bg(theme::surface())
        .overflow_hidden()
        .flex()
        .flex_col()
        .cursor_pointer()
        .hover(|style| style.border_color(theme::text_subtle()))
        .focus_visible(|style| style.border_color(theme::accent()))
        .on_click(
            cx.listener(move |model, event: &gpui::ClickEvent, window, cx| {
                if event.click_count() > 1 {
                    model.open_terminal_agent(&open, window, cx);
                } else {
                    model.select_terminal_tile(&select, cx);
                }
            }),
        )
        .child(
            div()
                .flex_shrink_0()
                .h(px(30.0))
                .px(px(10.0))
                .border_b_1()
                .border_color(theme::border())
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(state_mark(
                    format!("terminal-state:{}", tile.run_id),
                    state_of(tile.urgency),
                    px(12.0),
                ))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.5))
                        .font_weight(theme::strong())
                        .text_color(theme::text())
                        .child(tile.agent_name.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(theme::text_muted())
                        .child(tile.role.clone()),
                )
                .child(model_chip(&tile.model))
                .when_some(tile.usage, |head, (cpu, bytes)| {
                    head.child(div().flex_1()).child(
                        div()
                            .flex_shrink_0()
                            .font_family(theme::terminal_font())
                            .text_size(px(11.0))
                            .text_color(theme::text_subtle())
                            .child(format!("{cpu:.0}% · {}", memory(bytes))),
                    )
                }),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .px(px(10.0))
                .py(px(8.0))
                .bg(theme::bg())
                .font_family(theme::terminal_font())
                .text_size(px(11.5))
                .line_height(px(17.0))
                .flex()
                .flex_col()
                .children(tile.lines.iter().skip(skip).map(|line| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::words(line_ink(line)))
                        .child(line.clone())
                }))
                .when(tile.lines.is_empty(), |output| {
                    output.child(
                        div()
                            .text_color(theme::text_subtle())
                            .child(tile.status_label.clone()),
                    )
                }),
        )
        .into_any_element()
}

/// The small outlined name of a model, the same in every list.
pub(crate) fn model_chip(model: &str) -> AnyElement {
    if model.is_empty() {
        return div().into_any_element();
    }
    div()
        .flex_shrink_0()
        .max_w(px(104.0))
        .h(px(17.0))
        .px(px(4.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_family(theme::terminal_font())
                .text_size(px(11.0))
                .text_color(theme::text_subtle())
                .child(model.to_owned()),
        )
        .into_any_element()
}
