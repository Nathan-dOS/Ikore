//! Starting a pipeline (`4B` §4.1, §4.3): the developer says what this run is about, the app says
//! what would stop it, and a pipeline that came with the repository is allowed first (`F28-Q47`).

use gpui::{AnyElement, AppContext as _, Context, Entity, FontWeight, div, prelude::*, px};
use ikore_contracts::pipeline_file::PortTrigger;
use ikore_core::host::policy::JobOrigin;
use ikore_core::pipeline_files::access::AccessChange;
use ikore_core::pipeline_files::execution::{
    ExecutionTrigger, StartPipelineOutcome, StartPipelineRequest,
};
use ikore_core::pipeline_files::registry::{DefinitionChangeOutcome, NotRunnable};

use super::notices::{dialog, dialog_title, footer};
use super::{GridTileKind, PipelineTileEntry, PreflightSeverity};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::text_input::NativeTextInput;
use crate::theme;
use crate::widgets::{ButtonVariant, icon, small_btn};

pub(crate) struct RunForm {
    pub(crate) pipeline_id: String,
    pub(crate) input: Entity<NativeTextInput>,
    /// What the pipeline may do, while the developer has not allowed this version yet.
    pub(crate) ask_access: Option<Vec<AccessChange>>,
    pub(crate) error: Option<String>,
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
                    if form.ask_access.is_some() {
                        "Allow and run"
                    } else {
                        "Run"
                    },
                    ButtonVariant::Primary,
                    !blocked,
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
        .border_1()
        .border_color(theme::mix(theme::warning(), theme::border(), 0.5))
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
            error: None,
        });
        cx.notify();
    }

    pub(crate) fn start_pipeline_from_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.pipelines_v4.run_form.as_ref() else {
            return;
        };
        let pipeline_id = form.pipeline_id.clone();
        let allowing = form.ask_access.is_some();
        let text = form.input.read(cx).value().trim().to_owned();
        let (Some(core), Some(project_id)) = (self.pipelines_core(), self.open_project_id(cx))
        else {
            self.refuse_run("The demonstration does not start runs.".into(), cx);
            return;
        };
        let persistence = core.persistence();
        if allowing {
            let sha256 = self
                .pipelines_v4
                .tile(&pipeline_id)
                .map(|tile| tile.content_sha256.clone())
                .unwrap_or_default();
            match persistence.activate_pipeline(&project_id, &pipeline_id, &sha256) {
                Ok(DefinitionChangeOutcome::Applied) => {}
                Ok(DefinitionChangeOutcome::Conflict { .. }) => {
                    self.refresh_pipelines_v4(cx);
                    return self.refuse_run(
                        "The file changed since you opened it. Look at the new version and run again."
                            .into(),
                        cx,
                    );
                }
                Ok(DefinitionChangeOutcome::Refused { reason }) => {
                    return self.refuse_run(reason, cx);
                }
                Err(error) => return self.refuse_run(error.to_string(), cx),
            }
        }
        let started = persistence.start_pipeline_execution(StartPipelineRequest {
            project_id,
            pipeline_id: pipeline_id.clone(),
            branch: None,
            trigger: ExecutionTrigger::Manual,
            origin: JobOrigin::Developer,
            input: (!text.is_empty()).then_some(text),
        });
        match started {
            Ok(
                StartPipelineOutcome::Started { execution_id, .. }
                | StartPipelineOutcome::Duplicate { execution_id },
            ) => {
                self.pipelines_v4.run_form = None;
                self.refresh_projects_sidebar(cx);
                self.show_pipeline_run_v4(&pipeline_id, &execution_id, cx);
            }
            Ok(StartPipelineOutcome::Refused { reason }) => {
                let changes = match &reason {
                    NotRunnable::NotActivated => Some(Vec::new()),
                    NotRunnable::NeedsConfirmation { changes } => Some(changes.clone()),
                    _ => None,
                };
                if let (Some(changes), Some(form)) = (changes, self.pipelines_v4.run_form.as_mut())
                {
                    form.ask_access = Some(changes);
                    form.error = None;
                    cx.notify();
                } else {
                    self.refuse_run(refusal(&reason), cx);
                }
            }
            Err(error) => self.refuse_run(error.to_string(), cx),
        }
    }

    fn refuse_run(&mut self, why: String, cx: &mut Context<Self>) {
        if let Some(form) = self.pipelines_v4.run_form.as_mut() {
            form.error = Some(why);
        }
        cx.notify();
    }
}
