//! The places of the Forge a capture or a demonstration opens on (`visual_qa`), over the offline
//! project of `demo`. Nothing is on its way in them.

use gpui::{Context, px};
use ikore_core::persistence_service::CardDecision;

use super::acts::Act;
use super::demo::{INSTANT, NOTICES, REPLAY, ZOOM};
use super::{Look, Place, Tab, steps};
use crate::app_model::{AppModel, AppView};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shot {
    Board,
    Tasks,
    Batch,
    Map,
    Review,
    Running,
    Begin,
    Talk,
    Plan,
    Assessment,
    Dependencies,
    Wave,
    Ready,
    Whole,
    Agents,
    Conflicts,
    ConflictPlan,
    Rupture,
    RuptureDecision,
    RuptureEnd,
    Fast,
    Decided,
    Search,
    /// "New task", over the board.
    Capture,
    Large,
    LargeMap,
    /// A project of `IKORE_VISUAL_QA_WORKSPACE`, read by the real core.
    Project,
}

impl Shot {
    const ALL: [(Self, &'static str); 27] = [
        (Self::Board, "4d5b-board"),
        (Self::Tasks, "4d5b-tasks"),
        (Self::Batch, "4d5b-batch"),
        (Self::Map, "4d5b-map"),
        (Self::Review, "4d5b-review"),
        (Self::Running, "4d5b-running"),
        (Self::Begin, "4d5b-begin"),
        (Self::Talk, "4d5b-talk"),
        (Self::Plan, "4d5b-plan"),
        (Self::Assessment, "4d5b-assessment"),
        (Self::Dependencies, "4d5b-dependencies"),
        (Self::Wave, "4d5b-wave"),
        (Self::Ready, "4d5b-ready"),
        (Self::Whole, "4d5b-whole"),
        (Self::Agents, "4d5b-agents"),
        (Self::Conflicts, "4d5b-conflicts"),
        (Self::ConflictPlan, "4d5b-conflict-plan"),
        (Self::Rupture, "4d5b-rupture"),
        (Self::RuptureDecision, "4d5b-rupture-decision"),
        (Self::RuptureEnd, "4d5b-rupture-end"),
        (Self::Fast, "4d5b-fast"),
        (Self::Decided, "4d5b-decided"),
        (Self::Search, "4d5b-search"),
        (Self::Capture, "4d5b-capture"),
        (Self::Large, "4d5b-large"),
        (Self::LargeMap, "4d5b-large-map"),
        (Self::Project, "4d5b-project"),
    ];

    #[cfg(test)]
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().map(|(shot, _)| shot)
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        if raw == "demo-4d5b" {
            return Some(Self::Board);
        }
        let mut all = Self::ALL.into_iter();
        all.find(|(_, id)| *id == raw).map(|(shot, _)| shot)
    }

    pub(crate) fn id(self) -> &'static str {
        let mut all = Self::ALL.into_iter();
        all.find(|(shot, _)| *shot == self)
            .map_or("4d5b", |(_, id)| id)
    }
}

impl AppModel {
    /// Opens the place of a shot over a new demonstration.
    pub(crate) fn open_forge_shot(&mut self, shot: Shot, cx: &mut Context<Self>) {
        self.agent_dock.mode = Some(crate::agent_dock::DockMode::Strip);
        self.select_view(AppView::Forge, cx);
        self.seed_forge_demo(matches!(shot, Shot::Large | Shot::LargeMap), cx);
        let journey = |model: &mut Self, creation: &str, cx: &mut Context<Self>| {
            model.open_creation(creation, None, cx);
        };
        let accept_plan = |model: &mut Self, creation: &str, cx: &mut Context<Self>| {
            model.do_in_forge(
                Act::Approve {
                    creation: creation.into(),
                    brief: 1,
                    plan: 1,
                },
                cx,
            );
        };
        let analyse = |model: &mut Self, cx: &mut Context<Self>| {
            model.open_creation(INSTANT, None, cx);
            model.do_in_forge(
                Act::Analyse {
                    creation: INSTANT.into(),
                    assessment: 1,
                    rule: "R-07".into(),
                },
                cx,
            );
            model.open_rupture("R-07", false, cx);
        };
        match shot {
            Shot::Board | Shot::Large | Shot::Project => {}
            Shot::Tasks => self.look_in_forge(Look::Tasks, cx),
            Shot::Batch => {
                self.look_in_forge(Look::Tasks, cx);
                let state = &mut self.forge_v4;
                state.chosen = ["f-log-t0", "f-log-t1", "f-quota-t0"]
                    .map(str::to_owned)
                    .into();
                state.task = Some("f-quota-t0".into());
                state.tab = Tab::Task;
            }
            Shot::Map | Shot::LargeMap => self.look_in_forge(Look::Map, cx),
            Shot::Review | Shot::Running => {
                let id = if shot == Shot::Review { ZOOM } else { REPLAY };
                self.forge_v4.feature = Some(id.into());
                self.forge_v4.tab = Tab::Feature;
                self.forge_v4.place = Place::Feature(id.into());
            }
            Shot::Begin => self.begin_feature(None, None, cx),
            Shot::Talk | Shot::Plan => {
                self.begin_feature(None, None, cx);
                self.settle_forge();
                self.forge_v4.place = Place::Journey;
                self.do_in_forge(
                    Act::Begin {
                        text: "I want to export the history of the runs as CSV".into(),
                        note: None,
                    },
                    cx,
                );
                let answers = if shot == Shot::Talk { 1 } else { 3 };
                for answer in [
                    "Me, in a spreadsheet",
                    "A run",
                    "Yes, what is on the screen",
                ]
                .into_iter()
                .take(answers)
                {
                    self.do_in_forge(
                        Act::Answer {
                            checkpoint: String::new(),
                            position: 0,
                            text: Some(answer.into()),
                        },
                        cx,
                    );
                }
                if shot == Shot::Plan {
                    let creation = self.forge_v4.journey.creation.clone().unwrap_or_default();
                    self.do_in_forge(
                        Act::Cards {
                            creation,
                            version: 1,
                            cards: vec!["criterion-1".into(), "criterion-2".into()],
                            decision: CardDecision::Accept,
                            note: None,
                        },
                        cx,
                    );
                    self.go_to_step(steps::PLAN, cx);
                }
            }
            Shot::Assessment | Shot::Agents => {
                journey(self, NOTICES, cx);
                if shot == Shot::Agents {
                    self.forge_v4.tab = Tab::Agents;
                }
            }
            Shot::Whole => {
                journey(self, NOTICES, cx);
                self.forge_v4.whole = true;
            }
            Shot::Dependencies | Shot::Wave | Shot::Ready => {
                journey(self, NOTICES, cx);
                accept_plan(self, NOTICES, cx);
                if shot != Shot::Dependencies {
                    self.do_in_forge(
                        Act::Dependency {
                            creation: NOTICES.into(),
                            feature: "f-quota".into(),
                            direction: ikore_contracts::forge::DependencyDirectionV1::Waits,
                            accept: false,
                        },
                        cx,
                    );
                    self.do_in_forge(
                        Act::SuggestWave {
                            creation: NOTICES.into(),
                        },
                        cx,
                    );
                }
                if shot == Shot::Ready {
                    self.do_in_forge(
                        Act::ChooseWave {
                            creation: NOTICES.into(),
                            wave: ikore_core::feature_forge::Wave::Next,
                        },
                        cx,
                    );
                }
            }
            Shot::Conflicts => journey(self, INSTANT, cx),
            Shot::ConflictPlan => {
                journey(self, INSTANT, cx);
                self.go_to_step(steps::PLAN, cx);
            }
            Shot::Rupture | Shot::RuptureDecision | Shot::RuptureEnd => analyse(self, cx),
            Shot::Fast => {
                journey(self, INSTANT, cx);
                self.open_rupture("R-07", true, cx);
            }
            Shot::Decided => {
                analyse(self, cx);
                let request = self.forge_v4.current().and_then(|read| {
                    let rupture = self.forge_v4.journey.rupture.as_ref()?;
                    let analysis = steps::conflicts(read).first()?;
                    let choices = read.choices.get("R-07")?;
                    let way = super::Way::Temporary;
                    self.rupture_request(read, rupture, analysis, choices, way)
                });
                if let Some(request) = request {
                    self.do_in_forge(
                        Act::Break {
                            creation: INSTANT.into(),
                            request: Box::new(request),
                        },
                        cx,
                    );
                }
            }
            Shot::Capture => {
                self.forge_action(crate::forge::ForgeAction::New(false), cx);
                self.forge_action(crate::forge::ForgeAction::AddDraft, cx);
            }
            Shot::Search => {
                if let Some(input) = self.forge_v4.search.clone() {
                    input.update(cx, |input, cx| input.set_value("log", cx));
                }
                self.forge_v4.query = "log".into();
                self.forge_v4.search_open = true;
            }
        }
        // A demonstration a person opens moves as the app does; a capture is of what stays.
        if std::env::var_os("IKORE_VISUAL_QA_READY_FILE").is_some() {
            self.settle_forge();
        }
        cx.notify();
    }

    /// Lands everything that is on its way, at once.
    pub(crate) fn settle_forge(&mut self) {
        let state = &mut self.forge_v4;
        state.zoom = None;
        state.turned = None;
        state.turning = None;
        state.appeared = None;
        state.lit.clear();
        state.flights.clear();
    }

    /// The scroll of a shot, once its page was drawn.
    pub(crate) fn scroll_forge_shot(&mut self, shot: Shot) {
        let scroll = &self.forge_v4.step_scroll;
        let all = scroll.max_offset().height;
        let down = match shot {
            Shot::RuptureDecision => all * 0.52,
            Shot::RuptureEnd | Shot::ConflictPlan | Shot::Decided => all,
            _ => return,
        };
        scroll.set_offset(gpui::point(px(0.0), -down));
    }
}
