//! The profiles in Settings (`4G`): `appearance-preview` tries one after the other on the sample,
//! and `appearance-apply` saves and shows them over the Companion at scale, with three replies on
//! the way. The store is the database of the measure, in a folder of its own.

use gpui::Context;

use crate::app_model::AppModel;
use crate::appearance::preview::Scene;
use crate::appearance::profiles::{Look, PROFILES};
use crate::appearance::service::{self, Service};
use crate::settings::SettingsPage;
use crate::theme::ThemeMode;

/// Frames between one choice and the next.
const PAUSE: u64 = 8;
/// The narrowest letters and the widest ones, so every text is measured again.
const COMPACT: usize = 3;

fn look(place: usize, mode: ThemeMode) -> Look {
    Look {
        profile: &PROFILES[place % PROFILES.len()],
        mode,
    }
}

const MODES: [ThemeMode; 2] = [ThemeMode::Dark, ThemeMode::Light];

/// In memory only: a preview writes nothing, and the real core is put aside.
pub(crate) fn preview(model: &mut AppModel, frame: u64, cx: &mut Context<AppModel>) -> usize {
    if frame == 0 {
        let core = model.detach_core(cx);
        if let Some(probe) = &mut model.performance_probe {
            probe.keep_core(core);
        }
        crate::visual_qa::seed_offline_shell_fixture(model, cx);
        crate::companion_demo::seed_settings(model, cx);
        model.open_settings(Some(SettingsPage::General), cx);
    }
    // What was chosen in the frame before is on screen by now.
    if let Some(probe) = &mut model.performance_probe {
        probe.choice_shown();
    }
    if frame.is_multiple_of(PAUSE) {
        let step = (frame / PAUSE) as usize;
        // Every profile in one mode, then in the other; the sample and the details take turns.
        let mode = MODES[step / PROFILES.len() % 2];
        if let Some(probe) = &mut model.performance_probe {
            probe.choice_made();
        }
        model.choose_draft(look(step, mode), cx);
        if step.is_multiple_of(5) {
            model.show_appearance_scene(Scene::ALL[step / 5 % 3], cx);
        }
        if step.is_multiple_of(11) {
            model.toggle_appearance_details(cx);
        }
    }
    3
}

/// `Apply` with everything open: from the default to Compact and back, which changes every
/// letter, and now and then only the mode, which changes the colours alone.
pub(crate) fn apply(model: &mut AppModel, frame: u64, cx: &mut Context<AppModel>) -> usize {
    let updated = crate::performance_companion::apply(model, frame, cx);
    let service = cx.global::<Service>();
    let (generation, saving) = (service.generation(), service.saving().is_some());
    let refused = matches!(service.outcome(), Some((_, false)));
    if let Some(probe) = &mut model.performance_probe {
        // The frame that finds a new look draws it; the one after knows it is on screen.
        if probe.choice_generation == Some(generation) {
            probe.choice_shown();
        }
        if probe.choice_pending() && !saving {
            if refused || generation == probe.choice_from {
                // It was not saved: the report fails for want of choices, and says so.
                probe.choice_dropped();
            } else {
                probe.choice_generation = Some(generation);
            }
        }
        if frame.is_multiple_of(PAUSE) && !probe.choice_pending() {
            let step = frame / PAUSE;
            let place = if (step / 2).is_multiple_of(2) {
                COMPACT
            } else {
                0
            };
            let mode = MODES[(step % 2) as usize];
            probe.choice_generation = None;
            probe.choice_from = generation;
            probe.choice_made();
            if service::apply(look(place, mode), generation, false, cx).is_err() {
                probe.choice_dropped();
            }
        }
    }
    updated
}

#[cfg(test)]
mod tests {
    use gpui::AppContext as _;

    use crate::appearance::profiles;

    #[gpui::test]
    fn the_preview_workload_changes_the_draft_and_nothing_else(cx: &mut gpui::TestAppContext) {
        let store = crate::appearance::service_tests::Watched::with(&[]);
        crate::appearance::service_tests::open(cx, &store, true);
        let model = cx.new(crate::AppModel::new_for_test);
        let before = profiles::active();
        model.update(cx, |model, cx| {
            let mut seen = Vec::new();
            for frame in 0..super::PAUSE * 12 {
                assert_eq!(super::preview(model, frame, cx), 3);
                let draft = model.appearance_editor.draft();
                if seen.last() != Some(&draft) {
                    seen.push(draft);
                }
            }
            assert_eq!(seen.len(), 12, "every profile in both modes");
        });
        cx.run_until_parked();
        assert_eq!(profiles::active(), before);
        assert_eq!(store.writes(), 0);
    }
}
