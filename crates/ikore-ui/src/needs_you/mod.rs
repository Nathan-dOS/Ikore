//! "Needs you" (`N163`, `N166`, `N218`, `I97`): what waits for the developer in every project,
//! answered from a card over the screen, by keyboard first, without leaving the place.
//!
//! The list comes typed from the core. The card is only its front: every answer goes through the
//! command that guards it, the first answer wins, and one given somewhere else is said so.

pub(crate) mod card;
#[cfg(any(test, feature = "visual-qa"))]
pub(crate) mod demo;
pub(crate) mod words;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, Context, Entity, FocusHandle, Focusable, Pixels, SharedString, Subscription, Task,
    Window, prelude::*,
};
use ikore_core::AppCore;
use ikore_core::app_sounds::{AppSound, SoundSettings, sound_of};
use ikore_core::orchestration::decisions::PendingDecisionKind;
use ikore_core::persistence_service::{
    ActivityEvent, ActivityKind, CardAnswer, CheckpointDecision, CheckpointOutcome, EventCursor,
    Need, NeedsYou, NeedsYouItem, ReviewSize, SessionKind, SessionStatus,
};

use crate::app_model::{AppModel, AppView};
use crate::session::HeaderNoticeKind;
use crate::text_input::{NativeTextInput, Submit};
use words::{Act, Choice, Writing, choices, enter_choice, receipt};

/// How long the counter glows when a card closes over things that still wait.
pub(crate) const GLOW: Duration = Duration::from_millis(1_200);
/// How long something new stays lit in the open card.
const FRESH: Duration = Duration::from_millis(1_800);
/// How long a receipt stays.
const RECEIPT: Duration = Duration::from_secs(5);
/// How long the counted size of a change is trusted: the developer may edit its files meanwhile.
const SIZES_FOR: Duration = Duration::from_secs(30);
const QUOTA_SEEN_KEY: &str = "ui.needs_you.quota_seen";

pub(crate) struct Asking {
    pub(crate) item: String,
    pub(crate) choice: Choice,
}

pub(crate) struct Draft {
    pub(crate) item: String,
    pub(crate) writing: Writing,
    pub(crate) input: Entity<NativeTextInput>,
    _submit: Subscription,
}

/// Where the keyboard goes at the next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TakeFocus {
    Card,
    Safe,
    Draft,
    /// Back to where it was before the card opened.
    Back,
}

pub(crate) struct NeedsYouState {
    items: Vec<NeedsYouItem>,
    /// False until the core answered once: the old counters speak until then.
    pub(crate) loaded: bool,
    loading: bool,
    task: Option<Task<()>>,
    sizes: HashMap<String, ReviewSize>,
    sizes_at: Instant,
    /// Raised by every answer: a reading that began before one shows a list that is over.
    generation: u64,
    /// Projects the last reading could not open; what they had stays on screen.
    pub(crate) unread: Vec<String>,
    /// What the developer wrote and did not send, by item and field: closing, stepping or a
    /// click outside never loses it.
    kept: HashMap<(String, &'static str), String>,
    /// Quota waits the developer accepted.
    quota_seen: HashSet<String>,
    pub(crate) open: bool,
    pub(crate) lit: Option<String>,
    pub(crate) asking: Option<Asking>,
    pub(crate) draft: Option<Draft>,
    busy: HashMap<String, Task<()>>,
    /// Answered here: what leaves the list for this reason was not answered elsewhere.
    answered: HashSet<String>,
    pub(crate) error: Option<(String, SharedString)>,
    pub(crate) receipt: Option<SharedString>,
    receipt_task: Option<Task<()>>,
    fresh: HashMap<String, Instant>,
    pub(crate) glow: Option<Instant>,
    /// The counter on screen, which the card hangs from.
    pub(crate) anchor: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) focus: FocusHandle,
    pub(crate) safe_focus: FocusHandle,
    take_focus: Option<TakeFocus>,
    return_focus: Option<FocusHandle>,
    pub(crate) scroll: gpui::ScrollHandle,
    /// Frames in which the open entry is brought into sight: it is scrolled by what was drawn
    /// the frame before, and opening it or asking something makes it grow.
    reveal: u8,
    /// Long parts of a tree the developer opened, in the card and in the review.
    pub(crate) unfolded: HashSet<String>,
    cursor: Option<EventCursor>,
    pub(crate) sounds: SoundSettings,
    pulsations: HashMap<String, SessionStatus>,
    started: chrono::DateTime<chrono::Utc>,
    #[cfg(test)]
    pub(crate) played: Vec<AppSound>,
}

impl NeedsYouState {
    pub(crate) fn new(cx: &mut Context<AppModel>) -> Self {
        Self {
            items: Vec::new(),
            loaded: false,
            loading: false,
            task: None,
            sizes: HashMap::new(),
            sizes_at: Instant::now(),
            generation: 0,
            unread: Vec::new(),
            kept: HashMap::new(),
            quota_seen: HashSet::new(),
            open: false,
            lit: None,
            asking: None,
            draft: None,
            busy: HashMap::new(),
            answered: HashSet::new(),
            error: None,
            receipt: None,
            receipt_task: None,
            fresh: HashMap::new(),
            glow: None,
            anchor: Rc::default(),
            focus: cx.focus_handle(),
            safe_focus: cx.focus_handle(),
            take_focus: None,
            return_focus: None,
            scroll: gpui::ScrollHandle::new(),
            reveal: 0,
            unfolded: HashSet::new(),
            cursor: None,
            sounds: SoundSettings::default(),
            pulsations: HashMap::new(),
            started: chrono::Utc::now(),
            #[cfg(test)]
            played: Vec::new(),
        }
    }

    /// What waits, without the quota waits the developer already accepted.
    pub(crate) fn waiting(&self) -> impl Iterator<Item = &NeedsYouItem> {
        self.items
            .iter()
            .filter(|item| !self.quota_seen.contains(&item.id))
    }

    pub(crate) fn count(&self) -> usize {
        self.waiting().count()
    }

    pub(crate) fn item(&self, id: &str) -> Option<&NeedsYouItem> {
        self.items.iter().find(|item| item.id == id)
    }

    pub(crate) fn lit_item(&self) -> Option<&NeedsYouItem> {
        self.lit.as_deref().and_then(|id| self.item(id))
    }

    pub(crate) fn is_busy(&self, id: &str) -> bool {
        self.busy.contains_key(id)
    }

    pub(crate) fn is_fresh(&self, id: &str) -> bool {
        self.fresh.get(id).is_some_and(|at| at.elapsed() < FRESH)
    }

    /// The keyboard goes from the card to a page: the page gives it back in the end.
    pub(crate) fn take_return_focus(&mut self) -> Option<FocusHandle> {
        self.return_focus.take()
    }

    /// Keeps a text for later; an empty one is forgotten.
    pub(crate) fn keep(&mut self, item: &str, field: &'static str, text: String) {
        let key = (item.to_owned(), field);
        if text.trim().is_empty() {
            self.kept.remove(&key);
        } else {
            self.kept.insert(key, text);
        }
    }

    pub(crate) fn kept(&self, item: &str, field: &'static str) -> Option<String> {
        self.kept.get(&(item.to_owned(), field)).cloned()
    }

    fn forget_kept(&mut self, item: &str) {
        self.kept.retain(|(id, _), _| id != item);
    }

    /// Puts the text being written away, whole.
    fn put_draft_away(&mut self, cx: &gpui::App) {
        if let Some(draft) = self.draft.take() {
            let text = draft.input.read(cx).value().to_owned();
            self.keep(&draft.item, draft.writing.field(), text);
        }
    }

    /// The Home is gone: a question that was not answered is not asked any more, and what was
    /// written is kept.
    pub(crate) fn rest(&mut self, cx: &gpui::App) {
        if !self.open {
            self.asking = None;
            self.put_draft_away(cx);
        }
    }

    /// Answered from the review page.
    pub(crate) fn drop_answered(&mut self, id: &str) {
        self.generation += 1;
        self.forget_kept(id);
        self.items.retain(|item| item.id != id);
        self.answered.insert(id.to_owned());
        if self.lit.as_deref() == Some(id) {
            self.lit = None;
        }
    }

    /// The developer saw this wait for quota, and lets it go on.
    pub(crate) fn accept_quota(&mut self, id: &str) {
        self.quota_seen.insert(id.to_owned());
    }

    /// The keyboard goes to the queue at the next frame.
    pub(crate) fn hold_the_keyboard(&mut self) {
        self.take_focus = Some(TakeFocus::Card);
    }

    /// The one before or after the open one, among the ones `shown`.
    fn step(&self, forward: bool, shown: impl Fn(&NeedsYouItem) -> bool) -> Option<String> {
        let ids: Vec<&str> = self
            .waiting()
            .filter(|item| shown(item))
            .map(|item| item.id.as_str())
            .collect();
        let at = self
            .lit
            .as_deref()
            .and_then(|lit| ids.iter().position(|id| *id == lit));
        let next = match at {
            None => 0,
            Some(at) if forward => (at + 1) % ids.len().max(1),
            Some(at) => (at + ids.len().max(1) - 1) % ids.len().max(1),
        };
        ids.get(next).map(|id| (*id).to_owned())
    }

    /// Swaps the list in. Returns the ids that were not there before.
    fn take_items(&mut self, items: Vec<NeedsYouItem>) -> Vec<String> {
        let known: HashSet<String> = self.items.iter().map(|item| item.id.clone()).collect();
        let new: Vec<String> = items
            .iter()
            .filter(|item| !known.contains(&item.id))
            .map(|item| item.id.clone())
            .collect();
        let first = !self.loaded;
        self.loaded = true;
        self.sizes = items
            .iter()
            .filter_map(|item| match &item.need {
                Need::Review { checkpoint, size } => Some((checkpoint.id.clone(), size.clone())),
                _ => None,
            })
            .collect();
        self.items = items;
        self.fresh.retain(|_, at| at.elapsed() < FRESH);
        if first {
            return Vec::new();
        }
        for id in &new {
            self.fresh.insert(id.clone(), Instant::now());
        }
        new
    }

    /// Shows a list that no core stands behind.
    #[cfg(any(test, feature = "visual-qa"))]
    pub(crate) fn seed(&mut self, items: Vec<NeedsYouItem>) {
        self.loaded = false;
        let _ = self.take_items(items);
    }
}

/// What one reading of the core brings.
struct Reading {
    needs: NeedsYou,
    generation: u64,
    events: Vec<ActivityEvent>,
    cursor: EventCursor,
    first: Option<(SoundSettings, HashSet<String>)>,
}

impl AppModel {
    /// Reads what waits and what happened since the last time, off the interface thread.
    pub(crate) fn refresh_needs_you(&mut self, cx: &mut Context<Self>) {
        if self.needs_you.loading {
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        self.needs_you.loading = true;
        let state = &mut self.needs_you;
        let generation = state.generation;
        let sizes = if state.sizes_at.elapsed() < SIZES_FOR {
            state.sizes.clone()
        } else {
            state.sizes_at = Instant::now();
            HashMap::new()
        };
        let cursor = self.needs_you.cursor.clone();
        let runtime = core.runtime_handle().clone();
        self.needs_you.task = Some(cx.spawn(async move |this, cx| {
            let read = runtime
                .spawn_blocking(move || {
                    let persistence = core.persistence();
                    let first = cursor.is_none().then(|| {
                        let seen = persistence
                            .get_ui_preference(QUOTA_SEEN_KEY)
                            .ok()
                            .flatten()
                            .and_then(|text| serde_json::from_str(&text).ok())
                            .unwrap_or_default();
                        (persistence.sound_settings(), seen)
                    });
                    let cursor = match cursor {
                        Some(cursor) => cursor,
                        None => persistence.event_cursor()?,
                    };
                    // First what may fail: an event is only left behind once it was told.
                    let needs = persistence.needs_you(&sizes)?;
                    let (events, next) = persistence.activity_after(&cursor)?;
                    if next != cursor || first.is_some() {
                        persistence.save_event_cursor(&next)?;
                    }
                    Ok::<_, ikore_core::persistence_service::PersistenceServiceError>(Reading {
                        needs,
                        generation,
                        events,
                        cursor: next,
                        first,
                    })
                })
                .await;
            let _ = this.update(cx, |model, cx| {
                model.needs_you.loading = false;
                // A reading that failed keeps what is on screen; the next one tries again.
                if let Ok(Ok(reading)) = read {
                    model.take_reading(reading, cx);
                }
            });
        }));
    }

    fn take_reading(&mut self, reading: Reading, cx: &mut Context<Self>) {
        let state = &mut self.needs_you;
        if let Some((sounds, seen)) = reading.first {
            state.sounds = sounds;
            state.quota_seen = seen;
        }
        state.cursor = Some(reading.cursor);
        if reading.generation != state.generation {
            // Something was answered while it read: its list would bring the answered back.
            let items = state.items.clone();
            self.take_needs(items, reading.events, false, cx);
            self.refresh_needs_you(cx);
            return;
        }
        let mut items = reading.needs.items;
        let unread = reading.needs.unread;
        items.extend(
            state
                .items
                .iter()
                .filter(|item| unread.contains(&item.project_id))
                .cloned(),
        );
        let changed = state.items != items || state.unread != unread || !state.loaded;
        state.unread = unread;
        self.take_needs(items, reading.events, changed, cx);
    }

    /// Puts a new list on screen and says what happened with it, by sound and in the notices.
    pub(crate) fn take_needs(
        &mut self,
        items: Vec<NeedsYouItem>,
        events: Vec<ActivityEvent>,
        changed: bool,
        cx: &mut Context<Self>,
    ) {
        let lit_before = self.needs_you.lit.clone();
        let state = &mut self.needs_you;
        let new = state.take_items(items);
        let mut heard: Vec<ActivityKind> = Vec::new();
        // A checkpoint of `Implementation` has no event of its own: it is new on the list.
        heard.extend(
            new.iter()
                .filter_map(|id| state.item(id))
                .filter(|item| {
                    matches!(&item.need, Need::Decision(decision) if decision.checkpoint_id.is_some())
                })
                .map(|_| ActivityKind::CheckpointCreated),
        );
        if !new.is_empty() && !state.open {
            state.glow = Some(Instant::now());
        }
        // The card never stays on something that is gone.
        if let Some(lit) = lit_before
            && state.item(&lit).is_none()
        {
            // A wait that ended by itself was not answered by anyone.
            let elsewhere = !state.answered.remove(&lit)
                && (lit.starts_with("checkpoint:") || lit.starts_with("decision:"));
            let next = state.waiting().next().map(|item| item.id.clone());
            state.lit = next;
            if state
                .asking
                .as_ref()
                .is_some_and(|asking| asking.item == lit)
            {
                state.asking = None;
                state.take_focus = Some(TakeFocus::Card);
            }
            if state.draft.as_ref().is_some_and(|draft| draft.item == lit) {
                state.draft = None;
                state.take_focus = Some(TakeFocus::Card);
            }
            if state.open && elsewhere {
                let at = crate::time::current_clock_hhmm();
                self.show_receipt(format!("Answered somewhere else at {at}"), cx);
            }
        }
        let state = &mut self.needs_you;
        if state.open && state.lit.is_none() {
            let first = state.waiting().next().map(|item| item.id.clone());
            state.lit = first;
        }
        self.review_follows_the_list(cx);
        if self.active_view() == AppView::Home {
            self.derive_home();
        }
        self.tell_events(&events, &mut heard, cx);
        self.finished_pulsations(&mut heard);
        self.play_for(heard);
        if changed || !new.is_empty() {
            cx.notify();
        }
    }

    /// Puts what happened in the notices of the header. Only a long wait and a scheduled start
    /// come up on screen: a finished run is heard, and what waits is on the counter.
    fn tell_events(
        &mut self,
        events: &[ActivityEvent],
        heard: &mut Vec<ActivityKind>,
        cx: &mut Context<Self>,
    ) {
        for event in events.iter().filter(|event| !event.silent) {
            // What was recorded before this window opened is history: written, never heard.
            let past = chrono::DateTime::parse_from_rfc3339(&event.at)
                .is_ok_and(|at| at < self.needs_you.started);
            let message = format!("{} · {}", event.project_name, event.text.replace('`', ""));
            let source = format!("activity:{}", event.project_id);
            let shown = matches!(
                event.kind,
                ActivityKind::CheckpointWaiting | ActivityKind::ScheduleStarted
            );
            if shown && !past {
                self.notifications.queue.push_from(
                    source,
                    if event.kind == ActivityKind::CheckpointWaiting {
                        HeaderNoticeKind::Warning
                    } else {
                        HeaderNoticeKind::Notice
                    },
                    message,
                    None,
                );
            } else {
                self.notifications
                    .queue
                    .push_quiet(source, HeaderNoticeKind::Notice, message);
            }
            if !past {
                heard.push(event.kind);
            }
            cx.notify();
        }
    }

    /// `Implementation` ends without an event of its own: the sessions of the sidebar say it.
    fn finished_pulsations(&mut self, heard: &mut Vec<ActivityKind>) {
        let first = self.needs_you.pulsations.is_empty();
        let now: HashMap<String, SessionStatus> = self
            .projects_sidebar
            .projects
            .iter()
            .flat_map(|entry| &entry.sessions)
            .filter(|session| session.kind == SessionKind::Pulsation)
            .map(|session| (session.id.clone(), session.status))
            .collect();
        let before = std::mem::replace(&mut self.needs_you.pulsations, now);
        if first {
            return;
        }
        let finished = self.needs_you.pulsations.iter().any(|(id, status)| {
            *status == SessionStatus::Completed
                && before
                    .get(id)
                    .is_some_and(|before| *before != SessionStatus::Completed)
        });
        if finished {
            heard.push(ActivityKind::ExecutionCompleted);
        }
    }

    /// One sound for all that happened together, among the ones the developer left on.
    fn play_for(&mut self, heard: Vec<ActivityKind>) {
        let sounds = self.needs_you.sounds;
        let Some(sound) = sound_of(
            heard
                .into_iter()
                .filter(|kind| sound_of([*kind]).is_some_and(|sound| sounds.plays(sound))),
        ) else {
            return;
        };
        self.play_app_sound(sound);
    }

    pub(crate) fn play_app_sound(&mut self, sound: AppSound) {
        #[cfg(test)]
        self.needs_you.played.push(sound);
        // The demonstration puts the core aside, and its sounds can still be heard.
        #[cfg(any(test, feature = "visual-qa"))]
        let aside = self.visual_qa.as_ref().and_then(|demo| demo.core.as_ref());
        #[cfg(not(any(test, feature = "visual-qa")))]
        let aside: Option<&Arc<AppCore>> = None;
        if let Some(core) = self.core.as_ref().or(aside) {
            core.voice()
                .play_app_sound(sound, self.needs_you.sounds.volume);
        }
    }

    pub(crate) fn set_sound_settings(&mut self, settings: SoundSettings, cx: &mut Context<Self>) {
        self.needs_you.sounds = settings;
        if let Some(core) = &self.core
            && let Err(error) = core.persistence().save_sound_settings(&settings)
        {
            self.push_header_notice(HeaderNoticeKind::Error, error.to_string(), cx);
        }
        cx.notify();
    }

    fn show_receipt(&mut self, text: String, cx: &mut Context<Self>) {
        self.needs_you.receipt = Some(text.into());
        self.needs_you.receipt_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RECEIPT).await;
            let _ = this.update(cx, |model, cx| {
                model.needs_you.receipt = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Opens the card at `id`, or at the first that waits. Opens at the next one if it is open.
    pub(crate) fn open_needs_you(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        let state = &mut self.needs_you;
        if state.open {
            state.lit = id.or_else(|| state.step(true, |_| true));
            state.asking = None;
            state.put_draft_away(cx);
        } else {
            state.open = true;
            state.lit = id.or_else(|| state.waiting().next().map(|item| item.id.clone()));
            state.error = None;
        }
        state.take_focus = Some(TakeFocus::Card);
        self.scroll_to_lit();
        cx.notify();
    }

    fn scroll_to_lit(&mut self) {
        self.needs_you.reveal = 2;
    }

    /// Brings the open entry whole into sight, once its new size is known.
    fn reveal_lit(&mut self, window: &mut Window) {
        if self.needs_you.reveal == 0 {
            return;
        }
        self.needs_you.reveal -= 1;
        window.request_animation_frame();
        let state = &self.needs_you;
        if let Some(index) = state
            .waiting()
            .position(|item| Some(&item.id) == state.lit.as_ref())
        {
            state.scroll.scroll_to_item(index);
        }
    }

    /// The card goes back to the counter without an answer (`N166`); the counter glows if
    /// something still waits there.
    pub(crate) fn close_needs_you(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.needs_you;
        if !state.open {
            return;
        }
        state.open = false;
        state.asking = None;
        state.put_draft_away(cx);
        state.error = None;
        state.take_focus = Some(TakeFocus::Back);
        if state.count() > 0 {
            state.glow = Some(Instant::now());
        }
        cx.notify();
    }

    pub(crate) fn toggle_needs_you(&mut self, cx: &mut Context<Self>) {
        if self.needs_you.open {
            self.close_needs_you(cx);
        } else {
            self.open_needs_you(None, cx);
        }
    }

    pub(crate) fn step_needs_you(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.needs_you.asking.is_some() || self.needs_you.draft.is_some() {
            return;
        }
        // The Home may show one project only.
        let home = (self.active_view() == AppView::Home && !self.needs_you.open)
            .then(|| self.home_v4.filter.clone())
            .flatten();
        self.needs_you.lit = self.needs_you.step(forward, |item| {
            home.as_deref().is_none_or(|only| only == item.project_id)
        });
        self.scroll_to_lit();
        cx.notify();
    }

    /// One step back: from a question or a text to the card, and from the card to the counter.
    pub(crate) fn needs_you_escape(&mut self, cx: &mut Context<Self>) {
        let state = &mut self.needs_you;
        let writing = state.draft.is_some();
        state.put_draft_away(cx);
        if state.asking.take().is_some() || writing {
            state.take_focus = Some(TakeFocus::Card);
            cx.notify();
        } else {
            self.close_needs_you(cx);
        }
    }

    /// Opens an entry by the mouse.
    pub(crate) fn light_need(&mut self, id: &str, cx: &mut Context<Self>) {
        let state = &mut self.needs_you;
        if state.lit.as_deref() == Some(id) {
            return;
        }
        state.lit = Some(id.to_owned());
        state.asking = None;
        state.put_draft_away(cx);
        state.take_focus = Some(TakeFocus::Card);
        self.scroll_to_lit();
        cx.notify();
    }

    /// The digit of an option (`N166`): only the suggestions of a question have one.
    pub(crate) fn needs_you_digit(
        &mut self,
        digit: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(item) = self.needs_you.lit_item() else {
            return false;
        };
        let wanted = Act::Choose(digit.wrapping_sub(1));
        let Some(choice) = choices(item)
            .into_iter()
            .find(|choice| choice.act == wanted)
        else {
            return false;
        };
        let id = item.id.clone();
        self.choose_need(&id, choice, window, cx);
        true
    }

    pub(crate) fn needs_you_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The safe answer has the keyboard; Enter anywhere else in the card is it too.
        if self.needs_you.asking.is_some() {
            self.needs_you_escape(cx);
            return;
        }
        let Some(item) = self.needs_you.lit_item() else {
            return;
        };
        let Some(choice) = enter_choice(&choices(item)).cloned() else {
            return;
        };
        let id = item.id.clone();
        self.choose_need(&id, choice, window, cx);
    }

    /// The developer took an answer. One that needs a word or a second look asks for it first.
    pub(crate) fn choose_need(
        &mut self,
        id: &str,
        choice: Choice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.needs_you.is_busy(id) {
            return;
        }
        self.needs_you.lit = Some(id.to_owned());
        self.needs_you.error = None;
        if choice.confirm.is_some() {
            self.needs_you.put_draft_away(cx);
            self.needs_you.asking = Some(Asking {
                item: id.to_owned(),
                choice,
            });
            self.needs_you.take_focus = Some(TakeFocus::Safe);
            // The entry grew: its end must stay in sight.
            self.scroll_to_lit();
            cx.notify();
            return;
        }
        if let Act::Write(writing) = choice.act {
            self.write_need(id, writing, cx);
            return;
        }
        self.do_need(id, choice, String::new(), window, cx);
    }

    pub(crate) fn confirm_need(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(asking) = self.needs_you.asking.take() {
            self.needs_you.take_focus = Some(TakeFocus::Card);
            self.do_need(&asking.item, asking.choice, String::new(), window, cx);
        }
    }

    fn write_need(&mut self, id: &str, writing: Writing, cx: &mut Context<Self>) {
        let Some(item) = self.needs_you.item(id) else {
            return;
        };
        let start = match (&item.need, writing) {
            _ if self.needs_you.kept(id, writing.field()).is_some() => {
                self.needs_you.kept(id, writing.field()).unwrap_or_default()
            }
            (Need::LoopExhausted { output, .. }, Writing::Result) => output.clone(),
            (Need::ObservedDecision { proposal, .. }, Writing::Decision) => {
                proposal.decision.statement.clone()
            }
            _ => String::new(),
        };
        let placeholder = match writing {
            Writing::Adjustment => "What should change?",
            Writing::Answer => "Your answer",
            Writing::Result => "The result that goes on",
            Writing::Decision => "The decision, in one sentence",
        };
        let rows = if writing == Writing::Result { 10 } else { 4 };
        let input = cx.new(|cx| {
            let mut input = NativeTextInput::new(placeholder, cx)
                .multiline()
                .compact()
                .max_rows(rows);
            input.set_value(start, cx);
            input
        });
        let submit = cx.subscribe(&input, |model, _, _: &Submit, cx| {
            model.send_need_draft(cx);
        });
        self.needs_you.asking = None;
        self.needs_you.put_draft_away(cx);
        self.needs_you.draft = Some(Draft {
            item: id.to_owned(),
            writing,
            input,
            _submit: submit,
        });
        self.needs_you.take_focus = Some(TakeFocus::Draft);
        self.scroll_to_lit();
        cx.notify();
    }

    pub(crate) fn send_need_draft(&mut self, cx: &mut Context<Self>) {
        let Some(draft) = &self.needs_you.draft else {
            return;
        };
        let text = draft.input.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        let (id, writing) = (draft.item.clone(), draft.writing);
        let Some(choice) = self.needs_you.item(&id).and_then(|item| {
            choices(item)
                .into_iter()
                .find(|choice| choice.act == Act::Write(writing))
        }) else {
            return;
        };
        self.send_need(&id, choice, text, cx);
    }

    /// Goes somewhere, or sends the answer.
    fn do_need(
        &mut self,
        id: &str,
        choice: Choice,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match choice.act {
            Act::Review | Act::Open
                if self.active_view() == AppView::Home && !self.needs_you.open =>
            {
                let id = id.to_owned();
                let go = if choice.act == Act::Review {
                    crate::home_v4::trip::Go::Review(id.clone())
                } else {
                    crate::home_v4::trip::Go::Need(id.clone())
                };
                self.go_from_home(go, &crate::home_v4::queue_key(&id), window, cx);
            }
            Act::Review => self.open_need_review(id, cx),
            Act::Open => self.go_to_need(id, window, cx),
            Act::LetItWait => {
                self.needs_you.accept_quota(id);
                self.keep_quota_seen();
                self.settle_need(id, &choice, cx);
            }
            _ => self.send_need(id, choice, text, cx),
        }
    }

    fn keep_quota_seen(&mut self) {
        // Only waits that still exist are worth remembering.
        let state = &mut self.needs_you;
        let live: HashSet<String> = state.items.iter().map(|item| item.id.clone()).collect();
        state.quota_seen.retain(|id| live.contains(id));
        let text = serde_json::to_string(&state.quota_seen).unwrap_or_default();
        self.persist_ui_preference(QUOTA_SEEN_KEY, &text);
    }

    /// The thing was answered here: it leaves at once, and the next one is lit.
    pub(crate) fn settle_need(&mut self, id: &str, choice: &Choice, cx: &mut Context<Self>) {
        // On the Home it is seen leaving, and it stays written under the queue (`R71`).
        let told = self
            .needs_you
            .item(id)
            .map(|item| (item.project_id.clone(), receipt(item, choice)));
        let home = self.active_view() == AppView::Home;
        let state = &mut self.needs_you;
        let text = told.as_ref().map(|(_, text)| text.clone());
        // The next question of the same batch takes the place of this one, under the same id.
        let goes_on = self.core.is_some()
            && matches!(
                state.item(id).map(|item| &item.need),
                Some(Need::Question { position, total, .. }) if position + 1 < *total
            );
        state.generation += 1;
        state.forget_kept(id);
        if goes_on {
            if state.draft.as_ref().is_some_and(|draft| draft.item == id) {
                state.draft = None;
            }
            if (state.open || home) && state.draft.is_none() && state.asking.is_none() {
                state.take_focus = Some(TakeFocus::Card);
            }
            cx.notify();
            return;
        }
        self.leave_the_queue(id);
        #[cfg(any(test, feature = "visual-qa"))]
        if let Some(item) = self.needs_you.item(id).cloned() {
            crate::home_v4::demo::answered(self, &item, &choice.act, cx);
        }
        let state = &mut self.needs_you;
        let next = {
            let ids: Vec<&str> = state.waiting().map(|item| item.id.as_str()).collect();
            let after = state
                .items
                .iter()
                .skip_while(|item| item.id != id)
                .skip(1)
                .find(|item| ids.contains(&item.id.as_str()))
                .map(|item| item.id.clone());
            after.or_else(|| {
                ids.iter()
                    .find(|other| **other != id)
                    .map(|id| (*id).to_owned())
            })
        };
        let answered = !matches!(choice.act, Act::LetItWait);
        if answered {
            state.items.retain(|item| item.id != id);
            state.answered.insert(id.to_owned());
        }
        if state.lit.as_deref() == Some(id) {
            state.lit = next;
        }
        if state.draft.as_ref().is_some_and(|draft| draft.item == id) {
            state.draft = None;
        }
        // The developer may already be writing on another one.
        if (state.open || home) && state.draft.is_none() && state.asking.is_none() {
            state.take_focus = Some(TakeFocus::Card);
        }
        if let Some(text) = text {
            self.show_receipt(text, cx);
        }
        if let Some((project, text)) = told {
            self.note_resolved(&project, text);
        }
        if answered {
            self.note_need_answered(id, cx);
        }
        self.derive_home();
        self.scroll_to_lit();
        cx.notify();
    }

    fn send_need(&mut self, id: &str, choice: Choice, text: String, cx: &mut Context<Self>) {
        // One answer at a time: a second Enter on a written answer would send it twice.
        if self.needs_you.is_busy(id) {
            return;
        }
        let Some(item) = self.needs_you.item(id).cloned() else {
            return;
        };
        let Some(core) = self.core.clone() else {
            // The demonstration has no core: the answer only shows how it goes.
            self.settle_need(id, &choice, cx);
            return;
        };
        let runtime = core.runtime_handle().clone();
        let key = id.to_owned();
        let act = choice.act.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = runtime
                .spawn(async move { answer_need(core, item, act, text).await })
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            let _ = this.update(cx, |model, cx| {
                model.needs_you.busy.remove(&key);
                match result {
                    // Its text changed, and it still waits for the answer.
                    Ok(()) if choice.act == Act::Write(Writing::Decision) => {
                        let state = &mut model.needs_you;
                        state.generation += 1;
                        state.forget_kept(&key);
                        if state.draft.as_ref().is_some_and(|draft| draft.item == key) {
                            state.draft = None;
                            state.take_focus = Some(TakeFocus::Card);
                        }
                    }
                    Ok(()) => model.settle_need(&key, &choice, cx),
                    Err(reason) => model.needs_you.error = Some((key, reason.into())),
                }
                model.refresh_needs_you(cx);
                model.refresh_projects_sidebar(cx);
                if model.pulsations.read(cx).project_id.is_some() {
                    model.refresh_pulsations(cx);
                }
                cx.notify();
            });
        });
        self.needs_you.busy.insert(id.to_owned(), task);
        cx.notify();
    }

    /// Goes to where the thing lives. In another project it is a visit: `Esc` comes back to
    /// this very place (`N163`).
    pub(crate) fn go_to_need(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.needs_you.item(id).cloned() else {
            return;
        };
        self.close_needs_you(cx);
        self.leave_checkpoint_review(cx);
        self.start_visit(&item.project_id, &item.project_name, cx);
        let here = self.open_project_id(cx).as_deref() == Some(item.project_id.as_str());
        if let Need::Decision(decision) = &item.need {
            if here {
                self.open_companion_decision_detail((**decision).clone(), cx);
            } else {
                self.visit_decision(decision, cx);
            }
            return;
        }
        // The way there is part of the visit: it does not end it.
        self.visit_opening = Some(Instant::now());
        self.go_to_run_or_feature(&item, Some(window), cx);
        if here || self.workspace_backend.is_none() {
            self.visit_opening = None;
        }
    }

    pub(crate) fn go_to_run_or_feature(
        &mut self,
        item: &NeedsYouItem,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let feature = match &item.need {
            Need::Feature { feature_id, .. } | Need::CreationStopped { feature_id, .. } => {
                Some(feature_id.clone())
            }
            _ => item.creation_of.clone(),
        };
        if let Some(feature) = feature {
            if self.open_project_id(cx).as_deref() == Some(item.project_id.as_str()) {
                self.show_in_forge(&feature, cx);
            } else {
                self.open_sidebar_session(
                    &item.project_id,
                    SessionKind::Feature,
                    feature,
                    window,
                    cx,
                );
            }
            return;
        }
        if let Some(run) = &item.run {
            let kind = if run.pipeline_id.is_some() {
                SessionKind::Pipeline
            } else {
                SessionKind::Pulsation
            };
            self.open_sidebar_session(&item.project_id, kind, run.execution_id.clone(), window, cx);
        }
    }

    /// "Ask Companion" (`N134`): the floating chat opens because the developer asked, with what
    /// waits written in the message, ready for the question. Nothing is sent.
    pub(crate) fn ask_companion_about_need(&mut self, id: &str, cx: &mut Context<Self>) {
        // The review keeps the item it is about, also once it left the list.
        let Some(item) = self.needs_you.item(id).cloned().or_else(|| {
            self.checkpoint_review
                .as_ref()
                .filter(|review| review.item.id == id)
                .map(|review| review.item.clone())
        }) else {
            return;
        };
        self.close_needs_you(cx);
        if self.ask_companion_with(item.clone(), cx) {
            return;
        }
        if let Need::Decision(decision) = &item.need
            && self.companion_dock.project_id.as_deref() == Some(item.project_id.as_str())
            && decision.kind != PendingDecisionKind::BaseReview
        {
            self.ask_companion_about_decision(decision.id.clone(), cx);
            return;
        }
        let mut about = format!(
            "About {} · {}: {}",
            item.project_name,
            words::place(&item),
            words::title(&item)
        );
        if let Some(summary) = words::summary(&item) {
            about.push_str(&format!("\n{summary}"));
        }
        about.push_str("\n\n");
        self.companion_dock.pending_text = Some(about);
        self.new_companion_chat(cx);
    }

    /// Gives the keyboard to what asked for it, once it is on screen.
    fn settle_needs_you_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_lit(window);
        let on_home = self.active_view() == AppView::Home;
        let state = &mut self.needs_you;
        let Some(wanted) = state.take_focus.take() else {
            return;
        };
        if wanted == TakeFocus::Back {
            let owned = state.focus.contains_focused(window, cx);
            if let Some(back) = state.return_focus.take()
                && (owned || window.focused(cx).is_none())
            {
                back.focus(window);
            }
            return;
        }
        if !state.open && !on_home {
            return;
        }
        if state.open && state.return_focus.is_none() && !state.focus.contains_focused(window, cx) {
            state.return_focus = window
                .focused(cx)
                .or_else(|| Some(self.shell_focus.clone()));
        }
        let state = &self.needs_you;
        match wanted {
            TakeFocus::Safe => state.safe_focus.focus(window),
            TakeFocus::Draft => {
                if let Some(draft) = &state.draft {
                    draft.input.read(cx).focus_handle(cx).focus(window);
                }
            }
            _ => state.focus.focus(window),
        }
    }
}

/// Sends an answer to the command that guards it. An answer that came too late, or that the host
/// refuses, comes back as the reason.
pub(crate) async fn answer_need(
    core: Arc<AppCore>,
    item: NeedsYouItem,
    act: Act,
    text: String,
) -> Result<(), String> {
    if let (Need::ObservedDecision { proposal, .. }, Act::Proposal(answer)) = (&item.need, &act) {
        return core
            .persistence()
            .answer_architecture_proposal(&proposal.id, *answer)
            .await
            .map_err(|error| error.to_string());
    }
    tokio_blocking(core, move |core| answer_now(core, &item, act, text)).await
}

async fn tokio_blocking(
    core: Arc<AppCore>,
    work: impl FnOnce(&AppCore) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    let runtime = core.runtime_handle().clone();
    runtime
        .spawn_blocking(move || work(&core))
        .await
        .map_err(|error| error.to_string())?
}

/// The outcome of a checkpoint as an answer: a repeated command is the same success.
pub(crate) fn settled(outcome: CheckpointOutcome) -> Result<(), String> {
    match outcome {
        CheckpointOutcome::Applied | CheckpointOutcome::Duplicate { .. } => Ok(()),
        CheckpointOutcome::Refused { reason } => Err(reason),
    }
}

fn answer_now(core: &AppCore, item: &NeedsYouItem, act: Act, text: String) -> Result<(), String> {
    use ikore_core::orchestration::decisions::PendingDecision;
    use ikore_core::persistence_service::{
        ApplyHitlDecisionRequest, HitlDecision, ResolveStageFailureRequest, StageFailureDecision,
    };
    use ikore_core::stage_verifiers::{ResolveVerificationErrorRequest, VerificationErrorDecision};
    let persistence = core.persistence();
    let command = uuid::Uuid::new_v4().to_string();
    let failed =
        |error: ikore_core::persistence_service::PersistenceServiceError| error.to_string();
    // What the developer saw must still be what waits.
    let current = |decision: &PendingDecision| -> Result<(), String> {
        match persistence
            .read_pending_decision(&decision.project_id, &decision.id)
            .map_err(failed)?
        {
            Some(fresh)
                if fresh.state_version == decision.state_version
                    && fresh.input_revision == decision.input_revision =>
            {
                Ok(())
            }
            Some(_) => Err("This changed since you saw it. Look at it again.".into()),
            None => Err("This was already answered.".into()),
        }
    };
    let checkpoint = |decision: CheckpointDecision| {
        let id = item
            .checkpoint()
            .map(|checkpoint| checkpoint.id.as_str())
            .ok_or("This is not a checkpoint.")?;
        settled(
            persistence
                .resolve_pipeline_checkpoint(id, decision, &command)
                .map_err(failed)?,
        )
    };
    match (&item.need, act) {
        (
            Need::Question {
                checkpoint,
                position,
                ..
            },
            act @ (Act::Choose(_) | Act::Write(Writing::Answer)),
        ) => {
            let answer = match act {
                Act::Choose(index) => checkpoint
                    .question
                    .as_ref()
                    .and_then(|question| question.options.get(index))
                    .map(|option| option.label.clone())
                    .ok_or("This suggestion is gone.")?,
                _ => text,
            };
            settled(
                persistence
                    .answer_pipeline_question(&checkpoint.id, *position, Some(&answer), &command)
                    .map_err(failed)?,
            )
        }
        (Need::Review { .. }, Act::Approve) => checkpoint(CheckpointDecision::Approve),
        (Need::Review { .. }, Act::Write(Writing::Adjustment)) => {
            checkpoint(CheckpointDecision::RequestAdjustment { note: text })
        }
        (Need::LoopExhausted { .. }, Act::MoreRound) => {
            checkpoint(CheckpointDecision::RequestAdjustment {
                note: String::new(),
            })
        }
        (Need::LoopExhausted { .. }, Act::Write(Writing::Result)) => {
            checkpoint(CheckpointDecision::EditAndApprove { output: text })
        }
        (Need::LoopExhausted { .. } | Need::Review { .. }, Act::Stop) => {
            checkpoint(CheckpointDecision::Stop)
        }
        (Need::Quota(_), Act::TryNow) => {
            let run = item.run.as_ref().ok_or("This run is gone.")?;
            persistence
                .retry_quota_wait(&run.execution_id)
                .map_err(failed)
        }
        (Need::Quota(_), Act::Stop) => {
            let run = item.run.as_ref().ok_or("This run is gone.")?;
            if run.pipeline_id.is_some() {
                persistence
                    .stop_pipeline_execution(&run.execution_id)
                    .map(|_| ())
                    .map_err(failed)
            } else {
                persistence
                    .cancel_pulsation_jobs(
                        ikore_core::persistence_service::CancelPulsationJobsRequest {
                            pulsation_id: run.execution_id.clone(),
                        },
                    )
                    .map(|_| ())
                    .map_err(failed)
            }
        }
        (Need::Decision(decision), Act::Write(Writing::Adjustment)) => {
            current(decision)?;
            persistence
                .apply_hitl_decision(ApplyHitlDecisionRequest {
                    pulsation_id: decision.pulsation_id.clone().unwrap_or_default(),
                    checkpoint_id: decision.checkpoint_id.clone().unwrap_or_default(),
                    expected_state_version: decision.state_version,
                    feedback: Some(text),
                    decision: HitlDecision::RequestRevision,
                })
                .map(|_| ())
                .map_err(failed)
        }
        (Need::Decision(decision), act @ (Act::Stage(_) | Act::Stop)) => {
            current(decision)?;
            let choice = match act {
                Act::Stage(choice) => choice,
                _ => StageFailureDecision::Abort,
            };
            persistence
                .resolve_stage_failure(ResolveStageFailureRequest {
                    checkpoint_id: decision.checkpoint_id.clone().unwrap_or_default(),
                    expected_state_version: decision.state_version,
                    feedback: None,
                    decision: choice,
                })
                .map(|_| ())
                .map_err(failed)
        }
        (Need::Decision(decision), Act::Verifier { retry }) => {
            current(decision)?;
            persistence
                .resolve_verification_error_checkpoint(ResolveVerificationErrorRequest {
                    checkpoint_id: decision.checkpoint_id.clone().unwrap_or_default(),
                    expected_state_version: decision.state_version,
                    decision: if retry {
                        VerificationErrorDecision::RetryVerifier
                    } else {
                        VerificationErrorDecision::SkipVerifier
                    },
                })
                .map(|_| ())
                .map_err(failed)
        }
        (Need::ObservedDecision { proposal, .. }, Act::Write(Writing::Decision)) => persistence
            .adjust_architecture_proposal(&proposal.id, &proposal.decision.title, &text)
            .map_err(failed),
        (Need::Architecture { card, .. }, Act::Card(answer)) => {
            let answer = match answer {
                CardAnswer::RenewException { .. } => CardAnswer::RenewException {
                    until: (chrono::Local::now() + chrono::Duration::days(words::EXTENSION_DAYS))
                        .format("%Y-%m-%d")
                        .to_string(),
                },
                answer => answer,
            };
            persistence
                .answer_architecture_card(&card.id, answer)
                .map_err(failed)
        }
        (
            Need::Feature {
                ask,
                feature_id,
                subject,
                ..
            },
            Act::LeaveFeature,
        ) => persistence
            .dismiss_architecture_offer(&item.project_id, feature_id, *ask, subject)
            .map_err(failed),
        (Need::CreationStopped { creation_id, .. }, Act::MoreBudget) => persistence
            .extend_creation_budget(creation_id)
            .map_err(failed),
        _ => Err("This answer does not fit what waits.".into()),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
