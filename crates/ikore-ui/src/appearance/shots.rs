//! The demonstration of the profiles in Settings (`demo-4g`) and the captures of its states.

use gpui::{Context, Window};

use super::preview::Scene;
use super::profiles::{Look, PROFILES};
use super::service::{self, Kept, Why};
use crate::app_model::{AppModel, AppView};
use crate::settings::SettingsPage;
use crate::theme::ThemeMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shot {
    /// Settings, open to be used by hand.
    Demo,
    /// A profile on the sample, by its place in the list.
    Try {
        place: usize,
        mode: ThemeMode,
        scene: Scene,
        details: bool,
    },
    /// The save on its way, and refused (the script makes the first one fail).
    Saving,
    Failed,
    /// Another window changed the look.
    Conflict,
    /// The saved choice cannot be used, Apply asks before replacing it, and it cannot be read.
    Fallback,
    Replace,
    Unread,
    /// The command palette over Settings.
    Palette,
    /// The search finds the section.
    Search,
}

const NAMED: [(&str, Shot); 9] = [
    ("demo-4g", Shot::Demo),
    ("4g-saving", Shot::Saving),
    ("4g-failed", Shot::Failed),
    ("4g-conflict", Shot::Conflict),
    ("4g-fallback", Shot::Fallback),
    ("4g-replace", Shot::Replace),
    ("4g-unread", Shot::Unread),
    ("4g-palette", Shot::Palette),
    ("4g-search", Shot::Search),
];

const MODES: [ThemeMode; 2] = [ThemeMode::Dark, ThemeMode::Light];

impl Shot {
    pub(crate) fn all() -> Vec<Self> {
        let tries = (0..PROFILES.len()).flat_map(|place| {
            MODES.into_iter().flat_map(move |mode| {
                Scene::ALL.into_iter().flat_map(move |scene| {
                    [false, true].map(|details| Self::Try {
                        place,
                        mode,
                        scene,
                        details,
                    })
                })
            })
        });
        NAMED
            .map(|(_, shot)| shot)
            .into_iter()
            .chain(tries)
            .collect()
    }

    pub(crate) fn id(self) -> String {
        match self {
            Self::Try {
                place,
                mode,
                scene,
                details,
            } => format!(
                "4g-try-{}-{}-{}{}",
                PROFILES[place].id(),
                mode.id(),
                scene.id(),
                if details { "-details" } else { "" }
            ),
            named => NAMED
                .iter()
                .find(|(_, shot)| *shot == named)
                .map_or("demo-4g", |(id, _)| id)
                .into(),
        }
    }

    pub(crate) fn parse(id: &str) -> Option<Self> {
        Self::all().into_iter().find(|shot| shot.id() == id)
    }
}

impl AppModel {
    pub(crate) fn open_appearance_shot(
        &mut self,
        shot: Shot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The interactive demo keeps the same project ready behind Settings.
        // The fixed capture cases keep the original preview fixture.
        if shot == Shot::Demo {
            self.seed_home_demo(false, cx);
            self.seed_forge_demo(false, cx);
            self.seed_notes_demo(false, cx);
        }
        crate::companion_demo::seed(self, 0, cx);
        crate::companion_demo::seed_settings(self, cx);
        self.select_view(AppView::Agents, cx);
        match shot {
            Shot::Fallback | Shot::Replace => {
                let why = Why::Record(super::preferences::Unusable::Newer);
                service::pretend_for_qa(Kept::Unusable(why), false, cx);
            }
            Shot::Unread => service::pretend_for_qa(Kept::Unread, false, cx),
            _ => {}
        }
        self.open_settings(Some(SettingsPage::General), cx);
        let other = |place: usize| Look {
            profile: &PROFILES[place],
            mode: ThemeMode::Light,
        };
        match shot {
            Shot::Demo | Shot::Fallback | Shot::Unread => {}
            Shot::Try {
                place,
                mode,
                scene,
                details,
            } => {
                let profile = &PROFILES[place];
                self.choose_draft(Look { profile, mode }, cx);
                self.show_appearance_scene(scene, cx);
                if details {
                    self.toggle_appearance_details(cx);
                }
            }
            Shot::Saving => {
                self.choose_draft(other(1), cx);
                service::pretend_for_qa(Kept::Nothing, true, cx);
            }
            Shot::Failed => {
                self.choose_draft(other(1), cx);
                self.apply_appearance(cx);
            }
            Shot::Conflict => {
                self.choose_draft(other(1), cx);
                let look = super::profiles::active();
                service::show_for_qa(look.in_mode(look.mode.toggle()), cx);
            }
            Shot::Replace => {
                self.choose_draft(other(2), cx);
                self.apply_appearance(cx);
            }
            Shot::Palette => {
                self.choose_draft(other(2), cx);
                self.open_command_palette(window, cx);
                let input = self.command_palette.input.clone();
                input.update(cx, |input, cx| input.set_value("theme", cx));
            }
            Shot::Search => {
                let input = self.settings_modal.search.clone();
                input.update(cx, |input, cx| input.set_value("font", cx));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shot_is_opened_by_its_own_name() {
        let shots = Shot::all();
        // Six profiles, two modes, three samples, with and without the details.
        assert_eq!(shots.len(), NAMED.len() + 72);
        for shot in shots {
            assert_eq!(Shot::parse(&shot.id()), Some(shot), "{}", shot.id());
        }
    }
}
