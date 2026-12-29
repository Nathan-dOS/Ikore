//! The page of a break (`N284`–`N289`, `N293`, `R128`–`R140`): before breaking a rule on purpose,
//! its price. The app counts the reach, Compass writes a plan that does not break it, Sextant
//! compares the two and the developer decides. "Break now" opens the same page with the reach and
//! the decision alone.
//!
//! Nothing is written here: Ready writes the decision in Sky together with the creation.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, canvas, div, prelude::*, px};
use ikore_contracts::forge::{
    ApproveRuptureV1, PlanTaskKindV1, PlanTaskV1, RuptureAnalysisV1, RuptureDecisionV1,
    TaskCriterionV1,
};
use ikore_core::persistence_service::{CreationReading, PlanChoice, ReachArrow, RuptureChoices};

use super::acts::Act;
use super::desk::CardState;
use super::glide;
use super::journey::{ask_line, ending, working};
use super::steps::{self, COMPASS, ConflictState, SEXTANT};
use super::talk::agent_dot;
use super::view::{back, button, file_path, mono, note, surface};
use super::weigh::{conflict_reason, rule_line};
use super::{Asking, Land, Rupture, Until, Way, Zoom, section_key};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::icons::Icon;
use crate::motion;
use crate::needs_you::words::count;
use crate::pipelines_v4::world::Rect;
use crate::pulsations_v4::pen::{Align, Ink, Pen};
use crate::theme;
use crate::widgets::{ButtonVariant, icon, info_tip};

/// Files and features named before the rest is only counted.
const NAMED: usize = 6;

/// How a break was approved, in a few words.
pub(crate) fn request_words(request: &ApproveRuptureV1) -> String {
    let mut words = steps::decision_words(&request.decision).to_owned();
    if let RuptureDecisionV1::TemporaryException {
        until, condition, ..
    } = &request.decision
    {
        match condition {
            Some(condition) => words.push_str(&format!(" · review {condition}")),
            None => words.push_str(&format!(" · review on {}", day(until))),
        }
    }
    if request.break_now {
        words.push_str(" · fast path");
    }
    words
}

fn day(date: &str) -> String {
    steps::short_date(date).unwrap_or_else(|| date.to_owned())
}

/// The end of a path: enough to tell the file inside a sentence.
fn tail(path: &str) -> String {
    let mut parts = path.rsplit('/');
    match (parts.next(), parts.next()) {
        (Some(file), Some(folder)) => format!("{folder}/{file}"),
        _ => path.to_owned(),
    }
}

/// The date a temporary exception is reviewed at.
fn date_of(model: &AppModel, until: &Until) -> Option<String> {
    let days = match until {
        Until::TwoWeeks => 14,
        Until::Month => 30,
        Until::Ships(_) => return None,
        Until::On(day) => return Some(day.clone()),
    };
    let now = chrono::DateTime::from_timestamp_millis(model.forge_v4.now())?;
    Some(
        (now + chrono::Duration::days(days))
            .date_naive()
            .to_string(),
    )
}

/// Sextant recommends in words; the way it names is the one that comes marked.
pub(crate) fn recommended(analysis: &RuptureAnalysisV1) -> Option<Way> {
    let words = analysis.comparison.as_ref()?;
    let text = words.recommendation.to_lowercase();
    if text.contains("temporary") {
        Some(Way::Temporary)
    } else if text.contains("change the rule") || text.contains("rewrite the rule") {
        Some(Way::ChangeRule)
    } else if text.contains("exception") {
        Some(Way::Exception)
    } else {
        None
    }
}

pub(crate) fn way_of(rupture: &Rupture, analysis: &RuptureAnalysisV1) -> Way {
    if rupture.fast {
        return Way::Temporary;
    }
    rupture
        .way
        .or_else(|| recommended(analysis))
        .unwrap_or(Way::Temporary)
}

pub(crate) fn page(
    model: &AppModel,
    read: &CreationReading,
    rupture: &Rupture,
    _: Instant,
    cx: &mut Context<AppModel>,
) -> Div {
    let Some(analysis) = steps::conflicts(read)
        .iter()
        .find(|each| each.rule_id == rupture.rule)
    else {
        return div();
    };
    let nothing = RuptureChoices::default();
    let choices = read.choices.get(&rupture.rule).unwrap_or(&nothing);
    let state = steps::conflict_state(analysis);
    let fast = rupture.fast;
    let analysed = analysis.comparison.is_some();
    let lead = if fast {
        "The fast path: no alternative and no comparison. The reach and the record stay, and the \
         break is a temporary exception."
    } else {
        "Before breaking it, see the price. The app counted the reach, Compass writes a plan that \
         does not break the rule, and Sextant, which wrote neither, compares them. The decision \
         is yours, and it is kept."
    };
    let mut number = 0;
    let mut part = |name: &'static str, who: Option<&'static str>, tip: Option<&'static str>| {
        number += 1;
        section(number, name, who, tip)
    };
    let mut body = div()
        .debug_selector(|| "forge-rupture".into())
        .flex()
        .flex_col()
        .child(div().pb(px(14.0)).flex().child(back(
            "forge-rupture-back",
            "Back to the Assessment",
            cx,
            |model, cx| model.close_rupture(cx),
        )))
        .child(
            div()
                .pb(px(6.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(icon(Icon::TriangleAlert, px(18.0), theme::danger()))
                .child(
                    div()
                        .text_size(px(18.0))
                        .line_height(px(24.0))
                        .font_weight(theme::strong())
                        .child(format!(
                            "{} · {}",
                            if fast {
                                "Break now"
                            } else {
                                "Architecture break"
                            },
                            rupture.rule
                        )),
                ),
        )
        .child(note(lead))
        .child(who_did_what(fast))
        .child(
            part("What breaks", None, None)
                .child(inside(rule_line(read, &rupture.rule, theme::danger())))
                .child(inside(conflict_reason(read, analysis)))
                .children(choices.cases.map(|(cases, broken)| {
                    inside(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme::text_subtle())
                            .child(if broken == 0 {
                                format!(
                                    "Today it holds in {}.",
                                    count(
                                        cases as usize,
                                        "place, the only one",
                                        "places, all of \
                                                                                   them"
                                    )
                                )
                            } else {
                                format!("Today {broken} of {cases} places already break it.")
                            }),
                    )
                })),
        )
        .child(
            part(
                "The reach",
                Some("the app · 0 tokens"),
                Some(
                    "The app walks the graph of the project, without a model: what depends on \
                     what changes, and which features were planned with this rule. In grey, the \
                     arrows of today; dashed, the one the task creates. Where version 2 of the plan works is in \
                     blue.",
                ),
            )
            .child(drawing(read, analysis, choices, fast))
            .child(reach(model, analysis)),
        );
    if !fast {
        body = match state {
            ConflictState::Open => body.child(ask_for_it(model, read, &rupture.rule, cx)),
            ConflictState::Analysing => body.child(div().pt(px(12.0)).child(working(
                model,
                read,
                &[COMPASS, SEXTANT],
                &[
                    "writes a second plan that does not break the rule",
                    "compares the two plans and recommends one way",
                ],
            ))),
            _ => body,
        };
        if analysed {
            body = body
                .child(
                    part(
                        "The way that does not break it",
                        Some("Compass · version 2 of the plan"),
                        Some(
                            "Compass wrote it in a session of its own. The plan of today stays in \
                             the history if you choose this one.",
                        ),
                    )
                    .child(alternative(model, read, rupture, analysis, cx)),
                )
                .child(
                    part("The cost", Some("Sextant"), None)
                        .children(sides(analysis, |words| {
                            (&words.current_cost, &words.alternative_cost)
                        }))
                        .child(cost(model, read, rupture, cx)),
                )
                .child(
                    part("The risk", Some("Sextant"), None)
                        .children(sides(analysis, |words| {
                            (&words.current_risk, &words.alternative_risk)
                        }))
                        .child(risk(analysis, choices)),
                )
                .child(recommendation(analysis));
        }
    }
    if !fast && !analysed {
        return body;
    }
    let way = way_of(rupture, analysis);
    let decided = steps::approved_break(read, &rupture.rule);
    if let Some(request) = decided {
        return body.child(settled(request));
    }
    body.child(
        part("The decision", Some("you"), None)
            .child(ways(model, read, rupture, analysis, choices, way, cx))
            .when(way == Way::Temporary, |section| {
                section.child(dates(model, rupture, fast, cx)).when(
                    model.forge_v4.asking == Some(Asking::Date),
                    |section| {
                        section.child(inside(ask_line(
                            model,
                            "Which day? Year, month and day, as in 2027-03-15.",
                            "Review it then",
                            false,
                            cx,
                            |model, words, cx| model.review_on(&words, cx),
                        )))
                    },
                )
            }),
    )
    .child(sky_words(model, read, rupture, analysis, choices, way, cx))
    .child(approve(model, read, rupture, analysis, choices, way, cx))
}

// ------------------------------------------------------------------ pieces

fn section(
    number: usize,
    name: &'static str,
    who: Option<&'static str>,
    tip: Option<&'static str>,
) -> Div {
    surface()
        .mt(px(12.0))
        .flex_shrink_0()
        .pb(px(13.0))
        .gap(px(9.0))
        .child(
            div()
                .h(px(40.0))
                .px(px(15.0))
                .mb(px(-5.0))
                .flex()
                .items_center()
                .gap(px(9.0))
                .child(
                    div()
                        .size(px(18.0))
                        .rounded_full()
                        .border_1()
                        .border_color(theme::border_strong())
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_family(theme::code_font())
                        .text_size(px(10.5))
                        .text_color(theme::text_muted())
                        .child(number.to_string()),
                )
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(theme::strong())
                        .child(name),
                )
                .child(div().flex_1())
                .children(who.map(|who| {
                    div()
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(who)
                }))
                .children(tip.map(|tip| info_tip(format!("rupture:{number}"), tip))),
        )
}

fn sides(
    analysis: &RuptureAnalysisV1,
    of: impl Fn(&ikore_contracts::forge::RuptureComparisonV1) -> (&String, &String),
) -> Option<Div> {
    let (today, second) = of(analysis.comparison.as_ref()?);
    Some(both(today, second))
}

/// What a section holds, on its margins.
fn inside(content: impl IntoElement) -> Div {
    div().px(px(15.0)).child(content)
}

/// Who did what: the app, the two agents and the developer.
fn who_did_what(fast: bool) -> Div {
    let piece = |dot: Option<&'static str>, what: &'static str, who: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .children(dot.map(agent_dot))
            .child(div().text_color(theme::text()).child(what))
            .child(who)
    };
    let mut pieces = vec![piece(None, "Reach", "the app, without tokens")];
    if !fast {
        pieces.push(piece(Some(COMPASS), "Alternative", "Compass"));
        pieces.push(piece(Some(SEXTANT), "Comparison", "Sextant"));
    }
    pieces.push(piece(None, "Decision", "you"));
    div()
        .pt(px(13.0))
        .pb(px(2.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(18.0))
        .gap_y(px(5.0))
        .text_size(px(12.0))
        .text_color(theme::text_subtle())
        .children(pieces)
}

fn fact(name: &'static str, content: impl IntoElement) -> Div {
    div()
        .px(px(15.0))
        .flex()
        .items_start()
        .text_size(px(12.5))
        .line_height(px(19.0))
        .child(
            div()
                .w(px(138.0))
                .flex_shrink_0()
                .text_color(theme::text_muted())
                .child(name),
        )
        .child(div().flex_1().min_w_0().child(content))
}

fn listed(items: Vec<AnyElement>, all: usize) -> Div {
    let more = all.saturating_sub(items.len());
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(3.0))
        .children(items)
        .when(more > 0, |list| {
            list.child(
                div()
                    .text_color(theme::text_subtle())
                    .child(format!("and {more} more")),
            )
        })
}

fn reach(model: &AppModel, analysis: &RuptureAnalysisV1) -> Div {
    let found = &analysis.reach;
    let desk = &model.forge_v4.desk;
    let files: Vec<AnyElement> = found
        .files
        .iter()
        .take(NAMED)
        .map(|file| file_path(file).into_any_element())
        .collect();
    let features: Vec<AnyElement> = found
        .features
        .iter()
        .filter_map(|id| desk.card(id))
        .take(NAMED)
        .map(|card| {
            div()
                .child(format!("{} · {}", card.title, card.column.words()))
                .into_any_element()
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(fact(
            "Files it reaches",
            if files.is_empty() {
                note("none that the graph knows").into_any_element()
            } else {
                listed(files, found.files.len()).into_any_element()
            },
        ))
        .child(fact(
            "Planned with the rule",
            if features.is_empty() {
                note("no other feature").into_any_element()
            } else {
                listed(features, found.features.len()).into_any_element()
            },
        ))
        .children(found.gaps.iter().map(|gap| {
            inside(
                div()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .text_color(theme::words(theme::warning()))
                    .child(div().pt(px(3.0)).child(icon(
                        Icon::TriangleAlert,
                        px(12.0),
                        theme::warning(),
                    )))
                    .child(div().min_w_0().child(gap.clone())),
            )
        }))
}

// ------------------------------------------------------------------ the drawing

/// A module of the drawing, and where it goes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Spot {
    pub(crate) name: String,
    pub(crate) place: Rect,
}

/// The modules around the break, on one line: who breaks the rule on the left, what it reaches for
/// on the right and what is between them in the middle.
pub(crate) fn arrange(modules: &[String], arrows: &[ReachArrow], width: f32) -> (Vec<Spot>, usize) {
    let new = arrows.iter().find(|arrow| arrow.new);
    let mut names: Vec<String> = Vec::new();
    let mut push = |name: &str| {
        if !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    };
    if let Some(new) = new {
        push(&new.from);
        // On the way from one to the other, as the code goes today.
        for arrow in arrows.iter().filter(|arrow| !arrow.new) {
            let between = arrow.from == new.from
                && arrow.to != new.to
                && arrows
                    .iter()
                    .any(|next| !next.new && next.from == arrow.to && next.to == new.to);
            if between {
                push(&arrow.to);
            }
        }
        push(&new.to);
    }
    for name in modules {
        push(name);
    }
    let most = if width < 520.0 { 3 } else { 4 };
    let hidden = names.len().saturating_sub(most);
    // The two ends of the new arrow are always there.
    if let Some(new) = new
        && let Some(at) = names.iter().position(|name| *name == new.to)
        && at >= most
    {
        let end = names.remove(at);
        names.insert(most - 1, end);
    }
    names.truncate(most);
    let number = names.len().max(1) as f32;
    let gap = if width < 520.0 { 24.0 } else { 30.0 };
    let node = ((width - 32.0 - gap * (number - 1.0)) / number).clamp(70.0, 190.0);
    let left = (width - node * number - gap * (number - 1.0)) * 0.5;
    let spots = names
        .into_iter()
        .enumerate()
        .map(|(index, name)| Spot {
            name,
            place: Rect {
                x: left + index as f32 * (node + gap),
                y: 30.0,
                w: node,
                h: 44.0,
            },
        })
        .collect();
    (spots, hidden)
}

fn drawing(
    read: &CreationReading,
    analysis: &RuptureAnalysisV1,
    choices: &RuptureChoices,
    fast: bool,
) -> Div {
    let modules = analysis.reach.modules.clone();
    let arrows = choices.arrows.clone();
    // The second plan lives where its new tasks work.
    let second: Vec<String> = if fast {
        Vec::new()
    } else {
        analysis
            .alternative
            .iter()
            .flat_map(|plan| &plan.tasks)
            .filter(|task| {
                read.view
                    .plan
                    .as_ref()
                    .is_none_or(|(_, plan)| !plan.tasks.contains(task))
            })
            .flat_map(|task| task.touched_modules.iter().map(|unit| unit.name.clone()))
            .collect()
    };
    let task = steps::architecture(read)
        .and_then(|found| {
            let fits = &found.fits;
            let fit = fits
                .iter()
                .find(|fit| fit.broken_rules.contains(&analysis.rule_id))?;
            let (_, plan) = read.view.plan.as_ref()?;
            plan.tasks.iter().find(|task| task.id == fit.task_id)
        })
        .map(|task| task.title.clone());
    let rule = analysis.rule_id.clone();
    let height = if arrows.iter().any(|arrow| arrow.new) {
        150.0
    } else {
        104.0
    };
    inside(
        div()
            .debug_selector(|| "forge-reach-drawing".into())
            .rounded(px(9.0))
            .card_corners()
            .bg(theme::bg())
            .h(px(height))
            .child(
                canvas(
                    |_, _, _| {},
                    move |area, _, window, cx| {
                        let wide = f32::from(area.size.width);
                        let (spots, hidden) = arrange(&modules, &arrows, wide);
                        let mut pen = Pen::new(window, cx, area);
                        draw(
                            &mut pen,
                            wide,
                            &spots,
                            hidden,
                            &arrows,
                            &second,
                            &rule,
                            task.as_deref(),
                        );
                    },
                )
                .size_full(),
            ),
    )
}

#[allow(clippy::too_many_arguments)]
fn draw(
    pen: &mut Pen<'_>,
    wide: f32,
    spots: &[Spot],
    hidden: usize,
    arrows: &[ReachArrow],
    second: &[String],
    rule: &str,
    task: Option<&str>,
) {
    let places: HashMap<&str, Rect> = spots
        .iter()
        .map(|spot| (spot.name.as_str(), spot.place))
        .collect();
    let breaker = arrows
        .iter()
        .find(|arrow| arrow.new)
        .map(|arrow| arrow.from.as_str());
    if hidden > 0 {
        pen.write(
            &format!("+{hidden}"),
            [wide - 14.0, 18.0],
            Ink::new(11.5, theme::text_subtle()),
            Align::Right,
            None,
        );
    }
    let grey = theme::text_muted();
    for arrow in arrows.iter().filter(|arrow| !arrow.new) {
        let (Some(a), Some(b)) = (
            places.get(arrow.from.as_str()),
            places.get(arrow.to.as_str()),
        ) else {
            continue;
        };
        let between = spots
            .iter()
            .any(|spot| spot.place.x > a.x && spot.place.x < b.x);
        if b.x > a.x && !between {
            let y = a.y + a.h * 0.5;
            let (from, to) = (a.x + a.w + 3.0, b.x - 4.0);
            pen.curve(
                [[from, y], [from, y], [to - 4.0, y], [to - 4.0, y]],
                1.5,
                grey,
                None,
            );
            pen.head([to, y], [1.0, 0.0], 7.0, grey);
        } else if b.x > a.x {
            // Over the ones between them.
            let (from, to) = (a.x + a.w * 0.62, b.x + b.w * 0.38);
            pen.curve(
                [
                    [from, a.y],
                    [from + 20.0, a.y - 13.0],
                    [to - 20.0, a.y - 13.0],
                    [to, b.y - 5.0],
                ],
                1.2,
                theme::border_strong(),
                None,
            );
        }
    }
    let red = theme::danger();
    for arrow in arrows.iter().filter(|arrow| arrow.new) {
        let (Some(a), Some(b)) = (
            places.get(arrow.from.as_str()),
            places.get(arrow.to.as_str()),
        ) else {
            continue;
        };
        let (from, to) = (a.x + a.w * 0.5, b.x + b.w * 0.5);
        let bottom = a.y + a.h;
        pen.curve(
            [
                [from, bottom + 2.0],
                [from, bottom + 46.0],
                [to, bottom + 46.0],
                [to, bottom + 9.0],
            ],
            1.8,
            red,
            Some([6.0, 5.0]),
        );
        pen.head([to, bottom + 3.0], [0.0, -1.0], 8.0, red);
        let words = match task {
            Some(task) if crate::appearance::profiles::active().is_v4() => {
                format!("new: “{task}” · breaks {rule}")
            }
            // The rule comes first: a long name is what may be cut.
            Some(task) => format!("new · breaks {rule}: “{task}”"),
            None => format!("new · breaks {rule}"),
        };
        pen.write(
            &words,
            [(from + to) * 0.5, bottom + 56.0],
            Ink::new(12.0, red),
            Align::Centre,
            Some(wide - 40.0),
        );
    }
    pen.strokes();
    for spot in spots {
        let breaks = breaker == Some(spot.name.as_str());
        let lives = !breaks && second.contains(&spot.name);
        let (ground, edge) = if breaks {
            (theme::danger_soft(), theme::danger())
        } else if lives {
            (theme::accent_soft(), theme::accent())
        } else {
            (theme::surface_raised(), theme::border_strong())
        };
        pen.fill_round(spot.place, 9.0, ground);
        pen.outline(spot.place, 9.0, 1.0, edge);
        let about = if breaks {
            Some("breaks the rule")
        } else if lives {
            Some("version 2 works here")
        } else {
            None
        };
        // Cut words say less than the colour does.
        let about = about.filter(|words| spot.place.w >= words.len() as f32 * 6.4 + 18.0);
        let y = spot.place.y + if about.is_some() { 19.0 } else { 27.0 };
        pen.write(
            &spot.name,
            [spot.place.x + 11.0, y],
            // The names of the parts of a project are long: they shrink before they are cut.
            Ink::new(
                if spot.name.len() > 13 { 11.0 } else { 12.5 },
                theme::text(),
            )
            .strong()
            .mono(),
            Align::Left,
            Some(spot.place.w - 20.0),
        );
        if let Some(about) = about {
            pen.write(
                about,
                [spot.place.x + 11.0, spot.place.y + 35.0],
                Ink::new(11.0, theme::text_muted()),
                Align::Left,
                Some(spot.place.w - 18.0),
            );
        }
    }
}

// ------------------------------------------------------------------ the analysis

/// The analysis was not asked for yet: what it costs, and the button that starts it.
fn ask_for_it(
    model: &AppModel,
    read: &CreationReading,
    rule: &str,
    cx: &mut Context<AppModel>,
) -> Div {
    let assessment = read.view.assessment.as_ref().map(|(version, _)| *version);
    let (creation, rule) = (read.view.id.clone(), rule.to_owned());
    let ready = model.forge_v4.busy.is_none() && assessment.is_some() && read.waits_for_review;
    let left = (read.view.budget_tokens - read.view.spent_tokens).max(0);
    ending(
        vec![
            button(
                "forge-analyse",
                Some(Icon::GitCompare),
                "Analyse the break",
                ButtonVariant::Primary,
                ready,
                cx,
                move |model, _, cx| {
                    model.do_in_forge(
                        Act::Analyse {
                            creation: creation.clone(),
                            assessment: assessment.unwrap_or_default(),
                            rule: rule.clone(),
                        },
                        cx,
                    );
                },
            )
            .into_any_element(),
        ],
        Some(format!(
            "Compass and Sextant work once each, from the balance of this creation ({} tokens \
             left).",
            super::view::amount(left)
        )),
    )
}

/// The column of the names, in the comparison and in what costs and risks each side.
const SIDES: f32 = 56.0;

/// What one of the two plans says, in its column.
fn side(words: impl Into<SharedString>, ink: gpui::Rgba) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .text_color(theme::words(ink))
        .child(words.into())
}

/// The same thing of the plan of today and of version 2, under the columns of the comparison.
fn both(today: &str, second: &str) -> Div {
    div()
        .px(px(15.0))
        .flex()
        .items_start()
        .gap(px(14.0))
        .text_size(px(12.5))
        .line_height(px(18.0))
        .child(div().w(px(SIDES)).flex_shrink_0())
        .child(side(today.to_owned(), theme::text()))
        .child(side(second.to_owned(), theme::text_muted()))
}

fn alternative(
    model: &AppModel,
    read: &CreationReading,
    rupture: &Rupture,
    analysis: &RuptureAnalysisV1,
    cx: &mut Context<AppModel>,
) -> Div {
    let Some(plan) = analysis.alternative.as_ref() else {
        return div();
    };
    let today = read.view.plan.as_ref().map(|(_, plan)| plan);
    let new: Vec<&PlanTaskV1> = plan
        .tasks
        .iter()
        .filter(|task| today.is_none_or(|today| !today.tasks.contains(task)))
        .collect();
    let gone: Vec<&PlanTaskV1> = today
        .map(|today| {
            today
                .tasks
                .iter()
                .filter(|task| !plan.tasks.contains(task))
                .collect()
        })
        .unwrap_or_default();
    let numbers = |plan: &ikore_contracts::forge::FeaturePlanV1| {
        let first = plan
            .tasks
            .iter()
            .filter(|task| task.kind == PlanTaskKindV1::Foundation)
            .count();
        let all = count(plan.tasks.len(), "task", "tasks");
        if first > 0 {
            format!("{all}, {first} of foundation")
        } else {
            all
        }
    };
    let files = |reach: Option<&ikore_contracts::forge::RuptureReachV1>| {
        reach.map_or_else(String::new, |reach| {
            count(reach.files.len(), "file", "files")
        })
    };
    let rule = &rupture.rule;
    /// A name, what each side says and, when it matters, their colours.
    type Row = (
        &'static str,
        String,
        String,
        Option<(gpui::Rgba, gpui::Rgba)>,
    );
    let rows: Vec<Row> = vec![
        (
            "Rules",
            format!("breaks {rule}"),
            "breaks none".into(),
            Some((theme::danger(), theme::success())),
        ),
        (
            "Tasks",
            today.map(numbers).unwrap_or_default(),
            numbers(plan),
            None,
        ),
        (
            "Reach",
            files(Some(&analysis.reach)),
            files(analysis.alternative_reach.as_ref()),
            None,
        ),
    ];
    let table = div()
        .debug_selector(|| "forge-compare".into())
        .flex()
        .flex_col()
        .child(
            div()
                .px(px(15.0))
                .pb(px(6.0))
                .flex()
                .gap(px(14.0))
                .text_size(px(12.0))
                .child(div().w(px(SIDES)).flex_shrink_0())
                .child(side("Break it (the plan of today)", theme::text_subtle()))
                .child(side("Don't break it (version 2)", theme::text_subtle())),
        )
        .children(rows.into_iter().map(|(name, a, b, inks)| {
            let (first, other) = inks.unwrap_or((theme::text(), theme::text()));
            div()
                .px(px(15.0))
                .py(px(7.0))
                .divider(Side::Top)
                .flex()
                .items_start()
                .gap(px(14.0))
                .text_size(px(12.5))
                .line_height(px(18.0))
                .child(
                    div()
                        .w(px(SIDES))
                        .flex_shrink_0()
                        .text_color(theme::text_muted())
                        .child(name),
                )
                .child(side(a, first))
                .child(side(b, other))
        }));
    let shown = rupture.show_plan;
    let assessment = read.view.assessment.as_ref().map(|(version, _)| *version);
    let (creation, of) = (read.view.id.clone(), rule.clone());
    let line = |glyph: Icon, ink: gpui::Rgba, words: String, kind: &'static str| {
        div()
            .flex()
            .items_start()
            .gap(px(9.0))
            .text_size(px(12.5))
            .line_height(px(18.0))
            .child(div().pt(px(3.0)).child(icon(glyph, px(11.0), ink)))
            .child(div().flex_1().min_w_0().child(words))
            .child(mono(kind))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(9.0))
        .child(table)
        .when(shown, |body| {
            body.child(
                div()
                    .debug_selector(|| "forge-second-plan".into())
                    .px(px(15.0))
                    .pt(px(3.0))
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .children(new.iter().map(|task| {
                        line(
                            Icon::Plus,
                            theme::success(),
                            task.title.clone(),
                            steps::plan_kind_words(task.kind),
                        )
                    }))
                    .children(gone.iter().map(|task| {
                        line(Icon::Minus, theme::danger(), task.title.clone(), "leaves")
                    })),
            )
        })
        .child(
            div()
                .px(px(15.0))
                .pt(px(2.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(button(
                    "forge-keep-second",
                    None,
                    "Keep version 2 and don't break",
                    ButtonVariant::Secondary,
                    model.forge_v4.busy.is_none() && assessment.is_some(),
                    cx,
                    move |model, _, cx| {
                        model.do_in_forge(
                            Act::UsePlan {
                                creation: creation.clone(),
                                choice: PlanChoice::Alternative {
                                    assessment_version: assessment.unwrap_or_default(),
                                    rule_id: of.clone(),
                                },
                            },
                            cx,
                        );
                    },
                ))
                .child(button(
                    "forge-show-second",
                    None,
                    if shown {
                        "Hide what changes in the tasks"
                    } else {
                        "What changes in the tasks"
                    },
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| {
                        if let Some(rupture) = &mut model.forge_v4.journey.rupture {
                            rupture.show_plan = !rupture.show_plan;
                        }
                        cx.notify();
                    },
                )),
        )
}

/// The foundation the break needs first (`N287`): the developer names the tasks, and the app says
/// whether they fit in this feature or deserve one of their own.
fn cost(
    model: &AppModel,
    read: &CreationReading,
    rupture: &Rupture,
    cx: &mut Context<AppModel>,
) -> Div {
    let decided = steps::approved_break(read, &rupture.rule).is_some();
    let asking = model.forge_v4.asking == Some(Asking::Migration);
    let sized = !rupture.migration.is_empty() && !decided;
    inside(
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .children(rupture.migration.iter().enumerate().map(|(index, task)| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .text_size(px(12.5))
                    .child(icon(Icon::Layers, px(12.0), theme::purple()))
                    .child(div().flex_1().min_w_0().child(task.title.clone()))
                    .child(mono("foundation"))
                    .child(crate::widgets::small_icon_button(
                        format!("forge-migration-remove:{index}"),
                        Icon::X,
                        "Take it out",
                        true,
                        cx,
                        move |model, _, cx| {
                            if let Some(rupture) = &mut model.forge_v4.journey.rupture
                                && index < rupture.migration.len()
                            {
                                rupture.migration.remove(index);
                            }
                            model.measure_break(cx);
                        },
                    ))
            }))
            .children(sized.then(|| {
                let (glyph, ink, words) = match &rupture.size {
                    None => (
                        Icon::Clock,
                        theme::text_subtle(),
                        "Counting whether it fits in this feature…".to_owned(),
                    ),
                    Some(Ok((true, title))) => (
                        Icon::TriangleAlert,
                        theme::warning(),
                        format!(
                            "This is larger than the feature itself. It becomes “{title}”, which \
                             this feature waits for, created together in Ready."
                        ),
                    ),
                    Some(Ok((false, _))) => (
                        Icon::Check,
                        theme::success(),
                        "It fits in this feature: these tasks go first, marked as foundation."
                            .to_owned(),
                    ),
                    Some(Err(error)) => (Icon::TriangleAlert, theme::danger(), error.clone()),
                };
                div()
                    .debug_selector(|| "forge-migration-size".into())
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .text_size(px(12.5))
                    .line_height(px(18.0))
                    .text_color(theme::words(ink))
                    .child(div().pt(px(3.0)).child(icon(glyph, px(12.0), ink)))
                    .child(div().min_w_0().child(words))
            }))
            .when(asking, |body| {
                body.child(ask_line(
                    model,
                    "What has to be done before the break? In English, as the tasks of the plan.",
                    "Add it",
                    false,
                    cx,
                    |model, words, cx| model.add_migration(&words, cx),
                ))
            })
            .when(!asking && !decided, |body| {
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .child(button(
                            "forge-add-migration",
                            Some(Icon::Plus),
                            "Add a foundation task",
                            ButtonVariant::Ghost,
                            true,
                            cx,
                            |model, window, cx| {
                                model.ask_in_forge(Asking::Migration, window, cx);
                            },
                        ))
                        .child(info_tip(
                            "forge-migration",
                            "What the break needs first goes before the other tasks. If it is \
                             larger than the feature, by the same count of batches, the app \
                             suggests a feature of its own that this one waits for.",
                        )),
                )
            }),
    )
}

fn risk(analysis: &RuptureAnalysisV1, choices: &RuptureChoices) -> Div {
    inside(
        div().flex().flex_col().gap(px(9.0)).child(
            div()
                .flex()
                .items_start()
                .gap(px(9.0))
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(theme::text_muted())
                .child(
                    div()
                        .pt(px(2.0))
                        .child(icon(Icon::Eye, px(13.0), theme::text_muted())),
                )
                .child(div().min_w_0().child(integrator_words(analysis, choices))),
        ),
    )
}

/// What the Integrator goes on checking at the close of each run (`N290`).
fn integrator_words(analysis: &RuptureAnalysisV1, choices: &RuptureChoices) -> String {
    let rule = &analysis.rule_id;
    match choices.paths.as_slice() {
        [] => format!("The Integrator checks {rule} at every close, in the whole project."),
        [one] => format!(
            "The Integrator goes on checking {rule} everywhere but {}: what goes past it is a \
             finding.",
            tail(one)
        ),
        [one, rest @ ..] => format!(
            "The Integrator goes on checking {rule} everywhere but {} and {}: what goes past \
             them is a finding.",
            tail(one),
            count(rest.len(), "other place", "other places")
        ),
    }
}

fn recommendation(analysis: &RuptureAnalysisV1) -> Div {
    let Some(words) = &analysis.comparison else {
        return div();
    };
    div().pt(px(12.0)).child(
        surface()
            .debug_selector(|| "forge-recommendation".into())
            .relative()
            .px(px(16.0))
            .py(px(12.0))
            .gap(px(5.0))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(12.0))
                    .bottom(px(12.0))
                    .w(px(2.5))
                    .rounded_r(px(2.0))
                    .bg(theme::purple()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(12.0))
                    .text_color(theme::text_muted())
                    .child(agent_dot(SEXTANT))
                    .child("Sextant recommends"),
            )
            .child(
                div()
                    .text_size(px(14.0))
                    .line_height(px(20.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(words.recommendation.clone()),
            )
            .child(note(words.rationale.clone())),
    )
}

// ------------------------------------------------------------------ the decision

/// Why a way is not open, or nothing when it is.
fn closed(
    read: &CreationReading,
    rupture: &Rupture,
    choices: &RuptureChoices,
    way: Way,
) -> Option<&'static str> {
    if rupture.fast && way != Way::Temporary {
        return Some("The fast path is always a temporary exception.");
    }
    let by_agent = steps::checked_by_agent(read, &rupture.rule);
    match way {
        Way::ChangeRule if !by_agent && choices.replacement.is_none() => {
            Some("The app cannot word a new rule that it could still check.")
        }
        Way::Exception | Way::Temporary if choices.paths.is_empty() => Some(
            "The plan does not name the file the exception would cover: adjust the plan first.",
        ),
        _ => None,
    }
}

fn ways(
    model: &AppModel,
    read: &CreationReading,
    rupture: &Rupture,
    analysis: &RuptureAnalysisV1,
    choices: &RuptureChoices,
    way: Way,
    cx: &mut Context<AppModel>,
) -> Div {
    let rule = &rupture.rule;
    let suggestion = recommended(analysis).filter(|_| !rupture.fast);
    let place = match choices.paths.as_slice() {
        [] => "the files of this feature".to_owned(),
        [one] => tail(one),
        [one, rest @ ..] => format!("{} and {} more", tail(one), rest.len()),
    };
    let new_rule = choices
        .replacement
        .as_ref()
        .map(|rule| rule.statement.replace('`', ""));
    let all: [(Way, &'static str, &'static str, String, String); 3] = [
        (
            Way::ChangeRule,
            "change",
            "Change the rule",
            match new_rule {
                Some(words) => format!("{rule} is rewritten for the whole project: {words}"),
                None => format!("{rule} is rewritten for the whole project."),
            },
            format!("Features planned with {rule} get “Review the plan?” on the Home."),
        ),
        (
            Way::Exception,
            "exception",
            "Exception",
            format!("{rule} stays. Only {place} may do it."),
            "The app goes on checking the rule everywhere else.".into(),
        ),
        (
            Way::Temporary,
            "temporary",
            "Temporary exception",
            format!("The same exception, with a date to review it. Only {place} may do it."),
            "On that day the Home asks: turn it into a rule, extend it or fix it.".into(),
        ),
    ];
    let narrow = f32::from(model.forge_v4.step_frame.get().size.width);
    let narrow = narrow > 1.0 && narrow < 560.0;
    div()
        .divider(Side::Top)
        .divider(Side::Bottom)
        .flex()
        .when(narrow, |list| list.flex_col())
        .children(
            all.into_iter()
                .enumerate()
                .map(|(index, (each, id, name, what, then))| {
                    let on = way == each;
                    let shut = closed(read, rupture, choices, each);
                    let selector = format!("forge-way:{id}");
                    let mut card = div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .flex_1()
                        .min_w_0()
                        .px(px(15.0))
                        .py(px(11.0))
                        .when(index > 0 && !narrow, |card| card.divider(Side::Left))
                        .when(index > 0 && narrow, |card| card.divider(Side::Top))
                        .when(on && shut.is_none(), |card| card.bg(theme::accent_soft()))
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .child(knob(on && shut.is_none()))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(13.0))
                                        .font_weight(theme::strong())
                                        .child(name),
                                ),
                        )
                        .when(suggestion == Some(each), |card| {
                            card.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme::words(theme::purple()))
                                    .child("Sextant suggests it"),
                            )
                        })
                        .child(note(what).text_size(px(12.0)).line_height(px(17.0)))
                        .child(
                            note(then)
                                .text_size(px(12.0))
                                .line_height(px(17.0))
                                .text_color(theme::text_subtle()),
                        );
                    if let Some(why) = shut {
                        card = card.opacity(0.5).tooltip(crate::widgets::text_tooltip(why));
                    } else {
                        card = card
                            .tab_index(0)
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::hover_bg()))
                            .focus_row(theme::hover_bg())
                            .on_click(cx.listener(move |model, _, _, cx| {
                                if let Some(rupture) = &mut model.forge_v4.journey.rupture {
                                    rupture.way = Some(each);
                                    // The words were about the other choice.
                                    rupture.words = None;
                                    rupture.editing = false;
                                }
                                model.measure_break(cx);
                            }));
                    }
                    card
                }),
        )
}

/// The node of a choice: lit when it is the one.
fn knob(on: bool) -> Div {
    div()
        .flex_shrink_0()
        .size(px(13.0))
        .rounded_full()
        .border(px(1.5))
        .border_color(if on {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .flex()
        .items_center()
        .justify_center()
        .when(on, |knob| {
            knob.child(div().size(px(6.0)).rounded_full().bg(theme::accent()))
        })
}

fn dates(model: &AppModel, rupture: &Rupture, fast: bool, cx: &mut Context<AppModel>) -> Div {
    let mut all = vec![
        (Until::TwoWeeks, "in 2 weeks".to_owned()),
        (Until::Month, "in 1 month".to_owned()),
    ];
    if let Until::On(day) = &rupture.until {
        all.push((rupture.until.clone(), format!("on {day}")));
    }
    // The fast path needs a date (`N289`).
    if !fast {
        let state = &model.forge_v4;
        let me = state.current().map(|read| read.view.feature_id.clone());
        let first = steps_first(model).or_else(|| {
            state
                .desk
                .cards
                .iter()
                .find(|card| {
                    Some(&card.id) != me.as_ref()
                        && !matches!(card.state, CardState::Completed | CardState::Creating)
                })
                .map(|card| card.title.clone())
        });
        all.extend(first.map(|title| {
            let words = format!("when {title} ships");
            (Until::Ships(title), words)
        }));
    }
    div()
        .px(px(15.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .child("Review")
        .child(info_tip(
            "forge-until",
            "On that day the Home shows the exception again: turn it into a rule, extend it or fix \
             it.",
        ))
        .children(all.into_iter().enumerate().map(|(index, (until, words))| {
            let on = rupture.until == until;
            let date = date_of(model, &until);
            let selector = format!("forge-until:{index}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .max_w(px(280.0))
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .row_corners()
                .border_1()
                .border_color(if on {
                    theme::accent()
                } else {
                    theme::border_strong()
                })
                .when(on, |chip| chip.text_color(theme::text()))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .hover(|style| style.border_color(theme::accent()))
                .focus_visible(|style| style.border_color(theme::accent()))
                .control_space(10., 0., if on { theme::text() } else { theme::accent() })
                .on_click(cx.listener(move |model, _, _, cx| {
                    if let Some(rupture) = &mut model.forge_v4.journey.rupture {
                        rupture.until = until.clone();
                    }
                    model.measure_break(cx);
                }))
                .child(div().min_w_0().truncate().child(words))
                .children(date.map(|date| mono(day(&date))))
                .when(index == 0, |chip| {
                    chip.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::words(theme::purple()))
                            .child("suggested"),
                    )
                })
        }))
        .child(
            button(
                "forge-until-day",
                None,
                "Another day",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, window, cx| model.ask_in_forge(Asking::Date, window, cx),
            )
            .h(px(26.0)),
        )
}

/// What this feature waits for is the likeliest thing to end an exception.
fn steps_first(model: &AppModel) -> Option<String> {
    let state = &model.forge_v4;
    let read = state.current()?;
    let (_, found) = read.view.assessment.as_ref()?;
    found
        .dependencies
        .iter()
        .find_map(|link| state.desk.card(&link.feature_id))
        .filter(|card| card.state != CardState::Completed)
        .map(|card| card.title.clone())
}

// ------------------------------------------------------------------ what goes to Sky

/// The words that go to Sky: Sextant's, or what the fast path writes by itself.
fn default_words(
    read: &CreationReading,
    rupture: &Rupture,
    analysis: &RuptureAnalysisV1,
    choices: &RuptureChoices,
    way: Way,
) -> String {
    let rule = &rupture.rule;
    if way == Way::ChangeRule
        && let Some(new) = &choices.replacement
    {
        return format!("Rule {rule} now reads: {}", new.statement);
    }
    if let Some(words) = &analysis.comparison
        && !rupture.fast
    {
        return words.decision_text.clone();
    }
    let title = read
        .view
        .brief
        .as_ref()
        .map(|(_, brief)| brief.title.clone())
        .unwrap_or_default();
    let place = if choices.paths.is_empty() {
        "the files of this feature".to_owned()
    } else {
        choices.paths.join(", ")
    };
    format!(
        "Only {place} may break rule {rule}, to deliver \"{title}\". The rule still applies \
         everywhere else. Decided on the fast path, without an alternative."
    )
}

fn sky_words(
    model: &AppModel,
    read: &CreationReading,
    rupture: &Rupture,
    analysis: &RuptureAnalysisV1,
    choices: &RuptureChoices,
    way: Way,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.forge_v4;
    let words = rupture
        .words
        .clone()
        .unwrap_or_else(|| default_words(read, rupture, analysis, choices, way));
    let title = match way {
        Way::ChangeRule => format!("Rule {} rewritten", rupture.rule),
        Way::Exception => format!("Exception for rule {}", rupture.rule),
        Way::Temporary => format!("Temporary exception for rule {}", rupture.rule),
    };
    let until = match (&rupture.until, date_of(model, &rupture.until)) {
        _ if way != Way::Temporary => None,
        (_, Some(date)) => Some(format!("Review on {date}.")),
        (Until::Ships(title), None) => Some(format!("Review when \"{title}\" ships.")),
        _ => None,
    };
    let start = words.clone();
    div().pt(px(12.0)).child(
        surface()
            .debug_selector(|| "forge-sky-words".into())
            .child(
                div()
                    .h(px(40.0))
                    .px(px(15.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(icon(Icon::BookOpen, px(13.0), theme::text_muted()))
                    .child("What stays in Sky")
                    .child(mono("observatory/decisions/"))
                    .when(rupture.words.is_some(), |head| {
                        head.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme::words(theme::purple()))
                                .child("adjusted by you"),
                        )
                    })
                    .child(info_tip(
                        "forge-sky-words",
                        "A decision of the project, in English as everything in Sky. You may \
                         adjust it. The ADRs of the repository are never edited.",
                    ))
                    .child(div().flex_1())
                    .when(!rupture.editing, |head| {
                        head.child(
                            button(
                                "forge-edit-words",
                                None,
                                "Adjust the text",
                                ButtonVariant::Ghost,
                                true,
                                cx,
                                move |model, window, cx| {
                                    model.edit_sky_words(&start, window, cx);
                                },
                            )
                            .h(px(24.0)),
                        )
                    }),
            )
            .map(|sheet| {
                if rupture.editing {
                    sheet.child(
                        div()
                            .px(px(15.0))
                            .pb(px(13.0))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .children(state.sky_words.clone())
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.0))
                                    .child(button(
                                        "forge-save-words",
                                        None,
                                        "Save the text",
                                        ButtonVariant::Secondary,
                                        true,
                                        cx,
                                        |model, _, cx| model.save_sky_words(cx),
                                    ))
                                    .child(button(
                                        "forge-drop-words",
                                        None,
                                        "Cancel",
                                        ButtonVariant::Ghost,
                                        true,
                                        cx,
                                        |model, _, cx| {
                                            if let Some(rupture) =
                                                &mut model.forge_v4.journey.rupture
                                            {
                                                rupture.editing = false;
                                            }
                                            cx.notify();
                                        },
                                    )),
                            ),
                    )
                } else {
                    sheet.child(
                        div()
                            .px(px(15.0))
                            .pb(px(14.0))
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .text_size(px(13.0))
                            .line_height(px(19.0))
                            .child(div().font_weight(theme::strong()).child(title))
                            .child(words.replace('`', ""))
                            .children(
                                until.map(|until| {
                                    div().text_color(theme::text_muted()).child(until)
                                }),
                            ),
                    )
                }
            }),
    )
}

fn approve(
    model: &AppModel,
    read: &CreationReading,
    rupture: &Rupture,
    analysis: &RuptureAnalysisV1,
    choices: &RuptureChoices,
    way: Way,
    cx: &mut Context<AppModel>,
) -> Div {
    let shut = closed(read, rupture, choices, way);
    let request = model.rupture_request(read, rupture, analysis, choices, way);
    let creation = read.view.id.clone();
    // The core counts what comes before the break; it is not approved without that answer.
    let sized = rupture.migration.is_empty() || matches!(rupture.size, Some(Ok(_)));
    let ready = shut.is_none()
        && sized
        && !rupture.editing
        && model.forge_v4.busy.is_none()
        && model.forge_v4.asking.is_none();
    ending(
        vec![
            button(
                "forge-approve-break",
                Some(Icon::Check),
                "Approve the break",
                ButtonVariant::Primary,
                ready && request.is_some(),
                cx,
                move |model, _, cx| {
                    if let Some(request) = request.clone() {
                        model.do_in_forge(
                            Act::Break {
                                creation: creation.clone(),
                                request: Box::new(request),
                            },
                            cx,
                        );
                    }
                },
            )
            .into_any_element(),
            button(
                "forge-leave-break",
                None,
                "Go back without deciding",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| model.close_rupture(cx),
            )
            .into_any_element(),
        ],
        Some(shut.map_or_else(
            || {
                "Nothing is written now: Ready writes the decision in Sky together with the \
                 creation."
                    .to_owned()
            },
            str::to_owned,
        )),
    )
}

fn settled(request: &ApproveRuptureV1) -> Div {
    div().pt(px(14.0)).child(
        surface()
            .debug_selector(|| "forge-break-settled".into())
            .relative()
            .px(px(16.0))
            .py(px(12.0))
            .gap(px(5.0))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(12.0))
                    .bottom(px(12.0))
                    .w(px(2.5))
                    .rounded_r(px(2.0))
                    .bg(theme::purple()),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(theme::strong())
                    .child(format!("Approved as {}", request_words(request))),
            )
            .child(note(
                request
                    .decision_text
                    .clone()
                    .unwrap_or_else(|| request.reason.clone()),
            ))
            .child(
                note("To decide it again, change the assessment: Sextant looks at the plan anew.")
                    .text_color(theme::text_subtle()),
            ),
    )
}

// ------------------------------------------------------------------ what it does

impl AppModel {
    /// The conflict grows until it is the page, in the place of the step (`440 ms`).
    pub(crate) fn open_rupture(&mut self, rule: &str, fast: bool, cx: &mut Context<Self>) {
        if self.forge_v4.zoom.is_some() {
            return;
        }
        let open = self.forge_v4.current().is_some_and(|read| {
            steps::conflicts(read)
                .iter()
                .any(|each| each.rule_id == rule)
        });
        if !open {
            return;
        }
        // What was chosen before stays chosen, when the developer comes back to it.
        let creation = self.forge_v4.journey.creation.clone().unwrap_or_default();
        let kept = self
            .forge_v4
            .breaks
            .remove(&(creation, rule.to_owned(), fast));
        let rupture = kept.unwrap_or_else(|| Rupture {
            rule: rule.to_owned(),
            fast,
            way: None,
            until: Until::TwoWeeks,
            words: None,
            editing: false,
            show_plan: false,
            migration: Vec::new(),
            size: None,
        });
        self.forge_v4.asking = None;
        let from = self.place_of(&format!("conflict:{rule}"));
        match from {
            Some(from) if !motion::reduced_motion() => {
                self.start_zoom(
                    Zoom {
                        from,
                        to: None,
                        inside: true,
                        since: Instant::now(),
                        length: glide::BREAK_OPENS,
                        land: Some(Land::Break(rupture)),
                        landed: None,
                    },
                    cx,
                );
            }
            _ => {
                self.forge_v4.journey.rupture = Some(rupture);
                self.forge_v4.step_scroll.set_offset(Default::default());
                self.forge_v4.appear(glide::BREAK_REVEALS);
            }
        }
        cx.notify();
    }

    /// Back to the assessment: the page folds into the conflicts (`400 ms`).
    pub(crate) fn close_rupture(&mut self, cx: &mut Context<Self>) {
        self.keep_break(cx);
        let state = &mut self.forge_v4;
        if state.journey.rupture.take().is_none() {
            return;
        }
        state.asking = None;
        let key = super::weigh::CONFLICTS.to_owned();
        // Its place is only known once the assessment is drawn again.
        state.places.borrow_mut().remove(&key);
        state.reveal = Some((key.clone(), 8));
        if motion::reduced_motion() {
            state.appear(motion::REDUCED_FADE);
        } else {
            let from = state.step_frame.get();
            self.start_zoom(
                Zoom {
                    from,
                    to: Some(key.clone()),
                    inside: true,
                    since: Instant::now(),
                    length: glide::BREAK_CLOSES,
                    land: Some(Land::Light(key)),
                    landed: None,
                },
                cx,
            );
        }
        cx.notify();
    }

    /// Leaving the page is not giving up: the way, the date, the words and the tasks come back.
    pub(super) fn keep_break(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.forge_v4;
        let (Some(creation), Some(rupture)) =
            (state.journey.creation.clone(), &state.journey.rupture)
        else {
            return;
        };
        let mut rupture = rupture.clone();
        if std::mem::take(&mut rupture.editing) {
            let words = state
                .sky_words
                .as_ref()
                .map(|input| input.read(cx).value().trim().to_owned());
            rupture.words = words.filter(|words| !words.is_empty()).or(rupture.words);
        }
        let key = (creation, rupture.rule.clone(), rupture.fast);
        state.breaks.insert(key, rupture);
    }

    /// The day the developer wrote, when it is one that comes.
    fn review_on(&mut self, words: &str, cx: &mut Context<Self>) {
        let today = chrono::DateTime::from_timestamp_millis(self.forge_v4.now())
            .unwrap_or_default()
            .date_naive();
        let day = chrono::NaiveDate::parse_from_str(words.trim(), "%Y-%m-%d").ok();
        let Some(day) = day.filter(|day| *day > today) else {
            self.forge_trouble("Write a day after today, as in 2027-03-15.".into(), cx);
            return;
        };
        self.forge_v4.asking = None;
        if let Some(rupture) = &mut self.forge_v4.journey.rupture {
            rupture.until = Until::On(day.to_string());
        }
        self.measure_break(cx);
    }

    fn edit_sky_words(&mut self, words: &str, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if let Some(input) = self.forge_v4.sky_words.clone() {
            let words = words.to_owned();
            input.update(cx, |input, cx| input.set_value(words, cx));
            gpui::Focusable::focus_handle(input.read(cx), cx).focus(window);
        }
        if let Some(rupture) = &mut self.forge_v4.journey.rupture {
            rupture.editing = true;
        }
        cx.notify();
    }

    fn save_sky_words(&mut self, cx: &mut Context<Self>) {
        let words = self
            .forge_v4
            .sky_words
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if words.is_empty() {
            return;
        }
        if let Some(rupture) = &mut self.forge_v4.journey.rupture {
            rupture.words = Some(words);
            rupture.editing = false;
        }
        cx.notify();
    }

    /// A foundation task, with the modules and the criteria of the task that breaks the rule.
    fn add_migration(&mut self, words: &str, cx: &mut Context<Self>) {
        let made = self.forge_v4.current().and_then(|read| {
            let rupture = self.forge_v4.journey.rupture.as_ref()?;
            let fits = &steps::architecture(read)?.fits;
            let fit = fits
                .iter()
                .find(|fit| fit.broken_rules.contains(&rupture.rule))
                .or_else(|| {
                    fits.iter()
                        .find(|fit| fit.touched_rules.contains(&rupture.rule))
                })?;
            let (_, plan) = read.view.plan.as_ref()?;
            let task = plan.tasks.iter().find(|task| task.id == fit.task_id)?;
            // One id for ever: another rule, or a task taken out, never gives it again.
            let id = format!("break-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
            let first = words.lines().next().unwrap_or(words);
            Some(PlanTaskV1 {
                title: first.chars().take(200).collect(),
                kind: PlanTaskKindV1::Foundation,
                description: words.to_owned(),
                criteria: vec![TaskCriterionV1 {
                    id: format!("{id}-1"),
                    description: format!("Done before the break: {first}"),
                }],
                new_dependencies: Vec::new(),
                depends_on: Vec::new(),
                destination_hint: None,
                id,
                ..task.clone()
            })
        });
        self.forge_v4.asking = None;
        match (made, &mut self.forge_v4.journey.rupture) {
            (Some(task), Some(rupture)) => {
                rupture.migration.push(task);
                self.measure_break(cx);
            }
            _ => self.forge_trouble(
                "No task of the plan breaks this rule, so nothing has to come before it.".into(),
                cx,
            ),
        }
        cx.notify();
    }

    /// Asks the core whether the foundation deserves a feature of its own, off the interface
    /// thread. The break is not approved before it answers.
    fn measure_break(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let demo = self
            .forge_v4
            .demo
            .then(|| format!("Migration: {}", super::journey::title(self)));
        let request = self.forge_v4.current().and_then(|read| {
            let rupture = self.forge_v4.journey.rupture.as_ref()?;
            let analysis = steps::conflicts(read)
                .iter()
                .find(|each| each.rule_id == rupture.rule)?;
            let choices = read.choices.get(&rupture.rule)?;
            let way = way_of(rupture, analysis);
            let request = self.bare_request(read, rupture, analysis, choices, way)?;
            Some((read.view.id.clone(), request))
        });
        let Some(rupture) = &mut self.forge_v4.journey.rupture else {
            return;
        };
        rupture.size = None;
        if rupture.migration.is_empty() {
            return;
        }
        if let Some(title) = demo {
            rupture.size = Some(Ok((rupture.migration.len() > 4, title)));
            return;
        }
        let (Some(core), Some((creation, request))) = (self.core.clone(), request) else {
            return;
        };
        let runtime = core.runtime_handle().clone();
        cx.spawn(async move |this, cx| {
            let asked = request.clone();
            let found = runtime
                .spawn_blocking(move || {
                    let service = core.persistence();
                    service
                        .preview_creation_migration(&creation, &asked)
                        .map(|found| {
                            found.map_or((false, String::new()), |found| {
                                (found.separate_feature, found.title)
                            })
                        })
                        .map_err(|error| error.to_string())
                })
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
            this.update(cx, |model, cx| {
                // Only the answer about what is on screen counts.
                if let Some(rupture) = &mut model.forge_v4.journey.rupture
                    && rupture.rule == request.rule_id
                    && rupture.migration == request.migration
                {
                    rupture.size = Some(found);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn bare_request(
        &self,
        read: &CreationReading,
        rupture: &Rupture,
        analysis: &RuptureAnalysisV1,
        choices: &RuptureChoices,
        way: Way,
    ) -> Option<ApproveRuptureV1> {
        let (assessment_version, _) = read.view.assessment.as_ref()?;
        let words = rupture
            .words
            .clone()
            .unwrap_or_else(|| default_words(read, rupture, analysis, choices, way));
        let decision = match way {
            Way::ChangeRule => RuptureDecisionV1::ChangeRule {
                replacement: match &choices.replacement {
                    Some(rule) => rule.clone(),
                    None => {
                        // Only an agent checks it: the words are the rule.
                        let known = steps::architecture(read)?
                            .context
                            .rules
                            .iter()
                            .find(|rule| rule.id == rupture.rule)?;
                        let mut rule = known.clone();
                        rule.statement = words.chars().take(400).collect();
                        rule
                    }
                },
            },
            Way::Exception => RuptureDecisionV1::Exception {
                paths: choices.paths.clone(),
            },
            Way::Temporary => RuptureDecisionV1::TemporaryException {
                paths: choices.paths.clone(),
                until: date_of(self, &rupture.until).unwrap_or_default(),
                condition: match &rupture.until {
                    Until::Ships(title) => Some(format!("when \"{title}\" ships")),
                    _ => None,
                },
            },
        };
        Some(ApproveRuptureV1 {
            assessment_version: *assessment_version,
            rule_id: rupture.rule.clone(),
            decision,
            reason: words.chars().take(400).collect(),
            // What Sextant wrote goes as it is; the other words are the developer's.
            decision_text: (rupture.words.is_some() || (way == Way::ChangeRule && !rupture.fast))
                .then_some(words),
            break_now: rupture.fast,
            link_larger_migration: false,
            migration: rupture.migration.clone(),
        })
    }

    pub(crate) fn rupture_request(
        &self,
        read: &CreationReading,
        rupture: &Rupture,
        analysis: &RuptureAnalysisV1,
        choices: &RuptureChoices,
        way: Way,
    ) -> Option<ApproveRuptureV1> {
        let mut request = self.bare_request(read, rupture, analysis, choices, way)?;
        if !request.migration.is_empty() {
            request.link_larger_migration = matches!(rupture.size, Some(Ok((true, _))));
        }
        Some(request)
    }

    /// The break was approved: back to the assessment, and the decision flies to the sheet.
    pub(crate) fn break_approved(&mut self, request: &ApproveRuptureV1, cx: &mut Context<Self>) {
        let words = format!("Break: {}", steps::decision_words(&request.decision));
        let key = format!("conflict:{}", request.rule_id);
        self.close_rupture(cx);
        self.forge_v4
            .breaks
            .retain(|(_, rule, _), _| *rule != request.rule_id);
        self.push_header_notice(
            crate::session::HeaderNoticeKind::Notice,
            "Break approved. Nothing is written yet: Ready writes it in Sky with the creation.",
            cx,
        );
        if motion::reduced_motion() {
            self.forge_v4
                .light(section_key("architecture"), glide::SHEET_LIGHTS);
            return;
        }
        // The chip leaves the conflict once the page is folded into it.
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(glide::BREAK_CLOSES + glide::BREAK_REVEALS)
                .await;
            this.update(cx, |model, cx| {
                model.fly_to_sheet(words, &key, "architecture", cx);
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arrow(from: &str, to: &str, new: bool) -> ReachArrow {
        ReachArrow {
            from: from.into(),
            to: to.into(),
            new,
        }
    }

    #[test]
    fn the_drawing_keeps_both_ends_of_the_new_arrow_and_what_is_between_them() {
        let arrows = [
            arrow("ui", "core", false),
            arrow("core", "db", false),
            arrow("ui", "contracts", false),
            arrow("ui", "db", true),
        ];
        let modules = ["contracts", "core", "db", "ui", "app", "tests"].map(str::to_owned);
        let names = |width: f32| {
            let (spots, hidden) = arrange(&modules, &arrows, width);
            let last = spots.last().unwrap().place;
            assert!(spots[0].place.x >= 0.0 && last.x + last.w <= width);
            let names: Vec<String> = spots.into_iter().map(|spot| spot.name).collect();
            (names.join(" "), hidden)
        };
        assert_eq!(names(700.0), ("ui core db contracts".into(), 2));
        assert_eq!(names(400.0), ("ui core db".into(), 3));
        // Without a new arrow, only an agent sees the break: the modules, as they come.
        let (spots, _) = arrange(&modules, &arrows[..2], 700.0);
        assert_eq!(spots[0].name, "contracts");
        assert!(arrange(&[], &[], 700.0).0.is_empty());
    }

    #[test]
    fn what_sextant_recommends_comes_marked() {
        let read = super::super::demo::reading(1_798_000_000_000, false);
        let mut analysis = steps::conflicts(&read.creations[0])[0].clone();
        assert_eq!(recommended(&analysis), None, "nothing was compared yet");
        let mut words = ikore_contracts::forge::RuptureComparisonV1 {
            current_cost: String::new(),
            current_risk: String::new(),
            alternative_cost: String::new(),
            alternative_risk: String::new(),
            recommendation: String::new(),
            rationale: String::new(),
            decision_text: String::new(),
        };
        for (said, way) in [
            (
                "Take the temporary exception, with a date.",
                Some(Way::Temporary),
            ),
            (
                "Change the rule for the whole project.",
                Some(Way::ChangeRule),
            ),
            ("Grant an exception to one file.", Some(Way::Exception)),
            ("Keep version 2 of the plan.", None),
        ] {
            words.recommendation = said.into();
            analysis.comparison = Some(words.clone());
            assert_eq!(recommended(&analysis), way, "{said}");
        }
    }

    #[test]
    fn a_path_inside_a_sentence_is_its_end() {
        assert_eq!(tail("crates/ikore-ui/src/a/b.rs"), "a/b.rs");
        assert_eq!(tail("b.rs"), "b.rs");
        assert_eq!(day("2027-01-07"), "Jan 7");
        assert_eq!(day("soon"), "soon");
    }
}
