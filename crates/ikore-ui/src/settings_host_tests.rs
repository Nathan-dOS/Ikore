use std::time::{Duration, Instant};

use gpui::{AppContext as _, TestAppContext};
use ikore_core::persistence_service::EnsureProjectForWorkspaceRequest;

use crate::settings::SettingsPage;
use crate::test_support::GpuiTestHarness;

/// Runs the app until `done` holds; the writes go through the core's own runtime.
fn until(cx: &mut TestAppContext, what: &str, mut done: impl FnMut(&mut TestAppContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "{what} never happened");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The pages of S13 show the preferences the app keeps and write them back (`N189`, `N141`).
#[gpui::test]
fn the_settings_pages_read_and_write_the_real_preferences(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let harness = GpuiTestHarness::new();
    let core = harness.core();
    let project = core
        .persistence()
        .ensure_project_for_workspace(EnsureProjectForWorkspaceRequest {
            workspace_path: harness.workspace_dir().to_string_lossy().into_owned(),
            preferred_name: Some("settings".into()),
        })
        .unwrap()
        .project
        .id;
    let _entered = core.runtime_handle().clone();
    let _guard = _entered.enter();
    let model = harness.mount(cx);
    cx.run_until_parked();
    model.update(cx, |model, cx| {
        model.open_settings(Some(SettingsPage::Machine), cx);
        model.refresh_host_settings(cx);
    });
    until(cx, "reading the limits", |cx| {
        cx.read(|cx| model.read(cx).host_settings.limits.is_some())
    });
    model.update(cx, |model, cx| {
        model.apply_host_choice("host-quota-limit", "80", cx)
    });
    until(cx, "saving the quota limit", |_| {
        core.persistence().host().limits().quota_limit_percent == 80
    });

    until(cx, "reading the projects", |cx| {
        cx.read(|cx| !model.read(cx).companion.projects.is_empty())
    });
    model.update(cx, |model, cx| {
        model.set_companion_excluded(project.clone(), true, cx)
    });
    until(cx, "leaving the project out", |_| {
        core.persistence()
            .companion_settings()
            .unwrap()
            .excluded_projects
            .contains(&project)
    });
}

/// What was typed for one project is not there to be saved on another, and an armed second
/// click does not wait across a reopening.
#[gpui::test]
fn the_machine_page_forgets_what_belonged_to_another_project(cx: &mut TestAppContext) {
    let model = cx.new(crate::AppModel::new_for_test);
    model.update(cx, |model, cx| {
        model.chat.update(cx, |chat, _| {
            chat.begin_hydration("project-a".into(), None);
        });
        model.refresh_host_settings(cx);
        let forms = model.host_settings.forms.as_ref().unwrap();
        let directory = forms.cleanup_directory.clone();
        directory.update(cx, |input, cx| input.set_value("target", cx));
        model.refresh_host_settings(cx);
        assert_eq!(directory.read(cx).value(), "target", "the same project");
        model.host_settings.confirm = Some("history");
        model.chat.update(cx, |chat, _| {
            chat.begin_hydration("project-b".into(), None);
        });
        model.refresh_host_settings(cx);
        assert_eq!(directory.read(cx).value(), "");
        assert_eq!(model.host_settings.confirm, None);
        model.host_settings.confirm = Some("history");
        model.open_settings(Some(SettingsPage::Machine), cx);
        assert_eq!(model.host_settings.confirm, None);
    });
}
