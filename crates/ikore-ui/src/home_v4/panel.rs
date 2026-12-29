//! The panel of the Home (`R77`): the run behind what is chosen, the charts of the week and the
//! state of the system. What the queue already says beside it is not said again.

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use ikore_core::persistence_service::NeedsYouItem;
use ikore_core::terminals::{CliAvailabilityState, CliBackend};

use super::story::{Aim, Line, Project, compact};
use super::trip::Go;
use super::{Chart, Picked, Tab, charts, line_key, queue_key};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::icons::Icon;
use crate::needs_you::words;
use crate::pulsations_v4::history::{Ms, State, duration, tokens};
use crate::pulsations_v4::timeline::{clock, day_name, when};
use crate::pulsations_v4::view::state_chip;
use crate::settings::SettingsPage;
use crate::theme;
use crate::widgets::{ButtonVariant, StateMark, icon, info_tip, small_btn, state_mark};

/// Steps of a run the panel tells, the last ones.
const STEPS: usize = 14;

pub(crate) const CHARTS: [Chart; 5] = [
    Chart::Tokens,
    Chart::Runs,
    Chart::Failures,
    Chart::Typical,
    Chart::Rework,
];

pub(crate) fn chart_id(chart: Chart) -> &'static str {
    match chart {
        Chart::Tokens => "tokens",
        Chart::Runs => "runs",
        Chart::Failures => "failures",
        Chart::Typical => "typical",
        Chart::Rework => "rework",
    }
}

/// Where the chart is among the sections of the tab.
pub(crate) fn chart_place(chart: Chart) -> usize {
    CHARTS
        .iter()
        .position(|known| *known == chart)
        .unwrap_or_default()
}

pub(crate) fn panel(model: &AppModel, hide: AnyElement, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.home_v4;
    let tabs = [
        (Tab::Item, "item", "Item"),
        (Tab::Week, "week", "Week"),
        (Tab::System, "system", "System"),
    ]
    .map(|(tab, id, label)| {
        crate::work_panel::tab_frame(format!("home-tab:{id}"), state.tab == tab)
            .on_click(cx.listener(move |model, _, _, cx| {
                model.home_v4.tab = tab;
                model.home_v4.panel_scroll.set_offset(Default::default());
                cx.notify();
            }))
            .child(label)
            .when(tab == Tab::System && trouble(model, cx).is_some(), |tab| {
                tab.child(div().size(px(6.0)).rounded_full().bg(theme::warning()))
            })
    });
    let sections = match state.tab {
        Tab::Item => item(model, cx),
        Tab::Week => week(model),
        Tab::System => system(model, cx),
    };
    div()
        .id("home-panel")
        .debug_selector(|| "home-panel".into())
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
                .divider(Side::Bottom)
                .flex()
                .items_center()
                .children(tabs)
                .child(div().flex_1())
                .child(hide),
        )
        .child(
            crate::steady::steady(
                "home-panel-steady",
                format!("{:?}:{:?}:{:?}", state.tab, state.picked, state.open),
                div()
                    .id("home-panel-scroll")
                    .debug_selector(|| "home-panel-scroll".into())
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
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(5.0))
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
                .child(title)
                .children(about),
        )
}

fn head(place: String, title: String, meta: Vec<AnyElement>, actions: Vec<AnyElement>) -> Div {
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(12.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .truncate()
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(place),
        )
        .child(
            div()
                .text_size(px(16.0))
                .line_height(px(21.0))
                .font_weight(theme::strong())
                .child(title),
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
                    .mt(px(4.0))
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(actions),
            )
        })
}

fn note(words: impl Into<SharedString>) -> AnyElement {
    div()
        .text_size(px(12.5))
        .line_height(px(18.0))
        .text_color(theme::text_muted())
        .child(words.into())
        .into_any_element()
}

fn go_button(
    id: &'static str,
    glyph: Icon,
    label: &'static str,
    go: Go,
    key: String,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    small_btn(
        id,
        label,
        ButtonVariant::Secondary,
        true,
        cx,
        move |model, window, cx| model.go_from_home(go.clone(), &key, window, cx),
    )
    .child(icon(glyph, px(12.0), theme::text_muted()))
    .flex_row_reverse()
    .into_any_element()
}

/// The same run, seen by each screen that shows it (`N189`).
fn ways(project: &str, run: &str, key: &str, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let (project, run) = (project.to_owned(), run.to_owned());
    vec![
        go_button(
            "home-see-pulsations",
            Icon::Activity,
            "Pulsations",
            Go::Run {
                project: project.clone(),
                run: run.clone(),
                review: false,
            },
            key.to_owned(),
            cx,
        ),
        go_button(
            "home-see-canvas",
            Icon::Workflow,
            "Canvas",
            Go::Canvas {
                project: project.clone(),
                run: run.clone(),
            },
            key.to_owned(),
            cx,
        ),
        go_button(
            "home-see-logs",
            Icon::ScrollText,
            "Logs",
            Go::Logs { project, run },
            key.to_owned(),
            cx,
        ),
    ]
}

// ------------------------------------------------------------------ the item

fn item(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let state = &model.home_v4;
    match &state.picked {
        Some(Picked::Run { project, run }) => {
            let known = state
                .project(project)
                .and_then(|project| Some((project, project.pulses.run_by_id(run)?)));
            if let Some((project, index)) = known {
                return run_sections(model, project, index, &super::strip_key(&project.id), cx);
            }
        }
        Some(Picked::Line(id)) => {
            if let Some(line) = state.lines.iter().find(|line| line.id == *id) {
                return line_sections(model, line, cx);
            }
        }
        None => {}
    }
    let open = state
        .open
        .as_deref()
        .and_then(|id| model.needs_you.item(id));
    if let Some(item) = open {
        return need_sections(model, item, cx);
    }
    on_now(model, cx)
}

/// Nothing waits and nothing was chosen: what runs is what there is to look at.
fn on_now(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let now = model.home_v4.now();
    let mut rows: Vec<AnyElement> = Vec::new();
    for project in model.home_v4.shown() {
        for run in project.runs().filter(|run| run.data.end_ms.is_none()) {
            let state = run.state_at(now);
            let who = run
                .agents()
                .filter(|agent| {
                    crate::pulsations_v4::history::agent_at(agent, now) == State::Running
                })
                .map(|agent| agent.name.clone())
                .collect::<Vec<_>>()
                .join(" and ");
            let about = if who.is_empty() {
                format!("{} · {}", project.name, state.words())
            } else {
                format!("{} · {who}", project.name)
            };
            let selector = format!("home-now:{}", run.data.id);
            let (of, id) = (project.id.clone(), run.data.id.clone());
            rows.push(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .tab_index(0)
                    .mx(px(-7.0))
                    .px(px(7.0))
                    .py(px(5.0))
                    .rounded(px(7.0))
                    .row_corners()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .hover(|row| row.bg(theme::hover_bg()))
                    .focus_row(theme::hover_bg())
                    .on_click(cx.listener(move |model, _, _, cx| {
                        model.pick_on_home(
                            Some(Picked::Run {
                                project: of.clone(),
                                run: id.clone(),
                            }),
                            cx,
                        );
                    }))
                    .child(state_mark(
                        format!("home-now-mark:{}", run.data.id),
                        crate::pulsations_v4::view::mark_of(state),
                        px(13.0),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().child(run.label()))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(theme::text_muted())
                                    .child(about),
                            ),
                    )
                    .child(time_words(duration(now - run.data.start_ms)))
                    .into_any_element(),
            );
        }
    }
    let nothing = rows.is_empty();
    vec![
        section("On now", None)
            .when(nothing, |section| {
                section.child(note(
                    "Nothing runs. Choose a line, or a pulse, and what is behind it comes here.",
                ))
            })
            .children(rows)
            .into_any_element(),
    ]
}

fn need_sections(
    model: &AppModel,
    item: &NeedsYouItem,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let known = item.run.as_ref().and_then(|run| {
        let project = model.home_v4.project(&item.project_id)?;
        Some((project, project.pulses.run_by_id(&run.execution_id)?))
    });
    if let Some((project, index)) = known {
        return run_sections(model, project, index, &queue_key(&item.id), cx);
    }
    // Not a run, or one the Home did not read yet: what is known of it.
    let now = model.home_v4.now();
    let since = item
        .since
        .as_deref()
        .and_then(super::story::moment)
        .map(|since| {
            div()
                .child(format!("since {}", when(since, now)))
                .into_any_element()
        });
    let chip = match words::mark(item) {
        StateMark::WaitingQuota => State::WaitingQuota,
        StateMark::Failed => State::Failed,
        _ => State::NeedsYou,
    };
    let mut meta = vec![state_chip(chip)];
    meta.extend(since);
    let mut sections = vec![
        head(
            item.project_name.clone(),
            words::place(item),
            meta,
            Vec::new(),
        )
        .into_any_element(),
    ];
    if let Some(about) = kind_words(item) {
        sections.push(
            section("Why it is here", None)
                .child(note(about))
                .into_any_element(),
        );
    }
    sections
}

/// What a wait that is not a run is about.
fn kind_words(item: &NeedsYouItem) -> Option<&'static str> {
    use ikore_core::persistence_service::{CardKind, FeatureAsk, Need};
    Some(match &item.need {
        Need::ObservedDecision { .. } => {
            "The app saw this in the code while it charted the project. Once you accept it, the \
             Forge checks every new feature against it."
        }
        Need::Architecture { card, .. } => match card.kind {
            CardKind::ManualException => {
                "A change made by hand goes against a rule you accepted. The rule is checked at \
                 each commit, without tokens."
            }
            CardKind::ExceptionExpired => {
                "You accepted this exception until a date, and the date came."
            }
            CardKind::UpdatePortrait => {
                "The portrait of the architecture is older than what the code looks like now."
            }
            CardKind::PortraitPart => {
                "Every module of this part has its Star, so its portrait can be made."
            }
        },
        Need::Feature { ask, .. } => match ask {
            FeatureAsk::ReviewPlan => {
                "The plan was written under a rule that is not the same any more."
            }
            FeatureAsk::FullAnalysis => {
                "“Break now” left the full comparison for after the delivery."
            }
            FeatureAsk::SavePatterns => {
                "The project has no rules yet, and this plan leaned on patterns of the code."
            }
        },
        Need::CreationStopped { .. } => {
            "The creation of a feature stopped before its end. Everything it wrote is kept."
        }
        _ => return None,
    })
}

fn run_sections(
    model: &AppModel,
    project: &Project,
    index: usize,
    key: &str,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let now = model.home_v4.now();
    let run = &project.pulses.runs[index];
    let current = run.state_at(now);
    let began = format!("began {}", when(run.data.start_ms, now));
    let mut place = project.name.clone();
    if let Some(branch) = &run.data.branch {
        place.push_str(&format!(" · {branch}"));
    }
    let mut sections = vec![
        head(
            place,
            run.label(),
            vec![state_chip(current), div().child(began).into_any_element()],
            ways(&project.id, &run.data.id, key, cx),
        )
        .into_any_element(),
    ];
    if let Some(title) = &run.data.title {
        sections.push(
            section("What it is about", None)
                .child(
                    div()
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .child(title.clone()),
                )
                .into_any_element(),
        );
    }
    // A run that waits and is not the open one of the queue says how to answer it.
    let waiting = model
        .home_queue()
        .into_iter()
        .find(|item| {
            item.run
                .as_ref()
                .is_some_and(|known| known.execution_id == run.data.id)
        })
        .filter(|item| model.home_v4.open.as_deref() != Some(item.id.as_str()));
    if let Some(item) = waiting {
        let id = item.id.clone();
        sections.push(
            section("It waits for you", None)
                .child(note(words::title(item)))
                .child(div().pt(px(4.0)).flex().child(small_btn(
                    "home-open-need",
                    "Open in the queue",
                    ButtonVariant::Primary,
                    true,
                    cx,
                    move |model, _, cx| model.open_in_home_queue(&id, cx),
                )))
                .into_any_element(),
        );
    }
    let agents: Vec<AnyElement> = run
        .agents()
        .map(|agent| {
            let state = crate::pulsations_v4::history::agent_at(agent, now);
            let time = crate::pulsations_v4::history::worked(agent, now);
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .py(px(3.0))
                .text_size(px(12.5))
                .child(state_mark(
                    format!("home-agent:{}", agent.agent_id),
                    crate::pulsations_v4::view::mark_of(state),
                    px(12.0),
                ))
                .child(div().flex_shrink_0().child(agent.name.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::text_subtle())
                        .children(agent.model.clone()),
                )
                .child(time_words(duration(time)))
                .into_any_element()
        })
        .collect();
    if !agents.is_empty() {
        let used = run.tokens().map(|used| {
            div()
                .font_weight(FontWeight::NORMAL)
                .text_color(theme::text_subtle())
                .child(format!("· {}", tokens(Some(used))))
                .into_any_element()
        });
        sections.push(section("Agents", used).children(agents).into_any_element());
    }
    sections.push(story(project, index, now));
    sections
}

fn time_words(text: String) -> Div {
    div()
        .flex_shrink_0()
        .font_family(theme::code_font())
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(text)
}

/// The day over the first moment of each one, and none when everything was today.
pub(crate) fn days_told(days: impl Iterator<Item = String>) -> Vec<Option<String>> {
    let mut before = "today".to_owned();
    days.map(|day| {
        let told = (day != before).then(|| day.clone());
        before = day;
        told
    })
    .collect()
}

/// What happened in the run, in order, the end always there.
fn story(project: &Project, index: usize, now: Ms) -> AnyElement {
    let moments = project.pulses.story(index);
    let skipped = moments.len().saturating_sub(STEPS);
    // The hour is enough for a run of today. One that began before says each day once.
    let days: Vec<Option<String>> = days_told(
        moments
            .iter()
            .skip(skipped)
            .map(|moment| day_name(moment.at, now)),
    );
    section("The run", None)
        .when(skipped > 0, |section| {
            section.child(note(format!(
                "{} before these.",
                words::count(skipped, "step", "steps")
            )))
        })
        .children(
            moments
                .into_iter()
                .skip(skipped)
                .zip(days)
                .map(|(moment, day)| {
                    // The v4 says the day on every line of a run that is not of today.
                    let v4 = crate::appearance::profiles::active().is_v4();
                    let time = if v4 && day_name(moment.at, now) != "today" {
                        time_words(when(moment.at, now)).w(px(82.0))
                    } else {
                        time_words(clock(moment.at)).w(px(36.0))
                    };
                    div()
                        .flex()
                        .flex_col()
                        .children(day.filter(|_| !v4).map(|day| {
                            div()
                                .pt(px(4.0))
                                .text_size(px(11.0))
                                .text_color(theme::text_subtle())
                                .child(day)
                        }))
                        .child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(10.0))
                                .py(px(3.0))
                                .text_size(px(12.5))
                                .line_height(px(17.0))
                                .child(time)
                                .child(div().flex_1().min_w_0().child(moment.text)),
                        )
                }),
        )
        .into_any_element()
}

fn line_sections(model: &AppModel, line: &Line, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let seen = model.home_v4.has_seen(line);
    let place = match &line.project {
        Some((_, name)) => format!("{name} · {}", line.group.words().to_lowercase()),
        None => line.group.words().to_owned(),
    };
    let id = line.id.clone();
    let go = (line.aim != Aim::Nowhere).then(|| {
        small_btn(
            "home-follow",
            line.aim.words(),
            ButtonVariant::Primary,
            true,
            cx,
            move |model, window, cx| model.follow_home_line(&id, window, cx),
        )
        .into_any_element()
    });
    let mut sections = vec![
        head(
            place,
            line.words.clone(),
            vec![
                div()
                    .child(if seen {
                        "you already saw it"
                    } else {
                        "new to you"
                    })
                    .into_any_element(),
            ],
            go.into_iter().collect(),
        )
        .into_any_element(),
    ];
    let known = line.project.as_ref().zip(line.run.as_ref());
    let Some((project, run)) = known.and_then(|((id, _), run)| {
        let project = model.home_v4.project(id)?;
        Some((project, project.pulses.run_by_id(run)?))
    }) else {
        return sections;
    };
    let id = &project.pulses.runs[run].data.id;
    if let Some(files) = project.files.get(id) {
        let more = files.count - files.paths.len();
        sections.push(
            section("Files it changed", None)
                .children(files.paths.iter().map(|path| {
                    div()
                        .h(px(21.0))
                        .flex()
                        .items_center()
                        .child(crate::component_tree::path_text(path))
                }))
                .when(more > 0, |list| {
                    list.child(note(format!(
                        "and {}",
                        words::count(more, "more file", "more files")
                    )))
                })
                .into_any_element(),
        );
    }
    sections.extend(
        run_sections(model, project, run, &line_key(&line.id), cx)
            .into_iter()
            .skip(1),
    );
    sections
}

// ------------------------------------------------------------------ the week

fn week(model: &AppModel) -> Vec<AnyElement> {
    let state = &model.home_v4;
    let week = &state.week;
    let names: Vec<String> = week
        .days
        .iter()
        .enumerate()
        .map(|(index, day)| {
            if index + 1 == week.days.len() {
                "today".to_owned()
            } else {
                day.format("%a").to_string()
            }
        })
        .collect();
    let dates: Vec<String> = week
        .days
        .iter()
        .map(|day| day.format("%a %-d").to_string())
        .collect();
    let told = |words: Vec<String>| -> Vec<String> {
        dates
            .iter()
            .zip(words)
            .map(|(day, words)| format!("{day}: {words}"))
            .collect()
    };
    let (strong, soft) = (charts::strong(), charts::soft());
    let picked = |chart: Chart, section: Div| {
        section
            .debug_selector(move || format!("home-chart:{}", chart_id(chart)))
            // The chosen one is held by a line, as what is open in a sheet is.
            .relative()
            .when(state.chart == Some(chart), |section| {
                section.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(12.0))
                        .bottom(px(12.0))
                        .w(px(2.5))
                        .rounded_r(px(2.0))
                        .bg(theme::accent()),
                )
            })
            .into_any_element()
    };
    let nothing = |words: &'static str| note(words);
    let failures = week
        .failures
        .iter()
        .map(|(name, times)| (name.clone(), *times as f32, times.to_string()))
        .collect::<Vec<_>>();
    let rework = |part: &Option<f32>| {
        part.map_or("no runs".into(), |part| {
            format!("{}%", (part * 100.0).round())
        })
    };
    vec![
        picked(
            Chart::Tokens,
            section("Tokens by day", None)
                .child(charts::bars(
                    "home-tokens",
                    &names,
                    week.input
                        .iter()
                        .zip(&week.output)
                        .map(|(input, output)| (*input as f32, *output as f32))
                        .collect(),
                    [strong, soft],
                    told(
                        week.input
                            .iter()
                            .zip(&week.output)
                            .map(|(input, output)| {
                                format!("{} in, {} out", compact(*input), compact(*output))
                            })
                            .collect(),
                    ),
                ))
                .child(charts::legend(&[(strong, "input"), (soft, "output")])),
        ),
        picked(
            Chart::Runs,
            section("Runs by day", None)
                .child(charts::bars(
                    "home-runs",
                    &names,
                    week.runs
                        .iter()
                        .zip(&week.failed)
                        .map(|(runs, failed)| ((runs - failed) as f32, *failed as f32))
                        .collect(),
                    [soft, theme::danger()],
                    told(
                        week.runs
                            .iter()
                            .zip(&week.failed)
                            .map(|(runs, failed)| {
                                format!("{}, {failed} failed", words::count(*runs, "run", "runs"))
                            })
                            .collect(),
                    ),
                ))
                .child(charts::legend(&[
                    (soft, "finished"),
                    (theme::danger(), "failed"),
                ])),
        ),
        picked(
            Chart::Failures,
            section("Failures by agent", None)
                .when(failures.is_empty(), |section| {
                    section.child(nothing("Nothing failed this week."))
                })
                .child(charts::rows(failures, strong)),
        ),
        picked(
            Chart::Typical,
            section(
                "Typical pulsation",
                Some(info_tip(
                    "home-typical",
                    "The median of each day, without the time a pulsation waited for you.",
                )),
            )
            .child(charts::line(
                "home-typical",
                &names,
                week.typical
                    .iter()
                    .map(|time| time.map(|time| time as f32))
                    .collect(),
                told(
                    week.typical
                        .iter()
                        .map(|time| time.map_or("nothing ended".into(), duration))
                        .collect(),
                ),
            )),
        ),
        picked(
            Chart::Rework,
            section(
                "Rework",
                Some(info_tip(
                    "home-rework",
                    "The part of the runs where an agent had to do its work again, because a \
                     check sent it back or you asked for an adjustment.",
                )),
            )
            .child(charts::line(
                "home-rework",
                &names,
                week.rework.clone(),
                told(week.rework.iter().map(rework).collect()),
            )),
        ),
        section("Tokens by model", None)
            .debug_selector(|| "home-chart:models".into())
            .when(week.models.is_empty(), |section| {
                section.child(nothing("No tokens were measured this week."))
            })
            .child(charts::rows(
                week.models
                    .iter()
                    .map(|(name, part)| {
                        let words = if *part < 1.0 {
                            "<1%".to_owned()
                        } else {
                            format!("{}%", part.round())
                        };
                        (name.clone(), *part, words)
                    })
                    .collect(),
                strong,
            ))
            .into_any_element(),
        section(
            "Average work in a run",
            Some(info_tip(
                "home-agents",
                "How long each agent works each time a run gives it a turn, without its waits.",
            )),
        )
        .debug_selector(|| "home-chart:agents".into())
        .when(week.agents.is_empty(), |section| {
            section.child(nothing("No agent worked this week."))
        })
        .child(charts::rows(
            week.agents
                .iter()
                .map(|(name, time)| (name.clone(), *time as f32, duration(*time)))
                .collect(),
            strong,
        ))
        .into_any_element(),
    ]
}

// ------------------------------------------------------------------ the system

/// A CLI the agents of this project use, and that cannot answer them now.
pub(crate) struct Trouble {
    pub(crate) backend: CliBackend,
    pub(crate) words: String,
    pub(crate) fix: &'static str,
}

fn state_words(state: CliAvailabilityState) -> &'static str {
    match state {
        CliAvailabilityState::Available => "ready",
        CliAvailabilityState::Missing => "not installed",
        CliAvailabilityState::Unsupported => "not supported here",
        CliAvailabilityState::AuthRequired => "signed out",
        CliAvailabilityState::Probing => "checking…",
        CliAvailabilityState::UnsupportedVersion => "this version is not supported",
        CliAvailabilityState::CapabilityMissing => "this version lacks something",
        CliAvailabilityState::ProbeFailed => "does not answer",
    }
}

/// The health of the system only comes to the queue when something goes wrong (`QH6`): a CLI
/// nobody uses may stay signed out.
pub(crate) fn trouble(model: &AppModel, cx: &gpui::App) -> Option<Trouble> {
    let agents = model.agents.read(cx);
    let snapshot = agents.snapshot.as_ref()?;
    let used = |backend: CliBackend| {
        snapshot
            .agents
            .iter()
            .any(|agent| agent.config.backend == backend)
    };
    snapshot
        .discovery
        .iter()
        .filter(|cli| {
            matches!(
                cli.state,
                CliAvailabilityState::AuthRequired
                    | CliAvailabilityState::ProbeFailed
                    | CliAvailabilityState::UnsupportedVersion
                    | CliAvailabilityState::CapabilityMissing
            )
        })
        .find(|cli| used(cli.backend))
        .map(|cli| Trouble {
            backend: cli.backend,
            words: match cli.state {
                CliAvailabilityState::AuthRequired => {
                    format!(
                        "{} is signed out, and agents here use it",
                        cli.backend.label()
                    )
                }
                CliAvailabilityState::ProbeFailed => format!(
                    "{} does not answer, and agents here use it",
                    cli.backend.label()
                ),
                _ => format!(
                    "{} has a version the agents here cannot use",
                    cli.backend.label()
                ),
            },
            fix: "Open the runtime",
        })
}

fn system(model: &AppModel, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let row = |mark: StateMark, name: String, words: String, quiet: bool| {
        let ink = match mark {
            StateMark::Failed => theme::danger(),
            StateMark::WaitingQuota => theme::warning(),
            _ if quiet => theme::text_subtle(),
            _ => theme::text(),
        };
        div()
            .py(px(6.0))
            .flex()
            .items_start()
            .gap(px(9.0))
            .text_size(px(12.5))
            .line_height(px(17.0))
            .child(div().pt(px(2.0)).child(state_mark(
                format!("home-system:{name}"),
                mark,
                px(13.0),
            )))
            .child(
                div()
                    .w(px(96.0))
                    .flex_shrink_0()
                    .text_color(theme::text_muted())
                    .child(name),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(theme::words(ink))
                    .child(words),
            )
            .into_any_element()
    };
    let mut clis: Vec<AnyElement> = Vec::new();
    let units = (
        model.pipelines_v4.cli_active_units,
        model.pipelines_v4.cli_cap,
    );
    if units.1 > 0 {
        clis.push(row(
            StateMark::Done,
            "Running now".into(),
            format!("{} of {} CLIs", units.0, units.1),
            false,
        ));
    }
    if let Some(snapshot) = &model.agents.read(cx).snapshot {
        let mut found: Vec<_> = snapshot.discovery.iter().collect();
        // What is not installed is not a problem, and comes last.
        found.sort_by_key(|cli| cli.state == CliAvailabilityState::Missing);
        for cli in found {
            let (mark, quiet) = match cli.state {
                CliAvailabilityState::Available => (StateMark::Done, false),
                CliAvailabilityState::Missing | CliAvailabilityState::Unsupported => {
                    (StateMark::Never, true)
                }
                CliAvailabilityState::Probing => (StateMark::Running, true),
                _ => (StateMark::Failed, false),
            };
            let version = cli
                .version
                .as_ref()
                .filter(|_| cli.state == CliAvailabilityState::Available);
            let words = match version {
                Some(version) => format!("ready · {version}"),
                None => state_words(cli.state).to_owned(),
            };
            clis.push(row(mark, cli.backend.label().to_owned(), words, quiet));
        }
    }
    if clis.is_empty() {
        clis.push(note("The CLIs were not checked yet."));
    }

    let mut services: Vec<AnyElement> = Vec::new();
    let settings = model.settings.read(cx);
    if let Some(snapshot) = &settings.snapshot {
        let on = snapshot.connections.iter().filter(|c| c.enabled).count();
        let cooling = snapshot
            .resilience
            .states
            .iter()
            .filter(|state| state.state != "closed")
            .count();
        services.push(if cooling > 0 {
            row(
                StateMark::WaitingQuota,
                "Providers".into(),
                format!("{on} connected, {cooling} resting after errors"),
                false,
            )
        } else if on == 0 {
            row(
                StateMark::Never,
                "Providers".into(),
                "none connected".into(),
                true,
            )
        } else {
            row(
                StateMark::Done,
                "Providers".into(),
                format!("{on} connected"),
                false,
            )
        });
    }
    if let Some(report) = &settings.embedding_readiness {
        let (mark, words) = if !report.ollama_reachable {
            (StateMark::Failed, "Ollama does not answer".to_owned())
        } else if !report.model_installed {
            (StateMark::Failed, format!("{} is missing", report.model))
        } else if !report.embedding_call_ok {
            (StateMark::Failed, "the test call failed".to_owned())
        } else {
            (StateMark::Done, report.model.clone())
        };
        services.push(row(mark, "Embeddings".into(), words, false));
    }
    if model.needs_resync() {
        services.push(row(
            StateMark::Failed,
            "Events".into(),
            "out of step with the host".into(),
            false,
        ));
    }

    let now = chrono::Utc::now();
    let quotas: Vec<AnyElement> = model
        .quota
        .overview
        .iter()
        .flat_map(|overview| &overview.backends)
        .filter_map(|quota| {
            // The same number as its ring at the top.
            let reading =
                crate::quota_ring::Reading::new(quota, &model.quota.account(quota.backend), now);
            let window = reading.tightest()?;
            let full = window.is_over();
            let words = match window.resets_at.filter(|_| full) {
                Some(back) => format!(
                    "limit reached, back at {}",
                    back.with_timezone(&chrono::Local).format("%H:%M")
                ),
                None => window.words(),
            };
            Some(row(
                if full {
                    StateMark::WaitingQuota
                } else {
                    StateMark::Done
                },
                quota.backend.label().to_owned(),
                words,
                false,
            ))
        })
        .collect();

    let settings_button = small_btn(
        "home-open-settings",
        "Open the runtime",
        ButtonVariant::Secondary,
        true,
        cx,
        |model, _, cx| model.open_settings(Some(SettingsPage::Runtime), cx),
    );
    let mut sections = vec![
        section(
            "CLIs",
            Some(info_tip(
                "home-system",
                "This comes to the queue by itself when something the agents use goes wrong.",
            )),
        )
        .gap(px(0.0))
        .children(clis)
        .into_any_element(),
    ];
    if !services.is_empty() {
        sections.push(
            section("Services", None)
                .gap(px(0.0))
                .children(services)
                .into_any_element(),
        );
    }
    if !quotas.is_empty() {
        sections.push(
            section("Quota", None)
                .gap(px(0.0))
                .children(quotas)
                .into_any_element(),
        );
    }
    sections.push(
        div()
            .p(px(14.0))
            .flex()
            .child(settings_button)
            .into_any_element(),
    );
    sections
}
