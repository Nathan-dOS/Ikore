//! `ADR-039` 4C scale benchmark scenario (`review-large-diff`): the review of a checkpoint over
//! the `Pipelines` screen, with a file of 4,000 changed lines and 60 files beside it, scrolled on
//! every frame, while the quick card opens, walks and closes and the list is read again. Offline
//! and without a model.

use gpui::Context;
use ikore_core::mediated_writes::{Author, ExecutionFile};
use ikore_core::persistence_service::NeedsYouItem;

use crate::app_model::AppModel;
use crate::checkpoint_review::lines::FileDiff;
use crate::needs_you::demo::{BIG, items};

const LINES: usize = 4_000;
const FILES: usize = 60;
const WAITING: usize = 20;

fn large_file(index: usize) -> FileDiff {
    let agent = Author::Agent {
        id: "code".into(),
        name: "Cobre".into(),
        version: "v3".into(),
    };
    let lines = if index == 0 { LINES } else { 40 };
    let after: String = (0..lines)
        .map(|n| format!("    let value_{n} = compute(input[{n}], &settings)?; // step {n}\n"))
        .collect();
    let mut file = FileDiff::new(ExecutionFile {
        path: format!("src/module_{index:02}/generated.rs"),
        before: None,
        after: Some(after),
        // Two hands on every tenth line, so the strip and the names change often.
        authors: Some(
            (0..lines)
                .map(|n| {
                    if n % 10 == 0 {
                        Author::Developer
                    } else {
                        agent.clone()
                    }
                })
                .collect(),
        ),
    });
    file.open();
    file
}

fn waiting() -> Vec<NeedsYouItem> {
    let base = items();
    (0..WAITING)
        .map(|index| {
            let mut item = base[index % base.len()].clone();
            if index >= base.len() {
                item.id = format!("{}:{index}", item.id);
            }
            item
        })
        .collect()
}

pub(crate) fn apply(model: &mut AppModel, frame: u64, cx: &mut Context<AppModel>) -> usize {
    if frame == 0 {
        // The real core knows nothing of this checkpoint: it would put an error in its place.
        let core = model.detach_core(cx);
        if let Some(probe) = &mut model.performance_probe {
            probe.keep_core(core);
        }
        crate::performance_pipelines_v4::apply(model, 0, cx);
        model.needs_you.seed(waiting());
        model.open_need_review(BIG, cx);
        if let Some(review) = model.checkpoint_review.as_mut() {
            review.files = (0..FILES).map(large_file).collect();
        }
        model.select_review_file(1, cx);
        model.select_review_file(0, cx);
    }
    let mut updated = 0;
    if let Some(review) = &model.checkpoint_review {
        // Down to the middle of the file and back, so new lines are laid out all the time.
        let down = (frame / 200).is_multiple_of(2);
        review
            .list
            .scroll_by(gpui::px(if down { 57.0 } else { -57.0 }));
        updated += 1 + usize::from(review.rows.len() == LINES);
    }
    match frame % 60 {
        20 => model.open_needs_you(None, cx),
        25..=45 if frame.is_multiple_of(5) => model.step_needs_you(true, cx),
        50 => model.close_needs_you(cx),
        _ => {}
    }
    // The poll of the app: the same list again, compared and kept.
    if frame.is_multiple_of(15) {
        model.take_needs(waiting(), Vec::new(), false, cx);
    }
    updated + usize::from(model.needs_you.count() == WAITING)
}

#[cfg(test)]
mod tests {
    use gpui::AppContext as _;

    /// The workload opens the large file, scrolls it and walks the card, frame by frame.
    #[gpui::test]
    fn the_workload_scrolls_a_large_review_and_walks_the_card(cx: &mut gpui::TestAppContext) {
        let model = cx.new(crate::AppModel::new_for_test);
        model.update(cx, |model, cx| {
            assert_eq!(super::apply(model, 0, cx), 3);
            let review = model.checkpoint_review.as_ref().unwrap();
            assert_eq!(review.files.len(), super::FILES);
            assert_eq!(review.rows.len(), super::LINES);
            for frame in 1..=30 {
                assert_eq!(super::apply(model, frame, cx), 3);
            }
            assert!(model.needs_you.open);
            assert_eq!(model.needs_you.count(), super::WAITING);
            for frame in 31..=60 {
                super::apply(model, frame, cx);
            }
            assert!(!model.needs_you.open && model.checkpoint_review.is_some());
        });
    }
}
