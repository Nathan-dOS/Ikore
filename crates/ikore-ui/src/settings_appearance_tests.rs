//! `Settings › General › Appearance` as a person uses it: trying costs nothing, only Apply
//! changes the app, and what goes wrong can be tried again (`4G`: T03, T04, T07 and T10).

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, px, size};

use crate::app_model::AppModel;
use crate::appearance::preferences::{KEY, LEGACY_KEY, write};
use crate::appearance::preview::Scene;
use crate::appearance::profiles::{self, Look, PROFILES};
use crate::appearance::service::{self, Service};
use crate::appearance::service_tests::{Fault, Watched, open};
use crate::settings::SettingsPage;
use crate::shell_commands::UiCommand;
use crate::theme::ThemeMode;
use crate::title_bar::PAINTED;

type Store = std::sync::Arc<Watched>;

fn look(place: usize, mode: ThemeMode) -> Look {
    let profile = &PROFILES[place];
    Look { profile, mode }
}

fn default() -> Look {
    Look::standard(ThemeMode::Dark)
}

fn window<'a>(
    cx: &'a mut TestAppContext,
    entries: &[(&str, &str)],
    offered: bool,
) -> (Entity<AppModel>, Store, &'a mut VisualTestContext) {
    cx.update(crate::shell::register_navigation_keybindings);
    cx.update(crate::text_input::register_text_input_keybindings);
    let store = Watched::with(entries);
    open(cx, &store, offered);
    let (model, visual) = cx.add_window_view(|_, cx| crate::layout_tests::fixture(cx));
    visual.simulate_resize(size(px(1280.0), px(800.0)));
    visual.run_until_parked();
    (model, store, visual)
}

fn open_general(model: &Entity<AppModel>, visual: &mut VisualTestContext) {
    model.update(visual, |model, cx| {
        model.open_settings(Some(SettingsPage::General), cx)
    });
    visual.run_until_parked();
}

fn editor<'a>(
    cx: &'a mut TestAppContext,
    entries: &[(&str, &str)],
) -> (Entity<AppModel>, Store, &'a mut VisualTestContext) {
    let (model, store, visual) = window(cx, entries, true);
    open_general(&model, visual);
    (model, store, visual)
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let place = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not on screen"));
    visual.simulate_click(place.center(), Modifiers::default());
    visual.run_until_parked();
}

fn draft(model: &Entity<AppModel>, visual: &VisualTestContext) -> Look {
    model.read_with(visual, |model, _| model.appearance_editor.draft())
}

fn generation(visual: &VisualTestContext) -> u64 {
    visual.read(|cx| cx.global::<Service>().generation())
}

/// What the last frame has, not the ones before it.
fn shows(model: &Entity<AppModel>, visual: &mut VisualTestContext, selector: &'static str) -> bool {
    let (_, fresh) =
        visual.add_window_view(|_, _| crate::layout_tests::ModelHarness(model.clone()));
    fresh.simulate_resize(size(px(1280.0), px(800.0)));
    fresh.run_until_parked();
    let shown = fresh.debug_bounds(selector).is_some();
    fresh.update(|window, _| window.remove_window());
    shown
}

const TILES: [&str; 6] = [
    "appearance-profile:ikore-default",
    "appearance-profile:industrial",
    "appearance-profile:modern",
    "appearance-profile:compact",
    "appearance-profile:comfortable",
    "appearance-profile:high-contrast",
];

/// T04: a hundred tries, both modes, every sample and the details, then every way out.
#[gpui::test]
fn trying_changes_neither_the_app_nor_the_disk(cx: &mut TestAppContext) {
    let (model, store, visual) = editor(cx, &[]);
    let before = profiles::active();
    assert_eq!(before, default());
    PAINTED.take();
    for step in 0..100 {
        click(visual, TILES[step % 6]);
        if step % 7 == 0 {
            let light = draft(&model, visual).mode == ThemeMode::Light;
            click(
                visual,
                if light {
                    "settings-theme-dark"
                } else {
                    "settings-theme-light"
                },
            );
        }
        if step % 9 == 0 {
            click(visual, "appearance-sample-next");
        }
        assert_eq!(profiles::active(), before);
    }
    click(visual, "appearance-details");
    click(visual, "appearance-details");
    assert_ne!(draft(&model, visual), before);

    // Cancel drops the draft and stays; closing drops it too.
    click(visual, "appearance-cancel");
    assert_eq!(draft(&model, visual), before);
    assert!(model.read_with(visual, |model, _| model.settings_modal.open));
    click(visual, TILES[2]);
    click(visual, "settings-close");
    open_general(&model, visual);
    assert_eq!(draft(&model, visual), before);
    click(visual, TILES[4]);
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    assert!(!model.read_with(visual, |model, _| model.settings_modal.open));
    open_general(&model, visual);
    assert_eq!(draft(&model, visual), before);

    assert_eq!(store.writes(), 0);
    assert_eq!(generation(visual), 0);
    assert!(PAINTED.take().is_empty(), "no caption was painted");
    assert_eq!(profiles::active(), before);
}

/// T03: the list tells the profiles by title, and comparing keeps the sample and the place.
#[gpui::test]
fn the_sample_and_the_details_stay_while_profiles_are_compared(cx: &mut TestAppContext) {
    let (model, _, visual) = editor(cx, &[]);
    for tile in TILES {
        assert!(visual.debug_bounds(tile).is_some(), "{tile}");
    }
    assert!(!shows(&model, visual, "appearance-details-list"));
    click(visual, "appearance-scene-diff");
    click(visual, "appearance-details");
    // The page goes down to what was opened, and nothing of it is under the foot.
    let details = visual.debug_bounds("appearance-details-list").unwrap();
    let foot = visual.debug_bounds("appearance-foot").unwrap();
    assert!(details.bottom() <= foot.top());
    model.update(visual, |model, cx| {
        let top = gpui::Point::default();
        model.settings_modal_scroll().set_offset(top);
        cx.notify();
    });
    visual.run_until_parked();
    let sample = visual.debug_bounds("appearance-sample").unwrap();
    for tile in TILES {
        click(visual, tile);
        assert!(shows(&model, visual, "appearance-details-list"));
        model.read_with(visual, |model, _| {
            assert_eq!(model.appearance_editor.scene, Scene::Diff);
        });
        // The same words in other letters, in the same room.
        assert_eq!(visual.debug_bounds("appearance-sample"), Some(sample));
    }
    // The draft lives as long as the visit to Settings (`P07`).
    model.update(visual, |model, cx| {
        model.select_settings_nav(SettingsPage::About, cx);
    });
    visual.run_until_parked();
    model.update(visual, |model, cx| {
        model.select_settings_nav(SettingsPage::General, cx);
    });
    visual.run_until_parked();
    assert_eq!(draft(&model, visual), look(5, ThemeMode::Dark));
}

#[gpui::test]
fn the_search_finds_the_profiles_and_escape_leaves_it_first(cx: &mut TestAppContext) {
    let (model, _, visual) = editor(cx, &[]);
    click(visual, TILES[2]);
    for words in ["appearance", "profile", "font", "contrast", "theme"] {
        model.update(visual, |model, cx| {
            let search = model.settings_modal.search.clone();
            search.update(cx, |input, cx| input.set_value(words, cx));
        });
        visual.run_until_parked();
        assert!(
            shows(&model, visual, "settings-result:appearance-profile"),
            "{words}"
        );
    }
    click(visual, "settings-result:appearance-profile");
    visual.update(|window, cx| {
        let search = model.read(cx).settings_modal.search.clone();
        gpui::Focusable::focus_handle(search.read(cx), cx).focus(window);
    });
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    model.read_with(visual, |model, _| {
        assert!(
            model.settings_modal.open,
            "the first Escape empties the search"
        );
        assert!(model.settings_modal.results().is_none());
    });
    // Neither the search nor its Escape touched the draft.
    assert_eq!(draft(&model, visual).profile.id(), "modern");
}

/// Until 12H the app shows Dark and Light, as before.
#[gpui::test]
fn the_app_of_today_does_not_offer_the_profiles(cx: &mut TestAppContext) {
    let (model, store, visual) = window(cx, &[], false);
    open_general(&model, visual);
    for hidden in [TILES[0], "appearance-foot", "appearance-sample"] {
        assert!(!shows(&model, visual, hidden), "{hidden}");
    }
    model.update(visual, |model, cx| {
        let search = model.settings_modal.search.clone();
        search.update(cx, |input, cx| input.set_value("typeface", cx));
    });
    visual.run_until_parked();
    model.read_with(visual, |model, _| {
        assert_eq!(model.settings_modal.results().map(<[_]>::len), Some(0));
        let search = model.settings_modal.search.clone();
        drop(search);
    });
    model.update(visual, |model, cx| {
        let search = model.settings_modal.search.clone();
        search.update(cx, |input, cx| input.clear(cx));
    });
    click(visual, "settings-theme-light");
    assert_eq!(profiles::active().mode, ThemeMode::Light);
    assert!(profiles::active().is_v4());
    assert_eq!(store.raw(LEGACY_KEY).as_deref(), Some("light"));
    assert_eq!(store.raw(KEY), None);
}

#[gpui::test]
fn apply_saves_once_and_every_way_back_works(cx: &mut TestAppContext) {
    let (model, store, visual) = editor(cx, &[(LEGACY_KEY, "light")]);
    // The mode of before, in the new default.
    assert_eq!(profiles::active(), Look::standard(ThemeMode::Light));
    // Nothing to apply: the button does nothing.
    click(visual, "appearance-apply");
    assert_eq!(store.writes(), 0);

    click(visual, TILES[1]);
    let place = visual.debug_bounds("appearance-apply").unwrap().center();
    // Two presses before the disk answers.
    visual.simulate_click(place, Modifiers::default());
    visual.simulate_click(place, Modifiers::default());
    visual.run_until_parked();
    let industrial = look(1, ThemeMode::Light);
    assert_eq!(profiles::active(), industrial, "the title keeps the mode");
    assert_eq!(store.writes(), 1);
    assert_eq!(store.raw(KEY), Some(write(industrial)));
    assert!(model.read_with(visual, |model, _| model.settings_modal.open));

    // Restore defaults prepares the default in Dark, and waits for Apply like any other.
    click(visual, "appearance-restore");
    assert_eq!(draft(&model, visual), default());
    assert_eq!(profiles::active(), industrial);
    click(visual, "appearance-cancel");
    assert_eq!(draft(&model, visual), industrial);
    click(visual, "appearance-restore");
    click(visual, "appearance-apply");
    assert_eq!(profiles::active(), default());
    assert_eq!(store.writes(), 2);
    assert_eq!(store.raw(LEGACY_KEY).as_deref(), Some("light"));
}

#[gpui::test]
fn a_failed_save_says_so_and_keeps_the_choice(cx: &mut TestAppContext) {
    let (model, store, visual) = editor(cx, &[]);
    let modern = look(2, ThemeMode::Dark);
    *store.faults.lock().unwrap() = vec![Fault::Before];
    click(visual, TILES[2]);
    click(visual, "appearance-apply");
    assert!(shows(&model, visual, "appearance-note"));
    assert_eq!(profiles::active(), default());
    assert_eq!(draft(&model, visual), modern);
    // Again, from the same button.
    click(visual, "appearance-apply");
    assert_eq!(profiles::active(), modern);
    assert!(!shows(&model, visual, "appearance-note"));

    // Settings closes while it is being saved: the choice is taken all the same, and a failure is
    // said outside.
    *store.faults.lock().unwrap() = vec![Fault::Before];
    click(visual, TILES[3]);
    model.update(visual, |model, cx| {
        model.apply_appearance(cx);
        model.close_settings(true, cx);
    });
    visual.run_until_parked();
    assert_eq!(profiles::active(), modern);
    model.read_with(visual, |model, _| {
        assert_eq!(model.status().as_ref(), crate::shell_commands::SAVE_FAILED);
    });
    open_general(&model, visual);
    assert!(!shows(&model, visual, "appearance-note"), "another visit");
    click(visual, TILES[3]);
    model.update(visual, |model, cx| {
        model.apply_appearance(cx);
        model.close_settings(true, cx);
    });
    visual.run_until_parked();
    assert_eq!(profiles::active(), look(3, ThemeMode::Dark));
}

/// T13, seen from the editor: a draft over a look that changed waits for a word.
#[gpui::test]
fn a_change_in_another_window_is_told_and_nothing_is_lost(cx: &mut TestAppContext) {
    let (model, store, visual) = editor(cx, &[]);
    let elsewhere = |visual: &mut VisualTestContext, look: Look| {
        visual.update(|_, cx| {
            let generation = cx.global::<Service>().generation();
            service::apply(look, generation, false, cx).unwrap();
        });
        visual.run_until_parked();
    };
    // An editor with nothing in it follows.
    elsewhere(visual, look(4, ThemeMode::Light));
    assert_eq!(draft(&model, visual), look(4, ThemeMode::Light));
    assert!(!shows(&model, visual, "appearance-note"));

    click(visual, TILES[1]);
    elsewhere(visual, look(5, ThemeMode::Dark));
    assert!(shows(&model, visual, "appearance-note"));
    assert_eq!(draft(&model, visual), look(1, ThemeMode::Light));
    let writes = store.writes();
    click(visual, "appearance-apply");
    assert_eq!(store.writes(), writes, "Apply waits for the answer");
    click(visual, "appearance-keep");
    assert_eq!(profiles::active(), look(5, ThemeMode::Dark));
    click(visual, "appearance-apply");
    assert_eq!(profiles::active(), look(1, ThemeMode::Light));

    click(visual, TILES[2]);
    elsewhere(visual, look(0, ThemeMode::Dark));
    click(visual, "appearance-reload");
    assert_eq!(draft(&model, visual), look(0, ThemeMode::Dark));
    assert!(!shows(&model, visual, "appearance-note"));
}

#[gpui::test]
fn a_saved_choice_that_cannot_be_used_is_replaced_in_two_presses(cx: &mut TestAppContext) {
    let newer = r#"{"schemaVersion":9}"#;
    let (model, store, visual) = editor(cx, &[(KEY, newer)]);
    assert!(shows(&model, visual, "appearance-note"));
    // Back to the default, which is what already stands in.
    click(visual, "appearance-restore");
    click(visual, "appearance-apply");
    assert_eq!(store.raw(KEY).as_deref(), Some(newer), "it asks first");
    // Another choice takes the question back.
    click(visual, TILES[2]);
    click(visual, "appearance-apply");
    assert_eq!(store.writes(), 0);
    click(visual, "appearance-apply");
    assert_eq!(store.raw(KEY), Some(write(look(2, ThemeMode::Dark))));
    assert!(!shows(&model, visual, "appearance-note"));
}

/// The theme command over such a choice opens the place that can explain it.
#[gpui::test]
fn the_theme_command_leads_to_the_editor_when_it_would_lose_something(cx: &mut TestAppContext) {
    let newer = r#"{"schemaVersion":9}"#;
    let (model, store, visual) = window(cx, &[(KEY, newer)], true);
    let receipt = model.update(visual, |model, cx| {
        model.dispatch_ui_command_no_window(UiCommand::ToggleTheme, "test", cx)
    });
    visual.run_until_parked();
    assert!(!receipt.ok);
    assert_eq!(store.raw(KEY).as_deref(), Some(newer));
    model.read_with(visual, |model, cx| {
        assert!(model.settings_page_visible(SettingsPage::General, cx));
    });
    assert_eq!(draft(&model, visual).mode, ThemeMode::Light);
}

/// T07: `Ctrl+K` with Settings open lies over it, and its theme entry changes the draft.
#[gpui::test]
fn the_palette_lies_over_settings_and_changes_only_the_draft(cx: &mut TestAppContext) {
    let (model, store, visual) = editor(cx, &[]);
    click(visual, TILES[1]);
    click(visual, "settings-theme-light");
    model.update(visual, |model, cx| {
        model.select_settings_nav(SettingsPage::About, cx);
    });
    visual.run_until_parked();
    visual.simulate_keystrokes("ctrl-k");
    visual.run_until_parked();
    let title = |visual: &VisualTestContext| {
        model.read_with(visual, |model, cx| {
            let items = crate::command_palette::catalog_items(model, cx);
            let theme = items.iter().find(|item| item.id == "cmd:toggle-theme");
            theme.unwrap().title.clone()
        })
    };
    assert_eq!(title(visual), "Switch to Dark theme", "from the draft");
    // Tab does not lead to what is under it.
    visual.simulate_keystrokes("tab");
    model.read_with(visual, |model, _| assert!(model.command_palette.open));
    // A press in the middle of both reaches the palette, not Settings.
    click(visual, "palette-item:cmd:toggle-theme");
    model.read_with(visual, |model, cx| {
        assert!(!model.command_palette.open);
        assert!(model.settings_page_visible(SettingsPage::General, cx));
    });
    assert_eq!(draft(&model, visual), look(1, ThemeMode::Dark));
    // The keyboard is on the mode that changed.
    visual.update(|window, cx| {
        assert!(model.read(cx).settings_focus_contains(window, cx));
    });
    // The command without a window does the same.
    let receipt = model.update(visual, |model, cx| {
        model.dispatch_ui_command_no_window(UiCommand::SetTheme(ThemeMode::Light), "test", cx)
    });
    visual.run_until_parked();
    assert!(receipt.ok);
    assert_eq!(draft(&model, visual), look(1, ThemeMode::Light));
    assert_eq!(store.writes(), 0);
    assert_eq!(profiles::active(), default());

    // Escape closes the palette alone, and the keyboard goes back into Settings.
    visual.simulate_keystrokes("ctrl-k");
    visual.run_until_parked();
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    model.read_with(visual, |model, _| {
        assert!(!model.command_palette.open);
        assert!(model.settings_modal.open);
    });
    visual.update(|window, cx| {
        assert!(model.read(cx).settings_focus_contains(window, cx));
    });

    // Outside the editor the command saves at once, and never in the record of before.
    model.update(visual, |model, cx| model.close_settings(true, cx));
    visual.run_until_parked();
    model.update(visual, |model, cx| {
        model.dispatch_ui_command_no_window(UiCommand::ToggleTheme, "test", cx);
    });
    visual.run_until_parked();
    assert_eq!(profiles::active(), Look::standard(ThemeMode::Light));
    assert_eq!(title(visual), "Switch to Dark theme");
    assert_eq!(store.writes(), 1);
    assert_eq!(store.raw(LEGACY_KEY), None);
}

/// T10: the whole of it without a pointer.
#[gpui::test]
fn the_keyboard_walks_the_list_and_chooses_only_when_pressed(cx: &mut TestAppContext) {
    let (model, store, visual) = editor(cx, &[]);
    click(visual, TILES[0]);
    let focused = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| model.read(cx).appearance_editor.tile_in_focus(window))
    };
    assert_eq!(focused(visual), Some(0));
    for (key, place) in [
        ("right", 1),
        ("down", 4),
        ("down", 1),
        ("left", 0),
        ("left", 5),
        ("up", 2),
        ("end", 5),
        ("home", 0),
        ("down", 3),
    ] {
        visual.simulate_keystrokes(key);
        visual.run_until_parked();
        assert_eq!(focused(visual), Some(place), "{key}");
        assert_eq!(draft(&model, visual), default(), "walking chooses nothing");
    }
    press(visual, "enter");
    assert_eq!(draft(&model, visual), look(3, ThemeMode::Dark));
    // Tab leaves the list in one step, and Shift+Tab comes back to the chosen one.
    visual.simulate_keystrokes("tab");
    visual.run_until_parked();
    assert_eq!(focused(visual), None);
    visual.simulate_keystrokes("shift-tab");
    visual.run_until_parked();
    assert_eq!(focused(visual), Some(3));
    press(visual, "space");
    assert_eq!(draft(&model, visual), look(3, ThemeMode::Dark));
    assert_eq!(store.writes(), 0, "only Apply confirms");
}

/// A button with the focus is pressed when the key goes up.
fn press(visual: &mut VisualTestContext, key: &str) {
    let keystroke = gpui::Keystroke::parse(key).unwrap();
    visual.simulate_event(gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
    });
    visual.simulate_event(gpui::KeyUpEvent { keystroke });
    visual.run_until_parked();
}

/// The foot stays in sight and nothing sticks out, in the smallest window and in every state.
#[gpui::test]
fn the_editor_fits_every_window(cx: &mut TestAppContext) {
    let (model, _, visual) = editor(cx, &[]);
    for window in [(960.0, 640.0), (1280.0, 800.0)] {
        visual.simulate_resize(size(px(window.0), px(window.1)));
        visual.run_until_parked();
        let sample = visual.debug_bounds("appearance-sample").unwrap();
        let foot = visual.debug_bounds("appearance-foot").unwrap();
        assert!(sample.bottom() <= foot.top(), "whole, without scrolling");
    }
    click(visual, "appearance-details");
    for window in [(960.0, 640.0), (1280.0, 800.0), (1440.0, 900.0)] {
        visual.simulate_resize(size(px(window.0), px(window.1)));
        for scene in Scene::ALL {
            model.update(visual, |model, cx| model.show_appearance_scene(scene, cx));
            for tile in 0..PROFILES.len() {
                model.update(visual, |model, cx| {
                    model.choose_draft(look(tile, ThemeMode::Light), cx)
                });
                visual.run_until_parked();
                let modal = visual.debug_bounds("settings-modal").unwrap();
                let page = visual.debug_bounds("settings-content-scroll").unwrap();
                let foot = visual.debug_bounds("appearance-foot").unwrap();
                assert!(foot.bottom() <= modal.bottom() + px(0.5), "{window:?}");
                assert!(page.bottom() <= foot.top() + px(0.5), "{window:?}");
                for part in [
                    "appearance-restore",
                    "appearance-cancel",
                    "appearance-apply",
                ] {
                    let part = visual.debug_bounds(part).unwrap();
                    assert!(part.left() >= foot.left() && part.right() <= foot.right());
                }
                for part in [
                    "appearance-sample",
                    "appearance-sample-card",
                    "appearance-sample-next",
                    "appearance-details-list",
                    TILES[2],
                    TILES[5],
                ] {
                    let part_at = visual.debug_bounds(part).unwrap();
                    assert!(
                        part_at.left() >= page.left() && part_at.right() <= page.right(),
                        "{part} sticks out in {window:?}"
                    );
                }
            }
        }
    }
}

/// The keyboard, from the search down to Apply and back into the list: a control that changes or
/// goes away never leaves it behind the modal.
#[gpui::test]
fn the_whole_choice_is_made_without_a_pointer(cx: &mut TestAppContext) {
    let (model, store, visual) = editor(cx, &[]);
    let inside = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| model.read(cx).settings_focus_contains(window, cx))
    };
    let tab_to = |visual: &mut VisualTestContext,
                  what: &str,
                  done: &dyn Fn(&AppModel, &gpui::Window) -> bool| {
        for _ in 0..60 {
            visual.simulate_keystrokes("tab");
            visual.run_until_parked();
            if visual.update(|window, cx| done(model.read(cx), window)) {
                return;
            }
        }
        panic!("Tab never reached {what}");
    };
    // Something in the search: its Escape comes before the one that closes.
    model.update(visual, |model, cx| {
        let search = model.settings_modal.search.clone();
        search.update(cx, |input, cx| input.set_value("theme", cx));
    });
    visual.run_until_parked();
    tab_to(visual, "Light", &|model, window| {
        model.appearance_editor.mode_in_focus(window) == Some(ThemeMode::Light)
    });
    press(visual, "enter");
    assert_eq!(draft(&model, visual).mode, ThemeMode::Light);
    assert!(inside(visual), "the pressed mode keeps the keyboard");
    visual.simulate_keystrokes("escape");
    visual.run_until_parked();
    model.read_with(visual, |model, _| {
        assert!(model.settings_modal.open);
        assert!(model.settings_modal.results().is_none());
    });

    tab_to(visual, "the list", &|model, window| {
        model.appearance_editor.tile_in_focus(window).is_some()
    });
    visual.simulate_keystrokes("right");
    visual.run_until_parked();
    press(visual, "enter");
    assert_eq!(draft(&model, visual), look(1, ThemeMode::Light));
    // The rest are ordinary buttons, one after the other: press each until Apply saves.
    for _ in 0..60 {
        visual.simulate_keystrokes("tab");
        visual.run_until_parked();
        assert!(inside(visual));
        let before = store.writes();
        let kept = draft(&model, visual);
        press(visual, "enter");
        model.read_with(visual, |model, _| assert!(model.settings_modal.open));
        if store.writes() > before {
            assert_eq!(profiles::active(), kept);
            return;
        }
        if draft(&model, visual) != look(1, ThemeMode::Light) {
            // Restore defaults and Cancel do what they say; the choice is made again.
            model.update(visual, |model, cx| {
                model.choose_draft(look(1, ThemeMode::Light), cx)
            });
            visual.run_until_parked();
        }
    }
    panic!("Tab never reached Apply");
}

/// The buttons of a note go away when they are pressed.
#[gpui::test]
fn answering_a_note_leaves_the_keyboard_in_the_list(cx: &mut TestAppContext) {
    let (model, _, visual) = editor(cx, &[]);
    for answer in ["appearance-keep", "appearance-reload"] {
        click(visual, TILES[1]);
        visual.update(|_, cx| {
            let look = profiles::active();
            service::show_for_qa(look.in_mode(look.mode.toggle()), cx);
        });
        visual.run_until_parked();
        click(visual, answer);
        visual.update(|window, cx| {
            let editor = &model.read(cx).appearance_editor;
            assert!(editor.tile_in_focus(window).is_some(), "{answer}");
        });
        model.update(visual, |model, cx| {
            model.choose_draft(profiles::active(), cx)
        });
        visual.run_until_parked();
    }
}

#[gpui::test]
fn the_question_before_replacing_can_be_taken_back(cx: &mut TestAppContext) {
    let newer = r#"{"schemaVersion":9}"#;
    let (_, store, visual) = editor(cx, &[(KEY, newer)]);
    // The default already stands in: nothing changed, and Apply asks.
    click(visual, "appearance-apply");
    click(visual, "appearance-cancel");
    click(visual, "appearance-apply");
    assert_eq!(store.writes(), 0, "it asks again");
    assert_eq!(store.raw(KEY).as_deref(), Some(newer));
}

/// The write fails and so does the reading after it: nobody knows what is on disk, so the app
/// says that, and finds out when it can.
#[gpui::test]
fn a_save_nobody_can_confirm_is_read_again(cx: &mut TestAppContext) {
    let (model, store, visual) = editor(cx, &[]);
    click(visual, TILES[2]);
    *store.faults.lock().unwrap() = vec![Fault::After];
    *store.unreadable.lock().unwrap() = true;
    click(visual, "appearance-apply");
    assert_eq!(profiles::active(), default());
    let writes = store.writes();
    click(visual, "appearance-apply");
    assert_eq!(store.writes(), writes, "nothing is written over it");
    *store.unreadable.lock().unwrap() = false;
    click(visual, "appearance-read-again");
    assert_eq!(profiles::active(), look(2, ThemeMode::Dark));
    assert_eq!(draft(&model, visual), look(2, ThemeMode::Dark));
    assert!(!shows(&model, visual, "appearance-note"));
    visual.update(|window, cx| {
        assert!(model.read(cx).settings_focus_contains(window, cx));
    });
}

/// T13 with two editors open over the same look.
#[gpui::test]
fn of_two_open_editors_one_wins_and_the_other_is_told(cx: &mut TestAppContext) {
    let store = Watched::with(&[]);
    open(cx, &store, true);
    let mut editors = Vec::new();
    for _ in 0..2 {
        let window = cx.add_window(|_, cx| crate::layout_tests::fixture(cx));
        let model = window.root(cx).unwrap();
        model.update(cx, |model, cx| {
            model.open_settings(Some(SettingsPage::General), cx)
        });
        editors.push(model);
    }
    cx.run_until_parked();
    for (place, model) in editors.iter().enumerate() {
        model.update(cx, |model, cx| {
            model.choose_draft(look(place + 1, ThemeMode::Dark), cx);
            // Both press before the disk answers.
            model.apply_appearance(cx);
        });
    }
    cx.run_until_parked();
    assert_eq!(store.writes(), 1);
    assert_eq!(profiles::active(), look(1, ThemeMode::Dark));
    let second = &editors[1];
    second.read_with(cx, |model, _| {
        assert_eq!(model.appearance_editor.draft(), look(2, ThemeMode::Dark));
    });
    second.update(cx, |model, cx| model.apply_appearance(cx));
    cx.run_until_parked();
    assert_eq!(store.writes(), 1, "it waits for a word");
}

/// Closing with agents at work asks over everything, the palette included.
#[gpui::test]
fn the_question_before_closing_is_over_the_palette(cx: &mut TestAppContext) {
    let harness = ikore_test_support::CoreTestHarness::new();
    let core = harness.core();
    let handle = core.runtime_handle().clone();
    handle.block_on(core.shutdown());
    let _entered = handle.enter();
    let (model, visual) = cx.add_window_view(|_, cx| {
        let mut model = crate::layout_tests::fixture(cx);
        model.core = Some(core);
        model
    });
    visual.simulate_resize(size(px(1280.0), px(800.0)));
    visual.update(|window, cx| {
        model.update(cx, |model, cx| {
            model.open_settings(Some(SettingsPage::General), cx);
            model.open_command_palette(window, cx);
            model.ask_before_closing(window);
            cx.notify();
        });
    });
    visual.run_until_parked();
    assert!(model.read_with(visual, |model, _| model.asks_before_closing()));
    click(visual, "safety:Back");
    assert!(!model.read_with(visual, |model, _| model.asks_before_closing()));
}
