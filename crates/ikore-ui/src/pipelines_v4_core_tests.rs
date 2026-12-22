//! The `Pipelines` screen on a real core in a temporary folder: what the project has is what the
//! canvas shows, a click opens what was clicked, and a run takes what the developer wrote.
//!
//! No agent here can reach a model: the pipeline's steps use the API transport and the test has no
//! provider.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Entity, TestAppContext, VisualTestContext, px, size};
use ikore_contracts::custom_pipeline::StepTransport;
use ikore_contracts::identity::AgentId;
use ikore_contracts::pipeline_file::{LinkKind, PipelineFileV1, PipelineInputPort, PortTrigger};
use ikore_core::AppCore;
use ikore_core::persistence_service::{CreatePulsationRequest, EnsureProjectForWorkspaceRequest};
use ikore_core::pipeline_files::registry::{
    SavePipelineDefinitionOutcome, SavePipelineDefinitionRequest, definition_relative_path,
};
use ikore_core::pipeline_files::serialize_pipeline_yaml;
use ikore_test_support::CoreTestHarness;

use crate::app_model::{AppModel, AppView};
use crate::pipelines_v4::actions::{mk_agent, mk_link};
use crate::pipelines_v4::{
    GridTileKind, IMPLEMENTATION, PipelinesZoom, TileUrgency, build_simple_pipeline_file,
};

struct Screen<'a> {
    harness: CoreTestHarness,
    model: Entity<AppModel>,
    visual: &'a mut VisualTestContext,
}

fn definition(name: &str) -> PipelineFileV1 {
    let step = |id: &str, instructions: &str| {
        let mut agent = mk_agent(id, id, "", "", instructions, &[], false, None, &[]);
        agent.agent.transport = StepTransport::Api;
        agent.agent.backend = None;
        agent.agent.model = None;
        agent.agent.api_route_id = Some("no-provider".into());
        agent
    };
    build_simple_pipeline_file(
        name,
        vec![
            step(
                "investigate",
                "Reproduce the defect and write what you saw.",
            ),
            step("review", "Check the evidence before you agree."),
        ],
        vec![mk_link("investigate", "review", LinkKind::Forward, None)],
        Vec::new(),
        vec![AgentId::try_from("investigate".to_owned()).unwrap()],
        Vec::new(),
    )
}

fn save(core: &AppCore, project: &str, id: &str, file: &PipelineFileV1) {
    let saved = core
        .persistence()
        .save_pipeline_definition(SavePipelineDefinitionRequest {
            project_id: project.into(),
            pipeline_id: id.into(),
            yaml: serialize_pipeline_yaml(file).unwrap(),
            expected_sha256: None,
        })
        .unwrap();
    assert!(
        matches!(saved, SavePipelineDefinitionOutcome::Saved { .. }),
        "{saved:?}"
    );
}

impl<'a> Screen<'a> {
    fn open(cx: &'a mut TestAppContext, prepare: impl FnOnce(&Arc<AppCore>, &str)) -> Self {
        let harness = CoreTestHarness::new();
        let core = harness.core();
        let project = core
            .persistence()
            .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
                workspace_path: harness.workspace_dir().to_string_lossy().into(),
                preferred_name: None,
            })
            .unwrap()
            .project
            .id;
        prepare(&core, &project);
        let root = harness.workspace_dir().to_string_lossy().into_owned();
        let (model, visual) = cx.add_window_view(|_, cx| AppModel::new_for_test(cx));
        visual.simulate_resize(size(px(1440.0), px(900.0)));
        model.update(visual, |m, cx| {
            m.workspace.update(cx, |workspace, _| {
                workspace.project_id = Some(project.clone().into());
                workspace.root_path = Some(root.into());
            });
            m.core = Some(core);
            m.select_view(AppView::Agents, cx);
            m.refresh_pipelines_v4(cx);
        });
        let mut screen = Self {
            harness,
            model,
            visual,
        };
        screen.wait("the pipelines load", |m| {
            !m.pipelines_v4.tiles.is_empty() && m.pipelines_v4.load_task.is_none()
        });
        screen
    }

    fn wait(&mut self, what: &str, done: impl Fn(&AppModel) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            self.visual.run_until_parked();
            if self.model.read_with(self.visual, |m, _| done(m)) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn update(&mut self, change: impl FnOnce(&mut AppModel, &mut gpui::Context<AppModel>)) {
        self.model.update(self.visual, change);
    }
}

#[gpui::test]
fn the_canvas_shows_the_stages_the_files_and_the_links_the_project_has(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx, |core, project| {
        save(core, project, "bugfix", &definition("Bug fix"));
        let mut after = definition("After the fix");
        after.input = PipelineInputPort {
            trigger: PortTrigger::Pipelines {
                sources: vec!["bugfix".into()],
                join: Default::default(),
            },
            ..after.input
        };
        save(core, project, "after", &after);
        // Without its worker the pulsation stays where it is: nothing asks a provider for work.
        core.runtime_handle().block_on(core.shutdown());
        core.persistence()
            .create_pulsation(CreatePulsationRequest {
                project_id: project.into(),
                feature_name: "Export the report".into(),
            })
            .unwrap();
    });
    screen.update(|m, _| {
        let state = &m.pipelines_v4;
        // The stages of a pulsation are the first pipeline, with the feature as the run's title.
        let implementation = &state.tiles[0];
        assert_eq!(implementation.id, IMPLEMENTATION);
        assert!(!implementation.is_editable());
        let run = &implementation.executions[0];
        assert_eq!(run.title.as_deref(), Some("Export the report"));
        assert_eq!(run.label, "#1");
        let stages: Vec<&str> = implementation
            .file
            .as_ref()
            .unwrap()
            .agents
            .iter()
            .map(|agent| agent.id.as_str())
            .collect();
        assert_eq!(
            stages,
            [
                "intake",
                "specification",
                "contract",
                "code",
                "test",
                "integrator"
            ]
        );
        // What the developer keeps in the repository, with nothing invented around it.
        let bugfix = state.tile("bugfix").unwrap();
        assert_eq!(
            (bugfix.title.as_str(), bugfix.kind),
            ("Bug fix", GridTileKind::UserPipeline)
        );
        assert_eq!(
            (bugfix.header_badge.as_str(), bugfix.urgency),
            ("never ran", TileUrgency::Idle)
        );
        assert!(
            !state
                .tiles
                .iter()
                .any(|tile| tile.kind == GridTileKind::ArchitectureDrawing)
        );
        let link = &state.inter_arrows[0];
        assert_eq!(
            (
                link.from_pipeline_id.as_str(),
                link.to_pipeline_id.as_str(),
                link.bidirectional
            ),
            ("bugfix", "after", false)
        );
    });
}

#[gpui::test]
fn a_click_opens_the_drawing_that_was_clicked(cx: &mut TestAppContext) {
    let mut ids = Vec::new();
    let mut screen = Screen::open(cx, |core, project| {
        for title in ["First", "Second"] {
            ids.push(core.drawings().create(project, title).unwrap().id);
        }
    });
    screen.update(|m, cx| {
        m.refresh_canvas(cx);
    });
    screen.wait("the library loads", |m| !m.canvas.busy);
    for id in ids {
        let tile = format!("drawing:{id}");
        screen.update(|m, cx| m.open_pipeline_in_v4(tile.clone(), None, cx));
        screen.wait("the drawing opens", |m| {
            !m.canvas.busy
                && m.canvas
                    .active
                    .as_ref()
                    .is_some_and(|active| active.id == id)
        });
        screen.update(|m, _| {
            assert_eq!(
                m.pipelines_v4.zoom,
                PipelinesZoom::InsideDrawing { drawing_id: tile }
            );
        });
    }
}

#[gpui::test]
fn a_new_pipeline_and_a_new_agent_reach_the_file(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx, |_, _| {});
    screen.update(|m, cx| {
        m.create_new_v4_pipeline(cx);
        assert_eq!(m.pipelines_v4.yaml_problems, None);
        assert_eq!(
            m.pipelines_v4.selected_pipeline_id(),
            Some("custom-pipeline-1")
        );
        m.add_agent_to_v4_pipeline("custom-pipeline-1", cx);
    });
    // A refresh does not lose the agent that was not saved yet.
    screen.update(|m, cx| m.refresh_pipelines_v4(cx));
    screen.wait("the refresh ends", |m| m.pipelines_v4.load_task.is_none());
    let path = screen
        .harness
        .workspace_dir()
        .join(definition_relative_path("custom-pipeline-1"));
    assert!(!std::fs::read_to_string(&path).unwrap().contains("agent-3"));
    screen.update(|m, cx| {
        let tile = m.pipelines_v4.tile("custom-pipeline-1").unwrap();
        assert_eq!(tile.file.as_ref().unwrap().agents.len(), 3);
        let saved = m.save_v4_agent_instructions(false, cx);
        let editor = m.pipelines_v4.instructions_editor.as_ref().unwrap();
        assert!(saved, "{:?}", editor.feedback);
        // A permission changes in the file at once.
        m.change_agent_in_file("custom-pipeline-1", "agent-3", cx, |agent| {
            agent.permissions.internet = true;
        });
    });
    let yaml = std::fs::read_to_string(&path).unwrap();
    assert!(
        yaml.contains("agent-3") && yaml.contains("internet: true"),
        "{yaml}"
    );
}

#[gpui::test]
fn a_run_takes_the_case_the_developer_wrote_and_the_file_stays_the_same(cx: &mut TestAppContext) {
    // The file arrives with the repository, so the developer allows it before its first run.
    let mut screen = Screen::open(cx, |_, _| {});
    let path = screen
        .harness
        .workspace_dir()
        .join(definition_relative_path("bugfix"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let yaml = serialize_pipeline_yaml(&definition("Bug fix")).unwrap();
    std::fs::write(&path, &yaml).unwrap();
    screen.update(|m, cx| m.refresh_pipelines_v4(cx));
    screen.wait("the new file shows", |m| {
        m.pipelines_v4.tile("bugfix").is_some() && m.pipelines_v4.load_task.is_none()
    });

    let run = |screen: &mut Screen<'_>, case: &'static str, asks: bool| {
        screen.update(|m, cx| {
            m.open_pipeline_in_v4("bugfix".into(), None, cx);
            m.open_run_form("bugfix", cx);
        });
        screen.visual.run_until_parked();
        assert!(screen.visual.debug_bounds("pipelines-run-dialog").is_some());
        screen.update(|m, cx| {
            let input = m.pipelines_v4.run_form.as_ref().unwrap().input.clone();
            input.update(cx, |input, cx| input.set_value(case, cx));
            m.start_pipeline_from_form(cx);
        });
        if asks {
            screen.wait("the app asks before the first run", answered);
            screen.update(|m, cx| {
                let form = m.pipelines_v4.run_form.as_ref().unwrap();
                assert!(form.ask_access.is_some(), "{:?}", form.error);
                m.start_pipeline_from_form(cx);
            });
        }
        screen.wait("the run starts", |m| m.pipelines_v4.run_form.is_none());
    };
    run(&mut screen, "The export is empty", true);
    run(&mut screen, "The menu does not close", false);

    screen.wait("both runs show", |m| {
        m.pipelines_v4
            .tile("bugfix")
            .is_some_and(|tile| tile.executions.len() == 2)
    });
    assert_eq!(std::fs::read_to_string(&path).unwrap(), yaml);
    screen.update(|m, _| {
        let runs = &m.pipelines_v4.tile("bugfix").unwrap().executions;
        let cases: Vec<Option<&str>> = runs.iter().map(|run| run.title.as_deref()).collect();
        assert_eq!(
            cases,
            [Some("The menu does not close"), Some("The export is empty")]
        );
        assert_eq!(
            m.pipelines_v4.shown_execution("bugfix").as_ref(),
            Some(&runs[0].execution_id)
        );
    });
}

/// The names the screens and the panel tabs give themselves are the names the core keeps. When
/// the core did not know one, no session was saved and the app opened from zero.
#[gpui::test]
fn the_core_keeps_the_session_of_every_screen_and_every_panel_tab(cx: &mut TestAppContext) {
    use ikore_core::persistence_service::LoadUiSessionRequest;

    use crate::work_panel::WorkPanelTab;

    let screen = Screen::open(cx, |_, _| {});
    let mut kept = |view: AppView, tab: WorkPanelTab| {
        let (core, request) = screen.model.update(screen.visual, |m, cx| {
            m.work_panel.tab = tab;
            let mut request = m.session_request(cx).unwrap();
            request.active_view = view.id().into();
            (m.core.clone().unwrap(), request)
        });
        let project_id = request.project_id.clone();
        core.persistence()
            .save_ui_session(request)
            .unwrap_or_else(|error| panic!("{view:?} with {tab:?}: {error}"));
        core.persistence()
            .load_ui_session(LoadUiSessionRequest { project_id })
            .unwrap()
            .session
            .unwrap()
    };
    for view in AppView::ALL {
        let session = kept(view, WorkPanelTab::Execution);
        assert_eq!(AppView::from_id(&session.active_view), view);
    }
    for tab in [
        WorkPanelTab::Execution,
        WorkPanelTab::History,
        WorkPanelTab::Files,
        WorkPanelTab::Search,
    ] {
        let session = kept(AppView::Agents, tab);
        assert_eq!(
            session
                .work_panel_tab
                .as_deref()
                .and_then(WorkPanelTab::from_id),
            Some(tab)
        );
    }
}

fn answered(m: &AppModel) -> bool {
    m.pipelines_v4
        .run_form
        .as_ref()
        .is_none_or(|form| !form.starting)
}

/// Writes a definition the way a `git pull` or another editor would.
fn write_outside(screen: &Screen<'_>, id: &str, file: &PipelineFileV1) {
    let path = screen
        .harness
        .workspace_dir()
        .join(definition_relative_path(id));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serialize_pipeline_yaml(file).unwrap()).unwrap();
}

/// An agent that is not saved yet goes on top of what changed in the file, never over it.
#[gpui::test]
fn a_change_from_outside_stays_when_a_new_agent_is_saved(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx, |core, project| {
        save(core, project, "bugfix", &definition("Bug fix"));
    });
    screen.update(|m, cx| m.add_agent_to_v4_pipeline("bugfix", cx));
    let mut outside = definition("Bug fix of the store");
    outside.agents[1].instructions = "Changed by a teammate.".into();
    write_outside(&screen, "bugfix", &outside);
    // Without a refresh in between the file wins, and the app says so.
    screen.update(|m, cx| {
        assert!(!m.save_v4_agent_instructions(false, cx));
        let editor = m.pipelines_v4.instructions_editor.as_ref().unwrap();
        let (why, failed) = editor.feedback.clone().unwrap();
        assert!(failed && why.contains("changed on disk"), "{why}");
    });
    screen.wait("the file is read again", |m| {
        m.pipelines_v4.load_task.is_none()
            && m.pipelines_v4.tile("bugfix").unwrap().title == "Bug fix of the store"
    });
    screen.update(|m, cx| {
        let saved = m.save_v4_agent_instructions(false, cx);
        let editor = m.pipelines_v4.instructions_editor.as_ref().unwrap();
        assert!(saved, "{:?}", editor.feedback);
    });
    let path = screen
        .harness
        .workspace_dir()
        .join(definition_relative_path("bugfix"));
    let yaml = std::fs::read_to_string(path).unwrap();
    for kept in ["Bug fix of the store", "Changed by a teammate.", "agent-3"] {
        assert!(yaml.contains(kept), "{kept}: {yaml}");
    }
}

/// Allowing a pipeline allows the version the developer was asked about, not a newer one.
#[gpui::test]
fn a_file_that_changes_under_the_question_is_asked_about_again(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx, |_, _| {});
    write_outside(&screen, "bugfix", &definition("Bug fix"));
    screen.update(|m, cx| m.refresh_pipelines_v4(cx));
    screen.wait("the new file shows", |m| {
        m.pipelines_v4.tile("bugfix").is_some()
    });
    screen.update(|m, cx| {
        m.open_pipeline_in_v4("bugfix".into(), None, cx);
        m.open_run_form("bugfix", cx);
        m.start_pipeline_from_form(cx);
    });
    screen.wait("the app asks", answered);

    let mut wider = definition("Bug fix");
    wider.agents[0].permissions.internet = true;
    write_outside(&screen, "bugfix", &wider);
    // Even after the screen read the new file, the answer is about the old one.
    screen.update(|m, cx| m.refresh_pipelines_v4(cx));
    screen.wait("the refresh ends", |m| m.pipelines_v4.load_task.is_none());
    screen.update(|m, cx| m.start_pipeline_from_form(cx));
    screen.wait("the app answers", answered);
    screen.update(|m, cx| {
        let form = m.pipelines_v4.run_form.as_ref().expect("nothing started");
        assert!(form.ask_access.is_none() && form.error.is_some());
        m.start_pipeline_from_form(cx);
    });
    screen.wait("the app asks about the new version", answered);
    screen.update(|m, _| {
        let form = m.pipelines_v4.run_form.as_ref().unwrap();
        assert!(form.ask_access.is_some(), "{:?}", form.error);
        assert!(m.pipelines_v4.tile("bugfix").unwrap().executions.is_empty());
    });
    // Escape closes the question and stays inside the pipeline.
    screen.model.update_in(screen.visual, |m, window, cx| {
        assert!(m.handle_shell_escape(window, cx));
        assert!(m.pipelines_v4.run_form.is_none());
        assert_eq!(m.pipelines_v4.selected_pipeline_id(), Some("bugfix"));
    });
}

/// Going back to a default removes a file of the project: it asks, and a copy that changed in the
/// meantime stays.
#[gpui::test]
fn a_copy_of_a_default_leaves_only_when_the_developer_confirms(cx: &mut TestAppContext) {
    let mut screen = Screen::open(cx, |_, _| {});
    screen.update(|m, cx| {
        m.change_agent_in_file("builtin:notes", "notes-scribe", cx, |agent| {
            agent.display_name = Some("Scribe of the store".into());
        });
    });
    screen.wait("the copy shows", |m| {
        m.pipelines_v4.load_task.is_none() && m.pipelines_v4.tile("notes-copy").is_some()
    });
    let path = screen
        .harness
        .workspace_dir()
        .join(definition_relative_path("notes-copy"));
    assert!(path.exists());
    screen.update(|m, cx| m.ask_to_restore_default("notes-copy", cx));
    assert!(path.exists(), "asking removes nothing");

    let changed = std::fs::read_to_string(&path)
        .unwrap()
        .replace("Scribe of the store", "Changed outside");
    std::fs::write(&path, &changed).unwrap();
    screen.update(|m, cx| m.confirm_resource_action(cx));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), changed);
    screen.wait("the copy is read again", |m| {
        m.pipelines_v4.load_task.is_none()
    });

    screen.update(|m, cx| {
        m.ask_to_restore_default("notes-copy", cx);
        m.confirm_resource_action(cx);
    });
    assert!(!path.exists());
    screen.wait("the default is back", |m| {
        m.pipelines_v4.load_task.is_none()
            && m.pipelines_v4.tile("notes-copy").is_none()
            && m.pipelines_v4.tile("builtin:notes").is_some()
    });
}

/// The screen follows a run by itself: the poll of the sidebar is enough.
#[gpui::test]
fn the_canvas_follows_a_run_nobody_refreshed(cx: &mut TestAppContext) {
    let mut project = String::new();
    let mut screen = Screen::open(cx, |core, id| {
        save(core, id, "bugfix", &definition("Bug fix"));
        project = id.to_owned();
    });
    let core = screen.harness.core();
    let sha256 = screen.model.read_with(screen.visual, |m, _| {
        m.pipelines_v4
            .tile("bugfix")
            .unwrap()
            .content_sha256
            .clone()
    });
    core.persistence()
        .activate_pipeline(&project, "bugfix", &sha256)
        .unwrap();
    let started = core
        .persistence()
        .start_pipeline_execution(
            ikore_core::pipeline_files::execution::StartPipelineRequest {
                project_id: project,
                pipeline_id: "bugfix".into(),
                branch: None,
                trigger: ikore_core::pipeline_files::execution::ExecutionTrigger::Manual,
                origin: ikore_core::host::policy::JobOrigin::Developer,
                input: Some("The export is empty".into()),
            },
        )
        .unwrap();
    assert!(
        matches!(
            started,
            ikore_core::pipeline_files::execution::StartPipelineOutcome::Started { .. }
        ),
        "{started:?}"
    );
    screen.update(|m, cx| m.refresh_projects_sidebar(cx));
    screen.wait("the run shows on its tile", |m| {
        m.pipelines_v4
            .tile("bugfix")
            .is_some_and(|tile| tile.executions.len() == 1)
    });
}
