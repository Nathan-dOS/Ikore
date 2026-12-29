//! The keys of the reading: a player answers to Space and the arrows as any player does, a
//! drawing to `+`, `-` and `0`, and a page to the keys that scroll.

use gpui::{Context, KeyDownEvent, ScrollHandle, Window, point, px};

use super::files::Kind;
use crate::app_model::AppModel;

impl AppModel {
    pub(crate) fn ws_key(
        &mut self,
        event: &KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let state = &self.workspace_v4;
        if state.editing.is_some() || state.search_open || state.branch_menu {
            return false;
        }
        let Some(doc) = state.doc().cloned() else {
            return false;
        };
        let key = event.keystroke.key.as_str();
        if matches!(doc.kind, Kind::Audio | Kind::Video) {
            match key {
                "space" => self.ws_play(cx),
                "left" => self.ws_media_step(false, cx),
                "right" => self.ws_media_step(true, cx),
                "up" => self.ws_media_louder(0.05, cx),
                "down" => self.ws_media_louder(-0.05, cx),
                "m" => self.ws_media_mute(cx),
                _ => return false,
            }
            return true;
        }
        if doc.kind == Kind::Pdf {
            match key {
                "+" | "=" => self.ws_pdf_zoom(Some(1.25), cx),
                "-" => self.ws_pdf_zoom(Some(0.8), cx),
                "0" => self.ws_pdf_zoom(None, cx),
                "pagedown" | "right" | "space" => self.ws_pdf_turn(true, cx),
                "pageup" | "left" => self.ws_pdf_turn(false, cx),
                _ => return false,
            }
            return true;
        }
        let looking = self.workspace_v4.looking.borrow().clone();
        if let Some((id, content)) = looking {
            match key {
                "+" | "=" => self.ws_zoom(&id, content, 1.25, None, cx),
                "-" => self.ws_zoom(&id, content, 0.8, None, cx),
                "0" => self.ws_fit(&id, content, cx),
                _ => return false,
            }
            return true;
        }
        self.ws_scroll_key(key, cx)
    }

    /// The keys held with `Ctrl`: find, copy, all, and the tabs.
    pub(crate) fn ws_ctrl_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // A terminal, a chat or any other field with the keyboard keeps every one of them.
        let state = &self.workspace_v4;
        let focused = window.focused(cx);
        let free = focused
            .as_ref()
            .is_none_or(|focus| *focus == self.shell_focus);
        let own = [
            state.seek.as_ref().map(|seek| seek.input.clone()),
            state.search.clone(),
            state.data_filter.as_ref().map(|(_, input)| input.clone()),
        ]
        .into_iter()
        .flatten()
        .map(|input| gpui::Focusable::focus_handle(input.read(cx), cx))
        .chain(
            state
                .editing
                .as_ref()
                .map(|editing| gpui::Focusable::focus_handle(editing.editor.read(cx), cx)),
        )
        .any(|focus| Some(&focus) == focused.as_ref());
        if !free && !own {
            return false;
        }
        let back = event.keystroke.modifiers.shift;
        match event.keystroke.key.as_str() {
            "tab" => return self.ws_turn_tab(!back, cx),
            _ if back => return false,
            "w" => {
                let Some(key) = self.workspace_v4.current.clone() else {
                    return false;
                };
                self.ws_close_tab(&key, cx);
                return true;
            }
            _ if self.workspace_v4.editing.is_some() => return false,
            "f" => return self.ws_seek_open(window, cx),
            _ => {}
        }
        if !free {
            return false;
        }
        match event.keystroke.key.as_str() {
            "c" => self.ws_copy_picked(cx),
            "a" => self.ws_pick_all(cx),
            _ => false,
        }
    }

    fn ws_turn_tab(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        let state = &self.workspace_v4;
        let count = state.tabs.len();
        let Some(at) = state
            .tabs
            .iter()
            .position(|tab| Some(&tab.key) == state.current.as_ref())
            .filter(|_| count > 1)
        else {
            return false;
        };
        let next = if forward {
            (at + 1) % count
        } else {
            (at + count - 1) % count
        };
        let key = state.tabs[next].key.clone();
        self.ws_select_tab(key, cx);
        true
    }

    /// Scrolls the reading as a page does.
    fn ws_scroll_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let state = &self.workspace_v4;
        let part = match key {
            "pagedown" | "space" => 0.9,
            "pageup" => -0.9,
            "down" => 0.0,
            "up" => -0.0,
            "home" => f32::NEG_INFINITY,
            "end" => f32::INFINITY,
            _ => return false,
        };
        let line = 40.0;
        let Some(doc) = state.doc() else {
            return false;
        };
        let mode = state.mode_of(doc);
        let by = |room: f32| match key {
            "down" => line,
            "up" => -line,
            _ => room * part,
        };
        if super::nav::reads_by_line(doc, mode) || state.diff.is_some() {
            let handle = state.line_scroll.0.borrow().base_handle.clone();
            scroll(&handle, by);
        } else if let Some((key_of, count, list)) = &state.page_list
            && *key_of == doc.key
        {
            if part.is_infinite() {
                list.scroll_to(gpui::ListOffset {
                    item_ix: if part > 0.0 { *count } else { 0 },
                    offset_in_item: px(0.0),
                });
            } else {
                list.scroll_by(px(by(f32::from(list.viewport_bounds().size.height))));
            }
        } else {
            scroll(&state.body_scroll, by);
        }
        cx.notify();
        true
    }
}

fn scroll(handle: &ScrollHandle, by: impl Fn(f32) -> f32) {
    let most = f32::from(handle.max_offset().height);
    let down = -f32::from(handle.offset().y);
    let next = (down + by(f32::from(handle.bounds().size.height))).clamp(0.0, most);
    handle.set_offset(point(handle.offset().x, px(-next)));
}
