//! The tabs under the drawing of a run (`N190`): the history that follows the replay, and the
//! review, the preparation, the artifacts and the report the app already had.

use gpui::{AnyElement, Context, FontWeight, SharedString, div, prelude::*, px};
use ikore_core::persistence_service::{AgentWait, WaitFor};

use super::history::{MomentKind, Ms, Run, State, agent_at, duration, tokens, worked};
use super::panel::waiting_buttons;
use super::stage::current_moment;
use super::timeline::{clock, when};
use super::view::{mark_of, state_chip};
use super::{Level, SheetTab};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::appearance::profiles;
use crate::icons::Icon;
use crate::pipelines_v4::blocks::{readable_id, role_color, role_of};
use crate::theme;
use crate::widgets::{small_icon_button, state_mark};

/// Lines longer than this are hard to read, however wide the window is.
const READING: f32 = 900.0;

pub(crate) fn sheet(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.pulsations_v4;
    let Level::Inside(id) = &state.level else {
        return None;
    };
    let index = state.pulses.run_by_id(id)?;
    let run = &state.pulses.runs[index];
    let own = model.inside_implementation(cx);
    let tab = state.sheet_tab;
    let full = state.sheet_full;
    // It comes up as the pipeline opens, and goes with it.
    let arrived = state.turn.as_ref().map_or(1.0, |turn| {
        let part = turn.part(std::time::Instant::now());
        match turn.kind {
            super::stage::Move::Enter => crate::motion::ease_page((part * 1.33).min(1.0)),
            _ => 1.0,
        }
    });
    let height = state.sheet_height();
    let count = state.pulses.story(index).len();
    let pending = own && model.pulsations.read(cx).hitl.expected_checkpoint.is_some();
    let preparation_pending = own
        && model
            .pulsations
            .read(cx)
            .detail()
            .is_some_and(|detail| detail.questions.is_some() || detail.description_editable);
    let waits = run.state_at(state.now()) == State::NeedsYou || pending;
    let tabs = SheetTab::ALL.map(|each| {
        let selected = each == tab;
        let (selector, name) = match each {
            SheetTab::History => ("pulsation-history", "History".to_owned()),
            SheetTab::Review => ("pulsation-review", "Review".to_owned()),
            SheetTab::Preparation => ("pulsation-preparation", "Preparation".to_owned()),
            SheetTab::Artifacts => ("pulsation-artifacts", "Artifacts".to_owned()),
            SheetTab::Report => ("pulsation-overview", "Report".to_owned()),
        };
        let dot = match each {
            SheetTab::Review => waits,
            SheetTab::Preparation => preparation_pending,
            _ => false,
        };
        div()
            .id(selector)
            .debug_selector(move || selector.into())
            .tab_index(0)
            .h_full()
            .px(px(10.0))
            .border_b_2()
            .border_color(if selected {
                theme::accent().into()
            } else {
                gpui::transparent_black()
            })
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .text_color(if selected {
                theme::text()
            } else {
                theme::text_muted()
            })
            .hover(|style| style.text_color(theme::text()))
            .focus_visible(move |style| {
                style
                    .bg(if profiles::active().is_v4() {
                        theme::hover_bg()
                    } else {
                        theme::accent_soft()
                    })
                    .border_color(if selected {
                        theme::text()
                    } else {
                        theme::accent()
                    })
            })
            .on_click(cx.listener(move |model, _, _, cx| model.select_sheet_tab(each, cx)))
            .child(name)
            .when(each == SheetTab::History, |tab| {
                tab.child(
                    div()
                        .font_family(theme::code_font())
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(count.to_string()),
                )
            })
            .when(dot, |tab| {
                tab.child(div().size(px(7.0)).rounded_full().bg(theme::needs()))
            })
    });
    // The demonstration has no host behind it: of the panels of the app, only the review that waits
    // has something to show there.
    let panels = own && (!state.demo || (tab == SheetTab::Review && pending));
    let body = match tab {
        SheetTab::History => history(model, index, cx),
        _ if panels => crate::pulsations_view::section_panel(model, tab, cx),
        SheetTab::Review => page(review(model, run, cx)),
        SheetTab::Preparation => page(preparation(model, run)),
        SheetTab::Artifacts => page(artifacts(model, run)),
        SheetTab::Report => page(report(model, run)),
    };
    let v4 = profiles::active().is_v4();
    Some(
        div()
            .id("pulse-sheet")
            .debug_selector(|| "pulse-sheet".into())
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(-height * (1.0 - arrived)))
            .h(px(height))
            .occlude()
            .bg(theme::surface())
            .when(v4, |sheet| {
                sheet.border_t_1().border_color(theme::border_strong())
            })
            .when(!v4, |sheet| sheet.divider(Side::Top))
            .flex()
            .flex_col()
            .child(
                div()
                    .id("pulsation-section-tabs")
                    .debug_selector(|| "pulsation-section-tabs".into())
                    .flex_shrink_0()
                    .h(px(36.0))
                    .pl(px(8.0))
                    .pr(px(6.0))
                    .divider(Side::Bottom)
                    .text_size(px(12.5))
                    .flex()
                    .items_center()
                    .children(tabs)
                    .child(div().flex_1())
                    // A window without room for the drawing has none to give back.
                    .children((full || !state.sheet_fills()).then(|| {
                        small_icon_button(
                            "pulse-sheet-size",
                            if full {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronUp
                            },
                            if full {
                                "Show the drawing again"
                            } else {
                                "Give the tabs the whole screen"
                            },
                            true,
                            cx,
                            |model, _, cx| model.toggle_sheet_size(cx),
                        )
                    })),
            )
            .child(
                div()
                    .debug_selector(|| "pulsation-section-body".into())
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(body),
            )
            .into_any_element(),
    )
}

/// A scrolled column with a width that can be read.
fn page(content: AnyElement) -> AnyElement {
    div()
        .id("pulsation-section-scroll")
        .debug_selector(|| "pulsation-section-scroll".into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(16.0))
        .pt(px(10.0))
        // The last line can always be read over the Companion's button.
        .pb(px(48.0))
        .child(div().max_w(px(READING)).child(content))
        .into_any_element()
}

fn quiet(text: impl Into<SharedString>) -> AnyElement {
    div()
        .py(px(6.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .child(text.into())
        .into_any_element()
}

fn heading(text: &'static str) -> AnyElement {
    div()
        .pt(px(8.0))
        .pb(px(4.0))
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::text_muted())
        .child(text)
        .into_any_element()
}

/// A row between hairlines: a name, what it says and a number.
fn row(first: AnyElement, middle: AnyElement, last: AnyElement) -> AnyElement {
    div()
        .min_h(px(30.0))
        .py(px(5.0))
        .divider(Side::Bottom)
        .flex()
        .items_center()
        .gap(px(12.0))
        .text_size(px(12.5))
        .child(div().w(px(190.0)).flex_shrink_0().child(first))
        .child(div().flex_1().min_w_0().child(middle))
        .child(div().flex_shrink_0().child(last))
        .into_any_element()
}

fn agent_name(id: &str, name: &str, aside: Option<String>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(7.0))
        .child(
            div()
                .flex_shrink_0()
                .size(px(8.0))
                .rounded(px(2.0))
                .bg(role_color(id)),
        )
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::MEDIUM)
                .child(name.to_owned()),
        )
        .children(aside.map(|aside| {
            div()
                .min_w_0()
                .truncate()
                .text_color(theme::text_subtle())
                .child(aside)
        }))
        .into_any_element()
}

fn number(text: String) -> AnyElement {
    div()
        .font_family(theme::code_font())
        .text_size(px(11.5))
        .text_color(theme::text_muted())
        .child(text)
        .into_any_element()
}

// ------------------------------------------------------------------ the history

/// Opacity of future replay moments: v4 fades them, profiles keep full opacity and switch to
/// approved `text_subtle()` + muted avatar tokens.
pub(crate) fn future_moment_opacity() -> f32 {
    if profiles::active().is_v4() {
        0.36
    } else {
        1.0
    }
}

pub(crate) fn moment_avatar_colors(
    yours: bool,
    agent_id: Option<&str>,
    future: bool,
) -> (gpui::Rgba, gpui::Rgba) {
    let v4 = profiles::active().is_v4();
    if v4 {
        let color = match (yours, agent_id) {
            (true, _) => theme::accent(),
            (false, Some(id)) => role_color(id),
            (false, None) => theme::border_strong(),
        };
        return (color, theme::surface());
    }
    if future {
        (theme::surface_raised(), theme::text_subtle())
    } else if yours {
        (theme::accent(), theme::on_accent())
    } else if let Some(id) = agent_id {
        let role = role_of(id);
        (theme::agent_soft_color(role), theme::agent_words(role))
    } else {
        (theme::surface_raised(), theme::text_muted())
    }
}

fn history(model: &AppModel, index: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.pulsations_v4;
    let run = &state.pulses.runs[index];
    let story = state.pulses.story(index);
    let at = state.replay.at(state.now());
    let current = current_moment(&story, at);
    let v4 = profiles::active().is_v4();
    let rows: Vec<AnyElement> = story
        .iter()
        .enumerate()
        .map(|(place, moment)| {
            let agent = moment.agent.as_deref().and_then(|id| run.agent(id));
            let yours = matches!(moment.kind, MomentKind::You);
            let future = current.is_none_or(|current| place > current);
            let letter = match (yours, agent) {
                (true, _) => "✓".to_owned(),
                (false, Some(agent)) => agent
                    .name
                    .chars()
                    .next()
                    .map(String::from)
                    .unwrap_or_default(),
                (false, None) => "·".to_owned(),
            };
            let ink = if future && !v4 {
                theme::text_subtle()
            } else {
                match moment.kind {
                    MomentKind::Failed => theme::danger(),
                    _ => theme::text(),
                }
            };
            let (avatar_bg, avatar_ink) =
                moment_avatar_colors(yours, agent.map(|agent| agent.agent_id.as_str()), future);
            let when_it_was = moment.at;
            let selector = format!("pulse-moment:{place}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .max_w(px(READING))
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(7.0))
                .row_corners()
                .flex()
                .items_start()
                .gap(px(10.0))
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover_bg()))
                .when(current == Some(place), |row| row.bg(theme::accent_soft()))
                // What had not happened at this moment of the replay.
                .when(future && v4, |row| row.opacity(future_moment_opacity()))
                .on_click(cx.listener(move |model, _, _, cx| model.seek_replay(when_it_was, cx)))
                .child(
                    div()
                        .w(px(40.0))
                        .pt(px(2.0))
                        .flex_shrink_0()
                        .font_family(theme::code_font())
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(clock(moment.at)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .size(px(20.0))
                        .rounded_full()
                        .bg(avatar_bg)
                        .when(future && !v4, |dot| {
                            dot.border_1().border_color(theme::border_strong())
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(avatar_ink)
                        .child(letter),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pt(px(1.0))
                        .text_size(px(12.5))
                        .text_color(ink)
                        .child(moment.text.clone())
                        .children(agent.filter(|agent| !agent.action).map(|agent| {
                            div()
                                .text_size(px(11.5))
                                .text_color(theme::text_subtle())
                                .child(readable_id(&agent.agent_id))
                        })),
                )
                .into_any_element()
        })
        .collect();
    let open = run.data.end_ms.is_none();
    div()
        .id("pulsation-section-scroll")
        .debug_selector(|| "pulsation-section-scroll".into())
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&state.history_scroll)
        .px(px(8.0))
        .py(px(8.0))
        .children(rows)
        .when(open, |list| {
            list.child(
                div()
                    .pl(px(78.0))
                    .py(px(4.0))
                    .text_size(px(11.5))
                    .text_color(theme::text_subtle())
                    .child("The history goes on while the run does."),
            )
        })
        .into_any_element()
}

// ------------------------------------------------------------------ a pipeline that is a file

fn review(model: &AppModel, run: &Run, cx: &mut Context<AppModel>) -> AnyElement {
    let now = model.pulsations_v4.now();
    let mut column = div().flex().flex_col();
    let mut any = false;
    let open = |wait: &&AgentWait| {
        wait.end_ms.is_none() && matches!(wait.wait, WaitFor::Review | WaitFor::Answer)
    };
    let waiting = run
        .agents()
        .find_map(|agent| Some((agent, agent.waits.iter().find(open)?)));
    if let Some((agent, wait)) = waiting {
        any = true;
        let what = if wait.wait == WaitFor::Review {
            "asks for your review"
        } else {
            "asks for your answer"
        };
        let since = format!(
            "Waiting since {}, for {}",
            clock(wait.start_ms),
            duration(now - wait.start_ms)
        );
        column = column
            .child(
                div()
                    .my(px(6.0))
                    .pl(px(14.0))
                    .border_l_2()
                    .border_color(theme::needs())
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme::words(theme::needs()))
                            .child(since),
                    )
                    .child(
                        div()
                            .pt(px(2.0))
                            .text_size(px(15.0))
                            .font_weight(theme::strong())
                            .child(format!("{} {what}", agent.name)),
                    )
                    .children(agent.summary.clone().map(|said| {
                        div()
                            .pt(px(2.0))
                            .text_size(px(13.0))
                            .text_color(theme::text_muted())
                            .child(said)
                    }))
                    .child(div().pt(px(10.0)).child(waiting_buttons(
                        model,
                        &run.data.id,
                        "sheet",
                        cx,
                    ))),
            )
            .child(heading("What it goes over"));
        for before in run
            .agents()
            .filter(|before| before.agent_id != agent.agent_id && before.summary.is_some())
        {
            column = column.child(row(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(state_mark(
                        format!("review-{}", before.agent_id),
                        mark_of(agent_at(before, now)),
                        px(12.0),
                    ))
                    .child(agent_name(
                        &before.agent_id,
                        &before.name,
                        Some(readable_id(&before.agent_id)),
                    ))
                    .into_any_element(),
                div()
                    .truncate()
                    .text_color(theme::text_muted())
                    .child(before.summary.clone().unwrap_or_default())
                    .into_any_element(),
                number(before.artifacts.join(", ")),
            ));
        }
    }
    for agent in run.agents() {
        for wait in &agent.waits {
            let (Some(end), true) = (
                wait.end_ms,
                matches!(wait.wait, WaitFor::Review | WaitFor::Answer),
            ) else {
                continue;
            };
            any = true;
            let what = if wait.wait == WaitFor::Review {
                "Its checkpoint was decided"
            } else {
                "Its question was answered"
            };
            column = column.child(row(
                agent_name(&agent.agent_id, &agent.name, None),
                div()
                    .text_color(theme::text_muted())
                    .child(format!("{what} at {}", when(end, now)))
                    .into_any_element(),
                number(format!("waited {}", duration(end - wait.start_ms))),
            ));
        }
    }
    if !any {
        column = column.child(quiet(format!(
            "Nothing to review in this run: {} did not stop for you.",
            run.data.pipeline_name
        )));
    }
    column.into_any_element()
}

fn preparation(model: &AppModel, run: &Run) -> AnyElement {
    let state = &model.pulsations_v4;
    let from = run.parent.map(|parent| state.pulses.runs[parent].label());
    let started = match from {
        Some(from) => format!("Started by {from}"),
        None => format!("Started by {}", run.trigger_words()),
    };
    let mut column = div()
        .flex()
        .flex_col()
        .child(heading("What it is about"))
        .child(
            div()
                .pb(px(4.0))
                .text_size(px(13.0))
                .child(run.data.title.clone().unwrap_or_else(|| started.clone())),
        )
        .when(run.data.title.is_some(), |column| {
            column.child(quiet(started))
        });
    let Some(file) = state.files.get(&run.data.id) else {
        return column.into_any_element();
    };
    column = column.child(heading("What each agent may do"));
    for agent in &file.agents {
        let id = agent.id.as_str();
        if !run.data.roster.is_empty() && !run.data.roster.iter().any(|known| known == id) {
            continue;
        }
        let allowed = &agent.permissions;
        let mut may: Vec<String> = Vec::new();
        let folders = &allowed.write_files.folders;
        if !folders.is_empty() {
            may.push(format!("writes {}", folders.join(", ")));
        }
        if !allowed.run_commands.is_empty() {
            let commands: Vec<String> = allowed
                .run_commands
                .iter()
                .map(|command| {
                    std::iter::once(command.executable.clone())
                        .chain(command.args.iter().cloned())
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            may.push(format!("runs {}", commands.join(", ")));
        }
        if !allowed.consult_agents.is_empty() {
            let asks: Vec<String> = allowed
                .consult_agents
                .iter()
                .map(|asked| {
                    run.agent(asked.as_str())
                        .map_or_else(|| readable_id(asked.as_str()), |agent| agent.name.clone())
                })
                .collect();
            may.push(format!("may ask {}", asks.join(", ")));
        }
        let may = if may.is_empty() {
            "only reads".to_owned()
        } else {
            may.join(" · ")
        };
        let (name, role) = crate::pipelines_v4::blocks::agent_title(agent);
        column = column.child(row(
            agent_name(id, &name, role),
            div()
                .text_color(theme::text_muted())
                .child(may)
                .into_any_element(),
            number(crate::pipelines_v4::blocks::model_label(agent)),
        ));
    }
    column.into_any_element()
}

fn artifacts(model: &AppModel, run: &Run) -> AnyElement {
    let outputs = model.pulsations_v4.outputs.get(&run.data.id);
    let said = |id: &str| {
        outputs
            .and_then(|outputs| outputs.iter().rfind(|(agent, _)| agent == id))
            .and_then(|(_, text)| {
                let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
                Some(line.chars().take(240).collect::<String>())
            })
    };
    let mut column = div().flex().flex_col();
    let mut any = false;
    for agent in run.agents() {
        let words = said(&agent.agent_id).or_else(|| agent.summary.clone());
        for artifact in &agent.artifacts {
            any = true;
            let at = super::history::last_end(agent).map_or_else(|| "now".into(), clock);
            column = column.child(row(
                div()
                    .truncate()
                    .font_family(theme::code_font())
                    .text_size(px(12.0))
                    .child(artifact.clone())
                    .into_any_element(),
                div()
                    .flex()
                    .gap(px(10.0))
                    .child(agent_name(&agent.agent_id, &agent.name, None))
                    .children(words.clone().map(|words| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::text_muted())
                            .child(words)
                    }))
                    .into_any_element(),
                number(at),
            ));
        }
    }
    if !any {
        column = column.child(quiet(if run.data.end_ms.is_none() {
            "No artifact yet. The agents hand them on as they finish."
        } else {
            "This run handed no artifact on."
        }));
    }
    column.into_any_element()
}

fn report(model: &AppModel, run: &Run) -> AnyElement {
    let now = model.pulsations_v4.now();
    let mut column = div()
        .flex()
        .flex_col()
        .child(heading("Time and tokens of each agent"));
    for agent in &run.data.agents {
        let state = agent_at(agent, now);
        let said = agent
            .error
            .clone()
            .filter(|_| state == State::Failed)
            .or_else(|| agent.summary.clone())
            .unwrap_or_default();
        let used = if agent.action {
            String::new()
        } else {
            tokens(agent.tokens)
        };
        column = column.child(row(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(state_mark(
                    format!("report-{}", agent.agent_id),
                    mark_of(state),
                    px(12.0),
                ))
                .child(agent_name(
                    &agent.agent_id,
                    &agent.name,
                    agent.model.clone(),
                ))
                .into_any_element(),
            div()
                .truncate()
                .text_color(theme::text_muted())
                .child(said)
                .into_any_element(),
            // The numbers stand in columns, so they are compared at a glance.
            div()
                .flex()
                .text_right()
                .child(
                    div()
                        .w(px(84.0))
                        .child(number(duration(worked(agent, now)))),
                )
                .child(div().w(px(126.0)).child(number(used)))
                .into_any_element(),
        ));
    }
    let length: Ms = run.end_or(now) - run.data.start_ms;
    column = column.child(
        div()
            .py(px(8.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_size(px(12.5))
            .child(state_chip(run.state()))
            .child(format!("{} in all", duration(length)))
            .child(
                div()
                    .text_color(theme::text_muted())
                    .child(tokens(run.tokens())),
            ),
    );
    if let Some(error) = &run.data.error {
        column = column.child(
            div()
                .text_size(px(12.5))
                .text_color(theme::danger())
                .child(error.clone()),
        );
    }
    column.into_any_element()
}
