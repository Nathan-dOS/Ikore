//! Starting a pipeline (`4B` §4.1, §4.3): the developer says what this run is about, the app says
//! what would stop it, and a pipeline that came with the repository is allowed first (`F28-Q47`).

use gpui::{AnyElement, AppContext as _, Context, Entity, FontWeight, div, prelude::*, px};
use ikore_contracts::pipeline_file::PortTrigger;
use ikore_core::AppCore;
use ikore_core::host::policy::JobOrigin;
use ikore_core::pipeline_files::access::AccessChange;
use ikore_core::pipeline_files::execution::{
    ExecutionTrigger, StartPipelineOutcome, StartPipelineRequest,
};
use ikore_core::pipeline_files::registry::{DefinitionChangeOutcome, NotRunnable};

use super::notices::{dialog, dialog_title, footer};
use super::{GridTileKind, PipelineTileEntry, PreflightSeverity};
use crate::app_model::AppModel;
use crate::appearance::geometry::Surface;
use crate::icons::Icon;
use crate::text_input::NativeTextInput;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, small_btn};

pub(crate) struct RunForm {
    pub(crate) pipeline_id: String,
    pub(crate) input: Entity<NativeTextInput>,
    /// What the pipeline may do, while the developer has not allowed this version yet.
    pub(crate) ask_access: Option<Vec<AccessChange>>,
    /// The version of the file that list belongs to: allowing it allows no other.
    access_sha256: String,
    /// The core has the request and did not answer yet.
    pub(crate) starting: bool,
    pub(crate) error: Option<String>,
}

/// What came of asking for a run.
enum Answer {
    Started(String),
    /// The developer has to allow this version first.
    Ask(Vec<AccessChange>),
    /// The file is not the one the developer was asked about.
    Changed,
    Refused(String),
}

/// Whether the developer starts it here. The app's own events start the other defaults.
pub(crate) fn runs_from_canvas(tile: &PipelineTileEntry) -> bool {
    tile.is_editable()
        && (tile.kind == GridTileKind::UserPipeline
            || tile
                .file
                .as_ref()
                .is_some_and(|file| file.input.trigger == PortTrigger::Manual))
}

pub(crate) fn run_dialog(
    model: &AppModel,
    form: &RunForm,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let title = model
        .pipelines_v4
        .tile(&form.pipeline_id)
        .map_or_else(|| form.pipeline_id.clone(), |tile| tile.title.clone());
    let items = &model.pipelines_v4.preflight_items;
    let blocked = items
        .iter()
        .any(|item| item.severity == PreflightSeverity::Block);
    let line = |text: String, ink: gpui::Rgba| {
        div()
            .flex()
            .items_start()
            .gap(px(8.0))
            .text_size(px(12.5))
            .text_color(theme::text())
            .child(
                div()
                    .pt(px(2.0))
                    .child(icon(Icon::TriangleAlert, px(13.0), ink)),
            )
            .child(div().flex_1().min_w_0().child(text))
    };
    dialog("pipelines-run-dialog")
        .bottom_auto()
        .right_auto()
        .w(px(520.0))
        .max_w(gpui::relative(0.96))
        .child(dialog_title(
            format!("Run {title}"),
            "Say what this run is about. The instructions of each agent stay the same in every run.",
        ))
        .child(
            div()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(form.input.clone())
                .children(items.iter().map(|item| {
                    let ink = match item.severity {
                        PreflightSeverity::Block => theme::danger(),
                        PreflightSeverity::Warning => theme::warning(),
                    };
                    line(item.message.clone(), ink)
                }))
                .children(form.ask_access.as_ref().map(|changes| access(changes)))
                .children(
                    form.error
                        .clone()
                        .map(|error| line(error, theme::danger())),
                ),
        )
        .child(
            footer("Agents start as soon as a place is free.")
                .child(small_btn(
                    "pipelines-run-cancel",
                    "Cancel",
                    ButtonVariant::Secondary,
                    true,
                    cx,
                    |model, _, cx| {
                        model.pipelines_v4.run_form = None;
                        cx.notify();
                    },
                ))
                .child(small_btn(
                    "pipelines-run-start",
                    match (form.starting, form.ask_access.is_some()) {
                        (true, _) => "Starting…",
                        (false, true) => "Allow and run",
                        (false, false) => "Run",
                    },
                    ButtonVariant::Primary,
                    !blocked && !form.starting,
                    cx,
                    |model, _, cx| model.start_pipeline_from_form(cx),
                )),
        )
        .into_any_element()
}

fn access(changes: &[AccessChange]) -> AnyElement {
    let intro = if changes.is_empty() {
        "This pipeline came with the repository and never ran here. Open its agents to see what each one may do before you allow it."
    } else {
        "This version may do more than the one you allowed:"
    };
    div()
        .debug_selector(|| "pipelines-run-access".into())
        .p(px(10.0))
        .rounded(px(8.0))
        .card_corners()
        .border_1()
        .border_color(theme::mix(theme::warning(), theme::border(), 0.5))
        .frame()
        .bg(theme::surface_raised())
        .flex()
        .flex_col()
        .gap(px(5.0))
        .text_size(px(12.5))
        .text_color(theme::text())
        .child(intro)
        .children(changes.iter().take(8).map(|change| {
            let who = change
                .agent
                .as_deref()
                .map_or_else(|| "The pipeline".to_owned(), super::blocks::readable_id);
            div()
                .flex()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(
                    div()
                        .flex_shrink_0()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::text())
                        .child(who),
                )
                .child(div().min_w_0().child(format!(
                    "{}: {} → {}",
                    change.what, change.before, change.after
                )))
        }))
        .when(changes.len() > 8, |list| {
            list.child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme::text_subtle())
                    .child(format!("and {} more", changes.len() - 8)),
            )
        })
        .into_any_element()
}

/// Why the core did not start it, in words for the developer.
fn refusal(reason: &NotRunnable) -> String {
    match reason {
        NotRunnable::Missing => "Its file is gone from the project.".into(),
        NotRunnable::Invalid { problems } => problems.first().map_or_else(
            || "Its file has errors.".to_owned(),
            |problem| format!("Its file has an error: {}", problem.message),
        ),
        NotRunnable::Disabled => "This pipeline is turned off in the project.".into(),
        NotRunnable::NotActivated | NotRunnable::NeedsConfirmation { .. } => {
            "Allow this version before it runs.".into()
        }
        NotRunnable::ReadOnlyBranch { branch } => {
            format!(
                "The pipelines of {branch} are only to look at. Go back to your branch to run one."
            )
        }
    }
}

/// Allows the version the developer was asked about, when there is one, and starts the run.
fn start(core: &AppCore, request: StartPipelineRequest, allow: Option<String>) -> Answer {
    let persistence = core.persistence();
    if let Some(sha256) = allow {
        match persistence.activate_pipeline(&request.project_id, &request.pipeline_id, &sha256) {
            Ok(DefinitionChangeOutcome::Applied) => {}
            Ok(DefinitionChangeOutcome::Conflict { .. }) => return Answer::Changed,
            Ok(DefinitionChangeOutcome::Refused { reason }) => return Answer::Refused(reason),
            Err(error) => return Answer::Refused(error.to_string()),
        }
    }
    match persistence.start_pipeline_execution(request) {
        Ok(
            StartPipelineOutcome::Started { execution_id, .. }
            | StartPipelineOutcome::Duplicate { execution_id },
        ) => Answer::Started(execution_id),
        Ok(StartPipelineOutcome::Refused { reason }) => match reason {
            NotRunnable::NotActivated => Answer::Ask(Vec::new()),
            NotRunnable::NeedsConfirmation { changes } => Answer::Ask(changes),
            reason => Answer::Refused(refusal(&reason)),
        },
        Err(error) => Answer::Refused(error.to_string()),
    }
}

impl AppModel {
    /// Asks what the run is about; nothing starts before the developer answers.
    pub(crate) fn open_run_form(&mut self, pipeline_id: &str, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            NativeTextInput::new("The bug, the request or the files of this run", cx)
                .enter_inserts_newline()
                .compact()
                .max_rows(8)
        });
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        self.recompute_v4_preflight(cx);
        self.pipelines_v4.run_form = Some(RunForm {
            pipeline_id: pipeline_id.to_owned(),
            input,
            ask_access: None,
            access_sha256: String::new(),
            starting: false,
            error: None,
        });
        cx.notify();
    }

    pub(crate) fn start_pipeline_from_form(&mut self, cx: &mut Context<Self>) {
        let (core, project_id) = (self.pipelines_core(), self.open_project_id(cx));
        let Some(form) = self
            .pipelines_v4
            .run_form
            .as_mut()
            .filter(|form| !form.starting)
        else {
            return;
        };
        let (Some(core), Some(project_id)) = (core, project_id) else {
            self.refuse_run("The demonstration does not start runs.".into(), cx);
            return;
        };
        form.starting = true;
        form.error = None;
        let pipeline_id = form.pipeline_id.clone();
        let allow = form
            .ask_access
            .is_some()
            .then(|| form.access_sha256.clone());
        let text = form.input.read(cx).value().trim().to_owned();
        let request = StartPipelineRequest {
            project_id: project_id.clone(),
            pipeline_id: pipeline_id.clone(),
            branch: None,
            trigger: ExecutionTrigger::Manual,
            origin: JobOrigin::Developer,
            input: (!text.is_empty()).then_some(text),
        };
        let runtime = core.runtime_handle().clone();
        cx.spawn(async move |this, cx| {
            let answer = runtime
                .spawn_blocking(move || start(&core, request, allow))
                .await
                .unwrap_or_else(|error| Answer::Refused(error.to_string()));
            this.update(cx, |model, cx| {
                if model.open_project_id(cx).as_ref() == Some(&project_id) {
                    model.finish_starting(&pipeline_id, answer, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn finish_starting(&mut self, pipeline_id: &str, answer: Answer, cx: &mut Context<Self>) {
        let sha256 = self
            .pipelines_v4
            .tile(pipeline_id)
            .map(|tile| tile.content_sha256.clone())
            .unwrap_or_default();
        let mut form = self
            .pipelines_v4
            .run_form
            .as_mut()
            .filter(|form| form.pipeline_id == pipeline_id);
        if let Some(form) = form.as_deref_mut() {
            form.starting = false;
        }
        match (answer, form) {
            (Answer::Started(execution_id), form) => {
                if form.is_some() {
                    self.pipelines_v4.run_form = None;
                }
                self.refresh_projects_sidebar(cx);
                self.show_pipeline_run_v4(pipeline_id, &execution_id, cx);
            }
            (Answer::Ask(changes), Some(form)) => {
                form.ask_access = Some(changes);
                form.access_sha256 = sha256;
            }
            (Answer::Changed, Some(form)) => {
                form.ask_access = None;
                form.error = Some(
                    "The file changed since you opened it. Look at the new version and run again."
                        .into(),
                );
                self.refresh_pipelines_v4(cx);
            }
            (Answer::Refused(why), Some(form)) => form.error = Some(why),
            // The developer closed the dialog before the answer.
            (Answer::Ask(_) | Answer::Changed | Answer::Refused(_), None) => {}
        }
        cx.notify();
    }

    fn refuse_run(&mut self, why: String, cx: &mut Context<Self>) {
        if let Some(form) = self.pipelines_v4.run_form.as_mut() {
            form.error = Some(why);
        }
        cx.notify();
    }
}
