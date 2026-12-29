//! The pictures drawn lately. GPUI keeps every picture it ever decoded, in memory and on the
//! graphics card, for as long as the app is open; here the ones seen longest ago are given back
//! once all of them weigh too much. One that is seen again is decoded again.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

use gpui::{Context, Window};

use crate::app_model::AppModel;

/// Pixels kept in all: about 190 MB, a dozen screens or two photographs.
const KEPT: u64 = 48_000_000;

#[derive(Default)]
pub(crate) struct Pictures(RefCell<Vec<Seen>>);

struct Seen {
    picture: Arc<gpui::Image>,
    pixels: u64,
    at: Instant,
}

impl Pictures {
    /// It is drawn in this frame.
    pub(crate) fn saw(&self, picture: &Arc<gpui::Image>, (width, height): (u32, u32)) {
        let mut seen = self.0.borrow_mut();
        seen.retain(|each| each.picture.id() != picture.id());
        seen.push(Seen {
            picture: Arc::clone(picture),
            pixels: u64::from(width) * u64::from(height),
            at: Instant::now(),
        });
    }

    fn weight(&self) -> u64 {
        self.0.borrow().iter().map(|each| each.pixels).sum()
    }

    /// The ones to give back, the oldest first, among those not drawn since `frame` began.
    fn leave(&self, frame: Instant) -> Vec<Arc<gpui::Image>> {
        let mut weight = self.weight();
        let mut seen = self.0.borrow_mut();
        let mut out = Vec::new();
        while weight > KEPT && seen.first().is_some_and(|each| each.at < frame) {
            let each = seen.remove(0);
            weight -= each.pixels;
            out.push(each.picture);
        }
        out
    }
}

impl AppModel {
    /// Called as a frame begins: gives back what is too much once it is drawn, when it is known
    /// what it shows.
    pub(crate) fn ws_weigh_pictures(&self, window: &Window, cx: &mut Context<Self>) {
        if self.workspace_v4.pictures.weight() <= KEPT {
            return;
        }
        let frame = Instant::now();
        let model = cx.entity();
        window.defer(cx, move |window, cx| {
            let gone = model.read(cx).workspace_v4.pictures.leave(frame);
            for picture in gone {
                if let Some(drawn) = Arc::clone(&picture).get_render_image(window, cx) {
                    cx.drop_image(drawn, Some(window));
                }
                picture.remove_asset(cx);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_seen_longest_ago_leave_first_and_never_the_ones_in_sight() {
        let pictures = Pictures::default();
        let photo = |name: &str| {
            Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                name.as_bytes().to_vec(),
            ))
        };
        let (a, b, c) = (photo("a"), photo("b"), photo("c"));
        let size = (5_000, 4_000);
        for each in [&a, &b, &a] {
            pictures.saw(each, size);
        }
        assert_eq!(pictures.weight(), 40_000_000, "each counts once");
        assert!(pictures.leave(Instant::now()).is_empty());
        let frame = Instant::now();
        pictures.saw(&c, size);
        let gone = pictures.leave(frame);
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].id(), b.id(), "it was seen before the others");
        // A page of many photographs keeps them all while it is in sight.
        let frame = Instant::now();
        for name in ["d", "e", "f", "g"] {
            pictures.saw(&photo(name), size);
        }
        assert_eq!(pictures.leave(frame).len(), 2);
        assert_eq!(pictures.weight(), 80_000_000);
    }
}
