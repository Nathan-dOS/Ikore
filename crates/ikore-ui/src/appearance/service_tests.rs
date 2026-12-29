//! A choice is saved before it is shown, once, and a failure costs nothing (`4G`: T05, T06, T13
//! and T16). The disk is a real database in a temporary folder; only the failures are made up.

#![allow(
    clippy::unwrap_used,
    reason = "Test-only: what is not there must fail the test at once"
)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use gpui::{TestAppContext, px, size};
use ikore_test_support::{IsolatedTestEnvironment, open_isolated_core};

use super::font_catalog::Fonts;
use super::preferences::{KEY, LEGACY_KEY, Unusable, write};
use super::profiles::{self, Look, PROFILES, V4};
use super::service::{self, Kept, Refusal, Service, Store, Why};
use crate::app_model::AppModel;
use crate::shell_commands::{SAVE_FAILED, UiCommand};
use crate::theme::{self, ThemeMode};
use crate::title_bar::PAINTED;

fn look(place: usize, mode: ThemeMode) -> Look {
    let profile = &PROFILES[place];
    Look { profile, mode }
}

const INDUSTRIAL: usize = 1;
const COMPACT: usize = 3;

/// How the next write goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Fault {
    /// Nothing reaches the disk.
    Before,
    /// It reaches the disk, and the answer is still an error.
    After,
}

/// A store that counts what the app asks of it, over a real one or over memory.
#[derive(Default)]
pub(crate) struct Watched {
    real: Option<Arc<ikore_core::AppCore>>,
    memory: Mutex<HashMap<String, String>>,
    writes: AtomicUsize,
    pub(crate) faults: Mutex<Vec<Fault>>,
    pub(crate) unreadable: Mutex<bool>,
}

impl Watched {
    fn over(real: Arc<ikore_core::AppCore>) -> Arc<Self> {
        Arc::new(Self {
            real: Some(real),
            ..Self::default()
        })
    }

    pub(crate) fn with(entries: &[(&str, &str)]) -> Arc<Self> {
        let store = Self::default();
        let entries = entries.iter().map(|(k, v)| (k.to_string(), v.to_string()));
        store.memory.lock().unwrap().extend(entries);
        Arc::new(store)
    }

    pub(crate) fn writes(&self) -> usize {
        self.writes.load(Ordering::Relaxed)
    }

    /// What is on disk now, past any fault.
    pub(crate) fn raw(&self, key: &str) -> Option<String> {
        match &self.real {
            Some(real) => Store::read(&**real, key).unwrap(),
            None => self.memory.lock().unwrap().get(key).cloned(),
        }
    }

    fn put(&self, key: &str, value: &str) {
        match &self.real {
            Some(real) => Store::write(&**real, key, value).unwrap(),
            None => {
                let mut memory = self.memory.lock().unwrap();
                memory.insert(key.into(), value.into());
            }
        }
    }
}

impl Store for Watched {
    fn read(&self, key: &str) -> Result<Option<String>, String> {
        if *self.unreadable.lock().unwrap() {
            return Err("the disk does not answer".into());
        }
        Ok(self.raw(key))
    }

    fn write(&self, key: &str, value: &str) -> Result<(), String> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        let fault = self.faults.lock().unwrap().pop();
        if fault != Some(Fault::Before) {
            self.put(key, value);
        }
        fault.map_or(Ok(()), |_| Err("the disk said no".into()))
    }
}

/// Opens the appearance of an app on `store`, as its first window does.
pub(crate) fn open(cx: &mut TestAppContext, store: &Arc<Watched>, offered: bool) {
    cx.update(|cx| {
        cx.set_global(Fonts {
            missing: Vec::new(),
        });
        service::start(Some(store.clone()), offered, cx);
    });
}

/// The app of before is gone, and nothing of it is left in memory.
fn forget_the_look() {
    profiles::set_active(Look {
        profile: &V4,
        mode: ThemeMode::Dark,
    });
}

/// The app closes and lets its folder go, so another one can open it.
fn close(
    cx: &mut TestAppContext,
    runtime: &tokio::runtime::Runtime,
    core: Arc<ikore_core::AppCore>,
) {
    cx.quit();
    cx.update(|cx| cx.remove_global::<Service>());
    runtime.block_on(core.shutdown());
}

fn now<R>(cx: &TestAppContext, read: impl FnOnce(&Service) -> R) -> R {
    cx.read(|cx| read(cx.global::<Service>()))
}

fn apply(cx: &mut TestAppContext, look: Look, replace: bool) -> Result<u64, Refusal> {
    let generation = now(cx, Service::generation);
    cx.update(|cx| service::apply(look, generation, replace, cx))
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// T05, on the real database, closed and opened again.
#[gpui::test]
fn a_choice_is_written_once_and_the_next_opening_shows_it(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
    third: &mut TestAppContext,
) {
    let folder = IsolatedTestEnvironment::new();
    let runtime = runtime();
    let chosen = look(INDUSTRIAL, ThemeMode::Light);
    {
        let core = open_isolated_core(&folder, &runtime);
        let store = Watched::over(core.clone());
        store.put(LEGACY_KEY, "light");
        store.put("ui.reduced_motion", "true");
        open(first, &store, true);
        // Nobody chose yet: the default, in the mode the person already had, and nothing written.
        assert_eq!(profiles::active(), Look::standard(ThemeMode::Light));
        assert_eq!(now(first, Service::kept), Kept::Nothing);
        assert_eq!((store.writes(), store.raw(KEY)), (0, None));

        apply(first, chosen, false).unwrap();
        // It is not on screen before it is on disk.
        assert_eq!(profiles::active(), Look::standard(ThemeMode::Light));
        assert_eq!(now(first, Service::saving), Some(chosen));
        first.run_until_parked();
        assert_eq!(profiles::active(), chosen);
        assert_eq!(now(first, Service::kept), Kept::Saved);
        assert_eq!(now(first, Service::generation), 1);
        assert_eq!(now(first, Service::saving), None);
        // One write, of the record alone.
        assert_eq!(store.writes(), 1);
        assert_eq!(store.raw(KEY), Some(write(chosen)));
        assert_eq!(store.raw(LEGACY_KEY).as_deref(), Some("light"));
        assert_eq!(store.raw("ui.reduced_motion").as_deref(), Some("true"));

        // The same choice again is nothing to save.
        assert_eq!(apply(first, chosen, false), Err(Refusal::Same));
        assert_eq!(store.writes(), 1);
        drop(store);
        close(first, &runtime, core);
    }
    forget_the_look();
    {
        let core = open_isolated_core(&folder, &runtime);
        let store = Watched::over(core.clone());
        open(second, &store, true);
        assert_eq!(profiles::active(), chosen);
        assert_eq!(now(second, Service::kept), Kept::Saved);
        assert_eq!(store.writes(), 0, "opening writes nothing");
        // Only the title changes: the mode stays.
        let kept = profiles::active();
        apply(second, look(COMPACT, kept.mode), false).unwrap();
        second.run_until_parked();
        drop(store);
        close(second, &runtime, core);
    }
    forget_the_look();
    let core = open_isolated_core(&folder, &runtime);
    open(third, &Watched::over(core.clone()), true);
    assert_eq!(profiles::active(), look(COMPACT, ThemeMode::Light));
    close(third, &runtime, core);
}

/// Until the profiles are for everyone, the app is the v4 of always, and `ui.appearance` waits.
#[gpui::test]
fn the_app_of_today_keeps_the_v4_and_its_theme(
    first: &mut TestAppContext,
    second: &mut TestAppContext,
) {
    let kept = write(look(INDUSTRIAL, ThemeMode::Dark));
    let store = Watched::with(&[(LEGACY_KEY, "light"), (KEY, &kept)]);
    open(first, &store, false);
    assert!(profiles::active().is_v4());
    assert_eq!(theme::mode(), ThemeMode::Light);
    first.update(|cx| service::choose_mode(ThemeMode::Dark, cx).unwrap());
    first.run_until_parked();
    assert_eq!(theme::mode(), ThemeMode::Dark);
    assert_eq!(store.raw(LEGACY_KEY).as_deref(), Some("dark"));
    assert_eq!(store.raw(KEY), Some(kept));

    // A theme that could not be saved is not shown either.
    *store.faults.lock().unwrap() = vec![Fault::Before];
    first.update(|cx| service::choose_mode(ThemeMode::Light, cx).unwrap());
    first.run_until_parked();
    assert_eq!(theme::mode(), ThemeMode::Dark);
    assert_eq!(now(first, Service::outcome).map(|(_, ok)| ok), Some(false));

    forget_the_look();
    open(second, &store, false);
    assert_eq!(theme::mode(), ThemeMode::Dark);
}

/// T06: a save that fails leaves the look, the disk and the choice as they were.
#[gpui::test]
fn a_failed_save_changes_nothing_and_can_be_tried_again(cx: &mut TestAppContext) {
    let before = write(look(COMPACT, ThemeMode::Dark));
    let store = Watched::with(&[(KEY, &before)]);
    open(cx, &store, true);
    let chosen = look(INDUSTRIAL, ThemeMode::Light);

    *store.faults.lock().unwrap() = vec![Fault::Before];
    let attempt = apply(cx, chosen, false).unwrap();
    cx.run_until_parked();
    assert_eq!(now(cx, Service::outcome), Some((attempt, false)));
    assert_eq!(profiles::active(), look(COMPACT, ThemeMode::Dark));
    assert_eq!(now(cx, Service::generation), 0);
    assert_eq!(now(cx, Service::kept), Kept::Saved);
    assert_eq!(store.raw(KEY).as_deref(), Some(before.as_str()));

    let again = apply(cx, chosen, false).unwrap();
    cx.run_until_parked();
    assert_eq!(now(cx, Service::outcome), Some((again, true)));
    assert_eq!(profiles::active(), chosen);
    assert_eq!(store.raw(KEY), Some(write(chosen)));

    // The disk took it and answered with an error: what is there decides, and it is not written
    // twice.
    let writes = store.writes();
    *store.faults.lock().unwrap() = vec![Fault::After];
    apply(cx, look(COMPACT, ThemeMode::Light), false).unwrap();
    cx.run_until_parked();
    assert_eq!(now(cx, Service::outcome).map(|(_, ok)| ok), Some(true));
    assert_eq!(profiles::active(), look(COMPACT, ThemeMode::Light));
    assert_eq!(store.writes(), writes + 1);
}

#[gpui::test]
fn a_second_choice_waits_for_the_first_and_quitting_does_not_lose_it(cx: &mut TestAppContext) {
    let store = Watched::with(&[]);
    open(cx, &store, true);
    let chosen = look(INDUSTRIAL, ThemeMode::Dark);
    apply(cx, chosen, false).unwrap();
    // The same press twice, and another choice.
    assert_eq!(apply(cx, chosen, false), Err(Refusal::Saving));
    let other = look(COMPACT, ThemeMode::Dark);
    assert_eq!(apply(cx, other, false), Err(Refusal::Saving));
    cx.update(|cx| {
        assert_eq!(
            service::choose_mode(ThemeMode::Light, cx),
            Err(Refusal::Saving)
        );
    });
    // The app goes away while it is being saved.
    cx.quit();
    assert_eq!(store.writes(), 1);
    assert_eq!(store.raw(KEY), Some(write(chosen)));
}

#[gpui::test]
fn without_a_store_or_a_typeface_nothing_is_said_to_be_saved(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(Fonts {
            missing: vec!["Iosevka"],
        });
        service::start(None, true, cx);
    });
    let industrial = look(INDUSTRIAL, ThemeMode::Dark);
    assert_eq!(apply(cx, industrial, false), Err(Refusal::NoStore));
    cx.update(|cx| {
        cx.remove_global::<Service>();
        service::start(Some(Watched::with(&[])), true, cx);
    });
    let compact = look(COMPACT, ThemeMode::Dark);
    assert_eq!(apply(cx, compact, false), Err(Refusal::Typefaces));
    assert!(apply(cx, industrial, false).is_ok());
}

/// GPUI gives a tenth of a second to what is left when the app closes; the disk may need more.
#[test]
fn the_app_waits_for_a_slow_disk_before_it_ends() {
    use std::time::{Duration, Instant};
    struct Slow(Arc<Watched>);
    impl Store for Slow {
        fn read(&self, key: &str) -> Result<Option<String>, String> {
            self.0.read(key)
        }
        fn write(&self, key: &str, value: &str) -> Result<(), String> {
            std::thread::sleep(Duration::from_millis(400));
            self.0.write(key, value)
        }
    }
    let store = Watched::with(&[]);
    let slow = Arc::new(Slow(store.clone()));
    let chosen = look(INDUSTRIAL, ThemeMode::Dark);
    // The real executor, whose tasks go on after the app is gone.
    gpui::Application::headless().run(move |cx| {
        cx.set_global(Fonts {
            missing: Vec::new(),
        });
        service::start(Some(slow), true, cx);
        service::apply(chosen, 0, false, cx).unwrap();
        cx.quit();
    });
    let before = Instant::now();
    assert!(service::finish_saving(Duration::from_secs(10)));
    assert!(before.elapsed() < Duration::from_secs(10));
    assert_eq!(store.raw(KEY), Some(write(chosen)));
}

/// The v4 stands in when even the default has no typefaces. It is not a choice to be saved.
#[gpui::test]
fn the_look_that_stands_in_is_never_written_down(cx: &mut TestAppContext) {
    let kept = write(look(COMPACT, ThemeMode::Dark));
    let store = Watched::with(&[(KEY, &kept)]);
    cx.update(|cx| {
        cx.set_global(Fonts {
            missing: vec!["Iosevka", "Space Grotesk"],
        });
        service::start(Some(store.clone()), true, cx);
        let light = service::choose_mode(ThemeMode::Light, cx);
        assert_eq!(light, Err(Refusal::Typefaces));
        let v4 = profiles::active().in_mode(ThemeMode::Light);
        assert_eq!(service::apply(v4, 0, true, cx), Err(Refusal::Typefaces));
    });
    assert_eq!((store.writes(), store.raw(KEY)), (0, Some(kept)));
}

/// T13: two windows begin from the same look. One wins, and the other hears of it.
#[gpui::test]
fn of_two_choices_over_the_same_look_one_wins_and_every_window_follows(cx: &mut TestAppContext) {
    let store = Watched::with(&[]);
    open(cx, &store, true);
    let one = cx.add_window(|_, cx| AppModel::new_for_test(cx));
    let two = cx.add_window(|_, cx| AppModel::new_for_test(cx));
    cx.run_until_parked();
    let began = now(cx, Service::generation);
    let (industrial, compact) = (
        look(INDUSTRIAL, ThemeMode::Light),
        look(COMPACT, ThemeMode::Dark),
    );
    PAINTED.take();
    cx.update(|cx| {
        service::apply(industrial, began, false, cx).unwrap();
        // Before the first is on disk.
        let second = service::apply(compact, began, false, cx);
        assert_eq!(second, Err(Refusal::Saving));
    });
    cx.run_until_parked();
    // And after it.
    cx.update(|cx| {
        let second = service::apply(compact, began, false, cx);
        assert_eq!(second, Err(Refusal::Stale));
    });
    cx.run_until_parked();
    assert_eq!(profiles::active(), industrial);
    assert_eq!(store.writes(), 1);
    assert_eq!(store.raw(KEY), Some(write(industrial)));
    // Each caption once, in the colour that won.
    assert_eq!(PAINTED.take(), [0xd8dddf, 0xd8dddf]);

    // Knowing of the change, the second one is a new choice.
    apply(cx, compact, false).unwrap();
    cx.run_until_parked();
    assert_eq!(profiles::active(), compact);
    assert_eq!(PAINTED.take(), [0x091616, 0x091616]);
    // A window that opens now follows the look in use, and reads nothing again.
    let three = cx.add_window(|_, cx| AppModel::new_for_test(cx));
    cx.run_until_parked();
    assert_eq!(now(cx, Service::generation), 2);
    for window in [one, two, three] {
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
    }
}

/// The theme command outside the editor: the same save, in the same record.
#[gpui::test]
fn the_theme_command_saves_the_mode_of_the_profile_in_use(cx: &mut TestAppContext) {
    let store = Watched::with(&[
        (LEGACY_KEY, "dark"),
        (KEY, &write(look(INDUSTRIAL, ThemeMode::Dark))),
    ]);
    open(cx, &store, true);
    let (model, cx) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
    cx.simulate_resize(size(px(1280.0), px(800.0)));
    cx.run_until_parked();
    let toggle = |cx: &mut gpui::VisualTestContext, with_window: bool| {
        cx.update(|window, cx| {
            model.update(cx, |model, cx| {
                if with_window {
                    model.dispatch_ui_command(UiCommand::ToggleTheme, "test", window, cx)
                } else {
                    model.dispatch_ui_command_no_window(UiCommand::ToggleTheme, "test", cx)
                }
            })
        })
    };
    assert!(toggle(cx, true).ok);
    // It is still being saved: a second press does not start another.
    assert!(!toggle(cx, false).ok);
    cx.run_until_parked();
    assert_eq!(profiles::active(), look(INDUSTRIAL, ThemeMode::Light));
    assert!(toggle(cx, false).ok);
    cx.run_until_parked();
    assert_eq!(profiles::active(), look(INDUSTRIAL, ThemeMode::Dark));
    assert_eq!(store.writes(), 2);
    assert_eq!(store.raw(LEGACY_KEY).as_deref(), Some("dark"));

    *store.faults.lock().unwrap() = vec![Fault::Before];
    toggle(cx, true);
    cx.run_until_parked();
    assert_eq!(profiles::active(), look(INDUSTRIAL, ThemeMode::Dark));
    model.read_with(cx, |model, _| {
        assert_eq!(model.status().as_ref(), SAVE_FAILED);
    });
}

/// T16: what each opening shows, and that it writes nothing.
#[test]
fn every_opening_shows_something_sound_and_leaves_the_record_as_it_was() {
    let compact = write(look(COMPACT, ThemeMode::Light));
    let newer = r#"{"schemaVersion":7,"look":"modern"}"#;
    let gone = r#"{"schemaVersion":1,"profileId":"neon","profileVersion":1,"mode":"light"}"#;
    let big = "x".repeat(100_000);
    let broken = Kept::Unusable(Why::Record(Unusable::Damaged));
    let (dark, light) = (ThemeMode::Dark, ThemeMode::Light);
    let default = Look::standard;
    // `ui.theme`, `ui.appearance`, and what the app shows and knows.
    type Case<'a> = (Option<&'a str>, Option<&'a str>, Look, Kept);
    let cases: [Case; 11] = [
        (None, None, default(dark), Kept::Nothing),
        (Some("dark"), None, default(dark), Kept::Nothing),
        (Some("light"), None, default(light), Kept::Nothing),
        (Some("blue"), None, default(dark), Kept::Nothing),
        // The record wins over a theme that says something else.
        (
            Some("dark"),
            Some(&compact),
            look(COMPACT, light),
            Kept::Saved,
        ),
        (Some("light"), Some("{\"schema"), default(light), broken),
        (None, Some(""), default(dark), broken),
        (Some("light"), Some(&big), default(light), broken),
        (
            Some("light"),
            Some(newer),
            default(light),
            Kept::Unusable(Why::Record(Unusable::Newer)),
        ),
        // The mode of a profile that left is still the one the person chose.
        (
            Some("dark"),
            Some(gone),
            default(light),
            Kept::Unusable(Why::Record(Unusable::Gone(light))),
        ),
        (Some("LIGHT"), None, default(light), Kept::Nothing),
    ];
    for (theme, record, shown, kept) in cases {
        let entries = [(LEGACY_KEY, theme), (KEY, record)];
        let entries: Vec<_> = entries
            .into_iter()
            .filter_map(|(key, value)| value.map(|value| (key, value)))
            .collect();
        let store = Watched::with(&entries);
        forget_the_look();
        let mut cx = TestAppContext::single();
        open(&mut cx, &store, true);
        assert_eq!(profiles::active(), shown, "{theme:?} {record:?}");
        assert_eq!(now(&cx, Service::kept), kept, "{theme:?} {record:?}");
        assert_eq!(store.writes(), 0);
        assert_eq!(store.raw(LEGACY_KEY).as_deref(), theme);
        assert_eq!(store.raw(KEY).as_deref(), record);
        cx.quit();
    }
}

#[gpui::test]
fn a_record_that_cannot_be_used_is_replaced_only_when_the_person_says_so(cx: &mut TestAppContext) {
    let newer = r#"{"schemaVersion":2,"mode":"system"}"#;
    let store = Watched::with(&[(KEY, newer)]);
    open(cx, &store, true);
    let default = Look::standard(ThemeMode::Dark);
    assert_eq!(profiles::active(), default);
    // Not by a choice, nor by going back to the default that is already on screen, nor by the
    // theme command.
    for wanted in [look(COMPACT, ThemeMode::Dark), default] {
        assert_eq!(apply(cx, wanted, false), Err(Refusal::Replaces));
    }
    cx.update(|cx| {
        assert_eq!(
            service::choose_mode(ThemeMode::Light, cx),
            Err(Refusal::Replaces)
        );
    });
    assert_eq!(
        (store.writes(), store.raw(KEY).as_deref()),
        (0, Some(newer))
    );

    // A replacement that fails leaves it there too.
    *store.faults.lock().unwrap() = vec![Fault::Before];
    apply(cx, default, true).unwrap();
    cx.run_until_parked();
    assert_eq!(store.raw(KEY).as_deref(), Some(newer));
    assert!(matches!(now(cx, Service::kept), Kept::Unusable(_)));

    // The repair writes, even with nothing to change on screen.
    apply(cx, default, true).unwrap();
    cx.run_until_parked();
    assert_eq!(store.raw(KEY), Some(write(default)));
    assert_eq!(now(cx, Service::kept), Kept::Saved);
}

#[gpui::test]
fn preferences_that_cannot_be_read_are_not_written_over(cx: &mut TestAppContext) {
    let kept = write(look(COMPACT, ThemeMode::Light));
    let store = Watched::with(&[(KEY, &kept)]);
    *store.unreadable.lock().unwrap() = true;
    open(cx, &store, true);
    assert_eq!(profiles::active(), Look::standard(ThemeMode::Dark));
    assert_eq!(now(cx, Service::kept), Kept::Unread);
    let industrial = look(INDUSTRIAL, ThemeMode::Dark);
    assert_eq!(apply(cx, industrial, true), Err(Refusal::Unread));
    cx.update(service::read_again);
    assert_eq!(now(cx, Service::kept), Kept::Unread);

    *store.unreadable.lock().unwrap() = false;
    cx.update(service::read_again);
    cx.run_until_parked();
    assert_eq!(profiles::active(), look(COMPACT, ThemeMode::Light));
    assert_eq!(now(cx, Service::kept), Kept::Saved);
    assert_eq!((store.writes(), store.raw(KEY)), (0, Some(kept)));
    assert!(apply(cx, industrial, false).is_ok());
}

/// A saved profile without its typefaces is not shown under its name, and if the default has none
/// either, the app is the v4.
#[test]
fn a_profile_without_its_typefaces_gives_way_and_is_kept() {
    let kept = write(look(COMPACT, ThemeMode::Light));
    for (missing, shown) in [
        (vec!["Iosevka"], Look::standard(ThemeMode::Light)),
        (
            vec!["Iosevka", "Space Grotesk"],
            Look {
                profile: &V4,
                mode: ThemeMode::Light,
            },
        ),
    ] {
        let store = Watched::with(&[(KEY, &kept)]);
        let cx = TestAppContext::single();
        cx.update(|cx| {
            cx.set_global(Fonts { missing });
            service::start(Some(store.clone()), true, cx);
        });
        assert_eq!(profiles::active(), shown);
        let why = Kept::Unusable(Why::Typefaces);
        assert_eq!(now(&cx, Service::kept), why);
        assert_eq!(
            (store.writes(), store.raw(KEY).as_deref()),
            (0, Some(kept.as_str()))
        );
        cx.quit();
    }
}

/// An older Ikore reads `ui.theme` alone. Coming back, the record still says what was chosen.
#[gpui::test]
fn an_older_ikore_and_back_finds_the_choice_again(
    new: &mut TestAppContext,
    old: &mut TestAppContext,
    again: &mut TestAppContext,
) {
    let store = Watched::with(&[(LEGACY_KEY, "light")]);
    open(new, &store, true);
    apply(new, look(COMPACT, ThemeMode::Dark), false).unwrap();
    new.run_until_parked();
    assert_eq!(store.raw(LEGACY_KEY).as_deref(), Some("light"));

    forget_the_look();
    open(old, &store, false);
    assert!(profiles::active().is_v4());
    assert_eq!(theme::mode(), ThemeMode::Light);
    old.update(|cx| service::choose_mode(ThemeMode::Dark, cx).unwrap());
    old.run_until_parked();

    forget_the_look();
    open(again, &store, true);
    assert_eq!(profiles::active(), look(COMPACT, ThemeMode::Dark));
}

use crate::visual_qa::QaEnvGuard;

/// Normal launch (no QA env vars): offers profiles in `Ikore Default`, preserves legacy `ui.theme`
/// without writing, persists `ui.appearance` on Apply, recovers from future/invalid records, and
/// falls back safely to v4 when default typefaces are missing (T05 / T16 / §7.4).
#[gpui::test]
fn appearance_normal_boot_offers_profiles_in_ikore_default_and_preserves_legacy_theme(
    empty_cx: &mut TestAppContext,
    legacy_cx: &mut TestAppContext,
    reopen_cx: &mut TestAppContext,
    future_cx: &mut TestAppContext,
    missing_cx: &mut TestAppContext,
) {
    let _theme = theme::ThemeTestGuard::new();
    let _env = QaEnvGuard::set(&[]);
    let runtime = runtime();

    // 1. Fresh database: Ikore Default Dark, profiles offered, zero writes.
    {
        let folder = IsolatedTestEnvironment::new();
        let core = open_isolated_core(&folder, &runtime);
        forget_the_look();
        empty_cx.update(|cx| {
            cx.set_global(Fonts {
                missing: Vec::new(),
            });
            crate::visual_qa::start_appearance(Some(core.clone()), cx);
        });
        assert!(now(empty_cx, Service::offered));
        assert_eq!(profiles::active(), Look::standard(ThemeMode::Dark));
        assert_eq!(now(empty_cx, Service::kept), Kept::Nothing);
        assert_eq!(Store::read(&*core, KEY).unwrap(), None);
        assert_eq!(Store::read(&*core, LEGACY_KEY).unwrap(), None);
        close(empty_cx, &runtime, core);
    }

    // 2. Legacy `ui.theme = light`: opens in Ikore Default Light without writing; Apply writes
    // only `ui.appearance` and persists across restart while keeping `ui.theme` intact.
    let folder = IsolatedTestEnvironment::new();
    let industrial = look(INDUSTRIAL, ThemeMode::Light);
    {
        let core = open_isolated_core(&folder, &runtime);
        Store::write(&*core, LEGACY_KEY, "light").unwrap();
        forget_the_look();
        legacy_cx.update(|cx| {
            cx.set_global(Fonts {
                missing: Vec::new(),
            });
            crate::visual_qa::start_appearance(Some(core.clone()), cx);
        });
        assert!(now(legacy_cx, Service::offered));
        assert_eq!(profiles::active(), Look::standard(ThemeMode::Light));
        assert_eq!(now(legacy_cx, Service::kept), Kept::Nothing);
        assert_eq!(Store::read(&*core, KEY).unwrap(), None);

        apply(legacy_cx, industrial, false).unwrap();
        legacy_cx.run_until_parked();
        assert_eq!(profiles::active(), industrial);
        assert_eq!(Store::read(&*core, KEY).unwrap(), Some(write(industrial)));
        assert_eq!(
            Store::read(&*core, LEGACY_KEY).unwrap().as_deref(),
            Some("light")
        );
        close(legacy_cx, &runtime, core);
    }
    forget_the_look();
    {
        let core = open_isolated_core(&folder, &runtime);
        reopen_cx.update(|cx| {
            cx.set_global(Fonts {
                missing: Vec::new(),
            });
            crate::visual_qa::start_appearance(Some(core.clone()), cx);
        });
        assert!(now(reopen_cx, Service::offered));
        assert_eq!(profiles::active(), industrial);
        assert_eq!(now(reopen_cx, Service::kept), Kept::Saved);
        close(reopen_cx, &runtime, core);
    }

    // 3. Future schema record: preserves raw bytes, falls back to Ikore Default Light from legacy
    // `ui.theme`, requires explicit replace to restore defaults (`Ikore Default Dark`).
    let newer = r#"{"schemaVersion":99,"mode":"dark"}"#;
    {
        let core = open_isolated_core(&folder, &runtime);
        Store::write(&*core, KEY, newer).unwrap();
        forget_the_look();
        future_cx.update(|cx| {
            cx.set_global(Fonts {
                missing: Vec::new(),
            });
            crate::visual_qa::start_appearance(Some(core.clone()), cx);
        });
        assert_eq!(profiles::active(), Look::standard(ThemeMode::Light));
        assert_eq!(
            now(future_cx, Service::kept),
            Kept::Unusable(Why::Record(Unusable::Newer))
        );
        assert_eq!(Store::read(&*core, KEY).unwrap().as_deref(), Some(newer));
        let restored = Look::standard(ThemeMode::Dark);
        assert_eq!(apply(future_cx, restored, false), Err(Refusal::Replaces));
        apply(future_cx, restored, true).unwrap();
        future_cx.run_until_parked();
        assert_eq!(profiles::active(), restored);
        assert_eq!(Store::read(&*core, KEY).unwrap(), Some(write(restored)));
        close(future_cx, &runtime, core);
    }

    // 4. Missing default typefaces: falls back to v4 preserving legacy mode without writing.
    {
        let missing_folder = IsolatedTestEnvironment::new();
        let core = open_isolated_core(&missing_folder, &runtime);
        Store::write(&*core, LEGACY_KEY, "light").unwrap();
        forget_the_look();
        missing_cx.update(|cx| {
            cx.set_global(Fonts {
                missing: vec!["Space Grotesk"],
            });
            crate::visual_qa::start_appearance(Some(core.clone()), cx);
        });
        assert!(now(missing_cx, Service::offered));
        assert_eq!(
            profiles::active(),
            Look {
                profile: &V4,
                mode: ThemeMode::Light,
            }
        );
        assert_eq!(Store::read(&*core, KEY).unwrap(), None);
        close(missing_cx, &runtime, core);
    }
}

/// Security contract: `IKORE_VISUAL_QA_FAIL_SAVES` must never induce artificial write failures
/// outside a QA/demo session, and remains active inside QA/demo (`VisualQaSession::under_qa`).
#[gpui::test]
fn appearance_fail_saves_env_is_ignored_outside_qa_and_active_under_qa(
    normal_cx: &mut TestAppContext,
    qa_cx: &mut TestAppContext,
) {
    let _theme = theme::ThemeTestGuard::new();
    let runtime = runtime();
    let chosen = look(INDUSTRIAL, ThemeMode::Light);

    // Outside QA: `IKORE_VISUAL_QA_FAIL_SAVES=1` is completely ignored.
    {
        let _env = QaEnvGuard::set(&[("IKORE_VISUAL_QA_FAIL_SAVES", "1")]);
        let folder = IsolatedTestEnvironment::new();
        let core = open_isolated_core(&folder, &runtime);
        forget_the_look();
        normal_cx.update(|cx| {
            cx.set_global(Fonts {
                missing: Vec::new(),
            });
            crate::visual_qa::start_appearance(Some(core.clone()), cx);
        });
        assert!(now(normal_cx, Service::offered));
        let attempt = apply(normal_cx, chosen, false).unwrap();
        normal_cx.run_until_parked();
        assert_eq!(now(normal_cx, Service::outcome), Some((attempt, true)));
        assert_eq!(profiles::active(), chosen);
        assert_eq!(Store::read(&*core, KEY).unwrap(), Some(write(chosen)));
        close(normal_cx, &runtime, core);
    }

    // Inside QA/demo (`IKORE_VISUAL_QA_SCENARIO=demo-4g`): first save fails, second succeeds.
    {
        let _env = QaEnvGuard::set(&[
            ("IKORE_VISUAL_QA_SCENARIO", "demo-4g"),
            ("IKORE_VISUAL_QA_FAIL_SAVES", "1"),
        ]);
        let folder = IsolatedTestEnvironment::new();
        let core = open_isolated_core(&folder, &runtime);
        forget_the_look();
        qa_cx.update(|cx| {
            cx.set_global(Fonts {
                missing: Vec::new(),
            });
            crate::visual_qa::start_appearance(Some(core.clone()), cx);
        });
        assert!(now(qa_cx, Service::offered));
        let first_attempt = apply(qa_cx, chosen, false).unwrap();
        qa_cx.run_until_parked();
        assert_eq!(now(qa_cx, Service::outcome), Some((first_attempt, false)));
        assert_eq!(profiles::active(), Look::standard(ThemeMode::Dark));
        assert_eq!(Store::read(&*core, KEY).unwrap(), None);

        let second_attempt = apply(qa_cx, chosen, false).unwrap();
        qa_cx.run_until_parked();
        assert_eq!(now(qa_cx, Service::outcome), Some((second_attempt, true)));
        assert_eq!(profiles::active(), chosen);
        assert_eq!(Store::read(&*core, KEY).unwrap(), Some(write(chosen)));
        close(qa_cx, &runtime, core);
    }
}

/// Historical `v4` comparison via `IKORE_VISUAL_QA_PROFILE=v4` works only under QA; normal boot
/// ignores the env var and opens in `Ikore Default`.
#[gpui::test]
fn appearance_qa_profile_env_accepts_v4_only_under_qa(
    normal_cx: &mut TestAppContext,
    qa_cx: &mut TestAppContext,
) {
    let _theme = theme::ThemeTestGuard::new();
    {
        let _env = QaEnvGuard::set(&[("IKORE_VISUAL_QA_PROFILE", "v4")]);
        forget_the_look();
        normal_cx.update(|cx| {
            cx.set_global(Fonts {
                missing: Vec::new(),
            });
            crate::visual_qa::start_appearance(None, cx);
        });
        assert_eq!(profiles::active(), Look::standard(ThemeMode::Dark));
    }
    {
        let _env = QaEnvGuard::set(&[
            ("IKORE_VISUAL_QA_SCENARIO", "4a-shell"),
            ("IKORE_VISUAL_QA_PROFILE", "v4"),
        ]);
        forget_the_look();
        qa_cx.update(|cx| {
            cx.set_global(Fonts {
                missing: Vec::new(),
            });
            crate::visual_qa::start_appearance(None, cx);
        });
        assert!(profiles::active().is_v4());
    }
}
