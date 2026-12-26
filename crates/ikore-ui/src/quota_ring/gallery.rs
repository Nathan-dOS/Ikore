//! Every face and every situation of a ring, at its size and enlarged, beside what its card says.
//! For the captures only. All numbers are invented.

use chrono::{Duration, Utc};
use gpui::{AnyElement, FontWeight, div, prelude::*, px};
use ikore_core::quota::{
    BackendQuota, CredentialDisclosure, Projection, QuotaOverview, QuotaSnapshot, QuotaSource,
    QuotaState, QuotaWindow, UnavailableReason,
};
use ikore_core::terminals::CliBackend;

use super::draw::RING;
use super::reading::{Account, Reading};
use crate::theme;

const WEEK: u32 = 10_080;
const FIVE: u32 = 300;
const MONTH: u32 = 43_200;

/// One CLI as the meter reports it, from what is left of each window.
pub(crate) struct Example(BackendQuota);

impl Example {
    pub(crate) fn new(backend: CliBackend, plan: &str, windows: &[(u32, f64, i64)]) -> Self {
        let now = Utc::now();
        let group = (backend == CliBackend::Antigravity).then_some("Gemini");
        let windows: Vec<QuotaWindow> = windows
            .iter()
            .map(|(minutes, left, resets_in)| {
                window(
                    group,
                    Some(*minutes),
                    *left,
                    now + Duration::minutes(*resets_in),
                )
            })
            .collect();
        let over = windows.iter().any(QuotaWindow::is_exhausted);
        Self(BackendQuota {
            backend,
            state: if over {
                QuotaState::Exhausted
            } else {
                QuotaState::Fresh
            },
            projections: vec![None; windows.len()],
            snapshot: Some(QuotaSnapshot {
                backend,
                plan: Some(plan.to_owned()),
                windows,
                source: match backend {
                    CliBackend::Codex => QuotaSource::CodexAppServer,
                    CliBackend::Claude => QuotaSource::ClaudeUsageRequest,
                    _ => QuotaSource::AntigravityUsage,
                },
                observed_at: now - Duration::minutes(3),
            }),
            model_limits: Vec::new(),
            sources: Vec::new(),
            disclosure: None,
            endpoint_switch: None,
        })
    }

    pub(crate) fn silent(backend: CliBackend, reason: UnavailableReason) -> Self {
        let mut example = Self::new(backend, "", &[]);
        example.0.state = QuotaState::Unavailable(reason);
        example.0.snapshot = None;
        example
    }

    pub(crate) fn models(mut self, limits: &[(&str, f64)]) -> Self {
        let reset = Utc::now() + Duration::minutes(3 * 1_440 + 240);
        self.0.model_limits = limits
            .iter()
            .map(|(name, left)| window(Some(name), Some(WEEK), *left, reset))
            .collect();
        self
    }

    /// The other quota of Antigravity.
    pub(crate) fn other(mut self, windows: &[(u32, f64, i64)]) -> Self {
        let now = Utc::now();
        if let Some(snapshot) = &mut self.0.snapshot {
            for (minutes, left, resets_in) in windows {
                let reset = now + Duration::minutes(*resets_in);
                let other = window(Some("Claude and GPT"), Some(*minutes), *left, reset);
                snapshot.windows.push(other);
                self.0.projections.push(None);
            }
        }
        self
    }

    /// The window at `index` ends before its reset at the present pace.
    pub(crate) fn runs_out(mut self, index: usize, minutes: i64) -> Self {
        self.0.projections[index] = Some(Projection {
            exhausts_at: Utc::now() + Duration::minutes(minutes),
            before_reset: true,
        });
        self
    }

    pub(crate) fn read_ago(mut self, minutes: i64) -> Self {
        if let Some(snapshot) = &mut self.0.snapshot {
            snapshot.observed_at = Utc::now() - Duration::minutes(minutes);
        }
        if minutes > 10 && self.0.state == QuotaState::Fresh {
            self.0.state = QuotaState::Stale;
        }
        self
    }

    pub(crate) fn notice(mut self) -> Self {
        self.0.disclosure = Some(CredentialDisclosure {
            backend: self.0.backend,
            file: "D:/example/.claude/.credentials.json".into(),
            host: "api.anthropic.com",
        });
        self
    }

    pub(crate) fn quota(self) -> BackendQuota {
        self.0
    }
}

fn window(
    scope: Option<&str>,
    minutes: Option<u32>,
    left: f64,
    resets_at: chrono::DateTime<Utc>,
) -> QuotaWindow {
    QuotaWindow {
        scope: scope.map(str::to_owned),
        used_percent: 100.0 - left,
        window_minutes: minutes,
        resets_at: Some(resets_at),
    }
}

pub(crate) fn overview(examples: Vec<Example>) -> QuotaOverview {
    QuotaOverview {
        backends: examples.into_iter().map(Example::quota).collect(),
        checked_at: Utc::now(),
        credential_collectors_off: None,
    }
}

/// The three CLIs of the demonstrations: a week alone, models with limits of their own, and two
/// groups. `claude_five` is what is left of Claude's 5 hours.
pub(crate) fn demo(claude_five: f64) -> QuotaOverview {
    overview(vec![
        Example::new(CliBackend::Codex, "Plus", &[(WEEK, 74.0, 6_120)]),
        Example::new(
            CliBackend::Claude,
            "Max",
            &[(FIVE, claude_five, 130), (WEEK, 72.0, 4_560)],
        )
        .models(&[("Opus", 55.0), ("Sonnet", 80.0)])
        .runs_out(0, 118),
        Example::new(
            CliBackend::Antigravity,
            "Pro",
            &[(WEEK, 81.0, 7_320), (FIVE, 93.0, 245)],
        )
        .other(&[(WEEK, 46.0, 6_720), (FIVE, 58.0, 205)]),
    ])
}

/// What each capture of the gallery shows: a name, the reading and the extra account, if any.
pub(crate) fn situations() -> Vec<(&'static str, Example, Option<&'static str>)> {
    use CliBackend::{Antigravity, Claude, Codex, Opencode};
    let claude = |five: f64| Example::new(Claude, "Max", &[(WEEK, 72.0, 4_560), (FIVE, five, 130)]);
    let agy = |week: f64, five: f64| {
        Example::new(
            Antigravity,
            "Pro",
            &[(WEEK, week, 7_320), (FIVE, five, 245)],
        )
    };
    let codex = |left: f64| Example::new(Codex, "Plus", &[(WEEK, left, 6_120)]);
    vec![
        (
            "Codex",
            Example::new(Codex, "Plus", &[(WEEK, 74.0, 6_120), (FIVE, 82.0, 190)]),
            None,
        ),
        ("Claude", claude(41.0), None),
        ("Antigravity", agy(81.0, 93.0), None),
        (
            "OpenCode, not read yet",
            Example::new(Opencode, "Go", &[(WEEK, 62.0, 1_980), (FIVE, 64.0, 60)]),
            None,
        ),
        ("Week only", codex(74.0), None),
        (
            "Five hours only",
            Example::new(Codex, "Plus", &[(FIVE, 82.0, 190)]),
            None,
        ),
        (
            "Month, week and 5 hours",
            Example::new(
                Claude,
                "Max",
                &[
                    (MONTH, 66.0, 17_280),
                    (WEEK, 51.0, 4_560),
                    (FIVE, 41.0, 130),
                ],
            ),
            None,
        ),
        ("Below 30%", claude(18.0), None),
        ("Exactly 30%", codex(30.0), None),
        ("Under 1%", codex(0.4), None),
        ("The 5 hours are over", claude(0.0), None),
        ("The week is over, one ring", codex(0.0), None),
        (
            "The window turned",
            Example::new(Claude, "Max", &[(WEEK, 72.0, 4_560), (FIVE, 41.0, -4)]).read_ago(6),
            None,
        ),
        ("Older than 10 minutes", claude(41.0).read_ago(23), None),
        (
            "No reading",
            Example::silent(Codex, UnavailableReason::NoChannel),
            None,
        ),
        (
            "Signed out",
            Example::silent(Claude, UnavailableReason::NotSignedIn),
            None,
        ),
        ("Extra account", claude(41.0), Some("work")),
        (
            "A model below 30%",
            claude(41.0).models(&[("Opus", 12.0), ("Sonnet", 80.0)]),
            None,
        ),
        (
            "The other group is over",
            agy(100.0, 100.0).other(&[(WEEK, 0.0, 6_720), (FIVE, 58.0, 205)]),
            None,
        ),
        ("Notice about the sign-in", claude(41.0).notice(), None),
    ]
}

/// The capture: three columns, each situation at its size and enlarged.
pub(crate) fn sheet() -> AnyElement {
    let now = Utc::now();
    let cells: Vec<AnyElement> = situations()
        .into_iter()
        .enumerate()
        .map(|(index, (name, example, account))| {
            let quota = example.quota();
            let account = account.map_or(Account::Main, |name| Account::Extra(name.into()));
            let reading = Reading::new(&quota, &account, now);
            let said = if let Some(silence) = &reading.silence {
                silence.clone()
            } else {
                reading
                    .bars
                    .iter()
                    .map(|bar| format!("{} {}", bar.name, bar.words()))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            div()
                .w(px(384.0))
                .h(px(104.0))
                .flex()
                .items_center()
                .gap(px(16.0))
                .child(super::card::face(
                    format!("gallery-{index}"),
                    &reading,
                    RING,
                    false,
                ))
                .child(super::card::face(
                    format!("gallery-large-{index}"),
                    &reading,
                    RING * 2.4,
                    false,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .line_height(px(17.0))
                                .text_color(theme::text_muted())
                                .child(crate::coded_text::CodedText::quoted(&said)),
                        ),
                )
                .into_any_element()
        })
        .collect();
    // Down the first column, then the next: seven in each fill the height of a capture.
    let mut cells = cells.into_iter().peekable();
    let mut columns = Vec::new();
    while cells.peek().is_some() {
        columns.push(div().flex().flex_col().children(cells.by_ref().take(7)));
    }
    div()
        .absolute()
        .inset_0()
        .occlude()
        .bg(theme::canvas())
        .text_color(theme::text())
        .p(px(40.0))
        .flex()
        .gap(px(12.0))
        .children(columns)
        .into_any_element()
}
