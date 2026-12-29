//! Env-gated offline visual QA & isolated demo fixture driver (`F28-C4-D01`, `01-4A` §5).
//!
//! Activated exclusively via environment variables (`IKORE_VISUAL_QA_SCENARIO` or
//! `IKORE_DEMO_FIXTURE`). Adds zero demo buttons to the product UI (`4.6.1`), makes zero real
//! model calls, touches zero real credentials, and lets `scripts/capture-ui-visual.ps1` capture
//! deterministic GPUI frames across all four quadrants (`Dark`/`Light` × `Normal`/`Reduced`).

use std::borrow::Cow;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{Context, Window};
use ikore_core::persistence_service::{Pulsation, PulsationStage, PulsationStatus};
use serde_json::json;

use crate::app_model::{AppModel, AppView};
use crate::appearance::profiles::{self, Look, Profile};
use crate::appearance::service;
use crate::motion;
use crate::pipelines_v4::{IMPLEMENTATION, PipelinesTab, demo};
use crate::theme::{self, ThemeMode};

#[cfg(windows)]
mod scale;

const SETTLE_FRAMES: u32 = 4;

#[cfg(test)]
thread_local! {
    static TEST_ENV: std::cell::RefCell<Option<std::collections::HashMap<String, String>>> =
        const { std::cell::RefCell::new(None) };
}

fn env_var(key: &str) -> Option<String> {
    #[cfg(test)]
    if let Some(found) =
        TEST_ENV.with(|cell| cell.borrow().as_ref().map(|vars| vars.get(key).cloned()))
    {
        return found;
    }
    std::env::var(key).ok()
}

fn env_var_os(key: &str) -> Option<std::ffi::OsString> {
    #[cfg(test)]
    if let Some(found) = TEST_ENV.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|vars| vars.get(key).map(std::ffi::OsString::from))
    }) {
        return found;
    }
    std::env::var_os(key)
}

fn has_benchmark_env() -> bool {
    #[cfg(test)]
    if let Some(found) = TEST_ENV.with(|cell| {
        cell.borrow().as_ref().map(|vars| {
            vars.contains_key("IKORE_BENCHMARK_UI_REPORT")
                || vars.contains_key("HVC_BENCHMARK_UI_REPORT")
        })
    }) {
        return found;
    }
    ikore_contracts::var_os_with_legacy("BENCHMARK_UI_REPORT").is_some()
}

/// Thread-local QA environment override for tests. Isolates visual-QA lookups without mutating
/// process-wide environment variables or affecting parallel test threads.
#[cfg(test)]
pub(crate) struct QaEnvGuard {
    previous: Option<std::collections::HashMap<String, String>>,
}

#[cfg(test)]
impl QaEnvGuard {
    pub(crate) fn set(overrides: &[(&str, &str)]) -> Self {
        let map = overrides
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let previous = TEST_ENV.with(|cell| cell.borrow_mut().replace(map));
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for QaEnvGuard {
    fn drop(&mut self) {
        TEST_ENV.with(|cell| {
            *cell.borrow_mut() = self.previous.take();
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub(crate) enum VisualQaScenario {
    ShellOverview,
    ShellLearning,
    ShellPalette,
    ShellCollapsedPanel,
    ShellHome,
    ShellBranches,
    ShellBranchSwitch,
    ShellUsage,
    ShellNotices,
    PipelinesOverview,
    PipelinesInside,
    /// The same pipeline from as far as it may be seen.
    PipelinesFar,
    PipelinesAgentEditor,
    PipelinesTerminals,
    PipelinesResources,
    PipelinesEditApprove,
    PipelinesBranch,
    PipelinesDrawing,
    PipelinesEmpty,
    PipelinesRunForm,
    // 4C: the quick card, the review of a checkpoint, the eight components and the sounds.
    NeedsReview,
    NeedsQuestion,
    NeedsLoop,
    NeedsConfirm,
    NeedsWrite,
    NeedsArchitecture,
    NeedsEmpty,
    Review,
    ReviewNote,
    ReviewLarge,
    ReviewText,
    ReviewClosed,
    Components,
    Sounds,
    // 4E: the Companion tab, the floating chat and the settings pages.
    CompanionTab,
    CompanionScope,
    CompanionStart,
    CompanionSearch,
    CompanionAway,
    CompanionFloat,
    CompanionBubbles,
    CompanionTwo,
    CompanionMinimized,
    /// Settings over the demonstration, on one of its pages.
    Settings(crate::settings::SettingsPage),
    /// The same, with words in its search.
    SettingsSearch,
    // 4D2: Pulsations, from the week of every pipeline to the inside of one run.
    PulsesWeek,
    PulsesDay,
    PulsesHover,
    PulsesFilter,
    PulsesSearch,
    PulsesMap,
    PulsesReplay,
    PulsesLive,
    PulsesTrace,
    PulsesInside,
    PulsesReview,
    PulsesReport,
    PulsesGrid,
    PulsesLarge,
    PulsesEmpty,
    /// A project of `IKORE_VISUAL_QA_WORKSPACE` on the Pulsations screen.
    PulsesProject,
    /// A project of `IKORE_VISUAL_QA_WORKSPACE`, read by the real core: no demonstration.
    PipelinesProject,
    // 4D5a: the Home, from the queue to the week.
    HomeQueue,
    HomeQuestion,
    HomeLoop,
    HomeConfirm,
    HomeRule,
    HomePulse,
    HomeSince,
    HomeWeek,
    HomeSystem,
    HomeFilter,
    HomeSearch,
    HomeResolved,
    HomeCalm,
    HomeLarge,
    HomeWide,
    /// The Home of the real core, with a project of `IKORE_VISUAL_QA_WORKSPACE`.
    HomeProject,
    /// A page of Settings over a project of `IKORE_VISUAL_QA_WORKSPACE`, read by the real core.
    SettingsProject(crate::settings::SettingsPage),
    // 4D5b: the Forge, from the deliveries to the end of a creation.
    Forge(crate::forge_v4::shots::Shot),
    // 4D3: the Logs, from the explorer to the run of an agent.
    Logs(crate::logs_v4::shots::Shot),
    // 4D1: the Observatory, from the whole Sky to a Star and the load of a project.
    Observatory(crate::observatory_v4::shots::Shot),
    // 4D4: the Workspace, from the tree to every type it reads.
    Workspace(crate::workspace_v4::shots::Shot),
    // 4D6: Notes, from the wall to the review and the way to the Forge.
    Notes(crate::notes_v4::shots::Shot),
    /// 4F: every live icon at eleven instants.
    LiveIcons,
    /// The same for the icons around the rail.
    LiveIconsAround,
    /// 4F: the rings to use by hand; Refresh spends a little.
    RingsDemo,
    /// 4F: every face and every situation of a quota ring.
    QuotaRings,
    /// 4F: the card of one ring, kept open.
    QuotaCard(QuotaCard),
    /// 4G: the six pairs of typefaces side by side.
    FontSpecimen,
    /// 4G: the profiles in Settings.
    Appearance(crate::appearance::shots::Shot),
}

/// The cards of the quota in the captures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuotaCard {
    Codex,
    Claude,
    Antigravity,
    Low,
    Over,
    Turned,
    Stale,
    Extra,
    Notice,
    SignedOut,
}

impl QuotaCard {
    pub(crate) const ALL: [(Self, &'static str); 10] = [
        (Self::Codex, "4f-card-codex"),
        (Self::Claude, "4f-card-claude"),
        (Self::Antigravity, "4f-card-antigravity"),
        (Self::Low, "4f-card-low"),
        (Self::Over, "4f-card-over"),
        (Self::Turned, "4f-card-turned"),
        (Self::Stale, "4f-card-stale"),
        (Self::Extra, "4f-card-extra"),
        (Self::Notice, "4f-card-notice"),
        (Self::SignedOut, "4f-card-signed-out"),
    ];
}

impl VisualQaScenario {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "4a-shell" | "4a-overview" | "demo-4a" | "1" | "true" => Some(Self::ShellOverview),
            "4a-learning" | "4a-shell-learning" => Some(Self::ShellLearning),
            "4a-palette" | "4a-shell-palette" => Some(Self::ShellPalette),
            "4a-collapsed" | "4a-shell-collapsed" => Some(Self::ShellCollapsedPanel),
            "4a-home" | "4a-shell-home" => Some(Self::ShellHome),
            "4a-branches" => Some(Self::ShellBranches),
            "4a-branch-switch" => Some(Self::ShellBranchSwitch),
            "4a-usage" => Some(Self::ShellUsage),
            "4a-notices" => Some(Self::ShellNotices),
            "4b-overview" | "demo-4b" => Some(Self::PipelinesOverview),
            "4b-inside" => Some(Self::PipelinesInside),
            "4b-far" => Some(Self::PipelinesFar),
            "4b-agent-editor" => Some(Self::PipelinesAgentEditor),
            "4b-terminals" => Some(Self::PipelinesTerminals),
            "4b-resources" => Some(Self::PipelinesResources),
            "4b-edit-approve" => Some(Self::PipelinesEditApprove),
            "4b-branch" => Some(Self::PipelinesBranch),
            "4b-drawing" => Some(Self::PipelinesDrawing),
            "4b-empty" => Some(Self::PipelinesEmpty),
            "4b-run-form" => Some(Self::PipelinesRunForm),
            "4b-project" => Some(Self::PipelinesProject),
            "4c-needs" => Some(Self::NeedsReview),
            "4c-needs-question" => Some(Self::NeedsQuestion),
            "4c-needs-loop" => Some(Self::NeedsLoop),
            "4c-needs-confirm" => Some(Self::NeedsConfirm),
            "4c-needs-write" => Some(Self::NeedsWrite),
            "4c-needs-architecture" => Some(Self::NeedsArchitecture),
            "4c-needs-empty" => Some(Self::NeedsEmpty),
            "4c-review" => Some(Self::Review),
            "4c-review-note" => Some(Self::ReviewNote),
            "4c-review-large" => Some(Self::ReviewLarge),
            "4c-review-text" => Some(Self::ReviewText),
            "4c-review-closed" => Some(Self::ReviewClosed),
            "4c-components" => Some(Self::Components),
            "4c-sounds" => Some(Self::Sounds),
            "demo-4c" => Some(Self::PipelinesInside),
            "4e-tab" => Some(Self::CompanionTab),
            "4e-scope" => Some(Self::CompanionScope),
            "4e-start" => Some(Self::CompanionStart),
            "4e-search" => Some(Self::CompanionSearch),
            "4e-away" => Some(Self::CompanionAway),
            "4e-float" => Some(Self::CompanionFloat),
            "4e-bubbles" => Some(Self::CompanionBubbles),
            "4e-two" => Some(Self::CompanionTwo),
            "4e-minimized" => Some(Self::CompanionMinimized),
            "4e-settings-search" => Some(Self::SettingsSearch),
            raw if raw.starts_with("4e-project-settings-") => crate::settings::SettingsPage::ALL
                .into_iter()
                .find(|page| Some(page.id()) == raw.strip_prefix("4e-project-settings-"))
                .map(Self::SettingsProject),
            raw if raw.starts_with("4e-settings-") => crate::settings::SettingsPage::ALL
                .into_iter()
                .find(|page| Some(page.id()) == raw.strip_prefix("4e-settings-"))
                .map(Self::Settings),
            "demo-4e" => Some(Self::CompanionTab),
            "4d2-week" => Some(Self::PulsesWeek),
            "4d2-day" => Some(Self::PulsesDay),
            "4d2-hover" => Some(Self::PulsesHover),
            "4d2-filter" => Some(Self::PulsesFilter),
            "4d2-search" => Some(Self::PulsesSearch),
            "4d2-map" => Some(Self::PulsesMap),
            "4d2-replay" => Some(Self::PulsesReplay),
            "4d2-live" => Some(Self::PulsesLive),
            "4d2-trace" => Some(Self::PulsesTrace),
            "4d2-inside" => Some(Self::PulsesInside),
            "4d2-review" => Some(Self::PulsesReview),
            "4d2-report" => Some(Self::PulsesReport),
            "4d2-grid" => Some(Self::PulsesGrid),
            "4d2-large" => Some(Self::PulsesLarge),
            "4d2-empty" => Some(Self::PulsesEmpty),
            "4d2-project" => Some(Self::PulsesProject),
            "demo-4d2" => Some(Self::PulsesWeek),
            "4d5a-queue" | "demo-4d5a" => Some(Self::HomeQueue),
            "4d5a-question" => Some(Self::HomeQuestion),
            "4d5a-loop" => Some(Self::HomeLoop),
            "4d5a-confirm" => Some(Self::HomeConfirm),
            "4d5a-rule" => Some(Self::HomeRule),
            "4d5a-pulse" => Some(Self::HomePulse),
            "4d5a-since" => Some(Self::HomeSince),
            "4d5a-week" => Some(Self::HomeWeek),
            "4d5a-system" => Some(Self::HomeSystem),
            "4d5a-filter" => Some(Self::HomeFilter),
            "4d5a-search" => Some(Self::HomeSearch),
            "4d5a-resolved" => Some(Self::HomeResolved),
            "4d5a-calm" => Some(Self::HomeCalm),
            "4d5a-large" => Some(Self::HomeLarge),
            "4d5a-wide" => Some(Self::HomeWide),
            "4d5a-project" => Some(Self::HomeProject),
            "4f-icons" => Some(Self::LiveIcons),
            "4f-icons-around" => Some(Self::LiveIconsAround),
            "4f-rings" => Some(Self::QuotaRings),
            "demo-4f" => Some(Self::RingsDemo),
            "4g-fonts" => Some(Self::FontSpecimen),
            raw if raw == "demo-4g" || raw.starts_with("4g-") => {
                crate::appearance::shots::Shot::parse(raw).map(Self::Appearance)
            }
            raw if raw.starts_with("4f-card-") => QuotaCard::ALL
                .into_iter()
                .find(|(_, id)| *id == raw)
                .map(|(card, _)| Self::QuotaCard(card)),
            raw => crate::logs_v4::shots::Shot::parse(raw)
                .map(Self::Logs)
                .or_else(|| crate::forge_v4::shots::Shot::parse(raw).map(Self::Forge))
                .or_else(|| crate::observatory_v4::shots::Shot::parse(raw).map(Self::Observatory))
                .or_else(|| crate::workspace_v4::shots::Shot::parse(raw).map(Self::Workspace))
                .or_else(|| crate::notes_v4::shots::Shot::parse(raw).map(Self::Notes)),
        }
    }

    pub(crate) fn id(self) -> Cow<'static, str> {
        Cow::Borrowed(match self {
            Self::ShellOverview => "4a-shell",
            Self::ShellLearning => "4a-learning",
            Self::ShellPalette => "4a-palette",
            Self::ShellCollapsedPanel => "4a-collapsed",
            Self::ShellHome => "4a-home",
            Self::ShellBranches => "4a-branches",
            Self::ShellBranchSwitch => "4a-branch-switch",
            Self::ShellUsage => "4a-usage",
            Self::ShellNotices => "4a-notices",
            Self::PipelinesOverview => "4b-overview",
            Self::PipelinesInside => "4b-inside",
            Self::PipelinesFar => "4b-far",
            Self::PipelinesAgentEditor => "4b-agent-editor",
            Self::PipelinesTerminals => "4b-terminals",
            Self::PipelinesResources => "4b-resources",
            Self::PipelinesEditApprove => "4b-edit-approve",
            Self::PipelinesBranch => "4b-branch",
            Self::PipelinesDrawing => "4b-drawing",
            Self::PipelinesEmpty => "4b-empty",
            Self::PipelinesRunForm => "4b-run-form",
            Self::PipelinesProject => "4b-project",
            Self::NeedsReview => "4c-needs",
            Self::NeedsQuestion => "4c-needs-question",
            Self::NeedsLoop => "4c-needs-loop",
            Self::NeedsConfirm => "4c-needs-confirm",
            Self::NeedsWrite => "4c-needs-write",
            Self::NeedsArchitecture => "4c-needs-architecture",
            Self::NeedsEmpty => "4c-needs-empty",
            Self::Review => "4c-review",
            Self::ReviewNote => "4c-review-note",
            Self::ReviewLarge => "4c-review-large",
            Self::ReviewText => "4c-review-text",
            Self::ReviewClosed => "4c-review-closed",
            Self::Components => "4c-components",
            Self::Sounds => "4c-sounds",
            Self::CompanionTab => "4e-tab",
            Self::CompanionScope => "4e-scope",
            Self::CompanionStart => "4e-start",
            Self::CompanionSearch => "4e-search",
            Self::CompanionAway => "4e-away",
            Self::CompanionFloat => "4e-float",
            Self::CompanionBubbles => "4e-bubbles",
            Self::CompanionTwo => "4e-two",
            Self::CompanionMinimized => "4e-minimized",
            Self::Settings(page) => return format!("4e-settings-{}", page.id()).into(),
            Self::SettingsProject(page) => {
                return format!("4e-project-settings-{}", page.id()).into();
            }
            Self::SettingsSearch => "4e-settings-search",
            Self::PulsesWeek => "4d2-week",
            Self::PulsesDay => "4d2-day",
            Self::PulsesHover => "4d2-hover",
            Self::PulsesFilter => "4d2-filter",
            Self::PulsesSearch => "4d2-search",
            Self::PulsesMap => "4d2-map",
            Self::PulsesReplay => "4d2-replay",
            Self::PulsesLive => "4d2-live",
            Self::PulsesTrace => "4d2-trace",
            Self::PulsesInside => "4d2-inside",
            Self::PulsesReview => "4d2-review",
            Self::PulsesReport => "4d2-report",
            Self::PulsesGrid => "4d2-grid",
            Self::PulsesLarge => "4d2-large",
            Self::PulsesEmpty => "4d2-empty",
            Self::PulsesProject => "4d2-project",
            Self::HomeQueue => "4d5a-queue",
            Self::HomeQuestion => "4d5a-question",
            Self::HomeLoop => "4d5a-loop",
            Self::HomeConfirm => "4d5a-confirm",
            Self::HomeRule => "4d5a-rule",
            Self::HomePulse => "4d5a-pulse",
            Self::HomeSince => "4d5a-since",
            Self::HomeWeek => "4d5a-week",
            Self::HomeSystem => "4d5a-system",
            Self::HomeFilter => "4d5a-filter",
            Self::HomeSearch => "4d5a-search",
            Self::HomeResolved => "4d5a-resolved",
            Self::HomeCalm => "4d5a-calm",
            Self::HomeLarge => "4d5a-large",
            Self::HomeWide => "4d5a-wide",
            Self::HomeProject => "4d5a-project",
            Self::LiveIcons => "4f-icons",
            Self::LiveIconsAround => "4f-icons-around",
            Self::RingsDemo => "demo-4f",
            Self::FontSpecimen => "4g-fonts",
            Self::Appearance(shot) => return shot.id().into(),
            Self::QuotaRings => "4f-rings",
            Self::QuotaCard(card) => QuotaCard::ALL
                .into_iter()
                .find(|(known, _)| *known == card)
                .map_or("4f-card", |(_, id)| id),
            Self::Forge(shot) => shot.id(),
            Self::Logs(shot) => shot.id(),
            Self::Observatory(shot) => shot.id(),
            Self::Workspace(shot) => shot.id(),
            Self::Notes(shot) => shot.id(),
        })
    }
}

pub(crate) struct VisualQaSession {
    pub(crate) scenario: VisualQaScenario,
    pub(crate) theme_override: Option<ThemeMode>,
    pub(crate) reduced_motion_override: Option<bool>,
    ready_file: Option<PathBuf>,
    exit_after: Option<Duration>,
    #[cfg(windows)]
    capture_scale: Option<u32>,
    applied: bool,
    settled_frames: u32,
    ready_written: bool,
    /// The Workspace shot set what needed the file read.
    pub(crate) placed: bool,
    started_at: Instant,
    /// The core the app started with, put aside: a scenario reads and writes nothing.
    pub(crate) core: Option<std::sync::Arc<ikore_core::AppCore>>,
}

impl VisualQaSession {
    pub(crate) fn from_environment() -> Option<Self> {
        let raw = env_var("IKORE_VISUAL_QA_SCENARIO")
            .or_else(|| env_var("IKORE_DEMO_FIXTURE"))
            .filter(|raw| !["", "0", "false"].contains(&raw.trim()))?;
        // Without its scenario the app would open for real, and read the plans of the CLIs here.
        let scenario = VisualQaScenario::parse(&raw)
            .unwrap_or_else(|| panic!("no visual scenario is called {raw}"));
        let theme_override = env_var("IKORE_VISUAL_QA_THEME").and_then(|v| ThemeMode::from_id(&v));
        let reduced_motion_override =
            env_var("IKORE_VISUAL_QA_REDUCED_MOTION").and_then(|v| {
                match v.trim().to_ascii_lowercase().as_str() {
                    "1" | "true" | "on" | "reduced" => Some(true),
                    "0" | "false" | "off" | "normal" => Some(false),
                    _ => None,
                }
            });
        let ready_file = env_var_os("IKORE_VISUAL_QA_READY_FILE").map(PathBuf::from);
        let exit_after = env_var("IKORE_VISUAL_QA_EXIT_AFTER_MS")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|ms| *ms >= 500)
            .map(Duration::from_millis);
        Some(Self {
            scenario,
            theme_override,
            reduced_motion_override,
            #[cfg(windows)]
            capture_scale: ready_file.as_ref().and_then(|_| {
                env_var("IKORE_VISUAL_QA_SCALE")?
                    .parse()
                    .ok()
                    .filter(|scale| matches!(scale, 100 | 125 | 150 | 200))
            }),
            ready_file,
            exit_after,
            applied: false,
            settled_frames: 0,
            ready_written: false,
            placed: false,
            started_at: Instant::now(),
            core: None,
        })
    }

    /// The profile that draws a QA scenario or benchmark, from `IKORE_VISUAL_QA_PROFILE`
    /// (including `v4` for historical comparison). An unknown name stops the app, so a capture
    /// never shows another look under a requested name.
    fn profile_from_env() -> Option<&'static Profile> {
        if !Self::under_qa() {
            return None;
        }
        let id = env_var("IKORE_VISUAL_QA_PROFILE")?;
        let id = id.trim();
        (!id.is_empty()).then(|| {
            if id == profiles::V4.id() {
                &profiles::V4
            } else {
                profiles::PROFILES
                    .iter()
                    .find(|profile| profile.id() == id)
                    .unwrap_or_else(|| panic!("no profile is called {id}"))
            }
        })
    }

    fn under_qa() -> bool {
        has_benchmark_env() || Self::from_environment().is_some()
    }

    /// Reads optional `IKORE_VISUAL_QA_WINDOW_SIZE` (`WxH`) before creating the window.
    pub(crate) fn window_size_from_env() -> Option<(f32, f32)> {
        let raw = env_var("IKORE_VISUAL_QA_WINDOW_SIZE")?;
        let (w, h) = raw.trim().split_once(['x', 'X'])?;
        let width = w.trim().parse::<f32>().ok()?;
        let height = h.trim().parse::<f32>().ok()?;
        (width.is_finite()
            && height.is_finite()
            && (960.0..=3840.0).contains(&width)
            && (640.0..=2160.0).contains(&height))
        .then_some((width, height))
    }
}

/// Reads the saved appearance. A QA run or demonstration may show a profile over it, or make the
/// first saves fail (`IKORE_VISUAL_QA_FAIL_SAVES`), for a person to see what the app says.
pub(crate) fn start_appearance(
    core: Option<std::sync::Arc<ikore_core::AppCore>>,
    cx: &mut gpui::App,
) {
    let under_qa = VisualQaSession::under_qa();
    let store = core.map(|core| -> std::sync::Arc<dyn service::Store> {
        let failures = env_var("IKORE_VISUAL_QA_FAIL_SAVES")
            .and_then(|v| v.trim().parse().ok())
            .filter(|_| under_qa)
            .unwrap_or(0);
        if failures == 0 {
            return core;
        }
        std::sync::Arc::new(FailsFirst {
            store: core,
            left: std::sync::atomic::AtomicU32::new(failures),
        })
    });
    service::start(store, true, cx);
    if let Some(profile) = VisualQaSession::profile_from_env() {
        let look = Look {
            profile,
            mode: theme::mode(),
        };
        // Without its typefaces it would show others under its name.
        assert!(
            service::available(look, cx),
            "the typefaces of {} are not all here",
            profile.id()
        );
        service::show_for_qa(look, cx);
    }
}

/// A store whose first writes fail, for the demonstration.
struct FailsFirst {
    store: std::sync::Arc<ikore_core::AppCore>,
    left: std::sync::atomic::AtomicU32,
}

impl service::Store for FailsFirst {
    fn read(&self, key: &str) -> Result<Option<String>, String> {
        service::Store::read(&*self.store, key)
    }

    fn write(&self, key: &str, value: &str) -> Result<(), String> {
        use std::sync::atomic::Ordering;
        let fails = self
            .left
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            });
        if fails.is_ok() {
            return Err("the demonstration refuses this save".into());
        }
        service::Store::write(&*self.store, key, value)
    }
}

/// Opens the demonstration project: the sidebar, the runs and the pipelines of the prototype.
pub(crate) fn seed_offline_shell_fixture(model: &mut AppModel, cx: &mut Context<AppModel>) {
    let (projects, branches) = demo::projects();
    let started = |id: &str| {
        projects
            .iter()
            .flat_map(|entry| &entry.sessions)
            .find(|session| session.id == id)
            .and_then(|session| session.run.as_ref())
            .map(|run| run.started_at.clone())
            .unwrap_or_default()
    };
    let pulsations = [
        (
            demo::RUN,
            "Settle the sidebar order",
            PulsationStatus::Running,
            PulsationStage::Test,
        ),
        (
            "exec-41",
            "Group the runs by branch",
            PulsationStatus::Done,
            PulsationStage::Integrator,
        ),
    ]
    .map(|(id, name, status, stage)| Pulsation {
        terminal_reason: None,
        id: id.into(),
        project_id: demo::PROJECT.into(),
        feature_name: name.into(),
        status,
        stage,
        created_at: started(id),
        updated_at: started(id),
    });
    model.projects_sidebar.projects = projects;
    model.projects_sidebar.branches_by_project = branches.into_iter().collect();
    if let Some(branches) = model
        .projects_sidebar
        .branches_by_project
        .get(demo::PROJECT)
    {
        model.sky.reset_for_project(Some(demo::PROJECT.into()));
        let names = branches.iter().map(|branch| branch.name.clone());
        model.sky.branch_switcher.inventory = Some(ikore_core::sky_ui::SkyBranchInventoryView {
            current_branch: "main".into(),
            local_branches: names.collect(),
            remote_branches: vec!["origin/main".into(), "origin/release-1.2".into()],
            offers_new_branch: true,
        });
    }
    model.workspace.update(cx, |ws, _| {
        ws.project_id = Some(demo::PROJECT.into());
        ws.root_path = Some("C:/offline-fixture/ikore".into());
    });
    model.pulsations.update(cx, |state, _| {
        state.project_id = Some(demo::PROJECT.into());
        state.pulsations = pulsations.to_vec();
        state.active_pulsation_id = Some(demo::RUN.into());
        state.running_jobs = 1;
    });
    model.work_panel.tab = crate::work_panel::WorkPanelTab::Execution;
    model.seed_pipelines_demo(false, cx);
    // The run whose rounds are over waits in the sidebar too.
    for entry in &mut model.projects_sidebar.projects {
        for session in &mut entry.sessions {
            if session.id == "exec-docs-9" {
                session.status = ikore_core::persistence_service::SessionStatus::NeedsYou;
                session.state = session.status.state();
                entry.state = session.state;
            }
        }
    }
    model.needs_you.seed(crate::needs_you::demo::items());
    model.set_status_message("Session saved");
}

impl AppModel {
    /// Drives env-gated visual QA scenarios once the GPUI window renders.
    pub(crate) fn observe_visual_qa(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(qa) = self.visual_qa.as_mut() else {
            return;
        };

        if let Some(exit_after) = qa.exit_after
            && qa.started_at.elapsed() >= exit_after
        {
            cx.quit();
            return;
        }

        #[cfg(windows)]
        if let Some(scale) = qa.capture_scale.take()
            && let Some(size) = VisualQaSession::window_size_from_env()
        {
            scale::request(window, size, scale, cx);
            window.request_animation_frame();
            return;
        }

        if !qa.applied {
            let scenario = qa.scenario;
            let theme_override = qa.theme_override;
            let rm_override = qa.reduced_motion_override;
            qa.applied = true;
            let real = matches!(
                scenario,
                VisualQaScenario::PipelinesProject
                    | VisualQaScenario::PulsesProject
                    | VisualQaScenario::HomeProject
                    | VisualQaScenario::SettingsProject(_)
                    | VisualQaScenario::Forge(crate::forge_v4::shots::Shot::Project)
                    | VisualQaScenario::Observatory(crate::observatory_v4::shots::Shot::Project)
                    | VisualQaScenario::Workspace(crate::workspace_v4::shots::Shot::Project)
                    | VisualQaScenario::Notes(crate::notes_v4::shots::Shot::Real)
            );
            if !real {
                let core = self.detach_core(cx);
                if let Some(qa) = self.visual_qa.as_mut() {
                    qa.core = core;
                }
            }

            if let Some(mode) = theme_override {
                service::show_for_qa(profiles::active().in_mode(mode), cx);
            }
            if let Some(rm) = rm_override {
                self.app_reduced_motion = rm;
                motion::set_qa_motion_override(Some(rm));
            }

            if real {
                if let Ok(path) = std::env::var("IKORE_VISUAL_QA_WORKSPACE") {
                    self.open_selected_workspace(path, cx);
                }
                self.select_view(
                    match scenario {
                        VisualQaScenario::HomeProject => AppView::Home,
                        VisualQaScenario::Forge(_) => AppView::Forge,
                        VisualQaScenario::Observatory(_) => AppView::Vault,
                        VisualQaScenario::Workspace(_) => AppView::Workspace,
                        VisualQaScenario::Notes(_) => AppView::Notes,
                        _ => AppView::Agents,
                    },
                    cx,
                );
            } else {
                seed_offline_shell_fixture(self, cx);
                self.show_visual_qa_scenario(scenario, window, cx);
            }
            window.request_animation_frame();
            return;
        }

        let Some(scenario) = self.visual_qa.as_ref().map(|qa| qa.scenario) else {
            return;
        };
        if scenario == VisualQaScenario::PipelinesFar
            && self
                .visual_qa
                .as_ref()
                .is_some_and(|qa| qa.settled_frames == 1)
        {
            // The camera is only on the pipeline after the first frame.
            for _ in 0..40 {
                self.zoom_pipelines_canvas(0.8, None, cx);
            }
        }
        // The places on this screen depend on its size, known after the first frame.
        if self
            .visual_qa
            .as_ref()
            .is_some_and(|qa| qa.settled_frames == 1)
        {
            self.show_pulsations_scenario(scenario, cx);
            self.show_home_scenario(scenario, window, cx);
            if let VisualQaScenario::Forge(shot) = scenario {
                self.scroll_forge_shot(shot);
            }
            if let VisualQaScenario::Logs(shot) = scenario {
                self.scroll_logs_shot(shot);
            }
            if let VisualQaScenario::Observatory(shot) = scenario {
                self.place_observatory_shot(shot, cx);
            }
            if let VisualQaScenario::Notes(shot) = scenario {
                self.place_notes_shot(shot, window, cx);
            }
        }
        if scenario == VisualQaScenario::HomeProject {
            if !self.home_v4.loaded || self.open_project_id(cx).is_none() {
                window.request_animation_frame();
                return;
            }
            if self.active_view() != AppView::Home {
                self.select_view(AppView::Home, cx);
            }
            self.home_v4.arrived = None;
        } else if scenario == VisualQaScenario::Forge(crate::forge_v4::shots::Shot::Project) {
            if self.open_project_id(cx).is_none() || !self.forge_v4.loaded {
                window.request_animation_frame();
                return;
            }
            if self.active_view() != AppView::Forge {
                self.select_view(AppView::Forge, cx);
            }
        } else if scenario == VisualQaScenario::Notes(crate::notes_v4::shots::Shot::Real) {
            if self.open_project_id(cx).is_none() || !self.notes.loaded {
                window.request_animation_frame();
                return;
            }
            if self.active_view() != AppView::Notes {
                self.select_view(AppView::Notes, cx);
            }
        } else if scenario
            == VisualQaScenario::Observatory(crate::observatory_v4::shots::Shot::Project)
        {
            // Only the open screen reads the Sky, and a new project opens on Home.
            if self.open_project_id(cx).is_some() && self.active_view() != AppView::Vault {
                self.select_view(AppView::Vault, cx);
            }
            if self.observatory_v4.galaxy.is_none() {
                window.request_animation_frame();
                return;
            }
        } else if let VisualQaScenario::Workspace(shot) = scenario {
            let placed = self.visual_qa.as_ref().is_some_and(|qa| qa.placed);
            if !placed {
                if !self.place_workspace_shot(shot, window, cx) {
                    window.request_animation_frame();
                    return;
                }
                if let Some(qa) = self.visual_qa.as_mut() {
                    qa.placed = true;
                }
            }
            self.set_status_message("Session saved");
        } else if let VisualQaScenario::SettingsProject(page) = scenario {
            if self.open_project_id(cx).is_none() {
                window.request_animation_frame();
                return;
            }
            if !self.settings_modal.open {
                self.open_settings(Some(page), cx);
            }
            if self.settings.read(cx).snapshot.is_none() {
                window.request_animation_frame();
                return;
            }
        } else if scenario == VisualQaScenario::PulsesProject {
            if self.pulsations_v4.read.is_none() {
                if self.open_project_id(cx).is_some() && self.active_view() != AppView::Pulsations {
                    self.select_view(AppView::Pulsations, cx);
                }
                window.request_animation_frame();
                return;
            }
            self.projects_sidebar.open = true;
        } else if scenario == VisualQaScenario::PipelinesProject {
            let loading = self.pipelines_v4.tiles.is_empty()
                || self.pipelines_v4.load_task.is_some()
                || self.canvas.busy;
            if loading {
                // A project without a session opens on Home.
                if self.open_project_id(cx).is_some() && self.active_view() != AppView::Agents {
                    self.select_view(AppView::Agents, cx);
                }
                window.request_animation_frame();
                return;
            }
            self.projects_sidebar.open = true;
        } else {
            if matches!(scenario, VisualQaScenario::Observatory(_))
                && self.observatory_v4.backdrop.is_none()
                && !self.sees_vault_files()
            {
                window.request_animation_frame();
                return;
            }
            // The app may still be reading its empty database when the scenario starts.
            self.set_status_message("Session saved");
        }
        let Some(qa) = self.visual_qa.as_mut() else {
            return;
        };
        if qa.settled_frames < SETTLE_FRAMES {
            qa.settled_frames += 1;
            window.request_animation_frame();
            return;
        }

        if !qa.ready_written {
            qa.ready_written = true;
            if let Some(path) = qa.ready_file.as_ref() {
                let payload = json!({
                    "schemaVersion": 1,
                    "status": "ready",
                    "scenario": qa.scenario.id(),
                    "theme": theme::mode().id(),
                    "profile": profiles::active().profile.id(),
                    "profileVersion": profiles::active().profile.version,
                    "coreAttached": self.core.is_some(),
                    "scaleFactor": window.scale_factor(),
                    "reducedMotion": motion::reduced_motion(),
                    "viewportWidth": f32::from(window.viewport_size().width),
                    "viewportHeight": f32::from(window.viewport_size().height),
                    "pid": std::process::id(),
                });
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(
                    path,
                    serde_json::to_vec_pretty(&payload).unwrap_or_default(),
                );
            }
        }
    }

    /// Goes to the place of a `4D5a` scenario, once the page was drawn.
    fn show_home_scenario(
        &mut self,
        scenario: VisualQaScenario,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::home_v4::{Picked, Tab};
        use crate::needs_you::demo::{LOOP, QUESTION, SMALL};
        let open = |model: &mut Self, id: &str, cx: &mut Context<Self>| {
            model.light_need(id, cx);
            model.home_v4.turned = None;
        };
        let bottom = |model: &mut Self| {
            let down = model.home_v4.scroll.max_offset().height;
            model
                .home_v4
                .scroll
                .set_offset(gpui::point(gpui::px(0.0), -down));
        };
        match scenario {
            VisualQaScenario::HomeQuestion => open(self, QUESTION, cx),
            VisualQaScenario::HomeLoop => open(self, LOOP, cx),
            VisualQaScenario::HomeConfirm => {
                open(self, LOOP, cx);
                let stop = self
                    .needs_you
                    .item(LOOP)
                    .map(crate::needs_you::words::choices)
                    .and_then(|choices| {
                        choices.into_iter().find(|choice| choice.confirm.is_some())
                    });
                if let Some(stop) = stop {
                    self.choose_need(LOOP, stop, window, cx);
                }
            }
            VisualQaScenario::HomeRule => open(self, "observed:demo", cx),
            VisualQaScenario::HomePulse => {
                let run = crate::pulsations_v4::demo::WAITING;
                let project = demo::PROJECT.to_owned();
                let area = self.home_v4.bounds.get();
                self.home_v4.hover = Some(crate::home_v4::Hover {
                    project: project.clone(),
                    run: run.into(),
                    at: area.origin + gpui::point(gpui::px(560.0), gpui::px(520.0)),
                });
                self.pick_on_home(
                    Some(Picked::Run {
                        project,
                        run: run.into(),
                    }),
                    cx,
                );
            }
            VisualQaScenario::HomeSince => {
                bottom(self);
                let line = self
                    .home_v4
                    .lines
                    .iter()
                    .find(|line| line.id.starts_with("files:"))
                    .map(|line| line.id.clone());
                self.pick_on_home(line.map(Picked::Line), cx);
            }
            VisualQaScenario::HomeWeek => {
                bottom(self);
                self.show_home_chart(Some(crate::home_v4::Chart::Runs), cx);
            }
            VisualQaScenario::HomeSystem => self.home_v4.tab = Tab::System,
            VisualQaScenario::HomeFilter => {
                self.filter_home(Some("proj-store".into()), cx);
                self.home_v4.filtered = None;
            }
            VisualQaScenario::HomeSearch => {
                if let Some(input) = self.home_v4.search.clone() {
                    input.update(cx, |input, cx| input.set_value("Tordo", cx));
                }
                self.home_v4.query = "Tordo".into();
                self.home_v4.search_open = true;
            }
            VisualQaScenario::HomeResolved => {
                for id in [SMALL, "quota:demo"] {
                    self.light_need(id, cx);
                    self.answer_first_for_benchmark(cx);
                }
                self.home_v4.leaving.clear();
                self.home_v4.show_resolved = true;
            }
            VisualQaScenario::HomeCalm => {
                // Every one was answered, so its run went on or ended.
                while self.needs_you.count() > 0 {
                    self.answer_first_for_benchmark(cx);
                    let next = self.needs_you.waiting().next().map(|item| item.id.clone());
                    self.needs_you.lit = next;
                }
                self.home_v4.leaving.clear();
            }
            _ => {}
        }
        cx.notify();
    }

    /// Goes to the place of a `4D2` scenario, with nothing still on its way.
    fn show_pulsations_scenario(&mut self, scenario: VisualQaScenario, cx: &mut Context<Self>) {
        use crate::pulsations_v4::demo::{LIVE, WAITING};
        use crate::pulsations_v4::history::{MINUTE, State};
        use crate::pulsations_v4::timeline::Preset;
        use crate::pulsations_v4::{Hover, Level, PulseView, SheetTab};
        // The longest chain of the week: what a pulse is about.
        let pulses = self.pulsations_v4.pulses.clone();
        let longest = pulses
            .pulses
            .iter()
            .rev()
            .filter(|pulse| pulse.end.is_some())
            .max_by_key(|pulse| pulse.runs.len())
            .map(|pulse| pulse.root);
        let id = |run: usize| pulses.runs[run].data.id.clone();
        let inside = |model: &mut Self, run: String, tab: SheetTab, cx: &mut Context<Self>| {
            model.pulsations_v4.sheet_tab = tab;
            model.go_in_pulsations(Level::Inside(run), cx);
        };
        match scenario {
            VisualQaScenario::PulsesDay => self.fly_to_preset(Some(Preset::Day), cx),
            VisualQaScenario::PulsesHover => {
                self.fly_to_preset(Some(Preset::Day), cx);
                self.pulsations_v4.settle();
                // The longest chain the day shows, with the pointer on where it began.
                let state = &mut self.pulsations_v4;
                let (now, seen) = (state.now(), state.time.goal());
                let chain = pulses
                    .pulses
                    .iter()
                    .filter(|pulse| pulse.end.is_some() && pulse.start as f64 > seen.from)
                    .max_by_key(|pulse| pulse.runs.len())
                    .map(|pulse| pulse.root);
                if let Some(run) = chain {
                    let past = std::time::Instant::now()
                        .checked_sub(std::time::Duration::from_secs(2))
                        .unwrap_or_else(std::time::Instant::now);
                    state.point_for_benchmark(Hover::Run(run), past);
                    if let Some(place) = state.lanes_layout().pulse_box(&pulses.runs[run], now) {
                        state.pointer = [place.x + place.w * 0.5, place.y + place.h * 0.6];
                    }
                }
                return;
            }
            VisualQaScenario::PulsesFilter => {
                self.set_pulse_branch(Some("feat/canvas-zoom".into()), cx);
                self.pulsations_v4.filter.states.push(State::Failed);
            }
            VisualQaScenario::PulsesSearch => {
                let input = self.ensure_pulse_search(cx);
                input.update(cx, |input, cx| input.set_value("Quartzo", cx));
                self.pulsations_v4.filter.query = "Quartzo".into();
                self.pulsations_v4.settle();
                self.pulsations_v4.search_open = true;
                return;
            }
            VisualQaScenario::PulsesMap | VisualQaScenario::PulsesReplay => {
                if let Some(run) = longest {
                    self.go_in_pulsations(Level::Pulse(id(run)), cx);
                    self.pulsations_v4.settle();
                    if scenario == VisualQaScenario::PulsesReplay {
                        let pulse = &pulses.pulses[pulses.runs[run].pulse];
                        let length = pulse.end.unwrap_or(pulse.start) - pulse.start;
                        self.seek_replay(pulse.start + length * 11 / 20 + MINUTE, cx);
                    }
                }
            }
            VisualQaScenario::PulsesLive => {
                let root = self.pulsations_v4.root_of(WAITING);
                self.go_in_pulsations(Level::Pulse(root.unwrap_or_default()), cx);
            }
            VisualQaScenario::PulsesTrace => {
                self.pulsations_v4.pulse_view = PulseView::Trace;
                if let Some(run) = longest {
                    self.go_in_pulsations(Level::Pulse(id(run)), cx);
                }
            }
            VisualQaScenario::PulsesInside => inside(self, LIVE.into(), SheetTab::History, cx),
            VisualQaScenario::PulsesReview => inside(self, WAITING.into(), SheetTab::Review, cx),
            VisualQaScenario::PulsesReport => {
                if let Some(run) = longest {
                    inside(self, id(run), SheetTab::Report, cx);
                }
            }
            VisualQaScenario::PulsesGrid => {
                self.go_in_pulsations(Level::Grid(IMPLEMENTATION.into()), cx);
            }
            VisualQaScenario::PulsesWeek
            | VisualQaScenario::PulsesLarge
            | VisualQaScenario::PulsesEmpty => {}
            _ => return,
        }
        if let Some(run) = self.pulsations_v4.settle() {
            self.entered_run(&run, cx);
            self.pulsations_v4.settle();
        }
    }

    fn show_visual_qa_scenario(
        &mut self,
        scenario: VisualQaScenario,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let implementation = |model: &mut Self, cx: &mut Context<Self>| {
            model.open_pipeline_in_v4(IMPLEMENTATION.into(), Some(demo::RUN.into()), cx);
        };
        // Which side surfaces start open, as the prototype has them on each screen.
        let (sidebar, panel) = match scenario {
            VisualQaScenario::HomeWide => (false, false),
            VisualQaScenario::ShellLearning
            | VisualQaScenario::Forge(_)
            | VisualQaScenario::HomeQueue
            | VisualQaScenario::HomeQuestion
            | VisualQaScenario::HomeLoop
            | VisualQaScenario::HomeConfirm
            | VisualQaScenario::HomeRule
            | VisualQaScenario::HomePulse
            | VisualQaScenario::HomeSince
            | VisualQaScenario::HomeWeek
            | VisualQaScenario::HomeSystem
            | VisualQaScenario::HomeFilter
            | VisualQaScenario::HomeSearch
            | VisualQaScenario::HomeResolved
            | VisualQaScenario::HomeCalm
            | VisualQaScenario::HomeLarge
            | VisualQaScenario::ShellHome
            | VisualQaScenario::CompanionTab
            | VisualQaScenario::CompanionScope
            | VisualQaScenario::CompanionStart
            | VisualQaScenario::CompanionSearch
            | VisualQaScenario::CompanionAway => (false, true),
            VisualQaScenario::ShellCollapsedPanel
            | VisualQaScenario::PipelinesTerminals
            | VisualQaScenario::PipelinesResources => (true, false),
            VisualQaScenario::LiveIcons
            | VisualQaScenario::LiveIconsAround
            | VisualQaScenario::FontSpecimen
            | VisualQaScenario::QuotaRings => (false, false),
            VisualQaScenario::QuotaCard(_) | VisualQaScenario::RingsDemo => (false, true),
            _ => (true, true),
        };
        self.projects_sidebar.open = sidebar;
        self.set_context_rail_collapsed(!panel, cx);
        match scenario {
            VisualQaScenario::LiveIcons
            | VisualQaScenario::LiveIconsAround
            | VisualQaScenario::FontSpecimen
            | VisualQaScenario::QuotaRings => self.select_view(AppView::Home, cx),
            VisualQaScenario::RingsDemo => {
                self.seed_home_demo(false, cx);
                self.select_view(AppView::Home, cx);
                self.quota.overview = Some(crate::quota_ring::gallery::demo(41.0));
            }
            VisualQaScenario::QuotaCard(card) => {
                self.seed_home_demo(false, cx);
                self.select_view(AppView::Home, cx);
                self.show_quota_card(card, cx);
            }
            VisualQaScenario::ShellOverview => self.select_view(AppView::Pulsations, cx),
            VisualQaScenario::ShellLearning => self.select_view(AppView::Learning, cx),
            VisualQaScenario::CompanionTab
            | VisualQaScenario::CompanionScope
            | VisualQaScenario::CompanionStart
            | VisualQaScenario::CompanionSearch
            | VisualQaScenario::CompanionAway => {
                crate::companion_demo::seed(self, 0, cx);
                if scenario == VisualQaScenario::CompanionTab {
                    // Opened by hand, it leads to the Logs too.
                    self.seed_logs_demo(false, cx);
                }
                // The prototype shows the console folded under the conversation.
                self.agent_dock.mode = Some(crate::agent_dock::DockMode::Strip);
                self.select_view(AppView::Chat, cx);
                match scenario {
                    VisualQaScenario::CompanionScope => {
                        self.companion.panel_tab = crate::companion_hub::CompanionPanelTab::Scope;
                    }
                    VisualQaScenario::CompanionStart => {
                        self.companion.conversations.clear();
                        self.companion.evidence.clear();
                        self.companion.selected = None;
                        self.chat.update(cx, |chat, _| {
                            chat.conversations.clear();
                            chat.elsewhere.clear();
                            chat.messages_by_conversation.clear();
                            chat.active_conversation = None;
                        });
                        self.companion.lay_out();
                    }
                    VisualQaScenario::CompanionSearch => {
                        if let Some(input) = self.companion.search_input.clone() {
                            input.update(cx, |input, cx| input.set_value("Ferro", cx));
                        }
                    }
                    VisualQaScenario::CompanionAway => {
                        crate::companion_demo::float(self, &[crate::companion_demo::FIRST], cx);
                    }
                    _ => {}
                }
            }
            VisualQaScenario::CompanionFloat
            | VisualQaScenario::CompanionBubbles
            | VisualQaScenario::CompanionTwo
            | VisualQaScenario::CompanionMinimized => {
                use crate::companion_demo::{FIRST, SECOND, THIRD};
                crate::companion_demo::seed(self, 0, cx);
                self.select_view(AppView::Agents, cx);
                implementation(self, cx);
                match scenario {
                    VisualQaScenario::CompanionFloat => {
                        crate::companion_demo::float(self, &[FIRST], cx)
                    }
                    VisualQaScenario::CompanionTwo => {
                        crate::companion_demo::float(self, &[FIRST, SECOND, THIRD], cx);
                        crate::companion_demo::pull_out(self, SECOND);
                    }
                    _ => {
                        crate::companion_demo::float(self, &[FIRST, SECOND, THIRD], cx);
                        if scenario == VisualQaScenario::CompanionMinimized {
                            self.companion_dock.collapsed = true;
                        }
                    }
                }
            }
            VisualQaScenario::Settings(_) | VisualQaScenario::SettingsSearch => {
                use crate::settings::SettingsPage;
                crate::companion_demo::seed(self, 0, cx);
                crate::companion_demo::seed_settings(self, cx);
                self.select_view(AppView::Agents, cx);
                let page = match scenario {
                    VisualQaScenario::Settings(page) => page,
                    _ => SettingsPage::General,
                };
                self.open_settings(Some(page), cx);
                if scenario == VisualQaScenario::SettingsSearch {
                    let input = self.settings_modal.search.clone();
                    input.update(cx, |input, cx| input.set_value("quota", cx));
                }
            }
            VisualQaScenario::ShellHome => {
                self.seed_home_demo(false, cx);
                self.home_v4.arrived = None;
                self.select_view(AppView::Home, cx);
            }
            VisualQaScenario::ShellCollapsedPanel => {
                self.shell_motion.entered_from_home = true;
                self.select_view(AppView::Pulsations, cx);
            }
            VisualQaScenario::ShellPalette => {
                self.select_view(AppView::Agents, cx);
                self.open_command_palette(window, cx);
                self.command_palette.input.update(cx, |input, cx| {
                    input.set_value("pipe", cx);
                });
            }
            VisualQaScenario::ShellBranches => {
                self.select_view(AppView::Agents, cx);
                self.toggle_sky_branch_dropdown(cx);
            }
            VisualQaScenario::ShellBranchSwitch => {
                self.select_view(AppView::Agents, cx);
                self.sky.branch_switcher.preview =
                    Some(ikore_core::sky_ui::SkyBranchSwitchPreviewView {
                        source_branch: "main".into(),
                        target_branch: "feat/canvas-zoom".into(),
                        dirty_worktree: true,
                        stash_allowed: true,
                        summary_message: "2 files changed and not committed. Commit them, or keep \
                                          them aside and take them back later."
                            .into(),
                        source_oid: String::new(),
                        target_oid: String::new(),
                        checkout_fingerprint: String::new(),
                        distinct_changed_files: 2,
                        distinct_affected_stars: 0,
                    });
            }
            VisualQaScenario::ShellUsage => {
                self.select_view(AppView::Agents, cx);
                self.open_quota_card(ikore_core::terminals::CliBackend::Claude, cx);
            }
            VisualQaScenario::ShellNotices => {
                self.select_view(AppView::Agents, cx);
                use crate::session::HeaderNoticeKind::{Error, Notice, Warning};
                // The queue learns which project is open before it is told anything.
                self.collect_notifications(cx);
                for (kind, text) in [
                    (Notice, "Commit #56 finished: 3 files on main."),
                    (
                        Warning,
                        "Codex used 82% of its week. New runs wait when it ends.",
                    ),
                    (
                        Error,
                        "Self-improvement #3 stopped: its version still fails the check \
                         sidebar_order.",
                    ),
                ] {
                    self.notifications.queue.push_actionable(kind, text, None);
                }
                self.toggle_notification_history(window, cx);
            }
            VisualQaScenario::Appearance(shot) => self.open_appearance_shot(shot, window, cx),
            VisualQaScenario::PipelinesOverview => self.select_view(AppView::Agents, cx),
            VisualQaScenario::PipelinesProject
            | VisualQaScenario::PulsesProject
            | VisualQaScenario::SettingsProject(_)
            | VisualQaScenario::HomeProject => {}
            VisualQaScenario::Forge(shot) => self.open_forge_shot(shot, cx),
            VisualQaScenario::Logs(shot) => self.open_logs_shot(shot, cx),
            VisualQaScenario::Observatory(shot) => self.open_observatory_shot(shot, cx),
            VisualQaScenario::Workspace(shot) => self.open_workspace_shot(shot, cx),
            VisualQaScenario::Notes(crate::notes_v4::shots::Shot::Real) => {}
            VisualQaScenario::Notes(shot) => self.open_notes_shot(shot, cx),
            VisualQaScenario::HomeQueue
            | VisualQaScenario::HomeQuestion
            | VisualQaScenario::HomeLoop
            | VisualQaScenario::HomeConfirm
            | VisualQaScenario::HomeRule
            | VisualQaScenario::HomePulse
            | VisualQaScenario::HomeSince
            | VisualQaScenario::HomeWeek
            | VisualQaScenario::HomeSystem
            | VisualQaScenario::HomeFilter
            | VisualQaScenario::HomeSearch
            | VisualQaScenario::HomeResolved
            | VisualQaScenario::HomeCalm
            | VisualQaScenario::HomeLarge
            | VisualQaScenario::HomeWide => {
                self.agent_dock.mode = Some(crate::agent_dock::DockMode::Strip);
                self.seed_home_demo(scenario == VisualQaScenario::HomeLarge, cx);
                // The demonstration opens as the app does; a capture is of what stays.
                let demo = std::env::var_os("IKORE_VISUAL_QA_READY_FILE").is_none();
                if !demo {
                    self.home_v4.arrived = None;
                }
                self.select_view(AppView::Home, cx);
            }
            VisualQaScenario::PulsesWeek
            | VisualQaScenario::PulsesDay
            | VisualQaScenario::PulsesHover
            | VisualQaScenario::PulsesFilter
            | VisualQaScenario::PulsesSearch
            | VisualQaScenario::PulsesMap
            | VisualQaScenario::PulsesReplay
            | VisualQaScenario::PulsesLive
            | VisualQaScenario::PulsesTrace
            | VisualQaScenario::PulsesInside
            | VisualQaScenario::PulsesReview
            | VisualQaScenario::PulsesReport
            | VisualQaScenario::PulsesGrid
            | VisualQaScenario::PulsesLarge
            | VisualQaScenario::PulsesEmpty => {
                // The console stays folded, as the prototype has it.
                self.agent_dock.mode = Some(crate::agent_dock::DockMode::Strip);
                self.seed_pulsations_demo(scenario == VisualQaScenario::PulsesLarge, cx);
                if scenario == VisualQaScenario::PulsesEmpty {
                    self.take_pulse_history(Default::default(), cx);
                }
                self.select_view(AppView::Pulsations, cx);
            }
            VisualQaScenario::PipelinesInside | VisualQaScenario::PipelinesFar => {
                self.select_view(AppView::Agents, cx);
                implementation(self, cx);
            }
            VisualQaScenario::PipelinesAgentEditor => {
                self.select_view(AppView::Agents, cx);
                implementation(self, cx);
                self.open_v4_agent_inspector(
                    IMPLEMENTATION.into(),
                    "code".into(),
                    Some(window),
                    cx,
                );
                if let Some(editor) = self.pipelines_v4.instructions_editor.as_mut() {
                    editor.skills_drawer_open = true;
                }
            }
            VisualQaScenario::PipelinesTerminals => {
                self.select_view(AppView::Agents, cx);
                self.select_pipelines_tab(PipelinesTab::Terminals, cx);
            }
            VisualQaScenario::PipelinesResources => {
                self.select_view(AppView::Agents, cx);
                self.select_pipelines_tab(PipelinesTab::Resources, cx);
            }
            VisualQaScenario::PipelinesEditApprove => {
                self.seed_pipelines_demo(true, cx);
                self.pulsations.update(cx, |state, _| {
                    if let Some(run) = state.pulsations.first_mut() {
                        run.status = PulsationStatus::Checkpoint;
                        run.stage = PulsationStage::Code;
                    }
                });
                self.select_view(AppView::Agents, cx);
                implementation(self, cx);
                self.open_staged_edit_approve_v4(cx);
            }
            VisualQaScenario::PipelinesBranch => {
                self.select_view(AppView::Agents, cx);
                self.set_inspected_branch(Some("feat/canvas-zoom".into()), cx);
                implementation(self, cx);
            }
            VisualQaScenario::PipelinesDrawing => {
                self.select_view(AppView::Agents, cx);
                self.canvas.set_active(Some(demo::open_drawing()), cx);
                self.canvas.list_collapsed = true;
                self.open_pipeline_in_v4("drawing:architecture".into(), None, cx);
            }
            VisualQaScenario::PipelinesRunForm => {
                self.select_view(AppView::Agents, cx);
                self.open_pipeline_in_v4("security-review".into(), None, cx);
                self.open_run_form("security-review", cx);
            }
            VisualQaScenario::NeedsReview
            | VisualQaScenario::NeedsQuestion
            | VisualQaScenario::NeedsLoop
            | VisualQaScenario::NeedsConfirm
            | VisualQaScenario::NeedsWrite
            | VisualQaScenario::NeedsArchitecture
            | VisualQaScenario::NeedsEmpty => {
                use crate::needs_you::demo::{BIG, LOOP, QUESTION, SMALL, architecture_items};
                self.select_view(AppView::Agents, cx);
                implementation(self, cx);
                match scenario {
                    VisualQaScenario::NeedsArchitecture => {
                        self.needs_you.seed(architecture_items());
                    }
                    VisualQaScenario::NeedsEmpty => self.needs_you.seed(Vec::new()),
                    _ => {}
                }
                let lit = match scenario {
                    VisualQaScenario::NeedsReview => Some(BIG),
                    VisualQaScenario::NeedsQuestion => Some(QUESTION),
                    VisualQaScenario::NeedsLoop | VisualQaScenario::NeedsConfirm => Some(LOOP),
                    VisualQaScenario::NeedsWrite => Some(SMALL),
                    _ => None,
                };
                self.open_needs_you(lit.map(str::to_owned), cx);
                let slug = match scenario {
                    VisualQaScenario::NeedsConfirm => "stop",
                    VisualQaScenario::NeedsWrite => "adjust",
                    _ => "",
                };
                let choice = self.needs_you.lit_item().and_then(|item| {
                    crate::needs_you::words::choices(item)
                        .into_iter()
                        .find(|choice| choice.slug == slug)
                });
                if let (Some(id), Some(choice)) = (lit, choice) {
                    self.choose_need(id, choice, window, cx);
                }
            }
            VisualQaScenario::Review
            | VisualQaScenario::ReviewNote
            | VisualQaScenario::ReviewLarge
            | VisualQaScenario::ReviewText
            | VisualQaScenario::ReviewClosed => {
                self.select_view(AppView::Agents, cx);
                implementation(self, cx);
                self.open_need_review(crate::needs_you::demo::BIG, cx);
                match scenario {
                    VisualQaScenario::ReviewNote => {
                        if let Some(at) = self.checkpoint_review.as_ref().and_then(|review| {
                            review.rows.iter().rposition(|row| {
                                matches!(row, crate::checkpoint_review::lines::Row::Line(_))
                            })
                        }) {
                            self.note_on_row(at - 1, false, cx);
                        }
                    }
                    VisualQaScenario::ReviewLarge => {
                        if let Some(review) = self.checkpoint_review.as_mut() {
                            review.files[0].body =
                                crate::checkpoint_review::lines::Body::Guarded(Some(4_812));
                        }
                    }
                    VisualQaScenario::ReviewText => {
                        if let Some(review) = self.checkpoint_review.as_mut() {
                            review.files.clear();
                        }
                    }
                    VisualQaScenario::ReviewClosed => {
                        self.needs_you.seed(Vec::new());
                        self.review_follows_the_list(cx);
                    }
                    _ => {}
                }
            }
            VisualQaScenario::Components => self.select_view(AppView::Learning, cx),
            VisualQaScenario::Sounds => {
                self.select_view(AppView::Agents, cx);
                self.open_settings(Some(crate::settings::SettingsPage::General), cx);
                self.open_settings_entry(crate::settings_search::entry_by_id("sounds"), cx);
            }
            VisualQaScenario::PipelinesEmpty => {
                self.select_view(AppView::Agents, cx);
                self.pipelines_v4.tiles.clear();
                self.pipelines_v4.inter_arrows.clear();
            }
        }
        // A capture shows the screen at rest, not halfway through a flight.
        self.pipelines_v4.finish_flight();
    }
}

/// The eight components at 400 px and on a wide page, for the captures only.
pub(crate) fn component_gallery(
    model: &AppModel,
    cx: &mut Context<AppModel>,
) -> Option<gpui::AnyElement> {
    use gpui::{div, prelude::*, px};
    if model.visual_qa.as_ref()?.scenario != VisualQaScenario::Components {
        return None;
    }
    let tree = crate::needs_you::demo::every_component();
    let mut column = |id: &'static str, width: f32| {
        let style = crate::component_tree::TreeStyle {
            id,
            width,
            open: &model.needs_you.unfolded,
            skip_title: false,
            act: std::sync::Arc::new(|_, _, _, _| {}),
        };
        div()
            .w(px(width))
            .flex_shrink_0()
            .child(crate::component_tree::render_tree(&tree, &style, cx))
    };
    let (narrow, wide) = (column("gallery-400", 400.0), column("gallery-wide", 760.0));
    Some(
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme::surface())
            .p(px(28.0))
            .flex()
            .gap(px(48.0))
            .child(narrow)
            .child(wide)
            .into_any_element(),
    )
}

impl AppModel {
    /// The demonstration has no account to read: its Refresh spends 9% of Claude's 5 hours, down
    /// to the end and back to full, so the ring is seen to slide, warn and stop.
    pub(crate) fn refresh_quota_demo(&mut self, cx: &mut Context<Self>) -> bool {
        use ikore_core::terminals::CliBackend::Claude;
        if self.visual_qa.as_ref().map(|qa| qa.scenario) != Some(VisualQaScenario::RingsDemo) {
            return false;
        }
        let left = self
            .quota
            .backend(Claude)
            .and_then(|quota| quota.snapshot.as_ref())
            .and_then(|snapshot| {
                snapshot
                    .windows
                    .iter()
                    .find(|w| w.window_minutes == Some(300))
            })
            .map_or(41.0, ikore_core::quota::QuotaWindow::left_percent);
        let next = if left <= 0.0 {
            100.0
        } else {
            (left - 9.0).max(0.0)
        };
        self.quota.overview = Some(crate::quota_ring::gallery::demo(next));
        cx.notify();
        true
    }

    fn show_quota_card(&mut self, card: QuotaCard, cx: &mut Context<Self>) {
        use crate::quota_ring::gallery::{Example, demo, overview};
        use ikore_core::terminals::CliBackend::{Antigravity, Claude, Codex};
        let claude = |five: f64, resets_in: i64| {
            Example::new(
                Claude,
                "Max",
                &[(10_080, 72.0, 4_560), (300, five, resets_in)],
            )
            .models(&[("Opus", 12.0), ("Sonnet", 80.0)])
        };
        let (seen, backend) = match card {
            QuotaCard::Codex => (demo(41.0), Codex),
            QuotaCard::Claude | QuotaCard::Extra => (demo(41.0), Claude),
            QuotaCard::Antigravity => (demo(41.0), Antigravity),
            QuotaCard::Low => (overview(vec![claude(18.0, 130)]), Claude),
            QuotaCard::Over => (overview(vec![claude(0.0, 130)]), Claude),
            QuotaCard::Turned => (overview(vec![claude(41.0, -4).read_ago(6)]), Claude),
            QuotaCard::Stale => (overview(vec![claude(41.0, 130).read_ago(23)]), Claude),
            QuotaCard::SignedOut => {
                let mut seen = demo(41.0);
                seen.backends[1] =
                    Example::silent(Claude, ikore_core::quota::UnavailableReason::NotSignedIn)
                        .quota();
                (seen, Claude)
            }
            QuotaCard::Notice => (overview(vec![claude(41.0, 130).notice()]), Claude),
        };
        self.quota.overview = Some(seen);
        if card == QuotaCard::Extra {
            self.quota.accounts.insert(Claude, "work".into());
        }
        self.open_quota_card(backend, cx);
    }
}

/// Every situation of a quota ring, for the captures only.
pub(crate) fn ring_gallery(model: &AppModel) -> Option<gpui::AnyElement> {
    (model.visual_qa.as_ref()?.scenario == VisualQaScenario::QuotaRings)
        .then(crate::quota_ring::gallery::sheet)
}

/// The six pairs of typefaces side by side, for the captures only.
pub(crate) fn font_specimen(
    model: &AppModel,
    window: &Window,
    cx: &gpui::App,
) -> Option<gpui::AnyElement> {
    (model.visual_qa.as_ref()?.scenario == VisualQaScenario::FontSpecimen)
        .then(|| crate::appearance::specimen::sheet(window, cx))
}

/// The movement of the live icons, instant by instant, for the captures only.
pub(crate) fn icon_gallery(model: &AppModel, window: &Window) -> Option<gpui::AnyElement> {
    let around = match model.visual_qa.as_ref()?.scenario {
        VisualQaScenario::LiveIcons => false,
        VisualQaScenario::LiveIconsAround => true,
        _ => return None,
    };
    let height = window.viewport_size().height.into();
    Some(crate::live_icon::gallery::sheet(height, around))
}

#[cfg(test)]
mod tests {
    use super::VisualQaScenario;
    use crate::settings::SettingsPage;

    #[test]
    fn the_name_of_a_settings_scenario_opens_the_same_scenario() {
        for page in SettingsPage::ALL {
            for scenario in [
                VisualQaScenario::Settings(page),
                VisualQaScenario::SettingsProject(page),
            ] {
                assert_eq!(VisualQaScenario::parse(&scenario.id()), Some(scenario));
            }
        }
    }
}
