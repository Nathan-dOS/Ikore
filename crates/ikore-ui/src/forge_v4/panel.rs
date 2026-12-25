//! The panel of the Forge (`R68`): what goes on and what waits while the board is on screen, the
//! feature or the task that was chosen, and in the journey its steps and its four agents. What the
//! screen beside it already says is not said again.

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use ikore_core::persistence_service::{CardDecision, CreationReading};

use super::desk::{Card, CardState, Column, Health, TaskState, kind_words, level_words};
use super::steps::{self, AMBER, COMPASS, PRUMO, SEXTANT, Standing};
use super::talk::agent_dot;
use super::view::{
    amount, button, chip, health_words, line, mono, run_mark, state_chip, task_chip,
};
use super::{Place, Tab};
use crate::app_model::{AppModel, AppView};
use crate::icons::Icon;
use crate::needs_you::words::count;
use crate::pulsations_v4::history::{duration, tokens};
use crate::pulsations_v4::timeline::when;
use crate::theme;
use crate::widgets::{ButtonVariant, StateMark, icon, info_tip, state_mark};

const WEEK: usize = 6;

pub(crate) fn panel(model: &AppModel, hide: AnyElement, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.forge_v4;
    let journey = state.place == Place::Journey;
    let options: &[(Tab, &str, &str)] = if journey {
        &[
            (Tab::Journey, "journey", "Journey"),
            (Tab::Agents, "agents", "Agents"),
        ]
    } else {
        &[
            (Tab::Deliveries, "deliveries", "Deliveries"),
            (Tab::Feature, "feature", "Feature"),
            (Tab::Task, "task", "Task"),
        ]
    };
    let feature = state.feature.as_deref().and_then(|id| state.desk.card(id));
    let task = state.task.as_deref().and_then(|id| state.desk.task(id));
    let open = |tab: Tab| match tab {
        Tab::Feature => feature.is_some(),
        Tab::Task => task.is_some(),
        _ => true,
    };
    let known = options.iter().any(|(tab, _, _)| *tab == state.tab) && open(state.tab);
    let shown = if known { state.tab } else { options[0].0 };
    let tabs: Vec<AnyElement> = options
        .iter()
        .map(|&(tab, id, label)| {
            let ready = open(tab);
            crate::work_panel::tab_frame(format!("forge-tab:{id}"), shown == tab)
                .when(!ready, |tab| tab.opacity(0.4))
                .when(ready, |frame| {
                    frame.on_click(cx.listener(move |model, _, _, cx| {
                        model.forge_v4.tab = tab;
                        model.forge_v4.panel_scroll.set_offset(Default::default());
                        cx.notify();
                    }))
                })
                .child(label.to_owned())
                .into_any_element()
        })
        .collect();
    let sections = match shown {
        Tab::Deliveries => deliveries(model, cx),
        Tab::Feature => feature
            .map(|card| feature_tab(model, card, cx))
            .unwrap_or_default(),
        Tab::Task => task_tab(model, cx),
        Tab::Journey => journey_tab(model, cx),
        Tab::Agents => agents_tab(model, cx),
    };
    div()
        .id("forge-panel")
        .debug_selector(|| "forge-panel".into())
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
                .px(px(6.0))
                .border_b_1()
                .border_color(theme::border())
                .flex()
                .items_center()
                .children(tabs)
                .child(div().flex_1())
                .child(hide),
        )
        .child(
            crate::steady::steady(
                "forge-panel-steady",
                format!("{shown:?}:{:?}:{:?}", state.feature, state.task),
                div()
                    .id("forge-panel-scroll")
                    .debug_selector(|| "forge-panel-scroll".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(sections),
            )
            .scroll(&state.panel_scroll),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ pieces

fn section(name: impl Into<SharedString>, about: Option<AnyElement>) -> Div {
    let title: SharedString = name.into();
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(crate::steady::mark(title.clone()))
        .child(
            div()
                .pb(px(3.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text_muted())
                .child(title)
                .children(about),
        )
}

fn number(value: usize) -> AnyElement {
    div()
        .font_family(theme::FONT_MONO)
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(value.to_string())
        .into_any_element()
}

fn head(title: String, meta: Vec<AnyElement>, actions: Vec<AnyElement>) -> Div {
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(13.0))
        .border_b_1()
        .border_color(theme::border())
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .text_size(px(16.0))
                .line_height(px(21.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .when(!meta.is_empty(), |head| {
            head.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .text_color(theme::text_muted())
                    .children(meta),
            )
        })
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
}

fn quiet(words: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.5))
        .line_height(px(18.0))
        .text_color(theme::text_subtle())
        .child(words.into())
}

fn fact(name: &'static str, value: String) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(10.0))
        .text_size(px(12.5))
        .line_height(px(18.0))
        .child(
            div()
                .w(px(84.0))
                .flex_shrink_0()
                .text_color(theme::text_muted())
                .child(name),
        )
        .child(div().flex_1().min_w_0().child(value))
}

/// Two lines beside a mark: a thing, and what about it.
fn row(
    id: String,
    mark: impl IntoElement,
    name: String,
    about: String,
    act: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    line(id)
        .items_start()
        .on_click(cx.listener(move |model, _, _, cx| act(model, cx)))
        .child(div().flex_shrink_0().pt(px(2.0)).child(mark))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().line_height(px(18.0)).child(name))
                .when(!about.is_empty(), |words| {
                    words.child(
                        div()
                            .truncate()
                            .text_size(px(12.0))
                            .line_height(px(17.0))
                            .text_color(theme::text_subtle())
                            .child(about),
                    )
                }),
        )
        .into_any_element()
}

fn feature_row(
    place: &str,
    mark: impl IntoElement,
    card: &Card,
    about: String,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = card.id.clone();
    row(
        format!("forge-{place}:{id}"),
        mark,
        card.title.clone(),
        about,
        move |model, cx| model.open_forge_feature(&id, cx),
        cx,
    )
}

fn titles(list: &[(String, String)]) -> String {
    if list.is_empty() {
        return "nothing".into();
    }
    let names: Vec<&str> = list.iter().map(|(_, title)| title.as_str()).collect();
    names.join(", ")
}

// ------------------------------------------------------------------ deliveries

fn deliveries(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.forge_v4;
    let desk = &state.desk;
    let now = state.now();
    let mut sections = Vec::new();
    let mark = |card: &Card, mark: StateMark| {
        state_mark(format!("forge-mark:{}", card.id), mark, px(14.0))
    };
    let waiting: Vec<AnyElement> = desk
        .cards
        .iter()
        .filter(|card| card.needs_you())
        .map(|card| {
            let about = match &card.creating {
                Some(creating) if card.state == CardState::Creating => {
                    let step = steps::NAMES[creating.step];
                    if creating.conflict {
                        format!("{step} · an architecture conflict to decide")
                    } else {
                        format!("being created · stopped at {step}")
                    }
                }
                _ if card.state == CardState::Review => {
                    let open = card.unproven().count();
                    if open == 0 {
                        "review the delivery".into()
                    } else {
                        format!(
                            "review the delivery · {} without evidence",
                            count(open, "criterion", "criteria")
                        )
                    }
                }
                _ if card.correction().is_some() => "the correction waits for you".into(),
                _ => "its run waits for you".into(),
            };
            feature_row("needs", mark(card, StateMark::NeedsYou), card, about, cx)
        })
        .collect();
    let nothing = waiting.is_empty();
    sections.push(
        section("Needs you", (!nothing).then(|| number(waiting.len())))
            .children(waiting)
            .when(nothing, |section| section.child(quiet("Nothing now.")))
            .into_any_element(),
    );
    let running: Vec<AnyElement> = desk
        .cards
        .iter()
        .filter_map(|card| {
            let who = card.live.as_ref().or_else(|| {
                let creating = card.creating.as_ref()?;
                creating.working.as_ref()
            })?;
            let about = if card.state == CardState::Creating {
                format!("{who} · being created")
            } else {
                format!("{who} · {} of {}", card.done, card.total)
            };
            Some(feature_row(
                "running",
                mark(card, StateMark::Running),
                card,
                about,
                cx,
            ))
        })
        .collect();
    if !running.is_empty() {
        sections.push(
            section("Running now", None)
                .children(running)
                .into_any_element(),
        );
    }
    let failing: Vec<AnyElement> = desk
        .cards
        .iter()
        .filter(|card| card.health == Some(Health::Failing))
        .map(|card| {
            let run = card.runs.iter().find(|run| !run.creation);
            let about = run.map(|run| run.words.clone()).unwrap_or_default();
            feature_row("failing", mark(card, StateMark::Failed), card, about, cx)
        })
        .collect();
    if !failing.is_empty() {
        sections.push(
            section("Failing", None)
                .children(failing)
                .into_any_element(),
        );
    }
    let blocked: Vec<AnyElement> = desk
        .cards
        .iter()
        .filter(|card| {
            card.health == Some(Health::Blocked)
                || (card.column == Column::Now && desk.past_the_limit(&card.id))
        })
        .map(|card| {
            let about = if card.waits.is_empty() {
                "waits for a place in Now".into()
            } else {
                format!("waits for {}", titles(&card.waits))
            };
            feature_row(
                "blocked",
                icon(Icon::Lock, px(13.0), theme::amber()),
                card,
                about,
                cx,
            )
        })
        .collect();
    if !blocked.is_empty() {
        sections.push(
            section("Blocked", None)
                .children(blocked)
                .into_any_element(),
        );
    }
    let week: Vec<&Card> = desk.column(Column::Delivered).collect();
    if !week.is_empty() {
        let all = week.len();
        let rows: Vec<AnyElement> = week
            .into_iter()
            .take(WEEK)
            .map(|card| {
                let (at, reason) = card.delivered.clone().unwrap_or((now, None));
                let mut about = when(at, now);
                if reason.is_some() {
                    about.push_str(" · closed with a reason");
                }
                feature_row("delivered", mark(card, StateMark::Done), card, about, cx)
            })
            .collect();
        sections.push(
            section("Delivered this week", Some(number(all)))
                .children(rows)
                .into_any_element(),
        );
    }
    sections.extend(archived(model, cx));
    sections
}

/// What was archived, folded: a feature may come back with its brief.
fn archived(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.forge_v4;
    let features = &state.read.snapshot.features;
    let archived: Vec<_> = features
        .iter()
        .filter(|feature| feature.state == ikore_core::feature_forge::FeatureState::Archived)
        .collect();
    if archived.is_empty() {
        return None;
    }
    let open = state.archived_open;
    let free = state.busy.is_none();
    let head = line("forge-archived".into())
        .on_click(cx.listener(|model, _, _, cx| {
            model.forge_v4.archived_open = !model.forge_v4.archived_open;
            cx.notify();
        }))
        .text_color(theme::text_muted())
        .child(icon(
            if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            px(12.0),
            theme::text_subtle(),
        ))
        .child("Archived")
        .child(number(archived.len()));
    let rows: Vec<AnyElement> = archived
        .into_iter()
        .filter(|_| open)
        .map(|feature| {
            let id = feature.id.clone();
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.5))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(feature.title.clone()))
                        .children(feature.archive_reason.clone().map(|reason| {
                            div()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(theme::text_subtle())
                                .child(reason)
                        })),
                )
                .child(button(
                    format!("forge-reopen:{id}"),
                    None,
                    "Reopen",
                    ButtonVariant::Ghost,
                    free,
                    cx,
                    move |model, _, cx| {
                        model.do_in_forge(
                            super::acts::Act::Reopen {
                                feature: id.clone(),
                            },
                            cx,
                        );
                    },
                ))
                .into_any_element()
        })
        .collect();
    Some(
        div()
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(head)
            .children(rows)
            .into_any_element(),
    )
}

/// Where the feature is, and where else it may go: the board without the pointer.
fn waves(model: &AppModel, card: &Card, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    if !card.can_move() {
        return None;
    }
    let free = model.forge_v4.busy.is_none();
    let chips = [Column::Arriving, Column::Now, Column::Next, Column::Later].map(|column| {
        let on = card.column == column;
        let id = card.id.clone();
        button(
            format!("forge-put:{}", column.id()),
            None,
            column.words(),
            if on {
                ButtonVariant::Secondary
            } else {
                ButtonVariant::Ghost
            },
            free,
            cx,
            move |model, _, cx| {
                if !on {
                    model.put_in_column(&id, column, None, cx);
                }
            },
        )
    });
    Some(
        section("Wave", None)
            .child(div().flex().flex_wrap().gap(px(4.0)).children(chips))
            .into_any_element(),
    )
}

// ------------------------------------------------------------------ a feature, a task

fn feature_tab(model: &AppModel, card: &Card, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.forge_v4;
    let now = state.now();
    let on_page = state.place == Place::Feature(card.id.clone());
    if on_page {
        let mut sections = agreed(model, card);
        sections.extend(waves(model, card, cx));
        return sections;
    }
    let mut meta = vec![state_chip(card.state).into_any_element()];
    if let Some(creating) = card
        .creating
        .as_ref()
        .filter(|_| card.state == CardState::Creating)
    {
        meta.push(
            div()
                .child(format!("at {}", steps::NAMES[creating.step]))
                .into_any_element(),
        );
    }
    meta.extend(
        card.health
            .map(|health| health_words(health).into_any_element()),
    );
    let id = card.id.clone();
    let actions = vec![
        button(
            "forge-panel-open",
            None,
            if card.state == CardState::Creating {
                "Continue"
            } else if card.state == CardState::Review {
                "Review the delivery"
            } else {
                "Open the delivery"
            },
            ButtonVariant::Secondary,
            true,
            cx,
            move |model, _, cx| model.open_forge_feature(&id, cx),
        )
        .into_any_element(),
    ];
    let mut sections = vec![head(card.title.clone(), meta, actions).into_any_element()];
    if card.state != CardState::Creating {
        sections.push(
            section("Progress", None)
                .child(fact(
                    "Tasks",
                    format!("{} of {} done", card.done, card.total),
                ))
                .child(fact(
                    "Criteria",
                    format!("{} of {} proven", card.proven(), card.criteria.len()),
                ))
                .child(fact("Waits for", titles(&card.waits)))
                .child(fact("Frees", titles(&card.frees)))
                .child(fact("Level", level_words(card.level).to_owned()))
                .into_any_element(),
        );
    }
    sections.extend(waves(model, card, cx));
    if !card.runs.is_empty() {
        let rows: Vec<AnyElement> = card
            .runs
            .iter()
            .take(6)
            .map(|run| {
                let id = run.id.clone();
                row(
                    format!("forge-panel-run:{id}"),
                    state_mark(
                        format!("forge-panel-mark:{id}"),
                        run_mark(run.status),
                        px(14.0),
                    ),
                    run.words.clone(),
                    format!("{} · {}", run.about, when(run.at, now)),
                    move |model, cx| model.see_run_in_pulsations(&id, cx),
                    cx,
                )
            })
            .collect();
        sections.push(section("Runs", None).children(rows).into_any_element());
    }
    sections
}

/// Beside the page of a feature, what the page does not say: what was agreed when it was made.
fn agreed(model: &AppModel, card: &Card) -> Vec<AnyElement> {
    let features = &model.forge_v4.read.snapshot.features;
    let Some(feature) = features.iter().find(|feature| feature.id == card.id) else {
        return Vec::new();
    };
    let brief = &feature.brief;
    let mut sections = Vec::new();
    let mut words = |name: &'static str, text: &str| {
        // The page opens with the summary.
        if !text.trim().is_empty() && text.trim() != card.summary.trim() {
            sections.push(
                section(name, None)
                    .child(
                        div()
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .child(text.to_owned()),
                    )
                    .into_any_element(),
            );
        }
    };
    words("For whom", &brief.audience);
    words("Behavior", &brief.behavior);
    words("In scope", &brief.scope);
    words("Out of scope", &brief.exclusions);
    if !brief.decisions.is_empty() {
        sections.push(
            section("Decisions", Some(number(brief.decisions.len())))
                .children(brief.decisions.iter().map(|words| item(words.clone())))
                .into_any_element(),
        );
    }
    let assumed: Vec<String> = brief
        .assumptions
        .iter()
        .map(|assumption| assumption.text.clone())
        .collect();
    if !assumed.is_empty() {
        sections.push(
            section("Assumptions", Some(number(assumed.len())))
                .children(assumed.into_iter().map(item))
                .into_any_element(),
        );
    }
    sections.push(
        section("Structure", None)
            .child(fact("Level", level_words(card.level).to_owned()))
            .into_any_element(),
    );
    sections
}

/// A line of a list, with its dot.
fn item(words: String) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(9.0))
        .text_size(px(12.5))
        .line_height(px(18.0))
        .child(
            div()
                .flex_shrink_0()
                .mt(px(7.0))
                .size(px(4.0))
                .rounded_full()
                .bg(theme::text_subtle()),
        )
        .child(div().flex_1().min_w_0().child(words))
}

fn task_tab(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.forge_v4;
    let Some(task) = state.task.as_deref().and_then(|id| state.desk.task(id)) else {
        return Vec::new();
    };
    let run = task.run.as_deref().and_then(|id| {
        let run = state.read.runs.iter().find(|run| run.id == id)?;
        Some((id.to_owned(), super::desk::run_words(run)))
    });
    let mut actions = Vec::new();
    if let Some((id, _)) = run.clone() {
        actions.push(
            button(
                "forge-task-run",
                Some(Icon::Activity),
                "See the run",
                ButtonVariant::Secondary,
                true,
                cx,
                move |model, _, cx| model.see_run_in_pulsations(&id, cx),
            )
            .into_any_element(),
        );
    }
    if task.state == TaskState::Ready && !state.demo {
        let id = task.id.clone();
        actions.push(
            button(
                "forge-edit-task",
                Some(Icon::Pencil),
                "Edit",
                ButtonVariant::Ghost,
                true,
                cx,
                move |model, _, cx| {
                    model.forge_action(crate::forge::ForgeAction::EditTask(id.clone()), cx);
                },
            )
            .into_any_element(),
        );
    }
    let mut sections = vec![
        head(
            task.title.clone(),
            vec![
                task_chip(task.state).into_any_element(),
                div().child(kind_words(task.kind)).into_any_element(),
            ],
            actions,
        )
        .into_any_element(),
    ];
    if !task.about.trim().is_empty() && task.about.trim() != task.title.trim() {
        sections.push(
            section("What it asks", None)
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .child(task.about.clone()),
                )
                .into_any_element(),
        );
    }
    if !task.criteria.is_empty() {
        sections.push(
            section("Done when", None)
                .children(task.criteria.iter().cloned().map(item))
                .into_any_element(),
        );
    }
    let mut place = section("Its place", None);
    match &task.feature {
        Some((id, title, column)) => {
            let id = id.clone();
            place = place.child(
                line("forge-task-feature".into())
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.open_forge_feature(&id, cx);
                    }))
                    .child(icon(Icon::Hammer, px(13.0), theme::text_muted()))
                    .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                    .child(mono(column.words())),
            );
        }
        None => place = place.child(quiet("Loose: it belongs to no feature.")),
    }
    if !task.waits.is_empty() {
        place = place.child(fact("Waits for", task.waits.join(", ")));
    }
    if !task.after.is_empty() {
        place = place.child(fact("Comes after", task.after.join(", ")));
    }
    if let Some((_, words)) = run {
        place = place.child(fact("Run", words));
    }
    if task.state == TaskState::Ready && task.waits.is_empty() && task.after.is_empty() {
        place = place.child(fact("In a batch", "can go now".into()));
    }
    sections.push(place.into_any_element());
    sections
}

// ------------------------------------------------------------------ the journey

fn journey_tab(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.forge_v4;
    let Some(read) = state.current() else {
        return vec![
            head("A new feature".into(), Vec::new(), Vec::new()).into_any_element(),
            section("What happens", None)
                .children(
                    [
                        ("Amber", "asks one question at a time and writes the brief"),
                        ("Compass", "writes the criteria and the tasks"),
                        ("Prumo", "checks the plan before you see it"),
                        ("Sextant", "weighs it and finds what it waits for"),
                    ]
                    .map(|(name, about)| fact(name, about.into())),
                )
                .into_any_element(),
        ];
    };
    let standing = Standing::of(read);
    let sure = steps::settled_by_agent(read, &state.desk);
    let (tone, soft) = if standing.stopped {
        (theme::text_muted(), theme::surface_hover())
    } else if standing.working.is_some() {
        (theme::running(), theme::running_soft())
    } else {
        (theme::needs(), theme::needs_soft())
    };
    let run = read.view.execution_id.clone();
    let free = state.busy.is_none();
    let creation = read.view.id.clone();
    let mut actions = vec![
        button(
            "forge-see-creation",
            Some(Icon::Activity),
            "See in Pulsations",
            ButtonVariant::Secondary,
            true,
            cx,
            move |model, _, cx| model.see_run_in_pulsations(&run, cx),
        )
        .into_any_element(),
    ];
    if !standing.stopped && standing.halt.is_none() {
        actions.push(
            button(
                "forge-stop-creation",
                None,
                "Stop",
                ButtonVariant::Ghost,
                free,
                cx,
                move |model, _, cx| {
                    model.do_in_forge(
                        super::acts::Act::Stop {
                            creation: creation.clone(),
                        },
                        cx,
                    );
                },
            )
            .into_any_element(),
        );
    }
    let mut sections = vec![
        head(
            super::journey::title(model),
            vec![
                chip(standing.words(), tone, soft).into_any_element(),
                mono(format!("#{}", read.number)).into_any_element(),
            ],
            actions,
        )
        .into_any_element(),
    ];
    let rows: Vec<AnyElement> = steps::NAMES
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let here = index == standing.step && !standing.done[index];
            let mark = if standing.done[index] {
                StateMark::Done
            } else if here && standing.working.is_some() {
                StateMark::Running
            } else if here && !standing.stopped {
                StateMark::NeedsYou
            } else {
                StateMark::Queued
            };
            let about = if standing.done[index] {
                String::new()
            } else if sure[index] {
                "an agent settled it; you check it".into()
            } else {
                String::new()
            };
            row(
                format!("forge-journey-step:{index}"),
                state_mark(format!("forge-step-mark:{index}"), mark, px(14.0)),
                name.to_owned(),
                about,
                move |model, cx| model.go_to_step(index, cx),
                cx,
            )
        })
        .collect();
    sections.push(section("Steps", None).children(rows).into_any_element());
    let missing = if standing.stopped {
        Vec::new()
    } else {
        steps::missing(read)
    };
    sections.extend((!standing.stopped).then(|| {
        section("Missing", None)
            .children(
                missing
                    .iter()
                    .map(|words| item((*words).to_owned()).text_color(theme::text_muted())),
            )
            .when(missing.is_empty(), |section| {
                section.child(quiet("Nothing: create it in Ready."))
            })
            .into_any_element()
    }));
    let balance = |spent: i64, all: i64| spent as f32 / all.max(1) as f32;
    let used = balance(read.view.spent_tokens, read.view.budget_tokens)
        .max(balance(read.spent_ms, read.budget_ms));
    sections.push(
        section(
            "Balance",
            Some(info_tip(
                "forge-balance",
                "Each creation has tokens and minutes of its own. When either ends it pauses, and \
                 you may give it a little more.",
            )),
        )
        .child(
            div()
                .h(px(3.0))
                .w_full()
                .rounded_full()
                .bg(theme::border())
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .w(gpui::relative(used.clamp(0.0, 1.0)))
                        .bg(if used >= 0.9 {
                            theme::warning()
                        } else {
                            theme::text_subtle()
                        }),
                ),
        )
        .child(fact(
            "Tokens",
            format!(
                "{} of {}",
                amount(read.view.spent_tokens),
                amount(read.view.budget_tokens)
            ),
        ))
        .child(fact(
            "Work",
            format!(
                "{} of {}",
                duration(read.spent_ms),
                duration(read.budget_ms)
            ),
        ))
        .into_any_element(),
    );
    sections
}

fn role(id: &str) -> &'static str {
    match id {
        AMBER => "talks with you and writes the brief",
        COMPASS => "writes the plan",
        PRUMO => "checks the plan",
        SEXTANT => "assesses the plan and compares it",
        _ => "",
    }
}

/// The four agents, what each one spent and what it looked for in Sky (`N253`).
fn agents_tab(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.forge_v4;
    let Some(read) = state.current() else {
        return vec![
            section("Agents", None)
                .child(quiet(
                    "Amber, Compass, Prumo and Sextant begin when you send the first words.",
                ))
                .into_any_element(),
        ];
    };
    let mut sections: Vec<AnyElement> = read
        .agents
        .iter()
        .map(|agent| {
            let mark = match agent.status.as_str() {
                "running" => StateMark::Running,
                "completed" | "reused" => StateMark::Done,
                "failed" => StateMark::Failed,
                "cancelled" => StateMark::Cancelled,
                _ => StateMark::Queued,
            };
            let selector = format!("forge-agent:{}", agent.id);
            let mut facts = Vec::new();
            if agent.runs > 0 {
                facts.push(count(agent.runs as usize, "turn", "turns"));
            }
            if agent.tokens > 0 {
                facts.push(tokens(u64::try_from(agent.tokens).ok()));
            }
            let found: Vec<String> = agent
                .searches
                .iter()
                .map(|search| {
                    format!(
                        "{}: {}",
                        search.kind.replace('_', " "),
                        count(search.found as usize, "item", "items")
                    )
                })
                .collect();
            div()
                .debug_selector(move || selector.clone())
                .flex_shrink_0()
                .px(px(14.0))
                .py(px(12.0))
                .border_b_1()
                .border_color(theme::border())
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(13.5))
                        .child(agent_dot(&agent.id))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(agent.name.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(theme::text_subtle())
                                .child(format!("{} · {}", agent.backend, agent.model)),
                        )
                        .child(state_mark(
                            format!("forge-agent-mark:{}", agent.id),
                            mark,
                            px(14.0),
                        )),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .text_color(theme::text_muted())
                        .child(role(&agent.id)),
                )
                .when(!facts.is_empty(), |agent| {
                    agent.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme::text_subtle())
                            .child(facts.join(" · ")),
                    )
                })
                .when(!found.is_empty(), |agent| {
                    agent.child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(7.0))
                            .text_size(px(12.0))
                            .line_height(px(17.0))
                            .text_color(theme::text_subtle())
                            .child(div().flex_shrink_0().pt(px(2.0)).child(icon(
                                Icon::Sparkles,
                                px(12.0),
                                theme::accent(),
                            )))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(format!("Sky · {}", found.join(", "))),
                            ),
                    )
                })
                .children(agent.error.clone().map(|error| {
                    div()
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(theme::danger())
                        .child(error)
                }))
                .into_any_element()
        })
        .collect();
    let refused = refusals(read);
    if !refused.is_empty() {
        sections.push(
            section(
                "What you sent back",
                Some(info_tip(
                    "forge-refusals",
                    "A reason that comes back in many features is worth writing in the request of \
                     the agent.",
                )),
            )
            .children(refused.into_iter().map(|(card, words)| {
                div()
                    .flex()
                    .flex_col()
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .child(div().child(words))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme::text_subtle())
                            .child(card),
                    )
            }))
            .into_any_element(),
        );
    }
    sections.push(
        div()
            .px(px(14.0))
            .py(px(12.0))
            .flex()
            .child(button(
                "forge-improve",
                Some(Icon::Pencil),
                "Change what they are asked",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| {
                    model.select_view(AppView::Agents, cx);
                    let tiles = &model.pipelines_v4.tiles;
                    let tile = tiles
                        .iter()
                        .find(|tile| tile.id.ends_with("create-feature"));
                    if let Some(id) = tile.map(|tile| tile.id.clone()) {
                        model.open_pipeline_in_v4(id, None, cx);
                    }
                },
            ))
            .into_any_element(),
    );
    sections
}

/// Cards sent back, with the reason: the title of the card and the words.
fn refusals(read: &CreationReading) -> Vec<(String, String)> {
    let Some((_, plan)) = &read.view.plan else {
        return Vec::new();
    };
    let title = |id: &str| {
        plan.tasks
            .iter()
            .find(|task| task.id == id)
            .map(|task| task.title.clone())
            .or_else(|| {
                let criterion = plan.criteria.iter().find(|each| each.id == id)?;
                Some(criterion.outcome.clone())
            })
    };
    read.plan_cards
        .iter()
        .filter(|(_, card)| card.decision != CardDecision::Accept)
        .filter_map(|(id, card)| Some((title(id)?, card.note.clone()?)))
        .collect()
}
