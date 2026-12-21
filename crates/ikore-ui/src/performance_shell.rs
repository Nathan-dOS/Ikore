//! `ADR-039` 4A benchmark scenario (`shell-single-page`):
//! Exercises single-page shell transitions (`N200`, `N201`), Projects sidebar with 3 projects
//! and 15 executions alternating state under the 3 s debounce guard (`UF2`), and right-panel tab
//! updates completely offline with zero network/model traffic.

use gpui::Context;
use ikore_core::persistence_service::{
    Project, ProjectSessions, SessionEntry, SessionKind, SessionState,
};

use crate::app_model::{AppModel, AppView};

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
                let state = match (p + s) % 5 {
                    0 => SessionState::Waiting,
                    1 => SessionState::Running,
                    2 => SessionState::Failed,
                    3 => SessionState::Done,
                    _ => SessionState::Idle,
                };
                sessions.push(SessionEntry {
                    kind: SessionKind::Pulsation,
                    id: format!("bench-exec-{p}-{s}"),
                    title: format!("Benchmark execution #{p}-{s}"),
                    detail: match state {
                        SessionState::Waiting => "review",
                        SessionState::Running => "code",
                        SessionState::Failed => "test",
                        SessionState::Done => "done",
                        SessionState::Idle => "queued",
                    }
                    .into(),
                    state,
                    pinned: s == 0,
                    updated_at: "1m".into(),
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
            let next_state = match (frame as usize + p + idx) % 4 {
                0 => SessionState::Running,
                1 => SessionState::Waiting,
                2 => SessionState::Failed,
                _ => SessionState::Done,
            };
            proj.sessions[idx].state = next_state;
            proj.sessions[idx].updated_at = format!("{}s", frame % 60);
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
