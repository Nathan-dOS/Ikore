//! What has the keyboard in a screen. A click leaves it on the control that was clicked, and the
//! keys of the screen still answer from there; a text field keeps what is typed in it.

use gpui::{App, Context, FocusHandle, Window};

use crate::app_model::{AppModel, AppView};

/// The two places of a screen a click can leave the keyboard in: the screen and its panel.
#[derive(Default)]
pub(crate) struct ScreenFocus {
    screen: Option<FocusHandle>,
    panel: Option<FocusHandle>,
}

impl ScreenFocus {
    /// The handle the screen tracks. The one of the panel is made with it, since the panel is
    /// drawn without a way to change the model.
    pub(crate) fn screen(&mut self, cx: &mut Context<AppModel>) -> FocusHandle {
        self.panel.get_or_insert_with(|| cx.focus_handle());
        self.screen.get_or_insert_with(|| cx.focus_handle()).clone()
    }

    pub(crate) fn panel(&self) -> Option<&FocusHandle> {
        self.panel.as_ref()
    }

    fn holds(&self, window: &Window, cx: &App) -> bool {
        [&self.screen, &self.panel]
            .into_iter()
            .flatten()
            .any(|focus| focus.contains_focused(window, cx))
    }
}

impl AppModel {
    /// Whether what has the keyboard is a control of the screen in front, and not a text field.
    pub(crate) fn screen_owns_focus(&self, window: &Window, cx: &App) -> bool {
        let focus = match self.active_view() {
            AppView::Logs => &self.logs_v4.focus,
            AppView::Pulsations => &self.pulsations_v4.focus,
            AppView::Vault => &self.observatory_v4.focus_handles,
            _ => return false,
        };
        focus.holds(window, cx)
            && !window
                .context_stack()
                .iter()
                .any(|context| context.contains("NativeTextInput"))
    }

    /// A row that was clicked may leave the screen with the keyboard, and then no shortcut has
    /// anyone to answer it. The shell takes it back, unless a place of its own already did or the
    /// keyboard was let go on purpose.
    pub(crate) fn observe_lost_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_owner = window.focused(cx);
        if self.shell_focus_lost.is_none() {
            self.shell_focus_lost = Some(cx.on_focus_lost(window, |model, window, _| {
                let owner = model.focus_owner.take();
                if window.context_stack().is_empty()
                    && owner.is_some_and(|owner| owner.is_focused(window))
                {
                    model.shell_focus.focus(window);
                }
            }));
        }
    }

    /// Whether Space is the shortcut of the screen. Who walked to a control with Tab presses it;
    /// after a click the control gives the keyboard back, so it does not answer to Space as well.
    pub(crate) fn take_space(&self, window: &mut Window) -> bool {
        if window.focus_visible() && !self.shell_focus.is_focused(window) {
            return false;
        }
        self.shell_focus.focus(window);
        true
    }
}
