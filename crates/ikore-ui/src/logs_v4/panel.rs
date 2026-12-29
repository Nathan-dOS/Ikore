//! The right panel of the Logs: the week and its filters, the run on screen, the block chosen
//! and its agent (`R36`, `N207`).

use crate::appearance::geometry::{Side, Surface as _};
use std::collections::BTreeMap;

use gpui::{
    AnyElement, ClipboardItem, Context, FontWeight, SharedString, UniformListScrollHandle, div,
    prelude::*, px, uniform_list,
};
use std::sync::Arc;

use super::data::{self, Block, Facet, Kind, Level, Run, Scope, grouped};
use super::explore::agent_ink;
use super::nav::now_ms;
use super::run::{self, mark_of, role_words, status_chip};
use super::tape::level_ink;
use super::{DetailTab, PanelTab, Surface};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::pulsations_v4::history::{Ms, SECOND, duration, tokens};
use crate::pulsations_v4::lanes::short_branch;
use crate::pulsations_v4::timeline::{clock_seconds, when};
use crate::theme;
use crate::widgets::{ButtonVariant, icon, info_tip, small_btn, state_mark};
use ikore_core::persistence_service::LogRunStatus;

/// Lines of the whole output drawn at most: the list is virtual, this only bounds its height.
const FULL_LINE: f32 = 18.6;

pub(crate) fn panel(model: &AppModel, hide: AnyElement, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let run = state.run();
    let block = state.selected_block();
    let tab = match state.panel_tab {
        PanelTab::Block if block.is_none() => {
            if run.is_some() {
                PanelTab::Run
            } else {
                PanelTab::Logs
            }
        }
        PanelTab::Run | PanelTab::Agent if run.is_none() => PanelTab::Logs,
        tab => tab,
    };
    let agent = run.map_or_else(|| "Agent".to_owned(), |run| run.data.agent.clone());
    let tabs = [
        (PanelTab::Logs, "logs", "Logs".to_owned(), true),
        (PanelTab::Run, "run", "Run".to_owned(), run.is_some()),
        (
            PanelTab::Block,
            "block",
            "Block".to_owned(),
            block.is_some(),
        ),
        (PanelTab::Agent, "agent", agent, run.is_some()),
    ]
    .map(|(each, id, label, enabled)| {
        let frame = crate::work_panel::tab_frame(format!("logs-panel:{id}"), tab == each)
            .child(div().max_w(px(112.0)).truncate().child(label));
        if enabled {
            frame
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.logs_v4.panel_tab = each;
                    model.scroll_log_panel_to_top();
                    cx.notify();
                }))
                .into_any_element()
        } else {
            frame.opacity(0.35).cursor_default().into_any_element()
        }
    });
    // The whole output of a block takes the panel: its list is virtual and scrolls by itself.
    let full = tab == PanelTab::Block
        && state.full_output
        && block.is_some_and(|block| matches!(block.body, data::Body::Big(_)));
    let content = match tab {
        PanelTab::Logs => logs_tab(model, cx),
        PanelTab::Run => run.map_or_else(Vec::new, |run| run_tab(model, run, cx)),
        PanelTab::Block => match (run, block) {
            (Some(run), Some(block)) => block_tab(model, run, block, cx),
            _ => Vec::new(),
        },
        PanelTab::Agent => run.map_or_else(Vec::new, |run| agent_tab(model, run, cx)),
    };
    let body = if full {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(content)
            .into_any_element()
    } else {
        crate::steady::steady(
            "logs-panel-steady",
            match tab {
                PanelTab::Logs => "logs".to_owned(),
                PanelTab::Block => format!("block:{:?}:{:?}", state.open, state.selected),
                PanelTab::Run | PanelTab::Agent => format!("{tab:?}:{:?}", state.open),
            },
            div()
                .id("logs-panel-scroll")
                .debug_selector(|| "logs-panel-scroll".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(content),
        )
        .scroll(&state.panel_scroll)
        .into_any_element()
    };
    div()
        .id("logs-panel")
        .debug_selector(|| "logs-panel".into())
        .when_some(state.focus.panel(), |panel, focus| panel.track_focus(focus))
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        // The lines of the prototype: a list of two-line rows is read at a glance.
        .line_height(gpui::relative(1.4))
        .child(
            div()
                .id("work-panel-tabs")
                .debug_selector(|| "work-panel-tabs".into())
                .flex_shrink_0()
                .h(px(38.0))
                .pl(px(6.0))
                .pr(px(6.0))
                .divider(Side::Bottom)
                .flex()
                .items_center()
                .children(tabs)
                .child(div().flex_1())
                .child(hide),
        )
        .child(body)
        .into_any_element()
}

// ------------------------------------------------------------------ pieces

fn section(title: impl Into<SharedString>, aside: Option<AnyElement>) -> gpui::Div {
    let title: SharedString = title.into();
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(12.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(crate::steady::mark(title.clone()))
        .child(
            div()
                .pb(px(4.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .child(title.clone())
                .children(aside),
        )
}

fn number(count: usize) -> AnyElement {
    div()
        .font_family(theme::code_font())
        .font_weight(FontWeight::NORMAL)
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(count.to_string())
        .into_any_element()
}

/// The first lines of a tab: what it is about and how it stands.
fn head(
    kind: String,
    mark: Option<AnyElement>,
    title: String,
    mono: bool,
    meta: Vec<AnyElement>,
    actions: Vec<AnyElement>,
) -> AnyElement {
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(10.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .truncate()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(kind),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .children(mark)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(if mono { 13.0 } else { 16.0 }))
                        .when(mono, |t| t.font_family(theme::code_font()))
                        .font_weight(theme::strong())
                        .child(title),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(8.0))
                .gap_y(px(6.0))
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .children(meta),
        )
        .when(!actions.is_empty(), |head| {
            head.child(
                div()
                    .mt(px(4.0))
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(actions),
            )
        })
        .into_any_element()
}

fn words(text: impl Into<SharedString>) -> AnyElement {
    div().child(text.into()).into_any_element()
}

fn kv(key: impl Into<SharedString>, value: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .gap(px(10.0))
        .py(px(2.0))
        .text_size(px(12.5))
        .child(
            div()
                .w(px(92.0))
                .flex_shrink_0()
                .text_color(theme::text_muted())
                .child(key.into()),
        )
        .child(div().flex_1().min_w_0().child(value))
        .into_any_element()
}

/// A line of a list: a mark, what it is, a smaller line and a measure.
struct Entry {
    id: String,
    mark: Option<AnyElement>,
    title: String,
    about: Option<String>,
    end: Option<String>,
    chosen: bool,
}

fn entry(
    line: Entry,
    cx: &mut Context<AppModel>,
    pick: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    let selector = line.id.clone();
    div()
        .id(SharedString::from(line.id.clone()))
        .child(crate::steady::mark(line.id))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .mx(px(-6.0))
        .px(px(6.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .row_corners()
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(|style| style.border_color(theme::accent()))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_hover()))
        .when(line.chosen, |line| line.bg(theme::accent_soft()))
        .on_click(cx.listener(move |model, _, _, cx| pick(model, cx)))
        .children(line.mark)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(line.title))
                .children(line.about.map(|about| {
                    div()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(about)
                })),
        )
        .children(line.end.map(|end| {
            div()
                .flex_shrink_0()
                .font_family(theme::code_font())
                .text_size(px(11.0))
                .text_color(theme::text_subtle())
                .child(end)
        }))
        .into_any_element()
}

fn quiet(text: &'static str) -> AnyElement {
    div()
        .text_size(px(12.0))
        .text_color(theme::text_subtle())
        .child(text)
        .into_any_element()
}

fn action(
    id: &'static str,
    glyph: Icon,
    label: &'static str,
    cx: &mut Context<AppModel>,
    act: impl Fn(&mut AppModel, &mut gpui::Window, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    small_btn(id, label, ButtonVariant::Secondary, true, cx, act)
        .child(icon(glyph, px(12.0), theme::text_muted()))
        .flex_row_reverse()
        .into_any_element()
}

// ------------------------------------------------------------------ Logs

fn logs_tab(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.logs_v4;
    let book = &state.book;
    let now = now_ms();
    let project = model
        .workspace
        .read(cx)
        .root_path
        .as_ref()
        .and_then(|root| {
            std::path::Path::new(root.as_ref())
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "no project".into());
    let branch = state
        .filters
        .branch
        .clone()
        .unwrap_or_else(|| "all branches".into());
    let problems = state.explorer.problems;
    let mut meta = vec![
        div()
            .px(px(7.0))
            .rounded_full()
            .border_1()
            .border_color(theme::border())
            .frame()
            .bg(theme::surface_raised())
            .child("7 days")
            .into_any_element(),
    ];
    if state.loaded {
        meta.extend([
            words(data::counted(book.runs.len() as u64, "run", "runs")),
            words(data::counted(book.events.len() as u64, "event", "events")),
            div()
                .when(problems > 0, |count| count.text_color(theme::danger()))
                .child(data::counted(problems as u64, "problem", "problems"))
                .into_any_element(),
        ]);
    }
    let mut out = vec![head(
        format!("Logs · {project} · {branch}"),
        None,
        "What the agents did".into(),
        false,
        meta,
        Vec::new(),
    )];
    if !state.loaded {
        // The screen says that it is reading; the panel does not say that the week has nothing.
        out.extend(streaming(model, cx));
        out.extend(runtime(model, cx));
        return out;
    }

    let top: Vec<AnyElement> = state
        .explorer
        .attention
        .iter()
        .enumerate()
        .map(|(index, pattern)| {
            let mark = match pattern.level {
                Level::Error => crate::widgets::StateMark::Failed,
                Level::Quota => crate::widgets::StateMark::WaitingQuota,
                _ => crate::widgets::StateMark::NeedsYou,
            };
            let mut about = vec![data::counted(pattern.events.len() as u64, "time", "times")];
            about.push(pattern.agents.join(", "));
            if let [branch] = pattern.branches.as_slice() {
                about.push(format!("only on {}", short_branch(branch)));
            }
            let key = pattern.key.clone();
            entry(
                Entry {
                    id: format!("logs-attention:{index}"),
                    mark: Some(state_mark(
                        format!("logs-attention-mark:{index}"),
                        mark,
                        px(13.0),
                    )),
                    title: pattern.plain(),
                    about: Some(about.join(" · ")),
                    end: None,
                    chosen: false,
                },
                cx,
                move |model, cx| model.show_log_pattern(&key, cx),
            )
        })
        .collect();
    out.push(
        section(
            "Needs attention",
            Some(info_tip(
                "logs-attention-help",
                "The gravest patterns of the week: errors first, then refusals, quota and \
                 warnings. The app puts like events together by their words; no model reads them.",
            )),
        )
        .children(if top.is_empty() {
            vec![quiet("Nothing needs attention.")]
        } else {
            top
        })
        .into_any_element(),
    );

    let live = book.live_runs();
    let running: Vec<AnyElement> = live
        .iter()
        .take(6)
        .map(|index| {
            let run = &book.runs[*index];
            let id = run.data.id.clone();
            entry(
                Entry {
                    id: format!("logs-running:{index}"),
                    mark: Some(state_mark(
                        format!("logs-running-mark:{index}"),
                        mark_of(run.data.status),
                        px(13.0),
                    )),
                    title: format!("{} · {}", run.data.agent, run.execution()),
                    about: Some(run.doing()),
                    end: Some(duration(run.lasted(now))),
                    chosen: state.open.as_deref() == Some(run.data.id.as_str()),
                },
                cx,
                move |model, cx| model.open_log(&id, None, None, cx),
            )
        })
        .collect();
    out.push(
        section("Live", Some(number(live.len())))
            .children(if running.is_empty() {
                vec![quiet("No run now.")]
            } else {
                running
            })
            .into_any_element(),
    );
    out.extend(streaming(model, cx));
    out.push(filters(model, cx));
    out.push(kept(book.events.len()));
    out.extend(runtime(model, cx));
    out
}

/// The answer a provider is writing now, for a call that runs no session.
fn streaming(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let logs = model.logs.read(cx);
    if logs.visible_output_complete || logs.visible_output.is_empty() {
        return None;
    }
    let tail: String = logs
        .visible_output
        .lines()
        .rev()
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");
    Some(
        section("Provider call, writing", None)
            .child(
                div()
                    .rounded(px(7.0))
                    .card_corners()
                    .border_1()
                    .border_color(theme::border())
                    .frame()
                    .bg(theme::bg())
                    .px(px(9.0))
                    .py(px(6.0))
                    .font_family(theme::code_font())
                    .text_size(px(11.5))
                    .text_color(theme::text_muted())
                    .child(tail),
            )
            .into_any_element(),
    )
}

/// The facets of the explorer with how many events each value would show.
fn filters(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.logs_v4;
    let book = &state.book;
    let mut inks: BTreeMap<String, gpui::Rgba> = BTreeMap::new();
    for run in &book.runs {
        inks.entry(run.data.agent.clone())
            .or_insert_with(|| agent_ink(run));
    }
    let kind_ink = |value: &str| {
        Level::ALL
            .into_iter()
            .find(|level| level.words() == value)
            .filter(|level| *level != Level::Info)
            .map_or_else(theme::border_strong, level_ink)
    };
    let mut out = section("Filters", None);
    if state.explorer.facets.iter().all(|counts| counts.is_empty()) {
        return out.child(quiet("Nothing to filter.")).into_any_element();
    }
    for (which, facet) in Facet::ALL.into_iter().enumerate() {
        let counts = state
            .explorer
            .facets
            .get(which)
            .map_or(&[][..], Vec::as_slice);
        let most = if facet == Facet::Agent { 10 } else { 8 };
        let options: Vec<AnyElement> = counts
            .iter()
            .take(most)
            .enumerate()
            .map(|(index, (value, count))| {
                let on = state.filters.has(facet, value);
                let ink = match facet {
                    Facet::Kind => kind_ink(value),
                    Facet::Agent => inks
                        .get(value)
                        .copied()
                        .unwrap_or_else(theme::border_strong),
                    _ => theme::border_strong(),
                };
                let value = value.clone();
                let words = value.clone();
                div()
                    .id(("logs-facet", which * 100 + index))
                    .debug_selector({
                        let value = words.clone();
                        move || format!("logs-facet:{}:{value}", facet.words())
                    })
                    .tab_index(0)
                    .mx(px(-6.0))
                    .px(px(6.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .control_corners()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::surface_hover()))
                    .when(on, |row| {
                        row.bg(theme::accent_soft()).text_color(theme::accent())
                    })
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.toggle_log_facet(facet, &value, cx);
                    }))
                    .child(div().flex_shrink_0().size(px(8.0)).rounded(px(2.0)).bg(ink))
                    .child(div().flex_1().min_w_0().truncate().child(words))
                    .child(
                        div()
                            .font_family(theme::code_font())
                            .text_size(px(11.0))
                            .text_color(theme::text_subtle())
                            .child(grouped(*count as u64)),
                    )
                    .into_any_element()
            })
            .collect();
        out = out.child(
            div()
                .pt(px(6.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .pb(px(3.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_muted())
                        .child(facet.words()),
                )
                .children(if options.is_empty() {
                    vec![quiet("nothing")]
                } else {
                    options
                }),
        );
    }
    out.into_any_element()
}

fn kept(events: usize) -> AnyElement {
    section(
        "What is kept",
        Some(info_tip(
            "logs-kept-help",
            "Events stay in the app's database. The raw output and the full requests are recordings, \
             kept until the disk limit of the app removes the oldest.",
        )),
    )
    .child(kv(
        "Events",
        format!("always; {} in these 7 days", grouped(events as u64)),
    ))
    .child(kv("Raw output", "up to the disk limit of the app"))
    .child(kv("Full requests", "the same limit"))
    .into_any_element()
}

/// The routing of the providers and what the runtime saw, folded away until asked for.
fn runtime(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    // Taken out of the entity first: the buttons below borrow the context to listen.
    let logs = model.logs.read(cx);
    let routing = logs.snapshot.metrics.clone();
    let events = logs.events.len();
    let open_routing = !logs.collapsed_routing;
    let open_events = !logs.collapsed_events;
    let shown: Vec<_> = if open_events {
        logs.visible_events().cloned().collect()
    } else {
        Vec::new()
    };
    let metrics = routing.len();
    let mut out = Vec::new();
    if metrics > 0 {
        let rows: Vec<AnyElement> = if open_routing {
            routing
                .iter()
                .map(|metric| {
                    let mut said = format!(
                        "{} of {} calls worked · {} tokens in, {} out",
                        metric.successes,
                        metric.attempts,
                        grouped(metric.input_tokens),
                        grouped(metric.output_tokens),
                    );
                    if let Some(latency) = metric.average_latency_ms {
                        said.push_str(&format!(" · {latency:.0} ms on average"));
                    }
                    if let Some(cost) = metric.estimated_cost_usd {
                        said.push_str(&format!(" · ${cost:.4}"));
                    }
                    kv(format!("{}/{}", metric.provider_id, metric.model_id), said)
                })
                .collect()
        } else {
            Vec::new()
        };
        out.push(
            section("Model routing", Some(number(metrics)))
                .child(small_btn(
                    "logs-toggle-routing",
                    if open_routing { "Hide" } else { "Show" },
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| {
                        model.logs.update(cx, |logs, _| {
                            logs.collapsed_routing = !logs.collapsed_routing;
                        });
                        cx.notify();
                    },
                ))
                .children(rows)
                .into_any_element(),
        );
    }
    if events > 0 {
        let visible = shown;
        let more = open_events && visible.len() < events;
        out.push(
            section("Runtime events", Some(number(events)))
                .child(small_btn(
                    "logs-toggle-events",
                    if open_events { "Hide" } else { "Show" },
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| {
                        model.logs.update(cx, |logs, _| {
                            logs.collapsed_events = !logs.collapsed_events;
                        });
                        cx.notify();
                    },
                ))
                .children(visible.into_iter().map(|event| {
                    div()
                        .flex()
                        .gap(px(8.0))
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(theme::code_font())
                                .text_color(theme::text_subtle())
                                .child(event.timestamp.clone()),
                        )
                        .children(event.sequence.map(|sequence| {
                            div()
                                .flex_shrink_0()
                                .font_family(theme::code_font())
                                .text_color(theme::text_subtle())
                                .child(format!("#{sequence}"))
                        }))
                        .child(div().min_w_0().truncate().child(format!(
                            "{} · {} · {}",
                            event.category, event.name, event.summary
                        )))
                }))
                .when(more, |section| {
                    section.child(small_btn(
                        "logs-more-events",
                        "Show more",
                        ButtonVariant::Ghost,
                        true,
                        cx,
                        |model, _, cx| {
                            model.logs.update(cx, |logs, _| logs.show_more_events());
                            cx.notify();
                        },
                    ))
                })
                .into_any_element(),
        );
    }
    out
}

// ------------------------------------------------------------------ Run

fn run_tab(model: &AppModel, run: &Run, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let now = now_ms();
    let count = |kind: Kind| run.blocks.iter().filter(|block| block.kind == kind).count();
    let commands = count(Kind::Command);
    let failed = run
        .blocks
        .iter()
        .filter(|block| block.kind == Kind::Command && block.level == Level::Error)
        .count();
    let mut files: Vec<String> = run
        .blocks
        .iter()
        .filter(|block| block.kind == Kind::Edit)
        .flat_map(|block| block.files.iter())
        .map(|file| data::file_name(file).to_owned())
        .collect();
    files.sort();
    files.dedup();
    let lasted = run.lasted(now);
    let mut meta = vec![
        status_chip(run.data.status),
        words(if run.of > 1 {
            format!("run {} of {}", run.attempt, run.of)
        } else {
            "only run".into()
        }),
    ];
    if let Some(branch) = &run.data.branch {
        meta.push(words(branch.clone()));
    }
    meta.push(words(format!(
        "{} · {}",
        when(run.data.start_ms, now),
        duration(lasted)
    )));
    meta.push(words(tokens(run.tokens())));
    meta.push(words(data::counted(
        run.turns.len() as u64,
        "turn",
        "turns",
    )));
    if let Some(cost) = run.data.cost_usd {
        meta.push(words(format!("about ${cost:.4}, estimated")));
    }
    let actions = vec![
        action(
            "logs-see-pulsations",
            Icon::Activity,
            "See in Pulsations",
            cx,
            |model, window, cx| {
                model.see_log_in_pulsations(window, cx);
            },
        ),
        action(
            "logs-see-canvas",
            Icon::Workflow,
            "See on canvas",
            cx,
            |model, _, cx| {
                model.see_log_on_canvas(cx);
            },
        ),
        action(
            "logs-open-terminal",
            Icon::Terminal,
            "Open the terminal",
            cx,
            |model, _, cx| {
                model.open_log_terminal(cx);
            },
        ),
    ];
    let mut out = vec![head(
        [
            Some("Run".to_owned()),
            role_words(run).map(str::to_owned),
            Some(run.model()),
            Some(format!("CLI {}", run.cli())),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · "),
        Some(state_mark(
            "logs-panel-state",
            mark_of(run.data.status),
            px(16.0),
        )),
        format!("{} · {}", run.data.agent, run.execution()),
        false,
        meta,
        actions,
    )];

    let summary = run
        .data
        .summary
        .clone()
        .or_else(|| {
            run.blocks
                .iter()
                .rev()
                .find(|block| block.kind == Kind::Message)
                .map(|block| block.title.clone())
        })
        .unwrap_or_else(|| {
            if run.live() {
                "Running.".into()
            } else {
                "It said nothing about its work.".into()
            }
        });
    let problem = run.data.error.clone().filter(|_| {
        matches!(
            run.data.status,
            LogRunStatus::Failed | LogRunStatus::Cancelled
        )
    });
    out.push(
        section("Summary", None)
            .child(div().text_size(px(13.0)).child(summary))
            .children(problem.map(|problem| {
                div()
                    .mt(px(6.0))
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .card_corners()
                    .border_1()
                    .border_color(theme::border())
                    .frame()
                    .bg(theme::surface_raised())
                    .text_size(px(12.5))
                    .text_color(theme::danger())
                    .child(problem)
            }))
            .into_any_element(),
    );
    let measure = |count: usize, none: &str| {
        if count == 0 {
            none.to_owned()
        } else {
            count.to_string()
        }
    };
    out.push(
        section("Numbers", None)
            .child(kv(
                "Commands",
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(commands.to_string())
                    .when(failed > 0, |row| {
                        row.child(div().text_color(theme::danger()).child(format!(
                            "· {}",
                            data::counted(failed as u64, "failed", "failed")
                        )))
                    }),
            ))
            .child(kv(
                "Files",
                if files.is_empty() {
                    "none written".to_owned()
                } else {
                    files.join(", ")
                },
            ))
            .child(kv(
                "Sky",
                data::counted(count(Kind::Sky) as u64, "search", "searches"),
            ))
            .child(kv("Refusals", measure(count(Kind::Refused), "none")))
            .child(kv("Compaction", measure(count(Kind::Compaction), "none")))
            .child(kv("API errors", measure(count(Kind::ApiError), "none")))
            .into_any_element(),
    );
    let total = lasted.max(1) as f32;
    let bars = run.longest(now).into_iter().map(|(title, span, level)| {
        let ink = match level {
            Level::Error => theme::danger(),
            Level::Wait => theme::needs(),
            _ => theme::text_muted(),
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .py(px(2.0))
            .text_size(px(12.5))
            .child(div().w(px(118.0)).flex_shrink_0().truncate().child(title))
            .child(
                div()
                    .flex_1()
                    .h(px(8.0))
                    .rounded_full()
                    .track(theme::border())
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative((span as f32 / total).clamp(0.03, 1.0)))
                            .rounded_full()
                            .bg(ink),
                    ),
            )
            .child(
                div()
                    .min_w(px(56.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .font_family(theme::code_font())
                    .text_size(px(11.0))
                    .text_color(theme::text_muted())
                    .child(if span < SECOND {
                        "<1 s".to_owned()
                    } else {
                        duration(span)
                    }),
            )
    });
    out.push(
        section("Where the time went", None)
            .children(bars)
            .into_any_element(),
    );
    let book = &model.logs_v4.book;
    let others: Vec<AnyElement> = book
        .of_agent(&run.data.agent_id)
        .into_iter()
        .rev()
        .take(6)
        .map(|index| {
            let other = &book.runs[index];
            let id = other.data.id.clone();
            entry(
                Entry {
                    id: format!("logs-other:{index}"),
                    mark: Some(state_mark(
                        format!("logs-other-mark:{index}"),
                        mark_of(other.data.status),
                        px(13.0),
                    )),
                    title: other.label(),
                    about: Some(format!(
                        "{} · {}",
                        other
                            .data
                            .branch
                            .clone()
                            .unwrap_or_else(|| "no branch".into()),
                        when(other.data.start_ms, now)
                    )),
                    end: Some(duration(other.lasted(now))),
                    chosen: other.data.id == run.data.id,
                },
                cx,
                move |model, cx| model.open_log(&id, None, None, cx),
            )
        })
        .collect();
    out.push(
        section(format!("Other runs of {}", run.data.agent), None)
            .children(others)
            .into_any_element(),
    );
    out
}

// ------------------------------------------------------------------ Block

fn block_tab(
    model: &AppModel,
    run: &Run,
    block: &Block,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.logs_v4;
    let now = now_ms();
    let span = run.span_of(block, now);
    // Still running, or still waiting for someone.
    let going = run.going(block);
    let mut meta = vec![
        words(clock_seconds(block.at)),
        words(if going {
            format!("{} for {}", block.meta, data::elapsed(span))
        } else {
            data::elapsed(span)
        }),
    ];
    if block.level != Level::Info {
        meta.push(
            div()
                .px(px(7.0))
                .rounded_full()
                .bg(theme::surface_raised())
                .text_color(theme::words(level_ink(block.level)))
                .child(block.level.words())
                .into_any_element(),
        );
    }
    if let Some(code) = block.exit {
        meta.push(
            div()
                .font_family(theme::code_font())
                .child(format!("exit {code}"))
                .into_any_element(),
        );
    }
    let mut out = vec![head(
        format!(
            "{} · {} · turn {}",
            block.kind.words(),
            block.kind.track().words(),
            block.turn
        ),
        None,
        block.title.clone(),
        block.kind == Kind::Command,
        meta,
        Vec::new(),
    )];

    let tabs = DetailTab::ALL.map(|tab| {
        let on = state.detail_tab == tab;
        div()
            .id(("logs-detail", tab.words().len() + tab as usize * 10))
            .debug_selector(move || format!("logs-detail:{}", tab.words()))
            .px(px(9.0))
            .py(px(6.0))
            .border_b_2()
            .border_color(if on {
                theme::accent().into()
            } else {
                gpui::transparent_black()
            })
            .text_size(px(12.5))
            .cursor_pointer()
            .text_color(if on {
                theme::text()
            } else {
                theme::text_muted()
            })
            .child(tab.words())
            .on_click(cx.listener(move |model, _, _, cx| {
                model.logs_v4.detail_tab = tab;
                if tab != DetailTab::Output {
                    model.logs_v4.full_output = false;
                }
                cx.notify();
            }))
    });
    out.push(
        div()
            .flex_shrink_0()
            .px(px(14.0))
            .flex()
            .gap(px(2.0))
            .divider(Side::Bottom)
            .children(tabs)
            .into_any_element(),
    );

    let full = state.full_output
        && state.detail_tab == DetailTab::Output
        && matches!(block.body, data::Body::Big(_));
    let detail = match state.detail_tab {
        DetailTab::Output => match &block.body {
            data::Body::Big(big) if full => full_output(big, state.full_scroll.clone(), cx),
            data::Body::None => quiet("No output."),
            _ => div()
                .text_size(px(12.5))
                .child(run::body(block, "logs-panel-body", cx))
                .into_any_element(),
        },
        DetailTab::Input => {
            if block.kind == Kind::Request {
                match &block.body {
                    data::Body::Lines(lines) => run::code_box(lines, true).into_any_element(),
                    data::Body::Big(big) => run::code_box(&big.shown(), true).into_any_element(),
                    _ => quiet("The request is no longer kept."),
                }
            } else {
                let text = block.input.clone().unwrap_or_else(|| block.title.clone());
                raw_box(text)
            }
        }
        DetailTab::Raw => div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(raw_box(if block.raw.is_empty() {
                "Reading…".into()
            } else {
                block.raw.clone()
            }))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme::text_subtle())
                    .child("The format is the app's, the same for every CLI."),
            )
            .into_any_element(),
        DetailTab::Timings => {
            let turn = run
                .turns
                .iter()
                .find(|turn| turn.number == block.turn)
                .map(|turn| {
                    format!(
                        "{} in {}",
                        tokens(turn.tokens),
                        data::elapsed((run.turn_end(turn, now) - turn.start).max(0))
                    )
                })
                .unwrap_or_else(|| "—".into());
            let mono = |text: String| div().font_family(theme::code_font()).child(text);
            div()
                .flex()
                .flex_col()
                .child(kv("Started", mono(clock_seconds(block.at))))
                .child(kv(
                    "Ended",
                    mono(if going {
                        format!("still {}", block.meta)
                    } else {
                        clock_seconds(block.at + span)
                    }),
                ))
                .child(kv("Duration", data::elapsed(span)))
                .child(kv(format!("In turn {}", block.turn), turn))
                .child(kv(
                    "Since start",
                    format!("+{}", data::elapsed(block.at - run.data.start_ms)),
                ))
                .into_any_element()
        }
    };
    let key = block.key;
    let at = block.at;
    let shown = state.detail_tab;
    let actions = div()
        .mt(px(10.0))
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .child(action(
            "logs-copy",
            Icon::Copy,
            "Copy",
            cx,
            move |model, _, cx| {
                // Worked out at the click: a long output is not joined at each frame.
                if let Some(block) = model.logs_v4.block(key) {
                    let text = copied(block, shown);
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            },
        ))
        .child(action(
            "logs-locate",
            Icon::ScrollText,
            "Show in the log",
            cx,
            move |model, _, cx| {
                if model.logs_v4.surface != Surface::Blocks {
                    model.set_log_surface(Surface::Blocks, cx);
                }
                model.choose_log_block(key, false, cx);
            },
        ))
        .child(action(
            "logs-replay-here",
            Icon::Play,
            "Replay from here",
            cx,
            move |model, _, cx| {
                model.seek_log(at, cx);
                model.play_log(cx);
            },
        ));
    out.push(
        div()
            .when(full, |holder| holder.flex_1().min_h_0())
            .when(!full, |holder| holder.flex_shrink_0())
            .px(px(14.0))
            .py(px(10.0))
            .flex()
            .flex_col()
            .child(detail)
            .child(actions)
            .into_any_element(),
    );
    out
}

fn raw_box(text: String) -> AnyElement {
    div()
        .rounded(px(7.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::bg())
        .px(px(10.0))
        .py(px(8.0))
        .font_family(theme::code_font())
        .text_size(px(11.5))
        .text_color(theme::text_muted())
        .children(
            text.lines()
                .take(200)
                .map(|line| div().w_full().whitespace_normal().child(line.to_owned())),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ Agent

fn agent_tab(model: &AppModel, run: &Run, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let book = &model.logs_v4.book;
    let now = now_ms();
    let runs: Vec<&Run> = book
        .of_agent(&run.data.agent_id)
        .into_iter()
        .map(|index| &book.runs[index])
        .collect();
    let done = runs
        .iter()
        .filter(|run| run.data.status == LogRunStatus::Done)
        .count();
    let typical = if runs.is_empty() {
        0
    } else {
        runs.iter().map(|run| run.lasted(now)).sum::<Ms>() / runs.len() as Ms
    };
    let spent: Vec<u64> = runs.iter().filter_map(|run| run.tokens()).collect();
    let spent = (!spent.is_empty()).then(|| spent.iter().sum());
    let actions = vec![
        action(
            "logs-agent-canvas",
            Icon::Workflow,
            "See on canvas",
            cx,
            |model, _, cx| {
                model.see_log_on_canvas(cx);
            },
        ),
        action(
            "logs-agent-improve",
            Icon::Pencil,
            "Improve its request",
            cx,
            |model, _, cx| {
                model.see_log_on_canvas(cx);
            },
        ),
    ];
    let mut out = vec![head(
        format!("Agent · {}", role_words(run).unwrap_or("Agent")),
        Some(
            div()
                .size(px(11.0))
                .rounded(px(3.0))
                .bg(agent_ink(run))
                .into_any_element(),
        ),
        run.data.agent.clone(),
        false,
        vec![
            words(run.model()),
            words(format!("CLI {}", run.cli())),
            info_tip(
                "logs-identity",
                "An agent keeps the same identity in all its runs. Its name is only a label (N138).",
            ),
        ],
        actions,
    )];
    out.push(
        section("In these 7 days", None)
            .child(kv("Runs", runs.len().to_string()))
            .child(kv("Finished well", format!("{done} of {}", runs.len())))
            .child(kv("Typical time", data::elapsed(typical)))
            .child(kv("Tokens", tokens(spent)))
            .into_any_element(),
    );
    let mine: Vec<_> = book
        .events
        .iter()
        .copied()
        .filter(|spot| {
            let run_of = &book.runs[spot.run];
            run_of.data.agent_id == run.data.agent_id
                && book
                    .block(*spot)
                    .is_some_and(|block| block.level.is_problem() || block.kind == Kind::Command)
        })
        .collect();
    let mut patterns = data::patterns(book, &mine);
    patterns.sort_by(|a, b| {
        b.level
            .is_problem()
            .cmp(&a.level.is_problem())
            .then_with(|| b.events.len().cmp(&a.events.len()))
    });
    let repeated: Vec<AnyElement> = patterns
        .into_iter()
        .take(4)
        .enumerate()
        .map(|(index, pattern)| {
            let mark = if pattern.level == Level::Error {
                crate::widgets::StateMark::Failed
            } else if pattern.level == Level::Info {
                crate::widgets::StateMark::Done
            } else {
                crate::widgets::StateMark::NeedsYou
            };
            let key = pattern.key.clone();
            let everything = pattern.level == Level::Info;
            entry(
                Entry {
                    id: format!("logs-repeats:{index}"),
                    mark: Some(state_mark(
                        format!("logs-repeats-mark:{index}"),
                        mark,
                        px(13.0),
                    )),
                    title: pattern.plain(),
                    about: Some(data::counted(pattern.events.len() as u64, "time", "times")),
                    end: None,
                    chosen: false,
                },
                cx,
                move |model, cx| {
                    if everything {
                        model.set_log_scope(Scope::Everything, cx);
                    }
                    model.show_log_pattern(&key, cx);
                },
            )
        })
        .collect();
    out.push(
        section("What repeats the most", None)
            .children(if repeated.is_empty() {
                vec![quiet("Nothing yet.")]
            } else {
                repeated
            })
            .into_any_element(),
    );
    out
}

/// The whole of a long output, of which only the lines on screen are drawn (`R41`): in the panel,
/// or in the place of the blocks when the window is too narrow for the panel.
pub(crate) fn full_output(
    big: &data::Big,
    scroll: UniformListScrollHandle,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let lines = Arc::clone(&big.all);
    let count = lines.len();
    div()
        .flex_1()
        .h_full()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(format!("{} lines", grouped(count as u64))),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .rounded(px(7.0))
                .card_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::bg())
                .py(px(4.0))
                .font_family(theme::code_font())
                .text_size(px(12.0))
                .line_height(px(FULL_LINE))
                .child(
                    uniform_list(
                        "logs-full-output",
                        count,
                        cx.processor(move |_, range: std::ops::Range<usize>, _, _| {
                            range
                                .map(|index| {
                                    let line = &lines[index];
                                    div()
                                        .w_full()
                                        .h(px(FULL_LINE))
                                        .px(px(8.0))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_color(run::line_ink(line.tone))
                                        .child(line.text.clone())
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(scroll)
                    .size_full(),
                ),
        )
        .into_any_element()
}

/// What `Copy` takes: what the tab shows, whole.
fn copied(block: &data::Block, tab: DetailTab) -> String {
    let joined = |lines: &[data::Line]| {
        lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>()
            .join(
                "
",
            )
    };
    match tab {
        DetailTab::Input => block.input.clone().unwrap_or_else(|| block.title.clone()),
        DetailTab::Raw => block.raw.clone(),
        DetailTab::Timings => format!("{} · {}", block.title, block.meta),
        DetailTab::Output => match &block.body {
            data::Body::Big(big) => joined(&big.all),
            data::Body::Lines(lines) => joined(lines),
            data::Body::Text(text) => text.clone(),
            _ => block.title.clone(),
        },
    }
}
