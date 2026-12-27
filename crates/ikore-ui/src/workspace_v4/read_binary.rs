//! What is not text and is still read here: the sheets of a workbook, the tables of a database,
//! the letters of a font and, for the rest, the bytes.

use std::ops::Range;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, PathBuilder, Pixels, Point, SharedString, Task, Window, canvas, div,
    point, prelude::*, px, uniform_list,
};
use ikore_editor::font::Step;
use ikore_editor::tables::table_of;

use super::view_bars::action;
use super::{FileKey, files};
use crate::app_model::AppModel;
use crate::theme;

/// The tables of the database that is open.
pub(crate) struct Database {
    key: FileKey,
    revision: String,
    pub(crate) tables: Option<Result<files::Sheets, String>>,
    /// Tables with more rows than were read.
    more: Vec<bool>,
    /// Changes the app that writes it did not put in the file yet.
    pending: bool,
    _read: Task<()>,
}

impl AppModel {
    fn ws_database_open(&mut self, doc: &files::Doc, cx: &mut Context<Self>) {
        if self
            .workspace_v4
            .database
            .as_ref()
            .is_some_and(|db| db.key == doc.key && db.revision == doc.revision)
        {
            return;
        }
        let reply = self
            .ws_root(cx)
            .zip(self.workspace_v4.backend.clone())
            .filter(|_| self.workspace_v4.view_branch.is_none())
            .map(|(root, backend)| backend.tables(root, doc.key.clone()));
        let read = cx.spawn(async move |this, cx| {
            let answer = match reply {
                Some(reply) => reply.await,
                None => Err("it is read from the disk, and this is another branch".into()),
            };
            let _ = this.update(cx, |model, cx| {
                let Some(database) = &mut model.workspace_v4.database else {
                    return;
                };
                database.tables = Some(answer.map(|file| {
                    let tables = file.tables;
                    database.pending = file.pending;
                    database.more = tables.iter().map(|table| table.more).collect();
                    Arc::new(
                        tables
                            .into_iter()
                            .map(|table| {
                                let mut records = vec![table.columns];
                                records.extend(table.rows);
                                (table.name, Arc::new(table_of(records)))
                            })
                            .collect(),
                    )
                }));
                cx.notify();
            });
        });
        self.workspace_v4.sheet = 0;
        self.workspace_v4.database = Some(Database {
            key: doc.key.clone(),
            revision: doc.revision.clone(),
            tables: None,
            more: Vec::new(),
            pending: false,
            _read: read,
        });
    }
}

pub(crate) fn database(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    model.ws_database_open(doc, cx);
    let Some(database) = &model.workspace_v4.database else {
        return div().into_any_element();
    };
    match database.tables.clone() {
        None => super::read_code::empty("Reading the tables…"),
        Some(Err(why)) => super::read_other::card_because(model, doc, Some(why), cx),
        Some(Ok(tables)) if tables.is_empty() => {
            super::read_code::empty("This database has no tables.")
        }
        Some(Ok(tables)) => {
            let at = model.workspace_v4.sheet.min(tables.len() - 1);
            let more = database.more.get(at) == Some(&true);
            let pending = database.pending;
            let tables = sheets(model, doc, &tables, more, window, cx);
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .when(pending, |view| {
                    view.child(
                        div()
                            .debug_selector(|| "ws-database-pending".into())
                            .flex_shrink_0()
                            .px(px(12.0))
                            .py(px(6.0))
                            .border_b_1()
                            .border_color(theme::border())
                            .text_size(px(12.0))
                            .text_color(theme::text_muted())
                            .child(
                                "The app that writes this database keeps its last changes beside \
                                 the file. They are not shown here yet.",
                            ),
                    )
                })
                .child(tables)
                .into_any_element()
        }
    }
}

/// Sheets by name, one table at a time.
pub(crate) fn sheets(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    sheets: &files::Sheets,
    more: bool,
    window: &mut Window,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let at = model.workspace_v4.sheet.min(sheets.len().saturating_sub(1));
    let Some((name, table)) = sheets.get(at).cloned() else {
        return super::read_other::card_because(
            model,
            doc,
            Some("no sheet could be read".into()),
            cx,
        );
    };
    let choices: Vec<AnyElement> = sheets
        .iter()
        .enumerate()
        .map(|(each, (name, _))| {
            action(format!("ws-sheet:{each}"), None, name.clone(), each == at)
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.workspace_v4.sheet = each;
                    cx.notify();
                }))
                .into_any_element()
        })
        .collect();
    let body = if table.head.is_empty() {
        super::read_code::empty("This sheet is empty.")
    } else {
        super::read_code::table_view(model, doc, &name, &table, more, window, cx)
    };
    div()
        .id("ws-sheets")
        .debug_selector(|| "ws-sheets".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(body)
        .when(choices.len() > 1, |sheets| {
            sheets.child(
                div()
                    .id("ws-sheet-names")
                    .flex_shrink_0()
                    .h(px(34.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .overflow_x_scroll()
                    .border_t_1()
                    .border_color(theme::border())
                    .children(choices),
            )
        })
        .into_any_element()
}

/// The letters of a font at the sizes a page and a title use, drawn from their outlines.
pub(crate) fn font(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let Some(about) = doc.font.clone() else {
        let why = doc.preview_error.unwrap_or("its letters could not be read");
        return super::read_other::card_because(model, doc, Some(why.into()), cx);
    };
    const LINES: [(&str, f32); 9] = [
        ("Aa Gg Qq Rr & 0123", 56.0),
        ("The quick brown fox jumps over", 30.0),
        (
            "À noite, vovô Kowalsky vê o ímã cair no pé do pinguim",
            22.0,
        ),
        ("ABCDEFGHIJKLMNOPQRSTUVWXYZ", 20.0),
        ("abcdefghijklmnopqrstuvwxyz", 20.0),
        ("0123456789  0O 1lI  $ € £ ¥  % ‰", 20.0),
        (
            "fn main() { let ok = a != b && c <= d; } // => -> :: |>",
            17.0,
        ),
        (
            "Every frame has the same time to be drawn. What does not fit is seen as a jump.",
            14.0,
        ),
        (
            "Every frame has the same time to be drawn. What does not fit is seen as a jump.",
            11.0,
        ),
    ];
    let drawn = model
        .workspace_v4
        .memo
        .get("font", (&doc.key, &doc.revision), || {
            LINES
                .iter()
                .filter_map(|(words, size)| {
                    let (steps, wide) = ikore_editor::font::line(&doc.bytes, words, *size)?;
                    Some((*size, wide, Arc::new(steps)))
                })
                .collect::<Vec<_>>()
        });
    if drawn.iter().all(|(_, _, steps)| steps.is_empty()) {
        return super::read_other::card_because(
            model,
            doc,
            Some("its glyph outlines could not be drawn".into()),
            cx,
        );
    }
    let facts = [
        about.style.clone(),
        format!("weight {}", about.weight),
        format!("{} glyphs", about.glyphs),
        if about.fixed {
            "monospaced"
        } else {
            "proportional"
        }
        .to_owned(),
        files::size_words(doc.size),
    ]
    .into_iter()
    .filter(|fact| !fact.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    div()
        .id("ws-font")
        .debug_selector(|| "ws-font".into())
        .flex_1()
        .min_h_0()
        .overflow_scroll()
        .track_scroll(&model.workspace_v4.body_scroll)
        .px(px(32.0))
        .py(px(22.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_baseline()
                .gap(px(12.0))
                .child(
                    div()
                        .text_size(px(18.0))
                        .font_weight(theme::strong())
                        .child(if about.family.is_empty() {
                            doc.key.name().to_owned()
                        } else {
                            about.family
                        }),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(theme::text_subtle())
                        .child(facts),
                ),
        )
        .children(drawn.iter().map(|(size, wide, steps)| {
            let steps = Arc::clone(steps);
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(16.0))
                .child(
                    div()
                        .w(px(24.0))
                        .flex_shrink_0()
                        .text_right()
                        .font_family(theme::code_font())
                        .text_size(px(10.5))
                        .text_color(theme::text_subtle())
                        .child(format!("{size:.0}")),
                )
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, (), window, _| letters(&steps, bounds.origin, window),
                    )
                    .flex_shrink_0()
                    .w(px(*wide))
                    .h(px(size * 1.4)),
                )
        }))
        .into_any_element()
}

/// Paints a line in runs of letters: one path as long as the line asks too much of the renderer.
fn letters(steps: &[Step], origin: Point<Pixels>, window: &mut Window) {
    let at = |(x, y): (f32, f32)| point(origin.x + px(x), origin.y + px(y));
    let ink = theme::text();
    let mut path = PathBuilder::fill();
    let mut closed = 0;
    for step in steps {
        match *step {
            Step::Move(x, y) => path.move_to(at((x, y))),
            Step::Line(x, y) => path.line_to(at((x, y))),
            Step::Quad(control, to) => path.curve_to(at(to), at(control)),
            Step::Cubic(first, second, to) => {
                path.cubic_bezier_to(at(to), at(first), at(second));
            }
            Step::Close => {
                path.close();
                closed += 1;
            }
        }
        // Outlines of one letter stay together, or its holes would be filled.
        if closed >= 400 {
            closed = 0;
            if let Ok(done) = std::mem::replace(&mut path, PathBuilder::fill()).build() {
                window.paint_path(done, ink);
            }
        }
    }
    if let Ok(done) = path.build() {
        window.paint_path(done, ink);
    }
}

/// Every byte that was read, sixteen to a line.
pub(crate) fn bytes(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    const ROW: usize = 16;
    let drawn = Arc::clone(doc);
    let list = uniform_list(
        "ws-bytes-rows",
        doc.bytes.len().div_ceil(ROW),
        cx.processor(move |_, range: Range<usize>, _, _| {
            range
                .map(|at| {
                    let row = &drawn.bytes[at * ROW..((at + 1) * ROW).min(drawn.bytes.len())];
                    let half = |part: &[u8]| {
                        part.iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect::<Vec<_>>()
                            .join(" ")
                    };
                    let (first, second) = row.split_at(row.len().min(ROW / 2));
                    let words: String = row
                        .iter()
                        .map(|&byte| match byte {
                            32..127 => byte as char,
                            _ => '·',
                        })
                        .collect();
                    div()
                        .h(px(20.0))
                        .flex()
                        .items_center()
                        .gap(px(18.0))
                        .px(px(18.0))
                        .whitespace_nowrap()
                        .child(
                            div()
                                .text_color(theme::text_subtle())
                                .child(format!("{:08x}", at * ROW)),
                        )
                        .child(div().w(px(180.0)).child(half(first)))
                        .child(div().w(px(180.0)).child(half(second)))
                        .child(div().text_color(theme::text_muted()).child(words))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        }),
    )
    .track_scroll(model.workspace_v4.line_scroll.clone())
    .size_full();
    let read = if doc.truncated {
        format!(
            "{} of {} read",
            files::size_words(doc.bytes.len() as u64),
            files::size_words(doc.size)
        )
    } else {
        files::size_words(doc.size)
    };
    div()
        .id("ws-bytes")
        .debug_selector(|| "ws-bytes".into())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_shrink_0()
                .h(px(32.0))
                .px(px(18.0))
                .flex()
                .items_center()
                .border_b_1()
                .border_color(theme::border())
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(SharedString::from(format!("{} · {read}", doc.kind.label()))),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .py(px(6.0))
                .font_family(theme::code_font())
                .text_size(px(12.0))
                .child(list),
        )
        .into_any_element()
}
