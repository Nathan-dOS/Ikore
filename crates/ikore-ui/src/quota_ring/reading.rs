//! What a ring and its card say of one CLI. The account's own report decides the drawing: a plan
//! without a 5-hour window simply has no 5-hour ring.

use chrono::{DateTime, Local, Utc};
use ikore_core::quota::{
    BackendQuota, Projection, QuotaSnapshot, QuotaState, QuotaWindow, STALE_AFTER,
    UnavailableReason,
};
use ikore_core::terminals::CliBackend;

use super::face::LOW_PERCENT;

/// Longer than this goes to the outer ring.
const DAY: u32 = 1_440;

/// One bar: a window of the account, or the limit of one model.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bar {
    pub(crate) name: String,
    /// `None` once the window turned and nothing new was read.
    pub(crate) left: Option<f64>,
    pub(crate) minutes: Option<u32>,
    pub(crate) resets_at: Option<DateTime<Utc>>,
    /// How much would be left now if the plan were spent evenly until the reset, 0 to 1.
    pub(crate) pace: Option<f32>,
    /// When it runs out at the present pace, if that is before the reset.
    pub(crate) runs_out: Option<DateTime<Utc>>,
}

impl Bar {
    fn new(
        name: String,
        window: &QuotaWindow,
        projection: Option<Projection>,
        now: DateTime<Utc>,
    ) -> Self {
        let current = window.is_current(now);
        Self {
            name,
            left: current.then(|| window.left_percent()),
            minutes: window.window_minutes,
            resets_at: window.resets_at,
            pace: window
                .elapsed_fraction(now)
                .filter(|_| current)
                .map(|gone| 1.0 - gone as f32),
            runs_out: projection
                .filter(|projection| current && projection.before_reset)
                .map(|projection| projection.exhausts_at),
        }
    }

    pub(crate) fn is_low(&self) -> bool {
        self.left.is_some_and(|left| left < LOW_PERCENT)
    }

    pub(crate) fn is_over(&self) -> bool {
        self.left.is_some_and(|left| left <= 0.0)
    }

    /// `72% left`, or what became of the window.
    pub(crate) fn words(&self) -> String {
        match self.left {
            Some(left) => format!("{} left", ikore_core::quota::left_text(left)),
            None => "reset, waiting for the next reading".into(),
        }
    }
}

/// Whose quota the open project spends with a CLI. Only the main account is read, and its number is
/// never shown in the place of another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Account {
    Main,
    /// An extra account, by its name.
    Extra(String),
    /// It could not be read which one it is.
    Unknown,
}

/// What the centre of the ring says. It is empty while there is nothing to warn about.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Centre {
    Empty,
    /// How much is left, as a number.
    Count(String),
    /// It is over; the card says when it comes back.
    Clock,
    /// Something the ring does not show is low: a model, or the other group of the CLI.
    Dot,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Reading {
    pub(crate) backend: CliBackend,
    pub(crate) plan: Option<String>,
    /// The extra account the open project uses, which has no reading of its own.
    pub(crate) account: Option<String>,
    /// Name of the group the ring shows, when the CLI has more than one.
    pub(crate) group: Option<String>,
    pub(crate) bars: Vec<Bar>,
    pub(crate) others: Vec<(String, Vec<Bar>)>,
    pub(crate) models: Vec<Bar>,
    /// Why there is no number.
    pub(crate) silence: Option<String>,
    /// The CLI is here and nobody is signed in to it.
    pub(crate) signed_out: bool,
    pub(crate) source: Option<&'static str>,
    pub(crate) observed_at: Option<DateTime<Utc>>,
    pub(crate) stale: bool,
    /// The one-time notice about the CLI's sign-in waits for an answer.
    pub(crate) notice: bool,
}

type Named<'a> = (Option<&'a str>, Vec<(usize, &'a QuotaWindow)>);

/// The windows of the ring's group, and the other groups. A CLI may report only the others.
fn groups(snapshot: &QuotaSnapshot) -> (Option<Named<'_>>, Vec<Named<'_>>) {
    let mut groups: Vec<Named<'_>> = Vec::new();
    for (index, window) in snapshot.windows.iter().enumerate() {
        let scope = window.scope.as_deref();
        match groups.iter_mut().find(|(name, _)| *name == scope) {
            Some((_, windows)) => windows.push((index, window)),
            None => groups.push((scope, vec![(index, window)])),
        }
    }
    // Antigravity has two quotas; its ring is the one of its own models (`F28-C4-4F-9`). For the
    // others, what has no name of its own is the account.
    let main = groups.iter().position(|(name, _)| match name {
        None => true,
        Some(name) => {
            snapshot.backend == CliBackend::Antigravity
                && name.to_ascii_lowercase().starts_with("gemini")
        }
    });
    // Codex names its limits when it has more than one; the first is then the one to show.
    let main =
        main.or((snapshot.backend != CliBackend::Antigravity && !groups.is_empty()).then_some(0));
    (main.map(|main| groups.remove(main)), groups)
}

/// The longest window first, as in the rings.
fn longest_first(bars: &mut [Bar]) {
    bars.sort_by_key(|bar| std::cmp::Reverse(bar.minutes.unwrap_or(u32::MAX)));
}

impl Reading {
    pub(crate) fn new(quota: &BackendQuota, account: &Account, now: DateTime<Utc>) -> Self {
        let mut reading = Self {
            backend: quota.backend,
            plan: None,
            account: None,
            group: None,
            bars: Vec::new(),
            others: Vec::new(),
            models: Vec::new(),
            silence: None,
            signed_out: false,
            source: None,
            observed_at: None,
            stale: false,
            notice: quota.disclosure.is_some(),
        };
        match account {
            Account::Main => {}
            Account::Extra(account) => {
                reading.silence = Some(format!(
                    "This project uses the account “{account}”. Ikore reads usage for the main {} \
                     account only, so there is no number to show here.",
                    quota.backend.label()
                ));
                reading.account = Some(account.clone());
                return reading;
            }
            Account::Unknown => {
                reading.silence = Some(
                    "Ikore could not read which account this project uses, so no number is shown. \
                     Settings › Runtime & accounts has the accounts."
                        .into(),
                );
                return reading;
            }
        }
        if quota.state == QuotaState::Unavailable(UnavailableReason::NotSignedIn) {
            let (name, how) = match quota.backend {
                CliBackend::Claude => ("Claude Code", "Run `claude auth login` in a terminal"),
                CliBackend::Codex => ("Codex", "Run `codex login` in a terminal"),
                other => (other.label(), "Sign in through its CLI"),
            };
            reading.silence = Some(format!(
                "{name} is signed out, so there is no usage to read. {how}, then read again here."
            ));
            reading.signed_out = true;
            return reading;
        }
        let snapshot = match &quota.snapshot {
            Some(snapshot) if !snapshot.windows.is_empty() => snapshot,
            _ => {
                reading.silence = Some(match quota.state {
                    QuotaState::Unavailable(UnavailableReason::NoChannel) => {
                        "No usage reported yet. The first reading comes with the next run or \
                         refresh."
                            .into()
                    }
                    QuotaState::Unavailable(reason) => {
                        crate::quota_bar::reason_text(reason, quota.backend)
                    }
                    _ => "No usage reported yet.".into(),
                });
                return reading;
            }
        };
        reading.plan.clone_from(&snapshot.plan);
        reading.source = Some(snapshot.source.label());
        reading.observed_at = Some(snapshot.observed_at);
        reading.stale =
            quota.state == QuotaState::Stale || now - snapshot.observed_at > STALE_AFTER;
        let bars = |windows: Vec<(usize, &QuotaWindow)>| {
            let mut bars: Vec<Bar> = windows
                .into_iter()
                .map(|(index, window)| {
                    let projection = quota.projections.get(index).copied().flatten();
                    Bar::new(window.label(), window, projection, now)
                })
                .collect();
            longest_first(&mut bars);
            bars
        };
        let (main, others) = groups(snapshot);
        if let Some((name, windows)) = main {
            reading.group = name.map(str::to_owned);
            reading.bars = bars(windows);
        }
        reading.others = others
            .into_iter()
            .map(|(name, windows)| (name.unwrap_or("Other").to_owned(), bars(windows)))
            .collect();
        reading.models = quota
            .model_limits
            .iter()
            .map(|limit| {
                let name = limit.scope.clone().unwrap_or_else(|| limit.label());
                Bar::new(name, limit, None, now)
            })
            .collect();
        reading
    }

    /// Outside, the tightest of the windows longer than a day; inside, the tightest of the others.
    /// With only one kind there is one ring.
    pub(crate) fn rings(&self) -> Vec<&Bar> {
        let tightest = |long: bool| {
            self.bars
                .iter()
                .filter(|bar| bar.minutes.is_none_or(|minutes| minutes > DAY) == long)
                // A window that turned keeps its place only when it is the one there is.
                .min_by(|a, b| {
                    let left = |bar: &Bar| bar.left.unwrap_or(f64::INFINITY);
                    left(a).total_cmp(&left(b))
                })
        };
        [tightest(true), tightest(false)]
            .into_iter()
            .flatten()
            .collect()
    }

    /// The tightest of the rings: the one number to say of this CLI where there is room for one.
    pub(crate) fn tightest(&self) -> Option<&Bar> {
        self.rings()
            .into_iter()
            .filter(|bar| bar.left.is_some())
            .min_by(|a, b| a.left.unwrap_or(0.0).total_cmp(&b.left.unwrap_or(0.0)))
    }

    pub(crate) fn centre(&self) -> Centre {
        if self.signed_out {
            return Centre::Dot;
        }
        let rings = self.rings();
        if rings.iter().any(|bar| bar.is_over()) {
            return Centre::Clock;
        }
        let lowest = rings
            .iter()
            .filter(|bar| bar.is_low())
            .filter_map(|bar| bar.left)
            .min_by(f64::total_cmp);
        if let Some(left) = lowest {
            return Centre::Count(if left < 1.0 {
                "<1".into()
            } else {
                format!("{:.0}", left.floor())
            });
        }
        let hidden = self
            .models
            .iter()
            .chain(self.others.iter().flat_map(|(_, bars)| bars));
        if hidden.into_iter().any(Bar::is_low) {
            Centre::Dot
        } else {
            Centre::Empty
        }
    }
}

/// CLIs that are installed. One that lost its sign-in keeps its place and says so: a ring that
/// just went away looked like a failure of the app (`F28-C4-4F-41`).
pub(crate) fn shows(quota: &BackendQuota) -> bool {
    !matches!(
        quota.state,
        QuotaState::Unavailable(UnavailableReason::CliMissing)
    )
}

/// `14:20`, or `Mon 14:20` when that is not within a day.
pub(crate) fn clock(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let local = at.with_timezone(&Local);
    if (at - now).abs() < chrono::Duration::hours(20) {
        local.format("%H:%M").to_string()
    } else {
        local.format("%a %H:%M").to_string()
    }
}

/// `3 d`, `2 h`, `40 min`: the reset of a slim row.
pub(crate) fn short_span(span: chrono::Duration) -> String {
    let minutes = span.num_minutes().max(0);
    let about = |unit: i64| (minutes + unit / 2) / unit;
    if minutes >= 1_440 {
        format!("{} d", about(1_440))
    } else if minutes >= 60 {
        format!("{} h", about(60))
    } else {
        format!("{minutes} min")
    }
}
