//! PDF read in the app, page after page, drawn by the renderer of Windows (`ikore-media`). Only
//! the pages near the one in sight are kept as pictures.

use crate::appearance::geometry::{Side, Surface};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, ListAlignment, ListOffset, ListState, RenderImage, Task, Window, div, img,
    list, prelude::*, px,
};
use ikore_media::Document;

use super::view_bars::action;
use super::{FileKey, files};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::text_tooltip;

/// Pages kept drawn on each side of the ones in sight.
const NEAR: usize = 2;
/// How far past the view the list draws.
const PAST: f32 = 400.0;
const ROOM: f32 = 16.0;
const WIDEST: f32 = 900.0;

pub(crate) struct Pdf {
    pub(crate) key: FileKey,
    revision: String,
    pub(crate) document: Option<Arc<Document>>,
    pub(crate) error: Option<String>,
    /// Drawn pages, and how many pixels wide.
    pub(crate) pages: HashMap<usize, (u32, Arc<RenderImage>)>,
    asked: HashSet<usize>,
    /// Pages the renderer refused, which are not asked for again.
    refused: HashSet<usize>,
    /// Pages the view holds at most, at the size they have now.
    in_sight: usize,
    list: ListState,
    zoom: f32,
    _open: Task<()>,
}

impl Pdf {
    /// Whether a page is to be drawn `width` pixels wide, which is then on its way.
    fn wants(&mut self, at: usize, width: u32) -> bool {
        let drawn = self.pages.get(&at).is_some_and(|(wide, _)| *wide == width);
        !drawn && !self.refused.contains(&at) && self.asked.insert(at)
    }

    /// Keeps a page that was drawn, with `first` the one at the top of the view. Gives back the
    /// pictures that are not needed any more. None of the pages in sight is among them: it
    /// would be asked for again at once, and again.
    fn keep(
        &mut self,
        at: usize,
        width: u32,
        page: Option<Arc<RenderImage>>,
        first: usize,
    ) -> Vec<Arc<RenderImage>> {
        self.asked.remove(&at);
        let mut gone = Vec::new();
        match page {
            Some(page) => gone.extend(self.pages.insert(at, (width, page))),
            None => {
                self.refused.insert(at);
            }
        }
        let near = first.saturating_sub(NEAR)..=first + self.in_sight + NEAR;
        let far: Vec<usize> = self
            .pages
            .keys()
            .copied()
            .filter(|page| !near.contains(page))
            .collect();
        gone.extend(far.iter().filter_map(|page| self.pages.remove(page)));
        gone.into_iter().map(|(_, page)| page).collect()
    }
}

/// Pages a view this tall holds at most, with what the list draws around it.
fn in_sight(view: f32, shortest: f32) -> usize {
    ((view + PAST * 2.0) / (shortest + ROOM).max(1.0)).ceil() as usize + 1
}

/// A page as the renderer takes it, from its PNG.
fn picture(png: &[u8]) -> Option<Arc<RenderImage>> {
    let mut page = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    for pixel in page.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(page)])))
}

impl AppModel {
    pub(crate) fn ws_pdf_open(&mut self, doc: &files::Doc, cx: &mut Context<Self>) {
        if self
            .workspace_v4
            .pdf
            .as_ref()
            .is_some_and(|pdf| pdf.key == doc.key && pdf.revision == doc.revision)
        {
            return;
        }
        self.ws_pdf_close(cx);
        let source = self.ws_source_of(doc, cx);
        let open = cx.spawn(async move |this, cx| {
            let opened = match source {
                Ok(source) => {
                    cx.background_executor()
                        .spawn(async move { Document::open(&source) })
                        .await
                }
                Err(why) => Err(why),
            };
            let _ = this.update(cx, |model, cx| {
                let Some(pdf) = &mut model.workspace_v4.pdf else {
                    return;
                };
                match opened {
                    Ok(document) => {
                        pdf.list.reset(document.pages().len());
                        pdf.document = Some(Arc::new(document));
                    }
                    Err(why) => pdf.error = Some(why),
                }
                cx.notify();
            });
        });
        self.workspace_v4.pdf = Some(Pdf {
            key: doc.key.clone(),
            revision: doc.revision.clone(),
            document: None,
            error: None,
            pages: HashMap::new(),
            asked: HashSet::new(),
            refused: HashSet::new(),
            in_sight: 1,
            list: ListState::new(0, ListAlignment::Top, px(PAST)),
            zoom: 1.0,
            _open: open,
        });
    }

    pub(crate) fn ws_pdf_close(&mut self, cx: &mut Context<Self>) {
        if let Some(pdf) = self.workspace_v4.pdf.take() {
            let pages: Vec<_> = pdf.pages.into_values().map(|(_, page)| page).collect();
            cx.defer(move |cx| {
                for page in pages {
                    cx.drop_image(page, None);
                }
            });
        }
    }

    /// Asks for a page `width` pixels wide, and lets go of the ones far from it.
    fn ws_pdf_page(&mut self, at: usize, width: u32, cx: &mut Context<Self>) {
        let Some(pdf) = &mut self.workspace_v4.pdf else {
            return;
        };
        let Some(document) = pdf.document.clone() else {
            return;
        };
        if !pdf.wants(at, width) {
            return;
        }
        let of = (pdf.key.clone(), pdf.revision.clone());
        cx.spawn(async move |this, cx| {
            let page = cx
                .background_executor()
                .spawn(async move { document.page(at, width).ok().and_then(|png| picture(&png)) })
                .await;
            let _ = this.update(cx, |model, cx| {
                let Some(pdf) = &mut model.workspace_v4.pdf else {
                    return;
                };
                // The file changed, or another took its place, while this was drawn.
                if (&pdf.key, &pdf.revision) != (&of.0, &of.1) {
                    return;
                }
                let first = pdf.list.logical_scroll_top().item_ix;
                for page in pdf.keep(at, width, page, first) {
                    cx.drop_image(page, None);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn ws_pdf_zoom(&mut self, factor: Option<f32>, cx: &mut Context<Self>) {
        if let Some(pdf) = &mut self.workspace_v4.pdf {
            let top = pdf.list.logical_scroll_top();
            pdf.zoom = factor.map_or(1.0, |factor| (pdf.zoom * factor).clamp(0.4, 4.0));
            pdf.list.reset(pdf.list.item_count());
            pdf.list.scroll_to(ListOffset {
                item_ix: top.item_ix,
                offset_in_item: px(0.0),
            });
            cx.notify();
        }
    }

    pub(crate) fn ws_pdf_turn(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(pdf) = &mut self.workspace_v4.pdf {
            let at = pdf.list.logical_scroll_top().item_ix;
            let last = pdf.list.item_count().saturating_sub(1);
            pdf.list.scroll_to(ListOffset {
                item_ix: if forward {
                    (at + 1).min(last)
                } else {
                    at.saturating_sub(1)
                },
                offset_in_item: px(0.0),
            });
            cx.notify();
        }
    }
}

pub(crate) fn pages(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    model.ws_pdf_open(doc, cx);
    let Some(pdf) = &model.workspace_v4.pdf else {
        return div().into_any_element();
    };
    if let Some(why) = pdf.error.clone() {
        return super::read_other::card_because(model, doc, Some(why), cx);
    }
    let Some(document) = pdf.document.clone() else {
        return super::read_code::empty("Reading the document…");
    };
    let count = document.pages().len();
    let here = pdf.list.logical_scroll_top().item_ix.min(count.max(1) - 1);
    let zoom = pdf.zoom;
    let state = pdf.list.clone();
    let column = model.workspace_v4.page_width.get();
    let base = if column > 0.0 {
        (column - ROOM * 2.0).clamp(120.0, WIDEST)
    } else {
        WIDEST
    };
    let width = base * zoom;
    let pixels = (width * window.scale_factor()).round() as u32;
    let shortest = document
        .pages()
        .iter()
        .map(|(w, h)| width * h / w)
        .fold(f32::MAX, f32::min);
    let tall = f32::from(pdf.list.viewport_bounds().size.height);
    if let Some(pdf) = &mut model.workspace_v4.pdf {
        pdf.in_sight = in_sight(tall, shortest);
    }
    let button = |id: &'static str, glyph: Icon, words: &'static str| {
        action(id, Some(glyph), "", false)
            .gap(px(0.0))
            .px(px(6.0))
            .tooltip(text_tooltip(words))
    };
    let bar = div()
        .flex_shrink_0()
        .h(px(32.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .gap(px(4.0))
        .divider(Side::Bottom)
        .child(
            div()
                .flex_1()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(format!(
                    "Page {} of {count} · {}",
                    here + 1,
                    files::size_words(doc.size)
                )),
        )
        .child(
            button("ws-pdf-before", Icon::ChevronUp, "Page before")
                .on_click(cx.listener(|model, _, _, cx| model.ws_pdf_turn(false, cx))),
        )
        .child(
            button("ws-pdf-next", Icon::ChevronDown, "Next page")
                .on_click(cx.listener(|model, _, _, cx| model.ws_pdf_turn(true, cx))),
        )
        .child(
            button("ws-pdf-less", Icon::Minus, "Zoom out")
                .on_click(cx.listener(|model, _, _, cx| model.ws_pdf_zoom(Some(0.8), cx))),
        )
        .child(
            action("ws-pdf-fit", None, format!("{:.0}%", zoom * 100.0), false)
                .min_w(px(42.0))
                .px(px(4.0))
                .justify_center()
                .tooltip(text_tooltip("Fit"))
                .on_click(cx.listener(|model, _, _, cx| model.ws_pdf_zoom(None, cx))),
        )
        .child(
            button("ws-pdf-more", Icon::Plus, "Zoom in")
                .on_click(cx.listener(|model, _, _, cx| model.ws_pdf_zoom(Some(1.25), cx))),
        );
    let shapes = Arc::clone(&document);
    let sheet = list(
        state,
        cx.processor(move |model, at: usize, _, cx| {
            let (w, h) = shapes.pages().get(at).copied().unwrap_or((210.0, 297.0));
            let height = width * h / w;
            model.ws_pdf_page(at, pixels, cx);
            let pdf = model.workspace_v4.pdf.as_ref();
            let drawn = pdf
                .and_then(|pdf| pdf.pages.get(&at))
                .map(|(_, page)| Arc::clone(page));
            let refused = pdf.is_some_and(|pdf| pdf.refused.contains(&at));
            div()
                .w_full()
                .flex()
                .justify_center()
                .pt(px(ROOM))
                .when(at + 1 == shapes.pages().len(), |page| {
                    page.pb(px(ROOM * 2.0))
                })
                .child(
                    div()
                        .debug_selector(move || format!("ws-pdf-page:{at}"))
                        .w(px(width))
                        .h(px(height))
                        .rounded(px(4.0))
                        .overflow_hidden()
                        // Paper is white in any theme.
                        .bg(gpui::white())
                        .shadow(theme::floating_shadow())
                        .map(|page| match drawn {
                            Some(drawn) => page.child(img(drawn).w(px(width)).h(px(height))),
                            None => page
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.0))
                                .text_color(gpui::black().opacity(0.4))
                                .child(if refused {
                                    format!("Page {} could not be drawn.", at + 1)
                                } else {
                                    (at + 1).to_string()
                                }),
                        }),
                )
                .into_any_element()
        }),
    )
    .size_full();
    let wide = (width + ROOM * 2.0).max(column);
    div()
        .id("ws-pdf")
        .debug_selector(|| "ws-pdf".into())
        // The keys of what is here answer after a click on it.
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|model, _, window, _| model.shell_focus.focus(window)),
        )
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(bar)
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .bg(theme::bg())
                .child(super::read_page::measure_column(model))
                .child(
                    div()
                        .id("ws-pdf-across")
                        .size_full()
                        .overflow_x_scroll()
                        .child(div().w(px(wide)).h_full().child(sheet)),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> Pdf {
        Pdf {
            key: FileKey::project("a.pdf"),
            revision: "1".into(),
            document: None,
            error: None,
            pages: HashMap::new(),
            asked: HashSet::new(),
            refused: HashSet::new(),
            in_sight: 1,
            list: ListState::new(0, ListAlignment::Top, px(PAST)),
            zoom: 1.0,
            _open: Task::ready(()),
        }
    }

    fn drawn() -> Option<Arc<RenderImage>> {
        super::super::media::picture(1, 1, vec![0; 4])
    }

    /// Small pages fill the view with more than a few: none in sight is let go, or it would be
    /// drawn for ever.
    #[test]
    fn a_page_in_sight_is_drawn_once() {
        let mut pdf = document();
        // Slides of 131 px in a view of 600.
        pdf.in_sight = in_sight(600.0, 131.0);
        for turn in 0..2 {
            for at in 3..13 {
                assert_eq!(pdf.wants(at, 400), turn == 0, "page {at}, turn {turn}");
                if turn == 0 {
                    assert!(pdf.keep(at, 400, drawn(), 3).is_empty());
                }
            }
        }
        // Another size asks again, and the pages left behind are given back.
        assert!(pdf.wants(3, 800));
        assert!(!pdf.wants(3, 800), "it is on its way");
        assert_eq!(pdf.keep(3, 800, drawn(), 3).len(), 1);
        pdf.in_sight = 2;
        assert!(pdf.wants(60, 800));
        assert_eq!(pdf.keep(60, 800, drawn(), 60).len(), 10);
        assert_eq!(pdf.pages.len(), 1);
    }

    #[test]
    fn a_page_that_cannot_be_drawn_is_not_asked_again() {
        let mut pdf = document();
        assert!(pdf.wants(0, 400));
        assert!(pdf.keep(0, 400, None, 0).is_empty());
        assert!(!pdf.wants(0, 400));
        assert!(!pdf.wants(0, 800));
    }
}
