//! The frame of the Forge: the bar of the deliveries, what fills the screen, the search and what
//! moves over it. Surfaces are told apart by hairlines, as on the Home (`F28-C4-4B-4e`).

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Bounds, Context, Div, FontWeight, KeyDownEvent, MouseButton, Rgba, SharedString,
    Styled, Window, canvas, div, prelude::*, px,
};

use super::desk::{CardState, Found, Health, TaskState};
use super::glide::{self, between, flight};
use super::{Look, Place, section_key};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::home_v4::part;
use crate::icons::Icon;
use crate::motion::{ease_page, reduced_motion};
use crate::needs_you::words::count;
use crate::pipelines_v4::thumb::faded;
use crate::sheet;
use crate::theme;
use crate::widgets::{
    ButtonVariant, StateMark, icon, small_btn, small_icon_button, state_mark, text_tooltip,
};

pub(crate) const PAD: f32 = 14.0;
pub(crate) const BAR: f32 = 46.0;
const SEARCH: f32 = 230.0;
const SEARCH_ROWS: usize = 9;

pub(crate) fn forge_panel(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    model.advance_forge_v4(window, cx);
    if model.forge_v4.hold.is_some() && !cx.has_active_drag() {
        model.forge_v4.hold = None;
    }
    let at = Instant::now();
    let frame = model.forge_v4.frame.clone();
    let place = model.forge_v4.place.clone();
    let shown = model.forge_v4.shown(at);
    let content = match &place {
        Place::Deliveries => deliveries(model, at, window, cx),
        Place::Feature(id) => super::page::page(model, id, at, cx),
        Place::Journey => super::journey::journey(model, at, cx),
        Place::Older(id) => older(model, id, cx),
    };
    let over = moving(model, at);
    div()
        .id("forge-v4")
        .debug_selector(|| "forge-v4".into())
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .bg(theme::bg())
        .child(
            canvas(move |area, _, _| frame.set(area), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(
            div()
                .size_full()
                .opacity(if shown >= 1.0 { 1.0 } else { ease_page(shown) })
                .child(content),
        )
        .children(over)
        .into_any_element()
}

// ------------------------------------------------------------------ pieces

pub(crate) fn chip(words: impl Into<SharedString>, ink: Rgba, soft: Rgba) -> Div {
    div()
        .flex_shrink_0()
        .h(px(20.0))
        .px(px(8.0))
        .rounded_full()
        .bg(soft)
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.0))
        .text_color(theme::words(ink))
        .child(words.into())
}

/// A thin outline, for what is said beside something and is not a state.
pub(crate) fn tag(words: impl Into<SharedString>, ink: Rgba) -> Div {
    div()
        .flex_shrink_0()
        .h(px(18.0))
        .px(px(7.0))
        .rounded_full()
        .border_1()
        .border_color(theme::mix(ink, theme::border(), 0.45))
        .flex()
        .items_center()
        .text_size(px(11.0))
        .text_color(theme::words(ink))
        .child(words.into())
}

pub(crate) fn state_chip(state: CardState) -> Div {
    let (ink, soft) = match state {
        CardState::Creating | CardState::Planned => (theme::text_muted(), theme::surface_hover()),
        CardState::Approved => (theme::accent(), theme::accent_soft()),
        CardState::Implementing => (theme::running(), theme::running_soft()),
        CardState::Review => (theme::needs(), theme::needs_soft()),
        CardState::Completed => (theme::success(), theme::success_soft()),
    };
    chip(state.words(), ink, soft)
}

pub(crate) fn task_chip(state: TaskState) -> Div {
    let (ink, soft) = match state {
        TaskState::Ready => (theme::accent(), theme::accent_soft()),
        TaskState::Queued => (theme::text_muted(), theme::surface_hover()),
        TaskState::Running => (theme::running(), theme::running_soft()),
        TaskState::Done => (theme::success(), theme::success_soft()),
    };
    chip(state.words(), ink, soft)
}

pub(crate) fn health_ink(health: Health) -> Rgba {
    match health {
        Health::OnTrack => theme::success(),
        Health::WaitsForYou => theme::needs(),
        Health::Blocked => theme::amber(),
        Health::Failing => theme::danger(),
    }
}

pub(crate) fn health_words(health: Health) -> Div {
    let ink = health_ink(health);
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.5))
        .text_color(theme::words(ink))
        .child(div().size(px(7.0)).rounded_full().bg(ink))
        .child(health.words())
}

pub(crate) fn mono(text: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .font_family(theme::code_font())
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(text.into())
}

pub(crate) fn code(text: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .px(px(5.0))
        .rounded(px(4.0))
        .bg(theme::surface_raised())
        .font_family(theme::code_font())
        .text_size(px(11.5))
        .text_color(theme::text())
        .child(text.into())
}

/// A path as its file first and its folder after it, dimmed: the end is what tells two apart.
pub(crate) fn file_path(path: &str) -> Div {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    div()
        .w_full()
        .min_w_0()
        .flex()
        .items_baseline()
        .gap(px(8.0))
        .child(div().flex_shrink_0().child(name.to_owned()))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(folder.to_owned()),
        )
}

/// `4k`, for a line that already says they are tokens.
pub(crate) fn amount(tokens: i64) -> String {
    crate::pulsations_v4::history::tokens(u64::try_from(tokens).ok())
        .trim_end_matches(" tokens")
        .trim_end_matches(" token")
        .to_owned()
}

pub(crate) fn note(words: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(12.5))
        .line_height(px(18.0))
        .text_color(theme::text_muted())
        .child(words.into())
}

pub(crate) fn surface() -> Div {
    div()
        .rounded(px(12.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface())
        .overflow_hidden()
        .flex()
        .flex_col()
}

/// A declined/archived card surface in non-v4 profiles: full opacity for readable contrast,
/// differentiated by recessed ground and dashed border.
pub(crate) fn declined_surface() -> Div {
    if crate::appearance::profiles::active().is_v4() {
        return surface().opacity(0.62);
    }
    div()
        .rounded(px(12.0))
        .card_corners()
        .border_1()
        .border_dashed()
        .border_color(theme::border_strong())
        .frame()
        .bg(theme::bg())
        .overflow_hidden()
        .flex()
        .flex_col()
}

pub(crate) fn meter(part: f32, height: f32) -> Div {
    let ink = if part >= 1.0 {
        theme::success()
    } else {
        theme::running()
    };
    div()
        .w_full()
        .h(px(height))
        .rounded_full()
        .bg(theme::border())
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui::relative(part.clamp(0.0, 1.0)))
                .rounded_full()
                .bg(ink),
        )
}

/// Remembers where something is: what grows starts from it, and what folds ends in it.
pub(crate) fn placed(model: &AppModel, key: impl Into<String>) -> AnyElement {
    let places = model.forge_v4.places.clone();
    let key = key.into();
    canvas(
        move |area, _, _| {
            places.borrow_mut().insert(key.clone(), area);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
    .into_any_element()
}

/// The light on what just arrived or just changed.
pub(crate) fn light(model: &AppModel, key: &str, tone: Rgba, at: Instant) -> Option<Div> {
    let left = model.forge_v4.light_of(key, at);
    (left > 0.0).then(|| {
        div()
            .absolute()
            .inset_0()
            .rounded(px(8.0))
            .control_corners()
            .bg(faded(tone, 0.2 * left))
    })
}

/// "‹ Deliveries": one step back.
pub(crate) fn back(
    id: &'static str,
    words: impl Into<SharedString>,
    cx: &mut Context<AppModel>,
    go: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .tab_index(0)
        .flex_shrink_0()
        .h(px(26.0))
        .pl(px(6.0))
        .pr(px(11.0))
        .rounded_full()
        .border_1()
        .border_color(theme::border_strong())
        .flex()
        .items_center()
        .gap(px(4.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_hover()).text_color(theme::text()))
        .focus_visible(|style| style.border_color(theme::accent()))
        .on_click(cx.listener(move |model, _, _, cx| go(model, cx)))
        .child(icon(Icon::ChevronLeft, px(13.0), theme::text_muted()))
        .child(words.into())
        .into_any_element()
}

/// A button with its glyph first.
pub(crate) fn button(
    id: impl Into<SharedString>,
    glyph: Option<Icon>,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
    enabled: bool,
    cx: &mut Context<AppModel>,
    act: impl Fn(&mut AppModel, &mut Window, &mut Context<AppModel>) + 'static,
) -> gpui::Stateful<Div> {
    let ink = crate::widgets::button_ink(variant, enabled);
    small_btn(id, label, variant, enabled, cx, act)
        .children(glyph.map(|glyph| icon(glyph, px(13.0), ink)))
        .flex_row_reverse()
}

pub(crate) fn run_mark(status: ikore_core::persistence_service::SessionStatus) -> StateMark {
    use ikore_core::persistence_service::SessionStatus as S;
    match status {
        S::NeedsYou => StateMark::NeedsYou,
        S::Failed => StateMark::Failed,
        S::Running => StateMark::Running,
        S::WaitingQuota => StateMark::WaitingQuota,
        S::Unconfirmed => StateMark::Unconfirmed,
        S::Queued | S::Idle => StateMark::Queued,
        S::Cancelled => StateMark::Cancelled,
        S::Completed => StateMark::Done,
    }
}

// ------------------------------------------------------------------ the deliveries

fn deliveries(
    model: &AppModel,
    at: Instant,
    window: &Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.forge_v4;
    let body = if !state.loaded && state.error.is_none() && model.open_project_id(cx).is_some() {
        quiet("Reading the project…", None)
    } else if model.open_project_id(cx).is_none() && !state.demo {
        no_project(cx)
    } else if let Some(error) = state.error.as_ref().filter(|_| !state.loaded) {
        quiet("The Forge could not be read.", Some(error.clone()))
    } else {
        match state.look {
            Look::Board => super::board::board(model, at, window, cx),
            Look::Tasks => super::tasks::tasks(model, at, cx),
            Look::Map => super::map::map(model, at, cx),
        }
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(bar(model, cx))
        .child(div().flex_1().min_h_0().relative().child(body))
        .into_any_element()
}

pub(crate) fn quiet(words: &str, more: Option<String>) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .text_size(px(13.0))
        .text_color(theme::text_muted())
        .child(words.to_owned())
        .children(more.map(|more| {
            div()
                .max_w(px(520.0))
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(more)
        }))
        .into_any_element()
}

fn no_project(cx: &mut Context<AppModel>) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.0))
        .child(
            div()
                .text_size(px(15.0))
                .font_weight(theme::strong())
                .child("Open a project to plan its features"),
        )
        .child(button(
            "forge-open-project",
            Some(Icon::FolderOpen),
            "Open project",
            ButtonVariant::Primary,
            true,
            cx,
            |model, window, cx| {
                model.run_next_step(crate::flow::FlowTarget::OpenProject, window, cx);
            },
        ))
        .into_any_element()
}

fn segment(
    look: Look,
    glyph: Icon,
    words: &'static str,
    selected: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let id = match look {
        Look::Board => "forge-look:board",
        Look::Tasks => "forge-look:tasks",
        Look::Map => "forge-look:map",
    };
    let ink = if selected {
        theme::text()
    } else {
        theme::text_muted()
    };
    let v4 = crate::appearance::profiles::active().is_v4();
    div()
        .id(id)
        .debug_selector(move || id.into())
        .tab_index(0)
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(6.0))
        .control_corners()
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(12.5))
        .text_color(theme::words(ink))
        .cursor_pointer()
        .when(selected, |segment| {
            if v4 {
                segment
                    .bg(theme::surface_hover())
                    .font_weight(FontWeight::MEDIUM)
            } else {
                segment
                    .bg(theme::accent_soft())
                    .font_weight(theme::strong())
            }
        })
        .hover(|style| style.text_color(theme::text()))
        .focus_visible(move |style| {
            if v4 {
                style.bg(theme::hover_bg())
            } else {
                style
                    .bg(theme::accent_soft())
                    .border_2()
                    .border_color(theme::accent())
                    .px(px(7.0))
            }
        })
        .on_click(cx.listener(move |model, _, _, cx| model.look_in_forge(look, cx)))
        .child(icon(glyph, px(13.0), ink))
        .child(words)
        .into_any_element()
}

/// How many are in Now, in the colour of how full it is.
pub(crate) fn limit_ink(model: &AppModel) -> Rgba {
    let desk = &model.forge_v4.desk;
    let now = desk.in_now();
    if now > desk.limit {
        theme::danger()
    } else if now == desk.limit {
        theme::warning()
    } else {
        theme::text()
    }
}

fn bar(model: &AppModel, cx: &mut Context<AppModel>) -> Div {
    let state = &model.forge_v4;
    let desk = &state.desk;
    let project = model.open_project_id(cx).is_some() || state.demo;
    div()
        .flex_shrink_0()
        .h(px(BAR))
        .px(px(PAD))
        .divider(Side::Bottom)
        .bg(theme::surface())
        .flex()
        .items_center()
        .gap(px(14.0))
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(2.0))
                .p(px(2.0))
                .rounded(px(8.0))
                .card_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .child(segment(
                    Look::Board,
                    Icon::Grid,
                    "Board",
                    state.look == Look::Board,
                    cx,
                ))
                .child(segment(
                    Look::Tasks,
                    Icon::ListTodo,
                    "Tasks",
                    state.look == Look::Tasks,
                    cx,
                ))
                .child(segment(
                    Look::Map,
                    Icon::Network,
                    "Map",
                    state.look == Look::Map,
                    cx,
                )),
        )
        .when(state.loaded, |bar| {
            bar.child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child("Now")
                    .child(
                        div()
                            .debug_selector(|| "forge-now-count".into())
                            .font_weight(theme::strong())
                            .text_color(theme::words(limit_ink(model)))
                            .child(format!("{} of {}", desk.in_now(), desk.limit)),
                    )
                    .child("·")
                    .child(count(desk.open_features(), "feature", "features"))
                    .child("·")
                    .child(div().min_w_0().truncate().child(count(
                        desk.ready_tasks(),
                        "ready task",
                        "ready tasks",
                    ))),
            )
        })
        .child(div().flex_1())
        .children(
            state
                .busy
                .as_ref()
                .map(|_| state_mark("forge-busy", StateMark::Running, px(14.0))),
        )
        .child(button(
            "forge-new-task",
            None,
            "New task",
            ButtonVariant::Ghost,
            project,
            cx,
            |model, window, cx| {
                model.forge_action(crate::forge::ForgeAction::New(false), cx);
                model.write_last_draft(window, cx);
            },
        ))
        .child(button(
            "forge-new-feature",
            Some(Icon::Plus),
            "New feature",
            ButtonVariant::Primary,
            project,
            cx,
            |model, _, cx| model.begin_feature(None, Some("add-card"), cx),
        ))
}

/// A feature begun with the first Forge: it goes on where it was made.
fn older(model: &AppModel, id: &str, cx: &mut Context<AppModel>) -> AnyElement {
    let title = model
        .forge_v4
        .desk
        .card(id)
        .map(|card| card.title.clone())
        .unwrap_or_default();
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_shrink_0()
                .h(px(BAR))
                .px(px(PAD))
                .divider(Side::Bottom)
                .bg(theme::surface())
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(back("forge-older-back", "Deliveries", cx, |model, cx| {
                    model.leave_in_forge(cx);
                }))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.5))
                        .font_weight(theme::strong())
                        .child(title),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child("begun before the journey"),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(crate::forge_view::forge_panel(model, cx)),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ what moves

fn over(place: Bounds<gpui::Pixels>, origin: gpui::Point<gpui::Pixels>, opacity: f32) -> Div {
    div()
        .absolute()
        .left(place.origin.x - origin.x)
        .top(place.origin.y - origin.y)
        .w(place.size.width)
        .h(place.size.height)
        .opacity(opacity)
}

/// The thing that grows or folds, and what flies to the sheet.
fn moving(model: &AppModel, at: Instant) -> Vec<AnyElement> {
    let state = &model.forge_v4;
    let frame = state.frame.get();
    let mut pieces: Vec<AnyElement> = Vec::new();
    if let Some(zoom) = &state.zoom {
        let grown = ease_page(part(zoom.since, Duration::ZERO, zoom.length, at));
        let reveals = if zoom.inside {
            glide::BREAK_REVEALS
        } else {
            glide::REVEALS
        };
        let gone = zoom
            .landed
            .map_or(0.0, |since| part(since, Duration::ZERO, reveals, at));
        let whole = if zoom.inside {
            state.step_frame.get()
        } else {
            frame
        };
        let to = match &zoom.to {
            // Where it is now: the board may have moved under it.
            Some(key) => state
                .places
                .borrow()
                .get(key)
                .map(|place| place.intersect(&whole))
                .filter(|place| place.size.height > px(1.0))
                .unwrap_or_else(|| {
                    Bounds::centered_at(whole.center(), whole.size.map(|side| side * 0.2))
                }),
            None => whole,
        };
        pieces.push(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .child(
                    over(between(zoom.from, to, grown), frame.origin, 1.0 - gone)
                        .debug_selector(|| "forge-zoom".into())
                        .rounded(px(10.0))
                        .card_corners()
                        .border_1()
                        .border_color(theme::accent())
                        .frame()
                        .bg(theme::surface()),
                )
                .into_any_element(),
        );
    }
    for (index, flying) in state.flights.iter().enumerate() {
        let to = state
            .places
            .borrow()
            .get(&section_key(flying.to))
            .copied()
            .unwrap_or(flying.from);
        let gone = part(flying.since, Duration::ZERO, glide::FLIES, at);
        let (place, shown) = flight(flying.from, to, gone);
        pieces.push(
            div()
                .debug_selector(move || format!("forge-flight:{index}"))
                .absolute()
                .left(place.x - frame.origin.x)
                .top(place.y - frame.origin.y)
                .max_w(px(300.0))
                .h(px(28.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .card_corners()
                .border_1()
                .border_color(theme::accent())
                .frame()
                .bg(theme::surface_raised())
                .shadow(theme::floating_shadow())
                .opacity(shown)
                .flex()
                .items_center()
                .text_size(px(12.5))
                .child(div().min_w_0().truncate().child(flying.words.clone()))
                .into_any_element(),
        );
    }
    pieces
}

/// A step or a page that comes in from the side.
pub(crate) fn sidled<E: Styled>(model: &AppModel, element: E, at: Instant) -> E {
    let Some((since, side)) = model.forge_v4.turned.filter(|_| !reduced_motion()) else {
        return element;
    };
    let shown = ease_page(part(since, Duration::ZERO, glide::TURNS, at));
    element
        .relative()
        .left(px(side * 40.0 * (1.0 - shown)))
        .opacity(shown)
}

// ------------------------------------------------------------------ the search

pub(crate) fn search(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.forge_v4;
    let Some(input) = state.search.clone() else {
        return div().into_any_element();
    };
    let written = !state.query.is_empty();
    let found = state.search_open.then(|| results(model, cx));
    div()
        .id("forge-search")
        .debug_selector(|| "forge-search".into())
        .relative()
        .w(px(SEARCH))
        .flex_shrink_0()
        .capture_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
            let open = model.forge_v4.search_open;
            match event.keystroke.key.as_str() {
                "escape" => {
                    model.clear_forge_search(cx);
                    model.shell_focus.focus(window);
                }
                "enter" if open => {
                    let pick = model.forge_v4.search_pick;
                    model.shell_focus.focus(window);
                    model.pick_found_in_forge(pick, cx);
                }
                "down" | "up" if open => {
                    let state = &mut model.forge_v4;
                    let count = state.desk.search(&state.query).len().min(SEARCH_ROWS);
                    if count > 0 {
                        let down = event.keystroke.key == "down";
                        let step = if down { 1 } else { count - 1 };
                        state.search_pick = (state.search_pick + step) % count;
                    }
                }
                _ => return,
            }
            cx.notify();
            cx.stop_propagation();
        }))
        .child(input)
        .child(div().absolute().left(px(9.0)).top(px(8.0)).child(icon(
            Icon::Search,
            px(13.0),
            theme::text_subtle(),
        )))
        .when(written, |field| {
            field.child(
                div()
                    .absolute()
                    .right(px(3.0))
                    .top(px(2.0))
                    .child(small_icon_button(
                        "forge-search-clear",
                        Icon::X,
                        "Clear the search",
                        true,
                        cx,
                        |model, _, cx| model.clear_forge_search(cx),
                    )),
            )
        })
        .children(found)
        .into_any_element()
}

fn results(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.forge_v4;
    let found = state.desk.search(&state.query);
    let nothing = found.is_empty();
    let rows: Vec<AnyElement> = found
        .into_iter()
        .take(SEARCH_ROWS)
        .enumerate()
        .filter_map(|(index, found)| {
            let (glyph, words, aside) = match &found {
                Found::Feature(id) => {
                    let card = state.desk.card(id)?;
                    (
                        icon(Icon::Hammer, px(13.0), theme::text_muted()),
                        card.title.clone(),
                        format!("{} · {}", card.column.words(), card.state.words()),
                    )
                }
                Found::Task(id) => {
                    let task = state.desk.task(id)?;
                    (
                        icon(Icon::ListTodo, px(13.0), theme::text_muted()),
                        task.title.clone(),
                        task.feature
                            .as_ref()
                            .map_or_else(|| "loose task".to_owned(), |(_, title, _)| title.clone()),
                    )
                }
            };
            let selector = format!("forge-found:{index}");
            Some(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .h(px(32.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .cursor_pointer()
                    .when(index == state.search_pick, |row| row.bg(theme::hover_bg()))
                    .hover(|row| row.bg(theme::hover_bg()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |model, _, window, cx| {
                            cx.stop_propagation();
                            model.shell_focus.focus(window);
                            model.pick_found_in_forge(index, cx);
                        }),
                    )
                    .child(glyph)
                    .child(div().flex_1().min_w_0().truncate().child(words))
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(170.0))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(theme::text_subtle())
                            .child(aside),
                    )
                    .into_any_element(),
            )
        })
        .collect();
    gpui::deferred(
        sheet::look(div())
            .debug_selector(|| "forge-results".into())
            .absolute()
            .top(px(34.0))
            .right_0()
            .w(px(420.0))
            .py(px(6.0))
            .occlude()
            .text_size(px(12.5))
            .children(rows)
            .when(nothing, |sheet| {
                sheet.child(
                    div()
                        .px(px(12.0))
                        .py(px(6.0))
                        .text_color(theme::text_subtle())
                        .child(format!("Nothing with “{}”", state.query.trim())),
                )
            }),
    )
    .with_priority(2)
    .into_any_element()
}

/// Where the developer is inside the Forge, for the line at the top, the outer place first.
pub(crate) fn place_words(model: &AppModel) -> Vec<String> {
    let state = &model.forge_v4;
    match &state.place {
        Place::Deliveries => vec![
            match state.look {
                Look::Board => "Board",
                Look::Tasks => "Tasks",
                Look::Map => "Map",
            }
            .to_owned(),
        ],
        Place::Feature(id) | Place::Older(id) => state
            .desk
            .card(id)
            .map(|card| card.title.clone())
            .into_iter()
            .collect(),
        Place::Journey => {
            let title = super::journey::title(model);
            if state.journey.rupture.is_some() {
                vec![title, "Architecture break".into()]
            } else {
                vec![title]
            }
        }
    }
}

/// A line that can be pressed, of the panel and of the lists.
pub(crate) fn line(id: String) -> gpui::Stateful<Div> {
    let selector = id.clone();
    div()
        .id(SharedString::from(id.clone()))
        .child(crate::steady::mark(id))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .mx(px(-7.0))
        .px(px(7.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .row_corners()
        .flex()
        .items_center()
        .gap(px(9.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .hover(|row| row.bg(theme::hover_bg()))
        .focus_visible(|row| row.bg(theme::hover_bg()))
}

/// The tooltip of something that may be cut.
pub(crate) fn whole_words(
    words: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView + 'static {
    text_tooltip(words)
}
