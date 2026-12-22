//! Env-gated offline visual QA & isolated demo fixture driver (`F28-C4-D01`, `01-4A` §5).
//!
//! Activated exclusively via environment variables (`IKORE_VISUAL_QA_SCENARIO` or
//! `IKORE_DEMO_FIXTURE`). Adds zero demo buttons to the product UI (`4.6.1`), makes zero real
//! model calls, touches zero real credentials, and lets `scripts/capture-ui-visual.ps1` capture
//! deterministic GPUI frames across all four quadrants (`Dark`/`Light` × `Normal`/`Reduced`).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{Context, Window};
use ikore_core::persistence_service::{
    HitlCheckpoint, Project, ProjectSessions, Pulsation, PulsationStage, PulsationStatus,
    SessionEntry, SessionKind, SessionState,
};
use serde_json::json;

use crate::app_model::{AppModel, AppView};
use crate::motion;
use crate::projects_sidebar::SidebarBranchEntry;
use crate::theme::{self, ThemeMode};
use crate::work_panel::AgentInspectorTab;

const SETTLE_FRAMES: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::enum_variant_names)]
pub(crate) enum VisualQaScenario {
    ShellOverview,
    ShellLearning,
    ShellPalette,
    ShellCollapsedPanel,
    ShellHome,
    PipelinesOverview,
    PipelinesInside,
    PipelinesAgentEditor,
    PipelinesTerminals,
    PipelinesResources,
}

impl VisualQaScenario {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "4a-shell" | "4a-overview" | "demo-4a" | "1" | "true" => Some(Self::ShellOverview),
            "4a-learning" | "4a-shell-learning" => Some(Self::ShellLearning),
            "4a-palette" | "4a-shell-palette" => Some(Self::ShellPalette),
            "4a-collapsed" | "4a-shell-collapsed" => Some(Self::ShellCollapsedPanel),
            "4a-home" | "4a-shell-home" => Some(Self::ShellHome),
            "4b-overview" | "demo-4b" => Some(Self::PipelinesOverview),
            "4b-inside" => Some(Self::PipelinesInside),
            "4b-agent-editor" => Some(Self::PipelinesAgentEditor),
            "4b-terminals" => Some(Self::PipelinesTerminals),
            "4b-resources" => Some(Self::PipelinesResources),
            _ => None,
        }
    }

    pub(crate) const fn id(self) -> &'static str {
        match self {
            Self::ShellOverview => "4a-shell",
            Self::ShellLearning => "4a-learning",
            Self::ShellPalette => "4a-palette",
            Self::ShellCollapsedPanel => "4a-collapsed",
            Self::ShellHome => "4a-home",
            Self::PipelinesOverview => "4b-overview",
            Self::PipelinesInside => "4b-inside",
            Self::PipelinesAgentEditor => "4b-agent-editor",
            Self::PipelinesTerminals => "4b-terminals",
            Self::PipelinesResources => "4b-resources",
        }
    }
}

pub(crate) struct VisualQaSession {
    pub(crate) scenario: VisualQaScenario,
    pub(crate) theme_override: Option<ThemeMode>,
    pub(crate) reduced_motion_override: Option<bool>,
    ready_file: Option<PathBuf>,
    exit_after: Option<Duration>,
    applied: bool,
    settled_frames: u32,
    ready_written: bool,
    started_at: Instant,
}

impl VisualQaSession {
    pub(crate) fn from_environment() -> Option<Self> {
        let raw = std::env::var("IKORE_VISUAL_QA_SCENARIO")
            .ok()
            .or_else(|| std::env::var("IKORE_DEMO_FIXTURE").ok())?;
        let scenario = VisualQaScenario::parse(&raw)?;
        let theme_override = std::env::var("IKORE_VISUAL_QA_THEME")
            .ok()
            .and_then(|v| ThemeMode::from_id(&v));
        let reduced_motion_override = std::env::var("IKORE_VISUAL_QA_REDUCED_MOTION")
            .ok()
            .and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "on" | "reduced" => Some(true),
                "0" | "false" | "off" | "normal" => Some(false),
                _ => None,
            });
        let ready_file = std::env::var_os("IKORE_VISUAL_QA_READY_FILE").map(PathBuf::from);
        let exit_after = std::env::var("IKORE_VISUAL_QA_EXIT_AFTER_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|ms| *ms >= 500)
            .map(Duration::from_millis);
        Some(Self {
            scenario,
            theme_override,
            reduced_motion_override,
            ready_file,
            exit_after,
            applied: false,
            settled_frames: 0,
            ready_written: false,
            started_at: Instant::now(),
        })
    }

    /// Reads optional `IKORE_VISUAL_QA_WINDOW_SIZE` (`WxH`) before creating the window.
    pub(crate) fn window_size_from_env() -> Option<(f32, f32)> {
        let raw = std::env::var("IKORE_VISUAL_QA_WINDOW_SIZE").ok()?;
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

/// Deterministic offline dataset representing three realistic projects, branches, and executions
/// across all v4 sidebar states (`NeedsYou`, `Failed`, `Running`, `WaitingQuota`, `Cancelled`, `Completed`).
pub(crate) fn sample_projects() -> (Vec<ProjectSessions>, Vec<(String, Vec<SidebarBranchEntry>)>) {
    let projects = vec![
        ProjectSessions {
            project: Project {
                id: "proj-ikore".into(),
                name: "ikore-desktop".into(),
                workspace_path: "C:/offline-fixture/ikore-desktop".into(),
                is_archived: false,
                created_at: "2026-12-01T10:00:00Z".into(),
                updated_at: "2026-12-21T11:50:00Z".into(),
                last_opened_at: Some("2026-12-21T11:50:00Z".into()),
            },
            state: SessionState::Waiting,
            sessions: vec![
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-43".into(),
                    title: "Auth token refresh #43".into(),
                    detail: "review".into(),
                    state: SessionState::Waiting,
                    pinned: true,
                    updated_at: "2m ago".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-42".into(),
                    title: "Pipeline zoom flight #42".into(),
                    detail: "code".into(),
                    state: SessionState::Running,
                    pinned: false,
                    updated_at: "12m".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-41".into(),
                    title: "YAML strict validator #41".into(),
                    detail: "test".into(),
                    state: SessionState::Failed,
                    pinned: false,
                    updated_at: "18m ago".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-40".into(),
                    title: "Theme token sweep #40".into(),
                    detail: "waiting quota".into(),
                    state: SessionState::Waiting,
                    pinned: false,
                    updated_at: "24m ago".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-39".into(),
                    title: "Legacy strip cleanup #39".into(),
                    detail: "cancelled".into(),
                    state: SessionState::Done,
                    pinned: false,
                    updated_at: "1h ago".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-38".into(),
                    title: "Unified vector icon set #38".into(),
                    detail: "done".into(),
                    state: SessionState::Done,
                    pinned: false,
                    updated_at: "3h ago".into(),
                },
            ],
        },
        ProjectSessions {
            project: Project {
                id: "proj-payments".into(),
                name: "payments-api".into(),
                workspace_path: "C:/offline-fixture/payments-api".into(),
                is_archived: false,
                created_at: "2026-11-20T09:00:00Z".into(),
                updated_at: "2026-12-21T10:15:00Z".into(),
                last_opened_at: None,
            },
            state: SessionState::Running,
            sessions: vec![
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-pay-14".into(),
                    title: "Webhook idempotency #14".into(),
                    detail: "test".into(),
                    state: SessionState::Running,
                    pinned: false,
                    updated_at: "7m".into(),
                },
                SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: "exec-pay-13".into(),
                    title: "Ledger export #13".into(),
                    detail: "done".into(),
                    state: SessionState::Done,
                    pinned: false,
                    updated_at: "5h ago".into(),
                },
            ],
        },
        ProjectSessions {
            project: Project {
                id: "proj-docs".into(),
                name: "docs-portal".into(),
                workspace_path: "C:/offline-fixture/docs-portal".into(),
                is_archived: false,
                created_at: "2026-10-11T08:00:00Z".into(),
                updated_at: "2026-12-20T18:40:00Z".into(),
                last_opened_at: None,
            },
            state: SessionState::Done,
            sessions: vec![SessionEntry {
                kind: SessionKind::Pulsation,
                id: "exec-docs-7".into(),
                title: "API changelog refresh #7".into(),
                detail: "done".into(),
                state: SessionState::Done,
                pinned: false,
                updated_at: "1d ago".into(),
            }],
        },
    ];

    let branches = vec![
        (
            "proj-ikore".into(),
            vec![
                SidebarBranchEntry {
                    name: "feat/f28-shell".into(),
                    active: true,
                    execution_ids: vec![
                        "exec-43".into(),
                        "exec-42".into(),
                        "exec-41".into(),
                        "exec-40".into(),
                        "exec-39".into(),
                    ],
                },
                SidebarBranchEntry {
                    name: "main".into(),
                    active: false,
                    execution_ids: vec!["exec-38".into()],
                },
            ],
        ),
        (
            "proj-payments".into(),
            vec![SidebarBranchEntry {
                name: "main".into(),
                active: true,
                execution_ids: vec!["exec-pay-14".into(), "exec-pay-13".into()],
            }],
        ),
        (
            "proj-docs".into(),
            vec![SidebarBranchEntry {
                name: "main".into(),
                active: true,
                execution_ids: vec!["exec-docs-7".into()],
            }],
        ),
    ];

    (projects, branches)
}

pub(crate) fn seed_offline_shell_fixture(model: &mut AppModel, cx: &mut Context<AppModel>) {
    let (projects, branches) = sample_projects();
    model.projects_sidebar.projects = projects;
    model.projects_sidebar.branches_by_project = branches.into_iter().collect();
    model.projects_sidebar.open = true;

    model.workspace.update(cx, |ws, _| {
        ws.project_id = Some("proj-ikore".into());
        ws.root_path = Some("C:/offline-fixture/ikore-desktop".into());
    });

    model.pulsations.update(cx, |p, _| {
        p.project_id = Some("proj-ikore".into());
        p.pulsations = vec![
            Pulsation {
                terminal_reason: None,
                id: "exec-43".into(),
                project_id: "proj-ikore".into(),
                feature_name: "Auth token refresh #43".into(),
                status: PulsationStatus::Checkpoint,
                stage: PulsationStage::Test,
                created_at: "2026-12-21T11:30:00Z".into(),
                updated_at: "2026-12-21T11:52:00Z".into(),
            },
            Pulsation {
                terminal_reason: None,
                id: "exec-42".into(),
                project_id: "proj-ikore".into(),
                feature_name: "Pipeline zoom flight #42".into(),
                status: PulsationStatus::Running,
                stage: PulsationStage::Code,
                created_at: "2026-12-21T11:40:00Z".into(),
                updated_at: "2026-12-21T11:52:00Z".into(),
            },
            Pulsation {
                terminal_reason: Some("Verification rejected".into()),
                id: "exec-41".into(),
                project_id: "proj-ikore".into(),
                feature_name: "YAML strict validator #41".into(),
                status: PulsationStatus::Failed,
                stage: PulsationStage::Test,
                created_at: "2026-12-21T11:10:00Z".into(),
                updated_at: "2026-12-21T11:34:00Z".into(),
            },
            Pulsation {
                terminal_reason: Some("Cancelled by user".into()),
                id: "exec-39".into(),
                project_id: "proj-ikore".into(),
                feature_name: "Legacy strip cleanup #39".into(),
                status: PulsationStatus::Idle,
                stage: PulsationStage::Code,
                created_at: "2026-12-21T10:15:00Z".into(),
                updated_at: "2026-12-21T10:50:00Z".into(),
            },
            Pulsation {
                terminal_reason: None,
                id: "exec-38".into(),
                project_id: "proj-ikore".into(),
                feature_name: "Unified vector icon set #38".into(),
                status: PulsationStatus::Done,
                stage: PulsationStage::Integrator,
                created_at: "2026-12-21T08:00:00Z".into(),
                updated_at: "2026-12-21T08:50:00Z".into(),
            },
        ];
        p.active_pulsation_id = Some("exec-43".into());
        p.awaiting_hitl = 1;
        p.awaiting_failure = 1;
        p.running_jobs = 1;
        p.hitl_checkpoints = vec![HitlCheckpoint {
            pulsation_id: "exec-43".into(),
            checkpoint_id: "cp-43-test".into(),
            state_version: 4,
        }];
    });

    model.work_panel.open_agent_tab(AgentInspectorTab {
        key: "agent-architect".into(),
        label: "Architect".into(),
        role: "Architect".into(),
        status: "Ready".into(),
        model: "local-fixture".into(),
        summary: "Offline visual QA fixture agent tab (N174 accumulable tabs).".into(),
    });
    model.work_panel.tab = crate::work_panel::WorkPanelTab::Execution;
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

        if !qa.applied {
            let scenario = qa.scenario;
            let theme_override = qa.theme_override;
            let rm_override = qa.reduced_motion_override;
            qa.applied = true;

            if let Some(mode) = theme_override {
                self.theme_mode = mode;
                theme::set_mode(mode);
                crate::title_bar::paint(window);
            }
            if let Some(rm) = rm_override {
                self.app_reduced_motion = rm;
                motion::set_qa_motion_override(Some(rm));
            }

            seed_offline_shell_fixture(self, cx);

            match scenario {
                VisualQaScenario::ShellOverview => {
                    self.projects_sidebar.open = true;
                    self.set_context_rail_collapsed(false, cx);
                    self.select_view(AppView::Pulsations, cx);
                }
                VisualQaScenario::ShellLearning => {
                    self.projects_sidebar.open = false;
                    self.set_context_rail_collapsed(false, cx);
                    self.select_view(AppView::Learning, cx);
                }
                VisualQaScenario::ShellPalette => {
                    self.projects_sidebar.open = true;
                    self.set_context_rail_collapsed(false, cx);
                    self.select_view(AppView::Agents, cx);
                    self.open_command_palette(window, cx);
                    self.command_palette.input.update(cx, |input, cx| {
                        input.set_value("pipe", cx);
                    });
                }
                VisualQaScenario::ShellCollapsedPanel => {
                    self.projects_sidebar.open = true;
                    self.shell_motion.entered_from_home = true;
                    self.set_context_rail_collapsed(true, cx);
                    self.set_inspected_branch(Some("main".into()), cx);
                    self.select_view(AppView::Pulsations, cx);
                }
                VisualQaScenario::ShellHome => {
                    self.projects_sidebar.open = false;
                    self.select_view(AppView::Home, cx);
                }
                VisualQaScenario::PipelinesOverview => {
                    self.projects_sidebar.open = true;
                    self.set_context_rail_collapsed(false, cx);
                    self.seed_pipelines_v4_prototype_fixture(true, cx);
                    self.select_pipelines_tab(crate::pipelines_v4::PipelinesTab::Canvas, cx);
                    self.select_view(AppView::Agents, cx);
                }
                VisualQaScenario::PipelinesInside => {
                    self.projects_sidebar.open = false;
                    self.set_context_rail_collapsed(false, cx);
                    self.seed_pipelines_v4_prototype_fixture(true, cx);
                    self.select_view(AppView::Agents, cx);
                    self.open_pipeline_in_v4(
                        "implementation".into(),
                        Some("exec-43".into()),
                        1200.0,
                        cx,
                    );
                    // Snap flight end for crisp deterministic screenshot.
                    self.pipelines_v4.flight = None;
                    self.pipelines_v4.camera_zoom = 1.0;
                    self.pipelines_v4.camera_pan = [0.0, 0.0];
                }
                VisualQaScenario::PipelinesAgentEditor => {
                    self.projects_sidebar.open = false;
                    self.set_context_rail_collapsed(false, cx);
                    self.seed_pipelines_v4_prototype_fixture(true, cx);
                    self.select_view(AppView::Agents, cx);
                    self.open_pipeline_in_v4(
                        "implementation".into(),
                        Some("exec-43".into()),
                        1200.0,
                        cx,
                    );
                    self.pipelines_v4.flight = None;
                    self.pipelines_v4.camera_zoom = 1.0;
                    self.pipelines_v4.camera_pan = [0.0, 0.0];
                    self.open_v4_agent_inspector(
                        "implementation".into(),
                        "coder".into(),
                        Some(window),
                        cx,
                    );
                    if let Some(ed) = self.pipelines_v4.instructions_editor.as_mut() {
                        ed.skills_drawer_open = true;
                    }
                }
                VisualQaScenario::PipelinesTerminals => {
                    self.projects_sidebar.open = true;
                    self.set_context_rail_collapsed(true, cx);
                    self.seed_pipelines_v4_prototype_fixture(true, cx);
                    self.select_view(AppView::Agents, cx);
                    self.select_pipelines_tab(crate::pipelines_v4::PipelinesTab::Terminals, cx);
                }
                VisualQaScenario::PipelinesResources => {
                    self.projects_sidebar.open = true;
                    self.set_context_rail_collapsed(true, cx);
                    self.seed_pipelines_v4_prototype_fixture(true, cx);
                    self.select_view(AppView::Agents, cx);
                    self.select_pipelines_tab(crate::pipelines_v4::PipelinesTab::Resources, cx);
                    // Preserve real OS telemetry while showing representative execution owners in QA screenshots.
                    let sample = crate::pipelines_v4::actions::offline_sample_resource_snapshot();
                    if let Some(snap) = self.pipelines_v4.resource_snapshot.as_mut() {
                        if snap.light.owners.is_empty() {
                            snap.light.owners = sample.light.owners;
                            snap.light.active_cli_units = sample.light.active_cli_units;
                            snap.light.global_cli_cap = sample.light.global_cli_cap;
                        }
                        if snap.external_owners.len() <= 1 {
                            for extra in sample.external_owners.into_iter().skip(1) {
                                snap.external_owners.push(extra);
                            }
                        }
                    }
                }
            }
            window.request_animation_frame();
            return;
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
}
