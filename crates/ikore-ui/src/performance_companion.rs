//! The Companion at the scale of `ADR-039`: 118 conversations of 12 projects in the list, one
//! read in the tab and two floating, the three with a reply on the way.

use gpui::Context;

use crate::app_model::{AppModel, AppView};
use crate::companion_demo::{FIRST, SECOND, THIRD};

const CONVERSATIONS: usize = 118;
const STREAMING: [&str; 3] = [FIRST, SECOND, THIRD];

/// In memory only: no provider, repository or credentials are touched by this workload.
pub(crate) fn apply(model: &mut AppModel, frame: u64, cx: &mut Context<AppModel>) -> usize {
    if frame == 0 {
        // The real core knows none of these conversations.
        let core = model.detach_core(cx);
        if let Some(probe) = &mut model.performance_probe {
            probe.keep_core(core);
        }
        crate::companion_demo::seed(model, CONVERSATIONS, cx);
        crate::companion_demo::float(model, &[SECOND, THIRD], cx);
        crate::companion_demo::pull_out(model, THIRD);
        model.select_view(AppView::Chat, cx);
        model.chat.update(cx, |chat, _| {
            for id in STREAMING {
                if let Some(message) = chat
                    .messages_by_conversation
                    .get_mut(id)
                    .and_then(|messages| messages.last_mut())
                {
                    message.status = "streaming".into();
                    message.generation_id = Some(format!("benchmark-{id}"));
                }
            }
        });
    }
    let updated = model.chat.update(cx, |chat, _| {
        STREAMING
            .into_iter()
            .filter(|id| {
                chat.messages_by_conversation
                    .get_mut(*id)
                    .and_then(|messages| messages.last_mut())
                    .map(|message| {
                        message.content.push_str(&format!(" update {frame}"));
                        // The text stays at the size of a long answer instead of growing on.
                        if message.content.len() > 4_000 {
                            message.content.truncate(200);
                        }
                    })
                    .is_some()
            })
            .count()
    });
    cx.notify();
    updated
}

#[cfg(test)]
mod tests {
    use gpui::AppContext as _;

    #[gpui::test]
    fn the_companion_workload_holds_the_list_and_three_streams(cx: &mut gpui::TestAppContext) {
        let model = cx.new(crate::AppModel::new_for_test);
        model.update(cx, |model, cx| {
            assert_eq!(super::apply(model, 0, cx), 3);
            assert_eq!(super::apply(model, 1, cx), 3);
            assert_eq!(model.companion.conversations.len(), super::CONVERSATIONS);
            assert_eq!(model.companion_dock.visible_windows(1440.0).len(), 2);
            assert!(model.core.is_none());
        });
    }
}
