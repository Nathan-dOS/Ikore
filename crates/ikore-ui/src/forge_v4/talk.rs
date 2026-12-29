//! The conversation with Amber (`R70`, `N248`): one question at a time, the recommended answer
//! first and a field for any other. What it assumed instead of asking is confirmed or flagged here
//! (`N257`).

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use ikore_core::persistence_service::{CreationReading, CreationStep};

use super::acts::Act;
use super::journey::{ask_line, change_step, ending, group, heading, working};
use super::steps::{self, AMBER, Standing};
use super::view::{button, chip, note, placed, surface, tag};
use super::{Asking, section_key};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{ButtonVariant, icon};

pub(crate) fn talk(
    model: &AppModel,
    read: Option<&CreationReading>,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.forge_v4;
    let body = heading(
        "Conversation",
        "Say what you want to build. Amber asks one thing at a time, and the sheet fills with the \
         answers.",
    );
    let Some(read) = read else {
        let can = state.read.can_create || state.demo;
        return div()
            .flex()
            .flex_col()
            .child(body)
            .children((!can && state.loaded).then(|| no_agent(cx)))
            .child(said_by_amber(
                "What do you want to build? A few words are enough; I ask for what is missing.",
            ))
            .children(
                state
                    .journey
                    .sent
                    .clone()
                    .map(|sent| said_by_you(model, "talk:sent", sent)),
            )
            .children(
                state
                    .journey
                    .sent
                    .is_some()
                    .then(|| thinking("Preparing the project for the agents…")),
            )
            .when(state.journey.sent.is_none(), |talk| {
                talk.child(composer(model, can, cx))
            });
    };
    let standing = Standing::of(read);
    let mut lines: Vec<AnyElement> = vec![
        said_by_amber(
            "What do you want to build? A few words are enough; I ask for what is missing.",
        )
        .into_any_element(),
        said_by_you(model, "talk:seed", read.seed.clone()).into_any_element(),
    ];
    let waiting = read.question.as_ref();
    for (index, turn) in read.talk.iter().enumerate() {
        lines.push(said_by_amber(&turn.prompt).into_any_element());
        if let Some(answer) = &turn.answer {
            let words = if turn.skipped {
                "You decide.".to_owned()
            } else {
                answer.clone()
            };
            lines.push(said_by_you(model, &format!("talk:{index}"), words).into_any_element());
        }
    }
    if let Some(sent) = &state.journey.sent {
        lines.push(said_by_you(model, "talk:sent", sent.clone()).into_any_element());
    }
    let talking = read.view.step == CreationStep::Conversation && !standing.stopped;
    let brief = read.view.brief.as_ref();
    let mut talk = div().flex().flex_col().child(body).children(lines);
    if let Some(question) = waiting.filter(|_| state.journey.sent.is_none()) {
        talk = talk
            .child(options(read, cx))
            .children((question.total > 1).then(|| {
                div()
                    .pt(px(8.0))
                    .pl(px(18.0))
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child(format!(
                        "Question {} of {}",
                        question.position + 1,
                        question.total
                    ))
            }))
            .child(composer(model, true, cx));
    } else if talking && standing.halt.is_none() {
        talk = talk.child(div().pt(px(12.0)).child(working(
            model,
            read,
            &[AMBER],
            &["reads the project and thinks about what is missing"],
        )));
    }
    if let Some((_, brief)) = brief.filter(|_| !talking) {
        talk = talk
            .child(said_by_amber(
                "I have enough for the plan. What I took for granted is below: say if any of it \
                 is wrong.",
            ))
            .children((!brief.assumptions.is_empty()).then(|| assumptions(model, read, cx)))
            .children(change_step(
                model,
                read,
                steps::CONVERSATION,
                "What should be different? Amber reads it, and the plan is made again.",
                cx,
            ));
        if state.asking.is_none() {
            talk = talk.child(ending(
                vec![
                    button(
                        "forge-to-plan",
                        Some(Icon::ChevronRight),
                        "Go to the Plan",
                        ButtonVariant::Primary,
                        true,
                        cx,
                        |model, _, cx| model.go_on_from(steps::CONVERSATION, cx),
                    )
                    .into_any_element(),
                    button(
                        "forge-change-talk",
                        None,
                        "Change something",
                        ButtonVariant::Ghost,
                        state.busy.is_none() && can_change(read),
                        cx,
                        |model, window, cx| {
                            model.ask_in_forge(Asking::Change(steps::CONVERSATION), window, cx);
                        },
                    )
                    .into_any_element(),
                ],
                None,
            ));
        }
    }
    talk
}

/// A step can be made again while nothing works on the creation and it is still open. A correction
/// keeps the words that were approved.
pub(crate) fn can_change(read: &CreationReading) -> bool {
    let standing = Standing::of(read);
    standing.working.is_none()
        && !standing.stopped
        && read.correction.is_none()
        && !matches!(read.view.step, CreationStep::Done | CreationStep::Archived)
}

fn no_agent(cx: &mut Context<AppModel>) -> Div {
    div().pb(px(16.0)).child(
        surface()
            .debug_selector(|| "forge-no-agent".into())
            .px(px(16.0))
            .py(px(12.0))
            .gap(px(8.0))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(theme::strong())
                    .child("Choose who creates features here"),
            )
            .child(note(
                "The four agents of the journey use the CLI and the model of the Integrator of \
                 this project, and none is set yet.",
            ))
            .child(div().flex().child(button(
                "forge-set-agent",
                Some(Icon::Settings),
                "Open settings",
                ButtonVariant::Secondary,
                true,
                cx,
                |model, _, cx| {
                    model.open_settings(Some(crate::settings::SettingsPage::Runtime), cx);
                },
            ))),
    )
}

/// The mark of an agent, in the colour of its role.
pub(crate) fn agent_dot(id: &str) -> Div {
    let ink = match id {
        steps::AMBER => theme::amber(),
        steps::COMPASS => theme::running(),
        steps::PRUMO => theme::success(),
        _ => theme::purple(),
    };
    div().flex_shrink_0().size(px(8.0)).rounded(px(2.5)).bg(ink)
}

fn said_by_amber(words: &str) -> Div {
    div()
        .pt(px(14.0))
        .flex()
        .items_start()
        .gap(px(10.0))
        .child(div().pt(px(6.0)).child(agent_dot(AMBER)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(14.0))
                .line_height(px(21.0))
                .child(words.to_owned()),
        )
}

fn said_by_you(model: &AppModel, key: &str, words: String) -> Div {
    div().pt(px(12.0)).flex().justify_end().child(
        div()
            .relative()
            .max_w(px(520.0))
            .px(px(13.0))
            .py(px(8.0))
            .rounded(px(12.0))
            .card_corners()
            .bg(theme::accent_soft())
            .text_size(px(13.5))
            .line_height(px(20.0))
            .child(placed(model, key.to_owned()))
            .child(words),
    )
}

fn thinking(words: &'static str) -> Div {
    div()
        .pt(px(14.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(px(13.0))
        .text_color(theme::text_muted())
        .child(crate::widgets::state_mark(
            "forge-thinking",
            crate::widgets::StateMark::Running,
            px(14.0),
        ))
        .child(words)
}

fn options(read: &CreationReading, cx: &mut Context<AppModel>) -> Div {
    let Some(question) = &read.question else {
        return div();
    };
    div()
        .pt(px(10.0))
        .pl(px(18.0))
        .flex()
        .flex_wrap()
        .gap(px(7.0))
        .children(
            question
                .question
                .options
                .iter()
                .enumerate()
                .map(|(index, option)| {
                    let words = option.label.clone();
                    let selector = format!("forge-option:{index}");
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .tab_index(0)
                        .min_h(px(30.0))
                        .px(px(12.0))
                        .py(px(5.0))
                        .rounded(px(9.0))
                        .row_corners()
                        .border_1()
                        .border_color(if option.recommended {
                            theme::mix(theme::accent(), theme::border_strong(), 0.55)
                        } else {
                            theme::border_strong()
                        })
                        .bg(theme::surface())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(13.0))
                        .cursor_pointer()
                        .hover(|style| style.border_color(theme::accent()))
                        .focus_visible(|style| style.border_color(theme::accent()))
                        .control_space(12.0, 5.0, theme::accent())
                        .on_click(cx.listener(move |model, _, _, cx| {
                            model.answer_amber(Some(words.clone()), cx);
                        }))
                        .child(option.label.clone())
                        .when(option.recommended, |chip| {
                            chip.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme::accent())
                                    .child("recommended"),
                            )
                        })
                }),
        )
}

fn composer(model: &AppModel, enabled: bool, cx: &mut Context<AppModel>) -> Div {
    let state = &model.forge_v4;
    let first = state.journey.creation.is_none();
    let ready = enabled
        && state.busy.is_none()
        && state
            .composer
            .as_ref()
            .is_some_and(|input| !input.read(cx).value().trim().is_empty());
    div()
        .pt(px(18.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .children(state.composer.clone())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(button(
                    "forge-send",
                    Some(Icon::Send),
                    "Send",
                    ButtonVariant::Primary,
                    ready,
                    cx,
                    |model, _, cx| model.send_to_amber(cx),
                ))
                .when(!first, |line| {
                    line.child(button(
                        "forge-skip",
                        None,
                        "You decide",
                        ButtonVariant::Ghost,
                        state.busy.is_none(),
                        cx,
                        |model, _, cx| model.answer_amber(None, cx),
                    ))
                })
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(if state.journey.note.is_some() && first {
                            "from your note"
                        } else if first {
                            "in your language; what is written down is in English"
                        } else {
                            ""
                        }),
                ),
        )
}

fn assumptions(model: &AppModel, read: &CreationReading, cx: &mut Context<AppModel>) -> Div {
    let state = &model.forge_v4;
    let Some((_, brief)) = &read.view.brief else {
        return div();
    };
    let confirmed = state.confirmed.get(&read.view.id);
    let open = Standing::of(read).step <= steps::ASSESSMENT;
    let rows = brief.assumptions.iter().enumerate().map(|(index, each)| {
        let flagged = read.flagged_assumptions.contains(&each.id);
        let right = confirmed.is_some_and(|known| known.contains(&each.id)) && !flagged;
        let asking = state.asking == Some(Asking::Assumption(each.id.clone()));
        let (creation, id) = (read.view.id.clone(), each.id.clone());
        let ask_id = each.id.clone();
        div()
            .px(px(14.0))
            .py(px(10.0))
            .when(index > 0, |row| row.divider(Side::Top))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .line_height(px(19.0))
                                    .child(each.text.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .line_height(px(17.0))
                                    .text_color(theme::text_subtle())
                                    .child(each.reason.clone()),
                            ),
                    )
                    .map(|row| {
                        if flagged {
                            row.child(chip("flagged", theme::needs(), theme::needs_soft()))
                        } else if right {
                            row.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(12.0))
                                    .text_color(theme::success())
                                    .child(icon(Icon::Check, px(12.0), theme::success()))
                                    .child("confirmed"),
                            )
                        } else {
                            row
                        }
                    })
                    .when(open && !right && !asking, |row| {
                        row.child(
                            button(
                                format!("forge-confirm:{}", each.id),
                                None,
                                "Confirm",
                                ButtonVariant::Secondary,
                                state.busy.is_none(),
                                cx,
                                move |model, _, cx| model.confirm_assumption(&creation, &id, cx),
                            )
                            .h(px(24.0)),
                        )
                    })
                    .when(open && !asking, |row| {
                        row.child(
                            button(
                                format!("forge-flag:{}", each.id),
                                None,
                                if flagged { "Say what is right" } else { "Flag" },
                                ButtonVariant::Ghost,
                                state.busy.is_none(),
                                cx,
                                move |model, window, cx| {
                                    model.ask_in_forge(
                                        Asking::Assumption(ask_id.clone()),
                                        window,
                                        cx,
                                    );
                                },
                            )
                            .h(px(24.0)),
                        )
                    }),
            )
            .when(asking, |row| {
                let (creation, id, text) =
                    (read.view.id.clone(), each.id.clone(), each.text.clone());
                let can = can_change(read);
                row.child(ask_line(
                    model,
                    "What is right instead? Without words, the flag only holds the approval.",
                    "Flag it",
                    true,
                    cx,
                    move |model, words, cx| {
                        model.flag_assumption(&creation, &id, &text, words, can, cx);
                    },
                ))
            })
    });
    div()
        .child(group("What Amber assumed", None))
        .child(surface().children(rows))
}

impl AppModel {
    pub(crate) fn send_to_amber(&mut self, cx: &mut Context<Self>) {
        let words = self
            .forge_v4
            .composer
            .as_ref()
            .map(|input| input.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if words.is_empty() || self.forge_v4.busy.is_some() {
            return;
        }
        if self.forge_v4.journey.creation.is_some() {
            self.answer_amber(Some(words), cx);
            return;
        }
        if !self.forge_v4.read.can_create && !self.forge_v4.demo {
            return;
        }
        self.forge_v4.journey.sent = Some(words.clone());
        let note = self.forge_v4.journey.note.clone();
        self.do_in_forge(Act::Begin { text: words, note }, cx);
    }

    /// The answer to the question on screen; without words, Amber decides.
    pub(crate) fn answer_amber(&mut self, words: Option<String>, cx: &mut Context<Self>) {
        if self.forge_v4.busy.is_some() {
            return;
        }
        let question = self
            .forge_v4
            .current()
            .and_then(|read| read.question.as_ref())
            .map(|question| (question.checkpoint_id.clone(), question.position));
        let Some((checkpoint, position)) = question else {
            return;
        };
        self.forge_v4.journey.sent = Some(words.clone().unwrap_or_else(|| "You decide.".into()));
        let index = self
            .forge_v4
            .current()
            .map_or(0, |read| read.talk.len().saturating_sub(1));
        self.do_in_forge(
            Act::Answer {
                checkpoint,
                position,
                text: words.clone(),
            },
            cx,
        );
        if let Some(words) = words {
            self.fly_to_sheet(words, &format!("talk:{index}"), "decisions", cx);
        }
    }

    fn flag_assumption(
        &mut self,
        creation: &str,
        id: &str,
        text: &str,
        words: String,
        can_change: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(known) = self.forge_v4.confirmed.get_mut(creation) {
            known.remove(id);
        }
        let act = if words.is_empty() || !can_change {
            Act::FlagAssumption {
                creation: creation.to_owned(),
                assumption: id.to_owned(),
                flagged: true,
            }
        } else {
            Act::Change {
                creation: creation.to_owned(),
                step: CreationStep::Conversation,
                note: format!("The assumption \"{text}\" is wrong. {words}"),
                settles: Some(id.to_owned()),
            }
        };
        self.do_in_forge(act, cx);
        self.forge_v4
            .light(section_key("decisions"), super::glide::SHEET_LIGHTS);
    }
}

/// "recommended", for a choice that an agent suggests.
pub(crate) fn suggested() -> Div {
    tag("suggested", theme::purple())
}
