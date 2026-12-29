//! `Settings › General › Appearance`: a profile and a mode are tried on a sample, and only Apply
//! changes the app (Feature 28, sublayer 4G).
//!
//! What is chosen here is a draft of this visit to Settings. The look in use, the disk and the
//! other windows belong to `appearance::service`, which saves first and shows after.

use crate::appearance::geometry::{Side, Surface};
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Context, Div, FocusHandle, KeyDownEvent, Pixels, ScrollHandle,
    SharedString, Window, div, prelude::*, px, rgb,
};

use crate::app_model::AppModel;
use crate::appearance::preview::{self, Scene};
use crate::appearance::profiles::{self, Look, PROFILES};
use crate::appearance::service::{self, Kept, Refusal, Service};
use crate::icons::Icon;
use crate::settings::SettingsPage;
use crate::shell_commands::SAVE_FAILED;
use crate::theme::{self, ThemeMode};
use crate::widgets::ButtonVariant;

/// Tiles in a line of the list.
const ACROSS: usize = 3;
const FOCUS_RING: f32 = 2.0;
/// Below this height the sample would not fit whole.
const LOW_WINDOW: f32 = 750.0;

/// A control that takes the keyboard when the one that had it goes away.
#[derive(Clone, Copy)]
enum Next {
    /// The theme command brought the person to the editor.
    Mode,
    /// A note was answered, and its buttons left with it.
    Tile,
}

pub(crate) struct AppearanceEditor {
    draft: Look,
    /// The look the draft began from, and the change of the app that brought it.
    base: Look,
    began: u64,
    pub(crate) scene: Scene,
    /// A low window: less air, and one line for the foot.
    low: bool,
    details: bool,
    /// Where the open details are, and whether they are still to be brought into sight.
    details_at: Rc<Cell<Option<Bounds<Pixels>>>>,
    reveal_details: bool,
    /// The save this editor waits for.
    waiting: Option<u64>,
    /// The last save of this editor failed, or did not begin.
    failed: bool,
    /// Apply was pressed over a saved choice that cannot be used; the next press replaces it.
    replacing: bool,
    /// Where the keyboard goes at the next frame.
    focus_next: Option<Next>,
    tiles: [FocusHandle; PROFILES.len()],
    modes: [FocusHandle; 2],
}

impl AppearanceEditor {
    #[cfg(test)]
    pub(crate) fn mode_focus(&self, mode: ThemeMode) -> FocusHandle {
        self.modes[mode as usize].clone()
    }

    pub(crate) fn new(cx: &mut Context<AppModel>) -> Self {
        let look = profiles::active();
        Self {
            draft: look,
            base: look,
            began: 0,
            scene: Scene::default(),
            low: false,
            details: false,
            details_at: Rc::default(),
            reveal_details: false,
            waiting: None,
            failed: false,
            replacing: false,
            focus_next: None,
            tiles: std::array::from_fn(|_| cx.focus_handle()),
            modes: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
        }
    }

    #[cfg(test)]
    pub(crate) fn draft(&self) -> Look {
        self.draft
    }

    fn changed(&self) -> bool {
        self.draft != self.base
    }

    /// The tile of the draft. The v4, which stands in when a typeface is missing, has none: Tab
    /// then stops at the first.
    fn draft_place(&self) -> usize {
        self.draft.place().saturating_sub(1)
    }

    #[cfg(test)]
    pub(crate) fn mode_in_focus(&self, window: &Window) -> Option<ThemeMode> {
        [ThemeMode::Dark, ThemeMode::Light]
            .into_iter()
            .find(|mode| self.modes[*mode as usize].is_focused(window))
    }

    /// The tile of the list that has the keyboard.
    pub(crate) fn tile_in_focus(&self, window: &Window) -> Option<usize> {
        self.tiles.iter().position(|tile| tile.is_focused(window))
    }

    /// Whether the profile with the keyboard, if one has it, is the chosen one.
    pub(crate) fn chosen_in_focus(&self, window: &Window) -> Option<bool> {
        self.tile_in_focus(window)
            .map(|place| place == self.draft_place())
    }

    /// The draft, the notes and the open details go away; the sample stays on its page.
    fn start_over(&mut self, look: Look, generation: u64) {
        self.draft = look;
        self.base = look;
        self.began = generation;
        self.failed = false;
        self.replacing = false;
    }

    /// Another choice answers whatever was said of the last one.
    fn choose(&mut self, look: Look) {
        self.draft = look;
        self.failed = false;
        self.replacing = false;
    }
}

/// Whether this app offers the profiles (all of them do from 12H on).
pub(crate) fn offered(cx: &gpui::App) -> bool {
    cx.try_global::<Service>().is_some_and(Service::offered)
}

impl AppModel {
    /// Settings opens: the draft is the look in use.
    pub(crate) fn begin_appearance_draft(&mut self, cx: &mut Context<Self>) {
        let generation = cx.try_global::<Service>().map_or(0, Service::generation);
        self.appearance_editor
            .start_over(profiles::active(), generation);
        self.appearance_editor.details = false;
        self.appearance_editor.waiting = None;
        self.appearance_editor.focus_next = None;
    }

    /// Whether the theme command changes the draft instead of the app.
    fn edits_appearance(&self, cx: &gpui::App) -> bool {
        self.settings_modal.open && offered(cx)
    }

    /// The mode the theme command goes away from.
    pub(crate) fn mode_in_sight(&self, cx: &gpui::App) -> ThemeMode {
        if self.edits_appearance(cx) {
            self.appearance_editor.draft.mode
        } else {
            theme::mode()
        }
    }

    /// The theme commands: outside the editor the mode of the look in use changes as soon as it
    /// is saved; with the editor open, only the draft does.
    pub(crate) fn choose_theme_mode(
        &mut self,
        mode: ThemeMode,
        cx: &mut Context<Self>,
    ) -> (bool, String) {
        if self.edits_appearance(cx) {
            if self.appearance_editor.waiting.is_some() {
                return (false, STILL_SAVING.into());
            }
            self.bring_mode_to_the_editor(mode, cx);
            return (true, format!("Previewing {}", mode.label()));
        }
        match service::choose_mode(mode, cx) {
            Ok(()) | Err(Refusal::Same) => (true, format!("Theme set to {}", mode.label())),
            // Only the editor can say what would be lost, or read it again.
            Err(Refusal::Replaces | Refusal::Unread) => {
                self.open_settings(Some(SettingsPage::General), cx);
                self.bring_mode_to_the_editor(mode, cx);
                (false, UNAVAILABLE.into())
            }
            Err(refusal) => {
                let why = if refusal == Refusal::Saving {
                    STILL_SAVING
                } else {
                    SAVE_FAILED
                };
                self.set_status_message(why);
                cx.notify();
                (false, why.into())
            }
        }
    }

    fn bring_mode_to_the_editor(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.set_settings_page(SettingsPage::General, cx);
        self.choose_draft(self.appearance_editor.draft.in_mode(mode), cx);
        self.appearance_editor.focus_next = Some(Next::Mode);
    }

    pub(crate) fn choose_draft(&mut self, look: Look, cx: &mut Context<Self>) {
        if self.appearance_editor.waiting.is_none() {
            self.appearance_editor.choose(look);
            cx.notify();
        }
    }

    pub(crate) fn show_appearance_scene(&mut self, scene: Scene, cx: &mut Context<Self>) {
        self.appearance_editor.scene = scene;
        cx.notify();
    }

    pub(crate) fn toggle_appearance_details(&mut self, cx: &mut Context<Self>) {
        let editor = &mut self.appearance_editor;
        editor.details = !editor.details;
        editor.reveal_details = editor.details;
        editor.details_at.set(None);
        cx.notify();
    }

    /// Reload current, and Cancel: the draft is the look in use again.
    fn drop_appearance_draft(&mut self, cx: &mut Context<Self>) {
        if self.appearance_editor.waiting.is_none() {
            let service = cx.global::<Service>();
            let (look, generation) = (service.look(), service.generation());
            self.appearance_editor.start_over(look, generation);
            cx.notify();
        }
    }

    /// Keep selection: the draft goes on over the change made in another window.
    fn keep_appearance_draft(&mut self, cx: &mut Context<Self>) {
        let service = cx.global::<Service>();
        self.appearance_editor.base = service.look();
        self.appearance_editor.began = service.generation();
        cx.notify();
    }

    pub(crate) fn apply_appearance(&mut self, cx: &mut Context<Self>) {
        let editor = &self.appearance_editor;
        let applied = service::apply(editor.draft, editor.began, editor.replacing, cx);
        let editor = &mut self.appearance_editor;
        editor.failed = false;
        match applied {
            Ok(attempt) => editor.waiting = Some(attempt),
            Err(Refusal::Replaces) => editor.replacing = true,
            // The first is what is already there, the other two are said by the foot already.
            Err(Refusal::Same | Refusal::Saving | Refusal::Stale) => {}
            Err(_) => editor.failed = true,
        }
        cx.notify();
    }

    /// The look in use, or what is known of the saved one, changed.
    pub(crate) fn appearance_changed(&mut self, cx: &mut Context<Self>) {
        let Some(service) = cx.try_global::<Service>() else {
            return;
        };
        let (look, generation, ended) = (service.look(), service.generation(), service.outcome());
        let kept = service.kept();
        let editor = &mut self.appearance_editor;
        let mine = ended.filter(|(attempt, _)| editor.waiting == Some(*attempt));
        if let Some((_, written)) = mine {
            editor.waiting = None;
            if written {
                editor.start_over(editor.draft, generation);
            } else {
                editor.failed = true;
                editor.replacing = false;
            }
        }
        // A draft with nothing in it follows the app, and so does one the app caught up with.
        if editor.waiting.is_none() && (!editor.changed() || editor.draft == look) {
            // Only a repair can fail with nothing changed: the saved choice is still unusable.
            let failed = editor.failed && kept != Kept::Saved;
            editor.start_over(look, generation);
            editor.failed = failed;
        }
        if ended != self.appearance_seen {
            self.appearance_seen = ended;
            // With Settings open the foot says it, where it can be tried again.
            if matches!(ended, Some((_, false))) && !(mine.is_some() && self.settings_modal.open) {
                self.set_status_message(SAVE_FAILED);
            }
        }
        cx.notify();
    }

    /// The height of the window, and the focus of the mode after the theme command.
    pub(crate) fn settle_appearance(&mut self, window: &mut Window) {
        self.appearance_editor.low = window.viewport_size().height < px(LOW_WINDOW);
        let editor = &mut self.appearance_editor;
        match editor.focus_next.take() {
            Some(Next::Mode) => editor.modes[editor.draft.mode as usize].focus(window),
            Some(Next::Tile) => editor.tiles[editor.draft_place()].focus(window),
            None => {}
        }
    }

    /// The details open under the sample, often past the end of the page: once they have a place,
    /// the page goes down to them.
    pub(crate) fn reveal_appearance_details(
        &mut self,
        scroll: &ScrollHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.appearance_editor.reveal_details {
            return;
        }
        if let Some(details) = self.appearance_editor.details_at.get() {
            self.appearance_editor.reveal_details = false;
            let hidden = details.bottom() + px(12.0) - scroll.bounds().bottom();
            if hidden > px(0.0) {
                let offset = scroll.offset();
                scroll.set_offset(gpui::point(offset.x, offset.y - hidden));
            }
        } else {
            // A notice given while drawing is lost; this one comes after.
            cx.defer_in(window, |_, _, cx| cx.notify());
        }
    }

    /// The arrows walk the list; only a press chooses.
    fn walk_profiles(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.appearance_editor.tile_in_focus(window) else {
            return;
        };
        let tiles = &self.appearance_editor.tiles;
        let count = tiles.len();
        let to = match event.keystroke.key.as_str() {
            "left" => (at + count - 1) % count,
            "right" => (at + 1) % count,
            "up" => (at + count - ACROSS) % count,
            "down" => (at + ACROSS) % count,
            "home" => 0,
            "end" => count - 1,
            _ => return,
        };
        crate::settings_modal::focus_seen(&tiles[to], window);
        cx.stop_propagation();
        cx.notify();
    }
}

const STILL_SAVING: &str = "The appearance is still being saved.";
const UNAVAILABLE: &str = "Your saved appearance is unavailable.";

fn heading(title: &'static str) -> Div {
    div()
        .text_size(px(13.0))
        .font_weight(theme::strong())
        .child(title)
}

fn mode_id(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => "settings-theme-dark",
        ThemeMode::Light => "settings-theme-light",
    }
}

/// The section, as the page of General shows it.
pub(crate) fn section(
    model: &AppModel,
    hl: Option<&str>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let editor = &model.appearance_editor;
    let draft = editor.draft;
    let modes = crate::widgets::segment_track(div()).children(
        [(ThemeMode::Dark, Icon::Moon), (ThemeMode::Light, Icon::Sun)].map(|(mode, icon)| {
            let chosen = draft.mode == mode;
            segment(mode_id(mode), mode.label(), icon, chosen)
                .track_focus(&editor.modes[mode as usize])
                .on_click(cx.listener(move |model, _, _, cx| {
                    let look = model.appearance_editor.draft.in_mode(mode);
                    model.choose_draft(look, cx);
                }))
        }),
    );
    let scenes = crate::widgets::segment_track(div()).children(Scene::ALL.map(|scene| {
        let id = match scene {
            Scene::Runs => "appearance-scene-runs",
            Scene::Logs => "appearance-scene-logs",
            Scene::Diff => "appearance-scene-diff",
        };
        segment(id, scene.label(), scene.icon(), editor.scene == scene)
            .on_click(cx.listener(move |model, _, _, cx| model.show_appearance_scene(scene, cx)))
    }));
    let low = editor.low;
    let air = |tall: f32, short: f32| px(if low { short } else { tall });
    let available = service::available(draft, cx);
    let scene = editor.scene;
    div()
        .debug_selector(|| "settings-section:Appearance".into())
        .w_full()
        .flex()
        .flex_col()
        .child(
            crate::settings_ui::row_frame("theme-mode", hl == Some("theme-mode"))
                .py_0()
                .mb(air(10.0, 8.0))
                .flex()
                .items_center()
                .justify_between()
                .child(heading("Appearance"))
                .child(modes),
        )
        .child(list(model, hl, cx))
        .child(
            div()
                .mt(air(16.0, 8.0))
                .mb(air(9.0, 8.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(heading("Preview"))
                .child(div().flex_1())
                .child(scenes)
                .child(details_button(editor.details, cx)),
        )
        .child(if available {
            let next = cx.listener(move |model: &mut AppModel, _: &gpui::ClickEvent, _, cx| {
                model.show_appearance_scene(scene.next(), cx)
            });
            preview::sample(draft, scene, editor.low, next)
        } else {
            // Another typeface under this name would be a lie.
            div()
                .debug_selector(|| "appearance-unavailable".into())
                .py(px(28.0))
                .text_center()
                .text_color(theme::text_muted())
                .child("This profile is unavailable.")
                .into_any_element()
        })
        .when(editor.details, |section| {
            section.child(details(draft, editor.details_at.clone()))
        })
        .into_any_element()
}

fn segment(id: &'static str, label: &'static str, icon: Icon, chosen: bool) -> gpui::Stateful<Div> {
    let ink = if chosen {
        theme::accent()
    } else {
        theme::text_muted()
    };
    crate::settings_modal::ringed(div().id(id).debug_selector(move || id.into()), chosen)
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(crate::widgets::icon(icon, px(14.0), ink))
        .child(label)
}

fn details_button(open: bool, cx: &mut Context<AppModel>) -> AnyElement {
    crate::widgets::settings_size(crate::widgets::button_frame(
        div()
            .id("appearance-details")
            .debug_selector(|| "appearance-details".into())
            .tab_index(0),
        if open {
            ButtonVariant::Tinted
        } else {
            ButtonVariant::Ghost
        },
        true,
    ))
    .gap(px(6.0))
    .on_click(cx.listener(|model, _, _, cx| model.toggle_appearance_details(cx)))
    .child(crate::widgets::icon(
        Icon::Info,
        px(14.0),
        if open {
            theme::accent()
        } else {
            theme::text_muted()
        },
    ))
    .child("Details")
    .into_any_element()
}

/// The six titles, three in a line.
fn list(model: &AppModel, hl: Option<&str>, cx: &mut Context<AppModel>) -> AnyElement {
    let lines = (0..PROFILES.len())
        .step_by(ACROSS)
        .map(|first| {
            let tiles: Vec<_> = (first..first + ACROSS)
                .map(|place| tile(model, place, cx))
                .collect();
            div().flex().gap(px(8.0)).children(tiles)
        })
        .collect::<Vec<_>>();
    crate::settings_ui::row_frame("appearance-profile", hl == Some("appearance-profile"))
        .py_0()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .on_key_down(cx.listener(|model, event, window, cx| model.walk_profiles(event, window, cx)))
        .children(lines)
        .into_any_element()
}

fn tile(model: &AppModel, place: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let editor = &model.appearance_editor;
    let profile = &PROFILES[place];
    let chosen = editor.draft.profile.id() == profile.id();
    let active = profiles::active();
    let in_use = active.profile.id() == profile.id();
    let look = Look {
        profile,
        mode: editor.draft.mode,
    };
    let available = service::available(look, cx);
    let shape = active.profile.shape;
    let id = SharedString::from(format!("appearance-profile:{}", profile.id()));
    let selector = id.to_string();
    let tile = div()
        .id(id)
        .debug_selector(move || selector.clone())
        // Tab takes the list as one stop, at the chosen one, and the arrows walk it.
        .track_focus(&editor.tiles[place].clone().tab_stop(true))
        .flex_1()
        .min_w_0()
        .h(px(if editor.low { 39.0 } else { 48.0 }))
        .flex()
        .items_center()
        .gap(px(9.0))
        .cursor_pointer()
        .bg(if chosen {
            theme::accent_soft()
        } else {
            theme::surface()
        })
        .when(!chosen, |tile| {
            tile.hover(|style| style.bg(theme::surface_hover()))
        })
        .when(!available, |tile| {
            tile.opacity(0.55)
                .tooltip(crate::widgets::text_tooltip("This profile is unavailable."))
        })
        .when(available && in_use, |tile| {
            tile.tooltip(crate::widgets::text_tooltip("Active"))
        })
        .on_click(cx.listener(move |model, _, _, cx| model.choose_draft(look_in(model, place), cx)))
        .child(crate::widgets::icon(
            profile.icon,
            px(18.0),
            if chosen {
                theme::accent()
            } else {
                theme::text_muted()
            },
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.0))
                .font_weight(theme::strong())
                .child(profile.title()),
        )
        .when(in_use, |tile| {
            tile.child(
                div()
                    .debug_selector(|| "appearance-active-mark".into())
                    .child(crate::widgets::icon(Icon::Check, px(14.0), theme::accent())),
            )
        });
    // The chosen one has a second pixel. It goes inwards and the words stay where they are.
    let (color, width) = if chosen {
        (theme::accent(), shape.outline.max(1.0) + 1.0)
    } else {
        (rgb(active.palette().outline), shape.outline)
    };
    tile.rounded(px(shape.control_radius))
        .border(px(width))
        .px(px(12.0 - width))
        .border_color(color)
        // The keyboard has a ring of its own, whatever is chosen.
        .focus_visible(|style| {
            style
                .border(px(FOCUS_RING))
                .px(px(12.0 - FOCUS_RING))
                .border_color(theme::text())
        })
        .into_any_element()
}

fn look_in(model: &AppModel, place: usize) -> Look {
    Look {
        profile: &PROFILES[place],
        mode: model.appearance_editor.draft.mode,
    }
}

/// The eight things a profile decides, in the order of its record.
fn details(look: Look, at: Rc<Cell<Option<Bounds<Pixels>>>>) -> AnyElement {
    let (palette, shape) = (look.palette(), look.profile.shape);
    let letters = look.profile.typography;
    let words = |words: String| div().child(words).into_any_element();
    let colors = |colors: &[u32]| {
        div()
            .flex()
            .flex_wrap()
            .gap(px(12.0))
            .children(colors.iter().map(|color| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .size(px(12.0))
                            .rounded(px(3.0))
                            .border_1()
                            .border_color(theme::border_strong())
                            .bg(rgb(*color)),
                    )
                    .child(
                        div()
                            .font_family(theme::code_font())
                            .text_size(px(11.0))
                            .child(format!("#{color:06X}")),
                    )
            }))
            .into_any_element()
    };
    let pixels = |value: f32| format!("{value} px");
    let shadow = shape.card.map_or("None".to_string(), |shadow| {
        let percent = match look.mode {
            ThemeMode::Dark => shadow.dark,
            ThemeMode::Light => shadow.light,
        };
        format!("0 {} {} px \u{b7} {percent}%", shadow.y, shadow.blur)
    });
    let rows = [
        ("Interface font", words(letters.interface.into())),
        // The family without the drawings that join two signs; people know it by its name.
        (
            "Code font",
            words(letters.code.trim_end_matches(" NL").into()),
        ),
        (
            "Backgrounds",
            colors(&[palette.canvas, palette.surface, palette.raised]),
        ),
        (
            "Text",
            colors(&[palette.text, palette.muted, palette.subtle]),
        ),
        (
            "Status colors",
            colors(&[
                palette.running,
                palette.success,
                palette.danger,
                palette.needs.mark,
                palette.warning.mark,
            ]),
        ),
        ("Shadow", words(shadow)),
        (
            "Corner radius",
            words(format!(
                "{} controls \u{b7} {} cards",
                pixels(shape.control_radius),
                pixels(shape.card_radius)
            )),
        ),
        (
            "Border width",
            words(format!(
                "{} dividers \u{b7} {} controls",
                pixels(shape.divider),
                pixels(shape.outline)
            )),
        ),
    ];
    div()
        .debug_selector(|| "appearance-details-list".into())
        .relative()
        .child(
            gpui::canvas(move |bounds, _, _| at.set(Some(bounds)), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
        .mt(px(10.0))
        .px(px(13.0))
        .py(px(4.0))
        .flex()
        .flex_col()
        .rounded(px(profiles::active().profile.shape.control_radius))
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::canvas())
        .text_size(px(12.0))
        .children(rows.into_iter().enumerate().map(|(at, (name, value))| {
            div()
                .min_h(px(29.0))
                .flex()
                .items_center()
                .gap(px(12.0))
                .when(at > 0, |row| row.divider(Side::Top))
                .child(
                    div()
                        .w(px(128.0))
                        .flex_shrink_0()
                        .text_color(theme::text_muted())
                        .child(name),
                )
                .child(div().flex_1().min_w_0().child(value))
        }))
        .into_any_element()
}

/// What the foot says of the look in use and of the draft, and what can be done about it.
struct Foot {
    /// What stands before the name of the look in use.
    state: &'static str,
    /// Something to know: the words, whether they are of a failure, and their two actions.
    note: Option<(&'static str, bool, Vec<AnyElement>)>,
    aside: Option<&'static str>,
    apply: (&'static str, bool),
}

fn foot(model: &AppModel, cx: &mut Context<AppModel>) -> Foot {
    let editor = &model.appearance_editor;
    let service = cx.global::<Service>();
    let (kept, generation, saving) = (service.kept(), service.generation(), service.saving());
    let available = service::available(editor.draft, cx);
    let button =
        |id, label, cx: &mut Context<AppModel>, act: fn(&mut AppModel, &mut Context<AppModel>)| {
            crate::widgets::settings_btn(id, label, ButtonVariant::Ghost, true, cx, act)
        };
    let stale = editor.changed() && editor.began != generation;
    let unusable = matches!(kept, Kept::Unusable(_));
    let note = if saving.is_some() {
        None
    } else if stale {
        let reload = button("appearance-reload", "Reload current", cx, |model, cx| {
            model.drop_appearance_draft(cx);
            model.appearance_editor.focus_next = Some(Next::Tile);
        });
        let keep = button("appearance-keep", "Keep selection", cx, |model, cx| {
            model.keep_appearance_draft(cx);
            model.appearance_editor.focus_next = Some(Next::Tile);
        });
        Some((
            "Appearance changed in another window.",
            false,
            vec![reload, keep],
        ))
    } else if kept == Kept::Unread {
        let again = button("appearance-read-again", "Read again", cx, |model, cx| {
            service::read_again(cx);
            if cx.global::<Service>().kept() != Kept::Unread {
                model.appearance_editor.focus_next = Some(Next::Tile);
            }
        });
        Some((UNAVAILABLE, true, vec![again]))
    } else if editor.failed {
        Some((SAVE_FAILED, true, Vec::new()))
    } else if editor.replacing {
        Some((
            "This replaces your saved appearance, which can\u{2019}t be read here.",
            false,
            Vec::new(),
        ))
    } else if unusable {
        Some((UNAVAILABLE, false, Vec::new()))
    } else {
        None
    };
    let ready = saving.is_none()
        && available
        && !stale
        && kept != Kept::Unread
        && (editor.changed() || unusable);
    Foot {
        state: if unusable || kept == Kept::Unread {
            "Temporary fallback"
        } else {
            "Active"
        },
        note,
        aside: editor.changed().then_some("Unsaved preview"),
        apply: (
            if saving.is_some() {
                "Applying\u{2026}"
            } else if editor.replacing {
                "Replace"
            } else if editor.failed {
                "Try again"
            } else {
                "Apply"
            },
            ready,
        ),
    }
}

/// What stays under the page of General: the look in use, and the end of the draft.
pub(crate) fn footer(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let Foot {
        state,
        note,
        aside,
        apply: (apply, ready),
    } = foot(model, cx);
    let service = cx.global::<Service>();
    let (look, saving) = (service.look(), service.saving().is_some());
    let editor = &model.appearance_editor;
    let undo = !saving && (editor.changed() || editor.failed || editor.replacing);
    let icon = if state == "Active" {
        Icon::CheckCircle
    } else {
        Icon::TriangleAlert
    };
    let low = model.appearance_editor.low;
    let line = div()
        .debug_selector(|| "appearance-active-line".into())
        .flex()
        .items_center()
        .gap(px(7.0))
        .child(crate::widgets::icon(icon, px(14.0), theme::text_muted()))
        .child(state)
        .child(
            div()
                .text_color(theme::text())
                .font_weight(theme::strong())
                .child(look.label()),
        );
    // Beside the name in a tall window, under it in a low one.
    let line = if low {
        div()
            .flex()
            .flex_col()
            .child(line)
            .children(aside.map(|aside| div().pl(px(21.0)).child(aside)))
    } else {
        line.child(div().flex_1()).children(aside)
    };
    let note = note.map(|(words, failure, actions)| {
        div()
            .debug_selector(|| "appearance-note".into())
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .text_color(if failure {
                        theme::danger()
                    } else {
                        theme::text()
                    })
                    .child(words),
            )
            .children(actions)
    });
    let restore = crate::widgets::settings_size(crate::widgets::button_frame(
        div()
            .id("appearance-restore")
            .debug_selector(|| "appearance-restore".into())
            .tab_index(0),
        ButtonVariant::Ghost,
        !saving,
    ))
    .when(saving, |button| button.bg(gpui::transparent_black()))
    // Its words start where the lines above do.
    .when(!low, |button| button.ml(px(-10.0)))
    .gap(px(7.0))
    .when(!saving, |button| {
        button.on_click(
            cx.listener(|model, _, _, cx| model.choose_draft(Look::standard(ThemeMode::Dark), cx)),
        )
    })
    .child(crate::widgets::icon(
        Icon::RotateCw,
        px(14.0),
        theme::text_muted(),
    ))
    .child("Restore defaults");
    let actions = div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(8.0))
        .child(restore)
        .child(div().flex_1())
        .child(crate::widgets::settings_btn(
            "appearance-cancel",
            "Cancel",
            ButtonVariant::Secondary,
            undo,
            cx,
            |model, cx| model.drop_appearance_draft(cx),
        ))
        .child(crate::widgets::settings_btn(
            "appearance-apply",
            apply,
            ButtonVariant::Primary,
            ready,
            cx,
            |model, cx| model.apply_appearance(cx),
        ));
    div()
        .id("appearance-foot")
        .debug_selector(|| "appearance-foot".into())
        .flex_shrink_0()
        .px(px(28.0))
        .py(px(if low { 8.0 } else { 12.0 }))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .divider(Side::Top)
        .text_size(px(12.0))
        .text_color(theme::text_muted())
        .map(|foot| {
            if low {
                foot.children(note).child(
                    div()
                        .min_h(px(34.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(line)
                        .child(actions),
                )
            } else {
                foot.child(line).children(note).child(actions)
            }
        })
        .into_any_element()
}
