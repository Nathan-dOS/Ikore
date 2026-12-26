//! Every live icon at eleven instants, painted by the window itself. For the captures only: a still
//! capture of the rail shows nothing of its movement.

use gpui::{AnyElement, canvas, div, prelude::*, px};

use super::{LiveIcon, Mat};
use crate::theme;

const STEPS: usize = 10;
const CELL: f32 = 78.0;
const ROWS: usize = 14;
/// The icons of the rail come first in [`LiveIcon::ALL`].
const RAIL: usize = 13;

/// `around` shows the icons around the rail instead of the ones on it.
pub(crate) fn sheet(height: f32, around: bool) -> AnyElement {
    let row = ((height - 48.0) / ROWS as f32).min(60.0);
    let side = (row * 0.62).floor();
    let (rail, others) = LiveIcon::ALL.split_at(RAIL);
    let icons = if around { others } else { rail };
    let column = |icons: &[LiveIcon]| {
        div().flex().flex_col().children(icons.iter().map(|icon| {
            let icon = *icon;
            div()
                .h(px(row))
                .flex()
                .items_center()
                .child(
                    div()
                        .w(px(104.0))
                        .text_size(px(12.0))
                        .text_color(theme::text_muted())
                        .child(icon.scene().slug),
                )
                .children((0..=STEPS).map(|step| {
                    let t = icon.scene().duration_ms * step as f32 / STEPS as f32;
                    div().w(px(CELL)).child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, cx| {
                                super::paint(
                                    icon,
                                    bounds,
                                    Some(t),
                                    Mat::UNIT,
                                    theme::text(),
                                    window,
                                    cx,
                                );
                            },
                        )
                        .size(px(side)),
                    )
                }))
        }))
    };
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(theme::canvas())
        .p(px(24.0))
        .flex()
        .gap(px(40.0))
        .child(column(icons))
        .into_any_element()
}
