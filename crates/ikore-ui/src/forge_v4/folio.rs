//! The sheet of the feature (`R62`, `N193`): what the journey has written so far, beside the step.
//! What was accepted flies to its section, which lights up. "Full sheet" is the same sheet as one
//! page, with a way from each section to the step that writes it.

use std::time::Instant;

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use ikore_core::persistence_service::{CardDecision, CreationReading};

use super::desk::{Column, ice_words};
use super::section_key;
use super::steps::{self, Standing};
use super::view::{light, note, placed};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::theme;
use crate::widgets::info_tip;

/// One section: its key, its name, the step that writes it and what it says.
struct Section {
    key: &'static str,
    name: &'static str,
    step: usize,
    number: Option<usize>,
    lines: Vec<Line>,
    /// What it says before there is something to say.
    empty: &'static str,
}

enum Line {
    Plain(String),
    /// `Name: words`, on one line.
    Named(&'static str, String),
    Item(String),
    /// An item the developer asked to change.
    Changed(String),
    Trouble(String),
    Decided(String),
}

fn sections(model: &AppModel, read: Option<&CreationReading>) -> Vec<Section> {
    let state = &model.forge_v4;
    let brief = read.and_then(|read| read.view.brief.as_ref().map(|(_, brief)| brief));
    let text = |words: Option<&String>| -> Vec<Line> {
        words
            .filter(|words| !words.trim().is_empty())
            .map(|words| Line::Plain(words.clone()))
            .into_iter()
            .collect()
    };
    let mut scope = Vec::new();
    if let Some(brief) = brief {
        if !brief.scope.trim().is_empty() {
            scope.push(Line::Named("In", brief.scope.clone()));
        }
        if !brief.exclusions.trim().is_empty() {
            scope.push(Line::Named("Out", brief.exclusions.clone()));
        }
    }
    let mut decisions: Vec<Line> = brief
        .map(|brief| {
            let decided = brief.decisions.iter();
            let mut lines: Vec<Line> = decided.map(|words| Line::Item(words.clone())).collect();
            lines.extend(brief.assumptions.iter().map(|assumption| {
                let flagged =
                    read.is_some_and(|read| read.flagged_assumptions.contains(&assumption.id));
                if flagged {
                    Line::Changed(assumption.text.clone())
                } else {
                    Line::Item(assumption.text.clone())
                }
            }));
            lines
        })
        .unwrap_or_default();
    let decided = decisions.len();
    if let Some(brief) = brief {
        decisions.extend(
            brief
                .pending_decisions
                .iter()
                .map(|words| Line::Trouble(format!("Open: {words}"))),
        );
    }
    let plan = read.and_then(|read| read.view.plan.as_ref().map(|(_, plan)| plan));
    let item = |id: &str, words: String| {
        let changed = read
            .and_then(|read| read.plan_cards.get(id))
            .is_some_and(|card| card.decision != CardDecision::Accept);
        if changed {
            Line::Changed(words)
        } else {
            Line::Item(words)
        }
    };
    let criteria: Vec<Line> = plan
        .map(|plan| {
            let all = plan.criteria.iter();
            all.map(|each| item(&each.id, each.outcome.clone()))
                .collect()
        })
        .unwrap_or_default();
    let tasks: Vec<Line> = plan
        .map(|plan| {
            let all = plan.tasks.iter();
            all.map(|each| item(&each.id, each.title.clone())).collect()
        })
        .unwrap_or_default();
    let mut architecture = Vec::new();
    if let Some((read, found)) = read.and_then(|read| Some((read, steps::architecture(read)?))) {
        architecture.push(Line::Named("Base", steps::base_words(found)));
        if !found.fits.is_empty() {
            architecture.push(Line::Named("Fit", steps::fit_words(read)));
        }
        for analysis in steps::conflicts(read) {
            match steps::conflict_state(analysis) {
                steps::ConflictState::Broken => {
                    let how = steps::approved_break(read, &analysis.rule_id)
                        .map(super::rupture::request_words)
                        .unwrap_or_default();
                    architecture.push(Line::Decided(format!("{}: {how}", analysis.rule_id)));
                }
                steps::ConflictState::NotAConflict => architecture.push(Line::Plain(format!(
                    "{} is not a conflict here",
                    analysis.rule_id
                ))),
                _ => architecture.push(Line::Trouble(format!(
                    "{} waits for your decision",
                    analysis.rule_id
                ))),
            }
        }
    }
    let approved = read.is_some_and(|read| read.view.approved_versions.is_some());
    let assessment: Vec<Line> = read
        .filter(|_| approved)
        .and_then(|read| read.view.assessment.as_ref())
        .map(|(_, found)| {
            Line::Plain(format!(
                "ICE {} · approved",
                ice_words(super::weigh::ice(found))
            ))
        })
        .into_iter()
        .collect();
    let mut links = Vec::new();
    if let Some(read) = read {
        let me = &read.view.feature_id;
        let title = |id: &str| {
            state
                .desk
                .card(id)
                .map_or_else(|| id.to_owned(), |card| card.title.clone())
        };
        for (feature, prerequisite) in steps::accepted_links(read) {
            links.push(if feature == *me {
                Line::Named("Waits for", title(&prerequisite))
            } else {
                Line::Named("Frees", title(&feature))
            });
        }
    }
    let standing = read.map(Standing::of);
    let passed = |step: usize| {
        standing
            .as_ref()
            .is_some_and(|standing| standing.done[step])
    };
    if links.is_empty() && passed(steps::DEPENDENCIES) {
        links.push(Line::Plain("nothing".into()));
    }
    let wave: Vec<Line> = read
        .filter(|_| passed(steps::WAVE))
        .and_then(|read| super::weigh::picked_wave(model, read))
        .map(|wave| Line::Plain(Column::of(Some(wave)).words().into()))
        .into_iter()
        .collect();
    let count = |lines: &[Line]| (!lines.is_empty()).then_some(lines.len());
    let talk = "the conversation writes it";
    let by_plan = "the plan writes it";
    vec![
        Section {
            key: "objective",
            name: "Objective",
            step: steps::CONVERSATION,
            number: None,
            lines: text(brief.map(|brief| &brief.objective)),
            empty: talk,
        },
        Section {
            key: "audience",
            name: "For whom",
            step: steps::CONVERSATION,
            number: None,
            lines: text(brief.map(|brief| &brief.audience)),
            empty: talk,
        },
        Section {
            key: "behavior",
            name: "Behavior",
            step: steps::CONVERSATION,
            number: None,
            lines: text(brief.map(|brief| &brief.behavior)),
            empty: talk,
        },
        Section {
            key: "scope",
            name: "Scope",
            step: steps::CONVERSATION,
            number: None,
            lines: scope,
            empty: talk,
        },
        Section {
            key: "decisions",
            name: "Decisions and assumptions",
            step: steps::CONVERSATION,
            number: (decided > 0).then_some(decided),
            lines: decisions,
            empty: "none yet",
        },
        Section {
            key: "criteria",
            name: "Acceptance criteria",
            step: steps::PLAN,
            number: count(&criteria),
            lines: criteria,
            empty: by_plan,
        },
        Section {
            key: "tasks",
            name: "Tasks",
            step: steps::PLAN,
            number: count(&tasks),
            lines: tasks,
            empty: by_plan,
        },
        Section {
            key: "architecture",
            name: "Architecture",
            step: if read.is_some_and(|read| !steps::conflicts(read).is_empty()) {
                steps::ASSESSMENT
            } else {
                steps::PLAN
            },
            number: None,
            lines: architecture,
            empty: "the plan is compared with Sky",
        },
        Section {
            key: "assessment",
            name: "Assessment",
            step: steps::ASSESSMENT,
            number: None,
            lines: assessment,
            empty: "after the assessment",
        },
        Section {
            key: "dependencies",
            name: "Dependencies",
            step: steps::DEPENDENCIES,
            number: None,
            lines: links,
            empty: "after the dependencies",
        },
        Section {
            key: "wave",
            name: "Wave",
            step: steps::WAVE,
            number: None,
            lines: wave,
            empty: "after the wave",
        },
    ]
}

fn line_view(line: Line) -> Div {
    let words = |ink: gpui::Rgba, words: String| {
        div()
            .w_full()
            .min_w_0()
            .text_color(theme::words(ink))
            .child(SharedString::from(words))
    };
    let item = |ink: gpui::Rgba, dot: gpui::Rgba, text: String| {
        div()
            .w_full()
            .flex()
            .items_start()
            .gap(px(9.0))
            .child(
                div()
                    .flex_shrink_0()
                    .mt(px(7.0))
                    .size(px(4.0))
                    .rounded_full()
                    .bg(dot),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(theme::words(ink))
                    .child(text),
            )
    };
    match line {
        Line::Plain(text) => words(theme::text(), text),
        Line::Named(name, text) => div()
            .w_full()
            .flex()
            .items_start()
            .gap(px(8.0))
            .child(
                div()
                    .flex_shrink_0()
                    .text_color(theme::text_muted())
                    .child(name),
            )
            .child(div().flex_1().min_w_0().child(text)),
        Line::Item(text) => item(theme::text(), theme::text_subtle(), text),
        Line::Changed(text) => item(theme::text_muted(), theme::warning(), text),
        Line::Trouble(text) => words(theme::warning(), text),
        Line::Decided(text) => words(theme::purple(), text),
    }
}

/// The sheet beside the step. A click on a section goes to the step that writes it.
pub(crate) fn sheet(
    model: &AppModel,
    read: Option<&CreationReading>,
    width: f32,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.forge_v4;
    let begun = read.is_some();
    let rows: Vec<AnyElement> = sections(model, read)
        .into_iter()
        .map(|section| {
            let key = section_key(section.key);
            let selector = format!("forge-sheet:{}", section.key);
            let step = section.step;
            let nothing = section.lines.is_empty();
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .relative()
                .flex_shrink_0()
                .py(px(10.0))
                .px(px(18.0))
                .divider(Side::Top)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .text_size(px(12.5))
                .line_height(px(18.0))
                .when(begun, |row| {
                    row.cursor_pointer()
                        .hover(|style| style.bg(theme::hover_bg()))
                        .on_click(cx.listener(move |model, _, _, cx| model.go_to_step(step, cx)))
                })
                .child(placed(model, key.clone()))
                .children(light(model, &key, theme::accent(), at))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text_muted())
                        .child(section.name)
                        .when(section.key == "architecture", |head| {
                            head.child(info_tip(
                                "forge-sheet-architecture",
                                "The base says what the app compares the plan with: the rules \
                                 accepted in Sky, the patterns it saw, or nothing. The fit comes \
                                 from the tasks, without tokens.",
                            ))
                        })
                        .child(div().flex_1())
                        .children(section.number.map(|number| {
                            div()
                                .font_family(theme::code_font())
                                .text_size(px(11.0))
                                .text_color(theme::text_subtle())
                                .child(number.to_string())
                        })),
                )
                .when(nothing, |row| {
                    row.child(div().text_color(theme::text_subtle()).child(section.empty))
                })
                .children(section.lines.into_iter().map(line_view))
                .into_any_element()
        })
        .collect();
    div()
        .relative()
        .flex_shrink_0()
        .w(px(width))
        .h_full()
        .divider(Side::Left)
        .bg(theme::surface())
        .child(placed(model, "sheet"))
        .child(
            div()
                .id("forge-sheet")
                .debug_selector(|| "forge-sheet".into())
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&state.sheet_scroll)
                .flex()
                .flex_col()
                .pb(px(28.0))
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(18.0))
                        .pt(px(16.0))
                        .pb(px(12.0))
                        .text_size(px(14.0))
                        .line_height(px(19.0))
                        .font_weight(theme::strong())
                        .child("The sheet"),
                )
                .children(rows),
        )
        .into_any_element()
}

/// "Full sheet": the same sheet as one page (`N232`).
pub(crate) fn whole(model: &AppModel, at: Instant, cx: &mut Context<AppModel>) -> Div {
    let Some(read) = model.forge_v4.current() else {
        return div();
    };
    let missing = steps::missing(read);
    let rows: Vec<AnyElement> = sections(model, Some(read))
        .into_iter()
        .map(|section| {
            let key = section_key(section.key);
            let selector = format!("forge-whole:{}", section.key);
            let step = section.step;
            let nothing = section.lines.is_empty();
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .group("whole-section")
                .relative()
                .w_full()
                .py(px(14.0))
                .divider(Side::Top)
                .flex()
                .items_start()
                .gap(px(18.0))
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover_bg()))
                .on_click(cx.listener(move |model, _, _, cx| model.go_to_step(step, cx)))
                .children(light(model, &key, theme::accent(), at))
                .child(
                    div()
                        .w(px(150.0))
                        .flex_shrink_0()
                        .text_size(px(12.5))
                        .line_height(px(20.0))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme::text_muted())
                                .child(match section.number {
                                    Some(number) => format!("{} · {number}", section.name),
                                    None => section.name.to_owned(),
                                }),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .text_size(px(13.5))
                        .line_height(px(20.0))
                        .when(nothing, |lines| {
                            lines.child(div().text_color(theme::text_subtle()).child(section.empty))
                        })
                        .children(section.lines.into_iter().map(line_view)),
                )
                // Where a click goes, over the end of the line.
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .top(px(15.0))
                        .px(px(6.0))
                        .rounded(px(5.0))
                        .row_corners()
                        .bg(theme::surface_hover())
                        .text_size(px(11.5))
                        .line_height(px(18.0))
                        .text_color(theme::accent())
                        .opacity(0.0)
                        .group_hover("whole-section", |style| style.opacity(1.0))
                        .child(steps::NAMES[step]),
                )
                .into_any_element()
        })
        .collect();
    div()
        .debug_selector(|| "forge-whole".into())
        .flex()
        .flex_col()
        .child(
            div()
                .pb(px(5.0))
                .text_size(px(18.0))
                .line_height(px(24.0))
                .font_weight(theme::strong())
                .child(super::journey::title(model)),
        )
        .child(
            note(if missing.is_empty() {
                "Everything is settled: create it in Ready.".to_owned()
            } else {
                format!("Still missing: {}.", missing.join(", "))
            })
            .pb(px(16.0)),
        )
        .children(rows)
}
