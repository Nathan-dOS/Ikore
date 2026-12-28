//! The journey of a creation (`N193`, `N232`, `N257`): six steps, one at a time and all of them
//! open to a click, with the sheet filling beside them. This file is its frame: the bar, the step
//! on screen, what stops it and the line where a reason is written.

use std::time::Instant;

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, canvas, div, prelude::*, px};
use ikore_core::persistence_service::CreationReading;

use super::Asking;
use super::acts::Act;
use super::steps::{self, Halt, Standing};
use super::view::{BAR, back, button, note, sidled};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::icons::Icon;
use crate::needs_you::words::count;
use crate::theme;
use crate::widgets::{ButtonVariant, StateMark, icon, state_mark, text_tooltip};

/// What is read before a decision never gets wider than a page of text.
pub(crate) const READING: f32 = 700.0;
const SHEET: f32 = 326.0;
const SHEET_NARROW: f32 = 268.0;
const MARGIN: f32 = 26.0;

pub(crate) fn title(model: &AppModel) -> String {
    let state = &model.forge_v4;
    state
        .current()
        .and_then(|read| {
            let brief = read.view.brief.as_ref();
            brief
                .map(|(_, brief)| brief.title.clone())
                .filter(|title| !title.trim().is_empty())
                .or_else(|| {
                    let card = state.desk.card(&read.view.feature_id)?;
                    Some(card.title.clone())
                })
        })
        .unwrap_or_else(|| "New feature".into())
}

pub(crate) fn journey(model: &AppModel, at: Instant, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.forge_v4;
    let read = state.current();
    let room = f32::from(state.frame.get().size.width);
    let whole = state.whole && read.is_some();
    // The sheet stays beside the step while there is room to read both.
    // In Ready the whole of it is on the page already.
    let beside = !whole && state.journey.at != steps::READY && (room <= 1.0 || room >= 720.0);
    // It gives up some of its width before the step gets too narrow to read.
    let sheet = if room <= 1.0 {
        SHEET
    } else {
        (room * 0.34).clamp(SHEET_NARROW, SHEET)
    };
    let frame = state.step_frame.clone();
    div()
        .size_full()
        .flex()
        .flex_col()
        .debug_selector(|| "forge-journey".into())
        .child(bar(model, read, room, cx))
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .relative()
                        .child(
                            canvas(move |area, _, _| frame.set(area), |_, _, _, _| {})
                                .absolute()
                                .size_full(),
                        )
                        .child(
                            div()
                                .id("forge-step-scroll")
                                .debug_selector(|| "forge-step-scroll".into())
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&state.step_scroll)
                                .flex()
                                .flex_col()
                                .items_center()
                                .child(sidled(
                                    model,
                                    column(model).child(if whole {
                                        super::folio::whole(model, at, cx)
                                    } else {
                                        step(model, read, at, cx)
                                    }),
                                    at,
                                )),
                        ),
                )
                .when(beside, |body| {
                    body.child(super::folio::sheet(model, read, sheet, at, cx))
                }),
        )
        .into_any_element()
}

/// The column of the step has a width of its own: a text measured by a maximum is measured wrong.
fn column(model: &AppModel) -> Div {
    let room = f32::from(model.forge_v4.step_frame.get().size.width);
    div()
        .flex_shrink_0()
        .map(|column| {
            if room > 1.0 {
                column.w(px(room.min(READING + MARGIN * 2.0)))
            } else {
                column.w_full()
            }
        })
        .px(px(MARGIN))
        .pt(px(20.0))
        .pb(px(56.0))
        .flex()
        .flex_col()
}

fn step(
    model: &AppModel,
    read: Option<&CreationReading>,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.forge_v4;
    let Some(read) = read else {
        return super::talk::talk(model, None, cx);
    };
    let standing = Standing::of(read);
    let mut body = div().flex().flex_col();
    if state.journey.from_ready && state.journey.at != steps::READY {
        body = body.child(div().pb(px(12.0)).flex().child(back(
            "forge-back-ready",
            "Back to Ready",
            cx,
            |model, cx| model.go_to_step(steps::READY, cx),
        )));
    }
    if state.journey.at == standing.step || standing.stopped {
        body = body.children(halted(model, read, &standing, cx));
    }
    let content = match state.journey.at {
        steps::CONVERSATION => super::talk::talk(model, Some(read), cx),
        steps::PLAN => super::plan::plan(model, read, at, cx),
        steps::ASSESSMENT => match &state.journey.rupture {
            Some(rupture) => super::rupture::page(model, read, rupture, at, cx),
            None => super::weigh::assessment(model, read, at, cx),
        },
        steps::DEPENDENCIES => super::weigh::dependencies(model, read, at, cx),
        steps::WAVE => super::weigh::wave(model, read, cx),
        _ => super::weigh::ready(model, read, cx),
    };
    body.child(content)
}

// ------------------------------------------------------------------ the bar

fn bar(
    model: &AppModel,
    read: Option<&CreationReading>,
    room: f32,
    cx: &mut Context<AppModel>,
) -> Div {
    let standing = read.map(Standing::of);
    // The names of the steps give way before the bar is cut.
    let named = room <= 1.0 || room > 900.0;
    let about = match (&standing, read) {
        (Some(standing), Some(read)) => {
            format!("Create feature #{} · {}", read.number, standing.words())
        }
        _ => "nothing is created until you send the first words".into(),
    };
    div()
        .flex_shrink_0()
        .h(px(BAR + 6.0))
        .px(px(14.0))
        .divider(Side::Bottom)
        .bg(theme::surface())
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(back("forge-journey-back", "Deliveries", cx, |model, cx| {
            model.leave_in_forge(cx);
        }))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.5))
                        .line_height(px(18.0))
                        .font_weight(theme::strong())
                        .child(title(model)),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(11.5))
                        .line_height(px(15.0))
                        .text_color(theme::text_subtle())
                        .child(about),
                ),
        )
        .child(step_bar(model, read, standing.as_ref(), named, cx))
        .child(modes(model, read.is_some(), cx))
}

fn step_bar(
    model: &AppModel,
    read: Option<&CreationReading>,
    standing: Option<&Standing>,
    named: bool,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.forge_v4;
    let sure = read.map_or([false; 6], |read| {
        steps::settled_by_agent(read, &state.desk)
    });
    let mut line = div().flex_shrink_0().flex().items_center();
    for (index, name) in steps::NAMES.into_iter().enumerate() {
        let done = standing.is_some_and(|standing| standing.done[index]);
        let here = !state.whole && state.journey.at == index;
        let settled = sure[index] && !done;
        let ink = if here {
            theme::text()
        } else if done {
            theme::text_muted()
        } else {
            theme::text_subtle()
        };
        if index > 0 {
            line = line.child(div().w(px(if named { 10.0 } else { 14.0 })).h(px(1.5)).bg(
                if done || standing.is_some_and(|s| s.step >= index) {
                    theme::mix(theme::accent(), theme::border_strong(), 0.5)
                } else {
                    theme::border_strong()
                },
            ));
        }
        let selector = format!("forge-step:{index}");
        let tip = if settled {
            format!("{name}. An agent settled it with confidence: you only check it.")
        } else {
            name.to_owned()
        };
        line = line.child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .h(px(28.0))
                .px(px(if named { 6.0 } else { 3.0 }))
                .rounded(px(7.0))
                .control_corners()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .text_color(theme::words(ink))
                .when(here, |step| step.font_weight(FontWeight::MEDIUM))
                .when(read.is_some(), |step| {
                    step.cursor_pointer()
                        .hover(|style| style.bg(theme::hover_bg()))
                        .on_click(cx.listener(move |model, _, _, cx| model.go_to_step(index, cx)))
                })
                .focus_visible(|style| style.bg(theme::hover_bg()))
                .tooltip(text_tooltip(tip))
                .child(knot(index, done, here))
                .when(named || here, |step| step.child(name))
                .when(settled, |step| {
                    step.child(div().size(px(6.0)).rounded_full().bg(theme::purple()))
                }),
        );
    }
    line
}

/// The node of a step, as the choices of a sheet hang from their line.
fn knot(index: usize, done: bool, here: bool) -> Div {
    let node = div()
        .flex_shrink_0()
        .size(px(17.0))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme::code_font())
        .text_size(px(10.5));
    if done {
        return node
            .bg(theme::mix(theme::success(), theme::surface(), 0.2))
            .child(icon(Icon::Check, px(11.0), theme::success()));
    }
    if here {
        return node
            .bg(theme::accent())
            .text_color(theme::on_accent())
            .child((index + 1).to_string());
    }
    node.border_1()
        .border_color(theme::border_strong())
        .text_color(theme::text_subtle())
        .child((index + 1).to_string())
}

fn modes(model: &AppModel, begun: bool, cx: &mut Context<AppModel>) -> Div {
    let whole = model.forge_v4.whole;
    let mode =
        |id: &'static str, glyph: Icon, tip: &'static str, to: bool, cx: &mut Context<AppModel>| {
            let on = whole == to;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .tab_index(0)
                .size(px(24.0))
                .rounded(px(6.0))
                .control_corners()
                .flex()
                .items_center()
                .justify_center()
                .when(on, |mode| {
                    if crate::appearance::profiles::active().is_v4() {
                        mode.bg(theme::surface_hover())
                    } else {
                        mode.bg(theme::accent_soft())
                    }
                })
                .when(!begun, |mode| mode.opacity(0.45))
                .when(begun, |mode| {
                    mode.cursor_pointer()
                        .hover(|style| style.bg(theme::hover_bg()))
                        .on_click(cx.listener(move |model, _, _, cx| model.set_whole_sheet(to, cx)))
                })
                .focus_visible(|style| {
                    if crate::appearance::profiles::active().is_v4() {
                        style.bg(theme::hover_bg())
                    } else {
                        style
                            .bg(theme::accent_soft())
                            .border_2()
                            .border_color(theme::accent())
                    }
                })
                .tooltip(text_tooltip(tip))
                .child(icon(
                    glyph,
                    px(14.0),
                    if on {
                        theme::text()
                    } else {
                        theme::text_muted()
                    },
                ))
        };
    div()
        .flex_shrink_0()
        .flex()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(8.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .child(mode(
            "forge-mode:steps",
            Icon::Route,
            "Step by step",
            false,
            cx,
        ))
        .child(mode(
            "forge-mode:whole",
            Icon::FileText,
            "Full sheet: everything on one page. The app remembers the choice.",
            true,
            cx,
        ))
}

// ------------------------------------------------------------------ pieces of every step

pub(crate) fn heading(name: impl Into<SharedString>, lead: impl Into<SharedString>) -> Div {
    div()
        .pb(px(16.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(18.0))
                .line_height(px(24.0))
                .font_weight(theme::strong())
                .child(name.into()),
        )
        .child(note(lead))
}

pub(crate) fn group(name: impl Into<SharedString>, about: Option<AnyElement>) -> Div {
    div()
        .pt(px(18.0))
        .pb(px(8.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::text_muted())
        .child(name.into())
        .children(about)
}

/// The end of a step: what goes on from here, and why not yet.
pub(crate) fn ending(buttons: Vec<AnyElement>, why: Option<String>) -> Div {
    div()
        .pt(px(20.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .children(buttons),
        )
        .children(why.map(note))
}

/// An agent works: who, on what, and for how long. The step is not empty while it waits (`N257`).
pub(crate) fn working(
    model: &AppModel,
    read: &CreationReading,
    ids: &[&str],
    lines: &[&'static str],
) -> Div {
    let now = model.forge_v4.now();
    let rows = ids.iter().zip(lines).filter_map(|(id, line)| {
        let agent = read.agents.iter().find(|agent| agent.id == *id)?;
        let running = agent.status == "running";
        let finished = matches!(agent.status.as_str(), "completed" | "reused");
        let since = agent
            .started_at
            .as_deref()
            .filter(|_| running)
            .and_then(super::desk::ms)
            .map(|since| crate::pulsations_v4::history::duration(now - since));
        Some(
            div()
                .h(px(40.0))
                .px(px(14.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .text_size(px(13.0))
                .child(state_mark(
                    format!("forge-working:{id}"),
                    if running {
                        StateMark::Running
                    } else if finished {
                        StateMark::Done
                    } else {
                        StateMark::Queued
                    },
                    px(14.0),
                ))
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::MEDIUM)
                        .child(agent.name.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::text_muted())
                        .child(*line),
                )
                .children(since.map(super::view::mono)),
        )
    });
    super::view::surface()
        .debug_selector(|| "forge-working".into())
        .children(
            rows.enumerate()
                .map(|(index, row)| row.when(index > 0, |row| row.divider(Side::Top))),
        )
        .child(
            div()
                .px(px(14.0))
                .py(px(10.0))
                .divider(Side::Top)
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child("You can leave: it goes on by itself, and calls you when it needs you."),
        )
}

/// The one line where a reason or a change is written, with what it does.
#[allow(clippy::too_many_arguments)]
pub(crate) fn ask_line(
    model: &AppModel,
    asks: impl Into<SharedString>,
    go: &'static str,
    optional: bool,
    cx: &mut Context<AppModel>,
    act: impl Fn(&mut AppModel, String, &mut Context<AppModel>) + 'static,
) -> Div {
    let state = &model.forge_v4;
    let ready = (optional || !model.asked_words(cx).is_empty()) && state.busy.is_none();
    state.answers(std::rc::Rc::new(act), optional);
    div()
        .debug_selector(|| "forge-ask".into())
        .pt(px(8.0))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(asks.into()),
        )
        .children(state.field.clone())
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(button(
                    "forge-ask-go",
                    None,
                    go,
                    ButtonVariant::Secondary,
                    ready,
                    cx,
                    |model, _, cx| model.answer_asked(cx),
                ))
                .child(button(
                    "forge-ask-cancel",
                    None,
                    "Cancel",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| {
                        model.forge_v4.asking = None;
                        cx.notify();
                    },
                )),
        )
}

// ------------------------------------------------------------------ what stops it

/// The bar over a step that does not go on by itself: the rounds are over, the balance is spent,
/// the plan could not be written, or the developer stopped it.
fn halted(
    model: &AppModel,
    read: &CreationReading,
    standing: &Standing,
    cx: &mut Context<AppModel>,
) -> Option<Div> {
    let free = model.forge_v4.busy.is_none();
    let creation = read.view.id.clone();
    if standing.stopped {
        let feature = read.view.feature_id.clone();
        // A correction begins again on its delivery; anything else is a new creation.
        let again = match &read.correction {
            Some(missing) => Act::Correct {
                revision: model
                    .forge_v4
                    .desk
                    .card(&feature)
                    .map_or(0, |card| card.revision),
                missing: missing.iter().map(|each| each.id.clone()).collect(),
                feature,
            },
            None => Act::BeginAgain {
                feature,
                text: read.seed.clone(),
            },
        };
        let correction = read.correction.is_some();
        return Some(
            pause_bar(
                theme::text_subtle(),
                Icon::Pause,
                "This creation was stopped".into(),
                vec!["What was written stays here to read.".into()],
                vec![
                    button(
                        "forge-begin-again",
                        Some(Icon::RotateCw),
                        "Begin again",
                        ButtonVariant::Primary,
                        free,
                        cx,
                        move |model, _, cx| model.do_in_forge(again.clone(), cx),
                    )
                    .into_any_element(),
                    button(
                        "forge-archive-stopped",
                        None,
                        "Archive the feature",
                        ButtonVariant::Ghost,
                        // The delivery that was being corrected stays under review.
                        free && !correction,
                        cx,
                        |model, window, cx| model.ask_in_forge(Asking::Archive, window, cx),
                    )
                    .into_any_element(),
                ],
            )
            .when(model.forge_v4.asking == Some(Asking::Archive), |bar| {
                bar.child(super::weigh::archive_line(model, read, cx))
            }),
        );
    }
    let stop = {
        let creation = creation.clone();
        button(
            "forge-stop",
            None,
            "Stop",
            ButtonVariant::Ghost,
            free,
            cx,
            move |model, _, cx| {
                model.do_in_forge(
                    Act::Stop {
                        creation: creation.clone(),
                    },
                    cx,
                );
            },
        )
        .into_any_element()
    };
    Some(match standing.halt? {
        Halt::Rounds => {
            let pause = read.pause.as_ref()?;
            let who = read
                .agents
                .iter()
                .find(|agent| agent.id == pause.agent_id)
                .map_or("The agent", |agent| agent.name.as_str());
            let by_prumo = pause.reason.as_deref() == Some("reviewer_rejected");
            let (execution, agent) = (read.view.execution_id.clone(), pause.agent_id.clone());
            let mut buttons = vec![
                button(
                    "forge-more-round",
                    Some(Icon::RotateCw),
                    "One more round",
                    ButtonVariant::Primary,
                    free,
                    cx,
                    move |model, _, cx| {
                        model.do_in_forge(
                            Act::MoreRound {
                                execution: execution.clone(),
                                agent: agent.clone(),
                            },
                            cx,
                        );
                    },
                )
                .into_any_element(),
            ];
            if by_prumo {
                let creation = creation.clone();
                buttons.push(
                    button(
                        "forge-with-warnings",
                        None,
                        "Continue with warnings",
                        ButtonVariant::Secondary,
                        free,
                        cx,
                        move |model, _, cx| {
                            model.do_in_forge(
                                Act::WithWarnings {
                                    creation: creation.clone(),
                                },
                                cx,
                            );
                        },
                    )
                    .into_any_element(),
                );
            }
            buttons.push(stop);
            let (lines, error) = steps::trouble(read);
            pause_bar(
                theme::needs(),
                Icon::PauseCircle,
                if by_prumo {
                    "The plan did not pass Prumo".into()
                } else if error {
                    format!("{who} stopped on an error")
                } else {
                    format!("{who} still fails after the automatic rounds")
                },
                lines,
                buttons,
            )
        }
        Halt::Balance => {
            let creation = creation.clone();
            pause_bar(
                theme::warning(),
                Icon::Clock,
                "This creation spent its balance".into(),
                vec![format!(
                    "{} tokens and {} of work. A little more adds 100k tokens and 15 minutes.",
                    super::view::amount(read.view.spent_tokens),
                    crate::pulsations_v4::history::duration(read.spent_ms),
                )],
                vec![
                    button(
                        "forge-more-balance",
                        None,
                        "A little more",
                        ButtonVariant::Primary,
                        free,
                        cx,
                        move |model, _, cx| {
                            model.do_in_forge(
                                Act::MoreBalance {
                                    creation: creation.clone(),
                                },
                                cx,
                            );
                        },
                    )
                    .into_any_element(),
                    stop,
                ],
            )
        }
        Halt::Publication => pause_bar(
            theme::warning(),
            Icon::TriangleAlert,
            "The approved plan could not be written".into(),
            vec!["A file on disk is in its way. Settle it, and finish the creation again.".into()],
            Vec::new(),
        ),
        halt @ (Halt::Paused | Halt::Interrupted) => {
            let execution = read.view.execution_id.clone();
            pause_bar(
                theme::text_subtle(),
                Icon::Pause,
                if halt == Halt::Paused {
                    "This creation is paused".into()
                } else {
                    "The app closed while an agent worked".into()
                },
                if halt == Halt::Paused {
                    Vec::new()
                } else {
                    vec!["Nothing that was written is lost. Its turn runs again.".into()]
                },
                vec![
                    button(
                        "forge-resume",
                        Some(Icon::Play),
                        "Resume",
                        ButtonVariant::Primary,
                        free,
                        cx,
                        move |model, _, cx| {
                            model.do_in_forge(
                                Act::Resume {
                                    execution: execution.clone(),
                                },
                                cx,
                            );
                        },
                    )
                    .into_any_element(),
                    stop,
                ],
            )
        }
    })
}

/// What stopped, in the words of the pipelines: a mark in its colour, what happened and the ways
/// out (`N218`).
pub(crate) fn pause_bar(
    tone: gpui::Rgba,
    glyph: Icon,
    what: String,
    lines: Vec<String>,
    buttons: Vec<AnyElement>,
) -> Div {
    let more = lines.len().saturating_sub(4);
    div().pb(px(18.0)).child(
        super::view::surface()
            .debug_selector(|| "forge-pause".into())
            .relative()
            .px(px(16.0))
            .py(px(12.0))
            .gap(px(8.0))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(12.0))
                    .bottom(px(12.0))
                    .w(px(2.5))
                    .rounded_r(px(2.0))
                    .bg(tone),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .text_size(px(13.5))
                    .font_weight(theme::strong())
                    .child(icon(glyph, px(15.0), tone))
                    .child(what),
            )
            .children(lines.into_iter().take(4).map(|line| {
                div()
                    .pl(px(24.0))
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .text_color(theme::text_muted())
                    .child(line)
            }))
            .when(more > 0, |bar| {
                bar.child(
                    div()
                        .pl(px(24.0))
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(format!("and {}", count(more, "more point", "more points"))),
                )
            })
            .when(!buttons.is_empty(), |bar| {
                bar.child(
                    div()
                        .pt(px(3.0))
                        .pl(px(24.0))
                        .flex()
                        .gap(px(7.0))
                        .children(buttons),
                )
            }),
    )
}

/// A step the creation has not reached yet says what comes before it.
pub(crate) fn not_yet(
    name: &'static str,
    words: &'static str,
    standing: &Standing,
    cx: &mut Context<AppModel>,
) -> Div {
    let to = standing.step;
    heading(name, words).child(div().pt(px(12.0)).flex().child(button(
        "forge-to-current",
        None,
        format!("Go to {}", steps::NAMES[to]),
        ButtonVariant::Secondary,
        true,
        cx,
        move |model, _, cx| model.go_to_step(to, cx),
    )))
}

/// The line that asks what to change, for a step that is already done.
pub(crate) fn change_step(
    model: &AppModel,
    read: &CreationReading,
    index: usize,
    asks: &'static str,
    cx: &mut Context<AppModel>,
) -> Option<Div> {
    if model.forge_v4.asking != Some(Asking::Change(index)) {
        return None;
    }
    let creation = read.view.id.clone();
    let step = match index {
        steps::CONVERSATION => ikore_core::persistence_service::CreationStep::Conversation,
        steps::PLAN => ikore_core::persistence_service::CreationStep::Plan,
        _ => ikore_core::persistence_service::CreationStep::Assessment,
    };
    Some(ask_line(
        model,
        asks,
        "Send",
        false,
        cx,
        move |model, note, cx| {
            model.do_in_forge(
                Act::Change {
                    creation: creation.clone(),
                    step,
                    note,
                    settles: None,
                },
                cx,
            );
        },
    ))
}
