//! The board of the waves (`R58`–`R61`): five columns with a hairline between them, and the cards
//! as the only things that stand out. Dragging one changes its wave and its place in it.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Div, DragMoveEvent, Render, SharedString, Window, div, prelude::*, px,
};
use ikore_core::persistence_service::ForgeReading;

use super::acts::Act;
use super::desk::{Card, CardState, Column, Health, ice_words};
use super::glide::{SHAKES, glide};
use super::view::{chip, health_ink, health_words, light, meter, mono, note, placed, state_chip};
use super::{Hold, card_key, steps};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::home_v4::part;
use crate::icons::Icon;
use crate::needs_you::words::count;
use crate::pipelines_v4::thumb::faded;
use crate::pulsations_v4::timeline::when;
use crate::session::HeaderNoticeKind;
use crate::theme;
use crate::widgets::{icon, info_tip};

const GAP: f32 = 8.0;
const NARROWEST: f32 = 152.0;
/// Cards this far out of sight are only their place.
const NEAR: f32 = 40.0;

#[derive(Clone)]
pub(crate) struct CardDrag {
    id: String,
    title: String,
    width: f32,
}

impl Render for CardDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(self.width))
            .px(px(10.0))
            .py(px(9.0))
            .rounded(px(9.0))
            .card_corners()
            .border_1()
            .border_color(theme::accent())
            .frame()
            .bg(theme::surface_raised())
            .shadow(theme::floating_shadow())
            .text_size(px(13.0))
            .font_weight(theme::strong())
            .font_family(theme::ui_font())
            .text_color(theme::text())
            .opacity(0.96)
            .child(self.title.clone())
    }
}

pub(crate) fn board(
    model: &AppModel,
    at: Instant,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.forge_v4;
    let columns: Vec<AnyElement> = Column::ALL
        .into_iter()
        .enumerate()
        .map(|(index, each)| column(model, index, each, at, window, cx))
        .collect();
    div()
        .id("forge-board")
        .debug_selector(|| "forge-board".into())
        .size_full()
        .overflow_x_scroll()
        .track_scroll(&state.board_scroll)
        .flex()
        .on_drag_move(
            cx.listener(|model, event: &DragMoveEvent<CardDrag>, _, cx| {
                let id = event.drag(cx).id.clone();
                model.hold_card(&id, event.event.position, cx);
            }),
        )
        .on_drop(cx.listener(|model, drag: &CardDrag, _, cx| model.drop_card(&drag.id, cx)))
        .children(columns)
        .into_any_element()
}

fn column(
    model: &AppModel,
    index: usize,
    each: Column,
    at: Instant,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.forge_v4;
    let desk = &state.desk;
    let cards: Vec<&Card> = desk.column(each).collect();
    let number = cards.len();
    let hold = state
        .hold
        .as_ref()
        .and_then(|hold| Some((hold, hold.over.filter(|(over, _)| *over == each)?.1)));
    let ground = hold.map(|(hold, _)| {
        let tone = if refuses(model, &hold.feature, each).is_some()
            || state.would_pass(&hold.feature, each)
        {
            theme::warning()
        } else {
            theme::accent()
        };
        faded(tone, 0.07)
    });
    let shake = state
        .shaken
        .filter(|(shaken, _)| *shaken == each)
        .map_or(0.0, |(_, since)| {
            let passed = part(since, Duration::ZERO, SHAKES, at);
            (passed * std::f32::consts::TAU * 2.0).sin() * 3.0 * (1.0 - passed)
        });
    let selector = format!("forge-column:{}", each.id());
    let scroll = &state.columns[index];
    // Only the cards near what can be seen are worked out.
    let seen = f32::from(scroll.bounds().size.height);
    let top = -f32::from(scroll.offset().y);
    let mut y = 0.0;
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut place = 0;
    let line = |rows: &mut Vec<AnyElement>| {
        rows.push(
            div()
                .debug_selector(|| "forge-drop-line".into())
                .flex_shrink_0()
                .h(px(2.0))
                .my(px(-5.0))
                .mx(px(2.0))
                .rounded_full()
                .bg(theme::accent())
                .into_any_element(),
        );
    };
    for card in &cards {
        let held = state
            .hold
            .as_ref()
            .is_some_and(|hold| hold.feature == card.id);
        if !held {
            if hold.is_some_and(|(_, index)| index == place) {
                line(&mut rows);
            }
            place += 1;
        }
        let key = card_key(&card.id);
        let known = state
            .places
            .borrow()
            .get(&key)
            .map(|bounds| f32::from(bounds.size.height));
        let far = known
            .is_some_and(|height| seen > 1.0 && (y + height < top - NEAR || y > top + seen + NEAR));
        match known.filter(|_| far) {
            Some(height) => rows.push(
                glide(
                    key,
                    &state.places,
                    &state.glides,
                    div().flex_shrink_0().w_full().h(px(height)),
                )
                .into_any_element(),
            ),
            None => rows.push(
                glide(
                    key,
                    &state.places,
                    &state.glides,
                    card_view(model, card, held, at, cx),
                )
                .into_any_element(),
            ),
        }
        y += known.unwrap_or(96.0) + GAP;
    }
    if hold.is_some_and(|(_, index)| index >= place) {
        line(&mut rows);
    }
    let empty = number == 0 && each != Column::Arriving;
    let _ = window;
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .relative()
        .flex_1()
        .min_w(px(NARROWEST))
        .h_full()
        .left(px(shake))
        .when(index > 0, |column| column.divider(Side::Left))
        .when_some(ground, |column, ground| column.bg(ground))
        .flex()
        .flex_col()
        .child(placed(model, format!("column:{}", each.id())))
        .child(head(model, each, number, cx))
        .child(
            div()
                .id(SharedString::from(format!("forge-column-scroll:{index}")))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .px(px(9.0))
                .pb(px(64.0))
                .flex()
                .flex_col()
                .gap(px(GAP))
                .when(each == Column::Arriving, |list| list.child(add(model, cx)))
                .children(rows)
                .when(empty && hold.is_none(), |list| {
                    list.child(
                        div()
                            .px(px(2.0))
                            .py(px(4.0))
                            .text_size(px(12.0))
                            .text_color(theme::text_subtle())
                            .child(match each {
                                Column::Delivered => "Nothing in the last 7 days",
                                _ => "Drag a feature here",
                            }),
                    )
                }),
        )
        .into_any_element()
}

fn head(model: &AppModel, each: Column, number: usize, cx: &mut Context<AppModel>) -> Div {
    let desk = &model.forge_v4.desk;
    div()
        .group("forge-now-head")
        .flex_shrink_0()
        .h(px(38.0))
        .pl(px(12.0))
        .pr(px(6.0))
        .flex()
        .items_center()
        .gap(px(7.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(theme::strong())
                .child(each.words()),
        )
        .child(
            mono(if each == Column::Now {
                format!("{number} of {}", desk.limit)
            } else {
                number.to_string()
            })
            .when(each == Column::Now, |words| {
                words.text_color(if number >= desk.limit {
                    theme::words(super::view::limit_ink(model))
                } else {
                    theme::text_subtle()
                })
            }),
        )
        .child(div().flex_1())
        .when(each == Column::Now, |head| {
            head.child(limit_steps(model, cx))
        })
        .child(info_tip(
            format!("forge-column-{}", each.id()),
            each.about(),
        ))
}

/// What Now holds, changed where it is shown.
fn limit_steps(model: &AppModel, cx: &mut Context<AppModel>) -> Div {
    let desk = &model.forge_v4.desk;
    let limit = desk.limit;
    let step = |id: &'static str,
                glyph: Icon,
                to: usize,
                tip: &'static str,
                cx: &mut Context<AppModel>| {
        crate::widgets::small_icon_control(
            id,
            glyph,
            tip,
            (1..=12).contains(&to),
            cx,
            move |model, _, cx| {
                model.do_in_forge(Act::SetLimit(to as u32), cx);
            },
        )
        .reveal_action("forge-now-head")
    };
    let fewer = limit.saturating_sub(1);
    let can = desk.in_now() <= fewer;
    div()
        .flex()
        .when(crate::appearance::profiles::active().is_v4(), |steps| {
            steps
                .opacity(0.0)
                .group_hover("forge-now-head", |style| style.opacity(1.0))
        })
        .when(can, |steps| {
            steps.child(step(
                "forge-limit-less",
                Icon::Minus,
                fewer,
                "Hold one feature less",
                cx,
            ))
        })
        .child(step(
            "forge-limit-more",
            Icon::Plus,
            // Past the limit, one more is a place for everything that is already there.
            (limit + 1).max(desk.in_now()),
            "Hold one feature more",
            cx,
        ))
}

fn add(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    div()
        .id("forge-add-card")
        .debug_selector(|| "forge-add-card".into())
        .relative()
        .tab_index(0)
        .flex_shrink_0()
        .h(px(36.0))
        .px(px(10.0))
        .rounded(px(9.0))
        .control_corners()
        .border_1()
        .border_dashed()
        .border_color(theme::border_strong())
        .flex()
        .items_center()
        .gap(px(7.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .cursor_pointer()
        .hover(|style| {
            style
                .border_color(theme::accent())
                .text_color(theme::accent())
        })
        .focus_visible(|style| style.border_color(theme::accent()))
        .control_space(10., 0., theme::accent())
        .on_click(cx.listener(|model, _, _, cx| model.begin_feature(None, Some("add-card"), cx)))
        .child(placed(model, "add-card"))
        .child(icon(Icon::Plus, px(13.0), theme::text_muted()))
        .child("New feature")
        .into_any_element()
}

/// The six steps of a creation, as short lines.
pub(crate) fn step_dots(done: &[bool; 6], at: usize) -> Div {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(3.0))
        .children(done.iter().enumerate().map(|(index, done)| {
            let step = div().flex_1().h(px(4.0)).rounded_full();
            if *done {
                step.bg(theme::accent())
            } else if index == at {
                step.unfilled(
                    theme::mix(theme::accent(), theme::border_strong(), 0.45),
                    theme::accent(),
                )
            } else {
                step.track(theme::border_strong())
            }
        }))
}

fn small_line(glyph: Icon, ink: gpui::Rgba, words: String) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(6.0))
        .text_size(px(11.5))
        .line_height(px(15.0))
        .text_color(theme::words(ink))
        .child(div().pt(px(1.5)).child(icon(glyph, px(11.5), ink)))
        .child(div().min_w_0().child(words))
}

fn names(list: &[(String, String)]) -> String {
    match list {
        [] => String::new(),
        [(_, one)] => one.clone(),
        [(_, one), rest @ ..] => format!("{one} and {}", count(rest.len(), "other", "others")),
    }
}

fn card_view(
    model: &AppModel,
    card: &Card,
    held: bool,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.forge_v4;
    let key = card_key(&card.id);
    let selected = state.feature.as_deref() == Some(card.id.as_str());
    let creating = card.state == CardState::Creating;
    let selector = key.clone();
    let id = card.id.clone();
    let now = state.now();
    // What the pointer asks for is only worked out when it asks.
    let (tip_desk, tip_id) = (state.desk.clone(), card.id.clone());
    let width = state
        .places
        .borrow()
        .get(&key)
        .map_or(190.0, |bounds| f32::from(bounds.size.width));
    let drag = CardDrag {
        id: card.id.clone(),
        title: card.title.clone(),
        width,
    };
    let beat = state.beat(at);
    let live = card.live.is_some();
    let past = state.desk.past_the_limit(&card.id);
    div()
        .id(SharedString::from(key.clone()))
        .debug_selector(move || selector.clone())
        .relative()
        .tab_index(0)
        .flex_shrink_0()
        .w_full()
        .px(px(10.0))
        .pt(px(9.0))
        .pb(px(9.0))
        .rounded(px(9.0))
        .card_corners()
        .border_1()
        .border_color(if selected {
            theme::mix(theme::accent(), theme::border_strong(), 0.6)
        } else {
            theme::border()
        })
        .bg(
            if selected && !crate::appearance::profiles::active().is_v4() {
                theme::accent_soft()
            } else if creating {
                theme::surface()
            } else {
                theme::surface_raised()
            },
        )
        .when(creating, |card| {
            card.border_dashed().border_color(if selected {
                theme::accent()
            } else {
                theme::border_strong()
            })
        })
        .when(held, |card| card.opacity(0.28))
        .cursor_pointer()
        .hover(|style| {
            style.border_color(theme::mix(theme::accent(), theme::border_strong(), 0.45))
        })
        .focus_visible(|style| style.border_color(theme::accent()))
        .control_space(10., 9., theme::accent())
        .flex()
        .flex_col()
        .gap(px(6.0))
        .on_click(cx.listener(move |model, _, _, cx| model.open_forge_feature(&id, cx)))
        .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
        .tooltip(move |_, cx| {
            let tip = tip_desk
                .card(&tip_id)
                .map_or_else(CardTip::default, |card| tip_of(card, now));
            cx.new(|_| tip).into()
        })
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(13.0))
                        .line_height(px(17.0))
                        .font_weight(theme::strong())
                        .child(card.title.clone()),
                )
                .when(live, |line| line.child(live_dot(beat))),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(state_chip(card.state))
                .when(card.health == Some(Health::Failing), |line| {
                    line.child(chip("failing", theme::danger(), theme::danger_soft()))
                })
                .child(div().flex_1())
                .children(
                    card.ice
                        .filter(|_| !creating)
                        .map(|ice| mono(format!("ICE {}", ice_words(ice)))),
                )
                .children(card.creating.as_ref().filter(|_| creating).map(|creating| {
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(if creating.stopped {
                            "Stopped"
                        } else {
                            steps::NAMES[creating.step]
                        })
                })),
        )
        .children(
            card.creating
                .as_ref()
                .filter(|_| creating)
                .map(|creating| step_dots(&creating.done, creating.step)),
        )
        .when(!creating && card.total > 0, |body| {
            body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(meter(card.part_done(), 4.0))
                    .child(mono(format!(
                        "{} of {}",
                        card.done,
                        count(card.total, "task", "tasks")
                    ))),
            )
        })
        .when(
            card.creating.as_ref().is_some_and(|c| c.conflict) && creating,
            |body| {
                body.child(small_line(
                    Icon::TriangleAlert,
                    theme::amber(),
                    "architecture conflict to decide".into(),
                ))
            },
        )
        .when(!card.waits.is_empty(), |body| {
            body.child(small_line(
                Icon::Lock,
                theme::amber(),
                format!("waits for {}", names(&card.waits)),
            ))
        })
        .children(card.correction().map(|correction| {
            small_line(
                Icon::RotateCw,
                theme::needs(),
                match &correction.working {
                    Some(name) => format!("{name} is correcting it"),
                    None => "the correction waits for you".into(),
                },
            )
        }))
        .when(past && card.waits.is_empty(), |body| {
            body.child(small_line(
                Icon::Pause,
                theme::warning(),
                "starts when another one leaves Now".into(),
            ))
        })
        .when(
            !card.frees.is_empty() && card.state != CardState::Completed,
            |body| {
                body.child(small_line(
                    Icon::Link,
                    theme::text_muted(),
                    format!("unblocks {}", names(&card.frees)),
                ))
            },
        )
        .children(card.delivered.as_ref().map(|(moment, _)| {
            div()
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(when(*moment, now))
        }))
        .children(light(model, &key, theme::accent(), at))
        .into_any_element()
}

/// What runs breathes once every 1.6 s; with reduced motion it is a still dot.
pub(crate) fn live_dot(beat: f32) -> Div {
    let ink = theme::running();
    let ring = 7.0 + 9.0 * beat;
    div()
        .debug_selector(|| "forge-live-dot".into())
        .flex_shrink_0()
        .relative()
        .mt(px(5.0))
        .size(px(7.0))
        .child(
            div()
                .absolute()
                .left(px((7.0 - ring) * 0.5))
                .top(px((7.0 - ring) * 0.5))
                .size(px(ring))
                .rounded_full()
                .bg(faded(ink, 0.4 * (1.0 - beat))),
        )
        .child(div().absolute().size(px(7.0)).rounded_full().bg(ink))
}

/// What the pointer finds on a card: the health, the evidence and the run.
#[derive(Clone, Default)]
struct CardTip {
    title: String,
    health: Option<Health>,
    words: String,
    lines: Vec<String>,
}

fn tip_of(card: &Card, now: i64) -> CardTip {
    if let Some(creating) = card
        .creating
        .as_ref()
        .filter(|_| card.state == CardState::Creating)
    {
        let place = steps::NAMES[creating.step];
        let words = if creating.stopped {
            format!("Stopped at {place}.")
        } else {
            match &creating.working {
                Some(name) => format!("{name} is working on it, at {place}."),
                None => format!("It waits for you at {place}. A click goes on from there."),
            }
        };
        return CardTip {
            title: card.title.clone(),
            health: None,
            words,
            lines: vec![format!("Create feature #{}", creating.number)],
        };
    }
    let mut lines = Vec::new();
    if !card.criteria.is_empty() {
        lines.push(format!(
            "{} of {} with evidence",
            card.proven(),
            count(card.criteria.len(), "criterion", "criteria")
        ));
    }
    if let Some(run) = card.runs.iter().find(|run| !run.creation) {
        lines.push(match &card.live {
            Some(who) => format!("{} · {who}", run.words),
            None => format!("{} · {}", run.words, when(run.at, now)),
        });
    }
    if let Some((_, Some(reason))) = &card.delivered {
        lines.push(format!("Closed with a reason: {reason}"));
    }
    CardTip {
        title: card.title.clone(),
        health: card.health,
        words: card.summary.clone(),
        lines,
    }
}

impl Render for CardTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::sheet::look(div())
            .debug_selector(|| "forge-card-tip".into())
            .w(px(280.0))
            .px(px(13.0))
            .py(px(11.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .font_family(theme::ui_font())
            .text_color(theme::text())
            .child(
                div()
                    .text_size(px(13.5))
                    .line_height(px(18.0))
                    .font_weight(theme::strong())
                    .child(self.title.clone()),
            )
            .children(self.health.map(health_words))
            .when(!self.words.is_empty(), |tip| {
                tip.child(note(self.words.clone()))
            })
            .children(self.lines.iter().map(|line| {
                div()
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child(line.clone())
            }))
    }
}

/// Why a card may not go in a column, in the words of the notice.
fn refuses(
    model: &AppModel,
    feature: &str,
    column: Column,
) -> Option<(&'static str, &'static str)> {
    let card = model.forge_v4.desk.card(feature)?;
    if column == Column::Delivered && card.column != Column::Delivered {
        return Some((
            "Delivered only by completing it",
            "A feature gets there when you complete the delivery, on its own page.",
        ));
    }
    match card.state {
        CardState::Creating if column != Column::Arriving => Some((
            "Still being created",
            "Finish the journey to choose the wave. Until then it stays in Arriving.",
        )),
        CardState::Completed if column != Column::Delivered => Some((
            "Already delivered",
            "A completed feature stays where it is.",
        )),
        _ => None,
    }
}

/// Moves a feature in what was read, exactly as the core will: the card is already there when the
/// answer comes.
pub(crate) fn place_locally(
    read: &mut ForgeReading,
    feature: &str,
    wave: Option<ikore_core::feature_forge::Wave>,
    before: Option<&str>,
) {
    use ikore_core::feature_forge::FeatureState;
    let features = &mut read.snapshot.features;
    let Some(from) = features.iter().position(|known| known.id == feature) else {
        return;
    };
    let mut moved = features.remove(from);
    moved.wave = wave;
    if !matches!(
        moved.state,
        FeatureState::Executing | FeatureState::ReadyForReview
    ) {
        moved.state = if wave.is_some() {
            FeatureState::Planned
        } else {
            FeatureState::Approved
        };
    }
    let open = |state: FeatureState| !matches!(state, FeatureState::Done | FeatureState::Archived);
    let place = before
        .and_then(|before| features.iter().position(|known| known.id == before))
        .or_else(|| {
            features
                .iter()
                .rposition(|known| known.wave == wave && open(known.state))
                .map(|last| last + 1)
        })
        .unwrap_or(features.len());
    features.insert(place, moved);
    let wave = features
        .iter_mut()
        .filter(|known| known.wave == wave && open(known.state));
    for (position, known) in (0..).zip(wave) {
        known.position = position;
    }
}

impl AppModel {
    /// The card is over the board: which column, and before which card.
    fn hold_card(&mut self, feature: &str, at: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let state = &self.forge_v4;
        let places = state.places.borrow();
        let over = Column::ALL
            .into_iter()
            .find(|column| {
                places
                    .get(&format!("column:{}", column.id()))
                    .is_some_and(|place| place.contains(&at))
            })
            .map(|column| {
                let index = state
                    .desk
                    .column(column)
                    .filter(|card| card.id != feature)
                    .take_while(|card| {
                        places
                            .get(&card_key(&card.id))
                            .is_some_and(|place| at.y >= place.center().y)
                    })
                    .count();
                (column, index)
            });
        drop(places);
        let hold = Some(Hold {
            feature: feature.to_owned(),
            over,
        });
        if self.forge_v4.hold != hold {
            self.forge_v4.hold = hold;
            cx.notify();
        }
    }

    fn drop_card(&mut self, feature: &str, cx: &mut Context<Self>) {
        let hold = self.forge_v4.hold.take();
        cx.notify();
        let Some((column, index)) = hold.and_then(|hold| hold.over) else {
            return;
        };
        self.put_in_column(feature, column, Some(index), cx);
    }

    /// Puts a feature in a column, or says why it may not go there.
    pub(crate) fn put_in_column(
        &mut self,
        feature: &str,
        column: Column,
        index: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if let Some((what, why)) = refuses(self, feature, column) {
            self.forge_v4.shaken = Some((column, Instant::now()));
            self.push_header_notice(HeaderNoticeKind::Warning, format!("{what}. {why}"), cx);
            return;
        }
        let desk = self.forge_v4.desk.clone();
        let Some(card) = desk.card(feature).filter(|card| card.can_move()) else {
            return;
        };
        let others: Vec<&Card> = desk.column(column).filter(|c| c.id != feature).collect();
        // Among what is being created, only an approved feature has a place of its own.
        let before = index
            .and_then(|index| others.get(index..))
            .and_then(|rest| rest.iter().find(|card| card.can_move()))
            .map(|card| card.id.clone());
        let was: Vec<&str> = desk.column(card.column).map(|c| c.id.as_str()).collect();
        if card.column == column {
            let mut now: Vec<&str> = others.iter().map(|c| c.id.as_str()).collect();
            let at = index.unwrap_or(now.len()).min(now.len());
            now.insert(at, feature);
            if now == was {
                return;
            }
        }
        if self.forge_v4.busy.is_some() {
            self.forge_v4.shaken = Some((column, Instant::now()));
            self.push_header_notice(
                HeaderNoticeKind::Warning,
                "The last change is still being written. Move it again in a moment.",
                cx,
            );
            return;
        }
        let wave = column.wave();
        if !self.forge_v4.demo {
            let mut read = (*self.forge_v4.read).clone();
            place_locally(&mut read, feature, wave, before.as_deref());
            self.forge_v4.read = std::rc::Rc::new(read);
            self.derive_forge_v4();
        }
        self.do_in_forge(
            Act::Place {
                feature: feature.to_owned(),
                wave,
                before,
            },
            cx,
        );
    }
}

/// The colour of the health of a card, for the panel.
pub(crate) fn tone(card: &Card) -> gpui::Rgba {
    card.health.map_or(theme::text_subtle(), health_ink)
}
