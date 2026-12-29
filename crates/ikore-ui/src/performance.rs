use std::path::PathBuf;
use std::time::Instant;

use gpui::Window;
use serde_json::json;

const DEFAULT_SAMPLES: usize = 140;
const DEFAULT_WARMUP_SAMPLES: usize = 20;
const MAX_SAMPLES: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BenchmarkScenario {
    Idle,
    Closed,
    ThreeStreams,
    /// ADR-040 M8: three CLI runs streaming, the agent dock expanded.
    AgentDock,
    /// Feature 25 M1: the Agents canvas with twenty nodes, one dragged by
    /// script, and three runs streaming.
    AgentsCanvas,
    /// Feature 28 Sublayer 4A (`ADR-039`): single-page shell transitions with
    /// 3 projects / 15 executions alternating state in the Projects sidebar.
    ShellSinglePage,
    /// Feature 28 Sublayer 4B (`ADR-039`): unified Pipelines screen at scale
    /// (15 pipelines / ~120 blocks, thumbnails, overlay arrows, zoom flights).
    PipelinesV4Scale,
    /// A large review and the quick card, over the `Pipelines` screen (`4C`, `OV11`).
    ReviewLargeDiff,
    /// The Companion with 118 conversations of 12 projects and three replies on the way (`4E`).
    CompanionScale,
    /// `Pulsations` with 16 pipelines and about 600 runs (`4D2`): the pointer with its cascade,
    /// the time, the map and the replay.
    PulsationsScale,
    /// The Home with 12 projects and their waits (`4D5a`): the arrival, the pointer over the
    /// pulses, answers one after the other, the filter and the charts.
    HomeScale,
    /// The Forge with 63 features and 433 tasks (`4D5b`): the board and a card that is dragged,
    /// the tasks, the map, a journey and the page of a break.
    ForgeScale,
    /// The Logs with 793 runs, 5,660 events and an output past five thousand lines (`4D3`): the
    /// explorer, the histogram, a run, the tape, the replay and the whole output.
    LogsScale,
    /// The Observatory with 10,000 notes (`4D1`): the Sky under the wheel and the pointer, notes
    /// that open and close, an execution, the search, another branch and another project.
    ObservatoryScale,
    /// The Workspace with more than 12,000 files (`4D4`): the tree, a source of 20,000 lines, the
    /// search, tabs, a page, an agent writing, another branch and the changes.
    WorkspaceScale,
    /// Notes with twelve projects and about 170 notes (`4D6`): the wall, the filters, a note that
    /// grows into its page, "Review new", the search, a capture, the voice and the panel.
    NotesScale,
    /// The rail and the quota rings under a pointer that never rests (`4F`).
    RailLive,
    /// Profiles tried one after the other in Settings (`4G`), and saved and shown over the
    /// Companion at scale.
    AppearancePreview,
    AppearanceApply,
}
impl BenchmarkScenario {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "idle" => Some(Self::Idle),
            "dock-closed" => Some(Self::Closed),
            "dock-three-streams" => Some(Self::ThreeStreams),
            "agent-dock-streams" => Some(Self::AgentDock),
            "agents-canvas-physics" => Some(Self::AgentsCanvas),
            "shell-single-page" => Some(Self::ShellSinglePage),
            "pipelines-v4-scale" => Some(Self::PipelinesV4Scale),
            "review-large-diff" => Some(Self::ReviewLargeDiff),
            "companion-scale" => Some(Self::CompanionScale),
            "pulsations-scale" => Some(Self::PulsationsScale),
            "home-scale" => Some(Self::HomeScale),
            "forge-scale" => Some(Self::ForgeScale),
            "logs-scale" => Some(Self::LogsScale),
            "observatory-scale" => Some(Self::ObservatoryScale),
            "workspace-scale" => Some(Self::WorkspaceScale),
            "notes-scale" => Some(Self::NotesScale),
            "rail-live" => Some(Self::RailLive),
            "appearance-preview" => Some(Self::AppearancePreview),
            "appearance-apply" => Some(Self::AppearanceApply),
            _ => None,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Closed => "dock-closed",
            Self::ThreeStreams => "dock-three-streams",
            Self::AgentDock => "agent-dock-streams",
            Self::AgentsCanvas => "agents-canvas-physics",
            Self::ShellSinglePage => "shell-single-page",
            Self::PipelinesV4Scale => "pipelines-v4-scale",
            Self::ReviewLargeDiff => "review-large-diff",
            Self::CompanionScale => "companion-scale",
            Self::PulsationsScale => "pulsations-scale",
            Self::HomeScale => "home-scale",
            Self::ForgeScale => "forge-scale",
            Self::LogsScale => "logs-scale",
            Self::ObservatoryScale => "observatory-scale",
            Self::WorkspaceScale => "workspace-scale",
            Self::NotesScale => "notes-scale",
            Self::RailLive => "rail-live",
            Self::AppearancePreview => "appearance-preview",
            Self::AppearanceApply => "appearance-apply",
        }
    }

    /// A workload updates three streams on every frame.
    fn streams(self) -> bool {
        matches!(
            self,
            Self::ThreeStreams
                | Self::AgentDock
                | Self::AgentsCanvas
                | Self::ShellSinglePage
                | Self::PipelinesV4Scale
                | Self::ReviewLargeDiff
                | Self::CompanionScale
                | Self::PulsationsScale
                | Self::HomeScale
                | Self::ForgeScale
                | Self::LogsScale
                | Self::ObservatoryScale
                | Self::WorkspaceScale
                | Self::NotesScale
                | Self::RailLive
                | Self::AppearancePreview
                | Self::AppearanceApply
        )
    }
}

fn frames_asked() -> (u64, u64) {
    (
        crate::animated_icon::frames_asked(),
        crate::quota_ring::frames_asked(),
    )
}

pub(crate) struct FrameLatencyProbe {
    output_path: PathBuf,
    samples: usize,
    warmup_samples: usize,
    observed_frames: usize,
    last_frame_at: Option<Instant>,
    frame_intervals_ms: Vec<f64>,
    scenario: BenchmarkScenario,
    fixture_frames: u64,
    fixture_updates: u64,
    /// Frames the icons and the rings had asked for when the warm-up ended.
    asked_before: (u64, u64),
    /// The core of the app, put aside by a scenario it would answer with real data.
    core: Option<std::sync::Arc<ikore_core::AppCore>>,
    /// When a profile was chosen, and how long each choice took to be on screen (`4G`).
    choice_since: Option<Instant>,
    choices_ms: Vec<f64>,
    /// The change of the app that brought the choice being measured.
    pub(crate) choice_generation: Option<u64>,
    /// The one there was before it.
    pub(crate) choice_from: u64,
}

impl FrameLatencyProbe {
    fn from_environment() -> Option<Self> {
        let output_path =
            ikore_contracts::var_os_with_legacy("BENCHMARK_UI_REPORT").map(PathBuf::from)?;
        let scenario = BenchmarkScenario::parse(
            &ikore_contracts::var_with_legacy("BENCHMARK_UI_SCENARIO")
                .unwrap_or_else(|_| "idle".into()),
        )?;
        let samples = environment_count("BENCHMARK_UI_SAMPLES", DEFAULT_SAMPLES);
        let warmup_samples = environment_count("BENCHMARK_UI_WARMUP", DEFAULT_WARMUP_SAMPLES)
            .min(samples.saturating_sub(1));
        write_report(
            &output_path,
            &json!({
                "schemaVersion": 1,
                "status": "configured",
                "samples": samples,
                "warmupSamples": warmup_samples,
            }),
        );
        Some(Self {
            output_path,
            samples,
            warmup_samples,
            observed_frames: 0,
            last_frame_at: None,
            frame_intervals_ms: Vec::with_capacity(samples - warmup_samples),
            scenario,
            fixture_frames: 0,
            fixture_updates: 0,
            asked_before: (0, 0),
            core: None,
            choice_since: None,
            choices_ms: Vec::new(),
            choice_generation: None,
            choice_from: 0,
        })
    }

    pub(crate) fn observe_render(&mut self, window: &Window) -> bool {
        let now = Instant::now();
        if let Some(previous) = self.last_frame_at.replace(now) {
            if self.observed_frames >= self.warmup_samples {
                self.frame_intervals_ms
                    .push((now - previous).as_secs_f64() * 1_000.0);
            } else {
                self.asked_before = frames_asked();
            }
            self.observed_frames += 1;
        } else {
            write_report(
                &self.output_path,
                &json!({
                    "schemaVersion": 1,
                    "status": "measuring",
                    "samples": self.samples,
                    "warmupSamples": self.warmup_samples,
                }),
            );
        }

        if self.observed_frames < self.samples {
            window.request_animation_frame();
            return false;
        }

        self.frame_intervals_ms.sort_by(f64::total_cmp);
        let (icon_frames, ring_frames) = frames_asked();
        let p95_ms = percentile(&self.frame_intervals_ms, 0.95);
        let p99_ms = percentile(&self.frame_intervals_ms, 0.99);
        let choices = self.choices();
        let fixture_ready = !self.scenario.streams()
            || (self.fixture_frames > self.warmup_samples as u64
                && self.fixture_updates == self.fixture_frames * 3);
        write_report(
            &self.output_path,
            &json!({
                "schemaVersion": 1,
                "status": "completed",
                "metric": "gpui_animation_frame_callback_interval_ms",
                "scope": "Interval between GPUI render callbacks; compositor presentation is not observed directly",
                "scenario": self.scenario.label(),
                "profile": crate::appearance::profiles::active().profile.id(),
                "streamingFixture": self.scenario.streams(),
                "fixtureFrames": self.fixture_frames,
                "updatedConversations": self.fixture_updates,
                "fixtureReady": fixture_ready,
                "viewportWidth": f32::from(window.viewport_size().width),
                "viewportHeight": f32::from(window.viewport_size().height),
                "samples": self.frame_intervals_ms.len(),
                "warmupSamples": self.warmup_samples,
                // Frames asked by the icons and by the rings after the warm-up: none in the idle app.
                "iconFramesAsked": icon_frames - self.asked_before.0,
                "ringFramesAsked": ring_frames - self.asked_before.1,
                "p95Ms": p95_ms,
                "p99Ms": p99_ms,
                "p50Ms": percentile(&self.frame_intervals_ms, 0.5),
                // The P95 is judged against the idle app by `benchmark-ui-latency.ps1`.
                "thresholds": { "p99Ms": 16.67 },
                "passed": fixture_ready && p99_ms <= 16.67 && choices["passed"] != json!(false),
                "choices": choices,
                "rawMs": self.frame_intervals_ms,
            }),
        );
        true
    }

    /// The workload drives the agent dock rather than the Companion.
    pub(crate) fn drives_agent_dock(&self) -> bool {
        self.scenario == BenchmarkScenario::AgentDock
    }

    /// The workload drives the Agents canvas (feature 25, M1).
    pub(crate) fn drives_agents_canvas(&self) -> bool {
        self.scenario == BenchmarkScenario::AgentsCanvas
    }

    /// The workload drives the v4 single-page shell + 3 projects / 15 executions (`4A`).
    pub(crate) fn drives_shell_single_page(&self) -> bool {
        self.scenario == BenchmarkScenario::ShellSinglePage
    }

    /// The workload drives the v4 Pipelines screen at 15 pipelines / 120 blocks (`4B`).
    pub(crate) fn drives_review(&self) -> bool {
        self.scenario == BenchmarkScenario::ReviewLargeDiff
    }

    /// The workload drives the Companion tab and its floating windows (`4E`).
    pub(crate) fn drives_companion(&self) -> bool {
        self.scenario == BenchmarkScenario::CompanionScale
    }

    /// The workload drives the `Pulsations` screen (`4D2`).
    pub(crate) fn drives_pulsations(&self) -> bool {
        self.scenario == BenchmarkScenario::PulsationsScale
    }

    /// The workload drives the Logs (`4D3`).
    pub(crate) fn drives_logs(&self) -> bool {
        self.scenario == BenchmarkScenario::LogsScale
    }

    /// The workload drives the Observatory (`4D1`).
    pub(crate) fn drives_observatory(&self) -> bool {
        self.scenario == BenchmarkScenario::ObservatoryScale
    }

    /// The workload drives the Workspace (`4D4`).
    pub(crate) fn drives_workspace(&self) -> bool {
        self.scenario == BenchmarkScenario::WorkspaceScale
    }

    /// The workload drives Notes (`4D6`).
    pub(crate) fn drives_notes(&self) -> bool {
        self.scenario == BenchmarkScenario::NotesScale
    }

    /// The workload drives the rail and the rings (`4F`).
    pub(crate) fn drives_rail(&self) -> bool {
        self.scenario == BenchmarkScenario::RailLive
    }

    /// The workload tries the profiles in Settings (`4G`).
    pub(crate) fn drives_preview(&self) -> bool {
        self.scenario == BenchmarkScenario::AppearancePreview
    }

    /// The workload saves and shows the profiles (`4G`).
    pub(crate) fn drives_apply(&self) -> bool {
        self.scenario == BenchmarkScenario::AppearanceApply
    }

    pub(crate) fn choice_made(&mut self) {
        self.choice_since = Some(Instant::now());
    }

    pub(crate) fn choice_pending(&self) -> bool {
        self.choice_since.is_some()
    }

    /// Nothing came of it: it is not a measure.
    pub(crate) fn choice_dropped(&mut self) {
        self.choice_since = None;
    }

    pub(crate) fn choice_shown(&mut self) {
        if let Some(since) = self.choice_since.take() {
            self.choices_ms
                .push(since.elapsed().as_secs_f64() * 1_000.0);
        }
    }

    /// From a choice to the frame after the one that drew it. The first is apart: its letters
    /// are measured for the first time. The limits are those of `P11`.
    fn choices(&self) -> serde_json::Value {
        let limit = match self.scenario {
            BenchmarkScenario::AppearancePreview => 100.0,
            BenchmarkScenario::AppearanceApply => 250.0,
            _ => return serde_json::Value::Null,
        };
        let (first, warm) = match self.choices_ms.split_first() {
            Some((first, warm)) => (Some(*first), warm),
            None => (None, &[][..]),
        };
        let mut sorted = warm.to_vec();
        sorted.sort_by(f64::total_cmp);
        let p95 = percentile(&sorted, 0.95);
        json!({
            "count": sorted.len(),
            "firstMs": first,
            "p50Ms": percentile(&sorted, 0.5),
            "p95Ms": p95,
            "p99Ms": percentile(&sorted, 0.99),
            "limitP95Ms": limit,
            "passed": !sorted.is_empty() && p95 <= limit,
            "rawMs": warm,
        })
    }

    /// The workload drives the Forge (`4D5b`).
    pub(crate) fn drives_forge(&self) -> bool {
        self.scenario == BenchmarkScenario::ForgeScale
    }

    /// The workload drives the Home (`4D5a`).
    pub(crate) fn drives_home(&self) -> bool {
        self.scenario == BenchmarkScenario::HomeScale
    }

    pub(crate) fn drives_pipelines_v4_scale(&self) -> bool {
        self.scenario == BenchmarkScenario::PipelinesV4Scale
    }

    pub(crate) fn fixture_frame(&mut self) -> Option<u64> {
        if !self.scenario.streams() {
            return None;
        }
        let frame = self.fixture_frames;
        self.fixture_frames = self.fixture_frames.saturating_add(1);
        Some(frame)
    }

    pub(crate) fn keep_core(&mut self, core: Option<std::sync::Arc<ikore_core::AppCore>>) {
        self.core = core;
    }

    pub(crate) fn record_fixture_updates(&mut self, updates: usize) {
        self.fixture_updates = self.fixture_updates.saturating_add(updates as u64);
    }
}

/// In-memory only: no provider, repository or credentials are touched by this workload.
pub(crate) fn apply_streaming_fixture(
    model: &mut crate::AppModel,
    frame: u64,
    cx: &mut gpui::Context<crate::AppModel>,
) -> usize {
    use ikore_core::chat_service::{
        ChatConversation, ChatMessage, ChatTransportKind, GetChatConversationResponse,
    };
    use ikore_core::terminals::CliModelSelectionSource;
    if frame == 0 {
        model.companion_dock.prepare_benchmark();
        model.chat.update(cx, |chat, _| {
            chat.project_id = Some("benchmark-project".into());
            for index in 0..3 {
                let id = format!("benchmark-chat-{index}");
                chat.store_conversation_snapshot(GetChatConversationResponse {
                    conversation: ChatConversation {
                        id: id.clone(),
                        project_id: "benchmark-project".into(),
                        connection_id: None,
                        provider_id: "fixture".into(),
                        model_id: "offline-fixture".into(),
                        transport: ChatTransportKind::Api,
                        cli_backend: None,
                        model_profile: None,
                        model_source: CliModelSelectionSource::Default,
                        title: format!("Streaming fixture {}", index + 1),
                        connection_available: false,
                        created_at: "2026-11-07T00:00:00Z".into(),
                        updated_at: "2026-11-07T00:00:00Z".into(),
                    },
                    messages: vec![ChatMessage {
                        id: format!("benchmark-message-{index}"),
                        conversation_id: id.clone(),
                        ordinal: 0,
                        role: "assistant".into(),
                        content: String::new(),
                        status: "streaming".into(),
                        execution_id: None,
                        generation_id: None,
                        last_sequence: 0,
                        input_tokens: None,
                        output_tokens: None,
                        estimated_cost_usd: None,
                        error_code: None,
                        error_message: None,
                        target_label: None,
                        model_evidence: None,
                        created_at: "2026-11-07T00:00:00Z".into(),
                        updated_at: "2026-11-07T00:00:00Z".into(),
                    }],
                    tool_calls: Vec::new(),
                });
            }
        });
        for index in 0..3 {
            model.ensure_chat_composer(&format!("benchmark-chat-{index}"), cx);
        }
    }
    model.chat.update(cx, |chat, _| {
        let mut updated = 0;
        for index in 0..3 {
            if let Some(message) = chat
                .messages_by_conversation
                .get_mut(&format!("benchmark-chat-{index}"))
                .and_then(|messages| messages.first_mut())
            {
                message.content.push_str(&format!(
                    "\n\n**Update** {index}: UTF-8 → `code` sample {frame}"
                ));
                updated += 1;
            }
        }
        updated
    })
}

pub(crate) fn start_probe() -> Option<FrameLatencyProbe> {
    FrameLatencyProbe::from_environment()
}

fn environment_count(suffix: &str, default: usize) -> usize {
    ikore_contracts::var_with_legacy(suffix)
        .ok()
        .as_deref()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
        .min(MAX_SAMPLES)
}

fn percentile(sorted: &[f64], quantile: f64) -> f64 {
    if sorted.is_empty() {
        return f64::INFINITY;
    }
    let rank = (quantile * sorted.len() as f64).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

fn write_report(path: &std::path::Path, report: &serde_json::Value) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, serde_json::to_vec_pretty(report).unwrap_or_default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext;

    #[test]
    fn percentile_uses_nearest_rank_without_interpolation() {
        let values = (1..=100).map(f64::from).collect::<Vec<_>>();
        assert_eq!(percentile(&values, 0.95), 95.0);
        assert_eq!(percentile(&values, 0.99), 99.0);
        assert!(percentile(&[], 0.95).is_infinite());
    }

    #[test]
    fn benchmark_scenarios_are_explicit_and_bounded() {
        assert_eq!(
            BenchmarkScenario::parse("dock-three-streams"),
            Some(BenchmarkScenario::ThreeStreams)
        );
        assert_eq!(
            BenchmarkScenario::parse("dock-closed"),
            Some(BenchmarkScenario::Closed)
        );
        assert_eq!(
            BenchmarkScenario::parse("agent-dock-streams"),
            Some(BenchmarkScenario::AgentDock)
        );
        assert!(BenchmarkScenario::AgentDock.streams());
        assert_eq!(
            BenchmarkScenario::parse("agents-canvas-physics"),
            Some(BenchmarkScenario::AgentsCanvas)
        );
        assert!(BenchmarkScenario::AgentsCanvas.streams());
        assert_eq!(
            BenchmarkScenario::parse("shell-single-page"),
            Some(BenchmarkScenario::ShellSinglePage)
        );
        assert!(BenchmarkScenario::ShellSinglePage.streams());
        assert!(!BenchmarkScenario::Closed.streams());
        assert_eq!(BenchmarkScenario::parse("arbitrary"), None);
    }

    /// ADR-040 M8: the agent dock workload opens the dock on three running
    /// stages and feeds each run an event and a pulse per frame.
    #[gpui::test]
    fn agent_dock_fixture_streams_three_runs_without_a_backend(cx: &mut gpui::TestAppContext) {
        let model = cx.new(crate::AppModel::new_for_test);
        model.update(cx, |model, cx| {
            assert_eq!(crate::performance_agent_dock::apply(model, 0, cx), 3);
            assert_eq!(crate::performance_agent_dock::apply(model, 1, cx), 3);
            assert_eq!(
                model.agent_dock.mode,
                Some(crate::agent_dock::DockMode::Expanded)
            );
            let agents = model.agents.read(cx);
            for role in ["backend_agent", "test_agent", "task_specifier"] {
                let run = format!("benchmark-run-{role}");
                assert_eq!(agents.events_by_run.get(&run).map(Vec::len), Some(2));
                assert!(agents.live.get(&run).is_some());
            }
        });
    }

    /// Feature 25 M1: the canvas workload shows twenty nodes on the Agents
    /// page, streams three runs and keeps a node moving.
    #[gpui::test]
    fn agents_canvas_fixture_streams_three_runs_and_drags_a_node(cx: &mut gpui::TestAppContext) {
        let model = cx.new(crate::AppModel::new_for_test);
        model.update(cx, |model, cx| {
            assert_eq!(crate::performance_agents_canvas::apply(model, 0, cx), 3);
            assert_eq!(crate::performance_agents_canvas::apply(model, 1, cx), 3);
            assert_eq!(model.active_view(), crate::app_model::AppView::Agents);
            let agents = model.agents.read(cx);
            let snapshot = agents.snapshot.as_ref().unwrap();
            assert_eq!(snapshot.agents.len() + snapshot.free_form_slots.len(), 20);
            for role in ["backend_agent", "test_agent", "task_specifier"] {
                let run = format!("benchmark-run-{role}");
                assert_eq!(agents.events_by_run.get(&run).map(Vec::len), Some(2));
            }
        });
    }

    #[gpui::test]
    fn streaming_fixture_updates_three_conversations_without_a_backend(
        cx: &mut gpui::TestAppContext,
    ) {
        let model = cx.new(crate::AppModel::new_for_test);
        model.update(cx, |model, cx| {
            apply_streaming_fixture(model, 0, cx);
            assert_eq!(model.chat.read(cx).conversations.len(), 3);
            apply_streaming_fixture(model, 1, cx);
            for index in 0..3 {
                assert!(
                    model
                        .chat
                        .read(cx)
                        .messages_for(&format!("benchmark-chat-{index}"))[0]
                        .content
                        .ends_with("sample 1")
                );
            }
            assert!(model.core.is_none());
        });
    }
}
