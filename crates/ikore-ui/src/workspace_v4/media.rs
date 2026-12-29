//! Recordings and videos, played where they are read (`ikore-media`). Sound goes on while other
//! files are read, with its tab open; a video waits when it is left. One plays at a time.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    AnyElement, Bounds, Context, Div, DragMoveEvent, Empty, MouseButton, MouseDownEvent, ObjectFit,
    Pixels, RenderImage, Task, Window, canvas, div, img, prelude::*, px,
};
use ikore_media::{Player, Source, State};
use tokio::sync::Notify;

use super::view_bars::action;
use super::{FileKey, Root, files};
use crate::app_model::{AppModel, AppView};
use crate::appearance::geometry::Surface;
use crate::icons::Icon;
use crate::theme;
use crate::widgets::{icon, text_tooltip};

/// Stretches of the wave of a recording.
const WAVE: usize = 180;
const RATES: [f32; 6] = [1.0, 1.25, 1.5, 2.0, 0.5, 0.75];
const FIRST_VOLUME: f32 = 0.7;
/// One press of an arrow.
const STEP: Duration = Duration::from_secs(5);

/// What is playing, or could.
pub(crate) struct Playing {
    pub(crate) key: FileKey,
    revision: String,
    pub(crate) video: bool,
    player: Option<Arc<Player>>,
    pub(crate) state: State,
    pub(crate) error: Option<String>,
    pub(crate) picture: Option<Arc<RenderImage>>,
    pub(crate) wave: Option<Arc<Vec<f32>>>,
    rate: usize,
    repeat: bool,
    stop: Arc<AtomicBool>,
    wake: Arc<Notify>,
    _task: Task<()>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// The thumb of a slider being dragged.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slide {
    Seek,
    Volume,
}

/// Rows of BGRA as the renderer takes them.
pub(crate) fn picture(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

pub(crate) fn time_words(time: Duration) -> String {
    let seconds = time.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

impl AppModel {
    /// Where the bytes of a file that is not text come from: the disk, or what was read of it.
    pub(crate) fn ws_source_of(
        &self,
        doc: &files::Doc,
        cx: &Context<Self>,
    ) -> Result<Source, String> {
        let elsewhere = self.workspace_v4.view_branch.is_some() && doc.key.root == Root::Project;
        let on_disk = self
            .ws_root(cx)
            .zip(self.workspace_v4.backend.clone())
            .filter(|_| !elsewhere)
            .and_then(|(root, backend)| backend.externally(root, doc.key.clone()));
        match on_disk {
            Some(path) => Ok(Source::File(path)),
            None if doc.truncated => Err("Too large to read from another branch".into()),
            None => Ok(Source::Memory {
                bytes: Arc::clone(&doc.bytes),
                name: doc.key.name().to_owned(),
            }),
        }
    }

    /// Opens the file in the player, unless it is there already.
    pub(crate) fn ws_media_open(&mut self, doc: &files::Doc, cx: &mut Context<Self>) {
        if self
            .workspace_v4
            .media
            .as_ref()
            .is_some_and(|media| media.key == doc.key && media.revision == doc.revision)
        {
            return;
        }
        self.ws_media_close(cx);
        let source = self.ws_source_of(doc, cx);
        let video = doc.kind == files::Kind::Video;
        let wake = Arc::new(Notify::new());
        let stop = Arc::new(AtomicBool::new(false));
        let volume = self.workspace_v4.volume.unwrap_or(FIRST_VOLUME);
        let task = cx.spawn({
            let (wake, stop) = (Arc::clone(&wake), Arc::clone(&stop));
            async move |this, cx| {
                let opened = match source.clone() {
                    Ok(source) => {
                        let waker = Arc::clone(&wake);
                        cx.background_executor()
                            .spawn(async move { Player::open(source, move || waker.notify_one()) })
                            .await
                            .map(Arc::new)
                    }
                    Err(why) => Err(why),
                };
                let player = match opened {
                    Ok(player) => player,
                    Err(why) => {
                        let _ = this.update(cx, |model, cx| {
                            if let Some(media) = &mut model.workspace_v4.media {
                                media.error = Some(why);
                                cx.notify();
                            }
                        });
                        return;
                    }
                };
                player.volume(volume);
                let _ = this.update(cx, |model, cx| {
                    if let Some(media) = &mut model.workspace_v4.media {
                        media.player = Some(Arc::clone(&player));
                        cx.notify();
                    }
                });
                if !video && let Ok(source) = source {
                    let own = Arc::clone(&stop);
                    let wave = cx
                        .background_executor()
                        .spawn(async move { ikore_media::peaks(&source, WAVE, &stop) });
                    let this = this.clone();
                    cx.spawn(async move |cx| {
                        let wave = wave.await.unwrap_or_default();
                        let _ = this.update(cx, |model, cx| {
                            // Another recording may have taken its place meanwhile.
                            let media = model.workspace_v4.media.as_mut();
                            if let Some(media) =
                                media.filter(|media| Arc::ptr_eq(&media.stop, &own))
                            {
                                media.wave = Some(Arc::new(wave));
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                loop {
                    let Ok(playing) = this.update(cx, |model, cx| model.ws_media_beat(cx)) else {
                        return;
                    };
                    if playing {
                        // The clock of a recording; the pictures of a video come by themselves.
                        let tick = cx
                            .background_executor()
                            .timer(Duration::from_millis(if video { 200 } else { 80 }));
                        tokio::select! {
                            () = wake.notified() => {}
                            () = tick => {}
                        }
                    } else {
                        wake.notified().await;
                    }
                }
            }
        });
        // A test proves what the screen does; the player has its own, over real files.
        let task = if cfg!(test) { Task::ready(()) } else { task };
        self.workspace_v4.media = Some(Playing {
            key: doc.key.clone(),
            revision: doc.revision.clone(),
            video,
            player: None,
            state: State::default(),
            error: None,
            picture: None,
            wave: None,
            rate: 0,
            repeat: false,
            stop,
            wake,
            _task: task,
        });
    }

    /// Lets the player go, and the picture it left on the graphics card.
    pub(crate) fn ws_media_close(&mut self, cx: &mut Context<Self>) {
        if let Some(mut media) = self.workspace_v4.media.take()
            && let Some(picture) = media.picture.take()
        {
            cx.defer(move |cx| cx.drop_image(picture, None));
        }
    }

    /// Takes what the player has now. Whether it is playing.
    fn ws_media_beat(&mut self, cx: &mut Context<Self>) -> bool {
        let away = self.active_view() != AppView::Workspace;
        let current = self.workspace_v4.current.clone();
        let Some(media) = &mut self.workspace_v4.media else {
            return false;
        };
        let Some(player) = media.player.clone() else {
            return false;
        };
        let state = player.state();
        if state.playing && (away || (media.video && current.as_ref() != Some(&media.key))) {
            player.pause();
        }
        let mut changed = state != media.state;
        if let Some(error) = &state.error {
            media.error = Some(error.clone());
        }
        media.state = state;
        if let Some(frame) = player.frame()
            && let Some(next) = picture(frame.width, frame.height, frame.bgra)
        {
            if let Some(before) = media.picture.replace(next) {
                cx.drop_image(before, None);
            }
            changed = true;
        }
        if changed && !away {
            cx.notify();
        }
        media.state.playing
    }

    fn ws_media_with(&mut self, act: impl FnOnce(&mut Playing, &Player), cx: &mut Context<Self>) {
        if let Some(media) = &mut self.workspace_v4.media
            && let Some(player) = media.player.clone()
        {
            act(media, &player);
            media.wake.notify_one();
            cx.notify();
        }
    }

    pub(crate) fn ws_play(&mut self, cx: &mut Context<Self>) {
        self.ws_media_with(
            |media, player| {
                if player.state().playing {
                    player.pause();
                } else {
                    player.play();
                }
                media.state.playing = !media.state.playing;
            },
            cx,
        );
    }

    pub(crate) fn ws_media_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.ws_media_with(
            |media, player| {
                let state = player.state();
                let to = if forward {
                    (state.position + STEP).min(state.length)
                } else {
                    state.position.saturating_sub(STEP)
                };
                player.seek(to);
                media.state.position = to;
            },
            cx,
        );
    }

    fn ws_slide(&mut self, slide: Slide, part: f32, cx: &mut Context<Self>) {
        let part = part.clamp(0.0, 1.0);
        match slide {
            Slide::Seek => self.ws_media_with(
                |media, player| {
                    let to = media.state.length.mul_f32(part);
                    player.seek(to);
                    media.state.position = to;
                    media.state.ended = false;
                },
                cx,
            ),
            Slide::Volume => {
                self.workspace_v4.volume = Some(part);
                self.ws_media_with(|_, player| player.volume(part), cx);
            }
        }
    }

    pub(crate) fn ws_media_louder(&mut self, by: f32, cx: &mut Context<Self>) {
        let volume = self.workspace_v4.volume.unwrap_or(FIRST_VOLUME);
        self.ws_slide(Slide::Volume, volume + by, cx);
    }

    pub(crate) fn ws_media_mute(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.workspace_v4;
        let volume = state.volume.unwrap_or(FIRST_VOLUME);
        let next = if volume > 0.0 {
            state.muted_from = Some(volume);
            0.0
        } else {
            state.muted_from.take().unwrap_or(FIRST_VOLUME)
        };
        self.ws_slide(Slide::Volume, next, cx);
    }

    fn ws_media_rate(&mut self, cx: &mut Context<Self>) {
        self.ws_media_with(
            |media, player| {
                media.rate = (media.rate + 1) % RATES.len();
                player.rate(RATES[media.rate]);
            },
            cx,
        );
    }

    fn ws_media_repeat(&mut self, cx: &mut Context<Self>) {
        self.ws_media_with(
            |media, player| {
                media.repeat = !media.repeat;
                player.repeat(media.repeat);
            },
            cx,
        );
    }
}

/// A line that is clicked or dragged along; `drawn` is what it looks like.
fn slider(
    id: &'static str,
    slide: Slide,
    drawn: impl IntoElement,
    cx: &mut Context<AppModel>,
) -> gpui::Stateful<Div> {
    let place: Rc<Cell<Bounds<Pixels>>> = Rc::default();
    let measured = Rc::clone(&place);
    div()
        .id(id)
        .debug_selector(move || id.into())
        .relative()
        .cursor_pointer()
        .child(
            canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(drawn)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |model, event: &MouseDownEvent, _, cx| {
                let bounds = place.get();
                let part = (event.position.x - bounds.left()) / bounds.size.width.max(px(1.0));
                model.ws_slide(slide, part, cx);
            }),
        )
        .on_drag(slide, |_, _, _, cx| cx.new(|_| Empty))
        .on_drag_move(
            cx.listener(move |model, event: &DragMoveEvent<Slide>, _, cx| {
                if *event.drag(cx) == slide {
                    let bounds = event.bounds;
                    let part =
                        (event.event.position.x - bounds.left()) / bounds.size.width.max(px(1.0));
                    model.ws_slide(slide, part, cx);
                }
            }),
        )
}

fn track(part: f32) -> Div {
    div().h(px(18.0)).w_full().flex().items_center().child(
        div()
            .relative()
            .h(px(4.0))
            .w_full()
            .rounded_full()
            .track(theme::surface_raised())
            .child(
                div()
                    .h_full()
                    .w(gpui::relative(part))
                    .rounded_full()
                    .bg(theme::accent()),
            )
            .child(
                div()
                    .absolute()
                    .top(px(-3.0))
                    .left(gpui::relative(part))
                    .ml(px(-5.0))
                    .size(px(10.0))
                    .rounded_full()
                    .bg(theme::text()),
            ),
    )
}

fn played(state: &State) -> f32 {
    if state.length.is_zero() {
        0.0
    } else {
        (state.position.as_secs_f32() / state.length.as_secs_f32()).clamp(0.0, 1.0)
    }
}

/// Play, the time, where it is, how loud and how fast.
fn controls(
    model: &AppModel,
    media: &Playing,
    seek: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let volume = model.workspace_v4.volume.unwrap_or(FIRST_VOLUME);
    let glyph = |id: &'static str, glyph: Icon, words: &'static str, on: bool| {
        action(id, Some(glyph), "", on)
            .gap(px(0.0))
            .px(px(6.0))
            .tooltip(text_tooltip(words))
    };
    let rate = RATES[media.rate];
    div()
        .flex_shrink_0()
        .h(px(44.0))
        // Under a recording the keys stand on the edges of its wave.
        .when(seek, |keys| keys.px(px(14.0)))
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .id("ws-play")
                .debug_selector(|| "ws-play".into())
                .size(px(28.0))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(theme::accent_soft())
                .cursor_pointer()
                .hover(|b| b.bg(theme::surface_hover()))
                .tooltip(text_tooltip(if media.state.playing {
                    "Pause"
                } else {
                    "Play"
                }))
                .on_click(cx.listener(|model, _, _, cx| model.ws_play(cx)))
                .child(icon(
                    if media.state.playing {
                        Icon::Pause
                    } else {
                        Icon::Play
                    },
                    px(13.0),
                    theme::accent(),
                )),
        )
        .child(
            div()
                .flex_shrink_0()
                .font_family(theme::code_font())
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .child(format!(
                    "{} / {}",
                    time_words(media.state.position),
                    time_words(media.state.length)
                )),
        )
        .child(if seek {
            slider("ws-seek", Slide::Seek, track(played(&media.state)), cx)
                .flex_1()
                .min_w(px(60.0))
                .into_any_element()
        } else {
            div().flex_1().into_any_element()
        })
        .child(
            glyph(
                "ws-mute",
                if volume > 0.0 {
                    Icon::Volume
                } else {
                    Icon::VolumeOff
                },
                if volume > 0.0 { "Mute" } else { "Sound on" },
                false,
            )
            .on_click(cx.listener(|model, _, _, cx| model.ws_media_mute(cx))),
        )
        .child(
            slider("ws-volume", Slide::Volume, track(volume), cx)
                .w(px(64.0))
                .flex_shrink_0(),
        )
        .child(
            action("ws-rate", None, format!("{rate}×"), rate != 1.0)
                .min_w(px(40.0))
                .justify_center()
                .tooltip(text_tooltip("How fast it plays"))
                .on_click(cx.listener(|model, _, _, cx| model.ws_media_rate(cx))),
        )
        .child(
            glyph("ws-repeat", Icon::Repeat, "Repeat", media.repeat)
                .on_click(cx.listener(|model, _, _, cx| model.ws_media_repeat(cx))),
        )
        .into_any_element()
}

/// The wave of a recording: what was heard in colour, the rest waiting.
fn wave(media: &Playing) -> AnyElement {
    let part = played(&media.state);
    let bars = media.wave.clone();
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let flat = Vec::new();
            let bars = bars.as_deref().unwrap_or(&flat);
            let count = if bars.is_empty() { WAVE } else { bars.len() };
            let step = f32::from(bounds.size.width) / count as f32;
            let tall = f32::from(bounds.size.height);
            for at in 0..count {
                // Without a wave yet, a quiet line holds its place.
                let peak = bars.get(at).copied().unwrap_or(0.0);
                let height = (peak * tall).max(2.0);
                let here = (at as f32 + 0.5) / count as f32;
                let bar = Bounds::new(
                    gpui::point(
                        bounds.left() + px(at as f32 * step + step * 0.2),
                        bounds.top() + px((tall - height) / 2.0),
                    ),
                    gpui::size(px((step * 0.6).max(1.0)), px(height)),
                );
                let ink = if here <= part {
                    theme::accent()
                } else {
                    theme::border_strong()
                };
                window.paint_quad(gpui::fill(bar, ink).corner_radii(px(1.5)));
            }
        },
    )
    .h(px(110.0))
    .w_full()
    .into_any_element()
}

/// A recording or a video, or why it does not play here.
pub(crate) fn player(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    model.ws_media_open(doc, cx);
    let Some(media) = &model.workspace_v4.media else {
        return Empty.into_any_element();
    };
    if let Some(why) = media.error.clone() {
        return super::read_other::card_because(model, doc, Some(why), cx);
    }
    let frame = div()
        .id("ws-media")
        .debug_selector(|| "ws-media".into())
        // The keys of what is here answer after a click on it.
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|model, _, window, _| model.shell_focus.focus(window)),
        )
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col();
    if media.video {
        let scale = window.scale_factor();
        let player = media.player.clone();
        let paused = !media.state.playing && media.state.opened;
        return frame
            .child(
                div()
                    .id("ws-video")
                    .debug_selector(|| "ws-video".into())
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .m(px(12.0))
                    .rounded(px(10.0))
                    .card_corners()
                    .overflow_hidden()
                    .bg(theme::canvas())
                    .cursor_pointer()
                    .on_click(cx.listener(|model, _, _, cx| model.ws_play(cx)))
                    .child(
                        // No larger a picture is taken than the one shown.
                        canvas(
                            move |bounds, _, _| {
                                if let Some(player) = &player {
                                    player.room(
                                        (f32::from(bounds.size.width) * scale) as u32,
                                        (f32::from(bounds.size.height) * scale) as u32,
                                    );
                                }
                            },
                            |_, (), _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(media.picture.clone().map(|picture| {
                        img(picture)
                            .absolute()
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                    }))
                    .when(paused, |frame| {
                        frame.child(
                            div()
                                .absolute()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .size(px(56.0))
                                        .rounded_full()
                                        .bg(gpui::Hsla::from(theme::surface()).opacity(0.82))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(Icon::Play, px(22.0), theme::text())),
                                ),
                        )
                    }),
            )
            .child(controls(model, media, true, cx))
            .into_any_element();
    }
    let facts = [
        Some(files::size_words(doc.size)),
        (!media.state.length.is_zero()).then(|| time_words(media.state.length)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    frame
        .items_center()
        .justify_center()
        .child(
            div()
                .w_full()
                .max_w(px(760.0))
                .px(px(28.0))
                .flex()
                .flex_col()
                .gap(px(18.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(14.0))
                        .child(
                            div()
                                .size(px(48.0))
                                .flex_shrink_0()
                                .rounded(px(12.0))
                                .card_corners()
                                .bg(theme::accent_soft())
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(Icon::Music, px(22.0), theme::accent())),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(17.0))
                                        .font_weight(theme::strong())
                                        .text_color(theme::text())
                                        .child(doc.key.name().to_owned()),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(theme::text_subtle())
                                        .child(facts),
                                ),
                        ),
                )
                .child(slider("ws-seek", Slide::Seek, wave(media), cx))
                .child(controls(model, media, false, cx)),
        )
        .into_any_element()
}

/// The mark of the tab whose sound is heard, which stops it.
pub(crate) fn tab_mark(
    model: &AppModel,
    key: &FileKey,
    cx: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let media = model.workspace_v4.media.as_ref()?;
    (media.key == *key && media.state.playing).then(|| {
        div()
            .id("ws-tab-sound")
            .debug_selector(|| "ws-tab-sound".into())
            .flex_shrink_0()
            .cursor_pointer()
            .tooltip(text_tooltip("Pause"))
            .on_click(cx.listener(|model, _, _, cx| {
                cx.stop_propagation();
                model.ws_play(cx);
            }))
            .child(icon(Icon::Volume, px(12.0), theme::accent()))
            .into_any_element()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_told_as_a_player_does() {
        let words = |seconds| time_words(Duration::from_secs(seconds));
        assert_eq!(words(3), "0:03");
        assert_eq!(words(75), "1:15");
        assert_eq!(words(3_661), "1:01:01");
        let state = State {
            position: Duration::from_secs(3),
            length: Duration::from_secs(12),
            ..State::default()
        };
        assert!((played(&state) - 0.25).abs() < 0.001);
        assert!(played(&State::default()).abs() < f32::EPSILON);
    }
}
