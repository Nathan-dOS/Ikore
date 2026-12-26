//! Simple editing (`N210`, `R49`, `R50`): the raw text, save and discard. A save lands only on
//! the bytes that were read, never on a file an agent holds; a note of the Observatory is
//! checked first and nothing is written until it passes. What the developer typed while an agent
//! wrote the file is kept as a draft and joined with the new version when the file is free.

use gpui::{AnyElement, Context, FontWeight, SharedString, Window, div, prelude::*, px};
use ikore_core::workspace_reading::SaveRefusal;
use ikore_editor::highlight::Language;
use ikore_editor::merge::merge3;

use super::view_bars::{action, edit_block, primary};
use super::{Editing, FileKey, Find, files};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::session::HeaderNoticeKind;
use crate::text_input::NativeTextInput;
use crate::theme;
use crate::widgets::{icon, text_tooltip};

impl AppModel {
    /// Opens the editor on what is in sight.
    pub(crate) fn ws_start_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.workspace_v4.doc().cloned() else {
            return;
        };
        let lines = super::nav::reads_by_line(&doc, self.workspace_v4.mode_of(&doc));
        let top = self.ws_top_row(&doc, lines);
        let line = if lines {
            top
        } else {
            doc.blocks
                .get(top)
                .map_or(0, |block| block.line().saturating_sub(1))
        };
        self.ws_edit_at(line, window, cx);
    }

    /// Opens the editor with line `line`, from 0, at its top.
    pub(crate) fn ws_edit_at(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(doc) = self.workspace_v4.doc().cloned() else {
            return;
        };
        let key = doc.key.clone();
        if !doc.kind.editable() || edit_block(self, &key, &doc).is_some() {
            return;
        }
        self.workspace_v4.diff = None;
        let now = doc.text.to_string();
        let mut text = now.clone();
        let mut told = None;
        let kept = self
            .workspace_v4
            .listed
            .clone()
            .map(|root| (root, key.clone()));
        if let Some(at) = kept.as_ref()
            && let Some(draft) = self.workspace_v4.drafts.get(at).cloned()
        {
            match merge3(&draft.base, &draft.text, &now) {
                Some(joined) => {
                    text = joined;
                    self.workspace_v4.drafts.remove(at);
                    told = Some(if draft.base == now {
                        "Your kept changes are back in the editor."
                    } else {
                        "Your changes are back, joined with the new version."
                    });
                }
                None => {
                    told = Some(
                        "Your draft and the new version change the same lines. The editor shows \
                         the new one; the draft stays kept.",
                    );
                }
            }
        }
        let editor = cx.new(crate::NativeEditor::new);
        let path = key.path.clone();
        let snapshot = ikore_editor::EditorSnapshot {
            selection: ikore_editor::EditorSelection::caret(ikore_editor::TextPosition {
                line: line.min(text.split('\n').count().saturating_sub(1)),
                column: 0,
            }),
            text,
            revision: doc.revision.clone(),
            // A line of what comes before stays in sight.
            scroll_top: line.saturating_sub(1) as f32 * super::CODE_LINE,
            dirty: false,
        };
        let errors = self
            .sky
            .editor_error_lines
            .get(&path)
            .cloned()
            .unwrap_or_default();
        editor.update(cx, |editor, cx| {
            let _ = editor.restore_workspace_snapshot(&path, snapshot);
            editor.show_as_source(Language::of(&path), super::read_code::token_ink);
            editor.set_error_lines(errors, cx);
        });
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        gpui::Focusable::focus_handle(editor.read(cx), cx).focus(window);
        self.workspace_v4.editing = Some(Editing {
            find: None,
            key,
            original: now,
            revision: doc.revision.clone(),
            editor,
            problems: Vec::new(),
            conflict: None,
            saving: false,
        });
        if let Some(words) = told {
            self.push_header_notice(HeaderNoticeKind::Notice, words, cx);
        }
        cx.notify();
    }

    /// Opens find and replace, with what is selected as the words to find.
    pub(crate) fn ws_open_find(
        &mut self,
        replacing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(editing) = self.workspace_v4.editing.as_ref() else {
            return;
        };
        let editor = editing.editor.clone();
        let selected = {
            let buffer = &editor.read(cx).buffer;
            let range = buffer.selected_chars();
            let words: String = buffer
                .text()
                .chars()
                .skip(range.start)
                .take(range.len())
                .collect();
            (!words.is_empty() && !words.contains('\n')).then_some(words)
        };
        let (words, with) = match &editing.find {
            Some(find) => (find.words.clone(), find.with.clone()),
            None => {
                let words = cx.new(|cx| NativeTextInput::new("Find", cx).compact());
                let with = cx.new(|cx| NativeTextInput::new("Replace with", cx).compact());
                cx.observe(&words, |model, _, cx| model.ws_find_from_here(cx))
                    .detach();
                cx.observe(&with, |_, _, cx| cx.notify()).detach();
                (words, with)
            }
        };
        if let Some(selected) = selected {
            words.update(cx, |input, cx| input.set_value(selected, cx));
        }
        let field = if replacing { &with } else { &words };
        gpui::Focusable::focus_handle(field.read(cx), cx).focus(window);
        if let Some(editing) = self.workspace_v4.editing.as_mut() {
            editing.find = Some(Find { words, with });
        }
        cx.notify();
    }

    pub(crate) fn ws_close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.workspace_v4.editing.as_mut() else {
            return;
        };
        editing.find = None;
        gpui::Focusable::focus_handle(editing.editor.read(cx), cx).focus(window);
        cx.notify();
    }

    /// The editor, the words to find and what replaces them.
    fn ws_finding(
        &self,
        cx: &Context<Self>,
    ) -> Option<(gpui::Entity<crate::NativeEditor>, String, String)> {
        let editing = self.workspace_v4.editing.as_ref()?;
        let find = editing.find.as_ref()?;
        Some((
            editing.editor.clone(),
            find.words.read(cx).value().to_owned(),
            find.with.read(cx).value().to_owned(),
        ))
    }

    /// As the words are typed: the first place at or after the caret.
    fn ws_find_from_here(&mut self, cx: &mut Context<Self>) {
        let Some((editor, words, _)) = self.ws_finding(cx) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            let found = editor.buffer.find(&words);
            let start = editor.buffer.selected_chars().start;
            let next = found.iter().find(|at| at.start >= start).or(found.first());
            if let Some(next) = next {
                editor.select_range(next.clone(), cx);
            }
        });
        cx.notify();
    }

    /// The next or the previous place, going round.
    pub(crate) fn ws_find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some((editor, words, _)) = self.ws_finding(cx) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            let found = editor.buffer.find(&words);
            let here = editor.buffer.selected_chars();
            let next = if forward {
                found
                    .iter()
                    .find(|at| at.start >= here.end)
                    .or(found.first())
            } else {
                found
                    .iter()
                    .rev()
                    .find(|at| at.end <= here.start)
                    .or(found.last())
            };
            if let Some(next) = next {
                editor.select_range(next.clone(), cx);
            }
        });
        cx.notify();
    }

    /// Replaces the place the caret is on and goes to the next one.
    pub(crate) fn ws_replace_one(&mut self, cx: &mut Context<Self>) {
        let Some((editor, words, with)) = self.ws_finding(cx) else {
            return;
        };
        editor.update(cx, |editor, cx| {
            let here = editor.buffer.selected_chars();
            if editor.buffer.find(&words).contains(&here) {
                editor.replace_ranges(&[here], &with, cx);
            }
        });
        self.ws_find_step(true, cx);
    }

    pub(crate) fn ws_replace_all(&mut self, cx: &mut Context<Self>) {
        let Some((editor, words, with)) = self.ws_finding(cx) else {
            return;
        };
        let count = editor.update(cx, |editor, cx| {
            let found = editor.buffer.find(&words);
            editor.replace_ranges(&found, &with, cx);
            found.len()
        });
        if count > 0 {
            let places = if count == 1 { "place" } else { "places" };
            self.set_status_message(format!("{count} {places} replaced"));
        }
        cx.notify();
    }

    /// A note the Sky could not read opens in the editor, its broken lines marked (`4-Q100`).
    pub(crate) fn ws_edit_broken_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.workspace_v4.current.as_ref() else {
            return;
        };
        if self.workspace_v4.editing.is_none()
            && self.sky.editor_error_lines.contains_key(&key.path)
            && self.workspace_v4.docs.contains_key(key)
        {
            self.ws_start_edit(window, cx);
        }
    }

    pub(crate) fn ws_cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = self.workspace_v4.editing.take() {
            self.sky.editor_error_lines.remove(&editing.key.path);
        }
        self.shell_focus.focus(window);
        cx.notify();
    }

    /// Keeps the typed text aside while an agent has the file (`R49`).
    pub(crate) fn ws_keep_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ws_set_aside(cx);
        self.shell_focus.focus(window);
        cx.notify();
    }

    /// Unsaved text would be lost with the window: the first try to close says so.
    pub(crate) fn ws_may_close(&mut self, cx: &mut Context<Self>) -> bool {
        let state = &self.workspace_v4;
        if state
            .editing
            .as_ref()
            .is_some_and(|editing| editing.editor.read(cx).buffer.text() != editing.original)
        {
            let name = state
                .editing
                .as_ref()
                .map(|editing| editing.key.name().to_owned())
                .unwrap_or_default();
            self.select_view(crate::app_model::AppView::Workspace, cx);
            self.push_header_notice(
                HeaderNoticeKind::Warning,
                format!("Save or discard your changes to {name} before closing."),
                cx,
            );
            return false;
        }
        if state.drafts.is_empty() || state.close_warned {
            return true;
        }
        let names = state
            .drafts
            .keys()
            .map(|(_, key)| key.name().to_owned())
            .collect::<Vec<_>>()
            .join(", ");
        self.workspace_v4.close_warned = true;
        self.push_header_notice(
            HeaderNoticeKind::Warning,
            format!("Drafts of {names} are lost when the app closes. Close again to quit."),
            cx,
        );
        false
    }

    pub(crate) fn ws_save(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.workspace_v4.editing.as_ref() else {
            return;
        };
        if editing.saving {
            return;
        }
        let key = editing.key.clone();
        let text = editing.editor.read(cx).buffer.text().to_string();
        let revision = editing.revision.clone();
        if text == editing.original {
            self.workspace_v4.editing = None;
            cx.notify();
            return;
        }
        let (Some(root), Some(backend)) = (self.ws_root(cx), self.workspace_v4.backend.clone())
        else {
            self.push_header_notice(HeaderNoticeKind::Warning, "Nothing to save to.", cx);
            return;
        };
        let project = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        if let Some(editing) = self.workspace_v4.editing.as_mut() {
            editing.saving = true;
        }
        let note = key.path.starts_with("observatory/") && key.path.ends_with(".md");
        let check = note.then(|| backend.check_note(root.clone(), key.path.clone(), text.clone()));
        let asked = key.clone();
        let saving_in = root.clone();
        cx.spawn(async move |this, cx| {
            if let Some(check) = check {
                let problems = check.await.unwrap_or_else(|error| {
                    vec![ikore_core::workspace_reading::NoteProblem {
                        code: "unavailable".into(),
                        message: error,
                        line: None,
                    }]
                });
                if !problems.is_empty() {
                    let _ = this.update(cx, |model, cx| {
                        if let Some(editing) = model
                            .workspace_v4
                            .editing
                            .as_mut()
                            .filter(|editing| editing.key == asked)
                        {
                            editing.saving = false;
                            let lines: Vec<u32> = problems
                                .iter()
                                .filter_map(|p| p.line.map(|line| line as u32))
                                .collect();
                            editing
                                .editor
                                .update(cx, |editor, cx| editor.set_error_lines(lines, cx));
                            editing.problems = problems;
                        }
                        cx.notify();
                    });
                    return;
                }
            }
            let saved = backend
                .save(root, project, key.path.clone(), revision, text.clone())
                .await;
            let _ = this.update(cx, |model, cx| {
                model.ws_saved(saving_in, key, text, saved, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn ws_saved(
        &mut self,
        root: std::path::PathBuf,
        key: FileKey,
        text: String,
        saved: Result<super::backend::Saved, String>,
        cx: &mut Context<Self>,
    ) {
        if self.workspace_v4.listed.as_ref() != Some(&root) {
            // Another project is on screen: only say what became of the save.
            match saved {
                Ok(Ok(_)) => self.set_status_message(format!("{} saved", key.name())),
                Ok(Err(refusal)) => {
                    self.push_header_notice(HeaderNoticeKind::Warning, refusal.to_string(), cx)
                }
                Err(error) => self.push_header_notice(HeaderNoticeKind::Error, error, cx),
            }
            return;
        }
        match saved {
            Ok(Ok(revision)) => {
                self.sky.editor_error_lines.remove(&key.path);
                if let Some(editing) = self
                    .workspace_v4
                    .editing
                    .as_mut()
                    .filter(|editing| editing.key == key)
                {
                    if editing.editor.read(cx).buffer.text() == text {
                        self.workspace_v4.editing = None;
                    } else {
                        // Typed on while it was saving: the editor stays, over the saved text.
                        editing.original = text.clone();
                        editing.revision = revision.clone();
                        editing.saving = false;
                        editing.problems.clear();
                        editing.conflict = None;
                    }
                }
                if self.workspace.read(cx).tab(&key.path).is_some() {
                    let content = text.clone();
                    let path = key.path.clone();
                    let kept = revision.clone();
                    self.workspace.update(cx, |workspace, _| {
                        workspace.replace_from_disk(
                            &path,
                            crate::workspace::WorkspaceFileSnapshot {
                                content,
                                revision: kept,
                            },
                        );
                    });
                }
                if let Some(doc) = self.workspace_v4.docs.remove(&key) {
                    let file = ikore_core::workspace_reading::ProjectFile {
                        size: text.len() as u64,
                        modified_ms: self.workspace_v4.now(),
                        revision,
                        bytes: text.into_bytes(),
                    };
                    let doc = files::read(doc.key.clone(), file);
                    self.ws_take(doc, cx);
                }
                self.set_status_message(format!("{} saved", key.name()));
                self.ws_list(cx);
            }
            Ok(Err(refusal)) => {
                if let Some(editing) = self
                    .workspace_v4
                    .editing
                    .as_mut()
                    .filter(|editing| editing.key == key)
                {
                    editing.saving = false;
                    editing.conflict = Some(match &refusal {
                        SaveRefusal::Held(execution) => execution.clone(),
                        _ => "Someone".to_owned(),
                    });
                }
                self.push_header_notice(HeaderNoticeKind::Warning, refusal.to_string(), cx);
            }
            Err(error) => {
                if let Some(editing) = self
                    .workspace_v4
                    .editing
                    .as_mut()
                    .filter(|editing| editing.key == key)
                {
                    editing.saving = false;
                }
                self.push_header_notice(HeaderNoticeKind::Error, error, cx);
            }
        }
        cx.notify();
    }
}

/// The find and replace line of the editor.
fn find_line(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let editing = model.workspace_v4.editing.as_ref()?;
    let find = editing.find.as_ref()?;
    let editor = editing.editor.read(cx);
    let words = find.words.read(cx).value().to_owned();
    let typed = (editing.editor.entity_id(), editor.edit_generation(), &words);
    let found = model
        .workspace_v4
        .memo
        .get("found", typed, || editor.buffer.find(&words));
    let here = editor.buffer.selected_chars();
    let count = match (
        words.is_empty(),
        found.iter().position(|at| *at == here),
        found.len(),
    ) {
        (true, ..) => String::new(),
        (_, _, 0) => "No match".into(),
        (_, Some(at), all) => format!("{} of {all}", at + 1),
        (_, None, 1) => "1 match".into(),
        (_, None, all) => format!("{all} matches"),
    };
    let field = |input: &gpui::Entity<NativeTextInput>| {
        div()
            .flex_1()
            .min_w(px(110.0))
            .max_w(px(220.0))
            .child(input.clone())
    };
    let line = div()
        .id("ws-find-line")
        .debug_selector(|| "ws-find-line".into())
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(5.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .border_b_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .capture_key_down(
            cx.listener(|model, event: &gpui::KeyDownEvent, window, cx| {
                let replacing = model
                    .workspace_v4
                    .editing
                    .as_ref()
                    .and_then(|editing| editing.find.as_ref())
                    .is_some_and(|find| {
                        gpui::Focusable::focus_handle(find.with.read(cx), cx).is_focused(window)
                    });
                match event.keystroke.key.as_str() {
                    "escape" => model.ws_close_find(window, cx),
                    "enter" if replacing => model.ws_replace_one(cx),
                    "enter" => model.ws_find_step(!event.keystroke.modifiers.shift, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }),
        )
        .child(field(&find.words))
        .child(
            div()
                .min_w(px(58.0))
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(count),
        )
        .child(
            action("ws-find-previous", Some(Icon::ChevronUp), "", false)
                .gap(px(0.0))
                .px(px(6.0))
                .tooltip(text_tooltip("Previous match"))
                .on_click(cx.listener(|model, _, _, cx| model.ws_find_step(false, cx))),
        )
        .child(
            action("ws-find-next", Some(Icon::ChevronDown), "", false)
                .gap(px(0.0))
                .px(px(6.0))
                .tooltip(text_tooltip("Next match"))
                .on_click(cx.listener(|model, _, _, cx| model.ws_find_step(true, cx))),
        )
        .child(field(&find.with).ml(px(8.0)))
        .child(
            action("ws-replace", None, "Replace", false)
                .on_click(cx.listener(|model, _, _, cx| model.ws_replace_one(cx))),
        )
        .child(
            action("ws-replace-all", None, "All", false)
                .tooltip(text_tooltip("Replace every match"))
                .on_click(cx.listener(|model, _, _, cx| model.ws_replace_all(cx))),
        )
        .child(div().flex_1())
        .child(
            action("ws-find-close", Some(Icon::X), "", false)
                .gap(px(0.0))
                .px(px(6.0))
                .tooltip(text_tooltip("Close"))
                .on_click(cx.listener(|model, _, window, cx| model.ws_close_find(window, cx))),
        );
    Some(line.into_any_element())
}

/// The editor in place of the reading.
pub(crate) fn surface(model: &mut AppModel, cx: &mut Context<AppModel>) -> AnyElement {
    let Some(editing) = model.workspace_v4.editing.as_ref() else {
        return super::read_code::empty("Nothing is being edited.");
    };
    let note = editing.key.path.starts_with("observatory/");
    let dirty = editing.editor.read(cx).buffer.text() != editing.original;
    let conflict = editing.conflict.clone();
    let problems = editing.problems.clone();
    let editor = editing.editor.clone();
    let saving = editing.saving;
    let bar = div()
        .flex_shrink_0()
        .px(px(14.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .border_b_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .child(icon(Icon::Pencil, px(13.0), theme::accent()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.0))
                .text_color(theme::text_muted())
                .child(if note {
                    "Observatory: in English, Human notes too (ADR-013). Saving checks the \
                     sections, the Stars and the language."
                } else {
                    "Simple editing: the raw text, find and replace, undo and save."
                }),
        )
        .child(
            action(
                "ws-find",
                Some(Icon::Search),
                "Find",
                editing.find.is_some(),
            )
            .on_click(cx.listener(|model, _, window, cx| {
                if model
                    .workspace_v4
                    .editing
                    .as_ref()
                    .is_some_and(|editing| editing.find.is_some())
                {
                    model.ws_close_find(window, cx);
                } else {
                    model.ws_open_find(false, window, cx);
                }
            })),
        )
        .child(
            action("ws-discard", None, "Discard", false)
                .on_click(cx.listener(|model, _, window, cx| model.ws_cancel_edit(window, cx))),
        )
        .child({
            let words = if saving { "Saving…" } else { "Save" };
            // Solid once there is something to save.
            let button = if dirty {
                primary("ws-save", Some(Icon::Save), words)
            } else {
                action("ws-save", Some(Icon::Save), words, false).opacity(0.6)
            };
            button.on_click(cx.listener(|model, _, _, cx| model.ws_save(cx)))
        });
    let mut column = div()
        .id("ws-editing")
        .debug_selector(|| "ws-editing".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .on_key_down(
            cx.listener(|model, event: &gpui::KeyDownEvent, window, cx| {
                if !event.keystroke.modifiers.control {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "s" => model.ws_save(cx),
                    "f" => model.ws_open_find(false, window, cx),
                    "h" => model.ws_open_find(true, window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }),
        )
        .child(bar);
    if let Some(line) = find_line(model, cx) {
        column = column.child(line);
    }
    if let Some(who) = conflict {
        column = column.child(
            div()
                .debug_selector(|| "ws-conflict".into())
                .flex_shrink_0()
                .relative()
                .pl(px(14.0))
                .pr(px(8.0))
                .py(px(6.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .bg(theme::mix(theme::needs(), theme::surface(), 0.08))
                .border_b_1()
                .border_color(theme::border())
                .child(icon(Icon::TriangleAlert, px(14.0), theme::needs()))
                .child(div().flex_1().text_size(px(12.5)).child(format!(
                    "{who} changed this file while you were editing. Saving over it is \
                             refused."
                )))
                .child(
                    action("ws-keep-draft", None, "Keep as a draft", false).on_click(
                        cx.listener(|model, _, window, cx| model.ws_keep_draft(window, cx)),
                    ),
                ),
        );
    }
    if !problems.is_empty() {
        let count = problems.len();
        column = column.child(
            div()
                .debug_selector(|| "ws-problems".into())
                .flex_shrink_0()
                .px(px(14.0))
                .py(px(8.0))
                .border_b_1()
                .border_color(theme::border())
                .bg(theme::mix(theme::danger(), theme::surface(), 0.07))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::danger())
                        .child(format!(
                            "{count} {} before saving · nothing was written",
                            if count == 1 { "problem" } else { "problems" }
                        )),
                )
                .children(problems.iter().enumerate().map(|(at, problem)| {
                    div()
                        .flex()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .child(
                            div()
                                .font_family(theme::FONT_MONO)
                                .text_color(theme::danger())
                                .child(problem.code.clone()),
                        )
                        .children(problem.line.map(|line| {
                            div()
                                .id(SharedString::from(format!("ws-problem-line:{at}")))
                                .text_color(theme::accent())
                                .child(format!("line {line}"))
                        }))
                        .child(div().child(problem.message.clone()))
                })),
        );
    }
    column
        .child(
            div()
                .debug_selector(|| "ws-editor".into())
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .pt(px(8.0))
                .font_family(theme::FONT_MONO)
                .text_size(px(12.5))
                .line_height(px(20.0))
                .child(editor),
        )
        .into_any_element()
}
