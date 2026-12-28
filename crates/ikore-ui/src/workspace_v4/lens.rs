//! A drawing or a picture looked at closely: the wheel zooms where the pointer is, a drag moves
//! it, and it opens over the whole reading. Inside a page, only `Ctrl` with the wheel zooms, so
//! scrolling the page never stops on a drawing.

use crate::appearance::geometry::{Side, Surface};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, DispatchPhase, Div, HitboxBehavior, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollWheelEvent, SharedString,
    Window, canvas, div, img, point, prelude::*, px,
};

use super::view_bars::action;
use super::{FileKey, files};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::pipelines_v4::thumb::paint_grid;
use crate::pipelines_v4::world::Camera;
use crate::theme;
use crate::widgets::{icon, text_tooltip};

const LEAST: f32 = 0.05;
const MOST: f32 = 16.0;
/// One press of `+` or `-`.
const STEP: f32 = 1.25;
/// The room left around a picture that takes the whole reading.
const AIR: f32 = 22.0;
/// How much of what is looked at stays in sight, however far it is dragged.
const IN_SIGHT: f32 = 48.0;

/// Where one drawing stands in its frame.
#[derive(Debug, Clone, Default)]
pub(crate) struct Lens {
    /// Scale, and the place of the top left corner in the frame. None fits the frame.
    pub(crate) at: Option<(f32, f32, f32)>,
    frame: Rc<Cell<Bounds<Pixels>>>,
    /// The room around it when it fits the frame.
    air: f32,
    /// Where the pointer took it, and where it was then.
    grab: Option<(Point<Pixels>, f32, f32)>,
}

type Size = (f32, f32);

fn fitted((w, h): Size, (room_w, room_h): Size, air: f32) -> (f32, f32, f32) {
    let inside = |room: f32| (room - 2.0 * air).max(1.0);
    let scale = (inside(room_w) / w.max(1.0))
        .min(inside(room_h) / h.max(1.0))
        .clamp(LEAST, 1.0);
    (
        scale,
        (room_w - w * scale) / 2.0,
        (room_h - h * scale) / 2.0,
    )
}

/// The same picture `factor` times larger, with what is under `(px, py)` still under it.
fn zoomed(at: (f32, f32, f32), factor: f32, (x, y): Size) -> (f32, f32, f32) {
    let (scale, left, top) = at;
    let next = (scale * factor).clamp(LEAST, MOST);
    let kept = next / scale;
    (next, x - (x - left) * kept, y - (y - top) * kept)
}

fn in_sight(at: (f32, f32, f32), (w, h): Size, (room_w, room_h): Size) -> (f32, f32, f32) {
    let (scale, left, top) = at;
    let hold = |place: f32, length: f32, room: f32| {
        let least = IN_SIGHT.min(length);
        place.clamp(least - length, (room - least).max(least - length))
    };
    (
        scale,
        hold(left, w * scale, room_w),
        hold(top, h * scale, room_h),
    )
}

impl Lens {
    fn room(&self) -> Size {
        let frame = self.frame.get();
        (f32::from(frame.size.width), f32::from(frame.size.height))
    }

    pub(crate) fn placed(&self, content: Size) -> (f32, f32, f32) {
        self.at
            .unwrap_or_else(|| fitted(content, self.room(), self.air))
    }

    /// Zooms around a point of the window, or the middle of the frame.
    pub(crate) fn zoom(&mut self, content: Size, factor: f32, around: Option<Point<Pixels>>) {
        let room = self.room();
        let frame = self.frame.get();
        let around = around.map_or((room.0 / 2.0, room.1 / 2.0), |at| {
            (
                f32::from(at.x - frame.origin.x),
                f32::from(at.y - frame.origin.y),
            )
        });
        let next = zoomed(self.placed(content), factor, around);
        self.at = Some(in_sight(next, content, room));
    }

    fn drag(&mut self, content: Size, to: Point<Pixels>) {
        let Some((from, left, top)) = self.grab else {
            return;
        };
        let (scale, ..) = self.placed(content);
        let next = (
            scale,
            left + f32::from(to.x - from.x),
            top + f32::from(to.y - from.y),
        );
        self.at = Some(in_sight(next, content, self.room()));
    }
}

/// What a lens shows, by its own size.
#[derive(Clone)]
pub(crate) enum Look {
    Picture(Arc<gpui::Image>),
    /// Painted at an origin of the window and a scale.
    Painted(Painter),
}

pub(crate) type Painter = Rc<dyn Fn(Point<Pixels>, f32, &mut Window, &mut App)>;

/// What is open over the reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The diagram of a page, by the line of its fence.
    Diagram(FileKey, usize),
    /// A picture a page shows: the page, and the picture.
    Picture(FileKey, FileKey),
}

impl Stage {
    /// The file it was opened from.
    pub(crate) fn of(&self) -> &FileKey {
        match self {
            Self::Diagram(key, _) | Self::Picture(key, _) => key,
        }
    }
}

impl AppModel {
    pub(crate) fn ws_zoom(
        &mut self,
        id: &SharedString,
        content: Size,
        factor: f32,
        around: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        self.workspace_v4
            .lenses
            .entry(id.clone())
            .or_default()
            .zoom(content, factor, around);
        cx.notify();
    }

    /// Fits the frame, or, when it already does, shows its own size.
    pub(crate) fn ws_fit(&mut self, id: &SharedString, content: Size, cx: &mut Context<Self>) {
        let lens = self.workspace_v4.lenses.entry(id.clone()).or_default();
        if lens.at.is_some() {
            lens.at = None;
        } else {
            let (scale, ..) = lens.placed(content);
            lens.zoom(content, 1.0 / scale, None);
        }
        cx.notify();
    }

    pub(crate) fn ws_stage(&mut self, stage: Option<Stage>, cx: &mut Context<Self>) {
        self.workspace_v4.stage = stage;
        cx.notify();
    }
}

/// `-`, the size, `+`: the same in a page and over the whole reading.
pub(crate) fn controls(
    model: &AppModel,
    id: &SharedString,
    content: Size,
    cx: &mut Context<AppModel>,
) -> Div {
    let at = model
        .workspace_v4
        .lenses
        .get(id)
        .cloned()
        .unwrap_or_default();
    let (scale, ..) = at.placed(content);
    let words = if at.at.is_none() && at.room().0 <= 1.0 {
        "Fit".to_owned()
    } else {
        format!("{:.0}%", scale * 100.0)
    };
    let button = |name: &'static str, glyph: Icon, words: &'static str| {
        action(format!("{name}:{id}"), Some(glyph), "", false)
            .gap(px(0.0))
            .px(px(6.0))
            .tooltip(text_tooltip(words))
    };
    let (less, fit, more) = (id.clone(), id.clone(), id.clone());
    div()
        .flex()
        .items_center()
        .child(
            button("ws-zoom-out", Icon::Minus, "Zoom out").on_click(cx.listener(
                move |model, _, _, cx| {
                    cx.stop_propagation();
                    model.ws_zoom(&less, content, 1.0 / STEP, None, cx);
                },
            )),
        )
        .child(
            action(format!("ws-zoom-fit:{id}"), None, words, false)
                .px(px(4.0))
                .min_w(px(42.0))
                .justify_center()
                .tooltip(text_tooltip(if at.at.is_none() {
                    "Show at its own size"
                } else {
                    "Fit"
                }))
                .on_click(cx.listener(move |model, _, _, cx| {
                    cx.stop_propagation();
                    model.ws_fit(&fit, content, cx);
                })),
        )
        .child(
            button("ws-zoom-in", Icon::Plus, "Zoom in").on_click(cx.listener(
                move |model, _, _, cx| {
                    cx.stop_propagation();
                    model.ws_zoom(&more, content, STEP, None, cx);
                },
            )),
        )
}

/// The frame itself. `whole` is over the whole reading, where the wheel alone zooms.
pub(crate) fn lens(
    model: &AppModel,
    id: &SharedString,
    content: Size,
    look: &Look,
    whole: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let mut state = model
        .workspace_v4
        .lenses
        .get(id)
        .cloned()
        .unwrap_or_default();
    state.air = if whole { AIR } else { 0.0 };
    let air = state.air;
    let frame = Rc::clone(&state.frame);
    let measured = state.room().0 > 1.0;
    let (scale, left, top) = state.placed(content);
    if let Look::Picture(picture) = look {
        let size = (content.0 as u32, content.1 as u32);
        model.workspace_v4.pictures.saw(picture, size);
    }
    let picture = match look {
        Look::Picture(picture) => Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(content.0 * scale))
                .h(px(content.1 * scale))
                // The frame is measured as it is first drawn.
                .when(!measured, |picture| picture.opacity(0.0))
                .child(
                    img(Arc::clone(picture))
                        .id(SharedString::from(format!("{id}:img")))
                        .size_full()
                        .rounded(px(if whole { 6.0 } else { 0.0 })),
                ),
        ),
        Look::Painted(_) => None,
    };
    let painter = match look {
        Look::Painted(painter) => Some(Rc::clone(painter)),
        Look::Picture(_) => None,
    };
    let kept = state.at;
    let grabbed = state.grab.is_some();
    let entity = cx.entity().downgrade();
    let new = !model.workspace_v4.lenses.contains_key(id);
    let id = id.clone();
    let selector = id.clone();
    let surface = canvas(
        move |bounds, window, _| {
            if frame.get() != bounds {
                frame.set(bounds);
                window.request_animation_frame();
            }
            window.insert_hitbox(bounds, HitboxBehavior::Normal)
        },
        move |bounds, hitbox, window, cx| {
            let room = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let (scale, left, top) = kept.unwrap_or_else(|| fitted(content, room, air));
            if let Some(painter) = &painter {
                // Over the whole reading a drawing stands on the ground the canvases of the app
                // have, which moves and grows with it.
                if whole {
                    let ground = Camera {
                        x: left,
                        y: top,
                        k: scale,
                    };
                    paint_grid(window, bounds, ground);
                }
                painter(
                    point(bounds.origin.x + px(left), bounds.origin.y + px(top)),
                    scale,
                    window,
                    cx,
                );
            }
            let movable = whole || kept.is_some();
            if movable {
                window.set_cursor_style(
                    if grabbed {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    },
                    &hitbox,
                );
            }
            let act = {
                let entity = entity.clone();
                let id = id.clone();
                move |cx: &mut App, change: &mut dyn FnMut(&mut Lens)| {
                    let _ = entity.update(cx, |model, cx| {
                        change(model.workspace_v4.lenses.entry(id.clone()).or_default());
                        cx.notify();
                    });
                }
            };
            // Before the page takes the wheel to scroll.
            window.on_mouse_event({
                let (act, hitbox) = (act.clone(), hitbox.clone());
                move |event: &ScrollWheelEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture
                        || !(whole || event.modifiers.control)
                        || !hitbox.should_handle_scroll(window)
                    {
                        return;
                    }
                    let delta = event.delta.pixel_delta(px(20.0));
                    let turned = f32::from(if delta.y == px(0.0) { delta.x } else { delta.y });
                    act(cx, &mut |lens| {
                        lens.zoom(content, (turned / 240.0).exp(), Some(event.position))
                    });
                    cx.stop_propagation();
                }
            });
            window.on_mouse_event({
                let (act, hitbox) = (act.clone(), hitbox.clone());
                move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == MouseButton::Left
                        && movable
                        && hitbox.is_hovered(window)
                    {
                        act(cx, &mut |lens| {
                            let (_, left, top) = lens.placed(content);
                            lens.grab = Some((event.position, left, top));
                        });
                    }
                }
            });
            if grabbed {
                window.on_mouse_event({
                    let act = act.clone();
                    move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        act(cx, &mut |lens| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                lens.drag(content, event.position);
                            } else {
                                lens.grab = None;
                            }
                        });
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        act(cx, &mut |lens| lens.grab = None);
                    }
                });
            }
        },
    )
    .absolute()
    .size_full();
    // The first drawing keeps its frame for the next.
    if new {
        let model = cx.entity();
        let (key, first) = (selector.clone(), state);
        cx.defer(move |cx| {
            model.update(cx, |model, _| {
                model.workspace_v4.lenses.entry(key).or_insert(first);
            });
        });
    }
    div()
        .debug_selector(move || selector.to_string())
        .relative()
        .size_full()
        .overflow_hidden()
        .when(whole && picture.is_some(), |frame| frame.child(squares()))
        .children(picture)
        .child(surface)
        .into_any_element()
}

/// The ground of a picture, in squares, so what is see-through in it is told apart.
fn squares() -> impl IntoElement {
    const SIDE: f32 = 9.0;
    canvas(
        |_, _, _| {},
        |bounds, (), window, _| {
            let ink = theme::mix(theme::surface_raised(), theme::bg(), 0.75);
            let across = (f32::from(bounds.size.width) / SIDE).ceil() as usize;
            let down = (f32::from(bounds.size.height) / SIDE).ceil() as usize;
            // They never overlap: one layer draws them all together.
            window.paint_layer(bounds, |window| {
                for row in 0..down {
                    for column in (row % 2..across).step_by(2) {
                        let at = point(
                            bounds.left() + px(column as f32 * SIDE),
                            bounds.top() + px(row as f32 * SIDE),
                        );
                        let square = Bounds::new(at, gpui::size(px(SIDE), px(SIDE)));
                        window.paint_quad(gpui::fill(square, ink));
                    }
                }
            });
        },
    )
    .absolute()
    .size_full()
}

/// A picture that takes the whole reading: its facts, its size and itself.
pub(crate) fn full(
    model: &AppModel,
    id: &SharedString,
    content: Size,
    look: &Look,
    facts: String,
    side: Vec<AnyElement>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    model
        .workspace_v4
        .looking
        .replace(Some((id.clone(), content)));
    div()
        // The keys of what is here answer after a click on it.
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|model, _, window, _| model.shell_focus.focus(window)),
        )
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_shrink_0()
                .h(px(36.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .divider(Side::Bottom)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(facts),
                )
                .children(side)
                .child(controls(model, id, content, cx)),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .child(lens(model, id, content, look, true, cx)),
        )
        .into_any_element()
}

/// What a page shows, opened over the whole reading.
pub(crate) fn stage(
    model: &AppModel,
    doc: &Arc<files::Doc>,
    stage: &Stage,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let (id, content, look, facts) = match stage {
        Stage::Diagram(key, line) => {
            let diagram = Arc::clone(doc.diagrams.get(line)?);
            (
                SharedString::from(format!("ws-stage:{}:{line}", key.id())),
                (diagram.width, diagram.height),
                Look::Painted(super::read_page::diagram_painter(diagram)),
                format!("Diagram · line {line} of {}", key.name()),
            )
        }
        Stage::Picture(page, picture) => {
            let shown = model.workspace_v4.docs.get(picture)?;
            let (w, h) = shown.pixels.unwrap_or((640, 360));
            (
                SharedString::from(format!("ws-stage:{}", picture.id())),
                (w as f32, h as f32),
                Look::Picture(shown.image.clone()?),
                format!("{} · {w} × {h} · in {}", picture.name(), page.name()),
            )
        }
    };
    let back = action("ws-stage-close", Some(Icon::X), "Back to the page", false)
        .on_click(cx.listener(|model, _, _, cx| model.ws_stage(None, cx)));
    Some(
        div()
            .id("ws-stage")
            .debug_selector(|| "ws-stage".into())
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(full(
                model,
                &id,
                content,
                &look,
                facts,
                vec![back.into_any_element()],
                cx,
            ))
            .into_any_element(),
    )
}

/// The button that opens a drawing of a page over the whole reading.
pub(crate) fn enlarge(id: &SharedString, stage: Stage, cx: &mut Context<AppModel>) -> AnyElement {
    action(format!("ws-enlarge:{id}"), Some(Icon::Maximize), "", false)
        .gap(px(0.0))
        .px(px(6.0))
        .tooltip(text_tooltip("Open large"))
        .on_click(cx.listener(move |model, _, _, cx| {
            cx.stop_propagation();
            model.ws_stage(Some(stage.clone()), cx);
        }))
        .into_any_element()
}

/// A mark over a picture that opens large, drawn as the pointer comes.
pub(crate) fn large_hint() -> Div {
    div()
        .absolute()
        .top(px(6.0))
        .right(px(6.0))
        .size(px(24.0))
        .rounded(px(6.0))
        .card_corners()
        .bg(theme::surface())
        .border_1()
        .border_color(theme::border())
        .frame()
        .flex()
        .items_center()
        .justify_center()
        .child(icon(Icon::Maximize, px(12.0), theme::text_muted()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zoom_keeps_what_is_under_the_pointer() {
        let content = (400.0, 200.0);
        let room = (800.0, 600.0);
        let fit = fitted(content, room, 0.0);
        assert_eq!(fit, (1.0, 200.0, 200.0));
        let pointer = (300.0, 250.0);
        let before = ((pointer.0 - fit.1) / fit.0, (pointer.1 - fit.2) / fit.0);
        let next = zoomed(fit, 3.0, pointer);
        let after = ((pointer.0 - next.1) / next.0, (pointer.1 - next.2) / next.0);
        assert!((before.0 - after.0).abs() < 0.01 && (before.1 - after.1).abs() < 0.01);
        // Larger than the frame, it shrinks to fit; it never grows past its own size alone.
        assert_eq!(fitted((1_600.0, 600.0), room, 0.0).0, 0.5);
        // With room around it, it keeps it.
        assert_eq!(fitted((1_600.0, 600.0), room, 20.0), (0.475, 20.0, 157.5));
        assert_eq!(zoomed(fit, 1_000.0, pointer).0, MOST);
        assert_eq!(zoomed(fit, 0.000_1, pointer).0, LEAST);
    }

    #[test]
    fn a_drag_never_loses_the_picture() {
        let content = (400.0, 200.0);
        let room = (800.0, 600.0);
        let (_, left, top) = in_sight((1.0, 5_000.0, -5_000.0), content, room);
        assert_eq!((left, top), (800.0 - IN_SIGHT, IN_SIGHT - 200.0));
    }
}
