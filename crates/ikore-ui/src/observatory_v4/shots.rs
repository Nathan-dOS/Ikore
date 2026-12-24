//! The places of the Observatory a capture opens (`4.6.7`), over the Sky of the prototype.

use std::sync::Arc;
use std::time::Instant;

use gpui::Context;
use ikore_core::sky_ui::SkyStarState;

use super::chart::{Kind, RegionId};
use super::demo::{DemoBackend, Loading, MANY_NOTES, NOTES, RUN, Sky, ZOOM};
use super::{Hover, PanelTab, Visit};
use crate::app_model::{AppModel, AppView};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shot {
    /// The same as the whole Sky, with time passing: to be used by hand.
    Demo,
    /// The whole Sky.
    Whole,
    /// The pointer over a note.
    Hover,
    /// A region from close.
    Region,
    /// Closer, where every note has a name and its figure.
    Close,
    /// A note open.
    Note,
    /// A Star that no longer matches the code.
    Star,
    /// A verified Star, with the code.
    Code,
    /// What an execution read.
    Reading,
    /// What two agents of an execution read.
    Agents,
    /// The words of a search.
    Search,
    /// One type of note.
    Kind,
    /// Another branch, looked at from this one.
    Branch,
    /// From the block of an agent, with the way back.
    Visit,
    /// Another project.
    Store,
    /// Ten thousand notes.
    Many,
    /// Ten thousand notes from close.
    ManyClose,
    /// The panel closed.
    Wide,
    // The load of a project (`I96`).
    Count,
    Warned,
    Sample,
    Confirm,
    Stars,
    Quota,
    Paused,
    /// A project with code that nobody allowed to be read.
    Consent,
    /// A project without notes.
    Empty,
    Loading,
    Error,
    /// What the files of the Sky wait for.
    Waits,
    /// The files and the links of the workspace.
    Files,
    /// The real core over a project of `IKORE_VISUAL_QA_WORKSPACE`.
    Project,
}

impl Shot {
    const ALL: [(Self, &'static str); 32] = [
        (Self::Demo, "demo-4d1"),
        (Self::Whole, "4d1-whole"),
        (Self::Hover, "4d1-hover"),
        (Self::Region, "4d1-region"),
        (Self::Close, "4d1-close"),
        (Self::Note, "4d1-note"),
        (Self::Star, "4d1-star"),
        (Self::Code, "4d1-code"),
        (Self::Reading, "4d1-reading"),
        (Self::Agents, "4d1-agents"),
        (Self::Search, "4d1-search"),
        (Self::Kind, "4d1-kind"),
        (Self::Branch, "4d1-branch"),
        (Self::Visit, "4d1-visit"),
        (Self::Store, "4d1-store"),
        (Self::Many, "4d1-many"),
        (Self::ManyClose, "4d1-many-close"),
        (Self::Wide, "4d1-wide"),
        (Self::Count, "4d1-count"),
        (Self::Warned, "4d1-warned"),
        (Self::Sample, "4d1-sample"),
        (Self::Confirm, "4d1-confirm"),
        (Self::Stars, "4d1-stars"),
        (Self::Quota, "4d1-quota"),
        (Self::Paused, "4d1-paused"),
        (Self::Consent, "4d1-consent"),
        (Self::Empty, "4d1-empty"),
        (Self::Loading, "4d1-loading"),
        (Self::Error, "4d1-error"),
        (Self::Waits, "4d1-waits"),
        (Self::Files, "4d1-files"),
        (Self::Project, "4d1-project"),
    ];

    #[cfg(test)]
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .map(|(shot, _)| shot)
            .filter(|shot| *shot != Self::Project)
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let mut all = Self::ALL.into_iter();
        all.find(|(_, id)| *id == raw).map(|(shot, _)| shot)
    }

    pub(crate) fn id(self) -> &'static str {
        let mut all = Self::ALL.into_iter();
        all.find(|(shot, _)| *shot == self)
            .map_or("4d1", |(_, id)| id)
    }

    fn sky(self) -> Option<Sky> {
        match self {
            Self::Consent | Self::Empty => Some(Sky::Nothing),
            Self::Loading => Some(Sky::Never),
            Self::Error => Some(Sky::Fails),
            _ => None,
        }
    }

    fn loading(self) -> Loading {
        match self {
            Self::Consent => Loading::Consent,
            Self::Sample => Loading::Sample,
            Self::Confirm => Loading::Confirm,
            Self::Stars => Loading::Stars,
            Self::Quota => Loading::Quota,
            Self::Paused => Loading::Paused,
            _ => Loading::Ready,
        }
    }

    fn count(self) -> usize {
        match self {
            Self::Many | Self::ManyClose => MANY_NOTES,
            _ if cfg!(test) => NOTES / 4,
            _ => NOTES,
        }
    }
}

impl AppModel {
    /// Opens the Sky of a shot over a new demonstration. Where it looks comes with
    /// [`Self::place_observatory_shot`], once the screen has a size.
    pub(crate) fn open_observatory_shot(&mut self, shot: Shot, cx: &mut Context<Self>) {
        self.agent_dock.mode = Some(crate::agent_dock::DockMode::Strip);
        if shot != Shot::Demo {
            self.observatory_v4.fixed_now = Some(self.observatory_v4.now());
        }
        if let Some(sky) = shot.sky() {
            let backend = DemoBackend::new(shot.loading(), false).with(sky);
            self.observatory_v4.backend = Some(Arc::new(backend));
            self.select_view(AppView::Vault, cx);
            return;
        }
        self.seed_observatory_demo(shot.count(), shot.loading(), cx);
        self.select_view(AppView::Vault, cx);
        match shot {
            Shot::Wide => self.set_context_rail_collapsed(true, cx),
            Shot::Files => {
                self.select_vault_section(crate::sky::VaultSection::FilesAndGraph, cx);
            }
            Shot::Branch => {
                self.inspected_branch = Some(ZOOM.into());
                self.projects_sidebar.open = true;
            }
            Shot::Store => {
                self.workspace.update(cx, |workspace, _| {
                    workspace.project_id = Some(super::demo::STORE.into());
                    workspace.root_path = Some("C:/offline-fixture/loja-api".into());
                });
                self.observatory_v4.galaxy = None;
                self.own_observatory(cx);
            }
            Shot::Waits => self.sky.overview = Some(super::demo::waits()),
            Shot::Quota => {
                // The execution of its batch is held by the quota, as the sidebar knows it.
                if let Some(session) = self
                    .projects_sidebar
                    .projects
                    .iter_mut()
                    .flat_map(|entry| &mut entry.sessions)
                    .find(|session| session.id == "exec-store-31")
                {
                    session.id = super::demo::HELD.into();
                }
            }
            _ => {}
        }
    }

    /// Looks where the shot looks, and lands everything that moves.
    pub(crate) fn place_observatory_shot(&mut self, shot: Shot, cx: &mut Context<Self>) {
        let at = Instant::now();
        let Some(galaxy) = self.observatory_v4.galaxy.clone() else {
            return;
        };
        let top = |name: &str| {
            let mut tops = galaxy.land.tops.iter();
            tops.position(|region| region.name == name)
                .map(RegionId::Top)
        };
        // A note with some of everything, the same in every capture.
        let good = || {
            let whole = galaxy.notes.iter().enumerate();
            whole
                .filter(|(_, note)| {
                    note.stale == 1
                        && note.kind == Kind::Feature
                        && note.stars.len() >= 6
                        && note.ties.len() >= 4
                        && note
                            .stars
                            .iter()
                            .any(|star| star.state == SkyStarState::Pending)
                })
                .chain(
                    galaxy
                        .notes
                        .iter()
                        .enumerate()
                        .filter(|(_, note)| note.needs() > 0 && note.stars.len() >= 5),
                )
                .map(|(place, _)| place)
                .next()
        };
        match shot {
            Shot::Demo
            | Shot::Whole
            | Shot::Branch
            | Shot::Store
            | Shot::Many
            | Shot::Wide
            | Shot::Sample
            | Shot::Confirm
            | Shot::Stars
            | Shot::Quota
            | Shot::Paused
            | Shot::Consent
            | Shot::Empty
            | Shot::Loading
            | Shot::Error
            | Shot::Waits
            | Shot::Files
            | Shot::Project => {}
            Shot::Hover => {
                let middle = galaxy.land.size.map(|side| side * 0.5);
                let near = |note: &super::chart::Note| {
                    (note.at[0] - middle[0]).abs() < middle[0] * 0.5
                        && (note.at[1] - middle[1]).abs() < middle[1] * 0.4
                };
                let note = galaxy
                    .notes
                    .iter()
                    .enumerate()
                    .filter(|(_, note)| note.kind == Kind::Component && near(note))
                    .max_by_key(|(place, note)| (note.ties.len(), std::cmp::Reverse(*place)));
                if let Some((note, known)) = note {
                    let state = &mut self.observatory_v4;
                    let screen = state.screen();
                    state.pointer = state.pilot.camera.to_screen(known.at, screen);
                    state.hover = Some(Hover::Note(note));
                }
            }
            Shot::Region => {
                if let Some(region) = top("ikore-ui") {
                    self.go_to_sky_region(region, cx);
                }
            }
            Shot::Close | Shot::ManyClose => {
                if let Some(region) = top("ikore-ui") {
                    self.observatory_v4.go_to_region(region, at);
                    self.observatory_v4.settle();
                    self.observatory_v4.zoom_by(3.4, None);
                    for _ in 0..200 {
                        let screen = self.observatory_v4.screen();
                        self.observatory_v4.pilot.step(at, screen);
                    }
                }
            }
            Shot::Note => {
                if let Some(note) = good() {
                    self.open_sky_note(note, cx);
                }
            }
            Shot::Star | Shot::Code => {
                let wanted = if shot == Shot::Star {
                    SkyStarState::Stale
                } else {
                    SkyStarState::Verified
                };
                if let Some(note) = good() {
                    self.open_sky_note(note, cx);
                    self.observatory_v4.settle();
                    let star = galaxy.notes[note]
                        .stars
                        .iter()
                        .position(|star| star.state == wanted && star.path.is_some());
                    self.choose_sky_star(star, cx);
                }
            }
            Shot::Reading => self.toggle_sky_reading(RUN, cx),
            Shot::Agents => self.toggle_sky_reading("exec-41", cx),
            Shot::Search => {
                let input = self.ensure_sky_search(cx);
                input.update(cx, |input, cx| input.set_value("quota", cx));
                self.observatory_v4.look_for("quota");
            }
            Shot::Kind => self.toggle_sky_kind(Kind::Contract, cx),
            Shot::Visit => {
                self.observatory_v4.visit = Some(Visit {
                    pipeline: "implementation".into(),
                    agent_id: "tests".into(),
                    agent: "Lince".into(),
                });
                self.toggle_sky_reading(RUN, cx);
            }
            Shot::Count => self.open_charge(cx),
            Shot::Warned => {
                self.observatory_v4.charge.crossing = Some(super::charge::Crossing {
                    branch: "fix/quota-retry".into(),
                    main: "main".into(),
                    from_consent: false,
                    here: self.active_branch_name(cx),
                });
            }
        }
        if shot != Shot::Demo {
            self.observatory_v4.settle();
        }
        if matches!(shot, Shot::Whole | Shot::Region) {
            self.observatory_v4.panel_tab = PanelTab::Sky;
        }
        cx.notify();
    }
}
