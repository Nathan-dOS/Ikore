//! The right panel of the Observatory (`R19`): the Sky, the note that is open and the Star chosen
//! in it, each with its next step first.

use gpui::{
    AnyElement, Context, FontWeight, SharedString, canvas, div, linear_color_stop, linear_gradient,
    prelude::*, px,
};
use ikore_core::persistence_service::LogRunStatus;
use ikore_core::sky_survey::{NoteChange, SurveySource, SurveyStar};
use ikore_core::sky_ui::SkyStarState;

use super::charge::{Stage, counted, thousands};
use super::chart::{Galaxy, Kind, Note, Reader, RegionId, broken, percent};
use super::view::{ago, state_words};
use super::{ObservatoryV4, PanelTab};
use crate::app_model::AppModel;
use crate::appearance::geometry::{Side, Surface};
use crate::appearance::profiles;
use crate::icons::Icon;
use crate::pipelines_v4::world::Rect;
use crate::pulsations_v4::pen::Pen;
use crate::theme;
use crate::widgets::{
    ButtonVariant, StateMark, icon, info_tip, small_btn, small_icon_button, state_mark,
};

/// Rows of a list before it says how many more there are.
const ROWS: usize = 7;
const LINES: usize = 12;

pub(crate) fn panel(model: &AppModel, hide: AnyElement, cx: &mut Context<AppModel>) -> AnyElement {
    let state = &model.observatory_v4;
    let galaxy = state.galaxy.as_deref();
    let note = galaxy
        .zip(state.open_note())
        .map(|(galaxy, note)| &galaxy.notes[note]);
    let star = note
        .zip(state.star)
        .and_then(|(note, star)| note.stars.get(star));
    let tab = match state.panel_tab {
        PanelTab::Star if star.is_none() => PanelTab::Note,
        tab => tab,
    };
    let tab = if tab != PanelTab::Sky && note.is_none() {
        PanelTab::Sky
    } else {
        tab
    };
    // What waits in the files of the Sky is seen from a note too.
    let sky = match model.sky.attention_count() {
        count if count > 0 && tab != PanelTab::Sky => format!("Sky ({count})"),
        _ => "Sky".to_owned(),
    };
    let named = note.map_or_else(|| "Note".to_owned(), |note| note.title.clone());
    let tabs = [
        (PanelTab::Sky, "sky", sky, true),
        (PanelTab::Note, "note", named, note.is_some()),
        (PanelTab::Star, "star", "Star".to_owned(), star.is_some()),
    ]
    .map(|(each, id, label, enabled)| {
        let frame = crate::work_panel::tab_frame(format!("sky-panel:{id}"), tab == each)
            .child(div().max_w(px(130.0)).truncate().child(label));
        if enabled {
            frame
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.observatory_v4.panel_tab = each;
                    model.scroll_sky_panel_to_top();
                    cx.notify();
                }))
                .into_any_element()
        } else if profiles::active().is_v4() {
            frame.opacity(0.35).cursor_default().into_any_element()
        } else {
            frame
                .text_color(theme::text_subtle())
                .cursor_default()
                .into_any_element()
        }
    });
    // Another thing on the panel is another page: only what grows by itself is held still.
    let page = match (tab, note, star) {
        (PanelTab::Star, _, Some(star)) => format!("star:{}", star.id),
        (PanelTab::Note, Some(note), _) => format!("note:{}", note.id),
        _ => format!(
            "sky:{:?}:{:?}:{:?}",
            state.project_id,
            state.branch,
            state.reading.as_ref().map(|reading| &reading.reader),
        ),
    };
    let (top, body) = match (tab, galaxy, note, star) {
        (PanelTab::Star, Some(galaxy), Some(note), Some(star)) => (
            star_head(state, note, star),
            star_tab(model, galaxy, note, star, cx),
        ),
        (PanelTab::Note, Some(galaxy), Some(note), _) => {
            (note_head(galaxy, note), note_tab(model, galaxy, note, cx))
        }
        _ => (sky_head(model, galaxy, cx), sky_tab(model, galaxy, cx)),
    };
    div()
        .id("sky-panel")
        .debug_selector(|| "sky-panel".into())
        .when_some(state.focus_handles.panel(), |panel, focus| {
            panel.track_focus(focus)
        })
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .line_height(gpui::relative(1.4))
        .child(
            div()
                .id("work-panel-tabs")
                .debug_selector(|| "work-panel-tabs".into())
                .flex_shrink_0()
                .h(px(38.0))
                .px(px(6.0))
                .divider(Side::Bottom)
                .flex()
                .items_center()
                .children(tabs)
                .child(div().flex_1())
                .child(hide),
        )
        .child(
            crate::steady::steady(
                "sky-panel-steady",
                page,
                div()
                    .id("sky-panel-scroll")
                    .debug_selector(|| "sky-panel-scroll".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .child(top)
                    .children(body),
            )
            .scroll(&state.panel_scroll),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ pieces

fn head(
    kind: String,
    mark: Option<AnyElement>,
    title: String,
    meta: Vec<AnyElement>,
) -> AnyElement {
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(10.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .truncate()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(kind),
        )
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .children(mark.map(|mark| div().pt(px(3.0)).child(mark)))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(16.0))
                        .line_height(gpui::relative(1.3))
                        .font_weight(theme::strong())
                        .line_clamp(5)
                        .child(title),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(10.0))
                .gap_y(px(5.0))
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .children(meta),
        )
        .into_any_element()
}

fn section(title: impl Into<SharedString>, aside: Vec<AnyElement>) -> gpui::Div {
    let title: SharedString = title.into();
    div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(12.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(crate::steady::mark(title.clone()))
        .child(
            div()
                .pb(px(4.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .font_weight(theme::strong())
                .text_color(theme::text_muted())
                .child(title.clone())
                .children(aside),
        )
}

fn number(count: usize) -> AnyElement {
    div()
        .font_family(theme::code_font())
        .font_weight(FontWeight::NORMAL)
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(thousands(count))
        .into_any_element()
}

/// The ground of what comes next.
pub(crate) fn next_card() -> gpui::Div {
    div()
        .p(px(10.0))
        .rounded(px(9.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .gap(px(8.0))
}

fn say(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_size(px(13.0))
        .line_height(gpui::relative(1.45))
        .child(text.into())
        .into_any_element()
}

fn quiet(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(12.0))
        .line_height(gpui::relative(1.45))
        .text_color(theme::text_muted())
        .child(text.into())
}

fn buttons(all: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .children(all)
        .into_any_element()
}

fn words(text: impl Into<SharedString>) -> AnyElement {
    div().child(text.into()).into_any_element()
}

fn mono(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .font_family(theme::code_font())
        .text_size(px(12.0))
        .child(text.into())
}

pub(crate) fn amber_chip_div(text: String) -> gpui::Div {
    div()
        .flex_shrink_0()
        .h(px(19.0))
        .px(px(7.0))
        .rounded_full()
        .bg(theme::pill_ground(
            theme::amber(),
            theme::mix(theme::amber(), theme::surface(), 0.16),
        ))
        .flex()
        .items_center()
        .text_size(px(11.5))
        .text_color(theme::words(theme::amber()))
        .child(text)
}

fn amber_chip(text: String) -> AnyElement {
    amber_chip_div(text).into_any_element()
}

fn kv(key: &'static str, value: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .gap(px(10.0))
        .py(px(2.0))
        .text_size(px(12.5))
        .child(
            div()
                .w(px(88.0))
                .flex_shrink_0()
                .text_color(theme::text_muted())
                .child(key),
        )
        .child(div().flex_1().min_w_0().child(value))
        .into_any_element()
}

fn path_words(path: &str) -> AnyElement {
    mono(path.to_owned()).into_any_element()
}

/// A line of a list: a mark, what it is and a word about it.
struct Entry {
    id: String,
    mark: AnyElement,
    title: String,
    chip: Option<AnyElement>,
    end: String,
    chosen: bool,
    /// The note it is about, which lights up in the Sky under the pointer.
    points: Option<usize>,
}

fn entry(
    line: Entry,
    cx: &mut Context<AppModel>,
    pick: impl Fn(&mut AppModel, &mut Context<AppModel>) + 'static,
) -> AnyElement {
    let selector = line.id.clone();
    let points = line.points;
    let v4 = profiles::active().is_v4();
    div()
        .id(SharedString::from(line.id.clone()))
        .child(crate::steady::mark(line.id))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .mx(px(-7.0))
        .px(px(6.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .row_corners()
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(move |style| {
            if v4 {
                style.border_color(theme::accent())
            } else {
                style
                    .border_2()
                    .border_color(theme::accent())
                    .px(px(5.0))
                    .py(px(3.0))
            }
        })
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_hover()))
        .when(line.chosen, |line| line.bg(theme::accent_soft()))
        .when_some(points, |line, note| {
            line.on_hover(cx.listener(move |model, inside: &bool, _, cx| {
                let pointed = &mut model.observatory_v4.pointed;
                if *inside {
                    *pointed = Some(note);
                } else {
                    pointed.take_if(|known| *known == note);
                }
                cx.notify();
            }))
        })
        .on_click(cx.listener(move |model, _, _, cx| pick(model, cx)))
        .child(line.mark)
        .child(div().flex_1().min_w_0().truncate().child(line.title))
        .children(line.chip)
        .child(
            div()
                .flex_shrink_0()
                .max_w(px(120.0))
                .truncate()
                .font_family(theme::code_font())
                .text_size(px(11.0))
                .text_color(theme::text_subtle())
                .child(line.end),
        )
        .into_any_element()
}

fn more(count: usize) -> AnyElement {
    div()
        .pt(px(4.0))
        .text_size(px(12.0))
        .text_color(theme::text_subtle())
        .child(format!("and {} more", thousands(count)))
        .into_any_element()
}

/// A Star as the Sky draws it, small, in the colours of the theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Mark {
    State(SkyStarState),
    /// An agent reads it now.
    Live,
}

pub(crate) fn star_mark(mark: Mark) -> AnyElement {
    div()
        .size(px(16.0))
        .flex_shrink_0()
        .child(
            canvas(
                |_, _, _| {},
                move |area, _, window, cx| {
                    let mut pen = Pen::new(window, cx, area);
                    let (ink, amber) = (theme::text(), theme::amber());
                    let half = |color| crate::pipelines_v4::thumb::faded(color, 0.5);
                    let middle = [8.0, 8.0];
                    let ring = |pen: &mut Pen<'_>, radius: f32, color, dashed| {
                        let area =
                            Rect::new(8.0 - radius, 8.0 - radius, radius * 2.0, radius * 2.0);
                        let clear = crate::pipelines_v4::thumb::faded(color, 0.0);
                        pen.frame(area, radius, clear, 1.2, color, dashed);
                    };
                    match mark {
                        Mark::State(SkyStarState::Verified) => {
                            pen.level(2.2, 13.8, 8.0, 0.8, half(ink));
                            pen.upright(8.0, 2.2, 13.8, 0.8, half(ink));
                            pen.disc(middle, 2.4, ink);
                        }
                        Mark::State(SkyStarState::Pending) => ring(&mut pen, 3.4, ink, false),
                        Mark::State(SkyStarState::Unverified) => pen.disc(middle, 2.4, half(ink)),
                        Mark::State(SkyStarState::Stale) => {
                            pen.disc(middle, 2.4, amber);
                            ring(&mut pen, 5.8, amber, false);
                        }
                        Mark::State(SkyStarState::Quarantined) => {
                            pen.disc(middle, 2.0, half(amber));
                            ring(&mut pen, 5.8, amber, true);
                        }
                        Mark::Live => {
                            pen.disc(middle, 2.4, ink);
                            ring(&mut pen, 6.0, theme::running(), false);
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

fn run_mark(id: &str, status: LogRunStatus) -> AnyElement {
    let mark = match status {
        LogRunStatus::Queued => StateMark::Queued,
        LogRunStatus::Running => StateMark::Running,
        LogRunStatus::NeedsYou => StateMark::NeedsYou,
        LogRunStatus::Quota => StateMark::WaitingQuota,
        LogRunStatus::Done => StateMark::Done,
        LogRunStatus::Failed => StateMark::Failed,
        LogRunStatus::Cancelled => StateMark::Cancelled,
    };
    state_mark(format!("sky-reader:{id}"), mark, px(14.0))
}

/// What asking for something answered, under what asked.
fn said(state: &ObservatoryV4, of: &'static str) -> Option<AnyElement> {
    let (_, text) = state.said.as_ref().filter(|(what, _)| *what == of)?;
    Some(
        quiet(text.clone())
            .debug_selector(move || format!("sky-said:{of}"))
            .into_any_element(),
    )
}

// ------------------------------------------------------------------ the Sky

fn sky_head(model: &AppModel, galaxy: Option<&Galaxy>, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(galaxy) = galaxy else {
        let name = model.observatory_project_name(cx);
        return head(
            format!("Observatory · {name}"),
            None,
            format!("The Sky of {name}"),
            Vec::new(),
        );
    };
    let branch = galaxy
        .branch
        .clone()
        .or_else(|| model.active_branch_name(cx));
    let mut kind = format!("Observatory · {}", galaxy.name);
    if let Some(branch) = branch {
        kind.push_str(&format!(" · {branch}"));
    }
    if model.observatory_v4.branch.is_some() {
        kind.push_str(" (read-only)");
    }
    let mut meta = Vec::new();
    let host = model.sky.coverage_line().map(str::to_owned);
    let charted = host
        .filter(|_| model.observatory_v4.branch.is_none())
        .or_else(|| galaxy.charted().map(|part| format!("Sky: {part} charted")));
    if let Some(charted) = charted {
        meta.push(
            div()
                .h(px(20.0))
                .px(px(8.0))
                .rounded_full()
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::surface_raised())
                .flex()
                .items_center()
                .text_size(px(11.5))
                .debug_selector(|| "sky-coverage-label".into())
                .child(charted)
                .into_any_element(),
        );
    }
    meta.push(words(counted(galaxy.notes.len(), "note", "notes")));
    meta.push(words(counted(galaxy.stars, "Star", "Stars")));
    head(kind, None, format!("The Sky of {}", galaxy.name), meta)
}

fn sky_tab(
    model: &AppModel,
    galaxy: Option<&Galaxy>,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.observatory_v4;
    let mut all: Vec<AnyElement> = Vec::new();
    let read_only = state.branch.is_some();
    let attention = if read_only {
        Vec::new()
    } else {
        crate::sky_view::attention(model, cx)
    };
    if let Some(galaxy) = galaxy {
        if let Some(reader) = state.reader() {
            all.push(reading_section(state, galaxy, reader, cx));
        } else if !galaxy.notes.is_empty() {
            all.push(next_step(state, galaxy, read_only, cx));
        }
    }
    if !attention.is_empty() {
        all.push(
            section("Waits for you", Vec::new())
                .debug_selector(|| "sky-attention".into())
                .gap(px(8.0))
                .children(attention)
                .into_any_element(),
        );
    }
    let Some(galaxy) = galaxy else {
        return all;
    };
    // A Sky without notes says in its middle how it begins, and how its load goes.
    if !galaxy.notes.is_empty() {
        all.push(coverage(model, galaxy, read_only, cx));
    }
    if !galaxy.broken.is_empty() && state.reading.is_none() {
        all.push(
            section("To repair", vec![number(galaxy.broken.len())])
                .children(galaxy.broken.iter().take(ROWS).map(|note| {
                    let note = *note;
                    let known = &galaxy.notes[note];
                    let mark = if known.quarantined > 0 {
                        SkyStarState::Quarantined
                    } else {
                        SkyStarState::Stale
                    };
                    entry(
                        Entry {
                            id: format!("sky-broken:{}", known.id),
                            mark: star_mark(Mark::State(mark)),
                            title: known.title.clone(),
                            chip: None,
                            end: galaxy.land.leaves[known.leaf].name.clone(),
                            chosen: false,
                            points: Some(note),
                        },
                        cx,
                        move |model, cx| model.open_sky_note(note, cx),
                    )
                }))
                .when(galaxy.broken.len() > ROWS, |list| {
                    list.child(more(galaxy.broken.len() - ROWS))
                })
                .into_any_element(),
        );
    }
    if !galaxy.notes.is_empty() {
        all.push(kinds(state, galaxy, cx));
        all.push(legend());
    }
    if !read_only {
        all.push(readers(state, galaxy, cx));
    }
    all.push(files(cx));
    all
}

fn next_step(
    state: &ObservatoryV4,
    galaxy: &Galaxy,
    read_only: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let title = section("Next step", Vec::new());
    let count = galaxy.broken.len();
    let Some(first) = galaxy.broken.first().copied() else {
        return title
            .child(next_card().child(say("Nothing in this Sky needs you.")))
            .into_any_element();
    };
    let mut text = format!(
        "{} {} Stars that no longer match the code",
        counted(count, "note", "notes"),
        if count == 1 { "has" } else { "have" }
    );
    match galaxy.worst_folder() {
        Some((folder, some)) if some < count => {
            text.push_str(&format!(", {some} of them in {folder}."));
        }
        Some((folder, _)) => text.push_str(&format!(", all of them in {folder}.")),
        None => text.push('.'),
    }
    let mut acts = vec![
        small_btn(
            "sky-first-broken",
            "Go to the first",
            ButtonVariant::Primary,
            true,
            cx,
            move |model, _, cx| model.open_sky_note(first, cx),
        )
        .into_any_element(),
    ];
    if !read_only {
        acts.push(
            small_btn(
                "sky-repair",
                "Run star-repair",
                ButtonVariant::Secondary,
                !state.asking,
                cx,
                |model, _, cx| model.repair_stars(cx),
            )
            .into_any_element(),
        );
        acts.push(info_tip(
            "sky-repair",
            "It finds the new place of each Star and proposes the fix. It never touches the code, \
             and what a person wrote waits for your yes.",
        ));
    }
    title
        .child(
            next_card()
                .debug_selector(|| "sky-next".into())
                .child(say(text))
                .child(buttons(acts))
                .children(said(state, "repair")),
        )
        .into_any_element()
}

/// What an execution read, in order (`R17`).
fn reading_section(
    state: &ObservatoryV4,
    galaxy: &Galaxy,
    reader: &Reader,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let who = if reader.agents.len() == 1 {
        reader.agents[0].clone()
    } else {
        format!("{} agents", reader.agents.len())
    };
    let count = reader.marks.len();
    let known = state
        .reading
        .as_ref()
        .map_or(0, |reading| reading.notes.len());
    let mut text = format!(
        "{who} read {} in this run.",
        counted(count, "note", "notes")
    );
    if known > 1 {
        text.push_str(" The dashed line follows the order.");
    }
    if known < count {
        text.push_str(&format!(
            " {} no longer in this Sky.",
            if count - known == 1 {
                "One is".to_owned()
            } else {
                format!("{} are", count - known)
            }
        ));
    }
    let first = state
        .reading
        .as_ref()
        .and_then(|reading| reading.notes.first().copied());
    let mut acts = Vec::new();
    if let Some(first) = first {
        acts.push(
            small_btn(
                "sky-reading-first",
                "Go to the first",
                ButtonVariant::Primary,
                true,
                cx,
                move |model, _, cx| model.open_sky_note(first, cx),
            )
            .into_any_element(),
        );
    }
    if reader.pipeline.is_some() {
        acts.push(
            small_btn(
                "sky-reading-canvas",
                "See on the canvas",
                ButtonVariant::Secondary,
                true,
                cx,
                |model, window, cx| model.see_reading_on_canvas(window, cx),
            )
            .into_any_element(),
        );
    }
    let id = reader.id.clone();
    let clear = small_icon_button(
        "sky-reading-clear",
        Icon::X,
        "Clear",
        true,
        cx,
        move |model, _, cx| model.toggle_sky_reading(&id, cx),
    );
    let several = reader.agents.len() > 1;
    let digits = count.max(1).ilog10() as f32 + 1.0;
    let numbers = 20.0 + 7.0 * (digits - 1.0);
    let rows = reader
        .marks
        .iter()
        .filter_map(|mark| Some((mark, galaxy.find(&mark.note)?)))
        .enumerate()
        .map(|(place, (mark, note))| {
            let known = &galaxy.notes[note];
            entry(
                Entry {
                    id: format!("sky-read:{}", known.id),
                    // Room for the longest number: one line for each note, however many they are.
                    mark: div()
                        .w(px(numbers))
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .font_family(theme::code_font())
                        .text_size(px(11.5))
                        .text_color(theme::text_subtle())
                        .child(format!("{}.", place + 1))
                        .into_any_element(),
                    title: known.title.clone(),
                    chip: (known.needs() > 0).then(|| {
                        amber_chip(
                            if known.quarantined > 0 {
                                "set aside"
                            } else {
                                "stale"
                            }
                            .into(),
                        )
                    }),
                    end: if several {
                        mark.agent.clone()
                    } else {
                        known.kind.words().into()
                    },
                    chosen: false,
                    points: Some(note),
                },
                cx,
                move |model, cx| model.open_sky_note(note, cx),
            )
        })
        .collect::<Vec<_>>();
    let title = if reader.agents.len() == 1 {
        format!("What {} read", reader.agents[0])
    } else {
        "What its agents read".to_owned()
    };
    section(
        title,
        vec![
            div()
                .font_family(theme::code_font())
                .font_weight(FontWeight::NORMAL)
                .text_size(px(11.0))
                .text_color(theme::text_subtle())
                .child(reader.title.clone())
                .into_any_element(),
            div().flex_1().into_any_element(),
            div().my(px(-5.0)).child(clear).into_any_element(),
        ],
    )
    .debug_selector(|| "sky-reading".into())
    .child(next_card().child(say(text)).child(buttons(acts)))
    .child(div().mt(px(5.0)).flex().flex_col().children(rows))
    .into_any_element()
}

fn coverage(
    model: &AppModel,
    galaxy: &Galaxy,
    read_only: bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.observatory_v4;
    let part = galaxy.charted();
    let stage = model.charge_stage();
    let idle = matches!(stage, Stage::Ready | Stage::Count(_));
    let title = section(
        "Coverage",
        vec![info_tip(
            "sky-coverage",
            "How much of the public code has a verified Star. The more is charted, the better the \
             agents find what they need. A dark part of the Sky was not charted yet.",
        )],
    );
    let mut line = div().flex().items_center().gap(px(8.0));
    line = match &part {
        Some(part) => line
            .child(
                div()
                    .font_family(theme::code_font())
                    .font_weight(theme::strong())
                    .text_size(px(22.0))
                    .line_height(px(28.0))
                    .child(part.clone()),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child("of the code has Stars"),
            ),
        None => line.child(
            quiet(if galaxy.source == SurveySource::Git {
                match model.active_branch_name(cx) {
                    Some(own) => {
                        format!("Nobody measured this branch. These are the numbers of {own}.")
                    }
                    None => "Nobody measured this branch.".into(),
                }
            } else {
                "There is nothing to measure yet.".to_owned()
            })
            .flex_1()
            .min_w_0(),
        ),
    };
    let whole = galaxy.coverage.is_some_and(|part| part >= 1.0);
    let left = state.charge.left();
    let can_load = idle && !read_only && !whole && left != Some(0);
    if can_load {
        line = line.child(div().flex_1()).child(
            small_btn(
                "sky-load-rest",
                "Load the rest",
                ButtonVariant::Secondary,
                !state.charge.busy,
                cx,
                |model, _, cx| model.open_charge(cx),
            )
            .tooltip(crate::widgets::text_tooltip(
                "Counts what has no Star yet, and shows the cost before anything is spent",
            )),
        );
    }
    let mut regions: Vec<usize> = (0..galaxy.land.tops.len()).collect();
    regions.sort_by(|a, b| {
        let (a, b) = (&galaxy.land.tops[*a], &galaxy.land.tops[*b]);
        b.symbols.total_cmp(&a.symbols).then(a.path.cmp(&b.path))
    });
    let card = (!read_only)
        .then(|| super::charge::card(model, cx))
        .flatten();
    title
        .child(line)
        .children(card.map(|card| div().py(px(6.0)).child(card)))
        .child(
            div()
                .pt(px(6.0))
                .flex()
                .flex_col()
                .children(regions.into_iter().map(|top| region_row(galaxy, top, cx))),
        )
        .when(can_load, |section| {
            section.child(
                div()
                    .pt(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        small_btn(
                            "sky-chart",
                            "Chart a few symbols",
                            ButtonVariant::Ghost,
                            !state.asking,
                            cx,
                            |model, _, cx| model.chart_a_little(cx),
                        )
                        .ml(px(-10.0))
                        .mr(px(-8.0)),
                    )
                    .child(info_tip(
                        "sky-chart",
                        "One batch of the Sky Charter: a few public symbols without a Star get \
                         theirs now, without loading the rest.",
                    )),
            )
        })
        .children(said(state, "chart"))
        .into_any_element()
}

fn region_row(galaxy: &Galaxy, top: usize, cx: &mut Context<AppModel>) -> AnyElement {
    let region = &galaxy.land.tops[top];
    let part = region.charted;
    let selector = format!("sky-region:{}", region.path);
    let v4 = profiles::active().is_v4();
    // The light of a region, from the blue of the Sky to white.
    let (dim, bright) = (gpui::rgb(0x6d8fd6), gpui::rgb(0xcfe0ff));
    let bright = if theme::is_dark() {
        bright
    } else {
        gpui::rgb(0x9db8ee)
    };
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .tab_index(0)
        .mx(px(-7.0))
        .px(px(6.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .row_corners()
        .border_1()
        .border_color(gpui::transparent_black())
        .focus_visible(move |style| {
            if v4 {
                style.border_color(theme::accent())
            } else {
                style
                    .border_2()
                    .border_color(theme::accent())
                    .px(px(5.0))
                    .py(px(3.0))
            }
        })
        .cursor_pointer()
        .hover(|style| style.bg(theme::surface_hover()))
        .on_click(cx.listener(move |model, _, _, cx| {
            model.go_to_sky_region(RegionId::Top(top), cx);
        }))
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.5))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(region.path.clone()),
                )
                .child(
                    div()
                        .font_family(theme::code_font())
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(part.map_or_else(|| "–".to_owned(), percent)),
                ),
        )
        .child(
            div()
                .h(px(4.0))
                .rounded_full()
                .bg(if v4 {
                    theme::border()
                } else {
                    theme::rail_marker_bg()
                })
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .rounded_full()
                        .w(gpui::relative(part.unwrap_or(0.0)))
                        .when(v4, |fill| {
                            fill.bg(linear_gradient(
                                90.0,
                                linear_color_stop(dim, 0.0),
                                linear_color_stop(bright, 1.0),
                            ))
                        })
                        .when(!v4, |fill| fill.bg(theme::running())),
                ),
        )
        .into_any_element()
}

fn kinds(state: &ObservatoryV4, galaxy: &Galaxy, cx: &mut Context<AppModel>) -> AnyElement {
    let chips = Kind::ALL
        .into_iter()
        .zip(galaxy.by_kind)
        .filter(|(_, count)| *count > 0)
        .map(|(kind, count)| {
            let chosen = state.kind == Some(kind);
            let selector = format!("sky-kind:{}", kind.words());
            let v4 = profiles::active().is_v4();
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_index(0)
                .h(px(24.0))
                .rounded_full()
                .border_1()
                .border_color(if chosen {
                    theme::accent()
                } else {
                    theme::border_strong()
                })
                .control_space(9.0, 0.0, theme::accent())
                .when(v4, |chip| {
                    chip.focus_visible(|style| style.border_color(theme::accent()))
                })
                .when(chosen, |chip| chip.bg(theme::accent_soft()))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(if chosen {
                    theme::accent()
                } else {
                    theme::text_muted()
                })
                .cursor_pointer()
                .hover(|style| style.bg(theme::surface_hover()))
                .on_click(cx.listener(move |model, _, _, cx| model.toggle_sky_kind(kind, cx)))
                .child(kind.words())
                .child(number(count))
        });
    section("Types of note", Vec::new())
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(5.0))
                .children(chips.collect::<Vec<_>>()),
        )
        .into_any_element()
}

fn legend() -> AnyElement {
    let rows = [
        (
            Mark::State(SkyStarState::Verified),
            "verified: the code has it",
        ),
        (
            Mark::State(SkyStarState::Pending),
            "planned: not in the code yet",
        ),
        (
            Mark::State(SkyStarState::Unverified),
            "not verified on this revision",
        ),
        (
            Mark::State(SkyStarState::Stale),
            "stale: the code moved away from it",
        ),
        (
            Mark::State(SkyStarState::Quarantined),
            "set aside: out of every search",
        ),
        (Mark::Live, "being read by an agent now"),
    ];
    section(
        "Legend",
        vec![info_tip(
            "sky-legend",
            "A note is as bright as it matters: its Lines, its Stars and what agents read of it. \
             From far away only the brightest show, and the others come as you get closer.",
        )],
    )
    .children(rows.map(|(mark, text)| {
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .py(px(1.0))
            .text_size(px(12.5))
            .text_color(theme::text_muted())
            .child(star_mark(mark))
            .child(text)
    }))
    .into_any_element()
}

fn readers(state: &ObservatoryV4, galaxy: &Galaxy, cx: &mut Context<AppModel>) -> AnyElement {
    let title = section(
        "Runs that read this Sky",
        vec![info_tip(
            "sky-readers",
            "The last two weeks. A run shows here when its CLI told the app what the Sky answered.",
        )],
    );
    let all: Vec<&Reader> = state
        .readers
        .iter()
        .filter(|reader| {
            reader
                .marks
                .iter()
                .any(|mark| galaxy.find(&mark.note).is_some())
        })
        .collect();
    if all.is_empty() {
        return title
            .child(quiet("No run was seen reading it yet."))
            .into_any_element();
    }
    let count = all.len();
    title
        .children(all.into_iter().take(ROWS + 1).map(|reader| {
            let id = reader.id.clone();
            let chosen = state
                .reading
                .as_ref()
                .is_some_and(|reading| reading.reader == reader.id);
            entry(
                Entry {
                    id: format!("sky-reader:{}", reader.id),
                    mark: run_mark(&reader.id, reader.status),
                    title: if reader.agents.len() == 1 {
                        format!("{} · {}", reader.title, reader.agents[0])
                    } else {
                        format!("{} · {} agents", reader.title, reader.agents.len())
                    },
                    chip: None,
                    end: counted(reader.marks.len(), "note", "notes"),
                    chosen,
                    points: None,
                },
                cx,
                move |model, cx| model.toggle_sky_reading(&id, cx),
            )
        }))
        .when(count > ROWS + 1, |list| list.child(more(count - ROWS - 1)))
        .into_any_element()
}

/// The way to the files and links of the workspace, until the Workspace has them (`4D4`).
fn files(cx: &mut Context<AppModel>) -> AnyElement {
    div()
        .px(px(14.0))
        .py(px(10.0))
        .flex()
        .child(
            small_btn(
                "sky-files",
                "Files and links of the workspace",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| {
                    model.select_vault_section(crate::sky::VaultSection::FilesAndGraph, cx);
                },
            )
            .ml(px(-9.0))
            .child(icon(Icon::Folder, px(13.0), theme::text_subtle()))
            .flex_row_reverse(),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ a note

fn note_head(galaxy: &Galaxy, note: &Note) -> AnyElement {
    let region = &galaxy.land.leaves[note.leaf].path;
    let mut meta = vec![path_words(region)];
    if note.needs() > 0 {
        meta.push(amber_chip(format!("{} to repair", note.needs())));
    }
    head(
        format!("Constellation · {}", note.kind.words()),
        None,
        note.title.clone(),
        meta,
    )
}

fn note_tab(
    model: &AppModel,
    galaxy: &Galaxy,
    note: &Note,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.observatory_v4;
    let read_only = state.branch.is_some();
    let record = state
        .record
        .as_ref()
        .filter(|(id, _)| *id == note.id)
        .map(|(_, record)| record);
    let mut all = Vec::new();

    // The next step.
    let first = note.stars.iter().find(|star| broken(star.state));
    let text = match (note.needs(), first) {
        (0, _) => "Nothing in this note needs you.".to_owned(),
        (count, first) => {
            let place = first
                .and_then(|star| star.path.as_deref())
                .and_then(|path| path.rsplit('/').next())
                .map_or_else(String::new, |file| format!(" The code of {file} changed."));
            format!(
                "{} {} repair.{place}",
                counted(count, "Star", "Stars"),
                if count == 1 { "needs" } else { "need" }
            )
        }
    };
    let mut acts = Vec::new();
    if note.needs() > 0 && !read_only {
        acts.push(
            small_btn(
                "sky-note-repair",
                "Repair",
                ButtonVariant::Primary,
                !state.asking,
                cx,
                |model, _, cx| model.repair_stars(cx),
            )
            .into_any_element(),
        );
    }
    if note.stars.iter().any(|star| star.path.is_some()) && !read_only {
        acts.push(
            small_btn(
                "sky-note-code",
                "See the code",
                ButtonVariant::Secondary,
                true,
                cx,
                |model, _, cx| model.see_code_of_sky(cx),
            )
            .into_any_element(),
        );
    }
    if !read_only {
        acts.push(
            small_btn(
                "sky-note-edit",
                "Edit",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| model.edit_sky_note(cx),
            )
            .into_any_element(),
        );
        acts.push(
            small_btn(
                "sky-note-ask",
                "Ask the Companion",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| model.ask_companion_about_note(cx),
            )
            .into_any_element(),
        );
    }
    all.push(
        section("Next step", Vec::new())
            .child(
                next_card()
                    .child(say(text))
                    .when(!acts.is_empty(), |card| card.child(buttons(acts)))
                    .children(said(state, "repair")),
            )
            .into_any_element(),
    );

    // What it is.
    let out = note.lines_out();
    let mut facts = vec![
        kv("Type", note.kind.words()),
        kv("File", path_words(&format!("observatory/{}", note.path))),
    ];
    if let Some(record) = record.filter(|record| !record.sections.is_empty()) {
        facts.push(kv("Sections", record.sections.join(" · ")));
    }
    facts.push(kv(
        "Lines",
        format!("{out} out · {} in", note.ties.len() - out),
    ));
    if let Some(branch) = &state.branch {
        match note.change {
            NoteChange::New => facts.push(kv("Branch", format!("new on {branch}"))),
            NoteChange::Changed => facts.push(kv("Branch", format!("changed on {branch}"))),
            NoteChange::Same => {}
        }
    }
    all.push(
        div()
            .px(px(14.0))
            .py(px(12.0))
            .divider(Side::Bottom)
            .children(facts)
            .into_any_element(),
    );

    // Its Stars, in the order they light up.
    let mut order: Vec<usize> = (0..note.stars.len()).collect();
    if let Some(focus) = &state.focus {
        order.sort_by_key(|star| focus.figure.dots.get(*star).map(|dot| dot.turn));
    }
    all.push(
        section("Stars", vec![number(note.stars.len())])
            .children(order.into_iter().map(|index| {
                let star = &note.stars[index];
                entry(
                    Entry {
                        id: format!("sky-star:{}", star.id),
                        mark: star_mark(Mark::State(star.state)),
                        title: state.words_of(note, star).to_owned(),
                        chip: None,
                        end: star.kind.clone(),
                        chosen: state.star == Some(index),
                        points: None,
                    },
                    cx,
                    move |model, cx| model.choose_sky_star(Some(index), cx),
                )
            }))
            .when(note.stars.is_empty(), |list| {
                list.child(quiet("This note has no Star yet."))
            })
            .into_any_element(),
    );

    all.push(
        section("Lines", vec![number(note.ties.len())])
            .children(
                note.ties
                    .iter()
                    .take(LINES)
                    .enumerate()
                    .map(|(place, tie)| {
                        let to = tie.note;
                        let known = &galaxy.notes[to];
                        entry(
                            Entry {
                                id: format!("sky-line:{place}"),
                                mark: line_word(&tie.kind, tie.out),
                                title: known.title.clone(),
                                chip: None,
                                end: galaxy.land.leaves[known.leaf].name.clone(),
                                chosen: false,
                                points: Some(to),
                            },
                            cx,
                            move |model, cx| model.open_sky_note(to, cx),
                        )
                    }),
            )
            .when(note.ties.len() > LINES, |list| {
                list.child(more(note.ties.len() - LINES))
            })
            .when(note.ties.is_empty(), |list| {
                list.child(quiet("No Line leaves it or gets to it."))
            })
            .into_any_element(),
    );
    if !read_only {
        all.push(read_by(state, |mark, _| mark == note.id, cx));
    }
    if let Some(record) = record.filter(|record| !record.commits.is_empty()) {
        let now = state.now();
        all.push(
            section("History", Vec::new())
                .children(record.commits.iter().map(|commit| {
                    div()
                        .py(px(3.0))
                        .flex()
                        .gap(px(10.0))
                        .text_size(px(12.5))
                        .child(
                            div()
                                .w(px(78.0))
                                .flex_shrink_0()
                                .text_size(px(11.5))
                                .text_color(theme::text_subtle())
                                .child(ago(commit.at_ms, now)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .child(div().line_clamp(2).child(commit.subject.clone()))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme::text_subtle())
                                        .child(commit.author.clone()),
                                ),
                        )
                }))
                .into_any_element(),
        );
    }
    all
}

/// The type of a Line, and which way it goes.
fn line_word(kind: &str, out: bool) -> AnyElement {
    div()
        .w(px(76.0))
        .flex_shrink_0()
        .font_family(theme::code_font())
        .text_size(px(11.0))
        .text_color(theme::text_subtle())
        .child(if out {
            format!("{kind} →")
        } else {
            format!("← {kind}")
        })
        .into_any_element()
}

/// The runs that read a note, or a Star of it.
fn read_by(
    state: &ObservatoryV4,
    reads: impl Fn(&str, &[String]) -> bool,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let now = state.now();
    let rows: Vec<AnyElement> = state
        .readers
        .iter()
        .filter_map(|reader| {
            let mark = reader
                .marks
                .iter()
                .find(|mark| reads(&mark.note, &mark.stars))?;
            Some((reader, mark))
        })
        .take(ROWS)
        .map(|(reader, mark)| {
            let id = reader.id.clone();
            entry(
                Entry {
                    id: format!("sky-read-by:{}", reader.id),
                    mark: run_mark(&format!("by:{}", reader.id), reader.status),
                    title: format!("{} · {}", mark.agent, reader.title),
                    chip: None,
                    end: ago(mark.at, now),
                    chosen: false,
                    points: None,
                },
                cx,
                move |model, cx| model.toggle_sky_reading(&id, cx),
            )
        })
        .collect();
    let empty = rows.is_empty();
    section("Read by", Vec::new())
        .children(rows)
        .when(empty, |list| {
            list.child(quiet("No recent run was seen reading it."))
        })
        .into_any_element()
}

// ------------------------------------------------------------------ a Star

fn star_head(sky: &ObservatoryV4, note: &Note, star: &SurveyStar) -> AnyElement {
    let state = if broken(star.state) {
        amber_chip(state_words(star.state).into())
    } else {
        words(state_words(star.state))
    };
    head(
        format!("Star · {}", star.kind),
        Some(star_mark(Mark::State(star.state))),
        sky.words_of(note, star).to_owned(),
        vec![state, words(format!("in {}", note.title))],
    )
}

fn state_help(state: SkyStarState) -> &'static str {
    match state {
        SkyStarState::Verified => "The app found it in the code as it is now.",
        SkyStarState::Pending => "It does not point to the code yet.",
        SkyStarState::Unverified => "Nobody checked it against this revision.",
        SkyStarState::Stale => "What it looks for is not in the file any more.",
        SkyStarState::Quarantined => {
            "Its repair failed twice. It stays out of every search until someone fixes it."
        }
    }
}

fn star_tab(
    model: &AppModel,
    galaxy: &Galaxy,
    note: &Note,
    star: &SurveyStar,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let state = &model.observatory_v4;
    let read_only = state.branch.is_some();
    let record = state
        .record
        .as_ref()
        .filter(|(id, _)| *id == note.id)
        .map(|(_, record)| record);
    let mut all = Vec::new();

    let mut facts = Vec::new();
    if record.is_some_and(|record| record.by_hand.contains(&star.id)) {
        facts.push(kv("Written by", "a person"));
    }
    facts.push(kv("ID", mono(star.id.clone()).truncate()));
    all.push(
        div()
            .px(px(14.0))
            .py(px(12.0))
            .divider(Side::Bottom)
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(quiet(state_help(star.state)).mb(px(4.0)))
            .children(facts)
            .into_any_element(),
    );

    all.push(match &star.path {
        Some(path) => coordinates(model, note, star, path, cx),
        None => section("In the code", Vec::new())
            .child(quiet(if star.state == SkyStarState::Pending {
                "Planned: it points to the code when what it says is built."
            } else if star.state == SkyStarState::Quarantined {
                "Its place is kept in the note, and is not used while it is set aside."
            } else {
                "This kind of Star says something no code can show."
            }))
            .into_any_element(),
    });

    if !star.lines.is_empty() {
        all.push(
            section("Lines", vec![number(star.lines.len())])
                .children(
                    star.lines
                        .iter()
                        .enumerate()
                        .filter_map(|(place, (kind, to))| {
                            let to = *to as usize;
                            let known = galaxy.notes.get(to)?;
                            Some(entry(
                                Entry {
                                    id: format!("sky-star-line:{place}"),
                                    mark: line_word(kind, true),
                                    title: known.title.clone(),
                                    chip: None,
                                    end: galaxy.land.leaves[known.leaf].name.clone(),
                                    chosen: false,
                                    points: Some(to),
                                },
                                cx,
                                move |model, cx| model.open_sky_note(to, cx),
                            ))
                        }),
                )
                .into_any_element(),
        );
    }

    // The next step.
    let text = match star.state {
        SkyStarState::Stale | SkyStarState::Quarantined => {
            "The star-repair looks for its new place and proposes the fix. You review it."
        }
        SkyStarState::Pending => "It points to the code once the feature is built.",
        SkyStarState::Unverified => "The app checks it when this branch is the one you are on.",
        SkyStarState::Verified => "Nothing to do: it matches the code.",
    };
    let mut acts = Vec::new();
    if broken(star.state) && !read_only {
        acts.push(
            small_btn(
                "sky-star-repair",
                "Repair",
                ButtonVariant::Primary,
                !state.asking,
                cx,
                |model, _, cx| model.repair_stars(cx),
            )
            .into_any_element(),
        );
    }
    if star.path.is_some() && !read_only {
        acts.push(
            small_btn(
                "sky-star-code",
                "See the code",
                ButtonVariant::Secondary,
                true,
                cx,
                |model, _, cx| model.see_code_of_sky(cx),
            )
            .into_any_element(),
        );
    }
    if !read_only {
        acts.push(
            small_btn(
                "sky-star-edit",
                "Edit",
                ButtonVariant::Ghost,
                true,
                cx,
                |model, _, cx| model.edit_sky_note(cx),
            )
            .into_any_element(),
        );
    }
    all.push(
        section("Next step", Vec::new())
            .child(
                next_card()
                    .child(say(text))
                    .when(!acts.is_empty(), |card| card.child(buttons(acts)))
                    .children(said(state, "repair")),
            )
            .into_any_element(),
    );
    if !read_only {
        all.push(read_by(
            state,
            |mark, stars| mark == note.id && stars.contains(&star.id),
            cx,
        ));
    }
    all
}

/// Where a Star points in the code, and the code there.
fn coordinates(
    model: &AppModel,
    note: &Note,
    star: &SurveyStar,
    path: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.observatory_v4;
    let literal = state
        .record
        .as_ref()
        .filter(|(id, _)| *id == note.id)
        .and_then(|(_, record)| record.fingerprints.get(&star.id));
    let code = state
        .code
        .as_ref()
        .filter(|(id, _)| *id == star.id)
        .and_then(|(_, code)| code.as_ref());
    let bad = broken(star.state);
    let mut all = vec![kv("File", path_words(path))];
    if let Some(symbol) = &star.symbol {
        // The file already says where it is: the whole path of the name is in the tip.
        let short = symbol.rsplit("::").next().unwrap_or(symbol).to_owned();
        let whole = symbol.clone();
        all.push(kv(
            "Symbol",
            mono(short.clone())
                .id("sky-star-symbol")
                .truncate()
                .when(short != whole, |name| {
                    name.tooltip(crate::widgets::text_tooltip(whole))
                }),
        ));
    }
    // Where the code has it, the line that is lit says it.
    let lit = code.is_some_and(|code| code.hit.is_some());
    if let Some(literal) = literal.filter(|_| !lit) {
        all.push(kv(
            "Looks for",
            mono(literal.clone()).line_clamp(3).into_any_element(),
        ));
    }
    all.push(kv(
        "Line",
        match star.line {
            Some(line) => div().flex().items_center().gap(px(4.0)).child(thousands(line as usize)).child(
                info_tip(
                    "sky-star-line",
                    "Worked out by the app from the file as it is. It is never written in the note.",
                ),
            ),
            None => div().text_color(theme::text_muted()).child("not known"),
        },
    ));
    if let (Some(renamed), Some(base)) = (&star.renamed_to, &star.base)
        && state.branch.is_none()
    {
        let request = ikore_core::sky_ui::SkyApplySymbolUpdateRequest {
            constellation_path: note.path.clone(),
            star_id: star.id.clone(),
            expected_base: base.clone(),
            is_primary: true,
            also_index: None,
            expected_resolved_symbol: Some(renamed.clone()),
        };
        all.push(
            next_card()
                .mt(px(6.0))
                .child(quiet(format!(
                    "{} {}.",
                    if star.symbol.is_some() {
                        "The code has another name for it now:"
                    } else {
                        "The app found its symbol:"
                    },
                    renamed.rsplit("::").next().unwrap_or(renamed)
                )))
                .child(buttons(vec![
                    small_btn(
                        "sky-star-rename",
                        if star.symbol.is_some() {
                            "Use the new name"
                        } else {
                            "Write it in the note"
                        },
                        ButtonVariant::Secondary,
                        !model.sky.busy,
                        cx,
                        move |model, _, cx| {
                            model.apply_sky_symbol_update(request.clone(), cx);
                        },
                    )
                    .into_any_element(),
                ]))
                .into_any_element(),
        );
    }
    if let Some(code) = code {
        let blank = |line: &&String| !line.trim().is_empty();
        let margin = code
            .lines
            .iter()
            .filter(blank)
            .map(|line| line.len() - line.trim_start().len())
            .min()
            .unwrap_or(0);
        let v4 = profiles::active().is_v4();
        let rows = code.lines.iter().enumerate().map(|(index, text)| {
            let text = text.get(margin..).unwrap_or_default().to_owned();
            let line = code.first + index as u32;
            let hit = code.hit == Some(line);
            div()
                .px(px(10.0))
                .flex()
                .gap(px(10.0))
                .whitespace_nowrap()
                .when(hit, |row| {
                    row.bg(if v4 {
                        theme::mix(gpui::rgb(0x6d8fd6), theme::bg(), 0.2)
                    } else {
                        theme::accent_soft()
                    })
                })
                .child(
                    div()
                        .w(px(28.0))
                        .flex_shrink_0()
                        .text_right()
                        .text_color(theme::text_subtle())
                        .child(line.to_string()),
                )
                .child(div().flex_shrink_0().child(text))
        });
        all.push(
            div()
                .id("sky-star-excerpt")
                .debug_selector(|| "sky-star-excerpt".into())
                .overflow_x_scroll()
                .mt(px(8.0))
                .py(px(6.0))
                .rounded(px(8.0))
                .card_corners()
                .border_1()
                .border_color(if bad {
                    if v4 {
                        theme::mix(theme::amber(), theme::border(), 0.35)
                    } else {
                        theme::amber()
                    }
                } else {
                    theme::border()
                })
                .frame()
                .bg(theme::bg())
                .font_family(theme::code_font())
                .text_size(px(11.5))
                .line_height(gpui::relative(1.6))
                .children(rows)
                .into_any_element(),
        );
        if bad {
            all.push(
                quiet("This is where its symbol was found.")
                    .mt(px(6.0))
                    .into_any_element(),
            );
        }
    }
    section("In the code", Vec::new())
        .children(all)
        .into_any_element()
}
