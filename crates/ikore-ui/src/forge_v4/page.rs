//! The page of a delivery (`N232`, `R65`): how it goes in words, each criterion with its proof,
//! the tasks, the runs that worked on it and what it waits for. The line at the foot says what can
//! be done now, and only completes with every proof or with a reason (ADR-041).

use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};

use super::acts::Act;
use super::desk::{Card, CardState, Column, Criterion, Health, TaskRow, TaskState, ice_words};
use super::glide::{ENTERS, LEAVES};
use super::view::{
    PAD, back, button, health_words, light, line, meter, mono, note, run_mark, state_chip, surface,
    task_chip,
};
use super::{Asking, Tab};
use crate::app_model::AppModel;
use crate::home_v4::part;
use crate::icons::Icon;
use crate::motion::{ease_page, reduced_motion};
use crate::needs_you::words::count;
use crate::pulsations_v4::timeline::when;
use crate::theme;
use crate::widgets::{ButtonVariant, StateMark, icon, info_tip, state_mark};

pub(crate) fn page(
    model: &AppModel,
    id: &str,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.forge_v4;
    let desk = state.desk.clone();
    let Some(card) = desk.card(id) else {
        return super::view::quiet("This feature is not here any more.", None);
    };
    let tasks: Vec<&TaskRow> = desk
        .tasks
        .iter()
        .filter(|task| task.feature.as_ref().is_some_and(|(of, _, _)| of == id))
        .collect();
    // Another feature, by its dependencies, comes from the side (`5.3`).
    let (shift, shown) = match &state.turning {
        Some((since, Some(_))) if !reduced_motion() => {
            let gone = part(*since, Duration::ZERO, LEAVES, at);
            (-30.0 * gone, 1.0 - gone)
        }
        Some((since, None)) if !reduced_motion() => {
            let came = ease_page(part(*since, LEAVES, ENTERS, at));
            (30.0 * (1.0 - came), came)
        }
        _ => (0.0, 1.0),
    };
    let room = f32::from(state.frame.get().size.width);
    let narrow = room > 1.0 && room < 760.0;
    let left = div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .min_w_0()
        .child(criteria(model, card, at, cx))
        .child(task_list(model, card, &tasks, at, cx));
    let right = div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .min_w_0()
        .child(progress(card))
        .child(runs(model, card, cx))
        .child(links(card, cx));
    div()
        .size_full()
        .flex()
        .flex_col()
        .debug_selector(|| "forge-page".into())
        .child(
            div()
                .relative()
                .left(px(shift))
                .opacity(shown)
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(head(card, cx))
                .child(
                    div()
                        .id("forge-page-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .track_scroll(&state.page_scroll)
                        .px(px(18.0))
                        .py(px(16.0))
                        .child(if narrow {
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(16.0))
                                .child(left)
                                .child(right)
                        } else {
                            div()
                                .flex()
                                .items_start()
                                .gap(px(18.0))
                                .child(left.flex_1().flex_basis(px(0.0)).flex_grow_ratio(1.35))
                                .child(right.flex_1().flex_basis(px(0.0)))
                        }),
                ),
        )
        .child(foot(model, card, cx))
        .into_any_element()
}

/// `flex_grow` with a share, which GPUI only offers as one.
trait Share {
    fn flex_grow_ratio(self, share: f32) -> Self;
}

impl Share for Div {
    fn flex_grow_ratio(mut self, share: f32) -> Self {
        self.style().flex_grow = Some(share);
        self
    }
}

fn why(card: &Card) -> Option<String> {
    Some(match card.health? {
        Health::WaitsForYou if card.state == CardState::Review => {
            let left = card.unproven().count();
            if left == 0 {
                "Every criterion has its evidence: it can be completed.".into()
            } else {
                format!(
                    "{} without evidence.",
                    count(left, "criterion is", "criteria are")
                )
            }
        }
        Health::WaitsForYou => "Its run waits for your answer.".into(),
        Health::Blocked => format!(
            "It waits for {}.",
            card.waits
                .iter()
                .map(|(_, title)| title.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Health::Failing => "The last run failed. Its tasks are ready to go again.".into(),
        Health::OnTrack if card.state == CardState::Implementing => {
            "The run goes on; nothing waits for you.".into()
        }
        Health::OnTrack => return None,
    })
}

fn head(card: &Card, cx: &mut Context<AppModel>) -> Div {
    div()
        .flex_shrink_0()
        .px(px(18.0))
        .pt(px(12.0))
        .pb(px(13.0))
        .border_b_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(back("forge-page-back", "Deliveries", cx, |model, cx| {
                    model.leave_in_forge(cx);
                }))
                .child(div().flex_1())
                .child(state_chip(card.state))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme::text_muted())
                        .child(card.column.words()),
                )
                .children(card.ice.map(|ice| mono(format!("ICE {}", ice_words(ice))))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(19.0))
                        .line_height(px(25.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(card.title.clone()),
                )
                .children(card.health.map(health_words)),
        )
        .when(!card.summary.is_empty(), |head| {
            head.child(note(card.summary.clone()).max_w(px(760.0)))
        })
        .children(why(card).map(|why| {
            div()
                .text_size(px(12.5))
                .text_color(theme::text())
                .child(why)
        }))
}

/// One part of the page: a surface with its name on the first line.
fn section(name: &'static str, about: Option<String>) -> Div {
    surface().child(
        div()
            .flex_shrink_0()
            .h(px(38.0))
            .px(px(PAD))
            .flex()
            .items_center()
            .gap(px(9.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .children(about.map(mono)),
    )
}

fn empty(words: &'static str) -> Div {
    note(words)
        .px(px(PAD))
        .pb(px(12.0))
        .text_color(theme::text_subtle())
}

fn criteria(model: &AppModel, card: &Card, at: Instant, cx: &mut Context<AppModel>) -> Div {
    let about = (!card.criteria.is_empty())
        .then(|| format!("{} of {} with evidence", card.proven(), card.criteria.len()));
    section("Criteria", about)
        .when(card.criteria.is_empty(), |list| {
            list.child(empty("This feature has no acceptance criteria."))
        })
        .children(
            card.criteria
                .iter()
                .map(|each| criterion(model, card, each, at, cx)),
        )
}

fn criterion(
    model: &AppModel,
    card: &Card,
    each: &Criterion,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> Div {
    let key = format!("criterion:{}", each.id);
    let ask = card.state == CardState::Review && each.proof.is_none() && !each.asked;
    let (feature, revision, id) = (card.id.clone(), card.revision, each.id.clone());
    div()
        .relative()
        .border_t_1()
        .border_color(theme::border())
        .px(px(PAD))
        .py(px(10.0))
        .flex()
        .items_start()
        .gap(px(10.0))
        .children(light(model, &key, theme::success(), at))
        .child(div().pt(px(1.0)).child(icon(
            if each.proof.is_some() {
                Icon::CheckCircle
            } else {
                Icon::Target
            },
            px(15.0),
            if each.proof.is_some() {
                theme::success()
            } else {
                theme::amber()
            },
        )))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .line_height(px(19.0))
                        .child(each.text.clone()),
                )
                .child(match &each.proof {
                    Some(proof) => {
                        let run = proof.run.clone();
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(12.0))
                            .text_color(theme::text_muted())
                            .child(
                                div()
                                    .id(SharedString::from(format!("forge-proof:{}", each.id)))
                                    .debug_selector({
                                        let id = each.id.clone();
                                        move || format!("forge-proof:{id}")
                                    })
                                    .min_w_0()
                                    .truncate()
                                    .when(run.is_some(), |words| {
                                        words
                                            .tab_index(0)
                                            .cursor_pointer()
                                            .hover(|style| style.text_color(theme::accent()))
                                            .focus_visible(|style| {
                                                style.text_color(theme::accent())
                                            })
                                            .tooltip(super::view::whole_words(format!(
                                                "{}\nOpens the run in Logs.",
                                                proof.summary
                                            )))
                                            .on_click(cx.listener(move |model, _, _, cx| {
                                                if let Some(run) = &run {
                                                    model.see_run_in_logs(run, cx);
                                                }
                                            }))
                                    })
                                    .child(proof.summary.clone()),
                            )
                            .children(proof.run_words.clone().map(mono))
                    }
                    None => div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .text_size(px(12.0))
                        .text_color(theme::amber())
                        .child(if each.asked {
                            "evidence asked for · a ready task brings it"
                        } else if card.state == CardState::Implementing {
                            "no evidence yet · the run may still bring it"
                        } else {
                            "no evidence yet"
                        })
                        .when(ask, |row| {
                            row.child(
                                button(
                                    format!("forge-ask-proof:{}", each.id),
                                    None,
                                    "Request evidence",
                                    ButtonVariant::Ghost,
                                    model.forge_v4.busy.is_none(),
                                    cx,
                                    move |model, _, cx| {
                                        model.do_in_forge(
                                            Act::Evidence {
                                                feature: feature.clone(),
                                                revision,
                                                criterion: id.clone(),
                                            },
                                            cx,
                                        );
                                    },
                                )
                                .h(px(22.0)),
                            )
                        }),
                }),
        )
}

fn task_list(
    model: &AppModel,
    card: &Card,
    tasks: &[&TaskRow],
    at: Instant,
    cx: &mut Context<AppModel>,
) -> Div {
    let about = (!tasks.is_empty()).then(|| format!("{} of {} done", card.done, card.total));
    section("Tasks", about)
        .when(tasks.is_empty(), |list| {
            list.child(empty("No tasks: the plan of this feature has none."))
        })
        .children(tasks.iter().map(|task| {
            let id = task.id.clone();
            let selector = format!("forge-page-task:{}", task.id);
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .relative()
                .h(px(34.0))
                .px(px(PAD))
                .border_t_1()
                .border_color(theme::border())
                .flex()
                .items_center()
                .gap(px(10.0))
                .text_size(px(12.5))
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover_bg()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.forge_v4.task = Some(id.clone());
                    model.forge_v4.tab = Tab::Task;
                    cx.notify();
                }))
                .children(light(
                    model,
                    &format!("task:{}", task.id),
                    theme::success(),
                    at,
                ))
                .child(state_mark(
                    format!("forge-page-mark:{}", task.id),
                    match task.state {
                        TaskState::Done => StateMark::Done,
                        TaskState::Running => StateMark::Running,
                        TaskState::Ready => StateMark::Never,
                        TaskState::Queued => StateMark::Queued,
                    },
                    px(14.0),
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(task.title.clone()),
                )
                .when(task.state != TaskState::Done, |row| {
                    row.child(task_chip(task.state))
                })
        }))
}

fn progress(card: &Card) -> Div {
    let part = card.part_done();
    section("Progress", None).child(
        div()
            .px(px(PAD))
            .pb(px(13.0))
            .flex()
            .flex_col()
            .gap(px(9.0))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(24.0))
                            .line_height(px(28.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{:.0}%", part * 100.0)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(12.5))
                            .text_color(theme::text_muted())
                            .child(format!(
                                "{} of {} · {} of {}",
                                card.done,
                                count(card.total, "task", "tasks"),
                                card.proven(),
                                count(card.criteria.len(), "criterion", "criteria")
                            )),
                    ),
            )
            .child(meter(part, 6.0)),
    )
}

fn runs(model: &AppModel, card: &Card, cx: &mut Context<AppModel>) -> Div {
    let now = model.forge_v4.now();
    section(
        "Linked runs",
        (!card.runs.is_empty()).then(|| card.runs.len().to_string()),
    )
    .when(card.runs.is_empty(), |list| list.child(empty("None yet.")))
    .child(
        div()
            .px(px(PAD))
            .when(!card.runs.is_empty(), |list| list.pb(px(8.0)))
            .flex()
            .flex_col()
            .children(card.runs.iter().map(|run| {
                let id = run.id.clone();
                line(format!("forge-run:{}", run.id))
                    .tooltip(super::view::whole_words("Opens the run in Pulsations"))
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.see_run_in_pulsations(&id, cx);
                    }))
                    .child(state_mark(
                        format!("forge-run-mark:{}", run.id),
                        run_mark(run.status),
                        px(14.0),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(run.words.clone()))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme::text_subtle())
                                    .child(run.about.clone()),
                            ),
                    )
                    .child(mono(when(run.at, now)))
            })),
    )
}

fn links(card: &Card, cx: &mut Context<AppModel>) -> Div {
    let entry = |glyph: Icon,
                 ink: gpui::Rgba,
                 verb: &'static str,
                 (id, title): &(String, String),
                 cx: &mut Context<AppModel>| {
        let to = id.clone();
        line(format!("forge-link:{id}"))
            .on_click(cx.listener(move |model, _, _, cx| model.open_forge_feature(&to, cx)))
            .child(icon(glyph, px(13.0), ink))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap(px(5.0))
                    .child(div().text_color(theme::text_muted()).child(verb))
                    .child(div().min_w_0().truncate().child(title.clone())),
            )
            .child(icon(Icon::ChevronRight, px(12.0), theme::text_subtle()))
    };
    let mut rows: Vec<AnyElement> = Vec::new();
    for link in &card.waits {
        rows.push(entry(Icon::Lock, theme::amber(), "waits for", link, cx).into_any_element());
    }
    for link in &card.frees {
        rows.push(entry(Icon::Link, theme::text_muted(), "unblocks", link, cx).into_any_element());
    }
    section("Dependencies", None)
        .when(rows.is_empty(), |list| {
            list.child(empty("It waits for nothing, and nothing waits for it."))
        })
        .when(!rows.is_empty(), |list| {
            list.child(
                div()
                    .px(px(PAD))
                    .pb(px(8.0))
                    .flex()
                    .flex_col()
                    .children(rows),
            )
        })
}

// ------------------------------------------------------------------ the foot

fn foot(model: &AppModel, card: &Card, cx: &mut Context<AppModel>) -> Div {
    let state = &model.forge_v4;
    let free = state.busy.is_none();
    let bar = div()
        .debug_selector(|| "forge-page-foot".into())
        .flex_shrink_0()
        .min_h(px(54.0))
        .px(px(18.0))
        .py(px(10.0))
        .border_t_1()
        .border_color(theme::border_strong())
        .bg(theme::surface())
        .flex()
        .items_center()
        .gap(px(8.0));
    let words = |text: String| {
        div()
            .flex_1()
            .min_w_0()
            .text_size(px(12.5))
            .line_height(px(17.0))
            .text_color(theme::text_muted())
            .child(text)
    };
    let id = card.id.clone();
    if state.asking == Some(Asking::CompleteWithReason) {
        let (feature, revision) = (card.id.clone(), card.revision);
        let missing: Vec<String> = card.unproven().map(|c| c.id.clone()).collect();
        return reason_line(
            model,
            "Why without it?",
            "The reason stays with the delivery, beside the criteria that had no evidence.",
            "Complete",
            bar,
            cx,
            move |model, reason, cx| {
                model.do_in_forge(
                    Act::Complete {
                        feature: feature.clone(),
                        revision,
                        reason: Some((reason, missing.clone())),
                    },
                    cx,
                );
            },
        );
    }
    if state.asking == Some(Asking::Archive) && card.can_archive() {
        let feature = card.id.clone();
        return reason_line(
            model,
            "Why archive it?",
            "It leaves the board with its tasks and your reason. It can come back.",
            "Archive",
            bar,
            cx,
            move |model, reason, cx| {
                model.do_in_forge(
                    Act::Archive {
                        creation: None,
                        feature: feature.clone(),
                        reason,
                    },
                    cx,
                );
            },
        );
    }
    let archive = card.can_archive().then(|| {
        button(
            "forge-archive-feature",
            None,
            "Archive",
            ButtonVariant::Ghost,
            free,
            cx,
            |model, window, cx| model.ask_in_forge(Asking::Archive, window, cx),
        )
    });
    if let Some(correction) = card.correction() {
        let creation = correction.id.clone();
        return bar
            .child(words(match &correction.working {
                Some(name) => format!("A corrective review is open: {name} is working on it."),
                None => "A corrective review is open, and waits for you.".into(),
            }))
            .child(button(
                "forge-continue-correction",
                Some(Icon::ChevronRight),
                "Open the correction",
                ButtonVariant::Primary,
                true,
                cx,
                move |model, _, cx| model.open_creation(&creation, None, cx),
            ));
    }
    match card.state {
        CardState::Review => {
            let left: Vec<String> = card.unproven().map(|c| c.id.clone()).collect();
            let all = left.is_empty();
            let (revision, correct, done) = (card.revision, card.id.clone(), card.id.clone());
            let missing = left.clone();
            bar.child(words(if all {
                "Every criterion has its evidence.".into()
            } else {
                "Ask for the evidence that is missing, complete it with a reason, or open a \
                 corrective review of those criteria."
                    .into()
            }))
            .when(!all, |bar| {
                bar.child(button(
                    "forge-correct",
                    None,
                    "Open corrective review",
                    ButtonVariant::Ghost,
                    free,
                    cx,
                    move |model, _, cx| {
                        model.do_in_forge(
                            Act::Correct {
                                feature: correct.clone(),
                                revision,
                                missing: missing.clone(),
                            },
                            cx,
                        );
                    },
                ))
                .child(button(
                    "forge-complete-reason",
                    None,
                    "Complete with reason",
                    ButtonVariant::Secondary,
                    free,
                    cx,
                    |model, window, cx| {
                        model.ask_in_forge(Asking::CompleteWithReason, window, cx);
                    },
                ))
            })
            .child(button(
                "forge-complete",
                Some(Icon::Check),
                "Complete",
                ButtonVariant::Primary,
                all && free,
                cx,
                move |model, _, cx| {
                    model.do_in_forge(
                        Act::Complete {
                            feature: done.clone(),
                            revision,
                            reason: None,
                        },
                        cx,
                    );
                },
            ))
        }
        CardState::Implementing => {
            let run = card.runs.iter().find(|run| !run.creation).cloned();
            bar.child(words(
                "The criteria get their evidence as the tests of the run pass.".into(),
            ))
            .children(run.map(|run| {
                button(
                    "forge-see-run",
                    Some(Icon::Activity),
                    "See the run",
                    ButtonVariant::Primary,
                    true,
                    cx,
                    move |model, _, cx| model.see_run_in_pulsations(&run.id, cx),
                )
            }))
        }
        CardState::Completed => {
            let moment = card
                .delivered
                .as_ref()
                .map(|(at, _)| when(*at, state.now()))
                .unwrap_or_default();
            let reason = card
                .delivered
                .as_ref()
                .and_then(|(_, reason)| reason.clone());
            bar.child(words(match reason {
                Some(reason) => format!("Completed {moment}, with a reason: {reason}"),
                None => format!("Completed {moment}, with every criterion proven."),
            }))
        }
        CardState::Creating => bar.child(words("Still being created.".into())),
        CardState::Approved | CardState::Planned => {
            if let Some((first, title)) = card.waits.first() {
                let first = first.clone();
                return bar
                    .child(words(format!(
                        "It waits for {title}: it can only start after that delivery."
                    )))
                    .children(archive)
                    .child(button(
                        "forge-open-first",
                        None,
                        format!("Open {title}"),
                        ButtonVariant::Secondary,
                        true,
                        cx,
                        move |model, _, cx| model.open_forge_feature(&first, cx),
                    ));
            }
            if card.column == Column::Now {
                let past = state.desk.past_the_limit(&card.id);
                return bar
                    .child(words(if past {
                        format!(
                            "Now has {} of {}: it starts when another feature leaves, or when you \
                             put it higher in Now.",
                            state.desk.in_now(),
                            state.desk.limit
                        )
                    } else {
                        "In Now, and nothing blocks it.".into()
                    }))
                    .children(archive)
                    .child(button(
                        "forge-implement-now",
                        Some(Icon::Play),
                        "Implement now",
                        ButtonVariant::Primary,
                        !past && free,
                        cx,
                        move |model, _, cx| model.implement_feature(&id, cx),
                    ));
            }
            let words = words(format!(
                "In {}. To be implemented it goes in Now first.",
                card.column.words()
            ));
            bar.child(words).children(archive).child(button(
                "forge-move-now",
                None,
                "Move to Now",
                ButtonVariant::Secondary,
                free,
                cx,
                move |model, _, cx| model.put_in_column(&id, Column::Now, None, cx),
            ))
        }
    }
}

/// The foot becomes the line where a reason is written.
fn reason_line(
    model: &AppModel,
    asks: &'static str,
    about: &'static str,
    go: &'static str,
    bar: Div,
    cx: &mut Context<AppModel>,
    act: impl Fn(&mut AppModel, String, &mut Context<AppModel>) + 'static,
) -> Div {
    let state = &model.forge_v4;
    state.answers(std::rc::Rc::new(act), false);
    bar.child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(asks),
            )
            .child(info_tip("forge-reason", about))
            .children(
                state
                    .field
                    .clone()
                    .map(|field| div().flex_1().min_w_0().child(field)),
            ),
    )
    .child(button(
        "forge-reason-cancel",
        None,
        "Cancel",
        ButtonVariant::Ghost,
        true,
        cx,
        |model, _, cx| {
            model.forge_v4.asking = None;
            cx.notify();
        },
    ))
    .child(button(
        "forge-reason-go",
        Some(Icon::Check),
        go,
        ButtonVariant::Primary,
        !model.asked_words(cx).is_empty() && state.busy.is_none(),
        cx,
        |model, _, cx| model.answer_asked(cx),
    ))
}
