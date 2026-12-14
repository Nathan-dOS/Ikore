//! Minimal host safety surfaces. Full resource settings belong to the settings page.
use crate::{app_model::AppModel, theme};
use gpui::{
    AnyElement, App, Context, FocusHandle, IntoElement, Render, SharedString, Window,
    WindowOptions, div, prelude::*, px,
};
use ikore_core::host::close::CloseFlow;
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
}
impl Safety {
    pub(crate) fn new(focus: FocusHandle) -> Self {
        Self {
            focus,
            flow: CloseFlow::Open,
            dismissed: Default::default(),
            busy: false,
        }
    }
}

impl AppModel {
    pub(crate) fn request_execution_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(core) = &self.core else {
            return true;
        };
        if let Some(q) = core.persistence().host().commands.current() {
            core.persistence().host().commands.dismiss(q.id);
            cx.notify();
            return false;
        }
        if self.safety.flow != CloseFlow::Open {
            return false;
        }
        core.persistence().host().set_closing(true);
        self.safety.flow = CloseFlow::request(core.running_executions());
        if self.safety.flow == CloseFlow::Close {
            return true;
        }
        self.safety.focus.focus(window);
        cx.notify();
        false
    }
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(core) = &self.core {
            core.persistence().host().set_closing(false);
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
                .rounded_md()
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
            .p_5()
            .gap_4()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .text_color(theme::text());
        let modal = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .bg(gpui::rgba(0x00000088));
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
