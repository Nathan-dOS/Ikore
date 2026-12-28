//! The page of the Home: four bands, from what needs you to how the week went. Each band is one
//! surface with hairlines, as a sheet is, and nothing inside it has a box of its own.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Div, KeyDownEvent, MouseButton, SharedString, Styled, Window, canvas, div,
    prelude::*, px,
};
use ikore_core::persistence_service::NeedsYouItem;

use super::story::{Aim, Found, Group, Line, Project, compact, since_words};
use super::strip::{self, Look};
use super::trip::Go;
use super::{
    ARRIVES, ARRIVES_STEP, BandPlace, Chart, FILTERS, FILTERS_STEP, FLASH, GROWS, GROWS_AFTER,
    GROWS_STEP, Hover, LEAVES, Leaving, OPENS, Picked, Place, line_key, part, queue_key, strip_key,
};
use crate::app_model::{AppModel, AppView};
use crate::appearance::geometry::{Side, Surface};
use crate::flow::FlowTarget;
use crate::icons::Icon;
use crate::motion::ease_page;
use crate::needs_you::{card, words};
use crate::pulsations_v4::history::{Ms, duration};
use crate::pulsations_v4::pen::Pen;
use crate::pulsations_v4::timeline::clock;
use crate::pulsations_v4::view::mark_of;
use crate::sheet::{self, Node};
use crate::theme;
use crate::widgets::{StateMark, icon, info_tip, small_icon_button, state_mark, text_tooltip};

/// Things that come one after the other as the app opens; the rest comes with the last of them.
pub(crate) const STEPS: usize = 18;
const WIDEST: f32 = 1120.0;
const MARGIN: f32 = 22.0;
const ROW: f32 = 34.0;
/// The columns every band shares: the mark, then the name of the project.
const MARK: f32 = 14.0;
const NAME: f32 = 86.0;
const PAD: f32 = 14.0;
/// The corners of what fills a band, inside its edge.
fn inner_corner() -> f32 {
    let look = crate::appearance::profiles::active();
    if look.is_v4() {
        11.0
    } else {
        look.profile.shape.card_radius - 1.0
    }
}
const GAP: f32 = 10.0;
/// What is read before a decision never gets wider than a page of text.
const READING: f32 = 660.0;
const PULSE_NAME: f32 = 92.0;
const PULSE_META: f32 = 176.0;
/// Below this the numbers beside a pulse go under its name.
const NARROW: f32 = 700.0;
const TIP: f32 = 310.0;
const SEARCH: f32 = 230.0;
const SEARCH_ROWS: usize = 9;

pub(crate) fn home_panel(
    model: &mut AppModel,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    model.advance_home(window, cx);
    let at = Instant::now();
    let nothing_open = model.open_project_id(cx).is_none();
    let model = &*model;
    let state = &model.home_v4;
    let start = nothing_open && state.projects.is_empty() && model.needs_you.count() == 0;
    let bounds = state.bounds.clone();
    // Without the panel, the button of the Companion rests over the end of the page.
    let empty = super::story::Week::empty(&state.week.days);
    let foot_room = if crate::context_rail::effective_collapsed(model, window, cx).0 {
        64.0
    } else {
        28.0
    };
    // The column has a width of its own: a text measured by a maximum is measured wrong.
    let room = f32::from(bounds.get().size.width);
    if room <= 1.0 {
        window.request_animation_frame();
    }
    let page = div()
        .id("home-scroll")
        .debug_selector(|| "home-scroll".into())
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .items_center()
        .child(
            div()
                .flex_shrink_0()
                .map(|page| {
                    if room > 1.0 {
                        page.w(px(room.min(WIDEST)))
                    } else {
                        page.w_full()
                    }
                })
                .px(px(MARGIN))
                .pt(px(16.0))
                .pb(px(foot_room))
                .flex()
                .flex_col()
                .gap(px(22.0))
                .when(start, |page| page.child(open_project(model, cx)))
                .when(!start, |page| {
                    page.child(band(model, 0, at, queue(model, at, cx)))
                        .child(band(model, 1, at, pulses(model, at, cx)))
                        .children(
                            seen_band(model, 2, |model| since(model, at, cx))
                                .map(|content| band(model, 2, at, content)),
                        )
                        .children(
                            seen_band(model, 3, |model| {
                                // A new project has no week to tell yet.
                                let any = state.week != empty || state.demo;
                                any.then(|| week(model, at, cx))
                            })
                            .map(|content| band(model, 3, at, content)),
                        )
                }),
        );
    let page = crate::steady::steady("home-steady", format!("{:?}", state.filter), page)
        .scroll(&state.scroll);
    div()
        .id("home")
        .debug_selector(|| "home".into())
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .bg(theme::bg())
        .child(
            canvas(move |area, _, _| bounds.set(area), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(page)
        .children(tip(model))
        .into_any_element()
}

// ------------------------------------------------------------------ pieces

/// Something that comes a few pixels up as it appears.
fn rise<E: Styled>(element: E, shown: f32) -> E {
    if shown >= 1.0 {
        return element;
    }
    let shown = ease_page(shown);
    element
        .relative()
        .top(px(8.0 * (1.0 - shown)))
        .opacity(shown)
}

/// When the app opens, everything comes in the order it is read (`R82`).
fn arriving<E: Styled>(model: &AppModel, element: E, step: usize, at: Instant) -> E {
    match model.home_v4.arrived {
        Some(since) => rise(
            element,
            part(since, ARRIVES_STEP * step.min(STEPS) as u32, ARRIVES, at),
        ),
        None => element,
    }
}

/// A band under the fold is only its place on the page: what is out of sight is not worked out
/// on every frame. It is drawn once to know how tall it is, and again as it comes near.
fn seen_band(
    model: &AppModel,
    place: usize,
    content: impl FnOnce(&AppModel) -> Option<Div>,
) -> Option<Div> {
    let state = &model.home_v4;
    let page = state.bounds.get();
    let known = state.bands[place].get();
    if known.is_far(page, state.scroll.offset().y) {
        return Some(div().h(known.height));
    }
    let (bands, scroll) = (state.bands.clone(), state.scroll.clone());
    content(model).map(|content| {
        content.relative().child(
            canvas(
                move |area, _, _| {
                    bands[place].set(BandPlace {
                        top: area.top() - scroll.offset().y,
                        height: area.size.height,
                        width: page.size.width,
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        )
    })
}

/// When another project is chosen, the bands come again, faster.
fn band(model: &AppModel, place: u32, at: Instant, content: Div) -> Div {
    match model.home_v4.filtered {
        Some(since) => rise(content, part(since, FILTERS_STEP * place, FILTERS, at)),
        None => content,
    }
}

fn title(words: impl Into<SharedString>, about: Vec<String>) -> Div {
    let words: SharedString = words.into();
    div()
        .child(crate::steady::mark(words.clone()))
        .flex_shrink_0()
        .pb(px(9.0))
        .flex()
        .items_center()
        .gap(px(7.0))
        .min_w_0()
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(13.5))
                .font_weight(theme::strong())
                .text_color(theme::text())
                .child(words),
        )
        .children(
            about
                .into_iter()
                .map(|text| div().min_w_0().truncate().child(format!("· {text}"))),
        )
}

/// The surface of a band.
fn surface() -> Div {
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

/// Remembers where something is on the window: a trip grows from it, and folds into it.
fn placed(model: &AppModel, key: String) -> AnyElement {
    let places = model.home_v4.places.clone();
    let kept = key.clone();
    let place = canvas(
        move |area, _, _| {
            places.borrow_mut().insert(kept.clone(), area);
        },
        |_, _, _, _| {},
    )
    .size_full();
    div()
        .absolute()
        .inset_0()
        .child(crate::steady::mark(key))
        .child(place)
        .into_any_element()
}

/// The light on what the developer comes back to, or was sent to.
fn flash(model: &AppModel, key: &str, at: Instant) -> Option<gpui::Rgba> {
    let (known, since) = model.home_v4.flash.as_ref()?;
    let left = 1.0 - part(*since, Duration::ZERO, FLASH, at);
    (known == key && left > 0.0)
        .then(|| crate::pipelines_v4::thumb::faded(theme::accent(), 0.2 * left))
}

fn mono(text: impl Into<SharedString>) -> Div {
    div()
        .flex_shrink_0()
        .font_family(theme::code_font())
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(text.into())
}

/// How long ago something of the queue began to wait.
fn waited(item: &NeedsYouItem, now: Ms) -> Option<String> {
    let since = super::story::moment(item.since.as_deref()?)?;
    Some(duration(now - since))
}

fn mark_glyph(id: String, mark: StateMark) -> AnyElement {
    match mark {
        // A failure is told by its shape too, as on the quick card.
        StateMark::Failed => {
            icon(Icon::TriangleAlert, px(MARK), theme::danger()).into_any_element()
        }
        mark => state_mark(id, mark, px(MARK)),
    }
}

fn tone(item: &NeedsYouItem) -> gpui::Rgba {
    match words::mark(item) {
        StateMark::Failed => theme::danger(),
        StateMark::WaitingQuota => theme::warning(),
        _ => theme::needs(),
    }
}

// ------------------------------------------------------------------ what needs you

fn queue(model: &AppModel, at: Instant, cx: &mut Context<AppModel>) -> Div {
    let state = &model.home_v4;
    let all = model.home_queue();
    let shown = model.home_queue_shown();
    let hidden = all.len() - shown.len();
    let mut projects: Vec<&str> = all.iter().map(|item| &*item.project_id).collect();
    projects.sort_unstable();
    projects.dedup();
    let mut about = Vec::new();
    if !all.is_empty() {
        about.push(all.len().to_string());
        if projects.len() > 1 {
            about.push(format!("{} projects", projects.len()));
        }
    }
    if let Some(only) = state.filter.as_deref().and_then(|id| state.project(id)) {
        about.push(format!("only {}", only.name));
    }

    let waiting = model.core.is_some() && !model.needs_you.loaded && all.is_empty();
    let trouble = super::panel::trouble(model, cx);
    let resolved = state.resolved_today();
    let nothing_under = trouble.is_none() && hidden == 0 && resolved.is_empty();
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut leaving = state.leaving.iter().peekable();
    for (index, item) in shown.iter().enumerate() {
        while let Some(gone) = leaving.next_if(|gone| gone.index <= index) {
            rows.push(leaves(model, gone, at, cx));
        }
        let last = index + 1 == shown.len() && nothing_under;
        rows.push(entry(model, item, (rows.len(), last), at, cx));
    }
    for gone in leaving {
        rows.push(leaves(model, gone, at, cx));
    }
    let empty = rows.is_empty();

    div()
        .debug_selector(|| "home-queue".into())
        .flex()
        .flex_col()
        .child(arriving(
            model,
            title("Needs you", about).when(!all.is_empty(), |line| {
                line.child(info_tip(
                    "home-queue",
                    "What holds more runs comes first, then what waits the longest. The first \
                     answer counts, wherever it is given.",
                ))
            }),
            0,
            at,
        ))
        .child(
            surface()
                .key_context("NeedsYou")
                .track_focus(&model.needs_you.focus)
                .on_key_down(cx.listener(card::on_key))
                .children(rows)
                .when(empty && waiting, |list| {
                    list.child(reading("Reading what waits…"))
                })
                .when(empty && !waiting, |list| list.child(calm(model, at, cx)))
                .children(trouble.map(|trouble| system_row(&trouble, cx)))
                .when(hidden > 0, |list| {
                    list.child(
                        foot(
                            "home-queue-more",
                            Icon::ListTodo,
                            format!("Show {hidden} more"),
                        )
                        .on_click(cx.listener(|model, _, _, cx| {
                            model.home_v4.show_all = true;
                            cx.notify();
                        })),
                    )
                })
                .when(!resolved.is_empty(), |list| {
                    let open = state.show_resolved;
                    list.child(
                        foot(
                            "home-resolved",
                            Icon::Check,
                            format!("Answered today · {}", resolved.len()),
                        )
                        .child(div().flex_1())
                        .child(div().text_color(theme::text_subtle()).child(if open {
                            "hide"
                        } else {
                            "show"
                        }))
                        .on_click(cx.listener(|model, _, _, cx| {
                            let shown = &mut model.home_v4.show_resolved;
                            *shown = !*shown;
                            cx.notify();
                        })),
                    )
                    .when(open, |list| {
                        list.child(
                            div()
                                .debug_selector(|| "home-resolved-list".into())
                                .pb(px(8.0))
                                .children(resolved.iter().map(|done| {
                                    div()
                                        .px(px(PAD))
                                        .py(px(3.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(GAP))
                                        .text_size(px(12.5))
                                        .text_color(theme::text_muted())
                                        .child(mono(clock(done.at)))
                                        .child(div().min_w_0().truncate().child(done.words.clone()))
                                })),
                        )
                    })
                }),
        )
        .children(card::unread(model))
}

/// Something the agents need is not well: it comes to the queue by itself, and leaves it once it
/// is well again.
fn system_row(trouble: &super::panel::Trouble, cx: &mut Context<AppModel>) -> Div {
    div()
        .debug_selector(|| "home-trouble".into())
        .h(px(ROW + 4.0))
        .px(px(PAD))
        .divider(Side::Top)
        .flex()
        .items_center()
        .gap(px(GAP))
        .text_size(px(13.0))
        .child(mark_glyph(
            format!("home-trouble:{}", trouble.backend.as_str()),
            StateMark::Failed,
        ))
        .child(project_name("System"))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(trouble.words.clone()),
        )
        .child(crate::widgets::small_btn(
            "home-trouble-fix",
            trouble.fix,
            crate::widgets::ButtonVariant::Secondary,
            true,
            cx,
            |model, _, cx| {
                model.open_settings(Some(crate::settings::SettingsPage::Runtime), cx);
            },
        ))
}

fn reading(words: &'static str) -> Div {
    div()
        .px(px(PAD))
        .py(px(14.0))
        .text_size(px(12.5))
        .text_color(theme::text_subtle())
        .child(words)
}

/// The last lines of a band, which show or hide more of it.
fn foot(id: &'static str, glyph: Icon, words: String) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .tab_index(0)
        .flex_shrink_0()
        .h(px(34.0))
        .px(px(PAD))
        .divider(Side::Top)
        .flex()
        .items_center()
        .gap(px(GAP))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .cursor_pointer()
        .hover(|row| row.bg(theme::hover_bg()).text_color(theme::text()))
        .focus_visible(|row| row.bg(theme::hover_bg()).text_color(theme::text()))
        .child(icon(glyph, px(MARK), theme::text_subtle()))
        .child(words)
}

/// One of the queue: a line, or everything that is needed to decide when it is the open one.
fn entry(
    model: &AppModel,
    item: &NeedsYouItem,
    (index, last): (usize, bool),
    at: Instant,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.home_v4;
    let open = state.open.as_deref() == Some(item.id.as_str());
    let key = queue_key(&item.id);
    let turning = state
        .turned
        .map(|since| ease_page(part(since, Duration::ZERO, OPENS, at)));
    // The one that closes goes back to a line while the other opens.
    let folding = state
        .folding
        .as_ref()
        .filter(|(id, _)| *id == item.id)
        .zip(turning)
        .map(|((_, height), turned)| height + (ROW - height) * turned);
    let selector = key.clone();
    let id = item.id.clone();
    let base = div()
        .id(SharedString::from(key.clone()))
        .debug_selector(move || selector.clone())
        .relative()
        .flex_shrink_0()
        .w_full()
        .when(index > 0, |row| row.divider(Side::Top))
        // Its ground follows the corners of the band.
        .when(index == 0, |row| row.rounded_t(px(inner_corner())))
        .when(last, |row| row.rounded_b(px(inner_corner())))
        .child(placed(model, key.clone()));
    let row = if open {
        let natural = state.height.clone();
        let height = turning.map(|turned| {
            let known = natural.get();
            ROW + (known - ROW).max(0.0) * turned
        });
        let shown = turning.unwrap_or(1.0);
        base.bg(ground())
            .when_some(height, |row, height| row.h(px(height)).overflow_hidden())
            .child(
                div()
                    .relative()
                    .w_full()
                    .opacity(shown)
                    .child(
                        canvas(
                            move |area, _, _| natural.set(f32::from(area.size.height)),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(opened(model, item, cx)),
            )
    } else {
        base.cursor_pointer()
            .hover(|row| row.bg(theme::hover_bg()))
            .on_click(cx.listener(move |model, _, _, cx| {
                model.light_need(&id, cx);
                model.pick_on_home(None, cx);
            }))
            .when_some(folding, |row, height| row.h(px(height)))
            .child(closed(model, item))
    };
    let row = row.children(flash(model, &key, at).map(light));
    let row = arriving(model, row, index + 1, at);
    if model.needs_you.is_fresh(&item.id) && !open && !crate::motion::reduced_motion() {
        return card::fresh(row, &item.id, theme::surface());
    }
    row.into_any_element()
}

/// The ground of what is open.
fn ground() -> gpui::Rgba {
    if !crate::appearance::profiles::active().is_v4() {
        return theme::accent_soft();
    }
    theme::mix(
        theme::surface_raised(),
        theme::surface(),
        if theme::is_dark() { 0.62 } else { 0.8 },
    )
}

fn light(color: gpui::Rgba) -> Div {
    div().absolute().inset_0().bg(color)
}

fn closed(model: &AppModel, item: &NeedsYouItem) -> Div {
    let now = model.home_v4.now();
    div()
        .h(px(ROW - 1.0))
        .w_full()
        .px(px(PAD))
        .flex()
        .items_center()
        .gap(px(GAP))
        .text_size(px(13.0))
        .child(mark_glyph(
            format!("home-mark:{}", item.id),
            words::mark(item),
        ))
        .child(project_name(&item.project_name))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(words::title(item)),
        )
        .children(words::held_text(&item.held).map(|held| {
            div()
                .flex_shrink_0()
                .text_size(px(11.5))
                .text_color(theme::text_subtle())
                .child(held)
        }))
        .children(waited(item, now).map(|time| mono(time).w(px(74.0)).text_right()))
}

fn project_name(name: &str) -> Div {
    div()
        .w(px(NAME))
        .flex_shrink_0()
        .truncate()
        .text_color(theme::text_muted())
        .child(name.to_owned())
}

/// What is needed to decide, and the answers of that kind of wait (`QH3`).
fn opened(model: &AppModel, item: &NeedsYouItem, cx: &mut Context<AppModel>) -> Div {
    let now = model.home_v4.now();
    let branch = item.run.as_ref().and_then(|run| run.branch.clone());
    div()
        .relative()
        .w_full()
        .px(px(PAD))
        .pt(px(12.0))
        .pb(px(12.0))
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(12.0))
                .bottom(px(12.0))
                .w(px(2.5))
                .rounded_r(px(2.0))
                .bg(tone(item)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(GAP))
                .min_w_0()
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(mark_glyph(
                    format!("home-mark:{}", item.id),
                    words::mark(item),
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_weight(theme::strong())
                                .text_color(theme::text())
                                .child(item.project_name.clone()),
                        )
                        .children(branch.map(|branch| {
                            div()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(icon(Icon::GitBranch, px(11.0), theme::text_subtle()))
                                .child(div().min_w_0().truncate().child(branch))
                        }))
                        .child("·")
                        .child(div().min_w_0().truncate().child(words::place(item))),
                )
                .child(div().flex_1())
                .children(waited(item, now).map(|time| mono(format!("waits for {time}")))),
        )
        .child(
            div()
                .pl(px(MARK + GAP))
                .child(
                    div()
                        .pt(px(6.0))
                        .max_w(px(READING + 160.0))
                        .text_size(px(15.5))
                        .line_height(px(21.0))
                        .font_weight(theme::strong())
                        .child(words::title(item)),
                )
                .child(card::open_part(model, item, READING, cx)),
        )
}

/// The answered one goes to the right, and then its place closes.
fn leaves(
    model: &AppModel,
    leaving: &Leaving,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let gone = part(leaving.since, Duration::ZERO, LEAVES, at);
    let closes = ease_page(part(leaving.since, LEAVES, OPENS, at));
    div()
        .relative()
        .flex_shrink_0()
        .w_full()
        .h(px(leaving.height * (1.0 - closes)))
        .overflow_hidden()
        .when(gone < 1.0, |row| {
            row.child(
                div()
                    .relative()
                    .left(px(18.0 * gone * gone))
                    .opacity(1.0 - gone)
                    .when(leaving.height > ROW + 1.0, |row| {
                        row.bg(ground()).child(opened(model, &leaving.item, cx))
                    })
                    .when(leaving.height <= ROW + 1.0, |row| {
                        row.child(closed(model, &leaving.item))
                    }),
            )
        })
        .into_any_element()
}

// ------------------------------------------------------------------ nothing waits

/// A step the developer may take when nothing waits.
pub(crate) struct Step {
    pub(crate) key: String,
    pub(crate) glyph: Icon,
    pub(crate) words: String,
    pub(crate) place: &'static str,
    pub(crate) go: Go,
}

/// The next steps of the open project (`UF9`), and the place the developer was at (`UF8`).
pub(crate) fn next_steps(model: &AppModel, cx: &gpui::App) -> Vec<Step> {
    let open = model.open_project_id(cx);
    let here = open.as_deref().is_none_or(|id| model.home_v4.is_shown(id));
    let name = open
        .as_deref()
        .and_then(|id| model.home_v4.project(id))
        .map(|project| project.name.clone())
        .filter(|_| model.home_v4.projects.len() > 1);
    let mut steps: Vec<Step> = Vec::new();
    if here {
        for step in crate::flow::next_steps(model, cx) {
            let words = match &name {
                Some(name) => format!("{} in {name}", step.label),
                None => step.label.to_string(),
            };
            let place = match &step.target {
                // This one opens over the page: it leads nowhere else.
                FlowTarget::Forge(crate::forge::ForgeAction::New(_)) => "",
                FlowTarget::View(view) => view.short_label(),
                FlowTarget::ForgeSection(_) | FlowTarget::Forge(_) => AppView::Forge.short_label(),
                FlowTarget::PulsationSection(..) | FlowTarget::Hitl(_) => {
                    AppView::Pulsations.short_label()
                }
                FlowTarget::AgentFallback(_) => AppView::Agents.short_label(),
                FlowTarget::Settings(_) => "Settings",
                FlowTarget::OpenProject => "",
            };
            steps.push(Step {
                key: format!("home-step:{}", step.id),
                glyph: step.icon,
                words,
                place,
                go: Go::Step(step.target),
            });
        }
        let place = model.home_v4.place.as_ref();
        if let Some(Place { view, what, .. }) = place.filter(|place| place.project == open) {
            let what = what.as_ref().map_or_else(String::new, |what| {
                format!(" · {}", what.rsplit('/').next().unwrap_or(what))
            });
            steps.push(Step {
                key: "home-step:resume".into(),
                glyph: view.icon(),
                words: format!("Continue where you left off: {}{what}", view.short_label()),
                place: view.short_label(),
                go: Go::View(*view),
            });
        }
    }
    steps
}

fn calm(model: &AppModel, at: Instant, cx: &mut Context<AppModel>) -> Div {
    let running: usize = model
        .home_v4
        .shown()
        .iter()
        .map(|project| project.now()[0])
        .sum();
    let now = match running {
        0 => "Nothing runs now.".to_owned(),
        running => format!("{} on now.", words::count(running, "run goes", "runs go")),
    };
    let next = model.home_expected().map(|next| {
        let time = match next.left {
            Some(left) => format!("in about {}", duration(left)),
            None => "at any moment".into(),
        };
        format!(
            " The next one to need you should be {} ({}), {time}.",
            next.label, next.project
        )
    });
    let steps = next_steps(model, cx);
    let last = steps.len().saturating_sub(1);
    div()
        .debug_selector(|| "home-calm".into())
        .pt(px(16.0))
        .pb(px(10.0))
        .child(
            div()
                .px(px(PAD + 2.0))
                .flex()
                .items_center()
                .gap(px(9.0))
                .child(icon(Icon::Check, px(17.0), theme::success()))
                .child(
                    div()
                        .text_size(px(15.5))
                        .font_weight(theme::strong())
                        .child("Nothing waits for you"),
                ),
        )
        .child(
            div()
                .pl(px(PAD + 28.0))
                .pr(px(PAD))
                .pt(px(3.0))
                .pb(px(10.0))
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child(format!("{now}{}", next.unwrap_or_default())),
        )
        .children(steps.into_iter().enumerate().map(|(index, step)| {
            let kind = if index == 0 {
                Node::Current
            } else {
                Node::Choice
            };
            let key = step.key.clone();
            let go = step.go.clone();
            let row = sheet::row(
                if index == 0 {
                    "home-next-step".to_owned()
                } else {
                    key.clone()
                },
                kind,
                (index == 0, index == last),
                false,
            )
            .tab_index(0)
            .text_size(px(13.0))
            .focus_visible(|row| row.bg(theme::hover_bg()))
            .on_click(cx.listener(move |model, _, window, cx| {
                model.go_from_home(go.clone(), &key, window, cx);
            }))
            .child(placed(model, step.key))
            .child(icon(step.glyph, px(14.0), theme::text_muted()))
            .child(div().min_w_0().truncate().child(step.words))
            .child(div().flex_1())
            .when(!step.place.is_empty(), |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(step.place)
                        .child(icon(Icon::ArrowRight, px(12.0), theme::text_subtle())),
                )
            });
            arriving(model, row, index + 1, at)
        }))
}

/// No project yet: one thing to do, and nothing else to look at.
fn open_project(model: &AppModel, cx: &mut Context<AppModel>) -> Div {
    let target = crate::flow::next_steps(model, cx)
        .into_iter()
        .next()
        .map_or(FlowTarget::OpenProject, |step| step.target);
    surface().child(
        div()
            .p(px(24.0))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(17.0))
                    .font_weight(theme::strong())
                    .child("Open a project to begin"),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(theme::text_muted())
                    .child(
                        "Everything that needs you, what runs and how the week went comes here, \
                         for every project you open.",
                    ),
            )
            .child(
                div()
                    .id("home-english-notice")
                    .debug_selector(|| "home-english-notice".into())
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child(ikore_core::sky_ui::SKY_INITIAL_ENGLISH_NOTICE),
            )
            .child(div().pt(px(6.0)).child(crate::widgets::small_btn(
                "home-open-project",
                "Open project",
                crate::widgets::ButtonVariant::Primary,
                true,
                cx,
                move |model, window, cx| model.run_next_step(target.clone(), window, cx),
            ))),
    )
}

// ------------------------------------------------------------------ the pulse of each project

/// A project nothing happened in lately takes no line: they are named together at the end.
fn is_quiet(project: &Project, now: Ms) -> bool {
    !project
        .runs()
        .any(|run| run.end_or(now) > now - strip::REACH)
}

fn pulses(model: &AppModel, at: Instant, cx: &mut Context<AppModel>) -> Div {
    let state = &model.home_v4;
    let now = state.now();
    let shown = state.shown();
    let (quiet, busy): (Vec<&Project>, Vec<&Project>) = shown
        .iter()
        .copied()
        .partition(|project| is_quiet(project, now));
    let counts: Vec<usize> = busy.iter().map(|project| project.now()[0]).collect();
    let running: usize = counts.iter().sum();
    let places = counts.iter().filter(|count| **count > 0).count();
    let about = match running {
        0 => "nothing runs now".to_owned(),
        running if places > 1 => format!("{running} running in {places} projects"),
        running => format!("{running} running"),
    };
    let width = f32::from(state.bounds.get().size.width).min(WIDEST) - 2.0 * MARGIN;
    let narrow = width > 1.0 && width < NARROW;
    let first = model.home_queue_shown().len() + 2;
    let any = !busy.is_empty();
    let lonely = busy.is_empty() && !quiet.is_empty();
    div()
        .debug_selector(|| "home-pulses".into())
        .flex()
        .flex_col()
        .child(arriving(
            model,
            title(
                "Project pulse",
                if state.loaded {
                    vec![about]
                } else {
                    Vec::new()
                },
            )
            .child(div().flex_1())
            .child(div().flex_shrink_0().child("last 8 hours"))
            .child(info_tip(
                "home-pulse",
                "Each run is a pulse that goes up with every agent that takes part. Orange \
                     waits for you, yellow waits for quota, and only what runs now is alive.",
            )),
            first,
            at,
        ))
        .child(
            surface()
                .when(!state.loaded && state.error.is_none(), |list| {
                    list.child(reading("Reading your projects…"))
                })
                .children(state.error.clone().map(|error| trouble(&error)))
                .children(busy.iter().enumerate().map(|(index, project)| {
                    let lane = lane(model, project, index, narrow, at, cx)
                        .child(crate::steady::mark(format!("lane:{}", project.id)));
                    arriving(model, lane, first + 1 + index, at)
                }))
                .when(any, |list| list.child(axis(now, narrow)))
                .when(lonely, |list| {
                    list.child(reading("Nothing ran in the last 8 hours."))
                })
                .when(state.loaded && shown.is_empty(), |list| {
                    list.child(reading("No project has been opened yet."))
                })
                .when(!quiet.is_empty() && shown.len() > 1, |list| {
                    list.child(resting(model, &quiet, cx))
                }),
        )
}

fn trouble(error: &str) -> Div {
    div()
        .debug_selector(|| "home-error".into())
        .px(px(PAD))
        .py(px(10.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .child(icon(Icon::TriangleAlert, px(13.0), theme::warning()))
        .child(div().min_w_0().truncate().child(format!(
            "The projects could not be read: {error}. Trying again."
        )))
}

/// The projects where nothing ran lately, in one line.
fn resting(model: &AppModel, quiet: &[&Project], cx: &mut Context<AppModel>) -> Div {
    let open = model.home_v4.show_quiet;
    let names: Vec<(String, String)> = quiet
        .iter()
        .map(|project| (project.id.clone(), project.name.clone()))
        .collect();
    div()
        .child(
            foot(
                "home-quiet",
                Icon::Folder,
                format!(
                    "{} without runs in this time",
                    words::count(quiet.len(), "project", "projects")
                ),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_color(theme::text_subtle())
                    .child(if open { "hide" } else { "show" }),
            )
            .on_click(cx.listener(|model, _, _, cx| {
                let shown = &mut model.home_v4.show_quiet;
                *shown = !*shown;
                cx.notify();
            })),
        )
        .when(open, |list| {
            list.child(
                div()
                    .px(px(PAD))
                    .pb(px(10.0))
                    .flex()
                    .flex_wrap()
                    .gap_x(px(16.0))
                    .gap_y(px(4.0))
                    .text_size(px(12.5))
                    .children(names.into_iter().map(|(id, name)| {
                        let selector = format!("home-quiet:{id}");
                        div()
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .text_color(theme::text_muted())
                            .cursor_pointer()
                            .hover(|name| name.text_color(theme::text()))
                            .on_click(cx.listener(move |model, _, _, cx| {
                                model.filter_home(Some(id.clone()), cx);
                            }))
                            .child(name)
                    })),
            )
        })
}

/// `1 running · 3 wait for you · 1 on quota`, each in the colour of its state.
fn lane_counts(project: &Project, narrow: bool) -> Div {
    let [running, needs, quota] = project.now();
    let mut said: Vec<(String, gpui::Rgba)> = Vec::new();
    if running > 0 {
        said.push((format!("{running} running"), theme::running()));
    }
    if needs > 0 {
        let words = if needs == 1 { "waits" } else { "wait" };
        said.push((format!("{needs} {words} for you"), theme::needs()));
    }
    if quota > 0 {
        said.push((format!("{quota} on quota"), theme::warning()));
    }
    let nothing = said.is_empty();
    let many = said.len();
    div()
        .flex()
        .flex_wrap()
        .gap(px(5.0))
        .text_size(px(12.0))
        .when(!narrow, |line| {
            line.w(px(PULSE_META)).flex_shrink_0().justify_end()
        })
        .children(said.into_iter().enumerate().map(|(index, (words, color))| {
            div()
                .flex()
                .gap(px(5.0))
                .child(div().text_color(theme::words(color)).child(words))
                .when(index + 1 < many, |part| {
                    part.child(div().text_color(theme::text_subtle()).child("·"))
                })
        }))
        .when(nothing && !narrow, |line| {
            line.child(div().text_color(theme::text_subtle()).child("nothing now"))
        })
}

fn lane(
    model: &AppModel,
    project: &Project,
    index: usize,
    narrow: bool,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> Div {
    let state = &model.home_v4;
    let now = state.now();
    let key = strip_key(&project.id);
    let run = |id: &str| project.pulses.run_by_id(id);
    let hot = state
        .hover
        .as_ref()
        .filter(|hover| hover.project == project.id)
        .and_then(|hover| run(&hover.run))
        .or_else(|| match &state.picked {
            Some(Picked::Run {
                project: of,
                run: id,
            }) if *of == project.id => run(id),
            _ => None,
        });
    let grown = state.arrived.map_or(1.0, |since| {
        ease_page(part(
            since,
            GROWS_AFTER + GROWS_STEP * index as u32,
            GROWS,
            at,
        ))
    });
    let look = Look {
        hot,
        beat: state.beat(at),
        grown,
    };
    let drawn = project.clone();
    let area = Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let (measured, moved, clicked) = (area.clone(), area.clone(), area);
    let find = |project: Project| {
        move |bounds: gpui::Bounds<gpui::Pixels>, position: gpui::Point<gpui::Pixels>, now: Ms| {
            let shapes = strip::shapes(&project, now, f32::from(bounds.size.width));
            let point = [
                f32::from(position.x - bounds.origin.x),
                f32::from(position.y - bounds.origin.y),
            ];
            let index = strip::hit(&shapes, point)?;
            Some(project.pulses.runs[index].data.id.clone())
        }
    };
    let (over, under) = (find(project.clone()), find(project.clone()));
    let (hover_id, click_id, filter_id) =
        (project.id.clone(), project.id.clone(), project.id.clone());
    let strip_selector = key.clone();
    let name_selector = format!("home-project:{}", project.id);
    let only = state.filter.as_deref() == Some(project.id.as_str());
    let places = state.places.clone();
    let place_key = key.clone();
    let name = div()
        .id(SharedString::from(name_selector.clone()))
        .debug_selector(move || name_selector.clone())
        .tab_index(0)
        .w(px(PULSE_NAME))
        .flex_shrink_0()
        .min_w_0()
        .cursor_pointer()
        .hover(|name| name.text_color(theme::accent()))
        .focus_visible(|name| name.text_color(theme::accent()))
        .tooltip(text_tooltip(if only {
            "Show every project again".to_owned()
        } else {
            format!("Show only {}", project.name)
        }))
        .on_click(cx.listener(move |model, _, _, cx| {
            model.filter_home((!only).then(|| filter_id.clone()), cx);
        }))
        .child(
            div()
                .truncate()
                .text_size(px(13.0))
                .font_weight(theme::strong())
                .child(project.name.clone()),
        )
        .children(
            project
                .branch
                .clone()
                .map(|branch| mono(branch).w_full().min_w_0().truncate()),
        );
    div()
        .relative()
        .flex_shrink_0()
        .h(px(if narrow { 66.0 } else { 52.0 }))
        .px(px(PAD))
        .when(index > 0, |lane| lane.divider(Side::Top))
        .flex()
        .items_center()
        .gap(px(12.0))
        .children(flash(model, &key, at).map(light))
        .child(name)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(key))
                        .debug_selector(move || strip_selector.clone())
                        .w_full()
                        .h(px(strip::HEIGHT))
                        .when(hot.is_some() && state.hover.is_some(), |strip| {
                            strip.cursor_pointer()
                        })
                        .child(
                            canvas(
                                move |bounds, _, _| measured.set(bounds),
                                move |bounds, _, window, cx| {
                                    if !window.content_mask().bounds.intersects(&bounds) {
                                        return;
                                    }
                                    let width = f32::from(bounds.size.width);
                                    let shapes = strip::shapes(&drawn, now, width);
                                    let mut pen = Pen::new(window, cx, bounds);
                                    strip::paint(&mut pen, &shapes, width, &look);
                                },
                            )
                            .size_full(),
                        )
                        .on_mouse_move(cx.listener(
                            move |model, event: &gpui::MouseMoveEvent, _, cx| {
                                let now = model.home_v4.now();
                                let found = over(moved.get(), event.position, now);
                                let hover = found.map(|run| Hover {
                                    project: hover_id.clone(),
                                    run,
                                    at: event.position,
                                });
                                if model.home_v4.hover != hover {
                                    model.home_v4.hover = hover;
                                    cx.notify();
                                }
                            },
                        ))
                        .on_hover(cx.listener(|model, over: &bool, _, cx| {
                            if !over && model.home_v4.hover.take().is_some() {
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(
                            move |model, event: &gpui::ClickEvent, window, cx| {
                                let now = model.home_v4.now();
                                let bounds = clicked.get();
                                let Some(run) = under(bounds, event.position(), now) else {
                                    return;
                                };
                                // The trip grows from the pulse, not from the whole strip.
                                let around = pulse_place(model, &click_id, &run, bounds, now);
                                places.borrow_mut().insert(place_key.clone(), around);
                                model.pick_on_home(
                                    Some(Picked::Run {
                                        project: click_id.clone(),
                                        run: run.clone(),
                                    }),
                                    cx,
                                );
                                let go = Go::Run {
                                    project: click_id.clone(),
                                    run,
                                    review: false,
                                };
                                model.go_from_home(go, &place_key, window, cx);
                            },
                        )),
                )
                .when(narrow, |column| column.child(lane_counts(project, true))),
        )
        .when(!narrow, |lane| lane.child(lane_counts(project, false)))
}

/// Where a pulse is on the window.
fn pulse_place(
    model: &AppModel,
    project: &str,
    run: &str,
    strip: gpui::Bounds<gpui::Pixels>,
    now: Ms,
) -> gpui::Bounds<gpui::Pixels> {
    let found = model.home_v4.project(project).and_then(|project| {
        let index = project.pulses.run_by_id(run)?;
        strip::shapes(project, now, f32::from(strip.size.width))
            .into_iter()
            .find(|shape| shape.run == index)
    });
    let Some(shape) = found else {
        return strip;
    };
    gpui::Bounds::new(
        gpui::point(strip.origin.x + px(shape.from()), strip.origin.y),
        gpui::size(px((shape.to() - shape.from()).max(24.0)), strip.size.height),
    )
}

/// The hours, once for every project.
fn axis(now: Ms, narrow: bool) -> Div {
    div()
        .flex_shrink_0()
        .h(px(24.0))
        .px(px(PAD))
        .divider(Side::Top)
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(div().w(px(PULSE_NAME)).flex_shrink_0())
        .child(
            div().flex_1().min_w_0().h_full().child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        use crate::pulsations_v4::pen::{Align, Ink};
                        let width = f32::from(bounds.size.width);
                        let mut pen = Pen::new(window, cx, bounds);
                        let ink = Ink::new(10.5, theme::text_subtle()).mono();
                        for (x, hour) in strip::hours(now, width) {
                            pen.write(&hour, [x, 16.0], ink, Align::Centre, None);
                        }
                        let now = Ink::new(10.5, theme::text_muted()).mono();
                        pen.write("now", [width - 9.0, 16.0], now, Align::Right, None);
                    },
                )
                .size_full(),
            ),
        )
        .when(!narrow, |axis| {
            axis.child(div().w(px(PULSE_META)).flex_shrink_0())
        })
}

/// What the pulse under the pointer was.
fn tip(model: &AppModel) -> Option<AnyElement> {
    let state = &model.home_v4;
    let hover = state.hover.as_ref()?;
    let project = state.project(&hover.project)?;
    let run = &project.pulses.runs[project.pulses.run_by_id(&hover.run)?];
    let now = state.now();
    let current = run.state_at(now);
    let took = duration(run.end_or(now) - run.data.start_ms);
    let about = match run.data.end_ms {
        None => format!("{} · began {took} ago", current.words()),
        Some(end) => format!("{} at {} · took {took}", current.words(), clock(end)),
    };
    let who = run
        .agents()
        .filter(|agent| agent.summary.is_some())
        .last()
        .and_then(|agent| Some(format!("{}: {}", agent.name, agent.summary.as_ref()?)));
    let area = state.bounds.get();
    let (x, y) = (
        f32::from(hover.at.x - area.origin.x),
        f32::from(hover.at.y - area.origin.y),
    );
    let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
    let right = x + 16.0 + TIP < width;
    let below = y < height * 0.6;
    let sheet = sheet::look(div())
        .debug_selector(|| "home-tip".into())
        .max_w(px(TIP))
        .px(px(12.0))
        .py(px(9.0))
        .flex()
        .flex_col()
        .gap(px(3.0))
        .text_size(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(7.0))
                .child(state_mark("home-tip-mark", mark_of(current), px(13.0)))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(13.0))
                        .font_weight(theme::strong())
                        .child(run.label()),
                )
                .children(run.data.branch.clone().map(|branch| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme::text_subtle())
                        .child(branch)
                })),
        )
        .children(run.data.title.clone())
        .child(div().text_color(theme::text_muted()).child(about))
        .children(who.map(|who| {
            div()
                .line_clamp(2)
                .text_color(theme::text_muted())
                .child(who)
        }));
    let place = div().absolute().w(px(TIP)).flex();
    let place = if right {
        place.left(px(x + 16.0)).justify_start()
    } else {
        place.left(px((x - 14.0 - TIP).max(6.0))).justify_end()
    };
    let place = if below {
        place.top(px(y + 16.0))
    } else {
        place.bottom(px(height - y + 12.0))
    };
    Some(place.child(sheet).into_any_element())
}

// ------------------------------------------------------------------ since you left

/// Minutes stop mattering after a night away.
fn away_words(away: Ms) -> String {
    use crate::pulsations_v4::history::HOUR;
    if away >= 10 * HOUR {
        duration((away + HOUR / 2) / HOUR * HOUR)
    } else {
        duration(away)
    }
}

fn since(model: &AppModel, at: Instant, cx: &mut Context<AppModel>) -> Option<Div> {
    let state = &model.home_v4;
    // Before a first real absence, nothing happened and nobody left.
    if !state.loaded || (state.lines.is_empty() && state.away().is_none()) {
        return None;
    }
    let now = state.now();
    let (words, about) = match state.away() {
        Some(away) => (
            since_words(state.since(), now),
            vec![format!("you were away for {}", away_words(away))],
        ),
        None => ("In the last day".to_owned(), Vec::new()),
    };
    let first = model.home_queue_shown().len() + state.shown().len().min(4) + 3;
    let mut index = 0;
    let mut groups: Vec<AnyElement> = Vec::new();
    for group in Group::ALL {
        let lines: Vec<&Line> = state
            .lines
            .iter()
            .filter(|line| line.group == group)
            .collect();
        if lines.is_empty() {
            continue;
        }
        let rows: Vec<AnyElement> = lines
            .into_iter()
            .map(|told| {
                index += 1;
                arriving(model, line(model, told, at, cx), first + index, at).into_any_element()
            })
            .collect();
        groups.push(
            div()
                .flex_shrink_0()
                .when(!groups.is_empty(), |group| group.divider(Side::Top))
                .flex()
                .child(
                    div()
                        .w(px(PAD + 78.0))
                        .flex_shrink_0()
                        .pl(px(PAD))
                        .pt(px(9.0))
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(group.words()),
                )
                .child(div().flex_1().min_w_0().py(px(1.0)).children(rows))
                .into_any_element(),
        );
    }
    let nothing = groups.is_empty();
    Some(
        div()
            .debug_selector(|| "home-since".into())
            .flex()
            .flex_col()
            .child(arriving(
                model,
                title(words, about).child(info_tip(
                    "home-since",
                    "The app writes this from what it recorded, without a model. What you already \
                     opened is dimmed.",
                )),
                first,
                at,
            ))
            .child(surface().children(groups).when(nothing, |list| {
                list.child(reading("Nothing happened in this time."))
            })),
    )
}

fn line(
    model: &AppModel,
    told: &Line,
    at: Instant,
    cx: &mut Context<AppModel>,
) -> gpui::Stateful<Div> {
    let seen = model.home_v4.has_seen(told);
    let picked = model.home_v4.picked == Some(Picked::Line(told.id.clone()));
    let key = line_key(&told.id);
    let selector = key.clone();
    let group = SharedString::from(key.clone());
    let (pick, go) = (told.id.clone(), told.id.clone());
    let ink = if seen && !picked {
        theme::text_subtle()
    } else {
        theme::text()
    };
    let dot = match (told.group, seen) {
        (_, true) => theme::border_strong(),
        (Group::Ideas, _) => theme::accent(),
        (Group::Failed, _) => theme::danger(),
        (Group::Delivered, _) => theme::success(),
        _ => theme::gray(),
    };
    let button = format!("home-go:{}", told.id);
    let button_selector = button.clone();
    let name = told
        .project
        .as_ref()
        .map_or("all", |(_, name)| name.as_str());
    div()
        .id(SharedString::from(key.clone()))
        .debug_selector(move || selector.clone())
        .group(group.clone())
        .relative()
        .h(px(32.0))
        .my(px(1.0))
        // What is under the pointer reaches past the dot, as a line of a list does.
        .ml(px(-10.0))
        .mr(px(6.0))
        .pl(px(10.0))
        .pr(px(2.0))
        .rounded(px(7.0))
        .row_corners()
        .flex()
        .items_center()
        .gap(px(GAP))
        .text_size(px(13.0))
        .cursor_pointer()
        .hover(|row| row.bg(theme::hover_bg()))
        .when(picked, |row| row.bg(theme::accent_soft()))
        .on_click(cx.listener(move |model, _, _, cx| {
            model.pick_on_home(Some(Picked::Line(pick.clone())), cx);
        }))
        .child(placed(model, key.clone()))
        .children(flash(model, &key, at).map(light))
        .child(div().size(px(7.0)).flex_shrink_0().rounded_full().bg(dot))
        .child(
            project_name(name).when(seen || told.project.is_none(), |name| {
                name.text_color(theme::text_subtle())
            }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme::words(ink))
                .child(told.words.clone()),
        )
        .children((told.aim != Aim::Nowhere).then(|| {
            div()
                .id(SharedString::from(button))
                .debug_selector(move || button_selector.clone())
                .tab_index(0)
                .flex_shrink_0()
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(theme::RADIUS_BTN))
                .control_corners()
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                // The way there shows when the line is looked at (`N189`).
                .when(!picked, |button| button.opacity(0.0))
                .group_hover(group, |button| button.opacity(1.0))
                .focus_visible(|button| button.opacity(1.0).text_color(theme::text()))
                .hover(|button| button.bg(theme::surface_hover()).text_color(theme::text()))
                .on_click(cx.listener(move |model, _, window, cx| {
                    cx.stop_propagation();
                    model.follow_home_line(&go, window, cx);
                }))
                .child(told.aim.words())
                .child(icon(Icon::ArrowRight, px(12.0), theme::text_muted()))
        }))
}

// ------------------------------------------------------------------ the week

/// Its chart, the number, what it counts, its days and its colour.
type Number = (Chart, String, String, Vec<Option<f32>>, gpui::Rgba);

fn week(model: &AppModel, at: Instant, cx: &mut Context<AppModel>) -> Div {
    let state = &model.home_v4;
    let week = &state.week;
    let quiet = theme::text_muted();
    let count = |values: &[usize]| values.iter().map(|value| Some(*value as f32)).collect();
    let tokens = week
        .input
        .iter()
        .zip(&week.output)
        .map(|(input, output)| Some((input + output) as f32))
        .collect();
    let percent = |part: f32| format!("{}%", (part * 100.0).round());
    let before = week
        .rework_before
        .filter(|before| {
            week.rework_all
                .is_some_and(|now| percent(now) != percent(*before))
        })
        .map(|before| format!(" · was {}", percent(before)));
    let failed = week.all_failed();
    let numbers: [Number; 5] = [
        (
            Chart::Tokens,
            compact(week.tokens()),
            "tokens".into(),
            tokens,
            quiet,
        ),
        (
            Chart::Runs,
            week.all_runs().to_string(),
            if week.all_runs() == 1 { "run" } else { "runs" }.into(),
            count(&week.runs),
            quiet,
        ),
        (
            Chart::Failures,
            failed.to_string(),
            "failed".into(),
            count(&week.failed),
            if failed > 0 { theme::danger() } else { quiet },
        ),
        (
            Chart::Typical,
            week.typical_all.map_or("–".into(), duration),
            "typical pulsation".into(),
            week.typical
                .iter()
                .map(|time| time.map(|time| time as f32))
                .collect(),
            quiet,
        ),
        (
            Chart::Rework,
            week.rework_all.map_or("–".into(), percent),
            format!("rework{}", before.unwrap_or_default()),
            week.rework.clone(),
            quiet,
        ),
    ];
    let scope = match state.filter.as_deref().and_then(|id| state.project(id)) {
        Some(only) => format!("only {}", only.name),
        None if state.projects.len() > 1 => "every project".into(),
        None => String::new(),
    };
    let on_week = state.tab == super::Tab::Week && !model.context_rail_collapsed(cx);
    div()
        .debug_selector(|| "home-week".into())
        .flex()
        .flex_col()
        .child(
            title(
                "This week",
                if scope.is_empty() {
                    Vec::new()
                } else {
                    vec![scope]
                },
            )
            .child(info_tip(
                "home-week",
                "The last seven days. A typical pulsation is the median, without the time it \
                 waited for you. Rework is the part of the runs where an agent had to go back.",
            ))
            .child(div().flex_1())
            .child(
                div()
                    .id("home-week-charts")
                    .debug_selector(|| "home-week-charts".into())
                    .tab_index(0)
                    .flex_shrink_0()
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .row_corners()
                    .cursor_pointer()
                    .hover(|link| link.text_color(theme::text()).bg(theme::hover_bg()))
                    .focus_visible(|link| link.text_color(theme::text()).bg(theme::hover_bg()))
                    .on_click(cx.listener(|model, _, _, cx| model.show_home_chart(None, cx)))
                    .child("See the charts"),
            ),
        )
        .child(
            surface()
                .flex_row()
                .flex_wrap()
                .children(numbers.into_iter().enumerate().map(
                    |(index, (chart, value, label, points, ink))| {
                        let selector = format!("home-number:{}", super::panel::chart_id(chart));
                        let picked = on_week && state.chart == Some(chart);
                        div()
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .tab_index(0)
                            .relative()
                            .flex_1()
                            .min_w(px(148.0))
                            .px(px(PAD))
                            .py(px(10.0))
                            .when(index > 0, |cell| cell.divider(Side::Left))
                            .cursor_pointer()
                            .hover(|cell| cell.bg(theme::hover_bg()))
                            .focus_visible(|cell| cell.bg(theme::hover_bg()))
                            // The number the panel draws is held by a line, as a tab is.
                            .when(picked, |cell| {
                                cell.child(
                                    div()
                                        .absolute()
                                        .left(px(PAD))
                                        .right(px(PAD))
                                        .bottom_0()
                                        .h(px(2.0))
                                        .rounded_t(px(2.0))
                                        .bg(theme::accent()),
                                )
                            })
                            .on_click(cx.listener(move |model, _, _, cx| {
                                model.show_home_chart(Some(chart), cx);
                            }))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(17.0))
                                            .line_height(px(23.0))
                                            .font_weight(theme::strong())
                                            .child(value),
                                    )
                                    .child(super::charts::spark(points, ink)),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(theme::text_muted())
                                    .child(label),
                            )
                    },
                )),
        )
        .map(|band| arriving(model, band, STEPS, at))
}

// ------------------------------------------------------------------ the top line

/// Every project, or one (`QH2`, `R78`): what the Home shows, never what is open.
pub(crate) fn project_filter(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.home_v4;
    let only = state.filter.as_deref().and_then(|id| state.project(id));
    let bounds = Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
    let (measured, keyed) = (bounds.clone(), bounds.clone());
    let ink = if only.is_some() {
        theme::accent()
    } else {
        theme::text_muted()
    };
    div()
        .id("home-filter")
        .debug_selector(|| "home-filter".into())
        .relative()
        .flex_shrink_0()
        .tab_index(0)
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(if only.is_some() {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .flex()
        .items_center()
        .gap(px(5.0))
        .text_size(px(12.5))
        .text_color(if only.is_some() {
            theme::accent()
        } else {
            theme::text()
        })
        .cursor_pointer()
        .hover(|chip| chip.bg(theme::surface_hover()))
        .focus_visible(|chip| chip.border_color(theme::accent()))
        .control_space(9., 0., theme::accent())
        .child(
            canvas(move |area, _, _| measured.set(area), |_, _, _, _| {})
                .absolute()
                .size_full(),
        )
        .child(icon(Icon::Repo, px(12.0), ink))
        .child(
            div()
                .max_w(px(180.0))
                .truncate()
                .child(only.map_or_else(|| "All projects".to_owned(), |only| only.name.clone())),
        )
        .child(icon(Icon::ChevronDown, px(11.0), ink))
        .on_click(
            cx.listener(move |model, event: &gpui::ClickEvent, window, cx| {
                if !crate::select_menu::released_key(event) {
                    model.open_select("home-filter", bounds.get(), window, cx);
                }
            }),
        )
        .on_key_down(cx.listener(move |model, event: &KeyDownEvent, window, cx| {
            if matches!(event.keystroke.key.as_str(), "enter" | "space" | "down") {
                model.open_select("home-filter", keyed.get(), window, cx);
                cx.stop_propagation();
            }
        }))
        .into_any_element()
}

/// Finds runs, agents, what waits and projects, whatever the filter shows.
pub(crate) fn search(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.home_v4;
    let Some(input) = state.search.clone() else {
        return div().into_any_element();
    };
    let written = !state.query.is_empty();
    let found = state.search_open.then(|| results(model, cx));
    div()
        .id("home-search")
        .debug_selector(|| "home-search".into())
        .relative()
        .w(px(SEARCH))
        .flex_shrink_0()
        .capture_key_down(cx.listener(|model, event: &KeyDownEvent, window, cx| {
            let state = &mut model.home_v4;
            match event.keystroke.key.as_str() {
                "escape" => {
                    model.clear_home_search(cx);
                    model.shell_focus.focus(window);
                }
                "enter" if state.search_open => {
                    let pick = state.search_pick;
                    model.shell_focus.focus(window);
                    model.pick_found_on_home(pick, cx);
                }
                "down" | "up" if state.search_open => {
                    let down = event.keystroke.key == "down";
                    let count = model.home_found().len().min(SEARCH_ROWS);
                    if count > 0 {
                        let pick = &mut model.home_v4.search_pick;
                        *pick = (*pick + if down { 1 } else { count - 1 }) % count;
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
                        "home-search-clear",
                        Icon::X,
                        "Clear the search",
                        true,
                        cx,
                        |model, _, cx| model.clear_home_search(cx),
                    )),
            )
        })
        .children(found)
        .into_any_element()
}

fn results(model: &AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.home_v4;
    let now = state.now();
    let found = model.home_found();
    let nothing = found.is_empty();
    let rows: Vec<AnyElement> = found
        .into_iter()
        .take(SEARCH_ROWS)
        .enumerate()
        .filter_map(|(index, found)| {
            let (glyph, words, aside) = match &found {
                Found::Project(id) => (
                    icon(Icon::Repo, px(13.0), theme::text_muted()).into_any_element(),
                    state.project(id)?.name.clone(),
                    "project".to_owned(),
                ),
                Found::Need(id) => {
                    let item = model.needs_you.item(id)?;
                    (
                        mark_glyph(format!("home-found-{index}"), words::mark(item)),
                        words::title(item),
                        item.project_name.clone(),
                    )
                }
                Found::Run { project, run } => {
                    let project = state.project(project)?;
                    let run = &project.pulses.runs[project.pulses.run_by_id(run)?];
                    let title = run.data.title.as_ref();
                    (
                        state_mark(
                            format!("home-found-{index}"),
                            mark_of(run.state_at(now)),
                            px(13.0),
                        ),
                        match title {
                            Some(title) => format!("{} · {title}", run.label()),
                            None => run.label(),
                        },
                        project.name.clone(),
                    )
                }
            };
            let selector = format!("home-found:{index}");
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
                            model.pick_found_on_home(index, cx);
                        }),
                    )
                    .child(glyph)
                    .child(div().flex_1().min_w_0().truncate().child(words))
                    .child(
                        div()
                            .flex_shrink_0()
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
            .debug_selector(|| "home-results".into())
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
