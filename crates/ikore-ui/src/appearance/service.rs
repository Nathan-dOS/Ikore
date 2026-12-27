//! The one place that changes the look of the app. A choice is saved first and shown after, so
//! what is on screen is what the next opening shows. Every window follows the same answer, and
//! an editor only holds a draft.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use gpui::{App, BorrowAppContext as _, Global};
use ikore_core::AppCore;
use tokio::sync::oneshot;

use super::font_catalog;
use super::preferences::{self, Unusable};
use super::profiles::{self, Look, V4};
use crate::theme::ThemeMode;

/// Where the choice is kept. The tests put a slow or a broken one in its place.
pub(crate) trait Store: Send + Sync {
    fn read(&self, key: &str) -> Result<Option<String>, String>;
    fn write(&self, key: &str, value: &str) -> Result<(), String>;
}

impl Store for AppCore {
    fn read(&self, key: &str) -> Result<Option<String>, String> {
        let persistence = self.persistence();
        persistence
            .get_ui_preference(key)
            .map_err(|e| e.to_string())
    }

    fn write(&self, key: &str, value: &str) -> Result<(), String> {
        let persistence = self.persistence();
        persistence
            .set_ui_preference(key, value)
            .map_err(|e| e.to_string())
    }
}

/// What is known of the saved choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kept {
    /// The look in use is the saved one.
    Saved,
    /// Nobody chose yet, so the app shows its default.
    Nothing,
    /// There is one that cannot be used. The default stands in for it, and it stays as it is.
    Unusable(Why),
    /// The preferences could not be read, so nothing is written over what they may hold.
    Unread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    Record(Unusable),
    /// One of its typefaces was not loaded.
    Typefaces,
}

/// Why a choice was not taken. Nothing was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// It is the look in use, and it is saved.
    Same,
    /// Another one is still being saved.
    Saving,
    /// The look in use changed after this choice began.
    Stale,
    /// It would write over a saved choice that this app cannot use: the person has to say so.
    Replaces,
    /// What is saved was not read yet.
    Unread,
    /// One of its typefaces is not here.
    Typefaces,
    /// There is nowhere to save it.
    NoStore,
}

/// A save on its way.
struct Saving {
    attempt: u64,
    look: Look,
    /// Told when it is on disk or refused, so the app waits for it before it quits.
    done: Option<oneshot::Receiver<()>>,
}

pub(crate) struct Service {
    store: Option<Arc<dyn Store>>,
    /// Whether the profiles can be chosen. Until 12H only the demonstration offers them, and the
    /// app keeps the v4 and its `ui.theme`.
    offered: bool,
    look: Look,
    kept: Kept,
    /// Grows with every change of the look in use.
    generation: u64,
    attempts: u64,
    saving: Option<Saving>,
    /// How the last save ended.
    outcome: Option<(u64, bool)>,
}

impl Global for Service {}

impl Service {
    pub(crate) fn offered(&self) -> bool {
        self.offered
    }

    pub(crate) fn look(&self) -> Look {
        self.look
    }

    pub(crate) fn kept(&self) -> Kept {
        self.kept
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// The look that is being saved.
    pub(crate) fn saving(&self) -> Option<Look> {
        self.saving.as_ref().map(|saving| saving.look)
    }

    /// The last save that ended, and whether it was written.
    pub(crate) fn outcome(&self) -> Option<(u64, bool)> {
        self.outcome
    }

    fn refuses(&self, look: Look, generation: u64, replace: bool, cx: &App) -> Option<Refusal> {
        if self.saving.is_some() {
            Some(Refusal::Saving)
        } else if generation != self.generation {
            Some(Refusal::Stale)
        } else if self.kept == Kept::Unread {
            Some(Refusal::Unread)
        } else if look == self.look && !matches!(self.kept, Kept::Unusable(_)) {
            Some(Refusal::Same)
        } else if self.store.is_none() {
            Some(Refusal::NoStore)
        } else if !available(look, cx) || (self.offered && look.is_v4()) {
            // The v4 stands in for a default without its typefaces, and is not a choice.
            Some(Refusal::Typefaces)
        } else if matches!(self.kept, Kept::Unusable(_)) && !replace {
            Some(Refusal::Replaces)
        } else {
            None
        }
    }
}

/// Whether the look can be shown as it is.
pub(crate) fn available(look: Look, cx: &App) -> bool {
    look.is_v4() || font_catalog::ready(look.profile.typography, cx)
}

/// Reads the saved choice and shows it, without writing anything. The first window does it; the
/// ones after it follow the look in use.
pub(crate) fn start(store: Option<Arc<dyn Store>>, offered: bool, cx: &mut App) {
    if cx.has_global::<Service>() {
        return;
    }
    let (look, kept) = saved(store.as_deref(), offered, cx);
    profiles::set_active(look);
    cx.set_global(Service {
        store,
        offered,
        look,
        kept,
        generation: 0,
        attempts: 0,
        saving: None,
        outcome: None,
    });
    cx.on_app_quit(|cx| {
        let done = cx
            .global_mut::<Service>()
            .saving
            .as_mut()
            .and_then(|saving| saving.done.take());
        async move {
            if let Some(done) = done {
                let _ = done.await;
            }
        }
    })
    .detach();
}

fn saved(store: Option<&dyn Store>, offered: bool, cx: &App) -> (Look, Kept) {
    let read = |key| store.map_or(Ok(None), |store| store.read(key));
    let legacy = read(preferences::LEGACY_KEY);
    let mode = preferences::legacy_mode(legacy.as_ref().ok().and_then(|text| text.as_deref()));
    if !offered {
        let look = Look {
            profile: &V4,
            mode: mode.unwrap_or_default(),
        };
        let kept = mode.map_or(Kept::Nothing, |_| Kept::Saved);
        return (look, kept);
    }
    // The v4 is there even when a typeface of the default is not.
    let default = |mode| {
        let look = Look::standard(mode);
        if available(look, cx) {
            look
        } else {
            Look { profile: &V4, mode }
        }
    };
    let or_dark = mode.unwrap_or_default();
    match read(preferences::KEY) {
        Err(_) => (default(or_dark), Kept::Unread),
        Ok(None) if legacy.is_err() => (default(or_dark), Kept::Unread),
        Ok(None) => (default(or_dark), Kept::Nothing),
        Ok(Some(text)) => match preferences::read(&text) {
            Ok(look) if available(look, cx) => (look, Kept::Saved),
            Ok(look) => (default(look.mode), Kept::Unusable(Why::Typefaces)),
            Err(why) => {
                let mode = match why {
                    Unusable::Gone(mode) => mode,
                    Unusable::Damaged | Unusable::Newer => or_dark,
                };
                (default(mode), Kept::Unusable(Why::Record(why)))
            }
        },
    }
}

/// Saves `look` and then shows it. `generation` is the one the choice began with, and `replace`
/// says the person agreed to write over a saved choice that cannot be used. Answers the number of
/// the attempt, whose end is in [`Service::outcome`].
pub(crate) fn apply(
    look: Look,
    generation: u64,
    replace: bool,
    cx: &mut App,
) -> Result<u64, Refusal> {
    let service = cx.try_global::<Service>().ok_or(Refusal::NoStore)?;
    if let Some(refusal) = service.refuses(look, generation, replace, cx) {
        return Err(refusal);
    }
    let store = service.store.clone().ok_or(Refusal::NoStore)?;
    let (key, text) = if service.offered {
        (preferences::KEY, preferences::write(look))
    } else {
        (preferences::LEGACY_KEY, look.mode.id().to_string())
    };
    let (tell, done) = oneshot::channel();
    let attempt = cx.update_global(|service: &mut Service, _| {
        service.attempts += 1;
        service.saving = Some(Saving {
            attempt: service.attempts,
            look,
            done: Some(done),
        });
        service.attempts
    });
    // On its own, so it ends even when the app goes away first (`finish_saving`).
    let (answer, answered) = oneshot::channel();
    let writing = Writing::begin();
    cx.background_executor()
        .spawn(async move {
            let _ = answer.send(keep(&*store, key, &text));
            drop(writing);
            let _ = tell.send(());
        })
        .detach();
    cx.spawn(async move |cx| {
        let written = answered.await.unwrap_or(Written::No);
        let _ = cx.update(|cx| finish(attempt, written, cx));
    })
    .detach();
    Ok(attempt)
}

/// Whether `text` is on disk. A write can fail after it reached the disk, so what is there
/// decides. SQLite waits five seconds at most for another writer, and nothing else is started
/// meanwhile.
fn keep(store: &dyn Store, key: &str, text: &str) -> Written {
    if store.write(key, text).is_ok() {
        return Written::Yes;
    }
    match store.read(key) {
        Ok(Some(found)) if found == text => Written::Yes,
        Ok(_) => Written::No,
        Err(_) => Written::Unknown,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    Yes,
    No,
    /// It failed, and what is on disk cannot be read either.
    Unknown,
}

/// The saves on their way in this process.
static WRITING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

struct Writing;

impl Writing {
    fn begin() -> Self {
        *WRITING.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        Self
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        *WRITING.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        WRITING.1.notify_all();
    }
}

/// Waits for a save that was on its way when the app closed, up to `limit`: GPUI itself waits for
/// a tenth of a second, and SQLite may wait for another writer. Answers whether all of them ended.
pub(crate) fn finish_saving(limit: Duration) -> bool {
    let count = WRITING.0.lock().unwrap_or_else(|e| e.into_inner());
    let (count, _) = WRITING
        .1
        .wait_timeout_while(count, limit, |count| *count > 0)
        .unwrap_or_else(|e| e.into_inner());
    *count == 0
}

fn finish(attempt: u64, written: Written, cx: &mut App) {
    let look = cx.update_global(|service: &mut Service, _| {
        let saving = service.saving.take_if(|saving| saving.attempt == attempt)?;
        service.outcome = Some((attempt, written == Written::Yes));
        if written == Written::Unknown && service.offered {
            // It is read again before anything else is written.
            service.kept = Kept::Unread;
        }
        (written == Written::Yes).then(|| {
            service.kept = Kept::Saved;
            saving.look
        })
    });
    if let Some(look) = look {
        show(look, cx);
    }
}

/// Changes only the mode, for the commands outside the editor. Where nothing is saved, as in the
/// demonstration, it is only for the session.
pub(crate) fn choose_mode(mode: ThemeMode, cx: &mut App) -> Result<(), Refusal> {
    let look = profiles::active().in_mode(mode);
    let Some(service) = cx.try_global::<Service>() else {
        show(look, cx);
        return Ok(());
    };
    if service.store.is_none() && !service.offered {
        show(look, cx);
        return Ok(());
    }
    let generation = service.generation;
    apply(look, generation, false, cx).map(|_| ())
}

/// Reads the preferences again, after they could not be read.
pub(crate) fn read_again(cx: &mut App) {
    let Some(service) = cx.try_global::<Service>() else {
        return;
    };
    if service.kept != Kept::Unread || service.saving.is_some() {
        return;
    }
    let (look, kept) = saved(service.store.as_deref(), service.offered, cx);
    cx.update_global(|service: &mut Service, _| service.kept = kept);
    if kept != Kept::Unread && look != profiles::active() {
        show(look, cx);
    }
}

/// Shows a look for the session, saving nothing: the visual QA and the measures.
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) fn show_for_qa(look: Look, cx: &mut App) {
    show(look, cx);
}

/// Says something else of the saved choice, or that a save is on its way, for the captures.
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) fn pretend_for_qa(kept: Kept, saving: bool, cx: &mut App) {
    if cx.has_global::<Service>() {
        cx.update_global(|service: &mut Service, _| {
            service.kept = kept;
            service.saving = saving.then_some(Saving {
                attempt: 0,
                look: service.look,
                done: None,
            });
        });
    }
}

/// Forgets where choices are kept: a demonstration writes nothing, except the one that offers
/// the profiles, in a folder of its own.
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) fn detach(cx: &mut App) {
    if cx
        .try_global::<Service>()
        .is_some_and(|service| !service.offered)
    {
        cx.update_global(|service: &mut Service, _| service.store = None);
    }
}

/// One change for every window: the look, the drawing and the native caption.
fn show(look: Look, cx: &mut App) {
    profiles::set_active(look);
    if cx.has_global::<Service>() {
        cx.update_global(|service: &mut Service, _| {
            service.look = look;
            service.generation += 1;
        });
    }
    cx.refresh_windows();
    // A window that is being updated right now takes its caption when that ends.
    cx.defer(|cx| {
        for window in cx.windows() {
            // One that is closing has no caption any more.
            let _ = window.update(cx, |_, window, _| crate::title_bar::paint(window));
        }
    });
}
