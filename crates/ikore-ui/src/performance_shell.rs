//! `ADR-039` 4A benchmark scenario (`shell-single-page`):
//! Exercises single-page shell transitions (`N200`, `N201`), Projects sidebar with 3 projects
//! and 15 executions alternating state under the 3 s debounce guard (`UF2`), and right-panel tab
//! updates completely offline with zero network/model traffic.

use gpui::Context;
use ikore_core::persistence_service::{
    Project, ProjectSessions, SessionAgent, SessionEntry, SessionKind, SessionRun, SessionState,
    SessionStatus,
};

use crate::app_model::{AppModel, AppView};

const STARTED_AT: &str = "2026-12-21T00:00:00Z";

const VIEWS_CYCLE: [AppView; 6] = [
    AppView::Pulsations,
    AppView::Agents,
    AppView::Logs,
    AppView::Learning,
    AppView::Vault,
    AppView::Forge,
];

/// Seeds 3 projects × 5 executions (= 15 executions) on frame 0 and rotates states + view
/// transitions deterministically every frame (3 updates/frame).
pub(crate) fn apply(model: &mut AppModel, frame: u64, cx: &mut Context<AppModel>) -> usize {
    if frame == 0 {
        let mut projects = Vec::with_capacity(3);
        for p in 0..3 {
            let project_id = format!("bench-proj-{p}");
            let mut sessions = Vec::with_capacity(5);
            for s in 0..5 {
                let status = match (p + s) % 5 {
                    0 => SessionStatus::NeedsYou,
                    1 => SessionStatus::Running,
                    2 => SessionStatus::Failed,
                    3 => SessionStatus::Completed,
                    _ => SessionStatus::Queued,
                };
                sessions.push(SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: format!("bench-exec-{p}-{s}"),
                    title: format!("Benchmark execution #{p}-{s}"),
                    detail: "Code".into(),
                    state: status.state(),
                    status,
                    pinned: s == 0,
                    updated_at: STARTED_AT.into(),
                    run: Some(SessionRun {
                        number: (p * 5 + s + 1) as u64,
                        pipeline_id: None,
                        branch: None,
                        agents: vec![SessionAgent {
                            id: "Code".into(),
                            name: None,
                            model: Some("gpt-5.4".into()),
                        }],
                        started_at: STARTED_AT.into(),
                        finished_at: None,
                        waiting_until: None,
                        background: false,
                    }),
                });
            }
            projects.push(ProjectSessions {
                project: Project {
                    id: project_id.clone(),
                    name: format!("bench-project-{p}"),
                    workspace_path: format!("C:/offline-bench/{project_id}"),
                    is_archived: false,
                    created_at: "2026-12-21T00:00:00Z".into(),
                    updated_at: "2026-12-21T00:00:00Z".into(),
                    last_opened_at: None,
                },
                state: SessionState::Running,
                sessions,
            });
        }
        model.projects_sidebar.projects = projects;
        model.projects_sidebar.open = true;
        model.workspace.update(cx, |ws, _| {
            ws.project_id = Some("bench-proj-0".into());
            ws.root_path = Some("C:/offline-bench/bench-proj-0".into());
        });
        model.set_context_rail_collapsed(false, cx);
        model.select_view(AppView::Pulsations, cx);
    }

    // Rotate 3 execution states (1 per project) every frame to stress priority + debounce + UI.
    let mut updated = 0usize;
    for p in 0..3 {
        if let Some(proj) = model.projects_sidebar.projects.get_mut(p)
            && !proj.sessions.is_empty()
        {
            let idx = ((frame as usize) + p) % proj.sessions.len();
            let status = match (frame as usize + p + idx) % 4 {
                0 => SessionStatus::Running,
                1 => SessionStatus::NeedsYou,
                2 => SessionStatus::Failed,
                _ => SessionStatus::Completed,
            };
            proj.sessions[idx].status = status;
            proj.sessions[idx].state = status.state();
            updated += 1;
        }
    }

    // Trigger single-page rail transition every 15 frames so elevator + content swap are exercised.
    if frame > 0 && frame.is_multiple_of(15) {
        let target = VIEWS_CYCLE[((frame / 15) as usize) % VIEWS_CYCLE.len()];
        model.navigate_with_transition(target, false, cx);
    }

    updated
}
