//! The right panel of `Pulsations`: every pulsation, the one on screen, the run open and the
//! agent chosen, each with its next step (`UF9`). The files and the search of the project keep
//! their place at the end of the tabs.

use gpui::{AnyElement, Context, FontWeight, SharedString, canvas, div, prelude::*, px};
use ikore_core::persistence_service::RunLinkKind;

use super::history::{
    DAY, MINUTE, Ms, Pulse, Run, State, agent_at, duration, last_end, tokens, worked,
};
use super::lanes::ink_of;
use super::pen::Pen;
use super::timeline::{clock, when};
use super::view::{mark_of, moment_lines, state_chip};
use super::{Level, PanelTab, SheetTab};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::appearance::profiles;
use crate::icons::Icon;
use crate::needs_you::words::{self, Act};
use crate::pipelines_v4::blocks::{readable_id, role_color};
use crate::pipelines_v4::thumb::faded;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, info_tip, small_btn, state_mark, text_tooltip};
use crate::work_panel::WorkPanelTab;

/// Runs of the little pulse line of a pipeline.
const SPARKS: usize = 12;

pub(crate) fn panel(model: &AppModel, hide: AnyElement, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pulsations_v4;
    let tool = match model.work_panel.tab {
        WorkPanelTab::Files => Some(crate::work_panel::files_tab(model, cx)),
        WorkPanelTab::Search => Some(crate::work_panel::search_tab(model, cx)),
        WorkPanelTab::Diff => Some(crate::run_changes::diff_tab(model, cx)),
        _ => None,
    };
    let pulse = state.pulse();
    let run = state.inside();
    let agent = state.agent.as_ref().zip(run);
    let tab = match state.panel_tab {
        PanelTab::Agent if agent.is_none() => PanelTab::Run,
        tab => tab,
    };
    let tab = match tab {
        PanelTab::Run if run.is_none() => PanelTab::Pulse,
        tab => tab,
    };
    let tab = if tab == PanelTab::Pulse && pulse.is_none() {
        PanelTab::All
    } else {
        tab
    };
    let agent_name = agent.map(|(id, run)| {
        let known = state.pulses.runs[run].agent(id);
        known.map_or_else(|| readable_id(id), |agent| agent.name.clone())
    });
    let shown = |each: PanelTab| tool.is_none() && tab == each;
    let tabs = [
        (PanelTab::All, "all", "Pulsations".to_owned(), true),
        (
            PanelTab::Pulse,
            "pulse",
            "Pulsation".to_owned(),
            pulse.is_some(),
        ),
        (PanelTab::Run, "run", "Run".to_owned(), run.is_some()),
        (
            PanelTab::Agent,
            "agent",
            agent_name.unwrap_or_default(),
            agent.is_some(),
        ),
    ]
    .into_iter()
    .filter(|(_, _, _, there)| *there)
    .map(|(each, id, label, _)| {
        crate::work_panel::tab_frame(format!("pulse-panel:{id}"), shown(each))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.pulsations_v4.panel_tab = each;
                model.work_panel.tab = WorkPanelTab::Execution;
                cx.notify();
            }))
            .child(div().max_w(px(96.0)).truncate().child(label))
    })
    .collect::<Vec<_>>();
    let tools = [
        (WorkPanelTab::Files, Icon::Folder),
        (WorkPanelTab::Search, Icon::Search),
    ]
    .map(|(tab, glyph)| crate::work_panel::icon_tab(tab, glyph, model.work_panel.tab, cx));
    let body = tool.unwrap_or_else(|| {
        let content = match tab {
            PanelTab::All => all(model, cx),
            PanelTab::Pulse => pulse.map(|pulse| pulse_tab(model, pulse, cx)),
            PanelTab::Run => run.map(|run| run_tab(model, run, cx)),
            PanelTab::Agent => agent.map(|(id, run)| agent_tab(model, run, id, cx)),
        };
        let shown = state.run().map(|run| &state.pulses.runs[run].data.id);
        crate::steady::steady(
            "pulse-panel-steady",
            match tab {
                PanelTab::All => "all".to_owned(),
                PanelTab::Agent => format!("agent:{shown:?}:{:?}", state.agent),
                PanelTab::Pulse | PanelTab::Run => format!("{tab:?}:{shown:?}"),
            },
            div()
                .id("pulse-panel-scroll")
                .debug_selector(|| "pulse-panel-scroll".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(content),
        )
        .into_any_element()
    });
    div()
        .id("pulse-panel")
        .debug_selector(|| "pulse-panel".into())
        .when_some(state.focus.panel(), |panel, focus| panel.track_focus(focus))
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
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
                .children(tools)
                .child(hide),
        )
        .child(body)
        .into_any_element()
}

// ------------------------------------------------------------------ pieces

fn section(title: impl Into<SharedString>) -> gpui::Div {
    aside_section(title, None)
}

fn aside_section(title: impl Into<SharedString>, aside: Option<AnyElement>) -> gpui::Div {
    let title: SharedString = title.into();
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(11.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(crate::steady::mark(title.clone()))
        .child(
            div()
                .pb(px(3.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .child(title.clone())
                .children(aside),
        )
}

fn count(number: usize) -> AnyElement {
    div()
        .font_family(theme::code_font())
        .font_weight(FontWeight::NORMAL)
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(number.to_string())
        .into_any_element()
}

/// The first lines of a tab: what it is, how it is and what may be done with it.
fn head(
    kind: String,
    state: Option<State>,
    title: String,
    meta: Vec<AnyElement>,
    actions: Vec<AnyElement>,
) -> AnyElement {
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(11.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .truncate()
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(kind),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .children(
                    state.map(|state| state_mark("pulse-panel-state", mark_of(state), px(16.0))),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(16.0))
                        .font_weight(theme::strong())
                        .child(title),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .children(meta),
        )
        .when(!actions.is_empty(), |head| {
            head.child(
                div()
                    .mt(px(3.0))
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(actions),
            )
        })
        .into_any_element()
}

fn meta(text: impl Into<SharedString>) -> AnyElement {
    div().child(text.into()).into_any_element()
}

/// Opacity used for a hidden pipeline row: v4 dims it, profiles keep full opacity and signal
/// hidden state through `bg()`, dashed border and `text_subtle()`.
pub(crate) fn hidden_pipeline_opacity() -> f32 {
    if profiles::active().is_v4() {
        0.55
    } else {
        1.0
    }
}

/// A line of a list: a mark, what it is, a smaller line and how long.
struct Line {
    id: String,
    mark: Option<AnyElement>,
    title: String,
    about: Option<String>,
    end: Option<AnyElement>,
    selected: bool,
    dimmed: bool,
}

fn line(
    entry: Line,
    cx: &mut Context<AppModel>,
    pick: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    let selector = entry.id.clone();
    let v4 = profiles::active().is_v4();
    let profile_dimmed = entry.dimmed && !v4;
    div()
        .id(SharedString::from(entry.id.clone()))
        .child(crate::steady::mark(entry.id))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .mx(px(-7.0))
        .px(px(7.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .row_corners()
        .border_1()
        .border_color(if profile_dimmed {
            theme::border().into()
        } else {
            gpui::transparent_black()
        })
        .when(profile_dimmed, |row| row.border_dashed().bg(theme::bg()))
        .focus_visible(move |style| {
            if v4 {
                style.border_color(theme::accent())
            } else {
                style
                    .border_2()
                    .border_color(theme::accent())
                    .px(px(6.0))
                    .py(px(4.0))
            }
        })
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .hover(|style| style.bg(theme::hover_bg()))
        .when(entry.selected, |line| line.bg(theme::accent_soft()))
        .on_click(cx.listener(move |model, _, _, cx| pick(model, cx)))
        .children(entry.mark)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .when(profile_dimmed, |title| {
                            title.text_color(theme::text_subtle())
                        })
                        .child(entry.title),
                )
                .children(entry.about.map(|about| {
                    div()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(about)
                })),
        )
        .children(entry.end)
        .into_any_element()
}

fn took(text: String) -> AnyElement {
    div()
        .flex_shrink_0()
        .font_family(theme::code_font())
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(text)
        .into_any_element()
}

fn mark(id: String, state: State) -> AnyElement {
    state_mark(id, mark_of(state), px(13.0))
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

// ------------------------------------------------------------------ what waits

/// Its place in the queue of the project and what it waits for.
fn queue_words(model: &AppModel, run: &str, cx: &gpui::App) -> Option<String> {
    let known = model.pulsations.read(cx);
    let queue = &known.coordination.as_ref()?.queue;
    let place = queue.iter().position(|place| place.pulsation_id == run)?;
    let why = match queue[place].blocking_reason.as_deref() {
        Some("waiting_for_base") => "waits for the base before it",
        Some("waiting_for_user") => "waits for you",
        Some("needs_review" | "legacy_owner_selection") => "waits for the review of the base",
        Some("publishing") => "waits for the publications to be checked",
        _ => "waits for its turn",
    };
    Some(match place {
        0 => format!("First in the queue, {why}"),
        place => format!("{} before it in the queue, {why}", place),
    })
}

/// Who waits for the developer in a run, and since when.
pub(crate) fn waiting_words(run: &Run, now: Ms) -> Option<String> {
    use ikore_core::persistence_service::WaitFor;
    run.agents().find_map(|agent| {
        let wait = agent.waits.iter().find(|wait| {
            wait.end_ms.is_none() && matches!(wait.wait, WaitFor::Review | WaitFor::Answer)
        })?;
        let what = if wait.wait == WaitFor::Review {
            "your review"
        } else {
            "your answer"
        };
        let since = duration(now - wait.start_ms);
        Some(format!("{} waits for {what} for {since}.", agent.name))
    })
}

/// What may be decided about a run that waits: the same choices as its card (`N163`), with the
/// same confirmations.
pub(crate) fn waiting_buttons(
    model: &AppModel,
    run: &str,
    place: &'static str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let item = model.needs_you.waiting().find(|item| {
        item.run
            .as_ref()
            .is_some_and(|waiting| waiting.execution_id == run)
    });
    let mut row = div().flex().flex_wrap().gap(px(6.0));
    if let Some(item) = item {
        let busy = model.needs_you.is_busy(&item.id);
        for choice in words::choices(item).into_iter().take(3) {
            let id = item.id.clone();
            let picked = choice.clone();
            row = row.child(small_btn(
                format!("pulse-need-{place}:{}", choice.slug),
                choice.label.clone(),
                choice.variant,
                !busy,
                cx,
                move |model, window, cx| {
                    // What asks for words or a confirmation is asked on the card.
                    if picked.confirm.is_some() || matches!(picked.act, Act::Write(_)) {
                        model.open_needs_you(Some(id.clone()), cx);
                    }
                    model.choose_need(&id, picked.clone(), window, cx);
                },
            ));
        }
        return row.into_any_element();
    }
    let own = model
        .pulsations
        .read(cx)
        .pulsations
        .iter()
        .any(|pulsation| pulsation.id == run);
    if model.pulsations_v4.demo {
        let id = run.to_owned();
        row = row.child(small_btn(
            format!("pulse-need-{place}:approve"),
            "Approve",
            ButtonVariant::Primary,
            true,
            cx,
            move |model, _, cx| model.approve_in_demo(&id, cx),
        ));
    }
    // The tab of the review is where the checkpoint is.
    if (own || model.pulsations_v4.demo) && place != "sheet" {
        let id = run.to_owned();
        row = row.child(small_btn(
            format!("pulse-need-{place}:open"),
            "Open the checkpoint",
            ButtonVariant::Secondary,
            true,
            cx,
            move |model, _, cx| {
                model.pulsations_v4.agent = None;
                model.select_sheet_tab(SheetTab::Review, cx);
                model.go_in_pulsations(Level::Inside(id.clone()), cx);
            },
        ));
    }
    row.into_any_element()
}

/// The next step, when there is one: what a run waits for (`UF9`).
fn next_step(
    model: &AppModel,
    run: &Run,
    place: &'static str,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let words = waiting_words(run, model.pulsations_v4.now())?;
    Some(
        section("Next step")
            .debug_selector(|| "pulse-next-step".into())
            .child(
                div()
                    .pl(px(11.0))
                    .border_l_2()
                    .border_color(theme::needs())
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .child(format!("{}: {words}", run.label())),
                    )
                    .child(waiting_buttons(model, &run.data.id, place, cx)),
            )
            .into_any_element(),
    )
}

// ------------------------------------------------------------------ every pulsation

fn all(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.pulsations_v4;
    let pulses = &state.pulses;
    let now = state.now();
    model.open_project_id(cx)?;
    let project = model.open_project_name(cx);
    let project = project.unwrap_or_else(|| "this project".into());
    if pulses.runs.is_empty() {
        // The stage says it and offers how to begin.
        let nothing = meta("No run in the last 30 days");
        let title = format!("What ran in {project}");
        return state
            .read
            .is_some()
            .then(|| head(project, None, title, vec![nothing], Vec::new()));
    }
    let branch = state
        .filter
        .branch
        .clone()
        .unwrap_or_else(|| "every branch".into());
    let week = now - 7 * DAY;
    let recent: Vec<&Pulse> = pulses
        .pulses
        .iter()
        .filter(|pulse| pulse.start > week && pulses.passes(pulse, &state.filter))
        .collect();
    let failed = recent.iter().filter(|p| p.state == State::Failed).count();
    let runs: usize = recent.iter().map(|pulse| pulse.runs.len()).sum();
    let plural = |many: usize, one: &str| {
        if many == 1 {
            format!("1 {one}")
        } else {
            format!("{many} {one}s")
        }
    };
    let mut meta_line = vec![
        meta(format!("{} in 7 days", plural(recent.len(), "pulsation"))),
        meta(plural(runs, "run")),
    ];
    if failed > 0 {
        meta_line.push(
            div()
                .text_color(theme::danger())
                .child(format!("{failed} failed"))
                .into_any_element(),
        );
    }
    let mut column = div().flex().flex_col().child(head(
        format!("{project} · {branch}"),
        None,
        format!("What ran in {project}"),
        meta_line,
        vec![action(
            "compose-task-batch",
            Icon::ListTodo,
            "Start from tasks",
            cx,
            |model, _, cx| model.forge_action(crate::forge::ForgeAction::OpenBacklog, cx),
        )],
    ));
    let waiting = pulses
        .runs
        .iter()
        .filter(|run| run.data.end_ms.is_none())
        .filter(|run| waiting_words(run, now).is_some())
        .min_by_key(|run| run.data.start_ms);
    column = column.children(waiting.and_then(|run| next_step(model, run, "first", cx)));

    let mut open: Vec<&Pulse> = pulses.pulses.iter().filter(|p| p.end.is_none()).collect();
    open.sort_by_key(|pulse| (pulse.state, pulse.start));
    let mut live = aside_section("Now", Some(count(open.len())));
    if open.is_empty() {
        live = live.child(
            div()
                .text_size(px(12.5))
                .text_color(theme::text_subtle())
                .child("Nothing runs."),
        );
    }
    for pulse in open.into_iter().take(6) {
        let lines = pulses.lines_at(pulse, now);
        let about = lines.into_iter().min_by_key(|(state, _)| *state);
        let root = pulses.runs[pulse.root].data.id.clone();
        live = live.child(line(
            Line {
                id: format!("pulse-now:{root}"),
                mark: Some(mark(format!("pulse-now-{root}"), pulse.state)),
                title: pulses.pulse_label(pulse),
                about: queue_words(model, &root, cx).or(about.map(|(_, text)| text)),
                end: Some(took(duration(now - pulse.start))),
                selected: false,
                dimmed: false,
            },
            cx,
            move |model, cx| model.go_in_pulsations(Level::Pulse(root.clone()), cx),
        ));
    }
    column = column.child(live);

    let shown = {
        let mut lanes = state.shown_lanes();
        lanes.extend(
            (0..pulses.lanes.len()).filter(|lane| state.hidden.contains(&pulses.lanes[*lane].id)),
        );
        lanes.sort_unstable();
        lanes
    };
    let mut list = aside_section(
        "Pipelines",
        Some(info_tip(
            "pulse-pipelines",
            "Click a pipeline to compare its last runs side by side. The eye hides its lane.",
        )),
    );
    for lane in &shown {
        let known = &pulses.lanes[*lane];
        let runs = pulses.runs_of_lane(*lane).count();
        let bad = pulses
            .runs_of_lane(*lane)
            .filter(|run| run.state() == State::Failed)
            .count();
        let mut about = plural(runs, "run");
        if bad > 0 {
            about.push_str(&format!(" · {bad} failed"));
        }
        let hidden = state.hidden.contains(&known.id);
        let (id, toggled) = (known.id.clone(), known.id.clone());
        let v4 = profiles::active().is_v4();
        let eye = div()
            .id(SharedString::from(format!("pulse-hide:{}", known.id)))
            .debug_selector({
                let selector = format!("pulse-hide:{}", known.id);
                move || selector.clone()
            })
            .tab_index(0)
            .flex_shrink_0()
            .size(px(20.0))
            .rounded(px(5.0))
            .control_corners()
            .flex()
            .items_center()
            .justify_center()
            .when(v4, |btn| {
                btn.opacity(if hidden { 0.45 } else { 0.8 })
                    .hover(|style| style.bg(theme::surface_hover()).opacity(1.0))
                    .focus_visible(|style| style.bg(theme::surface_hover()))
            })
            .when(!v4, |btn| {
                btn.border_1()
                    .border_color(gpui::transparent_black())
                    .hover(|style| style.bg(theme::surface_hover()))
                    .focus_visible(|style| {
                        style
                            .bg(theme::surface_hover())
                            .border_2()
                            .border_color(theme::accent())
                    })
            })
            .tooltip(text_tooltip(if hidden {
                "Show its lane"
            } else {
                "Hide its lane"
            }))
            .on_click(cx.listener(move |model, _, _, cx| {
                cx.stop_propagation();
                let hidden = &mut model.pulsations_v4.hidden;
                if !hidden.remove(&toggled) {
                    hidden.insert(toggled.clone());
                }
                cx.notify();
            }))
            .child(icon(
                if hidden { Icon::Ban } else { Icon::Eye },
                px(12.0),
                if hidden && !v4 {
                    theme::text_subtle()
                } else {
                    theme::text_muted()
                },
            ));
        list = list.child(
            div()
                .when(hidden && v4, |entry| {
                    entry.opacity(hidden_pipeline_opacity())
                })
                .child(line(
                    Line {
                        id: format!("pulse-pipeline:{}", known.id),
                        mark: None,
                        title: known.name.clone(),
                        about: Some(about),
                        end: Some(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(spark(model, *lane))
                                .child(eye)
                                .into_any_element(),
                        ),
                        selected: false,
                        dimmed: hidden,
                    },
                    cx,
                    move |model, cx| model.go_in_pulsations(Level::Grid(id.clone()), cx),
                )),
        );
    }
    column = column.child(list);

    let mut states = section("Show");
    let mut chips = div().flex().flex_wrap().gap(px(5.0));
    for each in [
        State::Running,
        State::NeedsYou,
        State::WaitingQuota,
        State::Failed,
        State::Cancelled,
        State::Done,
    ] {
        let many = pulses.pulses.iter().filter(|p| p.state == each).count();
        let on = state.filter.states.contains(&each);
        if many == 0 && !on {
            continue;
        }
        let selector = format!("pulse-state:{}", each.words().replace(' ', "-"));
        let v4 = profiles::active().is_v4();
        chips = chips.child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .h(px(24.0))
                .rounded_full()
                .when(v4, |chip| {
                    chip.px(px(8.0))
                        .focus_visible(|style| style.bg(theme::hover_bg()))
                })
                .when(!v4, |chip| {
                    chip.border_1()
                        .border_color(if on {
                            theme::accent()
                        } else {
                            theme::border_strong()
                        })
                        .control_space(8.0, 0.0, theme::accent())
                })
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(if on {
                    theme::accent()
                } else {
                    theme::text_muted()
                })
                .when(on, |chip| chip.bg(theme::accent_soft()))
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover_bg()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    let states = &mut model.pulsations_v4.filter.states;
                    if let Some(known) = states.iter().position(|known| *known == each) {
                        states.remove(known);
                    } else {
                        states.push(each);
                    }
                    cx.notify();
                }))
                .child(div().size(px(6.0)).rounded_full().bg(ink_of(each)))
                .child(each.words())
                .child(count(many)),
        );
    }
    states = states.child(chips);
    column = column.child(states).child(
        aside_section(
            "How to read the lanes",
            Some(info_tip(
                "pulse-legend",
                "A failure is lower because fewer agents took part. A wait that passed keeps \
                 its dashes and loses its colour. Purple is one agent asking another.",
            )),
        )
        .child(legend()),
    );
    if pulses.truncated {
        column = column.child(
            div()
                .px(px(14.0))
                .py(px(9.0))
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child("There are older runs than the ones shown here."),
        );
    }
    Some(column.into_any_element())
}

/// The last runs of a pipeline as a line of little pulses.
fn spark(model: &AppModel, lane: usize) -> AnyElement {
    let pulses = &model.pulsations_v4.pulses;
    let mut last: Vec<(u32, State, bool)> = pulses
        .runs_of_lane(lane)
        .rev()
        .take(SPARKS)
        .map(|run| (run.height(), run.state(), run.data.end_ms.is_none()))
        .collect();
    last.reverse();
    canvas(
        |_, _, _| (),
        move |area, _, window, cx| {
            let mut pen = Pen::new(window, cx, area);
            let (width, base) = (
                f32::from(area.size.width),
                f32::from(area.size.height) - 2.0,
            );
            let step = (width - 6.0) / (SPARKS - 1) as f32;
            let left = width - 3.0 - step * last.len().saturating_sub(1) as f32;
            for (index, (height, state, open)) in last.iter().enumerate() {
                let x = left + index as f32 * step;
                let color = match state {
                    State::Failed => theme::danger(),
                    state if *open => ink_of(*state),
                    _ => faded(theme::text_muted(), 0.9),
                };
                let top = base - 3.0 - (*height as f32).min(7.0) * 1.7;
                pen.stroke(&[[x - 2.0, base], [x, top], [x + 2.0, base]], 1.2, color);
            }
            pen.stroke(
                &[[0.0, base + 0.5], [width, base + 0.5]],
                1.0,
                theme::border_strong(),
            );
            pen.strokes();
        },
    )
    .w(px(78.0))
    .h(px(20.0))
    .flex_shrink_0()
    .into_any_element()
}

/// A pulse with what each part of it says.
fn legend() -> AnyElement {
    let word = |text: &'static str| {
        div()
            .text_size(px(11.0))
            .text_color(theme::text_muted())
            .child(text)
    };
    let chip = |state: State, text: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .size(px(7.0))
                    .rounded_full()
                    .bg(ink_of(state))
                    .flex_shrink_0(),
            )
            .child(word(text))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .relative()
                .h(px(72.0))
                .child(
                    canvas(
                        |_, _, _| (),
                        |area, _, window, cx| {
                            use crate::pipelines_v4::world::Rect;
                            let mut pen = Pen::new(window, cx, area);
                            let base = 52.0;
                            let quiet = faded(theme::text_muted(), 0.5);
                            pen.level(4.0, 288.0, base, 1.0, quiet);
                            let steps = [
                                (30.0, 48.0, 7.0),
                                (48.0, 66.0, 14.0),
                                (66.0, 96.0, 28.0),
                                (96.0, 122.0, 36.0),
                            ];
                            let mut before = 0.0;
                            for (from, to, height) in steps {
                                pen.fill(
                                    Rect::new(from, base - height, to - from, height),
                                    faded(theme::text(), 0.08),
                                );
                                pen.level(from, to, base - height, 1.3, theme::text());
                                pen.upright(from, base - before, base - height, 1.3, theme::text());
                                before = height;
                            }
                            pen.upright(122.0, base - before, base, 1.3, theme::text());
                            pen.level(30.0, 122.0, 60.0, 1.0, theme::text_subtle());
                            pen.upright(130.0, base, base - 36.0, 1.0, theme::text_subtle());
                            // One that waits for the developer.
                            pen.upright(196.0, base, base - 14.0, 1.3, theme::text());
                            pen.level(196.0, 220.0, base - 14.0, 1.3, theme::text());
                            pen.dashes(220.0, 262.0, base - 14.0, 1.6, theme::needs(), 4.0, 3.0);
                            pen.disc([264.0, base - 14.0], 3.4, theme::needs());
                            pen.strokes();
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(word("how long").absolute().left(px(52.0)).top(px(60.0)))
                .child(word("agents").absolute().left(px(136.0)).top(px(26.0)))
                .child(
                    word("waits for you")
                        .absolute()
                        .left(px(206.0))
                        .top(px(18.0))
                        .text_color(theme::words(theme::needs())),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(10.0))
                .child(chip(State::Running, "runs"))
                .child(chip(State::NeedsYou, "waits for you"))
                .child(chip(State::WaitingQuota, "waits for quota"))
                .child(chip(State::Failed, "failed"))
                .child(chip(State::Cancelled, "stopped")),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ one pulsation

fn length_words(start: Ms, end: Option<Ms>, now: Ms) -> String {
    match end {
        Some(end) => format!("{} · {}", when(start, now), duration(end - start)),
        None => format!("{} · for {}", when(start, now), duration(now - start)),
    }
}

fn trips(model: &AppModel, live: bool, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let mut trips = vec![
        action(
            "pulse-to-canvas",
            Icon::Workflow,
            if live { "See it live" } else { "On the canvas" },
            cx,
            |model, window, cx| model.see_on_canvas(window, cx),
        ),
        action(
            "pulse-to-logs",
            Icon::ScrollText,
            "Logs",
            cx,
            |model, window, cx| model.see_in_logs(window, cx),
        ),
    ];
    let lane = model.pulsations_v4.run().map(|run| {
        model.pulsations_v4.pulses.runs[run]
            .data
            .pipeline_id
            .clone()
    });
    if let Some(lane) = lane {
        trips.push(action(
            "pulse-to-grid",
            Icon::Grid,
            "Compare",
            cx,
            move |model, _, cx| model.go_in_pulsations(Level::Grid(lane.clone()), cx),
        ));
    }
    trips
}

fn pulse_tab(model: &AppModel, index: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pulsations_v4;
    let pulses = &state.pulses;
    let pulse = &pulses.pulses[index];
    let now = state.now();
    let root = &pulses.runs[pulse.root];
    let mut about = vec![state_chip(pulse.state)];
    about.extend(
        pulses
            .branch_of(pulse)
            .map(|branch| meta(branch.to_owned())),
    );
    about.push(meta(length_words(pulse.start, pulse.end, now)));
    about.push(meta(tokens(pulses.tokens_of(pulse))));
    let mut actions = vec![action(
        "pulse-play",
        Icon::Play,
        "Replay",
        cx,
        |model, _, cx| model.toggle_replay(cx),
    )];
    actions.extend(trips(model, pulse.end.is_none(), cx));
    let kind = match &root.data.title {
        Some(title) => title.clone(),
        None => format!("Pulsation started by {}", root.trigger_words()),
    };
    let mut column = div().flex().flex_col().child(head(
        kind,
        Some(pulse.state),
        pulses.pulse_label(pulse),
        about,
        actions,
    ));
    for run in pulse.runs.iter().map(|run| &pulses.runs[*run]) {
        column = column.children(next_step(model, run, "pulse", cx));
    }
    let at = state.replay.at(now);
    let story = pulses.pulse_story(pulse);
    column = column.child(
        section(if state.replay.live {
            "Now"
        } else {
            "At this moment of the replay"
        })
        .debug_selector(|| "pulse-panel-moment".into())
        .text_size(px(12.5))
        .children(moment_lines(model, pulse, &story, at, now)),
    );
    let mut path = aside_section("The path", Some(count(pulse.runs.len())));
    for run in &pulse.runs {
        path = path.child(run_line(model, *run, now, cx));
    }
    column = column.child(path);
    let whole = (pulse.end.unwrap_or(now) - pulse.start).max(MINUTE);
    let mut spent = section("Where the time went");
    for part in pulses.where_time_went(pulse, now) {
        let share = (part.time as f32 / whole as f32).clamp(0.02, 1.0);
        spent = spent.child(
            div()
                .py(px(2.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .text_size(px(12.5))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.0))
                        .child(div().min_w_0().truncate().child(part.label))
                        .child(took(duration(part.time))),
                )
                .child(
                    div()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(if profiles::active().is_v4() {
                            theme::border()
                        } else {
                            theme::rail_marker_bg()
                        })
                        .overflow_hidden()
                        .child(div().h_full().w(gpui::relative(share)).rounded_full().bg(
                            if part.waiting {
                                theme::needs()
                            } else {
                                theme::text_muted()
                            },
                        )),
                ),
        );
    }
    column.child(spent).into_any_element()
}

/// A run of the chain, with its place in it and how it began.
fn run_line(model: &AppModel, index: usize, now: Ms, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pulsations_v4;
    let run = &state.pulses.runs[index];
    let id = run.data.id.clone();
    let shown = if run.data.end_ms.is_none() {
        run.state_at(now)
    } else {
        run.state()
    };
    let about = match (&run.data.origin, run.parent) {
        (Some(origin), Some(parent)) => {
            let from = &state.pulses.runs[parent];
            let who = origin
                .agent_id
                .as_deref()
                .and_then(|agent| from.agent(agent))
                .map(|agent| agent.name.clone());
            match (origin.kind, who) {
                (RunLinkKind::Consultation, Some(who)) => match run.answers() {
                    Some(asked) => format!("{who} asked {asked}"),
                    None => format!("a question of {who}"),
                },
                (RunLinkKind::Call, Some(who)) => {
                    format!("called by {who}, and answered")
                }
                (RunLinkKind::Call, None) => "called, and answered".into(),
                _ => format!("started by {}", from.data.pipeline_name),
            }
        }
        _ => format!("started by {}", run.trigger_words()),
    };
    let number = div()
        .flex_shrink_0()
        .size(px(19.0))
        .rounded_full()
        .border_1()
        .border_color(theme::border_strong())
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme::code_font())
        .text_size(px(11.0))
        .text_color(theme::text_muted())
        .child(run.order.to_string());
    line(
        Line {
            id: format!("pulse-run:{id}"),
            mark: Some(number.into_any_element()),
            title: run.label(),
            about: Some(about),
            end: Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(mark(format!("pulse-run-{id}"), shown))
                    .child(took(duration(run.end_or(now) - run.data.start_ms)))
                    .into_any_element(),
            ),
            selected: state.level == Level::Inside(id.clone()),
            dimmed: false,
        },
        cx,
        move |model, cx| {
            model.pulsations_v4.agent = None;
            model.go_in_pulsations(Level::Inside(id.clone()), cx);
        },
    )
}

// ------------------------------------------------------------------ one run

fn run_tab(model: &AppModel, index: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pulsations_v4;
    let run = &state.pulses.runs[index];
    let now = state.now();
    let shown = if run.data.end_ms.is_none() {
        run.state_at(now)
    } else {
        run.state()
    };
    let mut about = vec![state_chip(shown)];
    about.extend(run.data.branch.clone().map(meta));
    about.push(meta(length_words(run.data.start_ms, run.data.end_ms, now)));
    about.push(meta(tokens(run.tokens())));
    about.extend(queue_words(model, &run.data.id, cx).map(meta));
    // ADR-036 M3: what it did is signed.
    let signed = model
        .pulsations
        .read(cx)
        .details
        .iter()
        .any(|detail| detail.attested && detail.pulsation_id == run.data.id);
    if signed {
        about.push(crate::attestation_view::attested_badge());
    }
    let chain = state.pulses.pulse_of(index).runs.len();
    let kind = match &run.data.title {
        Some(title) => title.clone(),
        None if chain > 1 => format!("{} of {chain} in the chain", run.order),
        None => format!("Started by {}", run.trigger_words()),
    };
    let live = run.data.end_ms.is_none();
    let mut actions = trips(model, live, cx);
    let subject = (run.data.id.clone(), run.label());
    actions.push(action(
        "pulse-ask-companion",
        Icon::MessageSquare,
        "Ask the Companion",
        cx,
        move |model, window, cx| {
            model.ask_companion_about_run(Some(subject.clone()), window, cx);
        },
    ));
    if live {
        let id = run.data.id.clone();
        actions.push(
            small_btn(
                "pulse-stop",
                "Stop…",
                ButtonVariant::Secondary,
                true,
                cx,
                move |model, _, cx| model.ask_to_stop_run(&id, cx),
            )
            .text_color(theme::danger())
            .into_any_element(),
        );
    }
    let mut column = div()
        .flex()
        .flex_col()
        .child(head(kind, Some(shown), run.label(), about, actions))
        .children(next_step(model, run, "run", cx));
    let mut agents = section("Agents");
    for agent in &run.data.agents {
        let id = agent.agent_id.clone();
        let state_now = agent_at(agent, now);
        let end = if agent.action {
            took("app".into())
        } else {
            took(duration(worked(agent, now)))
        };
        agents = agents.child(line(
            Line {
                id: format!("pulse-agent:{id}"),
                mark: Some(mark(format!("pulse-agent-{id}"), state_now)),
                title: agent.name.clone(),
                about: Some(
                    agent
                        .summary
                        .clone()
                        .unwrap_or_else(|| readable_id(&agent.agent_id)),
                ),
                end: Some(end),
                selected: state.agent.as_ref() == Some(&id),
                dimmed: false,
            },
            cx,
            move |model, cx| model.select_pulse_agent(Some(id.clone()), cx),
        ));
    }
    column = column.child(agents);
    if run.parent.is_some() || !run.children.is_empty() {
        let mut links = section("Connections");
        for other in run.parent.iter().chain(&run.children) {
            links = links.child(run_line(model, *other, now, cx));
        }
        column = column.child(links);
    }
    column.into_any_element()
}

// ------------------------------------------------------------------ one agent

fn agent_tab(model: &AppModel, index: usize, id: &str, cx: &mut Context<AppModel>) -> AnyElement {
    use ikore_core::persistence_service::{TurnEnd, WaitFor};
    let state = &model.pulsations_v4;
    let run = &state.pulses.runs[index];
    let now = state.now();
    let Some(agent) = run.agent(id) else {
        return div()
            .flex()
            .flex_col()
            .child(head(
                run.label(),
                Some(State::Idle),
                readable_id(id),
                vec![meta("It has not had its turn in this run")],
                Vec::new(),
            ))
            .into_any_element();
    };
    let shown = agent_at(agent, now);
    let mut about = vec![state_chip(shown), meta(duration(worked(agent, now)))];
    if !agent.action {
        about.push(meta(tokens(agent.tokens)));
    }
    let kind = [Some(readable_id(id)), agent.model.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let mut actions = Vec::new();
    if !agent.action {
        actions.push(action(
            "pulse-agent-logs",
            Icon::ScrollText,
            "Logs",
            cx,
            |model, window, cx| model.see_in_logs(window, cx),
        ));
        actions.push(action(
            "pulse-agent-canvas",
            Icon::Workflow,
            "On the canvas",
            cx,
            |model, window, cx| model.see_on_canvas(window, cx),
        ));
        actions.push(action(
            "pulse-agent-terminal",
            Icon::Terminal,
            "Terminal",
            cx,
            |model, window, cx| model.see_terminal(window, cx),
        ));
    }
    let mut column =
        div()
            .flex()
            .flex_col()
            .child(head(kind, Some(shown), agent.name.clone(), about, actions));
    let said = agent
        .error
        .clone()
        .filter(|_| shown == State::Failed)
        .or_else(|| agent.summary.clone());
    if let Some(said) = said {
        column = column.child(
            section("What it did").child(
                div()
                    .text_size(px(13.0))
                    .when(shown == State::Failed, |text| {
                        text.text_color(theme::danger())
                    })
                    .child(said),
            ),
        );
    }
    let fact = |name: String, tone: gpui::Rgba, time: String| {
        div()
            .py(px(3.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.5))
            .child(div().flex_shrink_0().size(px(6.0)).rounded_full().bg(tone))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(took(time))
    };
    let until = |end: Option<Ms>| end.map_or_else(|| "now".to_owned(), clock);
    let mut turns = section(if agent.turns.len() == 1 {
        "Its turn"
    } else {
        "Its turns"
    });
    for turn in &agent.turns {
        let tone = match turn.end {
            TurnEnd::Failed => theme::danger(),
            TurnEnd::Cancelled => theme::gray(),
            TurnEnd::Running => theme::running(),
            TurnEnd::Done => role_color(id),
        };
        let end = turn.end_ms.unwrap_or(now);
        turns = turns.child(fact(
            format!("{} – {}", clock(turn.start_ms), until(turn.end_ms)),
            tone,
            duration(end - turn.start_ms),
        ));
    }
    for wait in &agent.waits {
        let (what, tone) = match wait.wait {
            WaitFor::Review => ("Waited for your review", theme::needs()),
            WaitFor::Answer => ("Waited for your answer", theme::needs()),
            WaitFor::Quota => ("Waited for the quota", theme::warning()),
            WaitFor::Call => ("Waited for an answer", theme::purple()),
        };
        turns = turns.child(fact(
            format!("{what}, {} – {}", clock(wait.start_ms), until(wait.end_ms)),
            tone,
            duration(wait.end_ms.unwrap_or(now) - wait.start_ms),
        ));
    }
    column = column.child(turns);
    // Who it asked, and what came back (`F28-Q74`).
    let mut asked = section("What it asked");
    let mut any = false;
    for child in &run.children {
        let other = &state.pulses.runs[*child];
        let Some(origin) = &other.data.origin else {
            continue;
        };
        if origin.agent_id.as_deref() == Some(id) && origin.kind != RunLinkKind::Emit {
            any = true;
            asked = asked.child(run_line(model, *child, now, cx));
        }
    }
    if any {
        column = column.child(asked);
    }
    if !agent.artifacts.is_empty() {
        let mut handed = section("What it handed on");
        let at = last_end(agent).map_or_else(String::new, clock);
        for artifact in &agent.artifacts {
            handed = handed.child(
                div()
                    .py(px(3.0))
                    .flex()
                    .justify_between()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(theme::code_font())
                            .child(artifact.clone()),
                    )
                    .child(took(at.clone())),
            );
        }
        column = column.child(handed);
    }
    column.into_any_element()
}

impl AppModel {
    /// The demonstration has no host to answer to: the approval only makes its pulse go on.
    pub(crate) fn approve_in_demo(&mut self, run: &str, cx: &mut Context<Self>) {
        let state = &mut self.pulsations_v4;
        let now = state.now();
        let Some(mut history) = state.read.clone().filter(|_| state.demo) else {
            return;
        };
        if super::demo::approve(&mut history, run, now) {
            state.replay.follow();
            self.take_pulse_history(history, cx);
            super::demo_review::decided(self, cx);
        }
    }
}
