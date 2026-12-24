//! The places of the Logs a capture opens (`4.6.7`), over the week of the prototype.

use gpui::Context;

use super::data::{Facet, Level, Scope};
use super::demo::{FAILED, LIVE, WAITING};
use super::{DetailTab, Mode, PanelTab, Surface};
use crate::app_model::{AppModel, AppView};
use crate::pulsations_v4::history::HOUR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shot {
    /// The explorer: problems put together into patterns.
    Explorer,
    /// A pattern open, with its occurrences.
    Pattern,
    /// Every event, one by one.
    Events,
    /// A stretch of the histogram and a facet chosen.
    Filtered,
    /// The words of a search marked.
    Search,
    /// The run whose tests failed, opened on the failure.
    Run,
    /// A run that goes on, following its end.
    Live,
    /// The raw output played back halfway.
    Terminal,
    /// The whole output of the tests in the panel.
    Full,
    /// The raw events of a block.
    Raw,
    /// The tab of the agent.
    Agent,
    /// The run that waits for the review.
    Waiting,
    /// The busy week: 793 runs and 5,660 events.
    Large,
    /// A project where nothing ran.
    Empty,
    /// The week still being read.
    Loading,
}

impl Shot {
    const ALL: [(Self, &'static str); 15] = [
        (Self::Explorer, "4d3-explorer"),
        (Self::Pattern, "4d3-pattern"),
        (Self::Events, "4d3-events"),
        (Self::Filtered, "4d3-filtered"),
        (Self::Search, "4d3-search"),
        (Self::Run, "4d3-run"),
        (Self::Live, "4d3-live"),
        (Self::Terminal, "4d3-terminal"),
        (Self::Full, "4d3-full"),
        (Self::Raw, "4d3-raw"),
        (Self::Agent, "4d3-agent"),
        (Self::Waiting, "4d3-waiting"),
        (Self::Large, "4d3-large"),
        (Self::Empty, "4d3-empty"),
        (Self::Loading, "4d3-loading"),
    ];

    #[cfg(test)]
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().map(|(shot, _)| shot)
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        if raw == "demo-4d3" {
            return Some(Self::Explorer);
        }
        let mut all = Self::ALL.into_iter();
        all.find(|(_, id)| *id == raw).map(|(shot, _)| shot)
    }

    pub(crate) fn id(self) -> &'static str {
        let mut all = Self::ALL.into_iter();
        all.find(|(shot, _)| *shot == self)
            .map_or("4d3", |(_, id)| id)
    }
}

impl AppModel {
    /// Opens the place of a shot over a new demonstration.
    pub(crate) fn open_logs_shot(&mut self, shot: Shot, cx: &mut Context<Self>) {
        self.agent_dock.mode = Some(crate::agent_dock::DockMode::Strip);
        self.select_view(AppView::Logs, cx);
        if shot == Shot::Loading {
            return;
        }
        if shot == Shot::Empty {
            self.load_logs_demo(Default::default(), cx);
            return;
        }
        self.seed_logs_demo(shot == Shot::Large, cx);
        match shot {
            Shot::Explorer | Shot::Large | Shot::Empty | Shot::Loading => {}
            Shot::Pattern => {
                let key = self
                    .logs_v4
                    .explorer
                    .patterns
                    .iter()
                    .find(|pattern| pattern.level == Level::Error)
                    .map(|pattern| pattern.key.clone());
                if let Some(key) = key {
                    self.toggle_log_pattern(&key, cx);
                }
            }
            Shot::Events => {
                self.set_log_scope(Scope::Everything, cx);
                self.set_log_mode(Mode::Events, cx);
            }
            Shot::Filtered => {
                let now = super::nav::now_ms();
                self.set_log_range(Some((now - 30 * HOUR, now - 4 * HOUR)), cx);
                self.toggle_log_facet(Facet::Kind, Level::Error.words(), cx);
                self.set_log_mode(Mode::Events, cx);
            }
            Shot::Search => {
                if let Some(input) = self.logs_v4.search.clone() {
                    input.update(cx, |input, cx| input.set_value("cargo", cx));
                }
                self.logs_v4.filters.query = "cargo".into();
                self.refresh_explorer();
            }
            Shot::Run | Shot::Terminal | Shot::Full | Shot::Raw | Shot::Agent => {
                self.open_log(FAILED, None, None, cx);
                let failure = self.logs_v4.run().and_then(|run| {
                    run.blocks
                        .iter()
                        .find(|block| block.level == Level::Error)
                        .map(|block| block.key)
                });
                if let Some(key) = failure {
                    self.choose_log_block(key, true, cx);
                    match shot {
                        Shot::Terminal => {
                            self.set_log_surface(Surface::Terminal, cx);
                            self.logs_v4.panel_tab = PanelTab::Run;
                        }
                        Shot::Full => self.open_full_output(key, cx),
                        Shot::Raw => self.logs_v4.detail_tab = DetailTab::Raw,
                        Shot::Agent => self.logs_v4.panel_tab = PanelTab::Agent,
                        _ => {}
                    }
                }
            }
            Shot::Live => self.open_log(LIVE, None, None, cx),
            Shot::Waiting => {
                self.open_log(WAITING, None, None, cx);
                self.logs_v4.visit = Some(AppView::Pulsations);
            }
        }
        // A demonstration a person opens moves as the app does; a capture is of what stays.
        if std::env::var_os("IKORE_VISUAL_QA_READY_FILE").is_some() {
            self.settle_logs();
        }
        cx.notify();
    }

    /// Lands everything that is on its way, at once.
    pub(crate) fn settle_logs(&mut self) {
        let state = &mut self.logs_v4;
        state.arrived = None;
        state.slide = None;
        state.zoom = None;
        state.flash = None;
        state.toggled = None;
        state.surfaced = None;
    }

    /// The scroll of a shot, once its page was drawn: a failure sits a little below the top.
    pub(crate) fn scroll_logs_shot(&mut self, shot: Shot) {
        if matches!(shot, Shot::Run | Shot::Raw | Shot::Full | Shot::Agent)
            && let Some(key) = self.logs_v4.selected
        {
            self.scroll_to_log_block(key);
        }
        if shot == Shot::Live || shot == Shot::Waiting {
            self.scroll_to_log_end();
        }
    }
}
