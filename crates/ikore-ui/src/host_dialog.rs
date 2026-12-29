//! Minimal host safety surfaces. Full resource settings belong to the settings page.
use crate::appearance::geometry::Surface;
use crate::{app_model::AppModel, theme};
use gpui::{
    AnyElement, App, Context, FocusHandle, IntoElement, Render, SharedString, Window,
    WindowOptions, div, prelude::*, px,
};
use ikore_core::host::close::CloseFlow;
use ikore_core::mediated_writes::{Preview, Waiting};
use std::time::Duration;

struct HistoryReader {
    notice: String,
    entries: Vec<String>,
}
impl Render for HistoryReader {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::surface())
            .text_color(theme::text())
            .p_6()
            .gap_3()
            .child(self.notice.clone())
            .child(
                div()
                    .id("read-only-history")
                    .flex_1()
                    .overflow_y_scroll()
                    .children(
                        self.entries
                            .iter()
                            .map(|text| div().p_2().child(text.clone())),
                    ),
            )
    }
}
pub fn open_history_reader(
    notice: String,
    entries: Vec<String>,
    cx: &mut App,
) -> anyhow::Result<()> {
    crate::appearance::load_fonts(cx);
    cx.on_window_closed(|cx| {
        if cx.windows().is_empty() {
            cx.quit()
        }
    })
    .detach();
    cx.open_window(WindowOptions::default(), move |_, cx| {
        cx.new(|_| HistoryReader { notice, entries })
    })?;
    cx.activate(true);
    Ok(())
}

pub(crate) struct Safety {
    focus: FocusHandle,
    flow: CloseFlow,
    dismissed: std::collections::BTreeSet<String>,
    busy: bool,
    files: Vec<Waiting>,
    files_project: String,
    files_polling: bool,
    files_review: Option<Preview>,
    files_error: Option<String>,
}
impl Safety {
    pub(crate) fn new(focus: FocusHandle) -> Self {
        Self {
            focus,
            flow: CloseFlow::Open,
            dismissed: Default::default(),
            busy: false,
            files: vec![],
            files_project: String::new(),
            files_polling: false,
            files_review: None,
            files_error: None,
        }
    }
}

impl AppModel {
    /// Closing with agents at work, as the caption asks for it, and whether it still waits.
    #[cfg(test)]
    pub(crate) fn ask_before_closing(&mut self, window: &mut Window) {
        self.safety.flow = CloseFlow::request(2);
        self.safety.focus.focus(window);
    }

    #[cfg(test)]
    pub(crate) fn asks_before_closing(&self) -> bool {
        self.safety.flow != CloseFlow::Open
    }

    pub(crate) fn request_execution_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(core) = &self.core else {
            return true;
        };
        if self.safety.flow != CloseFlow::Open {
            return false;
        }
        self.safety.flow = core
            .persistence()
            .request_window_close(|| core.running_executions());
        if self.safety.flow == CloseFlow::Close {
            return true;
        }
        self.safety.focus.focus(window);
        cx.notify();
        false
    }
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(core) = &self.core {
            core.persistence().back_from_close();
        }
        self.safety.flow = CloseFlow::Open;
        self.shell_focus.focus(window);
        cx.notify();
    }
    fn drain(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        self.safety.flow = CloseFlow::pause(core.persistence().host().now());
        let timer = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                timer.timer(Duration::from_millis(200)).await;
                if !this
                    .update(cx, |model, cx| {
                        if !matches!(model.safety.flow, CloseFlow::Draining { .. }) {
                            return false;
                        }
                        model.safety.flow = model
                            .safety
                            .flow
                            .tick(core.persistence().host().now(), core.running_executions());
                        if matches!(model.safety.flow, CloseFlow::Close | CloseFlow::Cancel) {
                            if model.safety.flow == CloseFlow::Cancel {
                                core.persistence().host().cancel_on_exit();
                            }
                            // Leave the model alive for the existing session/Companion
                            // flush hook. AppCore joins any remaining owned operations.
                            cx.quit();
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn disk_choice(&mut self, volume: String, stop: bool, cx: &mut Context<Self>) {
        if self.safety.busy {
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        self.safety.busy = true;
        let task = core
            .runtime_handle()
            .clone()
            .spawn_blocking(move || core.persistence().resolve_volume(&volume, stop));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |m, cx| {
                m.safety.busy = false;
                if !matches!(result, Ok(Ok(()))) {
                    m.set_status_message("Could not resolve the disk alert. Try again.");
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn safety_surface(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let core = self.core.as_ref()?;
        let host = core.persistence().host();
        let button = |label: &'static str| {
            div()
                .id(SharedString::from(label))
                .debug_selector(move || format!("safety:{label}"))
                .rounded_md()
                .card_corners()
                .px_3()
                .py_2()
                .bg(theme::surface_raised())
                .hover(|s| s.bg(theme::surface_hover()))
                .cursor_pointer()
                .child(label)
        };
        let buttons = div().flex().gap_2().justify_end();
        let frame = div()
            .flex()
            .flex_col()
            .w(px(480.))
            .rounded_lg()
            .card_corners()
            .p_5()
            .gap_4()
            .border_1()
            .border_color(theme::border())
            .frame()
            .bg(theme::surface())
            .text_color(theme::text());
        let modal = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(theme::backdrop(0x0000_0088));
        let flow = self.safety.flow;
        if let Some(prompt) = flow.prompt() {
            return Some(
                modal
                    .track_focus(&self.safety.focus)
                    .on_key_down(cx.listener(|m, e: &gpui::KeyDownEvent, w, cx| {
                        if CloseFlow::back_key(e.keystroke.key.as_str()) {
                            m.back(w, cx);
                        }
                        cx.stop_propagation();
                    }))
                    .child(
                        frame.child(prompt).child(
                            buttons
                                .child(
                                    button("Back")
                                        .bg(theme::accent_soft())
                                        .on_click(cx.listener(|m, _, w, cx| m.back(w, cx))),
                                )
                                .child(
                                    button("Pause and close")
                                        .on_click(cx.listener(|m, _, _, cx| m.drain(cx))),
                                )
                                .child(button("Cancel and close").on_click(cx.listener(
                                    |m, _, _, cx| {
                                        m.safety.flow = m.safety.flow.cancel();
                                        if let Some(core) = &m.core {
                                            core.persistence().host().cancel_on_exit();
                                        }
                                        cx.quit();
                                    },
                                ))),
                        ),
                    )
                    .into_any_element(),
            );
        }
        if matches!(flow, CloseFlow::Draining { .. }) {
            return Some(
                modal
                    .track_focus(&self.safety.focus)
                    .child(frame.child(format!(
                        "Waiting for a safe pause. {} running. Cancelling remaining work in {} s.",
                        core.running_executions(),
                        flow.remaining(host.now())
                    )))
                    .into_any_element(),
            );
        }
        let alerts = host.disk_alerts();
        if let Some(alert) = alerts.iter().find(|a| !a.paused.is_empty()) {
            let retry = alert.volume.clone();
            let stop = retry.clone();
            return Some(
                modal
                    .child(
                        frame.child(alert.message.clone()).child(
                            buttons
                                .child(button("Retry").on_click(cx.listener(move |m, _, _, cx| {
                                    m.disk_choice(retry.clone(), false, cx)
                                })))
                                .child(button("Stop").on_click(cx.listener(move |m, _, _, cx| {
                                    m.disk_choice(stop.clone(), true, cx)
                                }))),
                        ),
                    )
                    .into_any_element(),
            );
        }
        if let Some(q) = host.commands.current() {
            use ikore_core::toolbox::approval::Decision;
            let id = q.id;
            let answer = move |m: &mut Self, choice, cx: &mut Context<Self>| {
                if let Some(core) = &m.core {
                    core.persistence().host().commands.answer(id, choice);
                }
                cx.notify();
            };
            if let Some(cause) = q.interruption {
                return Some(
                    modal
                        .child(
                            frame
                                .child(format!("Command stopped in project {}", q.project))
                                .child(cause)
                                .child(
                                    div()
                                        .id("stopped-command")
                                        .max_h(px(200.))
                                        .overflow_y_scroll()
                                        .child(q.text),
                                )
                                .child(button("Acknowledge").on_click(
                                    cx.listener(move |m, _, _, cx| answer(m, Decision::Refuse, cx)),
                                )),
                        )
                        .into_any_element(),
                );
            }
            return Some(
                modal
                    .child(
                        frame
                            .child("Review a repository command")
                            .child(format!(
                                "Project {} · {}",
                                q.project,
                                q.commit.unwrap_or_else(|| "Local change".into())
                            ))
                            .when(q.requested_only, |f| {
                                f.child("Declared shell. Restrictions are requested only.")
                            })
                            .child(
                                div()
                                    .id("command-to-review")
                                    .max_h(px(240.))
                                    .overflow_y_scroll()
                                    .child(q.text),
                            )
                            .child(
                                buttons
                                    .child(button("Run once").on_click(cx.listener(
                                        move |m, _, _, cx| answer(m, Decision::Once, cx),
                                    )))
                                    .child(button("Approve command").on_click(cx.listener(
                                        move |m, _, _, cx| answer(m, Decision::Approve, cx),
                                    )))
                                    .child(button("Do not run").on_click(cx.listener(
                                        move |m, _, _, cx| answer(m, Decision::Refuse, cx),
                                    ))),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if let Some(alert) = ikore_core::git_tool::locks::first_alert() {
            let retry = if alert.lock {
                "I removed it. Retry"
            } else {
                "Retry"
            };
            return Some(
                frame
                    .absolute()
                    .right_4()
                    .bottom_4()
                    .occlude()
                    .child(alert.message)
                    .child(button(retry).on_click(cx.listener(move |m, _, _, cx| {
                        if ikore_core::git_tool::locks::retry(&alert.path) {
                            m.refresh_pulsations(cx);
                        }
                        cx.notify();
                    })))
                    .into_any_element(),
            );
        }
        if let Some(msg) = &self.safety.files_error {
            return Some(
                modal
                    .child(
                        frame
                            .child(msg.clone())
                            .child(button("Close").on_click(cx.listener(|m, _, _, cx| {
                                m.safety.files_error = None;
                                cx.notify();
                            }))),
                    )
                    .into_any_element(),
            );
        }
        if let Some(preview) = &self.safety.files_review {
            let release = !preview.question.is_empty();
            let heading = if release {
                preview.question.clone()
            } else {
                "Cancel kept these files. Undo only verified edits?".to_owned()
            };
            let can_confirm = release || preview.can_undo();
            let label = if release {
                "Release ownership"
            } else {
                "Undo verified writes"
            };
            return Some(
                modal
                    .child(
                        frame
                            .child(heading)
                            .child(
                                div()
                                    .id("file-diff")
                                    .max_h(px(320.))
                                    .overflow_y_scroll()
                                    .child(preview.review_text()),
                            )
                            .child(
                                buttons
                                    .child(button("Back").on_click(cx.listener(|m, _, _, cx| {
                                        m.safety.files_review = None;
                                        cx.notify();
                                    })))
                                    .when(can_confirm, |bar| {
                                        bar.child(button(label).on_click(cx.listener(
                                            move |m, _, _, cx| m.file_decision(release, cx),
                                        )))
                                    }),
                            ),
                    )
                    .into_any_element(),
            );
        }
        if !self.safety.files.is_empty()
            && self
                .workspace
                .read(cx)
                .project_id
                .as_ref()
                .is_some_and(|p| p.as_ref() == self.safety.files_project)
        {
            let mut queue = div()
                .id("waiting-files")
                .max_h(px(240.))
                .overflow_y_scroll();
            for item in &self.safety.files {
                let action = if item.paused {
                    "Paused to avoid a cycle"
                } else {
                    "Waiting"
                };
                let project = self.safety.files_project.clone();
                let run = item.execution.clone();
                let owner = item.blockers.first().cloned();
                let mut line = div().flex().flex_col().gap_1().child(format!(
                    "{} · {} · {} · {}",
                    run,
                    action,
                    item.paths.join(", "),
                    item.blockers.join(", ")
                ));
                if let Some(id) = owner {
                    let project = project.clone();
                    line = line.child(
                        button("Review owner")
                            .id(SharedString::from(format!("owner-{run}")))
                            .on_click(cx.listener(move |m, _, _, cx| {
                                m.inspect_owner(project.clone(), id.clone(), cx)
                            })),
                    );
                }
                if item.paused {
                    line = line.child(
                        button("Resume")
                            .id(SharedString::from(format!("resume-{run}")))
                            .on_click(cx.listener(move |m, _, _, cx| {
                                m.resume_file_queue(project.clone(), run.clone(), cx)
                            })),
                    );
                }
                queue = queue.child(line);
            }
            return Some(
                frame
                    .absolute()
                    .right_4()
                    .bottom_4()
                    .occlude()
                    .child("File queue")
                    .child(queue)
                    .into_any_element(),
            );
        }
        let message = core
            .persistence()
            .history_notice()
            .into_iter()
            .chain(alerts.iter().map(|a| a.message.as_str()))
            .find(|text| !self.safety.dismissed.contains(*text))?
            .to_owned();
        Some(
            frame
                .absolute()
                .right_4()
                .bottom_4()
                .occlude()
                .child(message.clone())
                .child(button("Dismiss").on_click(cx.listener(move |m, _, _, cx| {
                    m.safety.dismissed.insert(message.clone());
                    cx.notify();
                })))
                .into_any_element(),
        )
    }
}

impl AppModel {
    pub(crate) fn poll_file_queue(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let Some(project) = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
        else {
            return;
        };
        if self.safety.files_polling {
            return;
        }
        self.safety.files_polling = true;
        let task = cx.background_executor().spawn(async move {
            let result = core.persistence().write_queue(&project);
            (project, result)
        });
        cx.spawn(async move |this, cx| {
            let (project, result) = task.await;
            let _ = this.update(cx, |m, cx| {
                m.safety.files_polling = false;
                if let Ok(queue) = result
                    && (m.safety.files != queue || m.safety.files_project != project)
                {
                    m.safety.files = queue;
                    m.safety.files_project = project;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    fn file_action(
        &mut self,
        cx: &mut Context<Self>,
        action: impl FnOnce(
            &ikore_core::persistence_service::PersistenceService,
        ) -> Result<
            Option<Preview>,
            ikore_core::persistence_service::PersistenceServiceError,
        > + Send
        + 'static,
    ) {
        let Some(core) = self.core.clone() else {
            return;
        };
        let task = cx
            .background_executor()
            .spawn(async move { action(core.persistence()).map_err(|e| e.to_string()) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |m, cx| {
                match result {
                    Ok(review) => m.safety.files_review = review,
                    Err(e) => m.safety.files_error = Some(e),
                }
                m.poll_file_queue(cx);
                cx.notify();
            });
        })
        .detach();
    }
    pub(crate) fn review_cancelled_edits(&mut self, run: String, cx: &mut Context<Self>) {
        self.file_action(cx, move |s| s.preview_cancelled_writes(&run));
    }
    fn inspect_owner(&mut self, p: String, e: String, cx: &mut Context<Self>) {
        self.file_action(cx, move |s| {
            s.release_prompt(&p, &e, s.owner_liveness(&p, &e)?)
                .map(Some)
        });
    }
    fn resume_file_queue(&mut self, p: String, e: String, cx: &mut Context<Self>) {
        self.file_action(cx, move |s| {
            s.resume_writes(&p, &e)?;
            Ok(None)
        });
    }
    fn file_decision(&mut self, release: bool, cx: &mut Context<Self>) {
        let Some(preview) = self.safety.files_review.take() else {
            return;
        };
        self.file_action(cx, move |s| {
            if release {
                s.confirm_release(&preview)?;
            } else {
                s.undo_writes(&preview)?;
            }
            Ok(None)
        });
        cx.notify();
    }
}
