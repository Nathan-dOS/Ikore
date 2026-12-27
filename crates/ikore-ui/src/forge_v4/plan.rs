//! The plan (`QF3`, `N248`, `N250`): what Compass suggests, in cards the developer accepts, adjusts
//! or refuses, with what Prumo thinks of each one and how each task fits the architecture. A card
//! to change asks for another plan; the one before stays in the history (`N256`).

use std::rc::Rc;
use std::time::Instant;

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use ikore_contracts::forge::{FeaturePlanV1, FitMarkV1, PlanReviewVerdictV1};
use ikore_core::persistence_service::{CardDecision, CreationReading, CreationStep, PlanChoice};

use super::Asking;
use super::acts::Act;
use super::journey::{ask_line, change_step, ending, group, heading, not_yet, working};
use super::steps::{self, Answers, COMPASS, Mark, PRUMO, Standing};
use super::view::{button, code, light, mono, note, placed, surface, tag};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::needs_you::words::count;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, info_tip};

pub(crate) const LEAD: &str = "The criteria say when the feature is ready; the tasks are the work. \
                               Accept, adjust or refuse each one.";

pub(crate) fn plan(
    model: &AppModel,
    read: &CreationReading,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.forge_v4;
    let standing = Standing::of(read);
    if standing.step < steps::PLAN {
        return not_yet(
            "Plan",
            "The plan comes after the conversation: Compass writes the criteria and the tasks from \
             the Brief.",
            &standing,
            cx,
        );
    }
    let here = read.view.step == CreationStep::Plan && !standing.stopped;
    let works = here && standing.working.is_some();
    let Some((version, current)) = &read.view.plan else {
        return div().child(heading("Plan", LEAD)).when(
            standing.halt.is_none() && !standing.stopped,
            |body| {
                body.child(working(
                    model,
                    read,
                    &[COMPASS, PRUMO],
                    &[
                        "writes the criteria and the tasks",
                        "reads the plan before you do",
                    ],
                ))
            },
        );
    };
    let old = state.journey.old_plan.as_ref();
    let shown: &FeaturePlanV1 = old.map_or(current, |(_, plan)| plan);
    let answers = Answers::of(read);
    let open = here && read.waits_for_review && old.is_none();
    let mut body = div()
        .flex()
        .flex_col()
        .child(heading("Plan", LEAD))
        .child(versions(model, read, *version, cx));
    if works {
        body = body.child(working(
            model,
            read,
            &[COMPASS, PRUMO],
            &[
                "writes another plan with your notes",
                "reads the plan before you do",
            ],
        ));
    }
    if old.is_none() {
        body = body.children(banner(model, read, cx));
        body = body.children(caveats(read));
    }
    let unanswered = |ids: Vec<&String>| -> Vec<String> {
        ids.into_iter()
            .filter(|id| !read.plan_cards.contains_key(*id))
            .cloned()
            .collect()
    };
    let criteria = unanswered(shown.criteria.iter().map(|c| &c.id).collect());
    let tasks = unanswered(shown.tasks.iter().map(|t| &t.id).collect());
    body = body
        .child(group(
            format!("Acceptance criteria · {}", shown.criteria.len()),
            (open && criteria.len() > 1)
                .then(|| accept_all(model, read, *version, "forge-accept-criteria", criteria, cx)),
        ))
        .children(shown.criteria.iter().map(|each| {
            card(
                model,
                read,
                Suggestion {
                    id: &each.id,
                    kind: "criterion",
                    text: &each.outcome,
                    why: &each.why,
                    more: format!("Checked by: {}", each.verify),
                    marks: Vec::new(),
                    fit: None,
                },
                (*version, open),
                at,
                cx,
            )
        }))
        .child(group(
            format!("Tasks · {}", shown.tasks.len()),
            (open && tasks.len() > 1)
                .then(|| accept_all(model, read, *version, "forge-accept-tasks", tasks, cx)),
        ));
    let fits = steps::architecture(read).filter(|_| old.is_none());
    body = body.children(shown.tasks.iter().map(|each| {
        let fit = fits.and_then(|fits| fits.fits.iter().find(|fit| fit.task_id == each.id));
        card(
            model,
            read,
            Suggestion {
                id: &each.id,
                kind: steps::plan_kind_words(each.kind),
                text: &each.title,
                // Compass sometimes only repeats the title.
                why: if each.description.trim() == each.title.trim() {
                    ""
                } else {
                    &each.description
                },
                more: each
                    .destination_hint
                    .as_ref()
                    .map(|path| format!("In {path}"))
                    .unwrap_or_default(),
                marks: fit.map(|fit| steps::marks(read, fit)).unwrap_or_default(),
                fit,
            },
            (*version, open),
            at,
            cx,
        )
    }));
    body = body.children(migration(read));
    if old.is_some() || works {
        return body;
    }
    body.children(checks(model, read, *version, open, cx))
        .children(change_step(
            model,
            read,
            steps::PLAN,
            "What should the plan do differently? Compass writes another version.",
            cx,
        ))
        .children((state.asking == Some(Asking::AnotherPlan)).then(|| {
            let (creation, version) = (read.view.id.clone(), *version);
            ask_line(
                model,
                "What should the whole plan do differently?",
                "Ask for another plan",
                false,
                cx,
                move |model, words, cx| {
                    model.do_in_forge(
                        Act::AnswerPlan {
                            creation: creation.clone(),
                            version,
                            note: Some(words),
                        },
                        cx,
                    );
                },
            )
        }))
        .children(foot(model, read, *version, answers, open, cx))
}

fn foot(
    model: &AppModel,
    read: &CreationReading,
    version: u32,
    answers: Answers,
    open: bool,
    cx: &mut Context<AppModel>,
) -> Option<Div> {
    let state = &model.forge_v4;
    if state.asking.is_some() {
        return None;
    }
    let free = state.busy.is_none();
    if !open {
        let standing = Standing::of(read);
        if standing.halt.is_some() || standing.stopped {
            return None;
        }
        return Some(ending(
            vec![
                button(
                    "forge-to-assessment",
                    Some(Icon::ChevronRight),
                    "Go to the Assessment",
                    ButtonVariant::Primary,
                    true,
                    cx,
                    |model, _, cx| model.go_on_from(steps::PLAN, cx),
                )
                .into_any_element(),
                button(
                    "forge-change-plan",
                    None,
                    "Change the plan",
                    ButtonVariant::Ghost,
                    free && Standing::of(read).working.is_none(),
                    cx,
                    |model, window, cx| {
                        model.ask_in_forge(Asking::Change(steps::PLAN), window, cx);
                    },
                )
                .into_any_element(),
            ],
            None,
        ));
    }
    let creation = read.view.id.clone();
    let another = answers.changes > 0;
    let left = answers.open();
    let enough = answers.accepted_criteria > 0 && answers.accepted_tasks > 0;
    let why = if another {
        format!(
            "{} to change: Compass writes another plan with your notes, and this one stays in the \
             history.",
            count(answers.changes, "card", "cards")
        )
    } else if !enough {
        "To go on, accept at least one criterion and one task.".into()
    } else if left > 0 {
        format!(
            "{} without an answer. Going on accepts the plan as a whole.",
            count(left, "card is", "cards are")
        )
    } else {
        format!(
            "{} and {} on the sheet.",
            count(answers.accepted_criteria, "criterion", "criteria"),
            count(answers.accepted_tasks, "task", "tasks")
        )
    };
    let go = button(
        "forge-answer-plan",
        Some(if another {
            Icon::RotateCw
        } else {
            Icon::ChevronRight
        }),
        if another {
            "Ask for another plan"
        } else if left > 0 && enough {
            "Accept the rest and continue"
        } else {
            "Continue to the Assessment"
        },
        ButtonVariant::Primary,
        free && (another || enough),
        cx,
        move |model, _, cx| {
            model.do_in_forge(
                Act::AnswerPlan {
                    creation: creation.clone(),
                    version,
                    note: None,
                },
                cx,
            );
        },
    );
    let whole = button(
        "forge-another-plan",
        None,
        "Say something about the whole plan",
        ButtonVariant::Ghost,
        free,
        cx,
        |model, window, cx| model.ask_in_forge(Asking::AnotherPlan, window, cx),
    );
    Some(ending(
        vec![go.into_any_element(), whole.into_any_element()],
        Some(why),
    ))
}

fn accept_all(
    model: &AppModel,
    read: &CreationReading,
    version: u32,
    id: &'static str,
    cards: Vec<String>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let creation = read.view.id.clone();
    let tasks = id == "forge-accept-tasks";
    div()
        .flex_1()
        .flex()
        .justify_end()
        .child(
            button(
                id,
                None,
                "Accept all",
                ButtonVariant::Ghost,
                model.forge_v4.busy.is_none(),
                cx,
                move |model, _, cx| {
                    let words = if tasks {
                        count(cards.len(), "task accepted", "tasks accepted")
                    } else {
                        count(cards.len(), "criterion accepted", "criteria accepted")
                    };
                    let from = cards.first().map(|card| format!("sug:{card}"));
                    model.do_in_forge(
                        Act::Cards {
                            creation: creation.clone(),
                            version,
                            cards: cards.clone(),
                            decision: CardDecision::Accept,
                            note: None,
                        },
                        cx,
                    );
                    if let Some(from) = from {
                        model.fly_to_sheet(
                            words,
                            &from,
                            if tasks { "tasks" } else { "criteria" },
                            cx,
                        );
                    }
                },
            )
            .h(px(22.0)),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ a card

struct Suggestion<'a> {
    id: &'a str,
    kind: &'static str,
    text: &'a str,
    why: &'a str,
    more: String,
    marks: Vec<Mark>,
    fit: Option<&'a ikore_contracts::forge::TaskFitV1>,
}

/// What a mark says, and why it is there.
pub(crate) fn mark_tag(mark: &Mark) -> Div {
    let (words, ink) = match mark {
        Mark::Fits => ("fits".to_owned(), theme::success()),
        Mark::Extends => ("extends".to_owned(), theme::accent()),
        Mark::Breaks(rule) => (format!("breaks {rule}"), theme::danger()),
        Mark::Excepted { rule, how } => (format!("{rule} · {how}"), theme::purple()),
        Mark::ToCheck(rule) => (format!("{rule} to check"), theme::warning()),
    };
    tag(words, ink)
}

fn fit_reason(read: &CreationReading, fit: &ikore_contracts::forge::TaskFitV1) -> String {
    let new = fit
        .dependencies
        .iter()
        .map(|new| format!("{} → {}", new.from, new.to))
        .collect::<Vec<_>>()
        .join(", ");
    let modules = fit
        .modules
        .iter()
        .map(|unit| unit.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mut words = match fit.mark {
        FitMarkV1::Fits => format!("It only touches modules that exist ({modules})."),
        FitMarkV1::Extends if new.is_empty() => {
            format!("Something new in {modules}, which the rules allow.")
        }
        FitMarkV1::Extends => format!("A new dependency the rules allow: {new}."),
        FitMarkV1::Breaks => {
            let rule = fit.broken_rules.first().cloned().unwrap_or_default();
            format!(
                "It creates {new}, and {rule} says: {}",
                steps::rule_statement(read, &rule)
            )
        }
    };
    if !fit.to_check.is_empty() {
        words.push_str(&format!(
            " Sextant still reads it against {}, a rule only an agent can check.",
            fit.to_check.join(" and ")
        ));
    }
    words.push_str(" The app marked it, without tokens.");
    words
}

fn card(
    model: &AppModel,
    read: &CreationReading,
    each: Suggestion<'_>,
    (version, open): (u32, bool),
    at: Instant,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.forge_v4;
    let free = state.busy.is_none();
    let answer = read
        .plan_cards
        .get(each.id)
        .filter(|_| state.journey.old_plan.is_none());
    let accepted = answer.is_some_and(|card| card.decision == CardDecision::Accept);
    let breaks = each
        .marks
        .iter()
        .any(|mark| matches!(mark, Mark::Breaks(_)));
    let caveats = read
        .view
        .plan_card_why
        .get(each.id)
        .filter(|_| state.journey.old_plan.is_none())
        .cloned()
        .unwrap_or_default();
    let tone = if breaks {
        theme::danger()
    } else {
        match answer.map(|card| card.decision) {
            Some(CardDecision::Accept) => theme::success(),
            Some(CardDecision::Adjust) => theme::needs(),
            Some(CardDecision::Refuse) => theme::border_strong(),
            None => theme::purple(),
        }
    };
    let key = format!("sug:{}", each.id);
    let asking = match &state.asking {
        Some(Asking::AdjustCard(id)) if id == each.id => Some(CardDecision::Adjust),
        Some(Asking::RefuseCard(id)) if id == each.id => Some(CardDecision::Refuse),
        _ => None,
    };
    let is_task = each.kind != "criterion";
    let (creation, id, text) = (
        read.view.id.clone(),
        each.id.to_owned(),
        each.text.to_owned(),
    );
    let sheet = if is_task { "tasks" } else { "criteria" };
    let selector = key.clone();
    div().pb(px(8.0)).child(
        surface()
            .debug_selector(move || selector.clone())
            .relative()
            .px(px(15.0))
            .py(px(10.0))
            .gap(px(4.0))
            .when(
                answer.is_some_and(|c| c.decision == CardDecision::Refuse),
                |card| card.opacity(0.62),
            )
            .child(placed(model, key.clone()))
            .children(light(model, &key, theme::danger(), at))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(10.0))
                    .bottom(px(10.0))
                    .w(px(2.5))
                    .rounded_r(px(2.0))
                    .bg(tone),
            )
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(13.5))
                            .line_height(px(19.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(each.text.to_owned()),
                    )
                    .children(each.marks.iter().map(mark_tag))
                    .children(
                        each.fit
                            .map(|fit| info_tip(format!("fit:{}", each.id), fit_reason(read, fit))),
                    ),
            )
            .when(!each.why.trim().is_empty(), |card| {
                card.child(note(each.why.to_owned()))
            })
            .when(!each.more.is_empty(), |card| {
                card.child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(theme::text_subtle())
                        .child(each.more.clone()),
                )
            })
            .children(caveats.into_iter().map(|line| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(7.0))
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .text_color(theme::warning())
                    .child(div().pt(px(3.0)).child(icon(
                        Icon::TriangleAlert,
                        px(12.0),
                        theme::warning(),
                    )))
                    .child(div().min_w_0().child(format!("Prumo: {line}")))
            }))
            .map(|card| match asking {
                Some(decision) => {
                    let (asks, go) = if decision == CardDecision::Adjust {
                        ("What should change in it?", "Adjust")
                    } else {
                        ("Why not? Optional: the reason helps Compass.", "Refuse")
                    };
                    let (creation, id) = (creation.clone(), id.clone());
                    card.child(ask_line(
                        model,
                        asks,
                        go,
                        decision == CardDecision::Refuse,
                        cx,
                        move |model, words, cx| {
                            let note = if words.is_empty() {
                                "Refused by the developer.".to_owned()
                            } else {
                                words
                            };
                            model.do_in_forge(
                                Act::Cards {
                                    creation: creation.clone(),
                                    version,
                                    cards: vec![id.clone()],
                                    decision,
                                    note: Some(note),
                                },
                                cx,
                            );
                        },
                    ))
                }
                None => card,
            })
            .when(asking.is_none(), |card| {
                let kind = mono(each.kind);
                match answer {
                    Some(answer) => card.child(
                        div()
                            .pt(px(2.0))
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .text_size(px(12.0))
                            .child(said(answer.decision))
                            .children(answer.note.clone().filter(|_| !accepted).map(|note| {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme::text_muted())
                                    .child(note)
                            }))
                            .child(div().flex_1())
                            .child(kind)
                            .when(open, |line| {
                                line.child(card_change(&creation, &id, version, accepted, free, cx))
                            }),
                    ),
                    None if open => card.child(
                        div()
                            .pt(px(5.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child({
                                let (creation, id) = (creation.clone(), id.clone());
                                let from = key.clone();
                                button(
                                    format!("forge-accept:{id}"),
                                    Some(Icon::Check),
                                    "Accept",
                                    ButtonVariant::Secondary,
                                    free,
                                    cx,
                                    move |model, _, cx| {
                                        model.do_in_forge(
                                            Act::Cards {
                                                creation: creation.clone(),
                                                version,
                                                cards: vec![id.clone()],
                                                decision: CardDecision::Accept,
                                                note: None,
                                            },
                                            cx,
                                        );
                                        model.fly_to_sheet(text.clone(), &from, sheet, cx);
                                    },
                                )
                            })
                            .child({
                                let id = id.clone();
                                button(
                                    format!("forge-adjust:{id}"),
                                    None,
                                    "Adjust",
                                    ButtonVariant::Ghost,
                                    free,
                                    cx,
                                    move |model, window, cx| {
                                        model.ask_in_forge(
                                            Asking::AdjustCard(id.clone()),
                                            window,
                                            cx,
                                        );
                                    },
                                )
                            })
                            .child({
                                let id = id.clone();
                                button(
                                    format!("forge-refuse:{id}"),
                                    None,
                                    "Refuse",
                                    ButtonVariant::Ghost,
                                    free,
                                    cx,
                                    move |model, window, cx| {
                                        model.ask_in_forge(
                                            Asking::RefuseCard(id.clone()),
                                            window,
                                            cx,
                                        );
                                    },
                                )
                            })
                            .child(div().flex_1())
                            .child(kind),
                    ),
                    None => card.child(div().flex().justify_end().child(kind)),
                }
            }),
    )
}

/// The answer to a card, taken back: an accepted one may be adjusted, and the other way round.
fn card_change(
    creation: &str,
    id: &str,
    version: u32,
    accepted: bool,
    free: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let (creation, card) = (creation.to_owned(), id.to_owned());
    button(
        format!("forge-rethink:{id}"),
        None,
        if accepted { "Adjust" } else { "Accept instead" },
        ButtonVariant::Ghost,
        free,
        cx,
        move |model, window, cx| {
            if accepted {
                model.ask_in_forge(Asking::AdjustCard(card.clone()), window, cx);
            } else {
                model.do_in_forge(
                    Act::Cards {
                        creation: creation.clone(),
                        version,
                        cards: vec![card.clone()],
                        decision: CardDecision::Accept,
                        note: None,
                    },
                    cx,
                );
            }
        },
    )
    .h(px(22.0))
    .into_any_element()
}

fn said(decision: CardDecision) -> Div {
    let (glyph, ink, words) = match decision {
        CardDecision::Accept => (Icon::Check, theme::success(), "Accepted"),
        CardDecision::Adjust => (Icon::Pencil, theme::needs(), "To adjust"),
        CardDecision::Refuse => (Icon::X, theme::text_muted(), "Refused"),
    };
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_color(ink)
        .child(icon(glyph, px(12.0), ink))
        .child(words)
}

// ------------------------------------------------------------------ around the cards

/// Which version this is, and the ones before it.
fn versions(
    model: &AppModel,
    read: &CreationReading,
    version: u32,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.forge_v4;
    if read.view.plan_versions.len() < 2 {
        return div();
    }
    let looking = state.journey.old_plan.as_ref().map(|(old, _)| *old);
    let can = super::talk::can_change(read) || (read.correction.is_some() && state.demo);
    div()
        .pb(px(12.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .debug_selector(|| "forge-versions".into())
        .children(read.view.plan_versions.iter().map(|each| {
            let each = *each;
            let on = looking.unwrap_or(version) == each;
            let id = read.view.id.clone();
            let selector = format!("forge-version:{each}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .flex()
                .items_center()
                .text_size(px(12.5))
                .text_color(if on {
                    theme::text()
                } else {
                    theme::text_muted()
                })
                .when(on, |tab| tab.bg(theme::surface_hover()))
                .cursor_pointer()
                .hover(|style| style.text_color(theme::text()))
                .focus_visible(|style| style.bg(theme::hover_bg()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.look_at_plan(&id, (each != version).then_some(each), cx);
                }))
                .child(format!("Version {each}"))
        }))
        .child(info_tip(
            "forge-versions",
            "Each plan stays in the history. Going back to one makes it the plan again, as a new \
             version, and it is looked at again.",
        ))
        .child(div().flex_1())
        .children(looking.map(|old| {
            let creation = read.view.id.clone();
            button(
                "forge-use-version",
                None,
                format!("Go back to version {old}"),
                ButtonVariant::Secondary,
                can && state.busy.is_none(),
                cx,
                move |model, _, cx| {
                    model.do_in_forge(
                        Act::UsePlan {
                            creation: creation.clone(),
                            choice: PlanChoice::Version(old),
                        },
                        cx,
                    );
                },
            )
        }))
}

/// A task breaks a rule: what it is, and the two ways out from here (`R136`).
fn banner(model: &AppModel, read: &CreationReading, cx: &mut Context<AppModel>) -> Option<Div> {
    let architecture = steps::architecture(read)?;
    let fit = architecture.fits.iter().find(|fit| {
        fit.broken_rules
            .iter()
            .any(|rule| steps::approved_break(read, rule).is_none())
    })?;
    let rule = fit
        .broken_rules
        .iter()
        .find(|rule| steps::approved_break(read, rule).is_none())?
        .clone();
    let (_, plan) = read.view.plan.as_ref()?;
    let task = plan.tasks.iter().find(|task| task.id == fit.task_id)?;
    let new = fit
        .dependencies
        .first()
        .map(|new| format!("{} → {}", new.from, new.to));
    // Refused with the plan on screen: the conflict goes away with the task (`R137`).
    let refused = read
        .plan_cards
        .get(&task.id)
        .is_some_and(|card| card.decision == CardDecision::Refuse);
    if refused {
        return Some(
            note(format!(
                "“{}” breaks {rule}, and you refused it: the next plan comes without it.",
                task.title
            ))
            .debug_selector(|| "forge-break-refused".into())
            .pb(px(6.0)),
        );
    }
    let has_alternative = steps::conflicts(read)
        .iter()
        .find(|a| a.rule_id == rule)
        .is_some_and(|a| a.alternative.is_some());
    let decide = Standing::of(read).step >= steps::ASSESSMENT;
    let assessment = read.view.assessment.as_ref().map(|(version, _)| *version);
    let (creation, of, card) = (read.view.id.clone(), rule.clone(), task.id.clone());
    Some(
        div().pb(px(6.0)).child(
            surface()
                .debug_selector(|| "forge-break-banner".into())
                .relative()
                .px(px(16.0))
                .py(px(12.0))
                .gap(px(7.0))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(12.0))
                        .bottom(px(12.0))
                        .w(px(2.5))
                        .rounded_r(px(2.0))
                        .bg(theme::danger()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .text_size(px(13.5))
                        .font_weight(theme::strong())
                        .child(icon(Icon::TriangleAlert, px(15.0), theme::danger()))
                        .child(format!("One task breaks {rule}")),
                )
                .child(
                    note(format!(
                        "“{}” goes against: {}",
                        task.title,
                        steps::rule_statement(read, &rule)
                    ))
                    .pl(px(24.0)),
                )
                .children(new.map(|new| div().pl(px(24.0)).flex().child(code(new))))
                .child(
                    div()
                        .pl(px(24.0))
                        .pt(px(2.0))
                        .flex()
                        .flex_wrap()
                        .gap(px(7.0))
                        .children((has_alternative && assessment.is_some()).then(|| {
                            let assessment = assessment.unwrap_or_default();
                            button(
                                "forge-use-alternative",
                                None,
                                "Use the plan that doesn't break",
                                ButtonVariant::Secondary,
                                model.forge_v4.busy.is_none(),
                                cx,
                                move |model, _, cx| {
                                    model.do_in_forge(
                                        Act::UsePlan {
                                            creation: creation.clone(),
                                            choice: PlanChoice::Alternative {
                                                assessment_version: assessment,
                                                rule_id: of.clone(),
                                            },
                                        },
                                        cx,
                                    );
                                },
                            )
                        }))
                        .when(
                            !has_alternative && read.waits_for_review && !decide,
                            |line| {
                                line.child(button(
                                    "forge-ask-no-break",
                                    None,
                                    "Ask for a plan that doesn't break",
                                    ButtonVariant::Secondary,
                                    model.forge_v4.busy.is_none(),
                                    cx,
                                    move |model, _, cx| model.ask_without_break(&card, &rule, cx),
                                ))
                            },
                        )
                        .child(button(
                            "forge-decide-break",
                            None,
                            "Decide it in the Assessment",
                            ButtonVariant::Ghost,
                            true,
                            cx,
                            |model, _, cx| model.go_to_step(steps::ASSESSMENT, cx),
                        )),
                ),
        ),
    )
}

fn caveats(read: &CreationReading) -> Option<Div> {
    let lines = steps::general_caveats(read);
    if lines.is_empty() {
        return None;
    }
    Some(
        div()
            .pt(px(8.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .children(lines.into_iter().take(5).map(|line| {
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .text_color(theme::text_muted())
                    .child(div().pt(px(3.0)).child(icon(
                        Icon::TriangleAlert,
                        px(12.0),
                        theme::warning(),
                    )))
                    .child(div().min_w_0().child(line))
            })),
    )
}

/// The foundation a break needs first, once it was approved (`N287`).
fn migration(read: &CreationReading) -> Option<Div> {
    let tasks: Vec<_> = read
        .ruptures
        .iter()
        .filter(|(rule, _)| steps::approved_break(read, rule).is_some())
        .filter_map(|(rule, answer)| Some((rule, answer.request.as_ref()?)))
        .flat_map(|(rule, request)| {
            let how = steps::decision_words(&request.decision);
            request
                .migration
                .iter()
                .map(move |task| (rule.clone(), how, task.title.clone()))
        })
        .collect();
    if tasks.is_empty() {
        return None;
    }
    Some(
        div()
            .child(group(
                format!("Foundation of the break · {}", tasks.len()),
                Some(info_tip(
                    "forge-migration-group",
                    "These tasks came with the break you approved. They go before the ones that \
                     need them.",
                )),
            ))
            .child(
                surface().children(tasks.into_iter().enumerate().map(
                    |(index, (rule, how, title))| {
                        div()
                            .min_h(px(38.0))
                            .px(px(15.0))
                            .py(px(8.0))
                            .when(index > 0, |row| {
                                row.border_t_1().border_color(theme::border())
                            })
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .text_size(px(13.0))
                            .child(div().flex_1().min_w_0().child(title))
                            .child(mark_tag(&Mark::Excepted { rule, how }))
                    },
                )),
            ),
    )
}

/// The checks Prumo makes of every plan (`N309`), closed until they are asked for or one of them
/// does not pass.
fn checks(
    model: &AppModel,
    read: &CreationReading,
    version: u32,
    open: bool,
    cx: &mut Context<AppModel>,
) -> Option<Div> {
    let (_, review) = read.view.plan_review.as_ref()?;
    let state = &model.forge_v4;
    let caveats = review
        .checklist
        .iter()
        .filter(|item| item.status != PlanReviewVerdictV1::Ok)
        .count();
    let fine = review.checklist.len() - caveats;
    let shown = state.journey.checks_open;
    let about = if caveats == 0 {
        format!("{fine} pass")
    } else {
        format!("{fine} pass · {}", count(caveats, "caveat", "caveats"))
    };
    let items = review.checklist.iter().enumerate().filter(|_| shown);
    let rows: Vec<Div> = items
        .map(|(index, item)| {
            let flag = read.view.checklist_flags.get(&item.id);
            let flagged = flag.is_some_and(|(flagged, _)| *flagged);
            let asking = state.asking == Some(Asking::Check(item.id.clone()));
            let (creation, id) = (read.view.id.clone(), item.id.clone());
            let (glyph, ink) = match item.status {
                PlanReviewVerdictV1::Ok => (Icon::Check, theme::success()),
                PlanReviewVerdictV1::Caveat => (Icon::TriangleAlert, theme::warning()),
                PlanReviewVerdictV1::Problem => (Icon::X, theme::danger()),
            };
            div()
                .px(px(15.0))
                .py(px(9.0))
                .when(index > 0, |row| {
                    row.border_t_1().border_color(theme::border())
                })
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .child(div().pt(px(3.0)).child(icon(glyph, px(12.0), ink)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .line_height(px(18.0))
                                        .child(item.question.clone()),
                                )
                                .child(note(item.note.clone())),
                        )
                        .when(open && !asking, |row| {
                            let (creation, id) = (creation.clone(), id.clone());
                            row.child(
                                button(
                                    format!("forge-check:{id}"),
                                    None,
                                    if flagged { "Settled" } else { "Flag" },
                                    if flagged {
                                        ButtonVariant::Secondary
                                    } else {
                                        ButtonVariant::Ghost
                                    },
                                    state.busy.is_none(),
                                    cx,
                                    move |model, window, cx| {
                                        if flagged {
                                            model.do_in_forge(
                                                Act::FlagCheck {
                                                    creation: creation.clone(),
                                                    version,
                                                    item: id.clone(),
                                                    flagged: false,
                                                    answer: None,
                                                },
                                                cx,
                                            );
                                        } else {
                                            model.ask_in_forge(
                                                Asking::Check(id.clone()),
                                                window,
                                                cx,
                                            );
                                        }
                                    },
                                )
                                .h(px(22.0)),
                            )
                        }),
                )
                .when(asking, |row| {
                    let (creation, id) = (creation.clone(), id.clone());
                    row.child(ask_line(
                        model,
                        "What worries you? A flagged check holds the approval until it is settled.",
                        "Flag it",
                        true,
                        cx,
                        move |model, words, cx| {
                            model.do_in_forge(
                                Act::FlagCheck {
                                    creation: creation.clone(),
                                    version,
                                    item: id.clone(),
                                    flagged: true,
                                    answer: (!words.is_empty()).then_some(words),
                                },
                                cx,
                            );
                        },
                    ))
                })
        })
        .collect();
    Some(
        div().pt(px(16.0)).child(
            surface()
                .child(
                    div()
                        .id("forge-checks")
                        .debug_selector(|| "forge-checks".into())
                        .tab_index(0)
                        .h(px(38.0))
                        .px(px(15.0))
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .text_size(px(12.5))
                        .cursor_pointer()
                        .hover(|style| style.bg(theme::hover_bg()))
                        .focus_visible(|style| style.bg(theme::hover_bg()))
                        .on_click(cx.listener(|model, _, _, cx| {
                            let open = &mut model.forge_v4.journey.checks_open;
                            *open = !*open;
                            cx.notify();
                        }))
                        .child(icon(
                            Icon::ShieldCheck,
                            px(14.0),
                            if caveats == 0 {
                                theme::success()
                            } else {
                                theme::warning()
                            },
                        ))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child("What Prumo checked"),
                        )
                        .child(div().text_color(theme::text_muted()).child(about))
                        .child(div().flex_1())
                        .child(icon(
                            if shown {
                                Icon::ChevronDown
                            } else {
                                Icon::ChevronRight
                            },
                            px(12.0),
                            theme::text_subtle(),
                        )),
                )
                .when(shown, |list| {
                    list.child(
                        div()
                            .border_t_1()
                            .border_color(theme::border())
                            .children(rows),
                    )
                }),
        ),
    )
}

impl AppModel {
    /// Shows a version of the plan without changing anything.
    pub(crate) fn look_at_plan(
        &mut self,
        creation: &str,
        version: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        self.forge_v4.asking = None;
        cx.notify();
        let Some(version) = version else {
            self.forge_v4.journey.old_plan = None;
            return;
        };
        #[cfg(any(test, feature = "visual-qa"))]
        if self.forge_v4.demo {
            let plan = super::demo::old_plan(&self.forge_v4, creation, version);
            self.forge_v4.journey.old_plan = plan.map(|plan| (version, Rc::new(plan)));
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        let runtime = core.runtime_handle().clone();
        let creation = creation.to_owned();
        cx.spawn(async move |this, cx| {
            let of = creation.clone();
            let read = runtime
                .spawn_blocking(move || {
                    let service = core.persistence();
                    service
                        .creation_plan_version(&of, version)
                        .map_err(|error| error.to_string())
                })
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            this.update(cx, |model, cx| {
                let journey = &mut model.forge_v4.journey;
                if journey.creation.as_deref() != Some(creation.as_str()) {
                    return;
                }
                match read {
                    Ok(Some(plan)) => journey.old_plan = Some((version, Rc::new(plan))),
                    Ok(None) => {
                        let words = format!("Version {version} of the plan is not here any more.");
                        model.forge_trouble(words, cx);
                    }
                    Err(error) => model.forge_trouble(error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The task that breaks a rule is marked to change, and Compass writes a plan without it.
    fn ask_without_break(&mut self, task: &str, rule: &str, cx: &mut Context<Self>) {
        let Some((creation, version)) = self
            .forge_v4
            .current()
            .and_then(|read| Some((read.view.id.clone(), read.view.plan.as_ref()?.0)))
        else {
            return;
        };
        self.do_in_forge(
            Act::AnswerPlan {
                creation,
                version,
                note: Some(format!(
                    "Write a plan that respects rule {rule}: task {task} breaks it. Keep the \
                     criteria."
                )),
            },
            cx,
        );
    }
}
