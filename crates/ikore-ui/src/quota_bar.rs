//! The state and the words of the plan quota (ADR-028). The rings at the top and every bar are
//! drawn by [`crate::quota_ring`]; the core validates every number, and nothing here is ever the
//! red of a failure: a quota that is over is a wait (`F28-C4-4F-3`).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui::{AnyElement, Context, FocusHandle, Rgba, Task, div, prelude::*, px};
use ikore_core::quota::{
    BackendQuota, CredentialDisclosure, QuotaOverview, QuotaState, QuotaWindow, UnavailableReason,
};
use ikore_core::terminals::CliBackend;

use crate::app_model::AppModel;
use crate::quota_ring::Account;
use crate::theme;

/// The refresh cadence of the rings while the window is active (G6: 55 s cache).
const POLL_EVERY: Duration = Duration::from_secs(55);
/// Windows an Agents card shows at most.
const MAX_CARD_WINDOWS: usize = 4;

#[derive(Default)]
pub(crate) struct QuotaUi {
    pub(crate) overview: Option<QuotaOverview>,
    pub(crate) loading: bool,
    /// Extra accounts the open project uses: their quota is not read, so none is shown.
    pub(crate) accounts: HashMap<CliBackend, String>,
    /// The accounts could not be read: no number is shown until they are.
    pub(crate) accounts_unknown: bool,
    /// The project `accounts` belongs to.
    accounts_of: Option<String>,
    accounts_task: Option<Task<()>>,
    pub(crate) card: Option<crate::quota_ring::OpenCard>,
    pub(crate) over_ring: Option<CliBackend>,
    pub(crate) over_card: bool,
    pub(crate) card_timer: Option<Task<()>>,
    pub(crate) window_active: bool,
    /// The app is open to be measured: it reads no account, or each measure would start the
    /// CLIs of whoever runs it.
    pub(crate) measured: bool,
    task: Option<Task<()>>,
    poller: Option<Task<()>>,
    settings_task: Option<Task<()>>,
    /// The card, its first button, and what had the focus before it.
    pub(crate) panel: Option<FocusHandle>,
    pub(crate) focus: Option<FocusHandle>,
    pub(crate) return_focus: Option<FocusHandle>,
    /// Backends whose first-use disclosure already reached the notifications.
    announced: HashSet<CliBackend>,
}

impl QuotaUi {
    pub(crate) fn backend(&self, backend: CliBackend) -> Option<&BackendQuota> {
        self.overview.as_ref()?.backend(backend)
    }

    pub(crate) fn account(&self, backend: CliBackend) -> Account {
        if self.accounts_unknown {
            return Account::Unknown;
        }
        self.accounts
            .get(&backend)
            .map_or(Account::Main, |name| Account::Extra(name.clone()))
    }

    /// The card goes, and with it the pointer that was over it: nobody will say that it left.
    pub(crate) fn drop_card(&mut self) {
        self.card = None;
        self.card_timer = None;
        self.over_card = false;
    }

    pub(crate) fn dispose(&mut self) {
        self.task.take();
        self.poller.take();
        self.settings_task.take();
        self.accounts_task.take();
        self.card_timer.take();
    }
}

impl AppModel {
    /// Reads plan usage shortly after start, then every 55 s while the window is active.
    pub(crate) fn start_quota_poller(&mut self, cx: &mut Context<Self>) {
        if self.settings_backend.is_none() {
            return;
        }
        let timer = cx.background_executor().clone();
        self.quota.poller = Some(cx.spawn(async move |this, cx| {
            timer.timer(Duration::from_secs(3)).await;
            loop {
                let alive = this.update(cx, |model, cx| {
                    if model.is_disposed() {
                        return false;
                    }
                    if model.quota.window_active {
                        model.refresh_quota(false, cx);
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
                timer.timer(POLL_EVERY).await;
            }
        }));
    }

    /// Reads which extra accounts the open project uses. It only reads: choosing the account of a
    /// run is the host's. Called from render, so it does nothing while the project is the same.
    pub(crate) fn follow_quota_accounts(&mut self, force: bool, cx: &mut Context<Self>) {
        let project = self
            .chat
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string);
        if self.quota.accounts_of == project && !force {
            return;
        }
        self.quota.accounts_of.clone_from(&project);
        let (Some(core), Some(project)) = (self.core.clone(), project) else {
            // Without a project there is only the main account.
            self.quota.accounts.clear();
            self.quota.accounts_unknown = false;
            self.quota.accounts_task = None;
            return;
        };
        let runtime = core.runtime_handle().clone();
        self.quota.accounts_task = Some(cx.spawn(async move |this, cx| {
            let of = project.clone();
            let read = runtime.spawn_blocking(move || {
                let persistence = core.persistence();
                ikore_core::quota::METERED_BACKENDS
                    .into_iter()
                    .filter_map(|backend| {
                        let name = persistence.project_extra_account_name(&project, backend);
                        name.map(|name| Some((backend, name?))).transpose()
                    })
                    .collect::<Result<HashMap<_, _>, _>>()
            });
            let accounts = read.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |model, cx| {
                if model.quota.accounts_of.as_deref() != Some(of.as_str()) {
                    return;
                }
                // Not knowing is not the same as the main account.
                model.quota.accounts_unknown = accounts.is_none();
                model.quota.accounts = accounts.unwrap_or_default();
                cx.notify();
            });
        }));
    }

    /// Called from render: credential collectors follow the window's activation (G6).
    pub(crate) fn note_window_activation(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.quota.window_active == active {
            return;
        }
        self.quota.window_active = active;
        if let Some(backend) = &self.settings_backend {
            backend.set_quota_foreground(active);
        }
        let stale = self.quota.overview.as_ref().is_none_or(|overview| {
            Utc::now() - overview.checked_at
                > chrono::Duration::from_std(POLL_EVERY)
                    .expect("the fixed polling interval fits a chrono duration")
        });
        if active && stale {
            self.refresh_quota(false, cx);
        }
    }

    pub(crate) fn refresh_quota(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.is_disposed()
            || self.quota.measured
            || self.quota.loading
            || (force && self.refresh_quota_demo(cx))
        {
            return;
        }
        let Some(backend) = self.settings_backend.clone() else {
            return;
        };
        self.quota.loading = true;
        cx.notify();
        self.quota.task = Some(cx.spawn(async move |this, cx| {
            let result = backend.quota_overview(force).await;
            let _ = this.update(cx, |model, cx| {
                model.quota.loading = false;
                if let Ok(overview) = result {
                    model.apply_quota_overview(overview, cx);
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn apply_quota_overview(&mut self, overview: QuotaOverview, cx: &mut Context<Self>) {
        for quota in &overview.backends {
            if let Some(disclosure) = &quota.disclosure
                && self.quota.announced.insert(quota.backend)
            {
                self.push_header_notice(
                    crate::session::HeaderNoticeKind::Notice,
                    format!(
                        "{} The plan-usage rings at the top left keep this or turn it off.",
                        disclosure_text(disclosure)
                    ),
                    cx,
                );
            }
        }
        self.quota.overview = Some(overview);
    }

    pub(crate) fn set_quota_endpoint(
        &mut self,
        backend: CliBackend,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) = self.settings_backend.clone() else {
            return;
        };
        self.quota.announced.insert(backend);
        self.quota.settings_task = Some(cx.spawn(async move |this, cx| {
            let result = settings.set_quota_endpoint(backend, enabled).await;
            let _ = this.update(cx, |model, cx| {
                if let Err(error) = result {
                    model.push_header_notice(
                        crate::session::HeaderNoticeKind::Error,
                        error.presentable().to_string(),
                        cx,
                    );
                }
                model.refresh_quota(false, cx);
            });
        }));
    }

    pub(crate) fn acknowledge_quota_disclosure(
        &mut self,
        backend: CliBackend,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) = self.settings_backend.clone() else {
            return;
        };
        // Hide it at once; the core records the answer.
        if let Some(overview) = &mut self.quota.overview {
            for quota in &mut overview.backends {
                if quota.backend == backend {
                    quota.disclosure = None;
                }
            }
        }
        cx.notify();
        self.quota.settings_task = Some(cx.spawn(async move |_, _| {
            let _ = settings.acknowledge_quota_disclosure(backend).await;
        }));
    }
}

/// A share that was spent: the use of one run, and the reports.
pub(crate) fn percent(used: f64) -> String {
    // Never round up to a full window that is not reached yet.
    if used >= 10.0 || used.fract() == 0.0 {
        format!("{:.0}%", used.floor())
    } else {
        format!("{used:.1}%")
    }
}

/// "in 2 h 10 min", "in 45 min", "in 3 d 4 h".
pub(crate) fn until(delta: chrono::Duration) -> String {
    let minutes = delta.num_minutes().max(0);
    if minutes < 1 {
        "in under a minute".into()
    } else if minutes < 60 {
        format!("in {minutes} min")
    } else if minutes < 24 * 60 {
        match minutes % 60 {
            0 => format!("in {} h", minutes / 60),
            rest => format!("in {} h {rest} min", minutes / 60),
        }
    } else {
        match (minutes / 60) % 24 {
            0 => format!("in {} d", minutes / (24 * 60)),
            hours => format!("in {} d {hours} h", minutes / (24 * 60)),
        }
    }
}

/// "updated just now", "updated 3 min ago", "updated 2 h ago".
pub(crate) fn updated(observed_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    format!("updated {}", crate::time::relative_since(observed_at, now))
}

pub(crate) fn reason_text(reason: UnavailableReason, backend: CliBackend) -> String {
    match reason {
        UnavailableReason::NotSignedIn => format!(
            "Signed out. Sign in through the {} CLI, then refresh.",
            backend.label()
        ),
        UnavailableReason::CliMissing => format!("{} CLI not installed.", backend.label()),
        other => other.message().to_string(),
    }
}

/// A short state label and its colour, e.g. ("Stale · updated 12 min ago", muted).
pub(crate) fn state_label(quota: &BackendQuota, now: DateTime<Utc>) -> (String, Rgba) {
    let age = quota
        .snapshot
        .as_ref()
        .map(|snapshot| updated(snapshot.observed_at, now))
        .unwrap_or_default();
    match quota.state {
        QuotaState::Fresh => (age, theme::text_muted()),
        QuotaState::Stale => (format!("Stale · {age}"), theme::text_muted()),
        QuotaState::Exhausted => (format!("Limit reached · {age}"), theme::warning()),
        QuotaState::Unavailable(UnavailableReason::NotSignedIn) => {
            ("Signed out".into(), theme::warning())
        }
        QuotaState::Unavailable(UnavailableReason::CliMissing) => {
            ("Not installed".into(), theme::text_muted())
        }
        QuotaState::Unavailable(UnavailableReason::CliCheckFailed) => {
            ("CLI check failed".into(), theme::warning())
        }
        QuotaState::Unavailable(UnavailableReason::VersionUnsupported) => {
            ("Version not validated".into(), theme::warning())
        }
        QuotaState::Unavailable(UnavailableReason::Disabled) => {
            ("Turned off".into(), theme::text_muted())
        }
        QuotaState::Unavailable(_) => ("Unavailable".into(), theme::text_muted()),
    }
}

/// The windows with their source and plan, or why there are none.
pub(crate) fn windows_block(
    quota: &BackendQuota,
    account: &Account,
    surface: &str,
    now: DateTime<Utc>,
) -> AnyElement {
    let reading = crate::quota_ring::Reading::new(quota, account, now);
    let id = format!("quota-window:{surface}:{}", quota.backend.as_str());
    let mut meta = Vec::new();
    meta.extend(reading.source.map(|source| format!("Source: {source}")));
    meta.extend(reading.plan.as_ref().map(|plan| format!("Plan: {plan}")));
    if reading.stale {
        meta.push(state_label(quota, now).0);
    }
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .children(crate::quota_ring::parts(&id, &reading, now))
        .when(!meta.is_empty(), |block| {
            block.child(
                div()
                    .text_xs()
                    .text_color(theme::text_subtle())
                    .child(meta.join(" · ")),
            )
        })
        .into_any_element()
}

/// The windows on an agent's page: at most four of the account, tightest first.
pub(crate) fn card_rows(
    quota: &BackendQuota,
    account: &Account,
    role: &str,
    now: DateTime<Utc>,
) -> Option<AnyElement> {
    if matches!(quota.state, QuotaState::Unavailable(_)) {
        return None;
    }
    let main = *account == Account::Main;
    let mut reading = crate::quota_ring::Reading::new(quota, account, now);
    let left = |bar: &crate::quota_ring::Bar| bar.left.unwrap_or(f64::INFINITY);
    reading.bars.sort_by(|a, b| left(a).total_cmp(&left(b)));
    reading.bars.truncate(MAX_CARD_WINDOWS);
    let (label, _) = state_label(quota, now);
    let selector = format!("agent-quota:{role}");
    Some(
        div()
            .debug_selector(move || selector.clone())
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(crate::quota_ring::parts(
                &format!("agent-quota:{role}"),
                &reading,
                now,
            ))
            // The state and its age are of the main account.
            .when(main, |rows| {
                rows.child(
                    div()
                        .text_xs()
                        .text_color(theme::text_subtle())
                        .child(format!("Plan usage · {label}")),
                )
            })
            .into_any_element(),
    )
}

/// "Plan usage during this run: 5h +4% · Weekly +1%", marked approximate when runs overlapped.
pub(crate) fn run_delta_line(deltas: &[ikore_core::quota::RunQuotaDelta]) -> Option<String> {
    if deltas.is_empty() {
        return None;
    }
    let parts = deltas
        .iter()
        .map(|delta| {
            let label = ikore_core::quota::window_label(delta.window_minutes);
            let title = match &delta.scope {
                Some(scope) => format!("{label} · {scope}"),
                None => label,
            };
            let change = delta.delta();
            if change < 0.0 {
                format!("{title} -{}", percent(-change))
            } else {
                format!("{title} +{}", percent(change))
            }
        })
        .collect::<Vec<_>>();
    let approximate = deltas.iter().any(|delta| delta.approximate);
    Some(format!(
        "Plan usage during this run: {}{}",
        parts.join(" · "),
        if approximate {
            " (approx.: another run of this CLI overlapped)"
        } else {
            ""
        }
    ))
}

pub(crate) fn disclosure_text(disclosure: &CredentialDisclosure) -> String {
    let cli = match disclosure.backend {
        CliBackend::Codex => "Codex",
        _ => "Claude Code",
    };
    format!(
        "To show your plan usage, Ikore reads {cli}'s sign-in token from {} and sends it only to {}. The token stays in memory; it is never saved, logged or refreshed, and never reaches agents.",
        disclosure.file, disclosure.host
    )
}

/// The one-time notice (G7) with its two answers.
pub(crate) fn disclosure_banner(
    disclosure: &CredentialDisclosure,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let backend = disclosure.backend;
    let (keep, off): (&'static str, &'static str) = match backend {
        CliBackend::Codex => ("quota-disclosure-keep:codex", "quota-disclosure-off:codex"),
        _ => (
            "quota-disclosure-keep:claude",
            "quota-disclosure-off:claude",
        ),
    };
    let selector = format!("quota-disclosure:{}", backend.as_str());
    div()
        .debug_selector(move || selector.clone())
        .w_full()
        .p_3()
        .flex()
        .flex_col()
        .gap_2()
        .rounded_md()
        .bg(theme::accent_soft())
        .child(
            div()
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(format!(
                    "Plan usage for {}",
                    match backend {
                        CliBackend::Codex => "Codex",
                        _ => "Claude Code",
                    }
                )),
        )
        .child(div().text_xs().child(disclosure_text(disclosure)))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(crate::settings_view::action_with(
                    keep,
                    "Keep on",
                    crate::widgets::ButtonVariant::Primary,
                    true,
                    cx,
                    move |model, cx| model.acknowledge_quota_disclosure(backend, cx),
                ))
                .child(crate::settings_view::action_with(
                    off,
                    "Turn off",
                    crate::widgets::ButtonVariant::Secondary,
                    true,
                    cx,
                    move |model, cx| model.set_quota_endpoint(backend, false, cx),
                )),
        )
        .into_any_element()
}

/// The tightest current window across the CLIs with data whose account is the main one.
pub(crate) fn worst_window<'a>(
    ui: &QuotaUi,
    overview: &'a QuotaOverview,
    now: DateTime<Utc>,
) -> Option<(&'a BackendQuota, &'a QuotaWindow)> {
    overview
        .backends
        .iter()
        .filter(|quota| !matches!(quota.state, QuotaState::Unavailable(_)))
        .filter(|quota| ui.account(quota.backend) == Account::Main)
        .filter_map(|quota| Some((quota, quota.tightest(now)?)))
        .max_by(|left, right| {
            left.1
                .used_percent
                .total_cmp(&right.1.used_percent)
                .then_with(|| {
                    right
                        .1
                        .window_minutes
                        .unwrap_or(u32::MAX)
                        .cmp(&left.1.window_minutes.unwrap_or(u32::MAX))
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_percentages_read_naturally() {
        assert_eq!(until(chrono::Duration::seconds(20)), "in under a minute");
        assert_eq!(until(chrono::Duration::minutes(45)), "in 45 min");
        assert_eq!(until(chrono::Duration::minutes(130)), "in 2 h 10 min");
        assert_eq!(until(chrono::Duration::minutes(120)), "in 2 h");
        assert_eq!(until(chrono::Duration::hours(76)), "in 3 d 4 h");
        let now = Utc::now();
        assert_eq!(updated(now, now), "updated just now");
        assert_eq!(
            updated(now - chrono::Duration::minutes(12), now),
            "updated 12 min ago"
        );
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(4.7), "4.7%");
        assert_eq!(percent(46.0), "46%");
        assert_eq!(percent(99.6), "99%");
    }

    #[test]
    fn run_deltas_read_as_a_change_per_window() {
        let delta = |minutes, start, end, approximate| ikore_core::quota::RunQuotaDelta {
            backend: CliBackend::Codex,
            scope: None,
            window_minutes: Some(minutes),
            start_percent: start,
            end_percent: end,
            approximate,
        };
        assert_eq!(run_delta_line(&[]), None);
        assert_eq!(
            run_delta_line(&[
                delta(300, 10.0, 14.0, false),
                delta(10_080, 3.0, 4.0, false)
            ])
            .unwrap(),
            "Plan usage during this run: 5h +4% · Weekly +1%"
        );
        assert!(
            run_delta_line(&[delta(300, 10.0, 12.5, true)])
                .unwrap()
                .ends_with("5h +2.5% (approx.: another run of this CLI overlapped)")
        );
    }
}
