//! "Load the rest" beside how much of the Sky is charted, and the three ways a project that
//! already has code may begin (`I96`, `N260`, `N262`, `N263`).
//!
//! The developer sees what would be read before anything is spent, then what two batches measured
//! before the rest, and may pause, go on or stop at any time. The core decides everything: this
//! says where it is, and never works out a limit by itself.

use std::time::{Duration, Instant};

use gpui::{AnyElement, Context, FontWeight, SharedString, Task, div, prelude::*, px};
use ikore_contracts::architecture::{ChargeCountsV1, ChargeEstimateV1, ExclusionReason};
use ikore_core::orchestration::brownfield::BrownfieldConsentState;
use ikore_core::persistence_service::{
    ChargeStartOutcome, ChargeState, ChartStart, OnboardingChoice, ProjectChargeView, SessionStatus,
};

use super::backend::{ChargeAct, ChargeReading};
use crate::app_model::{AppModel, AppView};
use crate::pulsations_v4::history::{duration, tokens};
use crate::theme;
use crate::widgets::{ButtonVariant, info_tip, small_btn, switch};
use crate::workspace::BrownfieldOnboardingState;

/// How often a charge that goes on is read again.
const FOLLOW: Duration = Duration::from_secs(3);

pub(crate) fn is_live(state: ChargeState) -> bool {
    !matches!(state, ChargeState::Done | ChargeState::Stopped)
}

/// What was asked and waits for an answer about the branch (`N264`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Crossing {
    pub(crate) branch: String,
    pub(crate) main: String,
    /// It came from the consent, and not from "Load the rest".
    pub(crate) from_consent: bool,
    /// The branch the app was on when it asked: a yes is only about it.
    pub(crate) here: Option<String>,
}

#[derive(Default)]
pub(crate) struct ChargeDesk {
    pub(crate) project: Option<String>,
    pub(crate) reading: Option<ChargeReading>,
    /// The developer asked for the count.
    pub(crate) open: bool,
    /// Who said no wants to see the three ways again.
    pub(crate) again: bool,
    pub(crate) crossing: Option<Crossing>,
    pub(crate) stopping: bool,
    pub(crate) left_out: bool,
    pub(crate) busy: bool,
    pub(crate) error: Option<String>,
    pub(crate) task: Option<Task<()>>,
    /// Something changed while it was being read.
    late: bool,
    act: Option<Task<()>>,
    pub(crate) read_at: Option<Instant>,
}

/// Where the load of a project is, for the panel.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Stage {
    /// Not read yet.
    Unknown,
    /// The developer did not say whether the project may be read.
    Consent,
    /// Nothing under way.
    Ready,
    /// The count was asked for and is not there: still being made, or the code has no index yet.
    Uncounted {
        reading: bool,
    },
    /// What it would read, before anything is spent.
    Count(Box<ChargeEstimateV1>),
    Branch(Crossing),
    /// Two batches measure what the rest would cost.
    Sample {
        done: u32,
        of: u32,
    },
    /// The measure is there and the rest waits for a yes.
    Confirm(Box<ChargeEstimateV1>),
    Layer(Layer),
    /// The quota of the account is used up to its cap; it goes on by itself.
    Quota {
        until: Option<String>,
        layer: Option<Layer>,
    },
    Paused {
        reason: String,
        layer: Option<Layer>,
    },
}

/// One of the four layers, each good by itself (`N261`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Layer {
    /// From 1 to 4.
    pub(crate) number: u8,
    /// How much of the Stars is there, while they are what goes on.
    pub(crate) part: Option<f32>,
    pub(crate) done: u32,
    pub(crate) of: u32,
}

impl Layer {
    pub(crate) const NAMES: [&'static str; 4] =
        ["The regions", "The Stars", "The summaries", "The portrait"];

    fn of(charge: &ProjectChargeView) -> Option<Self> {
        let number = match charge.state {
            ChargeState::Layer1 => 1,
            ChargeState::Layer2 => 2,
            ChargeState::Layer3 => 3,
            ChargeState::Layer4 | ChargeState::Review => 4,
            _ => return None,
        };
        let phase = format!("layer_{number}");
        let completed = |phase: &str| {
            charge
                .batches
                .iter()
                .filter(|batch| batch.state == "completed" && batch.phase == phase)
                .map(|batch| batch.symbols)
                .sum::<u32>()
        };
        let done = completed(&phase);
        // Only the Stars were counted before: the other layers say what they did.
        let of = if number == 2 {
            charge
                .estimate
                .estimate
                .as_ref()
                .map_or(0, |rest| rest.remaining_symbols)
                .max(done)
        } else {
            0
        };
        Some(Self {
            number,
            part: (of > 0).then(|| done as f32 / of as f32),
            done,
            of,
        })
    }
}

impl ChargeDesk {
    /// `waits` says whether an execution is held by the quota, and until when.
    pub(crate) fn stage(&self, waits: impl Fn(&str) -> Option<Option<String>>) -> Stage {
        if let Some(crossing) = &self.crossing {
            return Stage::Branch(crossing.clone());
        }
        let Some(reading) = &self.reading else {
            return Stage::Unknown;
        };
        let live = reading
            .charge
            .as_ref()
            .filter(|charge| is_live(charge.state));
        let Some(charge) = live else {
            if reading.consent != BrownfieldConsentState::Granted {
                return Stage::Consent;
            }
            return match (&reading.count, self.open) {
                (_, false) => Stage::Ready,
                (Some(count), true) => Stage::Count(Box::new(count.clone())),
                (None, true) => Stage::Uncounted {
                    reading: self.task.is_some(),
                },
            };
        };
        let layer = Layer::of(charge);
        if charge.paused {
            return Stage::Paused {
                reason: charge
                    .pause_reason
                    .clone()
                    .unwrap_or_else(|| "It is paused.".into()),
                layer,
            };
        }
        let held = charge
            .batches
            .iter()
            .filter(|batch| batch.state == "running")
            .find_map(|batch| waits(&batch.execution_id));
        if let Some(until) = held {
            return Stage::Quota { until, layer };
        }
        match charge.state {
            ChargeState::Sampling => {
                let counts = &charge.estimate.counts;
                Stage::Sample {
                    done: charge
                        .batches
                        .iter()
                        .filter(|batch| batch.phase == "sample" && batch.state == "completed")
                        .count() as u32,
                    of: ikore_contracts::architecture::SAMPLE_BATCHES.min(counts.batches.max(1)),
                }
            }
            ChargeState::AwaitingConfirmation => Stage::Confirm(Box::new(charge.estimate.clone())),
            _ => layer.map_or(Stage::Ready, Stage::Layer),
        }
    }

    fn charge(&self) -> Option<&ProjectChargeView> {
        self.reading.as_ref()?.charge.as_ref()
    }

    /// How many public symbols have no Star yet, as it was counted.
    pub(crate) fn left(&self) -> Option<u32> {
        Some(
            self.reading
                .as_ref()?
                .count
                .as_ref()?
                .counts
                .symbols_without_star,
        )
    }
}

/// `1 folder`, `38 folders`, with the thousands apart.
pub(crate) fn counted(count: usize, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        thousands(count),
        if count == 1 { one } else { many }
    )
}

pub(crate) fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

fn about(reason: ExclusionReason) -> &'static str {
    match reason {
        ExclusionReason::UnsupportedLanguage => "in a language the Sky does not read",
        ExclusionReason::TooLarge => "too large",
        ExclusionReason::Ignored => "ignored, or never read for safety",
        ExclusionReason::Binary => "not text",
    }
}

/// What the count says, in a sentence.
pub(crate) fn count_words(counts: &ChargeCountsV1) -> String {
    format!(
        "{} in {} {} no Star yet. Counting them cost nothing.",
        counted(
            counts.symbols_without_star as usize,
            "public symbol",
            "public symbols"
        ),
        counted(counts.regions as usize, "folder", "folders"),
        if counts.symbols_without_star == 1 {
            "has"
        } else {
            "have"
        }
    )
}

/// What the sample measured, and what the rest would take by that measure.
pub(crate) fn measure_words(estimate: &ChargeEstimateV1) -> (String, String) {
    let Some((sample, rest)) = estimate.sample.as_ref().zip(estimate.estimate.as_ref()) else {
        return ("The sample measured nothing.".into(), String::new());
    };
    let symbols = counted(sample.symbols as usize, "symbol", "symbols");
    let took = duration(i64::try_from(sample.duration_ms).unwrap_or(i64::MAX));
    let measured = match sample.tokens {
        Some(spent) => format!(
            "The sample charted {symbols} in {took}, with {}.",
            tokens(Some(spent))
        ),
        None => format!(
            "The sample charted {symbols} in {took}. The CLI did not say how many tokens it used."
        ),
    };
    if rest.remaining_symbols == 0 {
        return (measured, "Nothing else is left to chart.".into());
    }
    let time = duration(i64::try_from(rest.duration_ms).unwrap_or(i64::MAX));
    let mut cost = format!(
        "By that measure, the other {} take about {time}",
        counted(rest.remaining_symbols as usize, "symbol", "symbols")
    );
    match rest.tokens {
        Some(more) => cost.push_str(&format!(" and {}", tokens(Some(more)))),
        None => cost.push_str(", at a cost nobody can say"),
    }
    if let Some(percent) = rest.quota_percent {
        cost.push_str(&format!(", {percent}% of the quota"));
    }
    cost.push('.');
    (measured, cost)
}

// ------------------------------------------------------------------ what the developer does

impl AppModel {
    /// Reads how the project stands again, off the thread that draws.
    pub(crate) fn read_charge(&mut self, cx: &mut Context<Self>) {
        let project = self.open_project_id(cx);
        let desk = &mut self.observatory_v4.charge;
        if desk.project != project {
            *desk = ChargeDesk {
                project: project.clone(),
                ..ChargeDesk::default()
            };
        }
        let (Some(project), Some(backend)) = (project, self.observatory_backend()) else {
            return;
        };
        if self.observatory_v4.charge.task.is_some() {
            self.observatory_v4.charge.late = true;
            return;
        }
        let reading = backend.charge(project.clone());
        self.observatory_v4.charge.task = Some(cx.spawn(async move |this, cx| {
            let result = reading.await;
            this.update(cx, |model, cx| {
                let desk = &mut model.observatory_v4.charge;
                if desk.project.as_deref() != Some(project.as_str()) {
                    return;
                }
                desk.task = None;
                desk.read_at = Some(Instant::now());
                match result {
                    Ok(reading) => {
                        let ended = desk.charge().is_some_and(|charge| is_live(charge.state))
                            && !reading
                                .charge
                                .as_ref()
                                .is_some_and(|charge| is_live(charge.state));
                        desk.reading = Some(reading);
                        // What a charge wrote is in the Sky now.
                        if ended {
                            desk.stopping = false;
                            model.refresh_observatory(cx);
                        }
                    }
                    Err(error) => desk.error = Some(error),
                }
                if std::mem::take(&mut model.observatory_v4.charge.late) {
                    model.read_charge(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Follows a charge while it goes on and its screen is in front.
    pub(crate) fn follow_charge(&mut self, at: Instant, cx: &mut Context<Self>) {
        let desk = &self.observatory_v4.charge;
        let live = desk.charge().is_some_and(|charge| is_live(charge.state));
        let old = desk
            .read_at
            .is_none_or(|read| at.saturating_duration_since(read) >= FOLLOW);
        if live && old && !desk.busy {
            self.read_charge(cx);
        }
    }

    /// Until when an execution waits for the quota, if it does.
    pub(crate) fn quota_wait_of(&self, execution: &str) -> Option<Option<String>> {
        let session = self
            .projects_sidebar
            .projects
            .iter()
            .flat_map(|entry| &entry.sessions)
            .find(|session| session.id == execution)?;
        (session.status == SessionStatus::WaitingQuota).then(|| {
            let until = session.run.as_ref()?.waiting_until.as_deref()?;
            crate::time::clock_label(until)
        })
    }

    pub(crate) fn charge_stage(&self) -> Stage {
        self.observatory_v4
            .charge
            .stage(|execution| self.quota_wait_of(execution))
    }

    /// "Load the rest": the count comes first (`N262`).
    pub(crate) fn open_charge(&mut self, cx: &mut Context<Self>) {
        let desk = &mut self.observatory_v4.charge;
        desk.open = !desk.open;
        desk.error = None;
        let counted = desk
            .reading
            .as_ref()
            .is_some_and(|reading| reading.count.is_some());
        if desk.open && !counted {
            self.read_charge(cx);
        }
        cx.notify();
    }

    fn begin_charge_act(&mut self) -> bool {
        let desk = &mut self.observatory_v4.charge;
        if desk.busy {
            return false;
        }
        desk.busy = true;
        desk.error = None;
        true
    }

    /// What starting said. Nothing was started when the branch has to be confirmed first.
    fn charge_answered(
        &mut self,
        outcome: Result<Option<ChargeStartOutcome>, String>,
        from_consent: bool,
        cx: &mut Context<Self>,
    ) {
        let here = self.active_branch_name(cx);
        let desk = &mut self.observatory_v4.charge;
        desk.busy = false;
        match outcome {
            Ok(Some(ChargeStartOutcome::NeedsBranchConfirmation { branch, main })) => {
                desk.crossing = Some(Crossing {
                    branch,
                    main,
                    from_consent,
                    here,
                });
            }
            Ok(Some(ChargeStartOutcome::Refused { reason })) => {
                desk.crossing = None;
                desk.error = Some(reason);
            }
            Ok(Some(ChargeStartOutcome::NothingToChart { .. })) => {
                desk.crossing = None;
                desk.open = false;
                desk.error =
                    Some("Every public symbol the Sky can read already has a Star.".into());
            }
            Ok(Some(ChargeStartOutcome::Started { .. }) | None) => {
                desk.crossing = None;
                desk.open = false;
            }
            Err(error) => desk.error = Some(error),
        }
        self.read_charge(cx);
        cx.notify();
    }

    /// Runs the sample, on this branch once the developer accepted it (`N264`).
    pub(crate) fn start_charge(&mut self, accept_branch: bool, cx: &mut Context<Self>) {
        // The checkout may have gone to another branch since the question: it is asked again.
        let here = self.active_branch_name(cx);
        let crossing = self.observatory_v4.charge.crossing.as_ref();
        let accept_branch = accept_branch && crossing.is_some_and(|asked| asked.here == here);
        let from_consent = self
            .observatory_v4
            .charge
            .crossing
            .as_ref()
            .is_some_and(|crossing| crossing.from_consent);
        if from_consent {
            self.choose_onboarding(OnboardingChoice::WholeProjectNow, accept_branch, cx);
            return;
        }
        let (Some(project), Some(backend)) = (self.open_project_id(cx), self.observatory_backend())
        else {
            return;
        };
        if !self.begin_charge_act() {
            return;
        }
        let started = backend.start_charge(project, accept_branch);
        self.observatory_v4.charge.act = Some(cx.spawn(async move |this, cx| {
            let result = started.await.map(Some);
            this.update(cx, |model, cx| model.charge_answered(result, false, cx))
                .ok();
        }));
        cx.notify();
    }

    /// The three ways to begin with a project that already has code (`N260`).
    pub(crate) fn choose_onboarding(
        &mut self,
        choice: OnboardingChoice,
        accept_branch: bool,
        cx: &mut Context<Self>,
    ) {
        // The first two are the consent the Workspace has always asked for, with its inventory.
        self.observatory_v4.charge.again = false;
        // A project that began without code never had that question there.
        let asked = self.workspace_backend.is_some()
            && self.workspace.read(cx).brownfield.state != BrownfieldOnboardingState::NotApplicable;
        if choice != OnboardingChoice::WholeProjectNow && asked {
            self.observatory_v4.charge.crossing = None;
            self.set_brownfield_mapping_enabled(choice == OnboardingChoice::Gradual, cx);
            cx.notify();
            return;
        }
        let (Some(project), Some(backend)) = (self.open_project_id(cx), self.observatory_backend())
        else {
            return;
        };
        if !self.begin_charge_act() {
            return;
        }
        let chosen = backend.choose(project.clone(), choice, accept_branch);
        self.observatory_v4.charge.act = Some(cx.spawn(async move |this, cx| {
            let result = chosen.await;
            this.update(cx, |model, cx| {
                // The answer is about the project it was asked for, and no other.
                if model.open_project_id(cx).as_ref() != Some(&project) {
                    return;
                }
                let warned = matches!(
                    result,
                    Ok(Some(ChargeStartOutcome::NeedsBranchConfirmation { .. }))
                );
                let whole = choice == OnboardingChoice::WholeProjectNow;
                if result.is_ok() && !warned && whole {
                    model.workspace.update(cx, |workspace, _| {
                        workspace.brownfield.state = BrownfieldOnboardingState::Enabled;
                        workspace.brownfield.error = None;
                    });
                }
                let on_screen = model.active_view() == AppView::Vault;
                model.charge_answered(result, true, cx);
                // The load is followed where the Sky is.
                if !on_screen && whole {
                    model.select_view(AppView::Vault, cx);
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// The developer said that the project is not to be read, and did not ask to choose again.
    pub(crate) fn is_not_mapped(&self) -> bool {
        let desk = &self.observatory_v4.charge;
        let declined = desk
            .reading
            .as_ref()
            .is_some_and(|reading| reading.consent == BrownfieldConsentState::Declined);
        declined && !desk.again
    }

    pub(crate) fn act_on_charge(&mut self, act: ChargeAct, cx: &mut Context<Self>) {
        let Some(charge) = self.observatory_v4.charge.charge().map(|c| c.id.clone()) else {
            return;
        };
        let Some(backend) = self.observatory_backend() else {
            return;
        };
        if !self.begin_charge_act() {
            return;
        }
        self.observatory_v4.charge.stopping = false;
        let done = backend.act_on_charge(charge, act);
        self.observatory_v4.charge.act = Some(cx.spawn(async move |this, cx| {
            let result = done.await;
            this.update(cx, |model, cx| {
                let desk = &mut model.observatory_v4.charge;
                desk.busy = false;
                if let Err(error) = result {
                    desk.error = Some(error);
                }
                model.read_charge(cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// One batch of the Sky chart, on request (`N225`).
    pub(crate) fn chart_a_little(&mut self, cx: &mut Context<Self>) {
        let (Some(project), Some(backend)) = (self.open_project_id(cx), self.observatory_backend())
        else {
            return;
        };
        if std::mem::replace(&mut self.observatory_v4.asking, true) {
            return;
        }
        let asked = backend.chart(project.clone());
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            this.update(cx, |model, cx| {
                if model.observatory_v4.project_id.as_ref() != Some(&project) {
                    return;
                }
                model.observatory_v4.asking = false;
                model.observatory_v4.said = Some((
                    "chart",
                    match result {
                        Ok(ChartStart::Started { symbols, .. }) => format!(
                            "The Sky Charter started on {}.",
                            counted(symbols as usize, "symbol", "symbols")
                        ),
                        Ok(ChartStart::Skipped { reason }) => reason,
                        Err(error) => error,
                    },
                ));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

// ------------------------------------------------------------------ how it looks

fn say(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(13.0))
        .line_height(gpui::relative(1.45))
        .child(text.into())
}

fn quiet(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(12.0))
        .line_height(gpui::relative(1.45))
        .text_color(theme::text_muted())
        .child(text.into())
}

fn fact(name: &'static str, value: String, more: Option<AnyElement>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(px(12.5))
        .child(
            div()
                .w(px(92.0))
                .flex_shrink_0()
                .text_color(theme::text_muted())
                .child(name),
        )
        .child(div().min_w_0().child(value))
        .children(more)
        .into_any_element()
}

fn bar(part: f32) -> AnyElement {
    let track = if crate::appearance::profiles::active().is_v4() {
        theme::border()
    } else {
        theme::rail_marker_bg()
    };
    div()
        .debug_selector(|| "charge-bar".into())
        .h(px(4.0))
        .flex_shrink_0()
        .rounded_full()
        .bg(track)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(gpui::relative(part.clamp(0.0, 1.0)))
                .rounded_full()
                .bg(theme::running()),
        )
        .into_any_element()
}

fn row() -> gpui::Div {
    div().flex().flex_wrap().items_center().gap(px(6.0))
}

/// The four layers as a line of steps: what is done, what goes on and what comes.
fn layers(layer: Option<Layer>, committed: &[u8]) -> AnyElement {
    let at = layer.map_or(0, |layer| layer.number);
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .children(Layer::NAMES.iter().enumerate().map(|(index, name)| {
            let number = index as u8 + 1;
            let done = number < at || committed.contains(&number);
            let now = number == at && !done;
            let ink = if done {
                theme::success()
            } else if now {
                theme::running()
            } else {
                theme::border_strong()
            };
            let more = layer.filter(|_| now).and_then(|layer| match layer.of {
                0 if layer.done == 0 => None,
                0 => Some(thousands(layer.done as usize)),
                of => Some(format!(
                    "{} of {}",
                    thousands(layer.done as usize),
                    thousands(of as usize)
                )),
            });
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(12.5))
                .text_color(if now {
                    theme::text()
                } else if done {
                    theme::text_muted()
                } else {
                    theme::text_subtle()
                })
                .child(
                    div()
                        .size(px(7.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .border_1()
                        .border_color(ink)
                        .when(done || now, |dot| dot.bg(ink)),
                )
                .child(*name)
                .children(more.map(|more| {
                    div()
                        .font_family(theme::code_font())
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(more)
                }))
        }))
        .into_any_element()
}

pub(crate) fn onboarding_row_opacity(busy: bool) -> f32 {
    if busy && crate::appearance::profiles::active().is_v4() {
        0.5
    } else {
        1.0
    }
}

/// The three ways to begin, one under the other, each with what it means (`N260`).
pub(crate) fn onboarding(
    model: &AppModel,
    place: &'static str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let desk = &model.observatory_v4.charge;
    let busy = desk.busy || model.workspace.read(cx).brownfield.busy;
    let ways = [
        (
            "none",
            "Do not map",
            "Nothing is read. You can choose again at any time.",
            OnboardingChoice::DoNotMap,
            false,
        ),
        (
            "gradual",
            "Gradually, per pulsation",
            "After each run, the part it touched gets its Stars. It costs a little at a time.",
            OnboardingChoice::Gradual,
            true,
        ),
        (
            "whole",
            "Load the entire project now",
            "Two batches measure the cost first, and the rest waits for your yes.",
            OnboardingChoice::WholeProjectNow,
            false,
        ),
    ];
    div()
        .debug_selector(move || format!("onboarding:{place}"))
        .flex()
        .flex_col()
        .children(
            ways.into_iter()
                .map(|(id, title, text, choice, suggested)| {
                    use crate::appearance::geometry::Surface;
                    let selector = format!("onboarding:{place}:{id}");
                    let v4 = crate::appearance::profiles::active().is_v4();
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .tab_index(0)
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(theme::RADIUS_MD))
                        .row_corners()
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .focus_visible(move |style| {
                            if v4 {
                                style.border_color(theme::accent())
                            } else {
                                style
                                    .border_2()
                                    .border_color(theme::accent())
                                    .px(px(9.0))
                                    .py(px(7.0))
                            }
                        })
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .opacity(onboarding_row_opacity(busy))
                        .when(!busy, |way| {
                            way.cursor_pointer()
                                .hover(|style| style.bg(theme::surface_hover()))
                                .on_click(cx.listener(move |model, _, _, cx| {
                                    model.choose_onboarding(choice, false, cx);
                                }))
                        })
                        .child(
                            div()
                                .mt(px(4.0))
                                .size(px(9.0))
                                .flex_shrink_0()
                                .rounded_full()
                                .border_1()
                                .border_color(if busy && !v4 {
                                    theme::text_subtle()
                                } else if suggested {
                                    theme::accent()
                                } else {
                                    theme::border_strong()
                                })
                                .when(suggested, |dot| {
                                    dot.bg(if busy && !v4 {
                                        theme::text_subtle()
                                    } else {
                                        theme::accent()
                                    })
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .when(busy && !v4, |line| {
                                            line.text_color(theme::text_subtle())
                                        })
                                        .child(title)
                                        .when(suggested, |line| {
                                            line.child(
                                                div()
                                                    .text_size(px(11.0))
                                                    .text_color(theme::text_subtle())
                                                    .child("suggested"),
                                            )
                                        }),
                                )
                                .child(quiet(text)),
                        )
                }),
        )
        .into_any_element()
}

/// Back to the three ways, for who said no before.
pub(crate) fn choose_again(place: &str, cx: &mut Context<AppModel>) -> AnyElement {
    small_btn(
        format!("onboarding-again:{place}"),
        "Choose again",
        ButtonVariant::Secondary,
        true,
        cx,
        |model, _, cx| {
            model.observatory_v4.charge.again = true;
            cx.notify();
        },
    )
    .into_any_element()
}

/// The warning before writing on a branch that is not the main one (`N264`).
pub(crate) fn crossing(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let desk = &model.observatory_v4.charge;
    let crossing = desk.crossing.as_ref()?;
    let (branch, main) = (&crossing.branch, &crossing.main);
    Some(
        div()
            .debug_selector(|| "charge-branch".into())
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(say(format!(
                "You are on {branch}. What is charted here stays on it until you merge it into \
                 {main}."
            )))
            .child(
                row()
                    .child(small_btn(
                        "charge-branch-here",
                        "Load it here",
                        ButtonVariant::Primary,
                        !desk.busy,
                        cx,
                        |model, _, cx| model.start_charge(true, cx),
                    ))
                    .child(small_btn(
                        "charge-branch-cancel",
                        "Not now",
                        ButtonVariant::Ghost,
                        !desk.busy,
                        cx,
                        |model, _, cx| {
                            model.observatory_v4.charge.crossing = None;
                            cx.notify();
                        },
                    ))
                    .child(info_tip(
                        "charge-branch",
                        format!("To load it on {main}, switch to it first and ask again."),
                    )),
            )
            .into_any_element(),
    )
}

/// The files that are left out, by reason.
fn left_out(counts: &ChargeCountsV1, open: bool, cx: &mut Context<AppModel>) -> Vec<AnyElement> {
    let files: u32 = counts.excluded.iter().map(|out| out.files).sum();
    if files == 0 {
        return Vec::new();
    }
    use crate::appearance::geometry::Surface;
    let v4 = crate::appearance::profiles::active().is_v4();
    let more = div()
        .id("charge-left-out")
        .debug_selector(|| "charge-left-out".into())
        .tab_index(0)
        .cursor_pointer()
        .text_color(theme::accent())
        .when(v4, |style| {
            style.focus_visible(|style| style.bg(theme::accent_soft()))
        })
        .when(!v4, |style| {
            style
                .mx(px(-4.0))
                .my(px(-2.0))
                .px(px(3.0))
                .py(px(1.0))
                .rounded_sm()
                .control_corners()
                .border_1()
                .border_color(gpui::transparent_black())
                .focus_visible(|style| {
                    style
                        .bg(theme::accent_soft())
                        .border_2()
                        .border_color(theme::accent())
                        .px(px(2.0))
                        .py(px(0.0))
                })
        })
        .on_click(cx.listener(|model, _, _, cx| {
            let desk = &mut model.observatory_v4.charge;
            desk.left_out = !desk.left_out;
            cx.notify();
        }))
        .child(if open { "hide" } else { "which" })
        .into_any_element();
    let mut lines = vec![fact(
        "Left out",
        counted(files as usize, "file", "files"),
        Some(more),
    )];
    if open {
        lines.extend(counts.excluded.iter().map(|out| {
            quiet(format!(
                "{} {}: {}{}",
                thousands(out.files as usize),
                about(out.reason),
                out.examples.join(", "),
                if out.files as usize > out.examples.len() {
                    "…"
                } else {
                    ""
                }
            ))
            .pl(px(102.0))
            .into_any_element()
        }));
    }
    lines
}

/// A ceiling the developer may give this charge, and whether it may pass the cap of the quota.
fn limits(
    charge: &ProjectChargeView,
    estimate: &ChargeEstimateV1,
    busy: bool,
    cx: &mut Context<AppModel>,
) -> Vec<AnyElement> {
    let own = charge.token_ceiling;
    let may = charge.may_exceed_quota;
    let mut lines = Vec::new();
    let spent = estimate.sample.as_ref().and_then(|sample| sample.tokens);
    let rest = estimate.estimate.as_ref().and_then(|rest| rest.tokens);
    if let Some(whole) = spent.zip(rest).map(|(spent, rest)| spent + rest) {
        let short = |count: u64| tokens(Some(count)).replace(" tokens", "");
        let choices = [
            ("none", "None".to_owned(), None),
            ("once", short(whole), Some(whole)),
            ("twice", short(whole * 2), Some(whole * 2)),
        ];
        lines.push(
            row()
                .child(
                    div()
                        .w(px(92.0))
                        .text_size(px(12.5))
                        .text_color(theme::text_muted())
                        .child("Token limit"),
                )
                .children(choices.map(|(id, label, ceiling)| {
                    let id = format!("charge-ceiling:{id}");
                    crate::widgets::segment(
                        div()
                            .id(SharedString::from(id.clone()))
                            .debug_selector(move || id.clone())
                            .tab_index(0),
                        own == ceiling,
                    )
                    .text_size(px(12.0))
                    .when(!busy, |choice| {
                        choice.on_click(cx.listener(move |model, _, _, cx| {
                            model.act_on_charge(
                                ChargeAct::Limits {
                                    may_exceed_quota: may,
                                    token_ceiling: ceiling,
                                },
                                cx,
                            );
                        }))
                    })
                    .child(label)
                }))
                .into_any_element(),
        );
    }
    use crate::appearance::geometry::Surface;
    let v4 = crate::appearance::profiles::active().is_v4();
    lines.push(
        div()
            .id("charge-quota")
            .debug_selector(|| "charge-quota".into())
            .tab_index(0)
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded(px(6.0))
            .row_corners()
            .cursor_pointer()
            .when(v4, |style| {
                style.focus_visible(|style| style.bg(theme::accent_soft()))
            })
            .when(!v4, |style| {
                style
                    .mx(px(-5.0))
                    .px(px(4.0))
                    .py(px(2.0))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .focus_visible(|style| {
                        style
                            .bg(theme::accent_soft())
                            .border_2()
                            .border_color(theme::accent())
                            .px(px(3.0))
                            .py(px(1.0))
                    })
            })
            .text_size(px(12.5))
            .when(!busy, |line| {
                line.on_click(cx.listener(move |model, _, _, cx| {
                    model.act_on_charge(
                        ChargeAct::Limits {
                            may_exceed_quota: !may,
                            token_ceiling: own,
                        },
                        cx,
                    );
                }))
            })
            .child(
                div()
                    .flex_1()
                    .text_color(theme::text_muted())
                    .child("May pass the cap of the quota"),
            )
            .child(switch(may, !busy))
            .into_any_element(),
    );
    lines
}

/// What the load has to say under how much is charted, if anything.
pub(crate) fn card(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let stage = model.charge_stage();
    let desk = &model.observatory_v4.charge;
    let ready = !desk.busy;
    let mut lines: Vec<AnyElement> = Vec::new();
    let mut title: Option<&'static str> = None;
    let mut buttons: Vec<AnyElement> = Vec::new();
    let mut may_stop = false;
    let committed: Vec<u8> = desk
        .charge()
        .into_iter()
        .flat_map(|charge| &charge.commits)
        .filter(|commit| commit.commit_sha.is_some())
        .map(|commit| commit.layer)
        .collect();
    match &stage {
        Stage::Unknown | Stage::Ready => {}
        Stage::Consent if model.is_not_mapped() => {
            title = Some("This project is not mapped");
            lines.push(quiet("Nothing of its code is read.").into_any_element());
            buttons.push(choose_again("sky", cx));
        }
        Stage::Consent => {
            title = Some("This project may be read");
            lines.push(
                quiet("The Sky is made from the code. Choose how it begins.").into_any_element(),
            );
            lines.push(onboarding(model, "sky", cx));
        }
        Stage::Branch(_) => lines.extend(crossing(model, cx)),
        Stage::Uncounted { reading: true } => {
            title = Some("Counting");
            lines.push(quiet("The code is being counted. It costs nothing.").into_any_element());
        }
        Stage::Uncounted { reading: false } => {
            title = Some("Not counted yet");
            lines.push(
                quiet("The code of this branch has no index yet. Try again in a moment.")
                    .into_any_element(),
            );
            buttons.push(
                small_btn(
                    "charge-count-again",
                    "Try again",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    |model, _, cx| model.read_charge(cx),
                )
                .into_any_element(),
            );
            buttons.push(
                small_btn(
                    "charge-close",
                    "Not now",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| model.open_charge(cx),
                )
                .into_any_element(),
            );
        }
        Stage::Count(estimate) => {
            let counts = &estimate.counts;
            title = Some("What would be loaded");
            lines.push(say(count_words(counts)).into_any_element());
            lines.push(fact(
                "Files",
                format!(
                    "{}{}",
                    thousands(counts.eligible_files as usize),
                    if counts.passes > 1 {
                        format!(", in {} passes", counts.passes)
                    } else {
                        String::new()
                    }
                ),
                None,
            ));
            lines.push(fact(
                "Batches",
                format!(
                    "{} of {}",
                    thousands(counts.batches as usize),
                    counted(counts.symbols_per_batch as usize, "symbol", "symbols")
                ),
                None,
            ));
            lines.extend(left_out(counts, desk.left_out, cx));
            if counts.symbols_without_star == 0 {
                lines.push(quiet("There is nothing left to load.").into_any_element());
            } else {
                lines.push(
                    quiet(
                        "First, two batches run as a sample to measure the time and the tokens. \
                         The rest waits for your yes.",
                    )
                    .into_any_element(),
                );
                buttons.push(
                    small_btn(
                        "charge-sample",
                        "Run the sample",
                        ButtonVariant::Primary,
                        ready,
                        cx,
                        |model, _, cx| model.start_charge(false, cx),
                    )
                    .into_any_element(),
                );
            }
            buttons.push(
                small_btn(
                    "charge-close",
                    "Not now",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| model.open_charge(cx),
                )
                .into_any_element(),
            );
        }
        Stage::Sample { done, of } => {
            title = Some("Measuring the cost");
            lines.push(
                say(format!(
                    "{done} of {} done. Then you see what the rest would take.",
                    counted(*of as usize, "batch", "batches")
                ))
                .into_any_element(),
            );
            lines.push(bar((*done as f32 + 0.35) / (*of).max(1) as f32));
            may_stop = true;
        }
        Stage::Confirm(estimate) => {
            title = Some("Load the rest?");
            let (measured, cost) = measure_words(estimate);
            lines.push(say(measured).into_any_element());
            lines.push(say(cost).font_weight(FontWeight::MEDIUM).into_any_element());
            if let Some(charge) = desk.charge() {
                lines.extend(limits(charge, estimate, !ready, cx));
            }
            buttons.push(
                small_btn(
                    "charge-confirm",
                    "Load the rest",
                    ButtonVariant::Primary,
                    ready,
                    cx,
                    |model, _, cx| model.act_on_charge(ChargeAct::Confirm, cx),
                )
                .into_any_element(),
            );
            buttons.push(
                small_btn(
                    "charge-end",
                    "Stop here",
                    ButtonVariant::Ghost,
                    ready,
                    cx,
                    |model, _, cx| model.act_on_charge(ChargeAct::Stop, cx),
                )
                .into_any_element(),
            );
            buttons.push(info_tip(
                "charge-confirm",
                "What the sample charted stays either way. The rest runs in the background, gives \
                 way to your runs, and commits each layer on this branch when it is done.",
            ));
        }
        Stage::Layer(layer) => {
            title = Some("Loading the project");
            lines.push(layers(Some(*layer), &committed));
            lines.extend(layer.part.map(bar));
            may_stop = true;
        }
        Stage::Quota { until, layer } => {
            title = Some("Waiting for the quota");
            lines.push(
                say(match until {
                    Some(time) => format!("The quota is back at {time}. It goes on by itself."),
                    None => "The quota is used up to its cap. It goes on by itself.".into(),
                })
                .into_any_element(),
            );
            if layer.is_some() {
                lines.push(layers(*layer, &committed));
            }
            may_stop = true;
        }
        Stage::Paused { reason, layer } => {
            title = Some("Paused");
            lines.push(say(reason.replace('`', "")).into_any_element());
            if layer.is_some() {
                lines.push(layers(*layer, &committed));
            }
            buttons.push(
                small_btn(
                    "charge-resume",
                    "Resume",
                    ButtonVariant::Primary,
                    ready,
                    cx,
                    |model, _, cx| model.act_on_charge(ChargeAct::Resume, cx),
                )
                .into_any_element(),
            );
            may_stop = true;
        }
    }
    if may_stop {
        if desk.stopping {
            lines.push(
                quiet("What was charted stays. The layer that is not finished gets no commit.")
                    .into_any_element(),
            );
            buttons = vec![
                small_btn(
                    "charge-stop-yes",
                    "Stop it",
                    ButtonVariant::Danger,
                    ready,
                    cx,
                    |model, _, cx| model.act_on_charge(ChargeAct::Stop, cx),
                )
                .into_any_element(),
                small_btn(
                    "charge-stop-no",
                    "Keep going",
                    ButtonVariant::Ghost,
                    true,
                    cx,
                    |model, _, cx| {
                        model.observatory_v4.charge.stopping = false;
                        cx.notify();
                    },
                )
                .into_any_element(),
            ];
        } else {
            if !matches!(stage, Stage::Paused { .. }) {
                buttons.push(
                    small_btn(
                        "charge-pause",
                        "Pause",
                        ButtonVariant::Secondary,
                        ready,
                        cx,
                        |model, _, cx| model.act_on_charge(ChargeAct::Pause, cx),
                    )
                    .into_any_element(),
                );
            }
            buttons.push(
                small_btn(
                    "charge-stop",
                    "Stop",
                    ButtonVariant::Ghost,
                    ready,
                    cx,
                    |model, _, cx| {
                        model.observatory_v4.charge.stopping = true;
                        cx.notify();
                    },
                )
                .into_any_element(),
            );
        }
    }
    if let Some(error) = &desk.error {
        lines.push(
            quiet(error.clone())
                .debug_selector(|| "charge-error".into())
                .text_color(theme::words(theme::warning()))
                .into_any_element(),
        );
    }
    if lines.is_empty() {
        return None;
    }
    Some(
        super::panel::next_card()
            .debug_selector(|| "charge-card".into())
            .children(title.map(|title| {
                div()
                    .text_size(px(12.5))
                    .font_weight(theme::strong())
                    .child(title)
            }))
            .children(lines)
            .when(!buttons.is_empty(), |card| {
                card.child(row().mt(px(2.0)).children(buttons))
            })
            .into_any_element(),
    )
}

#[cfg(test)]
#[path = "charge_tests.rs"]
mod tests;
