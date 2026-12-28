//! From the Home to another screen and back (`N238`): the thing that was clicked grows until it
//! is the screen it leads to, and `Esc` or "Back to Home" folds the screen into it again.

use std::time::{Duration, Instant};

use gpui::{AnyElement, Bounds, Context, Pixels, Window, div, point, prelude::*, px, size};
use ikore_core::persistence_service::{IMPLEMENTATION_PIPELINE, Need};

use super::part;
use crate::app_model::{AppModel, AppView};
use crate::appearance::geometry::Surface;
use crate::flow::FlowTarget;
use crate::forge::ForgeAction;
use crate::icons::Icon;
use crate::motion;
use crate::pulsations_v4::{Level, SheetTab};
use crate::session::HeaderNoticeKind;
use crate::theme;
use crate::widgets::icon;

/// How long a project may take to open before the trip gives up.
const OPENING: Duration = Duration::from_secs(20);

/// Where something of the Home leads.
#[derive(Clone)]
pub(crate) enum Go {
    /// The whole review of something that waits, over the screen.
    Review(String),
    /// Where a waiting thing lives.
    Need(String),
    /// Inside a run in Pulsations, on its review when that is what waits.
    Run {
        project: String,
        run: String,
        review: bool,
    },
    /// The same run on the canvas of its pipeline.
    Canvas {
        project: String,
        run: String,
    },
    Logs {
        project: String,
        run: String,
    },
    /// The new notes, one at a time (`R125`).
    Ideas,
    /// Everything that ran, of a project or of the open one.
    Lanes(Option<String>),
    File {
        project: String,
        path: String,
    },
    /// A next step of the app (`UF9`).
    Step(FlowTarget),
    /// Where the developer was (`UF8`).
    View(AppView),
}

impl Go {
    /// The screen it leads to, for the thing that grows to say it.
    fn screen(&self) -> (Icon, &'static str) {
        let view = match self {
            Self::Review(_) => return (Icon::Eye, "Review"),
            Self::Need(_) => return (Icon::Eye, ""),
            Self::Run { .. } | Self::Lanes(_) => AppView::Pulsations,
            Self::Ideas => AppView::Notes,
            Self::Canvas { .. } => AppView::Agents,
            Self::Logs { .. } => AppView::Logs,
            Self::File { .. } => AppView::Workspace,
            Self::View(view) => *view,
            Self::Step(target) => match target {
                FlowTarget::View(view) => *view,
                FlowTarget::ForgeSection(_) | FlowTarget::Forge(_) => AppView::Forge,
                FlowTarget::PulsationSection(..) | FlowTarget::Hitl(_) => AppView::Pulsations,
                FlowTarget::AgentFallback(_) => AppView::Agents,
                FlowTarget::OpenProject | FlowTarget::Settings(_) => return (Icon::Eye, ""),
            },
        };
        (view.icon(), view.short_label())
    }

    /// Something that opens over the Home, or that the system answers, is not a trip.
    fn stays(&self) -> bool {
        matches!(
            self,
            Self::Step(
                FlowTarget::OpenProject
                    | FlowTarget::Settings(_)
                    | FlowTarget::Hitl(_)
                    | FlowTarget::Forge(ForgeAction::New(_))
            )
        )
    }
}

enum Way {
    /// It grows, and then `Go` happens under it.
    There(Go),
    Back,
}

pub(crate) struct Trip {
    way: Way,
    key: String,
    from: Bounds<Pixels>,
    since: Instant,
    /// The screen it goes to is there: the thing that grew fades over it.
    landed: Option<Instant>,
}

/// The way back of the last trip.
#[derive(Clone)]
pub(crate) struct Came {
    key: String,
    from: Bounds<Pixels>,
    go: Go,
}

fn between(from: Bounds<Pixels>, to: Bounds<Pixels>, part: f32) -> Bounds<Pixels> {
    let mix = |a: Pixels, b: Pixels| a + (b - a) * part;
    Bounds::new(
        point(
            mix(from.origin.x, to.origin.x),
            mix(from.origin.y, to.origin.y),
        ),
        size(
            mix(from.size.width, to.size.width),
            mix(from.size.height, to.size.height),
        ),
    )
}

impl AppModel {
    /// Goes to where `go` leads, growing from the thing named `key` on the Home.
    pub(crate) fn go_from_home(
        &mut self,
        go: Go,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.home_v4.trip.is_some() {
            return;
        }
        self.home_v4.hover = None;
        if go.stays() {
            if let Go::Step(target) = go {
                self.run_next_step(target, window, cx);
            }
            return;
        }
        // What was clicked is about to go away, and the keyboard with it.
        self.shell_focus.focus(window);
        let state = &mut self.home_v4;
        let frame = state.frame.get();
        // Only what can be seen of it grows.
        let from = state
            .places
            .borrow()
            .get(key)
            .map(|place| place.intersect(&frame))
            .filter(|place| place.size.width > px(1.0) && place.size.height > px(1.0));
        let from = from.unwrap_or_else(|| {
            let small = size(px(240.0), px(40.0));
            Bounds::new(
                frame.center() - point(small.width, small.height) * 0.5,
                small,
            )
        });
        state.came = Some(Came {
            key: key.to_owned(),
            from,
            go: go.clone(),
        });
        if motion::reduced_motion() || frame.size.width <= px(1.0) {
            self.land_from_home(go, Some(window), cx);
            return;
        }
        let since = Instant::now();
        state.trip = Some(Trip {
            way: Way::There(go.clone()),
            key: key.to_owned(),
            from,
            since,
            landed: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(motion::HOME_ZOOM_IN).await;
            this.update_in(cx, |model, window, cx| {
                // Another way may have been taken meanwhile: the newest one counts.
                let trip = model.home_v4.trip.as_ref();
                if trip.is_none_or(|trip| trip.since != since) {
                    return;
                }
                if model.active_view() == AppView::Home {
                    model.land_from_home(go, Some(window), cx);
                } else {
                    model.give_the_trip_up(cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The thing grew to the whole screen: what it leads to opens under it, once its project is
    /// the open one.
    fn land_from_home(&mut self, go: Go, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let project = match &go {
            Go::Run { project, .. }
            | Go::Canvas { project, .. }
            | Go::Logs { project, .. }
            | Go::File { project, .. }
            | Go::Lanes(Some(project)) => Some(project.clone()),
            Go::Need(id) => self.needs_you.item(id).map(|item| item.project_id.clone()),
            Go::Review(_) | Go::Lanes(None) | Go::Step(_) | Go::View(_) | Go::Ideas => None,
        };
        let elsewhere = project.filter(|id| self.open_project_id(cx).as_deref() != Some(id));
        let Some(project) = elsewhere else {
            self.arrive_from_home(go, window, cx);
            return;
        };
        let path = self
            .projects_sidebar
            .projects
            .iter()
            .find(|entry| entry.project.id == project)
            .map(|entry| entry.project.workspace_path.clone());
        let Some(path) = path else {
            self.home_v4.trip = None;
            self.home_v4.came = None;
            self.push_header_notice(
                HeaderNoticeKind::Warning,
                "This project is not in the list any more.",
                cx,
            );
            return;
        };
        self.home_v4.pending = Some((project.clone(), go));
        self.switch_project_preserving_place(&project, path, cx);
        if self.workspace_backend.is_none() {
            self.home_project_opened(&project, cx);
        }
    }

    /// Called once a project is open: the trip that needed it goes on. One that needed another
    /// project is over.
    pub(crate) fn home_project_opened(&mut self, project: &str, cx: &mut Context<Self>) {
        match self.home_v4.pending.take() {
            Some((id, go)) if id == project => self.arrive_from_home(go, None, cx),
            Some(_) => self.give_the_trip_up(cx),
            // Opened by hand: the Home did not lead here.
            None => {
                self.home_v4.came = None;
                self.shell_motion.entered_from_home = false;
            }
        }
    }

    /// The trip leads nowhere any more: its project did not open, or another way was taken.
    pub(crate) fn give_the_trip_up(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.home_v4;
        state.pending = None;
        state.trip = None;
        state.came = None;
        self.notes.pending = None;
        cx.notify();
    }

    fn arrive_from_home(&mut self, go: Go, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let demo = self.home_v4.demo;
        if demo {
            super::demo::open_project(self, cx);
        }
        self.leave_checkpoint_review(cx);
        match go {
            Go::Review(id) => {
                self.open_need_review(&id, cx);
                self.landed_from_home(cx);
                return;
            }
            Go::Need(id) => match self.needs_you.item(&id).map(|item| item.need.clone()) {
                Some(Need::Decision(decision)) => {
                    self.open_companion_decision_detail(*decision, cx);
                }
                Some(_) => {
                    if let Some(item) = self.needs_you.item(&id).cloned() {
                        self.go_to_run_or_feature(&item, window, cx);
                    }
                }
                None => {}
            },
            Go::Run { run, review, .. } => {
                self.select_pulsation(run, cx);
                if review {
                    self.pulsations_v4.wanted_tab = Some(SheetTab::Review);
                }
                self.select_view(AppView::Pulsations, cx);
            }
            Go::Canvas { project, run } => {
                self.select_view(AppView::Agents, cx);
                self.mark_seen_on_home(&run);
                let pipeline = self.pipeline_of_home_run(&project, &run);
                self.open_pipeline_in_v4(pipeline, Some(run), cx);
            }
            Go::Logs { run, .. } => {
                self.mark_seen_on_home(&run);
                // The list is only read with Logs on screen: the run opens when it comes.
                self.select_view(AppView::Logs, cx);
                self.want_log(crate::logs_v4::Wanted::Execution(run), cx);
            }
            Go::Ideas => {
                self.select_view(AppView::Notes, cx);
                self.notes.filter.clone_from(&self.home_v4.filter);
                self.notes.tag = None;
                self.notes.source = None;
                self.start_review(cx);
            }
            Go::Lanes(_) => {
                self.select_view(AppView::Pulsations, cx);
                self.go_in_pulsations(Level::Lanes, cx);
            }
            Go::File { path, .. } => {
                self.select_view(AppView::Workspace, cx);
                self.open_workspace_file(path, cx);
            }
            Go::Step(target) => {
                if let Some(window) = window {
                    self.run_next_step(target, window, cx);
                }
            }
            Go::View(view) => self.select_view(view, cx),
        }
        self.landed_from_home(cx);
    }

    fn pipeline_of_home_run(&self, project: &str, run: &str) -> String {
        self.home_v4
            .project(project)
            .and_then(|project| {
                let index = project.pulses.run_by_id(run)?;
                Some(project.pulses.runs[index].data.pipeline_id.clone())
            })
            .unwrap_or_else(|| IMPLEMENTATION_PIPELINE.to_owned())
    }

    fn landed_from_home(&mut self, cx: &mut Context<Self>) {
        if self.active_view() != AppView::Home {
            // What opened on the way is part of the trip: `Esc` comes back by the zoom.
            self.shell_motion.active_transition = None;
            self.shell_motion.entered_from_home = true;
            if motion::reduced_motion() {
                self.shell_motion.start_home_zoom_in();
            }
            self.forget_visit();
        }
        if let Some(trip) = &mut self.home_v4.trip {
            trip.landed = Some(Instant::now());
        }
        cx.notify();
    }

    /// `Esc`, or "Back to Home": the screen folds into the thing it came from.
    pub(crate) fn back_to_home(&mut self, cx: &mut Context<Self>) {
        let came = self.home_v4.came.take();
        self.home_v4.trip = None;
        self.shell_motion.start_home_zoom_out();
        // Leaving keeps what was decided, and the others stay new.
        if self.active_view() == AppView::Notes {
            self.drop_review(cx);
        }
        self.fold_into(came, cx);
        self.select_view(AppView::Home, cx);
        self.needs_you.hold_the_keyboard();
    }

    fn fold_into(&mut self, came: Option<Came>, cx: &mut Context<Self>) {
        let state = &mut self.home_v4;
        let Some(came) = came else {
            return;
        };
        let now = Instant::now();
        if motion::reduced_motion() || state.frame.get().size.width <= px(1.0) {
            state.flash = Some((came.key, now));
        } else {
            state.trip = Some(Trip {
                way: Way::Back,
                key: came.key,
                from: came.from,
                since: now,
                landed: None,
            });
        }
        cx.notify();
    }

    /// The review the Home opened is over: it folds into the thing it was about.
    pub(super) fn come_back_from_review(&mut self, _at: Instant) {
        let over = self.home_v4.trip.is_none()
            && matches!(&self.home_v4.came, Some(came) if matches!(came.go, Go::Review(_)));
        if !over {
            return;
        }
        if let Some(came) = self.home_v4.came.take() {
            let state = &mut self.home_v4;
            let now = Instant::now();
            if motion::reduced_motion() {
                state.flash = Some((came.key, now));
            } else {
                state.trip = Some(Trip {
                    way: Way::Back,
                    key: came.key,
                    from: came.from,
                    since: now,
                    landed: None,
                });
            }
        }
    }

    /// The latency gate folds a screen into the open thing of the queue.
    pub(crate) fn fold_for_benchmark(&mut self, cx: &mut Context<Self>) {
        let state = &self.home_v4;
        let key = state.open.as_deref().map(super::queue_key);
        let Some(key) = key else {
            return;
        };
        let from = state.places.borrow().get(&key).copied().unwrap_or_default();
        let go = Go::Lanes(None);
        self.fold_into(Some(Came { key, from, go }), cx);
    }

    /// The developer is still where the Home left them: `Esc` goes back before it goes out of
    /// what is open (`4.6.6`).
    pub(crate) fn is_where_home_led(&self) -> bool {
        if !self.shell_motion.entered_from_home {
            return false;
        }
        let Some(came) = &self.home_v4.came else {
            return false;
        };
        match (&came.go, self.active_view()) {
            (Go::Ideas, AppView::Notes) => self.notes.open.is_none() && !self.notes.search_open,
            (Go::Run { run, .. }, AppView::Pulsations) => {
                let state = &self.pulsations_v4;
                state.agent.is_none()
                    && !state.sheet_full
                    && !state.search_open
                    && (state.level == Level::Inside(run.clone()) || state.is_going_into(run))
            }
            // Still on the run it opened, with nothing over it.
            (Go::Logs { run, .. }, AppView::Logs) => {
                let state = &self.logs_v4;
                state.cursor.is_none()
                    && state
                        .run()
                        .is_some_and(|open| open.data.execution_id.as_ref() == Some(run))
            }
            (Go::Canvas { run, .. }, AppView::Agents) => matches!(
                &self.pipelines_v4.zoom,
                crate::pipelines_v4::PipelinesZoom::InsidePipeline { execution_id, .. }
                    if execution_id.as_ref() == Some(run)
            ),
            _ => false,
        }
    }
}

/// What grows and folds, over the whole window.
pub(crate) fn overlay(
    model: &mut AppModel,
    window: &mut Window,
    _: &mut Context<AppModel>,
) -> Option<AnyElement> {
    let at = Instant::now();
    let state = &mut model.home_v4;
    let trip = state.trip.as_ref()?;
    let frame = state.frame.get();
    window.request_animation_frame();
    let (place, opacity, words) = match &trip.way {
        Way::There(go) => {
            let grown = part(trip.since, Duration::ZERO, motion::HOME_ZOOM_IN, at);
            let gone = trip.landed.map_or(0.0, |since| {
                part(since, Duration::ZERO, motion::HOME_ZOOM_REVEAL, at)
            });
            if gone >= 1.0 {
                state.trip = None;
                return None;
            }
            if trip.landed.is_none() && trip.since.elapsed() > OPENING {
                state.trip = None;
                state.pending = None;
                state.came = None;
                return None;
            }
            // The words of a screen the developer is about to see leave before it is there.
            let words = (grown * 2.4 - 0.7).clamp(0.0, 1.0) * (1.0 - gone * 2.0).max(0.0);
            (
                between(trip.from, frame, motion::ease_page(grown)),
                1.0 - gone,
                Some((go.screen(), words)),
            )
        }
        Way::Back => {
            let folded = part(trip.since, Duration::ZERO, motion::HOME_ZOOM_OUT, at);
            let gone = part(
                trip.since,
                motion::HOME_ZOOM_OUT,
                motion::HOME_ZOOM_REVEAL,
                at,
            );
            if folded >= 1.0 && state.flash.is_none() && gone < 0.2 {
                state.flash = Some((trip.key.clone(), at));
            }
            if gone >= 1.0 {
                state.trip = None;
                return None;
            }
            // Where it is now, when the page moved under it.
            let to = state
                .places
                .borrow()
                .get(&trip.key)
                .map(|place| place.intersect(&frame))
                .filter(|place| place.size.height > px(1.0))
                .unwrap_or(trip.from);
            (
                between(frame, to, motion::ease_page(folded)),
                (1.0 - gone) * (1.0 - 0.1 * (1.0 - folded)),
                None,
            )
        }
    };
    Some(
        div()
            .absolute()
            .size_full()
            .occlude()
            .child(
                div()
                    .debug_selector(|| "home-trip".into())
                    .absolute()
                    .left(place.origin.x)
                    .top(place.origin.y)
                    .w(place.size.width)
                    .h(place.size.height)
                    .overflow_hidden()
                    .rounded(px(12.0))
                    .card_corners()
                    .border_1()
                    .border_color(theme::accent())
                    .frame()
                    .bg(theme::surface())
                    .shadow(theme::floating_shadow())
                    .opacity(opacity)
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(words.filter(|((_, name), _)| !name.is_empty()).map(
                        |((glyph, name), shown)| {
                            div()
                                .opacity(shown)
                                .flex()
                                .flex_shrink_0()
                                .items_center()
                                .gap(px(9.0))
                                .text_size(px(15.0))
                                .font_weight(theme::strong())
                                .text_color(theme::text_muted())
                                .child(icon(glyph, px(18.0), theme::text_muted()))
                                .child(name)
                        },
                    )),
            )
            .into_any_element(),
    )
}
