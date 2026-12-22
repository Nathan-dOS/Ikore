//! A visit: the developer went from the card to where a thing lives, in this project or in
//! another. `Esc`, or the pill of the top line, brings them back to the exact place (`N163`).

use gpui::Context;

use crate::app_model::{AppModel, AppView};
use crate::pipelines_v4::world::Camera;
use crate::pipelines_v4::{PipelinesTab, PipelinesZoom};
use crate::pulsations::PulsationDetailSection;

/// Everything the way back needs that a project does not remember by itself.
#[derive(Clone)]
pub(crate) struct Place {
    project_id: String,
    workspace_path: String,
    pub(crate) project_name: String,
    pub(crate) view: AppView,
    sidebar_open: bool,
    panel_collapsed: bool,
    panel_tab: crate::work_panel::WorkPanelTab,
    inspected_branch: Option<String>,
    pipelines_tab: PipelinesTab,
    zoom: PipelinesZoom,
    camera: Camera,
    pulsation: Option<String>,
    section: PulsationDetailSection,
    entered_from_home: bool,
}

pub(crate) struct Visit {
    pub(crate) from: Place,
    pub(crate) to_project: String,
}

impl AppModel {
    /// Remembers this place before going to another. A visit inside a visit still comes back to
    /// where the first one began.
    pub(crate) fn start_visit(
        &mut self,
        to_project_id: &str,
        to_project: &str,
        cx: &mut Context<Self>,
    ) {
        if self.visit.is_some() {
            return;
        }
        let Some(project_id) = self.open_project_id(cx) else {
            return;
        };
        let Some(workspace_path) = self
            .workspace
            .read(cx)
            .root_path
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        let pulsations = self.pulsations.read(cx);
        let from = Place {
            project_name: self
                .open_project_name(cx)
                .unwrap_or_else(|| "the project".into()),
            workspace_path,
            view: self.active_view(),
            sidebar_open: self.projects_sidebar.open,
            panel_collapsed: self.context_rail_collapsed(cx),
            panel_tab: self.work_panel.tab,
            inspected_branch: self.inspected_branch.clone(),
            pipelines_tab: self.pipelines_v4.active_tab,
            zoom: self.pipelines_v4.zoom.clone(),
            camera: self.pipelines_v4.stage.camera,
            pulsation: pulsations
                .active_pulsation_id
                .as_ref()
                .map(ToString::to_string),
            section: pulsations.detail_section,
            entered_from_home: self.shell_motion.entered_from_home,
            project_id,
        };
        self.visit = Some(Visit {
            to_project: if from.project_id == to_project_id {
                String::new()
            } else {
                to_project.to_owned()
            },
            from,
        });
    }

    /// Ends the visit where it began. False when there was none.
    pub(crate) fn end_visit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(visit) = self.visit.take() else {
            return false;
        };
        let place = visit.from;
        if self.open_project_id(cx).as_deref() == Some(place.project_id.as_str()) {
            self.land(place, cx);
        } else {
            let (id, path) = (place.project_id.clone(), place.workspace_path.clone());
            self.visit_landing = Some(place);
            self.switch_project_preserving_place(&id, path, cx);
            if self.workspace_backend.is_none() {
                self.land_visit(&id, cx);
            }
        }
        cx.notify();
        true
    }

    /// Called once the project of the way back is open.
    pub(crate) fn land_visit(&mut self, project_id: &str, cx: &mut Context<Self>) {
        if let Some(place) = self
            .visit_landing
            .take_if(|place| place.project_id == project_id)
        {
            self.land(place, cx);
        }
    }

    fn land(&mut self, place: Place, cx: &mut Context<Self>) {
        self.inspected_branch = place.inspected_branch;
        self.projects_sidebar.open = place.sidebar_open;
        self.work_panel.tab = place.panel_tab;
        self.set_context_rail_collapsed(place.panel_collapsed, cx);
        self.pulsations.update(cx, |pulsations, _| {
            pulsations.active_pulsation_id = place.pulsation.map(Into::into);
            pulsations.detail_section = place.section;
        });
        self.select_view(place.view, cx);
        self.shell_motion.entered_from_home = place.entered_from_home;
        self.pipelines_v4.active_tab = place.pipelines_tab;
        self.pipelines_v4.zoom = place.zoom;
        self.pipelines_v4.stage.put_back(place.camera);
        cx.notify();
    }

    /// The developer went somewhere by their own hand: the visit is over, and this is home now.
    pub(crate) fn forget_visit(&mut self) {
        self.visit = None;
    }
}
