use gpui::{Entity, Render, TestAppContext, VisualTestContext, Window, px, size};

use super::*;

/// A tree alone in a window, as wide as asked.
struct Alone {
    model: Entity<AppModel>,
    tree: ComponentTreeV1,
    width: f32,
}

impl Render for Alone {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tree, width) = (self.tree.clone(), self.width);
        self.model.update(cx, |model, cx| {
            let open = model.needs_you.unfolded.clone();
            let style = TreeStyle {
                id: "t",
                width,
                open: &open,
                skip_title: false,
                act: Arc::new(|model, action, _, cx| {
                    if let TreeAction::Fold(key) = action {
                        if !model.needs_you.unfolded.remove(&key) {
                            model.needs_you.unfolded.insert(key);
                        }
                        cx.notify();
                    }
                }),
            };
            div()
                .debug_selector(|| "frame".into())
                .w(px(width))
                .child(render_tree(&tree, &style, cx))
        })
    }
}

fn show(
    cx: &mut TestAppContext,
    tree: ComponentTreeV1,
    width: f32,
) -> (Entity<Alone>, &mut VisualTestContext) {
    let (view, visual) = cx.add_window_view(|_, cx| {
        let model = cx.new(crate::layout_tests::fixture);
        Alone { model, tree, width }
    });
    visual.simulate_resize(size(px(1200.0), px(2400.0)));
    visual.run_until_parked();
    (view, visual)
}

fn host(root: Vec<ComponentV1>) -> ComponentTreeV1 {
    ComponentTreeV1 {
        schema_version: ikore_contracts::component_tree::COMPONENT_TREE_SCHEMA_VERSION,
        provenance: TreeProvenance::Host,
        root,
    }
}

/// One of each component, with texts long enough to break a line at 400 px.
fn each() -> Vec<(&'static str, ComponentV1)> {
    let long = "A sentence that is long enough to need a second line when the card is as narrow as a phone, whatever the letter.";
    vec![
        (
            "checkpoint_card",
            ComponentV1::CheckpointCard {
                title: long.into(),
                summary: Some(long.into()),
                tone: Tone::Warning,
                children: vec![ComponentV1::CheckpointCard {
                    title: "Inside".into(),
                    summary: None,
                    tone: Tone::Ok,
                    children: vec![ComponentV1::Callout {
                        tone: Tone::Info,
                        text: long.into(),
                    }],
                }],
            },
        ),
        (
            "criterion_table",
            ComponentV1::CriterionTable {
                rows: [
                    CriterionStatus::Pass,
                    CriterionStatus::Fail,
                    CriterionStatus::Unknown,
                    CriterionStatus::NotApplicable,
                ]
                .map(|status| CriterionRow {
                    criterion: long.into(),
                    status,
                    note: Some(long.into()),
                })
                .to_vec(),
            },
        ),
        (
            "diff_note",
            ComponentV1::DiffNote {
                file: "a/very/long/path/that/does/not/fit/in/a/narrow/card/of/four/hundred/pixels/module_with_a_long_name.rs".into(),
                line_start: 1200,
                line_end: Some(1260),
                note: long.into(),
                severity: Tone::Danger,
            },
        ),
        (
            "metric",
            ComponentV1::Metric {
                label: "Tests".into(),
                value: long.into(),
                unit: None,
            },
        ),
        (
            "timeline",
            ComponentV1::Timeline {
                entries: vec![
                    TimelineEntry {
                        label: long.into(),
                        detail: Some(long.into()),
                        at_unix_ms: Some(1_800_000_000_000),
                        state: Tone::Ok,
                    };
                    2
                ],
            },
        ),
        (
            "callout",
            ComponentV1::Callout {
                tone: Tone::Danger,
                text: long.repeat(3),
            },
        ),
        (
            "file_list",
            ComponentV1::FileList {
                files: vec![FileEntry {
                    path: "a/very/long/path/that/does/not/fit/in/a/narrow/card/of/pixels/module_with_a_long_name.rs".into(),
                    change: Some(FileChange::Added),
                    note: Some(long.into()),
                }],
            },
        ),
        (
            "question_card",
            ComponentV1::QuestionCard {
                question_id: "q".into(),
                prompt: long.into(),
                options: vec![
                    QuestionOption {
                        id: "a".into(),
                        label: long.into(),
                    };
                    2
                ],
                allow_free_text: true,
            },
        ),
    ]
}

/// Every component keeps inside its width, on a wide page and at 400 px, and a narrow one takes
/// more height instead of losing text (`I58`, `N167`).
#[gpui::test]
fn each_of_the_eight_components_fits_a_page_and_400_px(cx: &mut TestAppContext) {
    let all = each();
    assert_eq!(all.len(), 8);
    for (kind, component) in all {
        assert_eq!(component.kind_name(), kind);
        let mut heights = Vec::new();
        for width in [900.0, 400.0] {
            let (_, visual) = show(cx, host(vec![component.clone()]), width);
            let frame = visual.debug_bounds("frame").unwrap();
            let tree = visual.debug_bounds("tree:t").unwrap();
            assert!(
                tree.size.height > px(10.0),
                "{kind} at {width} drew nothing"
            );
            assert!(
                tree.right() <= frame.right() + px(0.5),
                "{kind} at {width}: {tree:?} leaves {frame:?}"
            );
            heights.push(tree.size.height);
        }
        if kind != "file_list" {
            assert!(
                heights[1] > heights[0],
                "{kind} does not break its lines at 400 px: {heights:?}"
            );
        }
    }
}

/// The whole catalog together, from the demonstration, at the width of a phone.
#[gpui::test]
fn the_whole_catalog_stacks_at_400_px(cx: &mut TestAppContext) {
    let (_, visual) = show(cx, crate::needs_you::demo::every_component(), 400.0);
    let tree = visual.debug_bounds("tree:t").unwrap();
    for id in ["t.0.8:option:0", "t.0.8:option:1"] {
        let option = visual.debug_bounds(id).unwrap_or_else(|| panic!("{id}"));
        assert!(option.right() <= tree.right() + px(0.5));
        assert!(option.size.width > px(380.0), "an answer takes the line");
    }
}

/// Only what a model wrote is marked; the host's facts are the app's own words.
#[gpui::test]
fn only_an_agent_written_tree_is_marked(cx: &mut TestAppContext) {
    let callout = ComponentV1::Callout {
        tone: Tone::Info,
        text: "It works.".into(),
    };
    let (_, visual) = show(cx, host(vec![callout.clone()]), 500.0);
    assert!(visual.debug_bounds("tree-written:t").is_none());
    let written = ComponentTreeV1 {
        provenance: TreeProvenance::AgentWritten,
        ..host(vec![callout])
    };
    let (_, visual) = show(cx, written, 500.0);
    assert!(visual.debug_bounds("tree-written:t").is_some());
}

/// A long text opens where it is, and folds again.
#[gpui::test]
fn a_long_text_opens_in_place(cx: &mut TestAppContext) {
    let text = "One line of the output of the agent.\n".repeat(40);
    let (_, visual) = show(
        cx,
        host(vec![ComponentV1::Callout {
            tone: Tone::Info,
            text,
        }]),
        400.0,
    );
    let folded = visual.debug_bounds("tree:t").unwrap().size.height;
    assert!(folded < px(240.0), "{folded:?}");
    let button = visual.debug_bounds("fold:t.0").unwrap();
    visual.simulate_click(button.center(), gpui::Modifiers::default());
    visual.run_until_parked();
    assert!(visual.debug_bounds("tree:t").unwrap().size.height > px(600.0));
    let button = visual.debug_bounds("fold:t.0").unwrap();
    visual.simulate_click(button.center(), gpui::Modifiers::default());
    visual.run_until_parked();
    assert_eq!(visual.debug_bounds("tree:t").unwrap().size.height, folded);
}
