//! The tasks of a page, ticked where they are read. The page shows the tick at once and the
//! file is saved behind it, over the bytes that were read, like the editor does: a file an
//! agent holds, another branch or a note that does not pass its check is never written.

use std::sync::Arc;

use gpui::Context;
use ikore_core::workspace_reading::ProjectFile;
use ikore_editor::rich::toggle_task;

use super::backend::Saved;
use super::view_bars::edit_block;
use super::{FileKey, files};
use crate::app_model::AppModel;
use crate::session::HeaderNoticeKind;

/// The ticks of a file on their way to the disk.
pub(crate) struct Ticking {
    /// The revision on disk, which the next save lands on.
    revision: String,
    /// The page as it was, to go back to when nothing could be saved.
    before: Arc<files::Doc>,
}

/// Ticks made, so each text shown has a revision of its own.
static TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl AppModel {
    /// Ticks or clears the task whose `[ ]` is at byte `at` of the page.
    pub(crate) fn ws_tick_task(&mut self, key: &FileKey, at: usize, cx: &mut Context<Self>) {
        let Some(doc) = self.workspace_v4.docs.get(key).cloned() else {
            return;
        };
        if let Some(why) = edit_block(self, key, &doc) {
            self.push_header_notice(HeaderNoticeKind::Warning, why, cx);
            return;
        }
        let Some(text) = toggle_task(&doc.text, at) else {
            return;
        };
        let tick = TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let shown = files::read(
            key.clone(),
            ProjectFile {
                size: text.len() as u64,
                modified_ms: self.workspace_v4.now(),
                revision: format!("ticked:{tick}"),
                bytes: text.into_bytes(),
            },
        );
        let saving = self.workspace_v4.ticking.contains_key(key);
        if !saving {
            self.workspace_v4.ticking.insert(
                key.clone(),
                Ticking {
                    revision: doc.revision.clone(),
                    before: doc,
                },
            );
        }
        self.ws_show_text(shown, cx);
        if !saving {
            self.ws_save_ticks(key.clone(), cx);
        }
    }

    /// Saves the page as it is shown, and again while it was ticked meanwhile.
    fn ws_save_ticks(&mut self, key: FileKey, cx: &mut Context<Self>) {
        let (Some(root), Some(backend)) = (self.ws_root(cx), self.workspace_v4.backend.clone())
        else {
            self.ws_ticks_failed(&key, "There is nothing to save to.".into(), cx);
            return;
        };
        let project = self
            .workspace
            .read(cx)
            .project_id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default();
        let note = key.path.starts_with("observatory/");
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some((text, revision))) = this.update(cx, |model, _| {
                    let state = &model.workspace_v4;
                    Some((
                        Arc::clone(&state.docs.get(&key)?.text),
                        state.ticking.get(&key)?.revision.clone(),
                    ))
                }) else {
                    return;
                };
                if note {
                    let problems = backend
                        .check_note(root.clone(), key.path.clone(), text.to_string())
                        .await
                        .unwrap_or_default();
                    if let Some(problem) = problems.first() {
                        let why = format!(
                            "{} was not saved: {}. Open it in the editor to fix it.",
                            key.name(),
                            problem.message.trim_end_matches('.')
                        );
                        let _ = this.update(cx, |model, cx| model.ws_ticks_failed(&key, why, cx));
                        return;
                    }
                }
                let saved = backend
                    .save(
                        root.clone(),
                        project.clone(),
                        key.path.clone(),
                        revision,
                        text.to_string(),
                    )
                    .await;
                let again = this.update(cx, |model, cx| model.ws_ticked(&key, &text, saved, cx));
                if !matches!(again, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Whether what is shown was ticked again and is still to save.
    fn ws_ticked(
        &mut self,
        key: &FileKey,
        text: &str,
        saved: Result<Saved, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        match saved {
            Ok(Ok(revision)) => {
                let shown = self
                    .workspace_v4
                    .docs
                    .get(key)
                    .map(|doc| Arc::clone(&doc.text));
                if let Some(shown) = shown.filter(|shown| shown.as_str() != text) {
                    if let Some(ticking) = self.workspace_v4.ticking.get_mut(key) {
                        ticking.revision = revision;
                        return !shown.is_empty();
                    }
                    return false;
                }
                self.workspace_v4.ticking.remove(key);
                self.set_status_message(format!("{} saved", key.name()));
                // The file as it is on disk now, and what Git says of it.
                self.ws_read_again(key, cx);
                self.ws_list(cx);
                false
            }
            Ok(Err(refusal)) => {
                self.ws_ticks_failed(key, refusal.to_string(), cx);
                false
            }
            Err(error) => {
                self.ws_ticks_failed(key, error, cx);
                false
            }
        }
    }

    fn ws_ticks_failed(&mut self, key: &FileKey, why: String, cx: &mut Context<Self>) {
        if let Some(ticking) = self.workspace_v4.ticking.remove(key) {
            self.ws_put_back(ticking.before, cx);
        }
        self.push_header_notice(HeaderNoticeKind::Warning, why, cx);
        // It may have changed on disk, which is why nothing landed.
        self.ws_read_again(key, cx);
        cx.notify();
    }
}
