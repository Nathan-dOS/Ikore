//! The steps after the plan: the assessment, with the conflicts of the architecture that hold it
//! (`N251`, `N284`, `N288`), the dependencies (`N252`), the wave and Ready. Sextant recommends and
//! the rule of the waves suggests; the developer decides every one of them.

use std::time::Instant;

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, canvas, div, prelude::*, px};
use ikore_contracts::forge::{
    DependencyDirectionV1, FeatureAssessmentV1, RecommendationV1, RuptureAnalysisV1,
};
use ikore_core::feature_forge::Wave;
use ikore_core::persistence_service::{CardDecision, CreationReading, CreationStep};

use super::Asking;
use super::acts::Act;
use super::desk::{CardState, Column, ice_words};
use super::glide;
use super::journey::{ask_line, change_step, ending, heading, not_yet, working};
use super::steps::{self, ConflictState, SEXTANT, Standing};
use super::talk::suggested;
use super::view::{button, chip, code, mono, note, placed, surface};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::icons::Icon;
use crate::needs_you::words::count;
use crate::pipelines_v4::world::Rect;
use crate::pulsations_v4::pen::{Align, Ink, Pen};
use crate::theme;
use crate::widgets::{ButtonVariant, icon, info_tip, text_tooltip};

const IMPACT: [&str; 5] = ["Minimal", "Low", "Moderate", "High", "Highest"];
const CONFIDENCE: [&str; 5] = ["Guess", "Hypothesis", "Estimate", "Validated", "Proven"];
const EFFORT: [&str; 5] = ["Trivial", "Simple", "Moderate", "Complex", "Heavy"];

/// The names of the grades and of the dimensions, one column for both.
const NAMES: f32 = 84.0;

pub(crate) fn ice(assessment: &FeatureAssessmentV1) -> f64 {
    let grades = &assessment.ice;
    f64::from(grades.impact) * f64::from(grades.confidence) / f64::from(grades.effort.max(1))
}

// ------------------------------------------------------------------ the assessment

pub(crate) fn assessment(
    model: &AppModel,
    read: &CreationReading,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.forge_v4;
    let standing = Standing::of(read);
    if standing.step < steps::ASSESSMENT {
        return not_yet(
            "Assessment",
            "Sextant weighs the feature once the plan is accepted. It did not write the plan, so \
             it looks at it with fresh eyes.",
            &standing,
            cx,
        );
    }
    let Some((version, found)) = read
        .view
        .assessment
        .as_ref()
        .filter(|_| standing.working.is_none() || standing.step > steps::ASSESSMENT)
    else {
        return div()
            .child(heading(
                "Assessment",
                "Impact, confidence and effort, with the reason for each one.",
            ))
            .when(standing.halt.is_none() && !standing.stopped, |body| {
                body.child(working(
                    model,
                    read,
                    &[SEXTANT],
                    &["weighs the feature and looks for what it depends on"],
                ))
            });
    };
    let approved = read.view.approved_versions.is_some();
    let ready = read.view.step == CreationStep::Ready || standing.stopped;
    let blocked = steps::approval_blocked(read);
    let body = div()
        .flex()
        .flex_col()
        .child(heading(
            "Assessment",
            "Sextant already graded it; the purple dot marks its choice. Change what you think, \
             then approve or archive.",
        ))
        .child(grades(model, read, *version, found, !ready, cx))
        .child(
            div()
                .relative()
                .pt(px(14.0))
                .flex()
                .items_baseline()
                .gap(px(12.0))
                .child(placed(model, "ice"))
                .child(
                    div()
                        .debug_selector(|| "forge-ice".into())
                        .text_size(px(26.0))
                        .line_height(px(30.0))
                        .font_weight(theme::strong())
                        .child(ice_words(ice(found))),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.5))
                        .text_color(theme::text_subtle())
                        .child("ICE"),
                )
                .child(note(found.rationale.clone()).flex_1().min_w_0()),
        )
        .child(dimensions(found))
        .child(principles(read))
        .children(architecture_line(model, read, cx))
        .children(conflicts(model, read, *version, at, cx))
        .children(change_step(
            model,
            read,
            steps::ASSESSMENT,
            "What should Sextant look at again?",
            cx,
        ));
    if state.asking == Some(Asking::Archive) {
        return body.child(archive_line(model, read, cx));
    }
    if state.asking.is_some() || standing.stopped {
        return body;
    }
    let free = state.busy.is_none();
    if approved {
        return body.child(ending(
            vec![
                button(
                    "forge-to-dependencies",
                    Some(Icon::ChevronRight),
                    "Go to the Dependencies",
                    ButtonVariant::Primary,
                    true,
                    cx,
                    |model, _, cx| model.go_on_from(steps::ASSESSMENT, cx),
                )
                .into_any_element(),
                chip("approved", theme::success(), theme::success_soft()).into_any_element(),
            ],
            None,
        ));
    }
    let versions = read
        .view
        .brief
        .as_ref()
        .zip(read.view.plan.as_ref())
        .map(|((brief, _), (plan, _))| (*brief, *plan));
    let (creation, words) = (
        read.view.id.clone(),
        format!("ICE {} · approved", ice_words(ice(found))),
    );
    let archive = found.recommendation == RecommendationV1::Archive;
    let why = blocked.clone().or_else(|| {
        archive.then(|| "Sextant would archive this one. The decision is yours.".to_owned())
    });
    body.child(ending(
        vec![
            button(
                "forge-approve",
                Some(Icon::Check),
                "Approve and continue",
                ButtonVariant::Primary,
                blocked.is_none() && free && versions.is_some(),
                cx,
                move |model, _, cx| {
                    let Some((brief, plan)) = versions else {
                        return;
                    };
                    model.fly_to_sheet(words.clone(), "ice", "assessment", cx);
                    model.do_in_forge(
                        Act::Approve {
                            creation: creation.clone(),
                            brief,
                            plan,
                        },
                        cx,
                    );
                },
            )
            .into_any_element(),
            button(
                "forge-archive",
                None,
                "Archive with a reason",
                ButtonVariant::Ghost,
                free,
                cx,
                |model, window, cx| model.ask_in_forge(Asking::Archive, window, cx),
            )
            .into_any_element(),
        ],
        why,
    ))
}

pub(crate) fn archive_line(
    model: &AppModel,
    read: &CreationReading,
    cx: &mut Context<AppModel>,
) -> Div {
    let feature = read.view.feature_id.clone();
    // A creation that stopped has nothing left to close: only its feature is archived.
    let creation = (!Standing::of(read).stopped).then(|| read.view.id.clone());
    ask_line(
        model,
        "Why archive it? Optional: the reason stays with the feature.",
        "Archive",
        true,
        cx,
        move |model, words, cx| {
            model.do_in_forge(
                Act::Archive {
                    creation: creation.clone(),
                    feature: feature.clone(),
                    reason: if words.is_empty() {
                        "Archived by the developer.".into()
                    } else {
                        words
                    },
                },
                cx,
            );
        },
    )
}

fn grades(
    model: &AppModel,
    read: &CreationReading,
    version: u32,
    found: &FeatureAssessmentV1,
    open: bool,
    cx: &mut Context<AppModel>,
) -> Div {
    let room = f32::from(model.forge_v4.step_frame.get().size.width);
    let narrow = room > 1.0 && room < 560.0;
    let now = (found.ice.impact, found.ice.confidence, found.ice.effort);
    let by_agent = read.assessed_ice.as_ref().unwrap_or(&found.ice);
    let rows = [
        (
            0,
            "Impact",
            IMPACT,
            now.0,
            by_agent.impact,
            &by_agent.impact_why,
        ),
        (
            1,
            "Confidence",
            CONFIDENCE,
            now.1,
            by_agent.confidence,
            &by_agent.confidence_why,
        ),
        (
            2,
            "Effort",
            EFFORT,
            now.2,
            by_agent.effort,
            &by_agent.effort_why,
        ),
    ];
    surface().children(rows.into_iter().enumerate().map(
        |(place, (which, name, words, value, agent, why))| {
            div()
                .px(px(15.0))
                .py(px(9.0))
                .when(place > 0, |row| row.divider(Side::Top))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(
                            div()
                                .w(px(NAMES))
                                .flex_shrink_0()
                                .text_size(px(13.0))
                                .text_color(theme::text_muted())
                                .child(name),
                        )
                        .child(div().flex_1().flex().justify_between().children(
                            words.into_iter().enumerate().map(|(index, word)| {
                                let grade = index as u8 + 1;
                                let on = value == grade;
                                let suggested = agent == grade;
                                let creation = read.view.id.clone();
                                let mut next = now;
                                match which {
                                    0 => next.0 = grade,
                                    1 => next.1 = grade,
                                    _ => next.2 = grade,
                                }
                                let selector =
                                    format!("forge-grade:{}:{grade}", name.to_lowercase());
                                div()
                                    .id(SharedString::from(selector.clone()))
                                    .debug_selector(move || selector.clone())
                                    .relative()
                                    .flex_shrink_0()
                                    .h(px(28.0))
                                    .px(px(if narrow { 5.0 } else { 11.0 }))
                                    .rounded(px(7.0))
                                    .control_corners()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.0))
                                    .text_color(if on {
                                        theme::text()
                                    } else {
                                        theme::text_subtle()
                                    })
                                    .when(on, |step| {
                                        if crate::appearance::profiles::active().is_v4() {
                                            step.bg(theme::surface_hover())
                                                .font_weight(FontWeight::MEDIUM)
                                        } else {
                                            step.bg(theme::accent_soft())
                                                .font_weight(theme::strong())
                                        }
                                    })
                                    .when(open && model.forge_v4.busy.is_none(), |step| {
                                        let v4 = crate::appearance::profiles::active().is_v4();
                                        let focus_px = if narrow { 3.0 } else { 9.0 };
                                        step.tab_index(0)
                                            .cursor_pointer()
                                            .hover(|style| style.text_color(theme::text()))
                                            .focus_visible(move |style| {
                                                if v4 {
                                                    style.bg(theme::hover_bg())
                                                } else {
                                                    style
                                                        .bg(theme::accent_soft())
                                                        .border_2()
                                                        .border_color(theme::accent())
                                                        .px(px(focus_px))
                                                }
                                            })
                                            .on_click(cx.listener(move |model, _, _, cx| {
                                                model.do_in_forge(
                                                    Act::Grade {
                                                        creation: creation.clone(),
                                                        version,
                                                        grades: next,
                                                    },
                                                    cx,
                                                );
                                            }))
                                    })
                                    .child(word)
                                    .when(suggested, |step| {
                                        step.child(
                                            div()
                                                .absolute()
                                                .bottom(px(2.0))
                                                .size(px(4.0))
                                                .rounded_full()
                                                .bg(theme::purple()),
                                        )
                                    })
                            }),
                        )),
                )
                .child(
                    div()
                        .pl(px(NAMES + if narrow { 5.0 } else { 11.0 }))
                        .text_size(px(12.0))
                        .line_height(px(17.0))
                        .text_color(theme::text_subtle())
                        .child(why.clone()),
                )
        },
    ))
}

fn dimensions(found: &FeatureAssessmentV1) -> Div {
    let screens = [
        ("Value", &found.dimensions.value),
        ("Alignment", &found.dimensions.alignment),
        ("Feasibility", &found.dimensions.feasibility),
        ("Use", &found.dimensions.usability),
    ];
    div().pt(px(14.0)).flex().flex_col().gap(px(7.0)).children(
        screens
            .into_iter()
            .filter(|(_, words)| !words.trim().is_empty())
            .map(|(name, words)| {
                div()
                    .flex()
                    .items_start()
                    .text_size(px(13.0))
                    .line_height(px(19.0))
                    .child(
                        div()
                            .w(px(NAMES + 15.0))
                            .flex_shrink_0()
                            .pl(px(15.0))
                            .text_color(theme::text_muted())
                            .child(name),
                    )
                    .child(div().flex_1().min_w_0().child(words.clone()))
            }),
    )
}

fn check_line(glyph: Icon, ink: gpui::Rgba, words: String) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(9.0))
        .text_size(px(12.5))
        .line_height(px(18.0))
        .text_color(theme::text_muted())
        .child(div().pt(px(2.0)).child(icon(glyph, px(13.0), ink)))
        .child(div().min_w_0().child(words))
}

fn principles(read: &CreationReading) -> Div {
    div().pt(px(16.0)).child(match read.principles.first() {
        Some(path) => check_line(
            Icon::CheckCircle,
            theme::success(),
            format!("Read against the principles of the project ({path})."),
        ),
        None => check_line(
            Icon::Info,
            theme::text_subtle(),
            "This project has no PROJECT_AGENT.md: there were no principles to read it against."
                .into(),
        ),
    })
}

/// What the app compared the plan with. Without accepted rules it never says there is no conflict
/// (`N280`): it says it was not checked.
fn architecture_line(
    model: &AppModel,
    read: &CreationReading,
    cx: &mut Context<AppModel>,
) -> Option<Div> {
    let found = steps::architecture(read)?;
    let line = div().pt(px(7.0)).flex().items_start().gap(px(4.0));
    if steps::has_rules(found) {
        if !steps::conflicts(read).is_empty() {
            return None;
        }
        return Some(
            line.child(check_line(
                Icon::CheckCircle,
                theme::success(),
                format!(
                    "Architecture: {}, against the {}.",
                    steps::fit_words(read),
                    count(found.context.rules.len(), "accepted rule", "accepted rules")
                ),
            ))
            .child(info_tip(
                "forge-architecture-line",
                "The app compared each task with the accepted rules, without tokens. Sextant read \
                 the rules only an agent can check.",
            )),
        );
    }
    let creation = read.view.id.clone();
    let offer = found.offer_load;
    Some(
        div()
            .pt(px(7.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .debug_selector(|| "forge-not-checked".into())
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(4.0))
                    .child(check_line(
                        Icon::CircleHelp,
                        theme::warning(),
                        "Architecture not checked: the project has no accepted rules.".into(),
                    ))
                    .child(info_tip(
                        "forge-not-checked",
                        format!(
                            "{}. Loading the project writes its portrait and proposes rules, \
                             which you accept one by one.",
                            capital(&steps::base_words(found))
                        ),
                    )),
            )
            .children(offer.then(|| {
                let later = creation.clone();
                div()
                    .pl(px(22.0))
                    .flex()
                    .gap(px(6.0))
                    .child(button(
                        "forge-load-project",
                        None,
                        "Load the project",
                        ButtonVariant::Secondary,
                        model.forge_v4.busy.is_none(),
                        cx,
                        move |model, _, cx| {
                            model.do_in_forge(
                                Act::LoadProject {
                                    creation: creation.clone(),
                                    load: true,
                                },
                                cx,
                            );
                        },
                    ))
                    .child(button(
                        "forge-continue-as-is",
                        None,
                        "Continue as is",
                        ButtonVariant::Ghost,
                        model.forge_v4.busy.is_none(),
                        cx,
                        move |model, _, cx| {
                            model.do_in_forge(
                                Act::LoadProject {
                                    creation: later.clone(),
                                    load: false,
                                },
                                cx,
                            );
                        },
                    ))
            })),
    )
}

pub(crate) fn capital(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + letters.as_str()
    })
}

// ------------------------------------------------------------------ the conflicts

fn conflicts(
    model: &AppModel,
    read: &CreationReading,
    version: u32,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> Option<Div> {
    let list = steps::conflicts(read);
    let rules = steps::architecture(read)?.context.rules.len();
    if list.is_empty() {
        return None;
    }
    let open = steps::open_conflicts(read);
    let (glyph, ink, words, about) = if open > 0 {
        (
            Icon::TriangleAlert,
            theme::danger(),
            count(open, "architecture conflict", "architecture conflicts"),
            if open == 1 {
                "holds the approval"
            } else {
                "hold the approval"
            },
        )
    } else {
        (
            Icon::CheckCircle,
            theme::success(),
            "Architecture decided".to_owned(),
            "nothing holds the approval",
        )
    };
    Some(
        div().pt(px(14.0)).child(
            surface()
                .debug_selector(|| "forge-conflicts".into())
                .relative()
                .child(placed(model, "conflicts"))
                .child(
                    div()
                        .h(px(40.0))
                        .px(px(15.0))
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .text_size(px(13.0))
                        .child(icon(glyph, px(14.0), ink))
                        .child(
                            div()
                                .font_weight(theme::strong())
                                .text_color(theme::words(ink))
                                .child(words),
                        )
                        .child(div().text_color(theme::text_muted()).child(about))
                        .child(info_tip(
                            "forge-conflicts",
                            format!(
                                "The app compared the tasks with the {}, without tokens, and \
                                 Sextant read the ones that need reading. The approval waits for \
                                 a decision on each conflict.",
                                count(rules, "accepted rule", "accepted rules")
                            ),
                        )),
                )
                .children(
                    list.iter()
                        .map(|each| conflict(model, read, version, each, at, cx)),
                ),
        ),
    )
}

/// The rule, who checks it and why it does not fit: what every place says of a conflict first.
pub(crate) fn rule_line(read: &CreationReading, rule: &str, tone: gpui::Rgba) -> Div {
    let by_agent = steps::checked_by_agent(read, rule);
    div()
        .flex()
        .items_start()
        .gap(px(9.0))
        .child(
            div()
                .flex_shrink_0()
                .pt(px(1.0))
                .font_family(theme::code_font())
                .text_size(px(12.0))
                .font_weight(theme::strong())
                .text_color(theme::words(tone))
                .child(rule.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.5))
                .line_height(px(19.0))
                .font_weight(FontWeight::MEDIUM)
                .child(steps::rule_statement(read, rule)),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(2.0))
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(if by_agent {
                    "an agent checks it"
                } else {
                    "the app checks it"
                })
                .child(info_tip(
                    format!("rule:{rule}"),
                    if by_agent {
                        "Only an agent can check this rule, reading the tasks and the code. \
                         Sextant did it in the assessment, and it may be wrong."
                    } else {
                        "The app counts it again at every commit, without tokens."
                    },
                )),
        )
}

/// Why the plan does not fit the rule: the task and the arrow it adds, or what Sextant read.
pub(crate) fn conflict_reason(read: &CreationReading, each: &RuptureAnalysisV1) -> Div {
    let rule = &each.rule_id;
    let fits = steps::architecture(read)
        .map(|found| found.fits.as_slice())
        .unwrap_or_default();
    let fit = fits.iter().find(|fit| fit.broken_rules.contains(rule));
    let task = fit.and_then(|fit| {
        let (_, plan) = read.view.plan.as_ref()?;
        plan.tasks.iter().find(|task| task.id == fit.task_id)
    });
    let new = fit.and_then(|fit| fit.dependencies.first());
    let line = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.5))
        .line_height(px(18.0))
        .text_color(theme::text_muted());
    match (task, new) {
        (Some(task), Some(new)) => line
            .child(format!("“{}” creates", task.title))
            .child(code(format!("{} → {}", new.from, new.to))),
        (Some(task), None) => line.child(format!("“{}” does not respect it.", task.title)),
        _ => line.child(each.evidence.clone()),
    }
}

fn conflict(
    model: &AppModel,
    read: &CreationReading,
    version: u32,
    each: &RuptureAnalysisV1,
    _: Instant,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.forge_v4;
    let free = state.busy.is_none();
    let standing = steps::conflict_state(each);
    let by_agent = steps::checked_by_agent(read, &each.rule_id);
    let tone = match standing {
        ConflictState::Broken => theme::purple(),
        ConflictState::NotAConflict => theme::success(),
        _ if by_agent => theme::warning(),
        _ => theme::danger(),
    };
    let rule = each.rule_id.clone();
    let key = format!("conflict:{rule}");
    let selector = key.clone();
    let answer = read.ruptures.get(&rule);
    let row = div()
        .debug_selector(move || selector.clone())
        .relative()
        .divider(Side::Top)
        .px(px(15.0))
        .py(px(12.0))
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(placed(model, key.clone()))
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
        .child(rule_line(read, &rule, tone))
        .child(conflict_reason(read, each));
    let asking = state.asking == Some(Asking::NotAConflict(rule.clone()));
    if asking {
        let (creation, rule) = (read.view.id.clone(), rule.clone());
        return row.child(ask_line(
            model,
            "Why is it not a conflict? The reason stays with the rule, as evidence of a false \
             alarm.",
            "Confirm",
            false,
            cx,
            move |model, reason, cx| {
                model.do_in_forge(
                    Act::NotAConflict {
                        creation: creation.clone(),
                        assessment: version,
                        rule: rule.clone(),
                        reason,
                    },
                    cx,
                );
            },
        ));
    }
    let done = |glyph: Icon, ink: gpui::Rgba, words: String| {
        div()
            .pt(px(3.0))
            .flex()
            .items_center()
            .gap(px(7.0))
            .text_size(px(12.5))
            .text_color(theme::words(ink))
            .child(icon(glyph, px(12.0), ink))
            .child(div().flex_1().min_w_0().child(words))
    };
    match standing {
        ConflictState::Broken => {
            let request = answer.and_then(|answer| answer.request.as_ref());
            let words = request.map_or_else(
                || "Break approved".to_owned(),
                |request| {
                    format!(
                        "Break approved · {}",
                        super::rupture::request_words(request)
                    )
                },
            );
            let rule = rule.clone();
            row.child(done(Icon::Check, theme::purple(), words).child(button(
                format!("forge-see-break:{rule}"),
                None,
                "See it",
                ButtonVariant::Ghost,
                true,
                cx,
                move |model, _, cx| model.open_rupture(&rule, false, cx),
            )))
        }
        ConflictState::NotAConflict => {
            let reason = answer
                .and_then(|answer| answer.reason.clone())
                .unwrap_or_default();
            row.child(done(
                Icon::Check,
                theme::success(),
                format!("Not a conflict: “{reason}”"),
            ))
        }
        ConflictState::Analysing | ConflictState::Analysed => {
            let ready = standing == ConflictState::Analysed;
            let rule = rule.clone();
            let words = if ready {
                "The analysis is ready: the decision is yours."
            } else if each.state == "planning" {
                "Compass writes a plan that does not break the rule…"
            } else {
                "Sextant compares the two plans…"
            };
            row.child(
                div()
                    .pt(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .text_size(px(12.5))
                    .when(!ready, |line| {
                        line.child(crate::widgets::state_mark(
                            format!("forge-analysing:{rule}"),
                            crate::widgets::StateMark::Running,
                            px(13.0),
                        ))
                    })
                    .child(div().text_color(theme::text_muted()).child(words))
                    .child(button(
                        format!("forge-open-analysis:{rule}"),
                        None,
                        if ready {
                            "Open the analysis"
                        } else {
                            "Watch it"
                        },
                        if ready {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Ghost
                        },
                        true,
                        cx,
                        move |model, _, cx| model.open_rupture(&rule, false, cx),
                    )),
            )
        }
        ConflictState::Open => {
            // One analysis at a time: the agents that write it are the same.
            let another = steps::conflicts(read)
                .iter()
                .any(|other| steps::conflict_state(other) == ConflictState::Analysing);
            let holds = Standing::of(read).stopped || !read.waits_for_review;
            let ready = free && !another && !holds;
            let (adjust, on_purpose, now, no) =
                (rule.clone(), rule.clone(), rule.clone(), rule.clone());
            row.child(
                div()
                    .pt(px(6.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(button(
                        format!("forge-break:{rule}"),
                        None,
                        "Break on purpose",
                        if by_agent {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Primary
                        },
                        ready,
                        cx,
                        move |model, _, cx| model.open_rupture(&on_purpose, false, cx),
                    ))
                    .child(button(
                        format!("forge-adjust-feature:{rule}"),
                        None,
                        "Adjust the feature",
                        ButtonVariant::Secondary,
                        free,
                        cx,
                        move |model, _, cx| model.adjust_the_feature(&adjust, cx),
                    ))
                    .map(|line| {
                        if by_agent {
                            line.child(button(
                                format!("forge-not-conflict:{no}"),
                                None,
                                "Not a conflict",
                                ButtonVariant::Ghost,
                                ready,
                                cx,
                                move |model, window, cx| {
                                    model.ask_in_forge(
                                        Asking::NotAConflict(no.clone()),
                                        window,
                                        cx,
                                    );
                                },
                            ))
                            .child(info_tip(
                                format!("not-conflict:{rule}"),
                                "Only for a rule an agent checks: it may be wrong. The reason \
                                 stays as evidence of a false alarm.",
                            ))
                        } else {
                            line.child(button(
                                format!("forge-break-now:{now}"),
                                None,
                                "Break now",
                                ButtonVariant::Ghost,
                                ready,
                                cx,
                                move |model, _, cx| model.open_rupture(&now, true, cx),
                            ))
                            .child(info_tip(
                                format!("break-now:{rule}"),
                                "The fast path skips the alternative and the comparison. The \
                                 reach and the record stay, always as a temporary exception.",
                            ))
                            .child(
                                div()
                                    .debug_selector(|| "forge-a-fact".into())
                                    .pl(px(4.0))
                                    .text_size(px(12.0))
                                    .text_color(theme::text_subtle())
                                    .child("the app's check is a fact"),
                            )
                        }
                    }),
            )
        }
    }
}

// ------------------------------------------------------------------ the dependencies

pub(crate) fn dependencies(
    model: &AppModel,
    read: &CreationReading,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.forge_v4;
    let standing = Standing::of(read);
    if standing.step < steps::DEPENDENCIES {
        return not_yet(
            "Dependencies",
            "What this feature waits for, and what it unblocks. Sextant suggests them with the \
             assessment, and you answer once it is approved.",
            &standing,
            cx,
        );
    }
    let desk = &state.desk;
    let open = read.view.step == CreationStep::Dependencies;
    let extra = steps::accepted_links(read);
    let me = read.view.feature_id.clone();
    let mut cards: Vec<AnyElement> = Vec::new();
    let suggested: Vec<_> = read
        .view
        .assessment
        .as_ref()
        .map(|(_, found)| found.dependencies.clone())
        .unwrap_or_default();
    for link in &suggested {
        let Some(card) = desk.card(&link.feature_id) else {
            continue;
        };
        let waits = link.direction == DependencyDirectionV1::Waits;
        let text = if waits {
            format!("This feature waits for {}.", card.title)
        } else {
            format!("{} can wait for this feature.", card.title)
        };
        let (from, to) = if waits {
            (me.as_str(), link.feature_id.as_str())
        } else {
            (link.feature_id.as_str(), me.as_str())
        };
        let circle = desk.closes_a_circle(&extra, from, to);
        cards.push(dependency(
            model,
            read,
            &link.feature_id,
            link.direction,
            text,
            &link.rationale,
            Some(link.confidence),
            circle.then(|| {
                let title = super::journey::title(model);
                format!(
                    "It would close a circle: {title} waits for {0}, and {0} would wait for \
                     {title}.",
                    card.title
                )
            }),
            open,
            cx,
        ));
    }
    // What the developer added by hand stays with the suggestions.
    for (key, answer) in &read.dependency_cards {
        let Some((verb, id)) = key.split_once(':') else {
            continue;
        };
        let direction = if verb == "waits" {
            DependencyDirectionV1::Waits
        } else {
            DependencyDirectionV1::Frees
        };
        let known = suggested
            .iter()
            .any(|link| link.feature_id == id && link.direction == direction);
        let Some(card) = desk
            .card(id)
            .filter(|_| !known && answer.decision == CardDecision::Accept)
        else {
            continue;
        };
        cards.push(dependency(
            model,
            read,
            id,
            direction,
            format!("This feature waits for {}.", card.title),
            "Added by you.",
            None,
            None,
            open,
            cx,
        ));
    }
    let none = cards.is_empty();
    let mut body = div()
        .flex()
        .flex_col()
        .child(heading(
            "Dependencies",
            "The arrow points to what comes first. A circle is not accepted: neither of the two \
             could begin.",
        ))
        .child(small_map(model, read))
        .children(cards)
        .when(none, |body| {
            body.child(note(
                "Sextant found nothing this feature should wait for, or that should wait for it.",
            ))
        });
    if open {
        body = body.children(another(model, read, &extra, cx));
    }
    let _ = at;
    let creation = read.view.id.clone();
    let free = state.busy.is_none();
    if !open {
        return body.child(ending(
            vec![
                button(
                    "forge-to-wave",
                    Some(Icon::ChevronRight),
                    "Go to the Wave",
                    ButtonVariant::Primary,
                    true,
                    cx,
                    |model, _, cx| model.go_on_from(steps::DEPENDENCIES, cx),
                )
                .into_any_element(),
                button(
                    "forge-reopen-dependencies",
                    None,
                    "Change them",
                    ButtonVariant::Ghost,
                    free && !standing.stopped,
                    cx,
                    move |model, _, cx| {
                        model.do_in_forge(
                            Act::Change {
                                creation: creation.clone(),
                                step: CreationStep::Dependencies,
                                note: "Look at the dependencies again.".into(),
                                settles: None,
                            },
                            cx,
                        );
                    },
                )
                .into_any_element(),
            ],
            None,
        ));
    }
    body.child(ending(
        vec![
            button(
                "forge-suggest-wave",
                Some(Icon::ChevronRight),
                "Continue to the Wave",
                ButtonVariant::Primary,
                free,
                cx,
                move |model, _, cx| {
                    model.do_in_forge(
                        Act::SuggestWave {
                            creation: creation.clone(),
                        },
                        cx,
                    );
                },
            )
            .into_any_element(),
        ],
        None,
    ))
}

#[allow(clippy::too_many_arguments)]
fn dependency(
    model: &AppModel,
    read: &CreationReading,
    feature: &str,
    direction: DependencyDirectionV1,
    text: String,
    why: &str,
    confidence: Option<u8>,
    circle: Option<String>,
    open: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.forge_v4;
    let waits = direction == DependencyDirectionV1::Waits;
    let verb = if waits { "waits" } else { "frees" };
    let id = format!("{verb}:{feature}");
    let answer = read.dependency_cards.get(&id).map(|card| card.decision);
    let tone = if circle.is_some() && answer.is_none() {
        theme::danger()
    } else {
        match answer {
            Some(CardDecision::Accept) => theme::success(),
            Some(_) => theme::border_strong(),
            None => theme::purple(),
        }
    };
    let free = state.busy.is_none();
    let creation = read.view.id.clone();
    let key = format!("dep:{id}");
    let act = |accept: bool| Act::Dependency {
        creation: creation.clone(),
        feature: feature.to_owned(),
        direction,
        accept,
    };
    let (yes, no, back) = (
        act(true),
        act(false),
        act(answer != Some(CardDecision::Accept)),
    );
    let title = state
        .desk
        .card(feature)
        .map(|card| card.title.clone())
        .unwrap_or_default();
    let words = if waits {
        format!("waits for {title}")
    } else {
        format!("unblocks {title}")
    };
    let from = key.clone();
    div()
        .pb(px(8.0))
        .child(
            surface()
                .debug_selector({
                    let key = key.clone();
                    move || key.clone()
                })
                .relative()
                .px(px(15.0))
                .py(px(10.0))
                .gap(px(4.0))
                .child(placed(model, key))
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
                                .child(text),
                        )
                        .children(confidence.map(|confidence| {
                            mono(match confidence {
                                1 | 2 => "low confidence",
                                3 => "medium confidence",
                                _ => "high confidence",
                            })
                        })),
                )
                .when(!why.trim().is_empty(), |card| {
                    card.child(note(why.to_owned()))
                })
                .children(circle.clone().filter(|_| answer.is_none()).map(|words| {
                    div()
                        .flex()
                        .items_start()
                        .gap(px(7.0))
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .text_color(theme::danger())
                        .child(div().pt(px(3.0)).child(icon(
                            Icon::TriangleAlert,
                            px(12.0),
                            theme::danger(),
                        )))
                        .child(div().min_w_0().child(words))
                }))
                .child(match answer {
                    Some(decision) => {
                        let accepted = decision == CardDecision::Accept;
                        let ink = if accepted {
                            theme::success()
                        } else {
                            theme::text_muted()
                        };
                        div()
                            .pt(px(2.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(12.0))
                            .text_color(theme::words(ink))
                            .child(icon(
                                if accepted { Icon::Check } else { Icon::X },
                                px(12.0),
                                ink,
                            ))
                            .child(if accepted { "Accepted" } else { "Refused" })
                            .child(div().flex_1())
                            .when(open, |line| {
                                line.child(
                                    button(
                                        format!("forge-dep-back:{id}"),
                                        None,
                                        if accepted {
                                            "Refuse instead"
                                        } else {
                                            "Accept instead"
                                        },
                                        ButtonVariant::Ghost,
                                        free && (accepted || circle.is_none()),
                                        cx,
                                        move |model, _, cx| model.do_in_forge(back.clone(), cx),
                                    )
                                    .h(px(22.0)),
                                )
                            })
                    }
                    None => div()
                        .pt(px(5.0))
                        .flex()
                        .gap(px(6.0))
                        .child(button(
                            format!("forge-dep-yes:{id}"),
                            Some(Icon::Check),
                            "Accept",
                            ButtonVariant::Secondary,
                            open && free && circle.is_none(),
                            cx,
                            move |model, _, cx| {
                                model.do_in_forge(yes.clone(), cx);
                                model.fly_to_sheet(words.clone(), &from, "dependencies", cx);
                            },
                        ))
                        .child(button(
                            format!("forge-dep-no:{id}"),
                            None,
                            "Refuse",
                            ButtonVariant::Ghost,
                            open && free,
                            cx,
                            move |model, _, cx| model.do_in_forge(no.clone(), cx),
                        )),
                }),
        )
        .into_any_element()
}

/// "Another prerequisite": the features this one could still wait for.
fn another(
    model: &AppModel,
    read: &CreationReading,
    extra: &[(String, String)],
    cx: &mut Context<AppModel>,
) -> Option<Div> {
    let state = &model.forge_v4;
    let me = &read.view.feature_id;
    let others: Vec<_> = state
        .desk
        .cards
        .iter()
        .filter(|card| {
            card.id != *me
                && !matches!(card.state, CardState::Completed | CardState::Creating)
                && read
                    .dependency_cards
                    .get(&format!("waits:{}", card.id))
                    .is_none_or(|answer| answer.decision != CardDecision::Accept)
                && !state.desk.closes_a_circle(extra, me, &card.id)
        })
        .collect();
    if others.is_empty() {
        return None;
    }
    let adding = state.journey.adding;
    let more = others.len().saturating_sub(10);
    Some(
        div()
            .pt(px(8.0))
            .child(div().flex().child(button(
                "forge-another-prerequisite",
                Some(if adding {
                    Icon::ChevronDown
                } else {
                    Icon::Plus
                }),
                "Another prerequisite",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| {
                    let adding = &mut model.forge_v4.journey.adding;
                    *adding = !*adding;
                    cx.notify();
                },
            )))
            .when(adding, |body| {
                body.child(
                    div().pt(px(6.0)).child(
                        surface()
                            .children(others.iter().take(10).enumerate().map(|(index, card)| {
                                let selector = format!("forge-prerequisite:{}", card.id);
                                let act = Act::Dependency {
                                    creation: read.view.id.clone(),
                                    feature: card.id.clone(),
                                    direction: DependencyDirectionV1::Waits,
                                    accept: true,
                                };
                                div()
                                    .id(SharedString::from(selector.clone()))
                                    .debug_selector(move || selector.clone())
                                    .tab_index(0)
                                    .h(px(34.0))
                                    .px(px(15.0))
                                    .when(index > 0, |row| row.divider(Side::Top))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .text_size(px(13.0))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(theme::hover_bg()))
                                    .focus_visible(|style| style.bg(theme::hover_bg()))
                                    .on_click(cx.listener(move |model, _, _, cx| {
                                        model.forge_v4.journey.adding = false;
                                        model.do_in_forge(act.clone(), cx);
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(card.title.clone()),
                                    )
                                    .child(mono(card.column.words()))
                            }))
                            .when(more > 0, |list| {
                                list.child(
                                    div()
                                        .px(px(15.0))
                                        .py(px(8.0))
                                        .divider(Side::Top)
                                        .text_size(px(12.0))
                                        .text_color(theme::text_subtle())
                                        .child(format!(
                                            "and {} on the board",
                                            count(more, "more", "more")
                                        )),
                                )
                            }),
                    ),
                )
            }),
    )
}

/// The feature between what it waits for and what it unblocks.
fn small_map(model: &AppModel, read: &CreationReading) -> Div {
    let desk = &model.forge_v4.desk;
    let me = &read.view.feature_id;
    let links = steps::accepted_links(read);
    let title = |id: &str| desk.card(id).map(|card| card.title.clone());
    let before: Vec<String> = links
        .iter()
        .filter(|(from, _)| from == me)
        .filter_map(|(_, to)| title(to))
        .collect();
    let after: Vec<String> = links
        .iter()
        .filter(|(_, to)| to == me)
        .filter_map(|(from, _)| title(from))
        .collect();
    let name = super::journey::title(model);
    let rows = before.len().max(after.len()).clamp(1, 5);
    let height = 34.0 + rows as f32 * 44.0;
    div().pb(px(14.0)).child(
        surface().h(px(height)).child(
            canvas(
                |_, _, _| {},
                move |area, _, window, cx| {
                    let wide = f32::from(area.size.width);
                    let middle = height * 0.5;
                    let node = (wide * 0.27).clamp(120.0, 200.0);
                    let centre = Rect {
                        x: (wide - node) * 0.5,
                        y: middle - 17.0,
                        w: node,
                        h: 34.0,
                    };
                    let mut pen = Pen::new(window, cx, area);
                    let spots = |count: usize, x: f32| {
                        (0..count.min(5)).map(move |row| Rect {
                            x,
                            y: middle + (row as f32 - (count.min(5) as f32 - 1.0) * 0.5) * 44.0
                                - 17.0,
                            w: node,
                            h: 34.0,
                        })
                    };
                    let left: Vec<Rect> = spots(before.len(), 16.0).collect();
                    let right: Vec<Rect> = spots(after.len(), wide - 16.0 - node).collect();
                    let ink = theme::text_subtle();
                    let mut arrow = |from: Rect, to: Rect| {
                        let (y1, y2) = (from.y + 17.0, to.y + 17.0);
                        let (x1, x2) = (from.x, to.x + to.w + 6.0);
                        let bend = ((x1 - x2) * 0.5).max(14.0);
                        pen.curve(
                            [[x1, y1], [x1 - bend, y1], [x2 + bend, y2], [x2, y2]],
                            1.5,
                            ink,
                            None,
                        );
                        pen.head([x2 - 5.0, y2], [-1.0, 0.0], 7.0, ink);
                    };
                    for spot in &left {
                        arrow(centre, *spot);
                    }
                    for spot in &right {
                        arrow(*spot, centre);
                    }
                    pen.strokes();
                    let mut draw = |spot: Rect, words: &str, here: bool| {
                        pen.fill_round(
                            spot,
                            9.0,
                            if here {
                                theme::accent_soft()
                            } else {
                                theme::surface_raised()
                            },
                        );
                        pen.outline(
                            spot,
                            9.0,
                            1.0,
                            if here {
                                theme::accent()
                            } else {
                                theme::border_strong()
                            },
                        );
                        pen.write(
                            words,
                            [spot.x + spot.w * 0.5, spot.y + 21.5],
                            Ink::new(12.5, theme::text()),
                            Align::Centre,
                            Some(spot.w - 20.0),
                        );
                    };
                    draw(centre, &name, true);
                    for (spot, words) in left.iter().zip(&before) {
                        draw(*spot, words, false);
                    }
                    for (spot, words) in right.iter().zip(&after) {
                        draw(*spot, words, false);
                    }
                    if before.is_empty() {
                        pen.write(
                            "waits for nothing",
                            [16.0, middle + 4.0],
                            Ink::new(12.0, theme::text_subtle()),
                            Align::Left,
                            None,
                        );
                    }
                    if after.is_empty() {
                        pen.write(
                            "unblocks nothing",
                            [wide - 16.0, middle + 4.0],
                            Ink::new(12.0, theme::text_subtle()),
                            Align::Right,
                            None,
                        );
                    }
                },
            )
            .size_full(),
        ),
    )
}

// ------------------------------------------------------------------ the wave

fn wave_from(text: Option<&str>) -> Option<Wave> {
    match text? {
        "current" => Some(Wave::Current),
        "next" => Some(Wave::Next),
        "horizon" => Some(Wave::Horizon),
        _ => None,
    }
}

/// The wave on screen: what the developer picked, what was chosen before or the suggestion.
pub(crate) fn picked_wave(model: &AppModel, read: &CreationReading) -> Option<Wave> {
    model
        .forge_v4
        .journey
        .wave
        .or_else(|| wave_from(read.view.wave.as_deref()))
        .or_else(|| wave_from(read.view.wave_suggested.as_deref()))
}

/// Unfinished features this one waits for, with where each one is.
fn first_ones(model: &AppModel, read: &CreationReading) -> Vec<(String, Column)> {
    let desk = &model.forge_v4.desk;
    let me = &read.view.feature_id;
    steps::accepted_links(read)
        .iter()
        .chain(&desk.links)
        .filter(|(from, _)| from == me)
        .filter_map(|(_, to)| desk.card(to))
        .filter(|card| card.state != CardState::Completed)
        .map(|card| (card.title.clone(), card.column))
        .collect()
}

pub(crate) fn wave(model: &AppModel, read: &CreationReading, cx: &mut Context<AppModel>) -> Div {
    let state = &model.forge_v4;
    let standing = Standing::of(read);
    if standing.step < steps::WAVE {
        return not_yet(
            "Wave",
            "When the feature goes in. The suggestion comes after the dependencies: it looks at \
             what Now holds and at what this feature waits for.",
            &standing,
            cx,
        );
    }
    let desk = &state.desk;
    let picked = picked_wave(model, read);
    let suggestion = wave_from(read.view.wave_suggested.as_deref());
    let first = first_ones(model, read);
    let mut why = Vec::new();
    if desk.in_now() >= desk.limit {
        why.push(format!("Now is full ({} of {})", desk.in_now(), desk.limit));
    }
    for (title, column) in &first {
        why.push(format!(
            "{title}, which comes first, is in {}",
            column.words()
        ));
    }
    let lead = if why.is_empty() {
        "When the feature goes in. Nothing holds it: Now has room.".to_owned()
    } else {
        format!("When the feature goes in. {}.", why.join(", and "))
    };
    let columns = Column::WAVES
        .into_iter()
        .enumerate()
        .map(|(index, column)| {
            let this = column.wave();
            let on = picked.is_some() && picked == this;
            let cards: Vec<_> = desk.column(column).collect();
            let more = cards.len().saturating_sub(4);
            let selector = format!("forge-wave:{}", column.id());
            let key = selector.clone();
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .relative()
                .tab_index(0)
                .flex_1()
                .min_w_0()
                .min_h(px(150.0))
                .px(px(14.0))
                .py(px(12.0))
                .when(index > 0, |column| column.divider(Side::Left))
                .when(on, |column| column.bg(theme::accent_soft()))
                .cursor_pointer()
                .hover(|style| style.bg(theme::hover_bg()))
                .focus_visible(|style| style.bg(theme::hover_bg()))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.forge_v4.journey.wave = this;
                    cx.notify();
                }))
                .child(placed(model, key))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(theme::strong())
                                .child(column.words()),
                        )
                        .child(mono(if column == Column::Now {
                            format!("{} of {}", cards.len(), desk.limit)
                        } else {
                            cards.len().to_string()
                        }))
                        .child(div().flex_1())
                        .when(suggestion == this, |head| head.child(suggested())),
                )
                .child(
                    div()
                        .pt(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .text_size(px(12.5))
                        .text_color(theme::text_muted())
                        .children(
                            cards
                                .iter()
                                .take(4)
                                .map(|card| div().truncate().child(card.title.clone())),
                        )
                        .when(more > 0, |list| {
                            list.child(
                                div()
                                    .text_color(theme::text_subtle())
                                    .child(format!("and {more} more")),
                            )
                        })
                        .when(cards.is_empty(), |list| {
                            list.child(div().text_color(theme::text_subtle()).child("empty"))
                        }),
                )
        });
    let mut warnings: Vec<String> = Vec::new();
    if picked == Some(Wave::Current) {
        if desk.in_now() >= desk.limit {
            warnings.push(format!(
                "Now is full ({} of {}). The feature goes in, and starts when another one leaves.",
                desk.in_now(),
                desk.limit
            ));
        }
        if let Some((title, _)) = first.first() {
            warnings.push(format!(
                "It waits for {title}: in Now it would be blocked until that delivery."
            ));
        }
    }
    let creation = read.view.id.clone();
    let words = picked.map(|wave| Column::of(Some(wave)));
    div()
        .flex()
        .flex_col()
        .child(heading("Wave", lead))
        .child(surface().flex_row().children(columns))
        .children(warnings.into_iter().map(|words| {
            div()
                .pt(px(10.0))
                .child(check_line(Icon::TriangleAlert, theme::warning(), words))
        }))
        .when(!standing.stopped, |body| {
            body.child(ending(
                vec![
                    button(
                        "forge-to-ready",
                        Some(Icon::ChevronRight),
                        "Continue to Ready",
                        ButtonVariant::Primary,
                        picked.is_some() && state.busy.is_none(),
                        cx,
                        move |model, _, cx| {
                            let Some((wave, column)) = picked.zip(words) else {
                                return;
                            };
                            model.fly_to_sheet(
                                column.words(),
                                &format!("forge-wave:{}", column.id()),
                                "wave",
                                cx,
                            );
                            model.do_in_forge(
                                Act::ChooseWave {
                                    creation: creation.clone(),
                                    wave,
                                },
                                cx,
                            );
                        },
                    )
                    .into_any_element(),
                ],
                None,
            ))
        })
}

// ------------------------------------------------------------------ ready

/// Whether the feature could start right now, and why not (`QF8`).
fn can_start(model: &AppModel, read: &CreationReading) -> Result<(), String> {
    let desk = &model.forge_v4.desk;
    if wave_from(read.view.wave.as_deref()) != Some(Wave::Current) {
        let to = Column::of(wave_from(read.view.wave.as_deref()));
        return Err(format!(
            "Implementing now needs the feature in Now; it goes to {}.",
            to.words()
        ));
    }
    if let Some((title, _)) = first_ones(model, read).first() {
        return Err(format!("It waits for {title}."));
    }
    if desk.in_now() >= desk.limit {
        return Err(format!(
            "Now is full ({} of {}).",
            desk.in_now(),
            desk.limit
        ));
    }
    if separate_migration(read) {
        return Err("The migration of the break is a feature of its own, and comes first.".into());
    }
    Ok(())
}

fn separate_migration(read: &CreationReading) -> bool {
    read.ruptures.values().any(|answer| {
        answer
            .request
            .as_ref()
            .is_some_and(|request| request.link_larger_migration)
    })
}

pub(crate) fn ready(model: &AppModel, read: &CreationReading, cx: &mut Context<AppModel>) -> Div {
    let missing = steps::missing(read);
    let brief = read.view.brief.as_ref().map(|(_, brief)| brief);
    let plan = read.view.plan.as_ref().map(|(_, plan)| plan);
    let links = steps::accepted_links(read);
    let me = &read.view.feature_id;
    let desk = &model.forge_v4.desk;
    let titles = |waits: bool| -> Vec<String> {
        links
            .iter()
            .filter(|(from, to)| if waits { from == me } else { to == me })
            .filter_map(|(from, to)| desk.card(if waits { to } else { from }))
            .map(|card| card.title.clone())
            .collect()
    };
    let (waits, frees) = (titles(true), titles(false));
    let standing = Standing::of(read);
    let dependencies = standing.done[steps::DEPENDENCIES].then(|| {
        let first = if waits.is_empty() {
            "Waits for nothing".to_owned()
        } else {
            format!("Waits for {}", waits.join(", "))
        };
        if frees.is_empty() {
            first
        } else {
            format!("{first}; unblocks {}", frees.join(", "))
        }
    });
    let filled = |text: Option<&String>| text.filter(|text| !text.trim().is_empty()).cloned();
    let scope = brief.and_then(|brief| {
        let inside = filled(Some(&brief.scope))?;
        Some(match filled(Some(&brief.exclusions)) {
            Some(out) => format!("{inside} Out: {out}"),
            None => inside,
        })
    });
    let approved = read
        .view
        .approved_versions
        .and(read.view.assessment.as_ref())
        .map(|(_, found)| format!("ICE {} · approved", ice_words(ice(found))));
    let architecture = steps::architecture(read).map(|found| architecture_words(read, found));
    let wave = wave_from(read.view.wave.as_deref()).map(|wave| Column::of(Some(wave)));
    let mut rows: Vec<(&'static str, Option<String>, usize)> = vec![
        ("Objective", filled(brief.map(|b| &b.objective)), 0),
        ("For whom", filled(brief.map(|b| &b.audience)), 0),
        ("Behavior", filled(brief.map(|b| &b.behavior)), 0),
        ("Scope", scope, 0),
        (
            "Plan",
            plan.map(|plan| {
                format!(
                    "{} and {}",
                    count(plan.criteria.len(), "criterion", "criteria"),
                    count(plan.tasks.len(), "task", "tasks")
                )
            }),
            1,
        ),
        ("Assessment", approved, 2),
    ];
    if let Some(words) = architecture {
        rows.push(("Architecture", words, 2));
    }
    rows.push(("Dependencies", dependencies, 3));
    rows.push(("Wave", wave.map(|column| column.words().to_owned()), 4));
    let body = div()
        .flex()
        .flex_col()
        .child(heading(
            "Ready",
            "Look at it once more before it is created. “Change” goes to the step, and you come \
             back here.",
        ))
        .child(
            // The page is the sheet now: what is created flies from here to its wave.
            surface().relative().child(placed(model, "sheet")).children(
                rows.into_iter()
                    .enumerate()
                    .map(|(index, (name, words, step))| review_row(index, name, words, step, cx)),
            ),
        );
    if standing.stopped {
        return body;
    }
    let start = can_start(model, read);
    let ok = missing.is_empty() && model.forge_v4.busy.is_none();
    let why = if !missing.is_empty() {
        format!("Still missing: {}.", missing.join(", "))
    } else {
        match &start {
            Ok(()) => "In Now, and nothing blocks it: it can start right away.".into(),
            Err(why) => why.clone(),
        }
    };
    let now = ok && start.is_ok();
    let finish = |implement: bool, another: bool| Act::Finish {
        creation: read.view.id.clone(),
        implement,
        another,
    };
    let (go, leave, again) = (
        finish(true, false),
        finish(false, false),
        finish(false, true),
    );
    let main = |primary: bool| {
        if primary {
            ButtonVariant::Primary
        } else {
            ButtonVariant::Secondary
        }
    };
    let patterns = steps::architecture(read).is_some_and(|found| !steps::has_rules(found));
    body.child(ending(
        vec![
            button(
                "forge-finish-implement",
                Some(Icon::Play),
                "Implement now",
                main(now || start.is_ok()),
                now,
                cx,
                move |model, _, cx| model.do_in_forge(go.clone(), cx),
            )
            .into_any_element(),
            button(
                "forge-finish-wave",
                Some(Icon::Waves),
                match wave {
                    Some(column) => format!("Leave in {}", column.words()),
                    None => "Leave in the wave".into(),
                },
                main(start.is_err()),
                ok,
                cx,
                move |model, _, cx| model.do_in_forge(leave.clone(), cx),
            )
            .into_any_element(),
            button(
                "forge-finish-another",
                None,
                "Create it and start another",
                ButtonVariant::Ghost,
                ok,
                cx,
                move |model, _, cx| model.do_in_forge(again.clone(), cx),
            )
            .into_any_element(),
        ],
        Some(why),
    ))
    .children(writes(read))
    .when(patterns, |body| {
        body.child(
            div()
                .pt(px(12.0))
                .debug_selector(|| "forge-patterns".into())
                .child(check_line(
                    Icon::Info,
                    theme::text_subtle(),
                    "This project has no accepted rules. After it is created, the Home asks \
                     whether to keep the patterns it followed as rules."
                        .into(),
                )),
        )
    })
}

fn architecture_words(
    read: &CreationReading,
    found: &ikore_contracts::forge::ArchitectureViewV1,
) -> Option<String> {
    if steps::open_conflicts(read) > 0 {
        return None;
    }
    let breaks: Vec<String> = steps::conflicts(read)
        .iter()
        .filter_map(|each| {
            let request = steps::approved_break(read, &each.rule_id)?;
            Some(format!(
                "Breaks {} as {}",
                each.rule_id,
                super::rupture::request_words(request)
            ))
        })
        .collect();
    if !breaks.is_empty() {
        return Some(breaks.join("; "));
    }
    Some(if steps::has_rules(found) {
        format!(
            "{} against the {}",
            capital(&steps::fit_words(read)),
            count(found.context.rules.len(), "accepted rule", "accepted rules")
        )
    } else {
        "Not checked: the project has no accepted rules".into()
    })
}

/// What Ready writes in Sky with the creation, when a break was approved (`N286`).
fn writes(read: &CreationReading) -> Option<Div> {
    let breaks = steps::conflicts(read)
        .iter()
        .filter_map(|each| steps::approved_break(read, &each.rule_id))
        .collect::<Vec<_>>();
    let first = breaks.first()?;
    let words = match &first.decision {
        ikore_contracts::forge::RuptureDecisionV1::ChangeRule { .. } => format!(
            "Creating it also rewrites {} in Sky. Features planned with the old rule get “Review \
             the plan?” on the Home.",
            first.rule_id
        ),
        _ => format!(
            "Creating it also writes the exception to {} in Sky, and the Integrator only checks \
             what goes past it.{}",
            first.rule_id,
            if first.break_now {
                " After the delivery, the Home offers the full analysis."
            } else {
                ""
            }
        ),
    };
    Some(
        div()
            .pt(px(12.0))
            .child(check_line(Icon::BookOpen, theme::purple(), words)),
    )
}

fn review_row(
    index: usize,
    name: &'static str,
    words: Option<String>,
    step: usize,
    cx: &mut Context<AppModel>,
) -> Div {
    let missing = words.is_none();
    let selector = format!("forge-change:{name}");
    div()
        .px(px(15.0))
        .py(px(9.0))
        .when(index > 0, |row| row.divider(Side::Top))
        .flex()
        .items_start()
        .gap(px(12.0))
        .text_size(px(13.0))
        .line_height(px(19.0))
        .child(
            div()
                .w(px(104.0))
                .flex_shrink_0()
                .text_color(theme::text_muted())
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(missing, |cell| {
                    cell.text_color(theme::words(theme::amber()))
                })
                .child(words.unwrap_or_else(|| "missing".into())),
        )
        .child(
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .flex_shrink_0()
                .text_size(px(12.5))
                .text_color(theme::accent())
                .cursor_pointer()
                .hover(|style| style.text_color(theme::accent_hover()))
                .focus_visible(|style| style.text_color(theme::accent_hover()))
                .tooltip(text_tooltip(format!("Go to {}", steps::NAMES[step])))
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.go_to_step(step, cx);
                    model.forge_v4.journey.from_ready = true;
                }))
                .child("Change"),
        )
}

impl AppModel {
    /// "Adjust the feature": the plan, with the task of the conflict lit (`R136`).
    pub(crate) fn adjust_the_feature(&mut self, rule: &str, cx: &mut Context<Self>) {
        let task = self.forge_v4.current().and_then(|read| {
            let fits = &steps::architecture(read)?.fits;
            fits.iter()
                .find(|fit| {
                    fit.broken_rules.iter().any(|known| known == rule)
                        || fit.to_check.iter().any(|known| known == rule)
                })
                .map(|fit| fit.task_id.clone())
        });
        self.go_to_step(steps::PLAN, cx);
        if let Some(task) = task {
            let key = format!("sug:{task}");
            self.forge_v4.places.borrow_mut().remove(&key);
            self.forge_v4.light(key.clone(), glide::BLINKS);
            self.forge_v4.reveal = Some((key, 12));
        }
        cx.notify();
    }
}

/// The group of the conflicts, for whoever wants to come back to it.
pub(crate) const CONFLICTS: &str = "conflicts";
