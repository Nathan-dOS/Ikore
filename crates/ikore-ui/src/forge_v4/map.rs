//! What waits for what, by level (`R68`): one element that draws the features and the arrows
//! between them. The arrow points to what comes first, and is amber when it holds a feature of
//! Now; the pointer lights the whole way.

use std::collections::HashMap;
use std::time::Instant;

use gpui::{AnyElement, Context, Div, MouseMoveEvent, canvas, div, point, prelude::*, px};

use super::desk::{Card, CardState, Column, Desk, level_words};
use super::view::PAD;
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::pipelines_v4::thumb::faded;
use crate::pipelines_v4::world::{Point2, Rect};
use crate::pulsations_v4::pen::{Align, Ink, Pen};
use crate::theme;

/// The width of a feature, on a narrow screen and on a wide one.
const W: std::ops::RangeInclusive<f32> = 168.0..=208.0;
const H: f32 = 48.0;
/// The least room for an arrow between two levels.
const NEAR: f32 = 44.0;
const GAP_Y: f32 = 13.0;
const LEFT: f32 = 18.0;
const TOP: f32 = 54.0;

pub(crate) struct Layout {
    pub(crate) spots: Vec<(String, Rect)>,
    pub(crate) width: f32,
    pub(crate) height: f32,
    /// How wide each feature is.
    pub(crate) node: f32,
}

/// A column for each level, wide enough for the screen when there is room.
pub(crate) fn layout(desk: &Desk, room: f32) -> Layout {
    let wide = ((room - LEFT * 2.0 - NEAR * 3.0) / 4.0).clamp(*W.start(), *W.end());
    let spread = ((room - LEFT * 2.0 - wide * 4.0) / 3.0).clamp(NEAR, 130.0);
    let order = |column: Column| match column {
        Column::Now => 0,
        Column::Next => 1,
        Column::Arriving => 2,
        Column::Later => 3,
        Column::Delivered => 4,
    };
    let mut spots = Vec::new();
    let mut most = 0;
    for level in 0..4u8 {
        let mut cards: Vec<&Card> = desk
            .cards
            .iter()
            .filter(|card| card.level == level)
            // A delivered feature is only here while something still waits for it.
            .filter(|card| card.state != CardState::Completed || !card.frees.is_empty())
            .collect();
        cards.sort_by_key(|card| order(card.column));
        most = most.max(cards.len());
        spots.extend(cards.into_iter().enumerate().map(|(row, card)| {
            (
                card.id.clone(),
                Rect {
                    x: LEFT + f32::from(level) * (wide + spread),
                    y: TOP + row as f32 * (H + GAP_Y),
                    w: wide,
                    h: H,
                },
            )
        }));
    }
    Layout {
        spots,
        width: LEFT * 2.0 + wide * 4.0 + spread * 3.0,
        node: wide,
        height: TOP + most.max(1) as f32 * (H + GAP_Y) + 40.0,
    }
}

pub(crate) fn spot_at(layout: &Layout, [x, y]: Point2) -> Option<&str> {
    layout
        .spots
        .iter()
        .find(|(_, spot)| {
            x >= spot.x && x <= spot.x + spot.w && y >= spot.y && y <= spot.y + spot.h
        })
        .map(|(id, _)| id.as_str())
}

pub(crate) fn map(model: &AppModel, _: Instant, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.forge_v4;
    let desk = state.desk.clone();
    if desk.open_features() == 0 {
        return super::view::quiet("No features yet: the map shows what waits for what.", None);
    }
    let room = f32::from(state.frame.get().size.width);
    let plan = std::rc::Rc::new(layout(&desk, room));
    let (width, height) = (plan.width, plan.height);
    let hover = state.hover.clone();
    let places = state.places.clone();
    let origin = std::rc::Rc::new(std::cell::Cell::new(gpui::Point::default()));
    let (at_paint, at_move) = (origin.clone(), origin);
    let move_plan = plan.clone();
    let draw_plan = plan.clone();
    // The drawing is one element; what is pressed, by the pointer or by the keys, is over it.
    let nodes: Vec<AnyElement> = plan
        .spots
        .iter()
        .map(|(id, spot)| {
            let selector = format!("forge-node:{id}");
            let id = id.clone();
            div()
                .id(gpui::SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .absolute()
                .left(px(spot.x))
                .top(px(spot.y))
                .w(px(spot.w))
                .h(px(spot.h))
                .rounded(px(9.0))
                .card_corners()
                .border_1()
                .border_color(gpui::transparent_black())
                .tab_index(0)
                .cursor_pointer()
                .focus_visible(|style| style.border_color(theme::accent()))
                .on_click(cx.listener(move |model, _, _, cx| model.open_forge_feature(&id, cx)))
                .into_any_element()
        })
        .collect();
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(legend())
        .child(
            div()
                .id("forge-map")
                .debug_selector(|| "forge-map".into())
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .track_scroll(&state.map_scroll)
                .child(
                    div()
                        .id("forge-map-stage")
                        .relative()
                        .w(px(width.max(room)))
                        .h(px(height))
                        .on_mouse_move(cx.listener(move |model, event: &MouseMoveEvent, _, cx| {
                            let from: gpui::Point<gpui::Pixels> = at_move.get();
                            let at = event.position - from;
                            let found = spot_at(&move_plan, [f32::from(at.x), f32::from(at.y)])
                                .map(str::to_owned);
                            if model.forge_v4.hover != found {
                                model.forge_v4.hover = found;
                                cx.notify();
                            }
                        }))
                        .on_hover(cx.listener(|model, inside: &bool, _, cx| {
                            if !inside && model.forge_v4.hover.take().is_some() {
                                cx.notify();
                            }
                        }))
                        .child(
                            canvas(
                                move |area, _, _| {
                                    at_paint.set(area.origin);
                                    let mut places = places.borrow_mut();
                                    for (id, spot) in &plan.spots {
                                        places.insert(
                                            format!("node:{id}"),
                                            gpui::Bounds::new(
                                                area.origin + point(px(spot.x), px(spot.y)),
                                                gpui::size(px(spot.w), px(spot.h)),
                                            ),
                                        );
                                    }
                                },
                                move |area, _, window, cx| {
                                    let mut pen = Pen::new(window, cx, area);
                                    draw(&mut pen, &desk, &draw_plan, hover.as_deref());
                                },
                            )
                            .size_full(),
                        )
                        .children(nodes),
                ),
        )
        .into_any_element()
}

fn legend() -> Div {
    let key = |ink: gpui::Rgba, words: &'static str| {
        div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(div().w(px(16.0)).h(px(2.5)).rounded_full().bg(ink))
            .child(words)
    };
    div()
        .flex_shrink_0()
        .h(px(34.0))
        .px(px(PAD))
        .divider(Side::Bottom)
        .flex()
        .items_center()
        .gap(px(18.0))
        .text_size(px(12.0))
        .text_color(theme::text_muted())
        .child(key(theme::text_subtle(), "points to what comes first"))
        .child(key(theme::amber(), "holds a feature of Now"))
}

fn draw(pen: &mut Pen<'_>, desk: &Desk, plan: &Layout, hover: Option<&str>) {
    let spots: HashMap<&str, Rect> = plan
        .spots
        .iter()
        .map(|(id, spot)| (id.as_str(), *spot))
        .collect();
    let chain = hover.map(|id| desk.chain(id));
    let dim = |id: &str| {
        chain
            .as_ref()
            .map_or(1.0, |chain| if chain.contains(id) { 1.0 } else { 0.28 })
    };
    let columns: Vec<f32> = (0..4)
        .map(|level| LEFT + level as f32 * ((plan.width - LEFT * 2.0 - plan.node) / 3.0))
        .collect();
    for (level, x) in columns.iter().enumerate() {
        pen.write(
            level_words(level as u8),
            [*x, 30.0],
            Ink::new(12.5, theme::text_muted()).strong(),
            Align::Left,
            None,
        );
        if level > 0 {
            let line = x - (columns[1] - columns[0] - plan.node) * 0.5;
            pen.fill(
                Rect {
                    x: line,
                    y: 0.0,
                    w: 1.0,
                    h: plan.height,
                },
                theme::border(),
            );
        }
    }
    // Lines first, in one go for each colour (`ADR-039`).
    for (feature, prerequisite) in &desk.links {
        let (Some(a), Some(b)) = (
            spots.get(feature.as_str()),
            spots.get(prerequisite.as_str()),
        ) else {
            continue;
        };
        let holds = desk
            .card(feature)
            .is_some_and(|card| card.column == Column::Now)
            && desk
                .card(prerequisite)
                .is_some_and(|card| card.state != CardState::Completed);
        let on = chain
            .as_ref()
            .is_some_and(|chain| chain.contains(feature) && chain.contains(prerequisite));
        let ink = if on {
            theme::accent()
        } else if holds {
            theme::amber()
        } else {
            theme::text_subtle()
        };
        let ink = if chain.is_some() && !on {
            faded(ink, 0.18)
        } else {
            ink
        };
        let width = if on || holds { 2.0 } else { 1.5 };
        let (ay, by) = (a.y + a.h * 0.5, b.y + b.h * 0.5);
        let (curve, direction): ([Point2; 4], Point2) = if (a.x - b.x).abs() < 1.0 {
            // The same level: round by the side.
            let (x, out) = (a.x + a.w, a.x + a.w + 34.0);
            ([[x, ay], [out, ay], [out, by], [x + 6.0, by]], [-1.0, 0.0])
        } else if b.x < a.x {
            let end = b.x + b.w + 6.0;
            let bend = ((a.x - end) * 0.5).max(18.0);
            (
                [[a.x, ay], [a.x - bend, ay], [end + bend, by], [end, by]],
                [-1.0, 0.0],
            )
        } else {
            let start = a.x + a.w;
            let bend = ((b.x - start) * 0.5).max(18.0);
            (
                [
                    [start, ay],
                    [start + bend, ay],
                    [b.x - 6.0 - bend, by],
                    [b.x - 6.0, by],
                ],
                [1.0, 0.0],
            )
        };
        pen.curve(curve, width, ink, None);
        let tip = [curve[3][0] + direction[0] * 5.0, curve[3][1]];
        pen.head(tip, direction, 8.0, ink);
    }
    pen.strokes();
    for (id, spot) in &plan.spots {
        let Some(card) = desk.card(id) else {
            continue;
        };
        let lit = hover == Some(id.as_str());
        pen.through(dim(id), |pen| {
            let edge = if lit {
                theme::accent()
            } else if card.state == CardState::Creating {
                theme::border()
            } else {
                theme::border_strong()
            };
            pen.fill_round(*spot, 9.0, theme::surface_raised());
            pen.outline(*spot, 9.0, 1.0, edge);
            let ink = match card.health {
                Some(_) => super::board::tone(card),
                None => theme::text_subtle(),
            };
            pen.disc([spot.x + spot.w - 13.0, spot.y + 16.0], 3.2, ink);
            pen.write(
                &card.title,
                [spot.x + 11.0, spot.y + 20.0],
                Ink::new(12.5, theme::text()),
                Align::Left,
                Some(spot.w - 34.0),
            );
            pen.write(
                &format!("{} · {}", card.column.words(), card.state.words()),
                [spot.x + 11.0, spot.y + 37.0],
                Ink::new(11.0, theme::text_muted()),
                Align::Left,
                Some(spot.w - 22.0),
            );
        });
    }
}
